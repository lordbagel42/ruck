//! The pane beside the to-dos: a box for a new note, and the card of a note.

use std::rc::Rc;

use rune::{Align, El, Side, Tx, col, row, spacer, text};
use taut_slack::body::{self, Body};
use taut_slack::store;

use super::item::{Item, What};
use super::{Of, ask, row};
use crate::menus::{self, Row};
use crate::messages;
use crate::state::{Page, Pane, State, Tab};
use crate::ui::Look;
use crate::{composer, theme, times, ui};

const REMIND: &str = "todo-new-reminder";
const HINT: &str = "What\u{2019}s on your to-do list?";

#[derive(Default)]
pub struct Ui {
    /// The note that the user changes.
    edits: Option<String>,
    /// When to remind the user of the new note.
    due: Option<i64>,
    /// The new note is on its way.
    busy: bool,
}

/// What a note says, as Slack takes it, unless it says nothing.
fn blocks(s: &State, words: &Body) -> Option<String> {
    let some = !messages::body::plain(s, words).trim().is_empty();
    some.then(|| body::to_blocks(words).to_string())
}

/// What the box says now.
fn written(s: &State) -> Option<String> {
    blocks(s, &composer::note(s))
}

/// Opens the pane with a box for a new note.
pub fn start(s: &mut State, tx: &mut Tx) {
    if s.tab != Tab::Later {
        s.open_tab(Tab::Later, tx);
    }
    s.later.open = None;
    s.later.note = Ui::default();
    s.go(Page::Blank, tx);
    s.open_pane(Some(Pane::Todo(None)), tx);
    composer::start_page_note(s, HINT, &Body::new(), add_button, tx);
}

/// Opens the card of a note with its words in a box.
pub fn edit(s: &mut State, key: &str, tx: &mut Tx) {
    let Some(What::Note(words)) = s.later.item(key).map(|item| item.what.clone()) else {
        return;
    };
    let card = Some(Pane::Todo(Some(key.to_owned())));
    if s.pane != card {
        super::press(s, key, tx);
    }
    s.later.note.edits = Some(key.to_owned());
    composer::start_page_note(s, HINT, &words, save_buttons, tx);
}

/// Ends the box: without a change of a note, or with the pane of a new one that is empty.
pub fn stop_writing(s: &mut State, tx: &mut Tx) {
    if s.later.note.edits.take().is_some() {
        composer::end_page_note(s);
    } else if written(s).is_none() {
        s.open_pane(None, tx);
        composer::end_page_note(s);
    }
}

/// The box ends with the pane that it is in.
pub fn tick(s: &mut State) {
    let stays = match &s.pane {
        Some(Pane::Todo(None)) => true,
        Some(Pane::Todo(key)) => s.later.note.edits == *key,
        _ => false,
    };
    if !stays {
        s.later.note = Ui::default();
        composer::end_page_note(s);
    }
}

fn add_button(s: &State) -> El {
    let ready = !s.later.note.busy && written(s).is_some();
    let button = |ink| {
        row()
            .key("todo-save-new")
            .role("button")
            .label("Add")
            .h(28.0)
            .min_w(56.0)
            .center()
            .radius(4.0)
            .child(text("Add").font(theme::LABEL_BOLD).color(ink))
    };
    if !ready {
        return button(theme::muted()).disabled(true);
    }
    button(theme::on_color())
        .fill(theme::green())
        .hover_brightness(1.1)
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .on_press(add)
}

fn add(s: &mut State, tx: &mut Tx) {
    let words = composer::note(s);
    let Some(description) = blocks(s, &words).filter(|_| !s.later.note.busy) else {
        return;
    };
    let mut params = vec![
        ("item_type", "reminder".to_owned()),
        ("description", description),
        ("client_id", store::client_msg_id()),
    ];
    let due = s.later.note.due.take();
    params.push(("date_due", due.unwrap_or_else(times::now).to_string()));
    if due.is_none() {
        params.push(("todo_state", "to_do".into()));
    }
    s.later.note.busy = true;
    // The next note can start at once.
    composer::start_page_note(s, HINT, &Body::new(), add_button, tx);
    s.ask("saved.add", params, move |s, result, tx| {
        s.later.note.busy = false;
        match result {
            Ok(_) => {
                s.toast("To-do added".to_owned(), tx);
                ask(s, Of::Todos, false);
            }
            Err(error) => {
                s.toast(format!("Could not add the to-do. {error}"), tx);
                let empty = written(s).is_none();
                if s.pane == Some(Pane::Todo(None)) && empty {
                    s.later.note.due = due;
                    composer::start_page_note(s, HINT, &words, add_button, tx);
                }
            }
        }
    });
}

fn save_buttons(s: &State) -> El {
    let old = s.later.note.edits.as_ref();
    let old = old.and_then(|key| s.later.item(key));
    let old = old.and_then(|item| match &item.what {
        What::Note(words) => blocks(s, words),
        _ => None,
    });
    let new = written(s);
    let save = if new.is_some() && new != old {
        ui::small_button("todo-save", "Save", Look::Primary).on_press(save)
    } else {
        row()
            .key("todo-save")
            .role("button")
            .label("Save")
            .disabled(true)
            .h(28.0)
            .min_w(56.0)
            .center()
            .child(text("Save").font(theme::LABEL_BOLD).color(theme::muted()))
    };
    row()
        .gap(4.0)
        .child(ui::small_button("todo-cancel", "Cancel", Look::Plain).on_press(stop_writing))
        .child(save)
}

fn save(s: &mut State, _: &mut Tx) {
    let words = composer::note(s);
    let (Some(key), Some(description)) = (s.later.note.edits.take(), blocks(s, &words)) else {
        return;
    };
    composer::end_page_note(s);
    let Some(item) = s.later.item_mut(&key) else {
        return;
    };
    let old = std::mem::replace(&mut item.what, What::Note(words));
    let mut params = item.names();
    params.push(("description", description));
    params.push(("date_due", item.due.to_string()));
    s.ask("saved.update", params, move |s, result, tx| {
        let Err(error) = result else { return };
        if let Some(item) = s.later.item_mut(&key) {
            item.what = old;
        }
        s.toast(format!("Could not save the to-do. {error}"), tx);
    });
}

pub fn pane(s: &State, key: Option<&str>) -> El {
    let head = row()
        .w_full()
        .h(49.0)
        .pl(21.0)
        .pr(12.0)
        .center_y()
        .child(
            text("To-do")
                .role("heading")
                .font(theme::BODY_BOLD)
                .color(theme::text()),
        )
        .child(spacer())
        .children(ui::pane_close(s, "todo-pane-close"));
    let item = key.and_then(|key| s.later.item(key));
    let inside = match (key, item) {
        (None, _) => Some(new(s)),
        (Some(_), item) => item.map(|item| card(s, item)),
    };
    col().w_full().h_full().min_h(0.0).child(head).child(
        ui::scroller("todo-pane")
            .grow(1.0)
            .px(21.0)
            .pt(20.0)
            .children(inside),
    )
}

fn new(s: &State) -> El {
    let due = s.later.note.due;
    let label = if due.is_some() {
        "Edit reminder"
    } else {
        "Add reminder"
    };
    let when = due.map(|due| {
        text(times::name(s, due))
            .font(theme::BODY)
            .color(theme::muted())
    });
    let link = row()
        .mt(12.0)
        .gap(8.0)
        .center_y()
        .child(ui::link(REMIND, label).on_press(remind_menu))
        .children(when);
    col().w_full().child(composer::note_view(s)).child(link)
}

fn remind_menu(s: &mut State, tx: &mut Tx) {
    let has = s.later.note.due.is_some();
    let set = |s: &mut State, at: i64, _: &mut Tx| s.later.note.due = Some(at);
    let mut rows = times::reminder_rows(s, true, Rc::new(set));
    if has {
        rows.push(Row::Line);
        let clear = |s: &mut State, _: &mut Tx| s.later.note.due = None;
        rows.push(menus::Item::plain("Clear reminder", clear).into());
    }
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, REMIND, Side::Bottom, Align::Start);
}

fn card(s: &State, item: &Item) -> El {
    let me = s.store().me.clone();
    let user = s.store().user(&me).cloned();
    let writes = s.later.note.edits.as_deref() == Some(&*item.key());
    let words = match &item.what {
        What::Note(words) if !writes => {
            col()
                .w_full()
                .children(messages::body::draw(s, words, Default::default()))
        }
        _ => composer::note_view(s),
    };
    let made = text(row::made(s, item))
        .font(theme::BODY)
        .color(theme::faint())
        .mt(4.0);
    let card = row()
        .key("todo-card")
        .w_full()
        .padding(16.0)
        .gap(8.0)
        .items_start()
        .radius(12.0)
        .border(1.0, theme::border())
        .child(ui::avatar(&s.pictures, user.as_deref(), 36.0))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(
                    text(s.user_name(&me).to_string())
                        .font(theme::BODY_BOLD)
                        .color(theme::text()),
                )
                .child(if writes { words.mt(4.0) } else { words })
                .child(made),
        );
    if writes {
        return card.border(1.0, theme::CLEAR);
    }
    // The buttons are always there for the keyboard, and show with the pointer.
    let key = format!("todo-more-{}", item.key());
    let hovered = s.later.on_card || menus::is_open(s, &key);
    card.hover_fill(theme::surface())
        .on_hover_change(|s: &mut State, on, _: &mut Tx| s.later.on_card = on)
        .children(hovered.then(|| row::tools(item).pin(None, Some(12.0), Some(12.0), None)))
}
