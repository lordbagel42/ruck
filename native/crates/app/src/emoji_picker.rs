//! Picks an emoji for a reaction, for the message box or for the status.

use std::borrow::Cow;
use std::ops::Range;

use rune::{
    Align, Cursor, Cx, El, Key, KeyEvent, ScrollSpec, Side, TextEdit, Tx, col, el, row, spacer,
    text, text_input,
};
use taut_slack::store::rank;
use taut_slack::{Id, Store, Ts, emoji};

use crate::icons::Icon;
use crate::messages::body;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::{composer, profile, theme, ui};

/// How many emoji are in one row.
const COLUMNS: usize = 9;
const CELL: [f32; 2] = [36.0, 32.0];
const HEADING: f32 = 28.0;
const FREQUENT: usize = COLUMNS * 3;
const CUSTOM: &str = "Custom";

/// Where the picked emoji goes.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Target {
    #[default]
    Composer,
    Reaction {
        channel: Id,
        ts: Ts,
    },
    Status,
    /// The mark of a section of the sidebar.
    Section,
}

enum Line {
    Heading(&'static str),
    /// A part of [`Ui::names`].
    Emoji(Range<usize>),
}

#[derive(Default)]
pub struct Ui {
    pub target: Target,
    /// The key of the button that opened it.
    pub anchor: String,
    query: TextEdit,
    lines: Vec<Line>,
    /// Every emoji that the list shows, in order.
    names: Vec<String>,
    /// Counts the times that the lines changed.
    version: u64,
    /// The emoji that Enter picks.
    active: Option<usize>,
    /// Whether the arrow keys left the search field for the emoji.
    walks: bool,
    /// The first line in view, which decides the current category.
    top: usize,
    tones: bool,
}

/// The categories, with their names and icons as Slack shows them.
const CATEGORIES: [(&str, &str, Icon); 8] = [
    ("Smileys & Emotion", "Smileys & people", Icon::Smile),
    ("Animals & Nature", "Animals & nature", Icon::Leaf),
    ("Food & Drink", "Food & drink", Icon::Cup),
    ("Travel & Places", "Travel & places", Icon::Plane),
    ("Activities", "Activities", Icon::Ball),
    ("Objects", "Objects", Icon::Bulb),
    ("Symbols", "Symbols", Icon::Heart),
    ("Flags", "Flags", Icon::Flag),
];

pub fn open(s: &mut State, target: Target, anchor: impl Into<String>, tx: &mut Tx) {
    tx.instant();
    s.emoji_picker = Ui {
        target,
        anchor: anchor.into(),
        version: s.emoji_picker.version,
        ..Ui::default()
    };
    list(s);
    overlay::push(s, Overlay::EmojiPicker);
}

/// Whether the button with this key has the picker open.
pub fn is_open(s: &State, key: &str) -> bool {
    matches!(s.overlay, Some(Overlay::EmojiPicker)) && s.emoji_picker.anchor == key
}

/// The user's most used emoji, the most used first.
pub fn frequent(store: &Store, limit: usize) -> Vec<String> {
    let mut used: Vec<(u32, &str)> = store
        .emoji_use
        .iter()
        .map(|(name, count)| (*count, name.as_str()))
        .filter(|(_, name)| exists(store, name))
        .collect();
    used.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(b.1)));
    let mut names: Vec<String> = used.into_iter().map(|(_, name)| name.to_owned()).collect();
    for usual in [
        "+1",
        "tada",
        "heart",
        "joy",
        "eyes",
        "white_check_mark",
        "raised_hands",
    ] {
        if names.len() >= limit.min(7) {
            break;
        }
        if !names.iter().any(|name| emoji::split_tone(name).0 == usual) {
            names.push(usual.to_owned());
        }
    }
    names.truncate(limit);
    names
}

fn exists(store: &Store, name: &str) -> bool {
    emoji::get(emoji::split_tone(name).0).is_some() || store.emoji.contains_key(name)
}

/// The emoji whose names fit, the best first.
pub fn find(store: &Store, query: &str, limit: usize) -> Vec<String> {
    let query = query
        .trim()
        .trim_matches(':')
        .to_lowercase()
        .replace(' ', "_");
    let mut found: Vec<(u8, bool, usize, &str)> = Vec::new();
    let used = |name: &str| store.emoji_use.contains_key(name);
    for standard in emoji::all() {
        let best = standard
            .names
            .iter()
            .filter_map(|name| Some((rank(name, &query)?, *name)));
        if let Some((rank, name)) = best.min_by_key(|(rank, name)| (*rank, name.len())) {
            found.push((
                rank,
                !used(standard.names[0]),
                name.len(),
                standard.names[0],
            ));
        }
    }
    for name in store.emoji.keys() {
        // The names of custom emoji often have no word breaks.
        let rank = rank(name, &query).or_else(|| name.contains(&query).then_some(4));
        if let Some(rank) = rank {
            found.push((rank, !used(name), name.len(), name));
        }
    }
    let limit = limit.min(found.len());
    if limit == 0 {
        return Vec::new();
    }
    if limit < found.len() {
        found.select_nth_unstable(limit);
        found.truncate(limit);
    }
    found.sort_unstable();
    found
        .into_iter()
        .map(|(.., name)| name.to_owned())
        .collect()
}

/// Lays the emoji out in lines, for the current search.
fn list(s: &mut State) {
    let query = s.emoji_picker.query.text.trim().to_owned();
    let mut names = Vec::new();
    let mut lines = Vec::new();
    {
        let store = s.store();
        let mut section = |title, found: &mut dyn Iterator<Item = String>| {
            let from = names.len();
            names.extend(found);
            if names.len() > from {
                lines.push(Line::Heading(title));
                let starts = (from..names.len()).step_by(COLUMNS);
                lines.extend(starts.map(|at| Line::Emoji(at..(at + COLUMNS).min(names.len()))));
            }
        };
        if query.is_empty() {
            section(
                "Frequently used",
                &mut frequent(&store, FREQUENT).into_iter(),
            );
            for (category, title, _) in CATEGORIES {
                let all = emoji::all().iter().filter(|emoji| {
                    // Slack has one category for these two.
                    emoji.category == category
                        || (category == "Smileys & Emotion" && emoji.category == "People & Body")
                });
                let toned =
                    |emoji: &emoji::Emoji| emoji::with_tone(emoji.names[0], store.skin_tone);
                section(title, &mut all.map(toned));
            }
            let mut custom: Vec<&str> = store.emoji.keys().map(|name| &**name).collect();
            custom.sort_unstable();
            section(CUSTOM, &mut custom.into_iter().map(str::to_owned));
        } else {
            let tone = store.skin_tone;
            let found = find(&store, &query, 300).into_iter();
            section(
                "Search results",
                &mut found.map(|name| emoji::with_tone(&name, tone)),
            );
        }
    }
    let ui = &mut s.emoji_picker;
    ui.active = (!query.is_empty() && !names.is_empty()).then_some(0);
    ui.walks = false;
    ui.top = 0;
    ui.names = names;
    ui.lines = lines;
    ui.version += 1;
}

fn pick(s: &mut State, at: usize, tx: &mut Tx) {
    let Some(name) = s.emoji_picker.names.get(at).cloned() else {
        return;
    };
    let target = s.emoji_picker.target.clone();
    // Shift keeps the picker open for more, as in Slack.
    let once = matches!(target, Target::Status | Target::Section);
    let stay = tx.mods().shift && !once;
    if !stay {
        overlay::close(s, tx);
    }
    *s.store_mut().emoji_use.entry(name.clone()).or_default() += 1;
    match target {
        Target::Composer => composer::insert_emoji(s, &name, stay, tx),
        Target::Reaction { channel, ts } => {
            let done = {
                let store = s.store();
                let message = store.message(&channel, ts);
                message.is_some_and(|message| {
                    let mut reactions = message.reactions.iter();
                    reactions.any(|r| *r.name == *name && r.users.contains(&store.me))
                })
            };
            // The picker only adds. A press on the reaction itself removes it.
            if !done {
                s.react(&channel, ts, &name);
            }
        }
        Target::Status => profile::set_status_emoji(s, name),
        Target::Section => s.sections.emoji = name,
    }
}

fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let ui = &mut s.emoji_picker;
    if event.mods.cmd || event.mods.alt || ui.names.is_empty() {
        return false;
    }
    let sideways = ui.walks || ui.query.text.is_empty();
    let last = ui.names.len() - 1;
    let next = match (&event.key, ui.active) {
        (Key::Enter, Some(at)) => {
            pick(s, at, tx);
            return true;
        }
        (Key::Tab, _) if ui.query.text.is_empty() => {
            let now = category(ui);
            let titles: Vec<&'static str> = headings(ui).map(|(_, title)| title).collect();
            let at = titles.iter().position(|title| *title == now).unwrap_or(0);
            let step = if event.mods.shift {
                titles.len() - 1
            } else {
                1
            };
            jump(s, titles[(at + step) % titles.len()], tx);
            return true;
        }
        (Key::Down | Key::Right | Key::Left | Key::Up, None) => 0,
        (Key::Right, Some(at)) if sideways => (at + 1).min(last),
        (Key::Left, Some(at)) if sideways => at.saturating_sub(1),
        (Key::Down, Some(at)) => vertical(ui, at, 1),
        (Key::Up, Some(at)) => vertical(ui, at, -1),
        _ => return false,
    };
    ui.walks = true;
    ui.active = Some(next);
    let line = ui
        .lines
        .iter()
        .position(|line| matches!(line, Line::Emoji(range) if range.contains(&next)));
    if let Some(line) = line {
        // The first line of a category shows its title too.
        let titled = line > 0 && matches!(ui.lines[line - 1], Line::Heading(_));
        if titled {
            tx.scroll_into_view_in("emoji-list", format!("line-{}", line - 1));
        }
        tx.scroll_into_view_in("emoji-list", format!("line-{line}"));
    }
    true
}

/// The emoji above or below another one, over the titles between them.
fn vertical(ui: &Ui, at: usize, step: isize) -> usize {
    let rows: Vec<&Range<usize>> = ui
        .lines
        .iter()
        .filter_map(|line| match line {
            Line::Emoji(range) => Some(range),
            Line::Heading(_) => None,
        })
        .collect();
    let Some(line) = rows.iter().position(|range| range.contains(&at)) else {
        return 0;
    };
    let column = at - rows[line].start;
    match line
        .checked_add_signed(step)
        .and_then(|line| rows.get(line))
    {
        Some(range) => (range.start + column).min(range.end - 1),
        None => at,
    }
}

fn headings(ui: &Ui) -> impl Iterator<Item = (usize, &'static str)> + '_ {
    ui.lines
        .iter()
        .enumerate()
        .filter_map(|(at, line)| match line {
            Line::Heading(title) => Some((at, *title)),
            Line::Emoji(_) => None,
        })
}

/// The category at the top of the view.
fn category(ui: &Ui) -> &'static str {
    let before = headings(ui).take_while(|(at, _)| *at <= ui.top);
    before.last().map_or("", |(_, title)| title)
}

fn jump(s: &mut State, title: &str, tx: &mut Tx) {
    let ui = &mut s.emoji_picker;
    let mut y = 0.0;
    let mut to = None;
    for (at, line) in ui.lines.iter().enumerate() {
        match line {
            Line::Heading(known) if *known == title => {
                to = Some(at);
                break;
            }
            Line::Heading(_) => y += HEADING,
            Line::Emoji(_) => y += CELL[1],
        }
    }
    if let Some(at) = to {
        ui.top = at;
        ui.active = None;
        ui.walks = false;
        tx.scroll_to_instant("emoji-list", 0.0, y);
    }
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let ui = &s.emoji_picker;
    let picker = ui::surface(col())
        .key("emoji-picker")
        .role("dialog")
        .label("Emoji picker");
    let picker = if ui.anchor.is_empty() || cx.layout(&ui.anchor).is_none() {
        let [x, y] = s.menus.place();
        picker.anchored_rect([x, y, 1.0, 1.0], Side::Bottom, Align::Start, 4.0)
    } else {
        picker.anchored(ui.anchor.clone(), Side::Top, Align::Start, 4.0)
    };
    picker
        .modal_tx(true, overlay::close)
        .w(352.0)
        .h(440.0)
        .radius(8.0)
        .fill(theme::bg())
        .clip_rounded(8.0)
        .child(tabs(ui))
        .child(search(s))
        .child(grid(s))
        .child(footer(s))
}

fn tabs(ui: &Ui) -> El {
    let now = category(ui);
    let searching = !ui.query.text.is_empty();
    let tab = |title: &'static str, icon: Icon| {
        let on = !searching && now == title;
        let bar = el()
            .pin(Some(4.0), None, Some(4.0), Some(0.0))
            .h(2.0)
            .radius(1.0)
            .fill(if on { theme::link() } else { theme::CLEAR });
        el().key(title)
            .role("tab")
            .label(title)
            .help(title)
            .a11y_selected(on)
            .cursor(Cursor::Pointer)
            .grow(1.0)
            .h(36.0)
            .center()
            .hover_fill(theme::hover())
            .child(icon.el(17.0, if on { theme::text() } else { theme::muted() }))
            .child(bar)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                if !s.emoji_picker.query.text.is_empty() {
                    s.emoji_picker.query = TextEdit::default();
                    list(s);
                }
                jump(s, title, tx);
                tx.focus("emoji-search", false);
            })
    };
    row()
        .key("emoji-tabs")
        .role("tablist")
        .w_full()
        .px(6.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(tab("Frequently used", Icon::Clock))
        .children(CATEGORIES.map(|(_, title, icon)| tab(title, icon)))
        .child(tab(CUSTOM, Icon::Slack))
}

fn search(s: &State) -> El {
    let active = s.emoji_picker.active.map(|at| format!("emoji-{at}"));
    el().w_full()
        .px(16.0)
        .pt(12.0)
        .pb(7.0)
        .child(
            text_input(&s.emoji_picker.query, theme::BODY)
                .key("emoji-search")
                .label("Search all emoji")
                .autofocus()
                .single_line()
                .active_descendant(active.unwrap_or_default())
                .color(theme::text())
                .placeholder("Search all emoji", theme::faint())
                .w_full()
                .h(36.0)
                .pl(36.0)
                .pr(12.0)
                .align_y(Align::Center)
                .radius(8.0)
                .fill(theme::bg())
                .border(1.0, theme::input_edge())
                .focus_ring(2.0, -1.0, theme::link())
                .focus_ring_always()
                .on_edit_opt(|s: &mut State| Some(&mut s.emoji_picker.query))
                .on_input_change(|s: &mut State, tx: &mut Tx| {
                    list(s);
                    tx.scroll_to_instant("emoji-list", 0.0, 0.0);
                })
                .on_input_key(on_key),
        )
        .child(
            el().pin(Some(26.0), Some(12.0), None, None)
                .h(36.0)
                .center()
                .child(Icon::Search.el(16.0, theme::muted())),
        )
}

fn grid(s: &State) -> El {
    let ui = &s.emoji_picker;
    if ui.lines.is_empty() {
        return col()
            .key("emoji-none")
            .w_full()
            .grow(1.0)
            .center()
            .gap(8.0)
            .child(
                text("No emoji found")
                    .font(theme::BODY_BOLD)
                    .color(theme::text()),
            )
            .child(
                text("Try another word.")
                    .font(theme::LABEL)
                    .color(theme::muted()),
            );
    }
    let list = col()
        .key("emoji-rows")
        .w_full()
        .virtual_rows(
            ui.lines.len(),
            CELL[1],
            |_: &State, at| Cow::Owned(format!("line-{at}")),
            line,
        )
        .virtual_row_heights(|s: &State, at| match s.emoji_picker.lines.get(at) {
            Some(Line::Heading(_)) => HEADING,
            _ => CELL[1],
        })
        .virtual_row_heights_version(ui.version)
        .virtual_rows_version(ui.version)
        .on_visible_rows(|s: &mut State, rows| {
            let before = category(&s.emoji_picker);
            // A title that is half out of view still counts.
            s.emoji_picker.top = rows.start;
            before != category(&s.emoji_picker)
        });
    col()
        .key("emoji-list")
        .role("grid")
        .label("Emoji")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(list)
}

fn line(s: &State, at: usize) -> El {
    let ui = &s.emoji_picker;
    match ui.lines.get(at) {
        Some(Line::Heading(title)) => row()
            .w_full()
            .h(HEADING)
            .px(16.0)
            .center_y()
            .child(text(*title).font(theme::LABEL_BOLD).color(theme::muted())),
        Some(Line::Emoji(range)) => row()
            .w_full()
            .h(CELL[1])
            .px(14.0)
            .children(range.clone().map(|at| cell(s, at))),
        None => row(),
    }
}

fn cell(s: &State, at: usize) -> El {
    let ui = &s.emoji_picker;
    let name = &ui.names[at];
    let color = theme::PASTELS[at % theme::PASTELS.len()];
    let cell = el()
        .key(format!("emoji-{at}"))
        .role("gridcell")
        .label(format!(":{name}:"))
        .cursor(Cursor::Pointer)
        .size(CELL[0], CELL[1])
        .center()
        .radius(6.0)
        .child(body::emoji(s, name, 22.0))
        .on_pointer_move(move |s: &mut State, _| s.emoji_picker.active = Some(at))
        .on_press(move |s: &mut State, tx: &mut Tx| pick(s, at, tx));
    if ui.active == Some(at) {
        cell.fill(color)
    } else {
        cell
    }
}

fn footer(s: &State) -> El {
    let ui = &s.emoji_picker;
    let line = row()
        .key("emoji-footer")
        .w_full()
        .h(56.0)
        .px(16.0)
        .gap(10.0)
        .center_y()
        .fill(theme::raised())
        .border_sides([1.0, 0.0, 0.0, 0.0], theme::border());
    if ui.tones {
        let now = s.store().skin_tone;
        return line
            .child(
                text("Skin tone")
                    .font(theme::LABEL_BOLD)
                    .color(theme::muted()),
            )
            .child(spacer())
            .children((1..=6).map(|tone| {
                let hand = emoji::with_tone("raised_hand", tone);
                let on = tone == now.max(1);
                el().key(format!("tone-{tone}"))
                    .role("radio")
                    .label(format!("Skin tone {tone}"))
                    .checked(on)
                    .focusable(true)
                    .press_on_return()
                    .cursor(Cursor::Pointer)
                    .size(34.0, 34.0)
                    .center()
                    .radius(6.0)
                    .fill(if on { theme::selected() } else { theme::CLEAR })
                    .hover(theme::hover())
                    .child(body::emoji(s, &hand, 22.0))
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        set_tone(s, tone);
                        tx.focus("emoji-search", false);
                    })
            }));
    }
    let shown = ui.active.and_then(|at| ui.names.get(at));
    let line = match shown {
        Some(name) => {
            let bare = emoji::split_tone(name).0;
            let others = emoji::get(bare).map(|emoji| {
                let names = emoji.names.iter().filter(|other| **other != bare);
                names
                    .map(|name| format!(":{name}:"))
                    .collect::<Vec<_>>()
                    .join(" ")
            });
            line.child(body::emoji(s, name, 30.0)).child(
                col()
                    .shrink()
                    .child(
                        text(format!(":{bare}:"))
                            .font(theme::LABEL_BOLD)
                            .color(theme::text())
                            .truncate(),
                    )
                    .children(others.filter(|others| !others.is_empty()).map(|others| {
                        text(others)
                            .font(theme::SMALL)
                            .color(theme::muted())
                            .truncate()
                    })),
            )
        }
        None => line.child(
            text("Pick an emoji")
                .font(theme::BODY_BOLD)
                .color(theme::muted()),
        ),
    };
    let hand = emoji::with_tone("raised_hand", s.store().skin_tone);
    line.child(spacer()).child(
        el().key("emoji-tone")
            .role("button")
            .label("Choose a skin tone")
            .help("Choose a skin tone")
            .help_above()
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .size(34.0, 34.0)
            .center()
            .radius(6.0)
            .hover_fill(theme::hover())
            .child(body::emoji(s, &hand, 22.0))
            .on_press(|s: &mut State, _: &mut Tx| s.emoji_picker.tones = true),
    )
}

fn set_tone(s: &mut State, tone: u8) {
    s.emoji_picker.tones = false;
    let cmd = s.store_mut().set_skin_tone(tone);
    s.send(cmd);
    let top = s.emoji_picker.top;
    list(s);
    s.emoji_picker.top = top;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_best_name_comes_first() {
        let mut store = Store::default();
        store
            .emoji
            .insert("tada-dino".into(), "https://e/t.png".into());
        store
            .emoji
            .insert("my-tada".into(), "https://e/m.png".into());
        assert_eq!(
            find(&store, ":tada", 5)[..3],
            ["tada", "tada-dino", "my-tada"]
        );
        // The second name of an emoji finds it by its first.
        assert_eq!(find(&store, "satisfied", 5), ["laughing"]);
        assert_eq!(find(&store, "thumbs", 1), ["+1"]);
        assert_eq!(find(&store, "dino", 1), ["tada-dino"]);
        assert!(find(&store, "zzzz", 5).is_empty());
    }

    #[test]
    fn arrows_keep_the_column() {
        let ui = Ui {
            lines: vec![
                Line::Heading("a"),
                Line::Emoji(0..9),
                Line::Emoji(9..11),
                Line::Heading("b"),
                Line::Emoji(11..20),
            ],
            ..Ui::default()
        };
        assert_eq!(vertical(&ui, 4, 1), 10);
        assert_eq!(vertical(&ui, 10, 1), 12);
        assert_eq!(vertical(&ui, 12, -1), 10);
        assert_eq!(vertical(&ui, 3, -1), 3);
        assert_eq!(vertical(&ui, 19, 1), 19);
    }
}
