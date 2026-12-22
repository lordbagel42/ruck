//! Messages in a list that is not their conversation: pins, search results and the like.

use std::sync::Arc;

use rune::{Align, Cursor, El, Tx, col, el, row, text};
use rustc_hash::FxHashMap;
use serde_json::{Value, json};
use taut_slack::model::Message;
use taut_slack::{Id, Ts};

use crate::icons::Icon;
use crate::messages::body;
use crate::plugin_ui::blurred;
use crate::state::State;
use crate::{search, theme, ui};
use taut_plugins::Blur;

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

/// The first line of a message, with a mark where more follows.
pub fn first_line(s: &State, message: &Message) -> String {
    let all = body::plain(s, &message.body);
    let mut lines = all.lines().map(str::trim).filter(|line| !line.is_empty());
    match (lines.next(), lines.next()) {
        (Some(first), Some(_)) => format!("{first}…"),
        (Some(first), None) => first.to_owned(),
        _ => words(s, message),
    }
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

/// A line of a list that takes the sidebar's place: what it is, who said what, and when.
pub struct Line<'a> {
    pub key: String,
    /// What happened and where, such as "Mention in #general".
    pub head: Vec<El>,
    pub user: Option<&'a Id>,
    /// A second person, whose picture lies over the first one.
    pub other: Option<&'a Id>,
    /// What the text answers.
    pub root: Option<String>,
    /// A mark on the picture, such as the emoji of a reaction.
    pub mark: Option<El>,
    pub name: String,
    pub text: String,
    /// A message whose words follow the text.
    pub said: Option<&'a Message>,
    pub when: String,
    pub unread: bool,
    /// Draws the words as strong as those of an unread line.
    pub strong: bool,
    /// How many times it names the user. Without any, an unread line has a dot.
    pub count: u32,
    pub selected: bool,
    pub blur: Blur,
}

impl Line<'_> {
    pub fn view(self, s: &State) -> El {
        let chrome = s.prefs.chrome();
        let ink = if self.unread {
            chrome.strong
        } else {
            chrome.text
        };
        let user = self.user.and_then(|user| s.store().user(user).cloned());
        let other = self.other.and_then(|user| s.store().user(user).cloned());
        let photo = el().size(36.0, 36.0).child(ui::avatar(
            &s.pictures,
            user.as_deref(),
            if other.is_some() { 24.0 } else { 36.0 },
        ));
        let photo = photo
            .children(other.map(|other| {
                el().size(28.0, 28.0)
                    .center()
                    .radius(7.0)
                    .fill(chrome.sidebar)
                    .child(ui::avatar(&s.pictures, Some(&other), 24.0))
                    .pin(None, None, Some(-2.0), Some(-2.0))
            }))
            .children(self.mark.map(|mark| {
                el().size(20.0, 20.0)
                    .center()
                    .radius(6.0)
                    .fill(chrome.sidebar)
                    .child(mark)
                    .pin(None, None, Some(-5.0), Some(-5.0))
            }));
        let head = row()
            .w_full()
            .h(20.0)
            .gap(6.0)
            .center_y()
            .child(
                row().grow(1.0).shrink().gap(5.0).center_y().children(
                    self.head
                        .into_iter()
                        .map(|part| blurred(part, self.blur.name)),
                ),
            )
            .child(
                text(self.when)
                    .font(if self.unread {
                        theme::LABEL_BOLD
                    } else {
                        theme::LABEL
                    })
                    .color(ink),
            )
            .children(self.unread.then(|| {
                if self.count > 0 {
                    ui::badge(s, self.count)
                } else {
                    el().size(12.0, 12.0).radius(6.0).fill(chrome.badge)
                }
            }));
        let words_ink = if self.strong { chrome.strong } else { ink };
        let words = match self.said {
            Some(message) => {
                let paint = body::Paint {
                    color: words_ink,
                    jumbo: false,
                    ..body::Paint::default()
                };
                body::preview(s, &self.text, &message.body, paint)
            }
            None => body::line(s, &self.text, theme::BODY, words_ink)
                .wrap()
                .max_lines(2),
        };
        let line = col()
            .key(self.key)
            .role("link")
            .hover_group()
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .w_full()
            .px(12.0)
            .py(12.0)
            .gap(6.0)
            .border_sides([0.0, 0.0, 1.0, 0.0], chrome.edge())
            .child(head)
            .child(
                row().w_full().gap(8.0).items_start().child(photo).child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .child(blurred(
                            text(self.name)
                                .font(theme::NAME)
                                .color(chrome.strong)
                                .shrink()
                                .truncate(),
                            self.blur.name,
                        ))
                        .children(self.root.map(|root| {
                            let small = |words: &str| body::line(s, words, theme::LABEL, ink);
                            let bar = el().w(4.0).h(20.0).mr(5.0).radius(2.0).fill(chrome.text);
                            let line = row()
                                .w_full()
                                .h(24.0)
                                .gap(4.0)
                                .center_y()
                                .child(small("replied to:"))
                                .child(bar)
                                .child(small(&root).shrink().truncate());
                            blurred(line, self.blur.text)
                        }))
                        .child(blurred(words, self.blur.text)),
                ),
            );
        if self.selected {
            line.fill(chrome.edge())
        } else {
            line.hover_fill(chrome.hover())
        }
    }
}

/// A quiet part of the first line.
pub fn quiet(s: &State, label: impl Into<String>) -> El {
    head(s, label, false)
}

/// A part of the first line, which is strong while the user did not read it.
pub fn head(s: &State, label: impl Into<String>, unread: bool) -> El {
    let chrome = s.prefs.chrome();
    let (font, color) = if unread {
        (theme::LABEL_BOLD, chrome.strong)
    } else {
        (theme::LABEL, chrome.text)
    };
    text(label.into())
        .font(font)
        .color(color)
        .shrink()
        .truncate()
}

/// Tabs over a list in the sidebar's place.
pub fn tab(s: &State, key: &'static str, icon: Option<Icon>, label: &str, here: bool) -> El {
    let chrome = s.prefs.chrome();
    let color = if here { chrome.strong } else { chrome.text };
    row()
        .key(key)
        .role("tab")
        .label(label)
        .focus_selected(here)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .h(36.0)
        .px(8.0)
        .gap(4.0)
        .center_y()
        .hover_fill(chrome.hover())
        .children(icon.map(|icon| icon.el(15.0, color)))
        .child(
            text(label)
                .font(theme::LABEL_BOLD)
                .color(color)
                .shrink()
                .truncate(),
        )
        .children(here.then(|| {
            el().h(2.0)
                .fill(chrome.badge)
                .pin(Some(0.0), None, Some(0.0), Some(0.0))
        }))
}

pub fn tabs(s: &State, tabs: impl IntoIterator<Item = El>) -> El {
    row()
        .role("tablist")
        .focus_group()
        .w_full()
        .h(37.0)
        .px(8.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], s.prefs.chrome().edge())
        .children(tabs)
}

/// What a list in the sidebar's place shows without lines.
pub fn notice(s: &State, load: &Load, icon: Icon, title: &str, detail: &str) -> El {
    let chrome = s.prefs.chrome();
    let (title, detail) = match load {
        Load::Never | Load::Now => {
            let bar = |width: f32| el().w_frac(width).h(10.0).radius(5.0).fill(chrome.edge());
            return col()
                .key("loading")
                .role("status")
                .label("Loading")
                .w_full()
                .px(16.0)
                .py(16.0)
                .gap(28.0)
                .children([0.7, 0.5, 0.8, 0.6].map(|width| {
                    row()
                        .w_full()
                        .gap(8.0)
                        .child(el().size(36.0, 36.0).radius(8.0).fill(chrome.edge()))
                        .child(
                            col()
                                .grow(1.0)
                                .py(4.0)
                                .gap(10.0)
                                .child(bar(0.3))
                                .child(bar(width)),
                        )
                }));
        }
        Load::Failed(error) => ("This did not load", error.as_str()),
        Load::Done => (title, detail),
    };
    col()
        .w_full()
        .items_center()
        .gap(6.0)
        .px(32.0)
        .py(64.0)
        .child(icon.el(36.0, chrome.text).mb(8.0))
        .child(text(title).font(theme::NAME).color(chrome.strong))
        .child(
            text(detail)
                .font(theme::LABEL)
                .color(chrome.text)
                .align(Align::Center)
                .wrap(),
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

/// The message, where it has words to show and not only files.
pub fn said(message: Option<&Message>) -> Option<&Message> {
    message.filter(|message| !message.body.is_empty())
}

/// The text of a message on one line.
pub fn words(s: &State, message: &Message) -> String {
    let words = body::plain(s, &message.body).replace('\n', " ");
    match message.files.first() {
        Some(file) if words.trim().is_empty() => format!("Shared a file: {}", file.label()),
        _ => words,
    }
}

/// `#general`, or the names of the people in a direct message.
pub fn place(s: &State, channel: &Id) -> String {
    let direct = s.store().channel(channel).is_some_and(|one| one.is_dm());
    let name = s.channel_name(channel);
    if direct {
        format!("a message with {name}")
    } else {
        format!("#{name}")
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
