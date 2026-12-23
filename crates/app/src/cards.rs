//! Messages in a list that is not their conversation: pins, search results and the like.

use std::sync::Arc;

use rune::{El, Tx, col, row, text};
use rustc_hash::FxHashMap;
use serde_json::{Value, json};
use taut_slack::body::{Block, Body, Inline, Style};
use taut_slack::model::{ChannelKind, Message};
use taut_slack::{Id, Ts};

use crate::icons::Icon;
use crate::messages::body::{self, Paint};
use crate::messages::{row as row_parts, when};
use crate::state::State;
use crate::{search, theme, ui};

pub const NO_ACCESS: &str = "You don’t have access to this message (it may be private, in a workspace you’re not a part of, or deleted)";

/// What a list waits for.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Load {
    #[default]
    Never,
    Now,
    Failed(String),
    Done,
}

impl Load {
    /// What to show in place of an empty list. `None` where the list is loaded and has something.
    pub fn view(&self, empty: bool, icon: Icon, title: &str, detail: &str) -> Option<El> {
        match self {
            Self::Failed(error) => Some(ui::notice(Icon::Offline, "This did not load", error)),
            _ if !empty => None,
            Self::Never | Self::Now => Some(ui::loading("Loading")),
            Self::Done => Some(ui::notice(icon, title, detail)),
        }
    }
}

pub struct Card {
    pub channel: Id,
    pub message: Arc<Message>,
}

#[derive(Default)]
pub struct List {
    pub load: Load,
    pub cards: Vec<Card>,
}

impl List {
    pub fn loading() -> Self {
        Self {
            load: Load::Now,
            cards: Vec::new(),
        }
    }

    pub fn land(&mut self, result: Result<Vec<Card>, String>) {
        match result {
            Ok(cards) => {
                self.cards = cards;
                self.load = Load::Done;
            }
            Err(error) => self.load = Load::Failed(error),
        }
    }
}

/// The messages in an answer of `pins.list`.
pub fn pinned(channel: &Id, found: &Value) -> Vec<Card> {
    let items = found["items"].as_array().into_iter().flatten();
    items
        .filter_map(|item| Message::from_json(&item["message"]))
        .map(|message| Card {
            channel: channel.clone(),
            message: Arc::new(message),
        })
        .collect()
}

pub fn view(s: &State, list: &List, icon: Icon, title: &str, detail: &str) -> El {
    if let Some(notice) = list.load.view(list.cards.is_empty(), icon, title, detail) {
        return notice;
    }
    col().w_full().px(20.0).gap(12.0).children(
        list.cards
            .iter()
            .map(|card| search::card(s, &card.channel, "", &card.message)),
    )
}

pub type Found = FxHashMap<(Id, Ts), Arc<Message>>;

type Then = Box<dyn FnOnce(&mut State, Found, &mut Tx)>;

/// Loads messages by where they are.
pub fn fetch(
    s: &mut State,
    wanted: &[(Id, Ts)],
    then: impl FnOnce(&mut State, Found, &mut Tx) + 'static,
) {
    let mut by: FxHashMap<&Id, Vec<String>> = FxHashMap::default();
    for (channel, ts) in wanted {
        by.entry(channel).or_default().push(ts.to_string());
    }
    let ids = by
        .into_iter()
        .map(|(channel, stamps)| json!({"channel": channel.as_str(), "timestamps": stamps}))
        .collect();
    fetch_more(s, ids, Found::default(), Box::new(then));
}

/// Slack's own client asks for this many conversations at a time.
const BATCH: usize = 10;

fn fetch_more(s: &mut State, mut ids: Vec<Value>, mut out: Found, then: Then) {
    let rest = ids.split_off(ids.len().min(BATCH));
    let params = vec![
        ("message_ids", Value::Array(ids).to_string()),
        ("org_wide_aware", "true".into()),
    ];
    s.ask("messages.list", params, move |s, result, tx| {
        if let Ok(found) = result {
            for (channel, messages) in listed(&found) {
                let channel = Id::new(channel);
                for message in messages.iter().filter_map(Message::from_json) {
                    out.insert((channel.clone(), message.ts), Arc::new(message));
                }
            }
        }
        if rest.is_empty() {
            then(s, out, tx);
        } else {
            fetch_more(s, rest, out, then);
        }
    });
}

/// The messages in an answer of `messages.list`, by conversation. Slack has two forms of it.
pub fn listed(found: &Value) -> impl Iterator<Item = (&str, &[Value])> {
    let data = found["messages_data"].as_object();
    let list = data.filter(|data| !data.is_empty());
    let list = list.or(found["messages"].as_object());
    list.into_iter().flatten().map(|(channel, one)| {
        let messages = one["messages"].as_array().or(one.as_array());
        (channel.as_str(), messages.map_or(&[][..], Vec::as_slice))
    })
}

/// Adds a button to the notice of a list that did not load.
pub fn retry(notice: El, load: &Load, again: fn(&mut State)) -> El {
    let failed = matches!(load, Load::Failed(_));
    notice.children(failed.then(|| {
        ui::button("retry", "Try again", ui::Look::Plain)
            .mt(12.0)
            .on_press(move |s: &mut State, _: &mut Tx| again(s))
    }))
}

/// The first lines of what somebody wrote, with a mark where more follows.
pub fn first_lines(s: &State, content: &Body, lines: usize) -> Vec<Inline> {
    let plain = |words: &str| Inline::Text(words.to_owned(), Style::default());
    let mut left = lines;
    let mut out: Vec<Inline> = Vec::new();
    for block in content {
        let words;
        let items = match block {
            Block::Text(items) | Block::Quote(items) | Block::Heading { items, .. } => {
                items.as_slice()
            }
            other => {
                words = [plain(&body::plain(s, &vec![other.clone()]))];
                &words
            }
        };
        if !out.is_empty() && !items.is_empty() {
            left -= 1;
            if left == 0 {
                out.push(plain("…"));
                return out;
            }
            out.push(plain("\n"));
        }
        for item in items {
            let Inline::Text(text, style) = item else {
                out.push(item.clone());
                continue;
            };
            let mut parts = text.split('\n');
            let first = parts.next().unwrap_or_default();
            out.push(Inline::Text(first.to_owned(), *style));
            for part in parts {
                left -= 1;
                if left == 0 {
                    out.push(plain("…"));
                    return out;
                }
                out.push(Inline::Text(format!("\n{part}"), *style));
            }
        }
    }
    out
}

/// Slack cuts the message on this card here.
const LINES: usize = 4;
const LETTERS: usize = 500;

/// The message that a link leads to, for the card over the link. `None` until it loads.
pub fn over_link(s: &State, channel: &Id, ts: Ts) -> Option<El> {
    let linked = s.store().linked(channel, ts)?;
    let card = ui::surface(col())
        .key("message-card")
        .role("dialog")
        .label("Preview of the message")
        .w(340.0)
        .px(12.0)
        .py(12.0)
        .gap(12.0)
        .radius(8.0)
        .fill(theme::bg());
    let words = |words: &str| {
        let words = text(words.to_owned()).font(theme::BODY);
        words.color(theme::body()).w_full().wrap()
    };
    let Some(message) = linked else {
        return Some(card.child(words(NO_ACCESS)));
    };
    let user = message.user.as_ref();
    let hidden = user.is_some_and(|user| s.store().is_hidden(user));
    let profile = user.and_then(|user| s.store().user(user).cloned());
    let head = row()
        .w_full()
        .gap(12.0)
        .center_y()
        .child(match &message.icon_url {
            Some(url) => ui::picture(&s.pictures, url, 36.0),
            None => ui::avatar(&s.pictures, profile.as_deref(), 36.0),
        })
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .child(
                    text(ui::author(s, &message))
                        .font(theme::NAME)
                        .color(theme::text())
                        .w_full()
                        .truncate(),
                )
                .child(place(s, channel, &message)),
        );
    let said = if hidden {
        words(row_parts::HIDDEN)
    } else if message.body.is_empty() {
        words(&self::words(s, &message)).max_lines(LINES)
    } else {
        // As in Slack, code ends the preview.
        let mut blocks = message.body.iter();
        let code = blocks.position(|block| matches!(block, Block::Code(_)));
        let code = code.filter(|at| *at > 0);
        let words = message.body[..code.unwrap_or(message.body.len())].to_vec();
        let mut lines = first_lines(s, &words, LINES);
        if code.is_some() {
            lines.push(Inline::Text("…".into(), Style::default()));
        }
        cut(&mut lines, LETTERS);
        let paint = Paint {
            jumbo: false,
            ..Paint::default()
        };
        body::run(s, &lines, paint).max_lines(LINES)
    };
    let hours_24 = s.store().prefs.hours_24;
    // The small words stand in a line of the usual height.
    let time = text(when::stamp(ts.secs(), hours_24))
        .font(theme::SMALL)
        .py((theme::BODY.line_height - theme::SMALL.line_height) / 2.0)
        .color(theme::muted());
    Some(card.child(head).child(said).child(time))
}

/// Where a message is, under the name of its author.
fn place(s: &State, channel: &Id, message: &Message) -> El {
    let quiet = |words: String| {
        let words = text(words).font(theme::CAPTION_BOLD);
        words.color(theme::muted())
    };
    let known = s.store().channel(channel).cloned();
    let is_dm = known.as_ref().is_some_and(|channel| channel.is_dm());
    let private = known.is_some_and(|channel| channel.kind == ChannelKind::Private);
    let icon = if private { Icon::Lock } else { Icon::Hash };
    let name = match is_dm {
        true => "Direct Message".to_owned(),
        false => s.channel_name(channel).to_string(),
    };
    let is_reply = message.thread_ts.is_some_and(|root| root != message.ts);
    row()
        .w_full()
        .center_y()
        .children(is_reply.then(|| quiet("Thread in ".to_owned())))
        .children((!is_dm).then(|| icon.el(13.0, theme::muted()).mr(1.0)))
        .child(quiet(name).shrink().truncate())
}

/// Keeps this many letters of a text.
fn cut(items: &mut Vec<Inline>, most: usize) {
    let mut left = most;
    for at in 0..items.len() {
        let Inline::Text(text, _) = &mut items[at] else {
            continue;
        };
        if let Some((end, _)) = text.char_indices().nth(left) {
            text.truncate(end);
            text.push('…');
            items.truncate(at + 1);
            return;
        }
        left -= text.chars().count();
    }
}

/// The text of a message on one line.
pub fn words(s: &State, message: &Message) -> String {
    let words = body::plain(s, &message.body).replace('\n', " ");
    match message.files.first() {
        Some(file) if words.trim().is_empty() => format!("Shared a file: {}", file.label()),
        _ => words,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_forms_of_a_list_of_messages() {
        let one = json!([{"ts": "1.000001"}]);
        let plain = json!({"messages": {"C1": one}});
        let data = json!({"messages": {}, "messages_data": {"C1": {"messages": one}}});
        let empty = json!({"messages": {"C1": one}, "messages_data": {}});
        for found in [plain, data, empty] {
            let found: Vec<_> = listed(&found).collect();
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].0, "C1");
            assert_eq!(found[0].1[0]["ts"], "1.000001");
        }
    }
}
