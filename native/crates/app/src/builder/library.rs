//! The window that chooses how a workflow starts, or the next step.

use std::rc::Rc;

use rune::{Align, Color, Cursor, El, Key, KeyEvent, TextEdit, Tx, col, el, row, text, text_input};

use super::flow::Function;
use super::{Window, branch, close, form, page, shade, show, start};
use crate::icons::Icon;
use crate::state::State;
use crate::workflows::words;
use crate::{theme, ui};

/// The steps that people use most.
const QUICK: [&str; 4] = ["send_message", "open_form", "case_step", "send_dm"];

#[derive(Default)]
pub struct Ui {
    /// The step that the new one comes after. `None` chooses an event.
    after: Option<String>,
    category: Option<String>,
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
    if function.name == "case_step" {
        branch::begin(s, &after, tx);
    } else {
        form::begin(s, function, &after, back, tx);
    }
}

fn choose(s: &mut State, entry: &Entry, tx: &mut Tx) {
    match entry {
        Entry::Event(at) => {
            if let Some(kind) = s.builder.starts.get(*at).cloned() {
                start::begin(s, &kind, tx);
            }
        }
        Entry::Step(function) => begin(s, function, Some(Rc::new(back)), tx),
    }
}

fn entry_words(s: &State, entry: &Entry) -> (String, String, Icon, String) {
    match entry {
        Entry::Event(at) => {
            let kind = &s.builder.starts[*at];
            let word = |key: &str| kind[key].as_str().unwrap_or_default().to_owned();
            (
                word("label"),
                word("description"),
                start::icon(kind),
                String::new(),
            )
        }
        Entry::Step(one) => (
            one.title.clone(),
            one.about.clone(),
            page::icon(&one.name, &one.category),
            one.category.clone(),
        ),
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
        all.retain(|entry| entry_words(s, entry).3 == *category);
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

fn category(label: &str, icon: Icon, here: bool) -> El {
    let ink = if here {
        theme::on_color()
    } else {
        theme::body()
    };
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
        .child(icon.el(18.0, ink))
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
        .focus_within_ring(2.0, 0.0, theme::link())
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
                s.builder.library.category = to.clone();
                s.builder.library.query = TextEdit::default();
            }
        };
        tabs.push(
            category("Discover", Icon::Map, ui.category.is_none())
                .on_press(turn(None))
                .mb(8.0),
        );
        let mut names: Vec<&str> = Vec::new();
        for one in &s.builder.functions {
            if !names.contains(&one.category.as_str()) {
                names.push(&one.category);
            }
        }
        names.sort_unstable();
        tabs.extend(names.into_iter().map(|name| {
            let here = ui.category.as_deref() == Some(name);
            category(name, page::icon("", name), here).on_press(turn(Some(name.to_owned())))
        }));
    } else {
        tabs.push(category("Slack", Icon::Slack, true));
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
                .w_full()
                .px(12.0)
                .py(8.0)
                .gap(4.0)
                .children(tabs),
        )
}

fn line(s: &State, entry: &Entry, at: usize, here: bool) -> El {
    let (title, about, icon, _) = entry_words(s, entry);
    let entry = entry.clone();
    row()
        .key(format!("library-{at}"))
        .role("button")
        .label(title.clone())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .h(54.0)
        .pl(14.0)
        .pr(14.0)
        .gap(16.0)
        .center_y()
        .radius(8.0)
        .border(1.0, theme::border())
        .fill(if here { theme::hover() } else { theme::CLEAR })
        .hover_fill(theme::hover())
        .on_press(move |s: &mut State, tx: &mut Tx| choose(s, &entry, tx))
        .child(icon.el(20.0, theme::text()))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(words(&title, theme::BODY_BOLD, theme::text()))
                .child(words(&about, theme::LABEL, theme::muted())),
        )
        .child(Icon::Plus.el(18.0, theme::text()))
}

pub fn view(s: &State) -> El {
    let ui = &s.builder.library;
    let query = !ui.query.text.trim().is_empty();
    let found = entries(s);
    let title = match (&ui.category, ui.after.is_some()) {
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
                .fill(theme::hex(0xb8_6f_cf))
                .child(page::icon("", category).el(20.0, theme::BLACK)),
        ),
        (None, true) => None,
    };
    let quick = (ui.after.is_some() && ui.category.is_none() && !query).then(|| {
        text("Quick steps")
            .font(theme::LABEL_BOLD)
            .color(theme::body())
            .mb(11.0)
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
    let rows = rows.map(|(row, entry)| line(s, entry, row, query && row == at));
    let main = col()
        .grow(1.0)
        .w(0.0)
        .child(
            row()
                .w_full()
                .h(58.0)
                .pr(20.0)
                .center_y()
                .justify_end()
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
            ui::scroller("library-list").grow(1.0).child(
                col()
                    .w_full()
                    .px(48.0)
                    .pb(24.0)
                    .children(quick)
                    .child(col().w_full().gap(9.0).children(rows))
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
