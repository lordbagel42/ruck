//! Keeps a trial on somebody's real workspace from changing anything there.
//!
//! With `TAUT_CHANGES_ONLY_IN` set to the ID of a channel, only messages and reactions in that
//! channel go out, and of the rest only the requests that read. Any other value, such as `none`,
//! allows no change at all. What the guard does not know, it refuses.

use std::sync::LazyLock;

use crate::client::{Error, only_asks};

static ONLY_IN: LazyLock<Option<String>> =
    LazyLock::new(|| std::env::var("TAUT_CHANGES_ONLY_IN").ok());

/// What the guard says in place of Slack.
const REFUSED: &str = "taut_trial";

const IN_CHANNEL: [&str; 7] = [
    "chat.postMessage",
    "chat.update",
    "chat.delete",
    "reactions.add",
    "reactions.remove",
    "conversations.mark",
    "subscriptions.thread.mark",
];

pub(crate) fn check<'a>(
    method: &str,
    params: impl Iterator<Item = (&'a str, &'a str)>,
) -> Result<(), Error> {
    match &*ONLY_IN {
        Some(channel) if !allows(channel, method, params) => Err(Error::Slack(REFUSED.into())),
        _ => Ok(()),
    }
}

/// Whether others may see the user write there.
pub(crate) fn may_type(channel: &str) -> bool {
    ONLY_IN.as_ref().is_none_or(|only| only == channel)
}

fn allows<'a>(only: &str, method: &str, params: impl Iterator<Item = (&'a str, &'a str)>) -> bool {
    let mut channels = params.filter(|(name, _)| *name == "channel").peekable();
    only_asks(method)
        || (IN_CHANNEL.contains(&method)
            && channels.peek().is_some()
            && channels.all(|(_, channel)| channel == only))
}

#[cfg(test)]
mod tests {
    use super::allows;

    #[test]
    fn a_trial_changes_one_channel_only() {
        let may = |method, params: &[(&'static str, &'static str)]| {
            allows("C1", method, params.iter().copied())
        };
        assert!(may(
            "chat.postMessage",
            &[("channel", "C1"), ("text", "hi")]
        ));
        assert!(may("conversations.history", &[("channel", "C2")]));
        assert!(may("users/info", &[]));
        assert!(!may("chat.postMessage", &[("channel", "C2")]));
        assert!(!may(
            "chat.postMessage",
            &[("channel", "C1"), ("channel", "C2")]
        ));
        assert!(!may("chat.postMessage", &[("text", "hi")]));
        assert!(!may("conversations.leave", &[("channel", "C1")]));
        for method in [
            "conversations.join",
            "users.prefs.set",
            "presence.set",
            "drafts.create",
            "rooms.join",
            "activity.markRead",
            "chat.command",
            "files.completeUpload",
            "users.profile.set",
            "conversations.open",
        ] {
            assert!(!may(method, &[("channel", "C1")]), "{method}");
        }
    }
}
