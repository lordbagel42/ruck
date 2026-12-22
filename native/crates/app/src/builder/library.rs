//! The window that chooses how a workflow starts, or the next step.

use std::rc::Rc;

use rune::{Align, Color, Cursor, El, Key, KeyEvent, TextEdit, Tx, col, el, row, text, text_input};

use super::flow::{Function, GATHER, REPEAT};
use super::{Window, branch, close, form, page, repeat, shade, show, start};
use crate::icons::Icon;
use crate::state::State;
use crate::workflows::words;
use crate::{theme, ui};

/// The steps that people use most.
const QUICK: [&str; 5] = [REPEAT, "send_message", "open_form", "case_step", "send_dm"];

/// Slack's groups of steps for a purpose, with the categories that they show.
const COLLECTIONS: [(&str, &[&str]); 9] = [
    ("Sales", &["Channels", "Messages"]),
    ("Meetings", &["Canvas", "Channels", "Messages"]),
    ("Customer support", &["Channels", "Messages"]),
    ("Data management", &["Forms", "Lists"]),
    ("Developer tools", &["Channels", "Lists", "Messages"]),
    ("Project management", &["Canvas", "Forms", "Lists"]),
    ("Document management", &["Canvas", "Lists"]),
    ("Business operations", &["Channels", "Forms", "User Groups"]),
    ("Communication", &["Channels", "Messages"]),
];
/// How many steps of a category a collection shows, and how many collections stand in a row.
const FEW: usize = 3;
const PURPLE: u32 = 0xbc_80_ce;

#[derive(Default)]
pub struct Ui {
    /// The step that the new one comes after. `None` chooses an event.
    after: Option<String>,
    category: Option<String>,
    /// Whether all collections show, and which one is open.
    all: bool,
    collection: Option<usize>,
    query: TextEdit,
    at: usize,
}

/// Something to choose: an event, or a step.
#[derive(Clone)]
enum Entry {
    Event(usize),
    Step(Rc<Function>),
}

pub fn events(s: &mut State, tx: &mut Tx) {
    s.builder.library = Ui::default();
    show(s, Window::Library, tx);
    tx.focus_when_shown("library-search", false);
}

pub fn steps(s: &mut State, after: &str, tx: &mut Tx) {
    s.builder.library = Ui {
        after: Some(after.to_owned()),
        ..Ui::default()
    };
    show(s, Window::Library, tx);
    tx.focus_when_shown("library-search", false);
}

/// Back to the library from the window of what the user chose there.
pub fn back(s: &mut State, tx: &mut Tx) {
    crate::composer::take_note(s);
    show(s, Window::Library, tx);
}

/// Opens the window of a new step by its name in Slack.
pub fn add(s: &mut State, name: &str, after: &str, tx: &mut Tx) {
    let mut known = s.builder.functions.iter();
    let found = known.find(|one| one.name == name).cloned();
    if let Some(function) = found {
        s.builder.library.after = Some(after.to_owned());
        begin(s, &function, None, tx);
    }
}

fn begin(s: &mut State, function: &Rc<Function>, back: Option<crate::overlay::Run>, tx: &mut Tx) {
    let after = s.builder.library.after.clone().unwrap_or_default();
    match &*function.name {
        "case_step" => branch::begin(s, &after, tx),
        REPEAT => repeat::begin(s, function, &after, back, tx),
        GATHER => repeat::begin_gather(s, function, &after, back, tx),
        _ => form::begin(s, function, &after, back, tx),
    }
}

/// Why the user cannot choose this one here.
fn blocked(s: &State, entry: &Entry) -> Option<&'static str> {
    let Entry::Step(function) = entry else {
        return None;
    };
    let after = s.builder.library.after.as_deref()?;
    s.builder.flow.as_ref()?.refuses(&function.name, after)
}

fn choose(s: &mut State, entry: &Entry, tx: &mut Tx) {
    if blocked(s, entry).is_some() {
        return;
    }
    match entry {
        Entry::Event(at) => {
            if let Some(kind) = s.builder.starts.get(*at).cloned() {
                start::begin(s, &kind, tx);
            }
        }
        Entry::Step(function) => begin(s, function, Some(Rc::new(back)), tx),
    }
}

/// Its title, its description and its category.
fn entry_words(s: &State, entry: &Entry) -> (String, String, String) {
    match entry {
        Entry::Event(at) => {
            let kind = &s.builder.starts[*at];
            let word = |key: &str| kind[key].as_str().unwrap_or_default().to_owned();
            (word("label"), word("description"), String::new())
        }
        Entry::Step(one) => (one.title.clone(), one.about.clone(), one.category.clone()),
    }
}

fn entries(s: &State) -> Vec<Entry> {
    let ui = &s.builder.library;
    let query = ui.query.text.trim().to_lowercase();
    let mut all: Vec<Entry> = if ui.after.is_none() {
        (0..s.builder.starts.len()).map(Entry::Event).collect()
    } else {
        let functions = s.builder.functions.iter();
        functions.cloned().map(Entry::Step).collect()
    };
    if !query.is_empty() {
        all.retain(|entry| {
            let (title, about, ..) = entry_words(s, entry);
            title.to_lowercase().contains(&query) || about.to_lowercase().contains(&query)
        });
        // The ones whose title fits come first.
        all.sort_by_key(|entry| !entry_words(s, entry).0.to_lowercase().contains(&query));
        return all;
    }
    if ui.after.is_some() && ui.category.is_none() {
        let named = |name: &&str| {
            let fits = |entry: &&Entry| matches!(entry, Entry::Step(one) if one.name == **name);
            all.iter().find(fits).cloned()
        };
        return QUICK.iter().filter_map(named).collect();
    }
    if let Some(category) = &ui.category {
        all.retain(|entry| entry_words(s, entry).2 == *category);
    }
    all.sort_by_cached_key(|entry| entry_words(s, entry).0);
    all
}

fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let found = entries(s);
    if s.builder.library.query.text.is_empty() || found.is_empty() {
        return false;
    }
    let at = s.builder.library.at.min(found.len() - 1);
    let next = match event.key {
        Key::Down => (at + 1) % found.len(),
        Key::Up => (at + found.len() - 1) % found.len(),
        Key::Enter => {
            choose(s, &found[at], tx);
            return true;
        }
        _ => return false,
    };
    s.builder.library.at = next;
    tx.scroll_into_view_in("library-list", format!("library-{next}"));
    true
}

fn tab_ink(here: bool) -> Color {
    if here {
        theme::on_color()
    } else {
        theme::body()
    }
}

fn category(label: &str, sign: El, here: bool) -> El {
    let ink = tab_ink(here);
    row()
        .key(format!("library-tab-{label}"))
        .role("tab")
        .label(label.to_owned())
        .a11y_selected(here)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .h(28.0)
        .px(9.0)
        .gap(12.0)
        .center_y()
        .radius(6.0)
        .fill(if here { theme::accent() } else { theme::CLEAR })
        .child(sign)
        .child(words(label, theme::BODY, ink))
}

fn side(s: &State) -> El {
    let ui = &s.builder.library;
    let steps = ui.after.is_some();
    let hint = if steps {
        "Search steps…"
    } else {
        "Search triggers…"
    };
    let search = row()
        .w_full()
        .h(38.0)
        .pl(10.0)
        .gap(12.0)
        .center_y()
        .radius(8.0)
        .border(1.0, theme::input_edge())
        .focus_within_ring(1.0, -1.0, theme::link())
        .child(ui::glow("library-search"))
        .child(Icon::Search.el(18.0, theme::muted()))
        .child(
            text_input(&ui.query, theme::BODY)
                .key("library-search")
                .label(hint)
                .single_line()
                .no_focus_ring()
                .color(theme::text())
                .placeholder(hint, theme::muted())
                .grow(1.0)
                .shrink()
                .h(34.0)
                .align_y(Align::Center)
                .on_edit(|s: &mut State| &mut s.builder.library.query)
                .on_input_change(|s: &mut State, _: &mut Tx| s.builder.library.at = 0)
                .on_input_key(on_key),
        );
    let mut tabs = Vec::new();
    if steps {
        let turn = |to: Option<String>| {
            move |s: &mut State, _: &mut Tx| {
                let ui = &mut s.builder.library;
                *ui = Ui {
                    after: ui.after.take(),
                    category: to.clone(),
                    ..Ui::default()
                };
            }
        };
        tabs.push(
            category(
                "Discover",
                Icon::Map.el(18.0, tab_ink(ui.category.is_none())),
                ui.category.is_none(),
            )
            .on_press(turn(None))
            .mb(8.0),
        );
        // Slack's own categories come first, and then the apps.
        let mut groups: Vec<&Function> = Vec::new();
        for one in &s.builder.functions {
            if groups.iter().all(|known| known.category != one.category) {
                groups.push(one);
            }
        }
        groups.sort_unstable_by_key(|one| (one.app.is_some(), one.category.as_str()));
        let first_app = groups.iter().position(|one| one.app.is_some());
        tabs.extend(groups.into_iter().enumerate().map(|(at, one)| {
            let name = one.category.as_str();
            let here = ui.category.as_deref() == Some(name);
            let ink = tab_ink(here);
            let sign = match &one.app {
                Some(_) => page::sign(s, one, 18.0, ink),
                None => page::icon("", name).el(18.0, ink),
            };
            let tab = category(name, sign, here).on_press(turn(Some(name.to_owned())));
            if first_app == Some(at) {
                tab.mt(8.0)
            } else {
                tab
            }
        }));
    } else {
        tabs.push(category("Slack", Icon::Slack.el(18.0, tab_ink(true)), true));
    }
    col()
        .w(224.0)
        .border_sides([0.0, 1.0, 0.0, 0.0], theme::border())
        .child(
            el().w_full()
                .px(11.0)
                .pt(11.0)
                .pb(15.0)
                .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
                .child(search),
        )
        .child(
            col()
                .role("tablist")
                .focus_group()
                .w_full()
                .px(12.0)
                .py(8.0)
                .gap(4.0)
                .children(tabs),
        )
}

fn line(s: &State, entry: &Entry, at: usize, here: bool) -> El {
    let (title, about, _) = entry_words(s, entry);
    let sign = match entry {
        Entry::Event(at) => start::icon(&s.builder.starts[*at]).el(20.0, theme::text()),
        Entry::Step(one) => page::sign(s, one, 20.0, theme::text()),
    };
    let blocked = blocked(s, entry);
    let entry = entry.clone();
    let line = row()
        .key(format!("library-{at}"))
        .role("button")
        .label(title.clone())
        .focusable(true)
        .press_on_return()
        .w_full()
        .h(54.0)
        .pl(14.0)
        .pr(14.0)
        .gap(16.0)
        .center_y()
        .radius(8.0)
        .border(1.0, theme::border())
        .fill(if here { theme::hover() } else { theme::CLEAR })
        .child(sign)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(words(&title, theme::BODY_BOLD, theme::text()))
                .child(words(&about, theme::LABEL, theme::muted())),
        )
        .child(Icon::Plus.el(18.0, theme::text()));
    match blocked {
        Some(why) => line.disabled(true).opacity(0.5).help(why),
        None => line
            .cursor(Cursor::Pointer)
            .hover_fill(theme::hover())
            .on_press(move |s: &mut State, tx: &mut Tx| choose(s, &entry, tx)),
    }
}

/// Two tiles with the icons of the categories, turned a little.
fn tiles(names: &[&str]) -> El {
    let tile = |name: &str, turn: f32| {
        el().size(32.0, 32.0)
            .radius(8.0)
            .border(2.0, theme::bg())
            .center()
            .fill(theme::hex(PURPLE))
            .rotate(turn)
            .child(page::icon("", name).el(18.0, theme::WHITE))
    };
    let (first, second) = (names[0], names[1]);
    // The edge of the second one covers a part of the first.
    row()
        .child(tile(first, -0.12))
        .child(tile(second, 0.12).ml(-6.0))
}

/// The groups of steps for a purpose.
fn collections(s: &State) -> El {
    let ui = &s.builder.library;
    let count = if ui.all { COLLECTIONS.len() } else { FEW };
    let card = |(at, (name, categories)): (usize, &(&str, &[&str]))| {
        col()
            .key(format!("collection-{at}"))
            .role("button")
            .label((*name).to_owned())
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .grow(1.0)
            .w(0.0)
            .min_h(112.0)
            .px(16.0)
            .pt(4.0)
            .gap(17.0)
            .center()
            .radius(12.0)
            .border(2.0, theme::border())
            .hover_fill(theme::hover())
            .on_press(move |s: &mut State| s.builder.library.collection = Some(at))
            .child(tiles(categories))
            .child(
                text(*name)
                    .font(theme::LABEL_BOLD)
                    .color(theme::body())
                    .align(Align::Center)
                    .w_full()
                    .wrap(),
            )
    };
    let cards: Vec<_> = COLLECTIONS.iter().take(count).enumerate().collect();
    let rows = cards.chunks(FEW).map(|cards| {
        row()
            .w_full()
            .gap(12.0)
            .items_stretch()
            .children(cards.iter().map(|one| card(*one)))
    });
    let more = (!ui.all).then(|| {
        ui::link("library-more", "See more")
            .font(theme::LABEL_BOLD)
            .on_press(|s: &mut State| s.builder.library.all = true)
    });
    col()
        .w_full()
        .mb(33.0)
        .child(group("Collections").child(col().grow(1.0)).children(more))
        .child(col().w_full().gap(12.0).children(rows))
}

/// The name over a group of steps.
fn group(name: &str) -> El {
    row().w_full().center_y().mb(11.0).child(
        text(name.to_owned())
            .font(theme::LABEL_BOLD)
            .color(theme::body()),
    )
}

/// The first steps of each category of a collection.
fn collection(s: &State, at: usize) -> Vec<El> {
    let mut count = 0;
    let groups = COLLECTIONS[at].1.iter().map(|category| {
        let known = s.builder.functions.iter();
        let mut known: Vec<_> = known.filter(|one| one.category == *category).collect();
        known.sort_unstable_by(|a, b| a.title.cmp(&b.title));
        let more = (known.len() > FEW).then(|| {
            let to = (*category).to_owned();
            ui::link(format!("library-all-{category}"), "See all")
                .font(theme::LABEL_BOLD)
                .on_press(move |s: &mut State| {
                    let ui = &mut s.builder.library;
                    (ui.collection, ui.category) = (None, Some(to.clone()));
                })
        });
        let rows = known.into_iter().take(FEW).map(|one| {
            count += 1;
            line(s, &Entry::Step(one.clone()), count - 1, false)
        });
        let rows: Vec<_> = rows.collect();
        col()
            .w_full()
            .mb(20.0)
            .child(group(category).child(col().grow(1.0)).children(more))
            .child(col().w_full().gap(9.0).children(rows))
    });
    groups.collect()
}

pub fn view(s: &State) -> El {
    let ui = &s.builder.library;
    let query = !ui.query.text.trim().is_empty();
    let found = entries(s);
    let open = ui.collection.filter(|_| !query);
    let title = match (&ui.category, ui.after.is_some()) {
        _ if let Some(at) = open => COLLECTIONS[at].0.to_owned(),
        _ if query => "Results".to_owned(),
        (_, false) => "Events in Slack".to_owned(),
        (Some(category), true) => category.clone(),
        (None, true) => "Discover workflow steps".to_owned(),
    };
    let picture = match (&ui.category, ui.after.is_some()) {
        _ if query => None,
        (_, false) => Some(Icon::Slack.el(28.0, theme::link())),
        (Some(category), true) => Some(
            el().size(36.0, 36.0)
                .radius(8.0)
                .center()
                .fill(theme::hex(PURPLE))
                .child(match found.first() {
                    Some(Entry::Step(one)) if one.app.is_some() => {
                        page::sign(s, one, 24.0, theme::BLACK)
                    }
                    _ => page::icon("", category).el(20.0, theme::BLACK),
                }),
        ),
        (None, true) => None,
    };
    let discover = ui.after.is_some() && ui.category.is_none() && !query && open.is_none();
    let quick = discover.then(|| {
        col()
            .w_full()
            .child(collections(s))
            .child(group("Quick steps"))
    });
    let nothing = found.is_empty().then(|| {
        let words = if query {
            ("No results found.", "Try another word.")
        } else {
            ("Nothing to choose from", "Slack did not send this list.")
        };
        ui::notice(Icon::Search, words.0, words.1)
    });
    let at = ui.at.min(found.len().saturating_sub(1));
    let rows = found.iter().enumerate();
    let rows: Vec<_> = match open {
        Some(open) => collection(s, open),
        None => {
            let rows = rows.map(|(row, entry)| line(s, entry, row, query && row == at));
            vec![col().w_full().gap(9.0).children(rows)]
        }
    };
    let back = open.map(|_| {
        ui::icon_button("library-back", "Back", Icon::Left)
            .ml(20.0)
            .on_press(|s: &mut State| s.builder.library.collection = None)
    });
    let main = col()
        .grow(1.0)
        .w(0.0)
        .child(
            row()
                .w_full()
                .h(58.0)
                .pr(20.0)
                .center_y()
                .children(back)
                .child(rune::spacer())
                .child(ui::icon_button("dialog-close", "Close", Icon::Close).on_press(close)),
        )
        .child(
            row()
                .px(48.0)
                .pb(24.0)
                .gap(14.0)
                .center_y()
                .children(picture)
                .child(
                    text(title.clone())
                        .role("heading")
                        .font(theme::HEADING)
                        .color(theme::body()),
                ),
        )
        .child(
            ui::scroller(if open.is_some() {
                "library-group"
            } else {
                "library-list"
            })
            .grow(1.0)
            .child(
                col()
                    .w_full()
                    .px(48.0)
                    .pb(24.0)
                    .children(quick)
                    .children(rows)
                    .children(nothing),
            ),
        );
    let window = ui::surface(row())
        .key("library")
        .role("dialog")
        .label(title)
        .modal_tx(true, close)
        .w(800.0)
        .h(600.0)
        .shrink()
        .min_h(0.0)
        .items_stretch()
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(theme::bg())
        .shadow(18.0, 48.0, Color::BLACK.alpha(0.35))
        .child(side(s))
        .child(main);
    shade(window)
}
