//! Finds words in a thread, as the button in its header does in Slack.

use std::ops::Range;

use rune::{Align, Color, El, Key, KeyEvent, TextEdit, Tx, col, row, text, text_input};
use taut_slack::Ts;

use super::{Goal, Spot, body};
use crate::icons::Icon;
use crate::state::{Pane, State};
use crate::{theme, ui};

const FIELD: &str = "thread-find";

#[derive(Default)]
pub struct Find {
    /// The thread that the bar is open in.
    spot: Option<Spot>,
    query: TextEdit,
    /// The messages with the words, the newest first.
    found: Vec<Ts>,
    /// The message that the reader is at.
    at: usize,
    /// The version of the replies that were looked through.
    version: u64,
}

impl Find {
    fn is_in(&self, spot: &Spot) -> bool {
        self.spot.as_ref() == Some(spot)
    }

    /// The words to mark in a message, and their colour.
    pub fn marks(&self, spot: &Spot, ts: Ts) -> Option<(&str, Color)> {
        let place = self.found.iter().position(|found| *found == ts)?;
        self.is_in(spot).then(|| {
            let color = if place == self.at {
                theme::found_here()
            } else {
                theme::found()
            };
            (&*self.query.text, color)
        })
    }
}

/// Opens the bar, and closes it again.
pub fn button(s: &State, spot: &Spot) -> El {
    let on = s.messages.find.is_in(spot);
    let spot = spot.clone();
    ui::icon_button("thread-search", "Search in thread", Icon::Search)
        .checked(on)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            if s.messages.find.is_in(&spot) {
                return close(s);
            }
            s.messages.find = Find {
                spot: Some(spot.clone()),
                ..Find::default()
            };
            tx.focus_when_shown(FIELD, false);
        })
}

/// For a snapshot: the bar in the open thread, with words in it.
pub fn scene(s: &mut State, words: &str, tx: &mut Tx) {
    let Some(Pane::Thread { channel, root }) = s.pane.clone() else {
        return;
    };
    s.messages.find = Find {
        spot: Some(Spot::new(s, &channel, Some(root))),
        query: TextEdit::new(words),
        ..Find::default()
    };
    look(s, tx);
}

fn close(s: &mut State) {
    s.messages.find = Find::default();
}

/// The bar over the messages of the thread.
pub fn view(s: &State, spot: &Spot) -> Option<El> {
    let find = &s.messages.find;
    if !find.is_in(spot) {
        return None;
    }
    let count = match (find.query.text.trim().is_empty(), find.found.len()) {
        (true, _) => String::new(),
        (_, 0) => "No results".to_owned(),
        (_, count) => format!("{} of {count}", find.at + 1),
    };
    let idle = find.found.is_empty();
    let step = |key: &'static str, label: &str, icon: Icon, by: isize| {
        ui::icon_button(key, label, icon)
            .disabled(idle)
            .opacity(if idle { 0.4 } else { 1.0 })
            .on_press(move |s: &mut State, tx: &mut Tx| go(s, by, tx))
    };
    let field = text_input(&find.query, theme::BODY)
        .key(FIELD)
        .label("Search in thread")
        .single_line()
        .no_focus_ring()
        .placeholder("Search in thread", theme::faint())
        .color(theme::text())
        .w_full()
        .h(28.0)
        .pl(8.0)
        .pr(80.0)
        .align_y(Align::Center)
        .on_edit(|s: &mut State| &mut s.messages.find.query)
        .on_input_change(|s: &mut State, tx: &mut Tx| look(s, tx))
        .on_input_key(|s: &mut State, event: &KeyEvent, tx: &mut Tx| {
            match event.key {
                Key::Escape => close(s),
                Key::Enter => go(s, if event.mods.shift { -1 } else { 1 }, tx),
                _ => return false,
            }
            true
        });
    let count = text(count)
        .font(theme::LABEL)
        .color(theme::faint())
        .align_y(Align::Center)
        .pin(None, Some(0.0), Some(12.0), Some(0.0))
        .inert();
    Some(
        row()
            .key("thread-find-bar")
            .role("search")
            .label("Find in thread")
            .pin(None, Some(8.0), Some(8.0), None)
            .w_frac(0.33)
            .min_w(300.0)
            .px(8.0)
            .py(4.0)
            .gap(4.0)
            .center_y()
            .radius(8.0)
            .fill(theme::bg())
            .border(1.0, theme::border())
            .shadow(4.0, 6.0, theme::shadow())
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .child(field)
                    .child(count),
            )
            .child(step("thread-find-older", "Older result", Icon::Up, 1))
            .child(step("thread-find-newer", "Newer result", Icon::Down, -1))
            .child(
                ui::icon_button("thread-find-close", "Close search", Icon::Close).on_press(close),
            ),
    )
}

/// Finds the messages for what the field has now, and goes to the newest one.
fn look(s: &mut State, tx: &mut Tx) {
    let Some(spot) = s.messages.find.spot.clone() else {
        return;
    };
    count(s, &spot);
    s.messages.find.at = 0;
    go(s, 0, tx);
}

/// Counts again when the replies changed. The reader stays at the same message.
pub fn poll(s: &mut State) -> bool {
    let Some(spot) = s.messages.find.spot.clone() else {
        return false;
    };
    // Only what is loaded can be searched, so the rest follows page by page.
    if let Some(root) = spot
        .thread
        .filter(|_| !s.messages.find.query.text.trim().is_empty())
    {
        let pages =
            [true, false].map(|newer| s.store_mut().load_replies(&spot.channel, root, newer));
        for page in pages {
            s.send(page);
        }
    }
    let version = super::timeline(&s.store(), &spot).map_or(0, |thread| thread.version);
    if version == s.messages.find.version {
        return false;
    }
    let here = s.messages.find.found.get(s.messages.find.at).copied();
    count(s, &spot);
    let find = &mut s.messages.find;
    find.at = find
        .found
        .iter()
        .position(|ts| Some(*ts) == here)
        .unwrap_or(0);
    true
}

fn count(s: &mut State, spot: &Spot) {
    let (found, version) = {
        let query = &s.messages.find.query.text;
        let store = s.store();
        let thread = super::timeline(&store, spot);
        let messages = thread.map_or(&[][..], |thread| &thread.messages);
        let has = |words: String| !places(query, &words).is_empty();
        let fits = messages
            .iter()
            .rev()
            .filter(|message| !message.is_deleted() && has(body::plain(s, &message.body)));
        let found: Vec<Ts> = fits.map(|message| message.ts).collect();
        (found, thread.map_or(0, |thread| thread.version))
    };
    let find = &mut s.messages.find;
    (find.found, find.version) = (found, version);
}

/// Goes to an older or a newer message with the words. The first follows after the last.
fn go(s: &mut State, by: isize, tx: &mut Tx) {
    let find = &mut s.messages.find;
    let (Some(spot), count) = (find.spot.clone(), find.found.len() as isize) else {
        return;
    };
    if count > 0 {
        find.at = (find.at as isize + by).rem_euclid(count) as usize;
        let ts = find.found[find.at];
        super::seek(s, &spot, Goal::Message { ts, mark: false }, tx);
    }
}

/// Where the words are in a text, in capital or small letters.
pub fn places(query: &str, text: &str) -> Vec<Range<usize>> {
    let wanted: Vec<char> = query.trim().chars().flat_map(char::to_lowercase).collect();
    let mut out: Vec<Range<usize>> = Vec::new();
    if wanted.is_empty() {
        return out;
    }
    for (start, _) in text.char_indices() {
        if out.last().is_some_and(|last| start < last.end) {
            continue;
        }
        let mut left = &wanted[..];
        for (at, letter) in text[start..].char_indices() {
            let small: Vec<char> = letter.to_lowercase().collect();
            let Some(rest) = left.strip_prefix(&small[..]) else {
                break;
            };
            left = rest;
            if left.is_empty() {
                out.push(start..start + at + letter.len_utf8());
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn words_are_found_in_any_letters() {
        let find = |query, text| super::places(query, text);
        assert_eq!(find("ab", "xABab aB"), [1..3, 3..5, 6..8]);
        assert_eq!(find("aa", "aaaaa"), [0..2, 2..4]);
        // The small letter has another length than the capital one.
        assert_eq!(find("i\u{307}s", "\u{130}s \u{130}s"), [0..3, 4..7]);
        assert_eq!(find("grüße", "GRÜßE, Grüße!"), [0..7, 9..16]);
        assert!(find(" ", "a b").is_empty() && find("abc", "ab").is_empty());
    }
}
