//! What a screen reader says for a message: the parts that the user chose, in their order and in
//! Slack's words.

use taut_slack::model::{Draft, Message};
use taut_slack::{Id, Store};

use super::{body, when};
use crate::state::State;
use crate::ui;

/// The setting that holds the parts.
pub const NAME: &str = "a11y_message_verbosity_settings";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Sender,
    Words,
    Pictures,
    Time,
    Reactions,
    Replies,
    Links,
    Attachments,
    Draft,
    Pinned,
    Edited,
    Later,
    Also,
    Root,
    Translated,
}

/// How a part joins its neighbours.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Sender,
    Time,
    Words,
    /// It makes a list with others of its kind.
    Count,
    State,
    Alone,
}

impl Part {
    /// All of them in Slack's own order.
    pub const ALL: [Self; 15] = [
        Self::Sender,
        Self::Words,
        Self::Pictures,
        Self::Time,
        Self::Reactions,
        Self::Replies,
        Self::Links,
        Self::Attachments,
        Self::Draft,
        Self::Pinned,
        Self::Edited,
        Self::Later,
        Self::Also,
        Self::Root,
        Self::Translated,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Sender => "sender",
            Self::Words => "message_text",
            Self::Pictures => "alt_text",
            Self::Time => "date_time",
            Self::Reactions => "reaction_count",
            Self::Replies => "reply_count",
            Self::Links => "link_count",
            Self::Attachments => "attachment_count",
            Self::Draft => "has_draft_reply",
            Self::Pinned => "pinned_state",
            Self::Edited => "edited_state",
            Self::Later => "later_state",
            Self::Also => "broadcast_state",
            Self::Root => "broadcast_thread_root_message",
            Self::Translated => "translated_state",
        }
    }

    /// The name of the part and more about it.
    pub fn label(self) -> [&'static str; 2] {
        const FIXED: &str = "Can be reordered, but not turned off.";
        match self {
            Self::Sender => ["Sender", FIXED],
            Self::Words => ["Message", FIXED],
            Self::Pictures => ["Image alt text", ""],
            Self::Time => ["Date and time", ""],
            Self::Reactions => ["Reaction count", ""],
            Self::Replies => ["Reply count", "Number of replies and scheduled replies."],
            Self::Links => ["Link count", ""],
            Self::Attachments => [
                "Attachment count",
                "Number of attachments including (but not limited to) images, videos, files, canvases and message unfurls.",
            ],
            Self::Draft => ["Has draft reply", ""],
            Self::Pinned => ["Pinned", ""],
            Self::Edited => ["Edited", ""],
            Self::Later => [
                "Saved for later",
                "Message is saved for later or set as a reminder.",
            ],
            Self::Also => [
                "Also sent to conversation",
                "Indicates a reply in a thread has also been sent to the conversation.",
            ],
            Self::Root => [
                "Root message of a reply",
                "Include the root message of a thread before the reply sent to the conversation.",
            ],
            Self::Translated => ["Translation available", ""],
        }
    }

    /// Whether the user cannot turn it off.
    pub fn is_fixed(self) -> bool {
        matches!(self, Self::Sender | Self::Words)
    }

    fn kind(self) -> Kind {
        match self {
            Self::Sender => Kind::Sender,
            Self::Time => Kind::Time,
            Self::Words => Kind::Words,
            Self::Reactions | Self::Replies | Self::Links | Self::Attachments => Kind::Count,
            Self::Pictures | Self::Root => Kind::Alone,
            _ => Kind::State,
        }
    }
}

/// The parts in the user's order, with whether the reader says each one.
pub fn chosen(store: &Store) -> Vec<(Part, bool)> {
    let saved = store.pref_text(NAME);
    let mut out = Vec::with_capacity(Part::ALL.len());
    if !saved.is_empty() {
        let saved: Vec<serde_json::Value> = serde_json::from_str(saved).unwrap_or_default();
        out.extend(saved.iter().filter_map(|item| {
            let part = Part::ALL.into_iter().find(|part| item["id"] == part.id())?;
            Some((part, part.is_fixed() || item["enabled"] != false))
        }));
    }
    // Slack can know parts that this list lacks, and the other way around.
    for part in Part::ALL {
        if !out.iter().any(|(known, _)| *known == part) {
            out.push((part, true));
        }
    }
    out
}

/// The value of the setting for these parts.
pub fn save(parts: &[(Part, bool)]) -> String {
    let items = parts.iter();
    let items = items.map(|(part, on)| serde_json::json!({"id": part.id(), "enabled": on}));
    serde_json::Value::Array(items.collect()).to_string()
}

/// Joins what there is to say.
fn join(parts: &[(Part, bool)], say: impl Fn(Part) -> Option<String>) -> String {
    let said: Vec<(Kind, String)> = parts
        .iter()
        .filter(|(_, on)| *on)
        .filter_map(|(part, _)| Some((part.kind(), say(*part)?)))
        .collect();
    let mut out = String::new();
    for (at, (kind, words)) in said.iter().enumerate() {
        let before = at.checked_sub(1).map(|at| said[at].0);
        let after = said.get(at + 1).map(|next| next.0);
        let lists = matches!(kind, Kind::Count | Kind::State);
        if *kind == Kind::Time && before == Some(Kind::Sender) {
            out.push_str("at ");
        }
        match words.chars().next() {
            Some(first) if *kind == Kind::State && before != Some(Kind::State) => {
                out.extend(first.to_uppercase());
                out.push_str(&words[first.len_utf8()..]);
            }
            _ => out.push_str(words),
        }
        out.push_str(match (kind, after) {
            (Kind::Sender, Some(Kind::Time)) => "",
            (Kind::Sender | Kind::Time, Some(Kind::Words)) => ":",
            (Kind::Words, _) => "",
            _ if lists && after == Some(*kind) => ",",
            _ => ".",
        });
        if after.is_some() {
            out.push(' ');
        }
    }
    out
}

fn image(at: usize, count: usize, description: &str) -> String {
    let words = if description.is_empty() {
        "No alt text"
    } else {
        description
    };
    match count {
        1 => format!("Image: {words}"),
        _ => format!("Image {}: {words}", at + 1),
    }
}

/// What the reader says for a message.
pub fn say(s: &State, channel: &Id, message: &Message) -> String {
    let store = s.store();
    let some = |count: usize, noun: &str| (count > 0).then(|| ui::count(count, noun));
    let also = message.is_broadcast();
    let root = message.thread_ts.filter(|root| also && *root != message.ts);
    join(&chosen(&store), |part| match part {
        Part::Sender => Some(ui::author(s, message)),
        Part::Words => Some(body::plain(s, &message.body)).filter(|words| !words.is_empty()),
        Part::Pictures => {
            let images = message.files.iter().filter(|file| file.is_image());
            let count = images.clone().count();
            let all = images.enumerate();
            let all: Vec<_> = all
                .map(|(at, file)| image(at, count, &file.description))
                .collect();
            (count > 0).then(|| all.join(". "))
        }
        Part::Time => Some(when::long(message.ts.secs(), store.prefs.hours_24)),
        Part::Reactions => {
            let all = message.reactions.iter();
            some(
                all.map(|reaction| reaction.count as usize).sum(),
                "reaction",
            )
        }
        Part::Replies if also => None,
        Part::Replies => match message.reply_count {
            0 => None,
            1 => Some("1 reply".into()),
            count => Some(format!("{count} replies")),
        },
        Part::Links => some(taut_slack::body::links(&message.body).len(), "link"),
        Part::Attachments => some(
            message.files.len() + message.attachments.len(),
            "attachment",
        ),
        Part::Draft => {
            let replies = |draft: &Draft| {
                draft.channel == *channel && draft.thread == Some(message.ts) && draft.at == 0
            };
            let has = store.drafts.iter().any(replies);
            has.then(|| "has draft reply".into())
        }
        Part::Pinned => {
            let by = message.pinned_by.as_ref()?;
            let by = if *by == store.me {
                "you".into()
            } else {
                s.user_name(by).to_string()
            };
            Some(format!("pinned by {by}"))
        }
        Part::Edited => message.edited.map(|_| "edited".into()),
        Part::Later => message.saved.then(|| "saved for later".into()),
        Part::Also => also.then(|| "also sent to the channel".into()),
        Part::Root => {
            let root = store.message(channel, root?)?;
            Some(format!("In reply to: {}", body::plain(s, &root.body)))
        }
        // Translations belong to Slack's paid AI features.
        Part::Translated => None,
    })
}

/// The same for a made-up message that has everything, in Slack's words.
pub fn example(s: &State) -> String {
    let store = s.store();
    let name = {
        let me = store.user(&store.me);
        me.map_or_else(String::new, |me| me.full_name().to_owned())
    };
    join(&chosen(&store), |part| {
        Some(match part {
            Part::Sender => name.clone(),
            Part::Words => "Hello World.".into(),
            Part::Pictures => image(0, 1, "Team photo"),
            Part::Time => {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
                let now = now.map_or(0, |now| now.as_secs() as i64);
                when::clock(now, store.prefs.hours_24)
            }
            Part::Reactions => "3 reactions".into(),
            Part::Replies => "7 replies".into(),
            Part::Links => "2 links".into(),
            Part::Attachments => "1 attachment".into(),
            Part::Draft => "has draft reply".into(),
            Part::Pinned => "pinned".into(),
            Part::Edited => "edited".into(),
            Part::Later => "saved for later".into(),
            Part::Also => "also sent to the channel".into(),
            Part::Root => "In reply to: Anyone available for a review?".into(),
            Part::Translated => "translation available".into(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neighbours_join_like_slack_says_them() {
        let say = |part| {
            Some(match part {
                Part::Sender => "Ada".to_owned(),
                Part::Words => "Hello!".into(),
                Part::Time => "8:43 AM".into(),
                Part::Reactions => "3 reactions".into(),
                Part::Links => "1 link".into(),
                Part::Edited => "edited".into(),
                Part::Later => "saved for later".into(),
                _ => return None,
            })
        };
        let usual = Part::ALL.map(|part| (part, true));
        assert_eq!(
            join(&usual, say),
            "Ada: Hello! 8:43 AM. 3 reactions, 1 link. Edited, saved for later."
        );
        // The time stands between the sender and the words, and nobody hears about links.
        let other = [
            (Part::Edited, true),
            (Part::Sender, true),
            (Part::Time, true),
            (Part::Words, true),
            (Part::Links, false),
            (Part::Reactions, true),
        ];
        assert_eq!(
            join(&other, say),
            "Edited. Ada at 8:43 AM: Hello! 3 reactions."
        );
    }
}
