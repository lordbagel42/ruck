//! Opens a message in another client on this computer: Slack's web app, Taut or Slick.

use std::process::{Command, Stdio};

use ruck_slack::model::Message;
use ruck_slack::{Id, Ts};
use rune::Tx;

use crate::persist::OpenIn;
use crate::state::State;

/// The name of the client, as people know it.
pub fn name(client: OpenIn) -> &'static str {
    match client {
        OpenIn::Off => "Nothing",
        OpenIn::Slack => "Slack",
        OpenIn::Taut => "Taut",
        OpenIn::Slick => "Slick",
    }
}

/// The line that a message's menu gets for the chosen client.
pub fn label(client: OpenIn) -> String {
    format!("Open in {}", name(client))
}

/// The link that Slack's own desktop app, Taut and Slick open for a message.
fn deep(team: &Id, channel: &Id, message: &Message) -> String {
    let ts: Ts = message.ts;
    let mut link = format!("slack://channel?team={team}&id={channel}&message={ts}");
    if let Some(root) = message.thread_ts.filter(|_| message.is_reply()) {
        link.push_str(&format!("&thread_ts={root}"));
    }
    link
}

/// Opens a message in the client that the user chose. Slack's web app opens in the browser, as it
/// did before the menu item became optional.
pub fn open(s: &mut State, channel: &Id, message: &Message, tx: &mut Tx) {
    match s.prefs.open_in {
        OpenIn::Off => {}
        OpenIn::Slack => {
            let link = crate::menus::link(s, channel, Some(message));
            s.browse(&link, tx);
        }
        client => {
            let team = s.store().team.id.clone();
            let url = deep(&team, channel, message);
            if launch(client, &url).is_err() {
                s.toast(format!("Could not open in {}", name(client)), tx);
            }
        }
    }
}

/// The programs to try for a client, each with a link to a message.
fn commands(client: OpenIn, url: &str) -> Vec<Command> {
    #[cfg(target_os = "macos")]
    {
        let app = name(client);
        let mut open = Command::new("/usr/bin/open");
        open.args(["-a", app, url]);
        vec![open]
    }
    #[cfg(not(target_os = "macos"))]
    {
        let program = match client {
            OpenIn::Slack => "slack",
            OpenIn::Taut => "taut",
            OpenIn::Slick => "slick",
            OpenIn::Off => return Vec::new(),
        };
        let mut command = Command::new(program);
        command.arg(url);
        vec![command]
    }
}

/// Starts the app of a client with a link to a message.
fn launch(client: OpenIn, url: &str) -> Result<(), ()> {
    for mut command in commands(client, url) {
        let quiet = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if quiet.spawn().is_ok() {
            return Ok(());
        }
    }
    Err(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_deep_link_names_the_workspace_the_conversation_and_the_message() {
        let message = Message {
            ts: Ts::parse("1712345678.123456").unwrap(),
            thread_ts: Some(Ts::parse("1712345000.000100").unwrap()),
            ..Message::default()
        };
        let team = Id::new("T0123ABCD");
        let channel = Id::new("C0123ABCD");
        assert_eq!(
            deep(&team, &channel, &message),
            "slack://channel?team=T0123ABCD&id=C0123ABCD&message=1712345678.123456&thread_ts=1712345000.000100"
        );
    }

    #[test]
    fn a_root_message_has_no_thread() {
        let message = Message {
            ts: Ts::parse("1712345678.123456").unwrap(),
            thread_ts: Some(Ts::parse("1712345678.123456").unwrap()),
            ..Message::default()
        };
        let link = deep(&Id::new("T01"), &Id::new("C01"), &message);
        assert_eq!(
            link,
            "slack://channel?team=T01&id=C01&message=1712345678.123456"
        );
    }

    #[test]
    fn the_label_names_the_client() {
        assert_eq!(label(OpenIn::Slack), "Open in Slack");
        assert_eq!(label(OpenIn::Taut), "Open in Taut");
        assert_eq!(label(OpenIn::Slick), "Open in Slick");
    }
}
