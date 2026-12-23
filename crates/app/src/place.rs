//! A field that picks a conversation or a person.

use rune::{Align, Cursor, El, Key, KeyEvent, Side, TextEdit, Tx, col, el, row, text, text_input};

use crate::icons::Icon;
use crate::state::State;
use crate::switcher::{self, Target};
use crate::{composer, overlay, theme, ui};

const SHOWN: usize = 30;

#[derive(Default)]
pub struct Place {
    query: TextEdit,
    pub chosen: Option<Target>,
    /// The row that Enter takes.
    at: usize,
    /// The user closed the list.
    closed: bool,
}

impl Place {
    /// A field with this choice.
    pub fn of(target: Target) -> Self {
        Self {
            chosen: Some(target),
            ..Self::default()
        }
    }
}

/// Finds the field in the state, for its handlers.
pub type Of = fn(&mut State) -> &mut Place;

fn found(s: &State, place: &Place) -> Vec<Target> {
    let mut found = switcher::matching(s, place.query.text.trim(), |target| match target {
        Target::Channel(id) => s.store().channel(id).is_some_and(|channel| {
            (channel.is_member || channel.is_dm()) && !channel.is_archived && !channel.is_read_only
        }),
        Target::User(_) => true,
    });
    found.truncate(SHOWN);
    found
}

fn choose(s: &mut State, of: Of, target: Target, tx: &mut Tx) {
    let place = of(s);
    place.chosen = Some(target);
    place.query = TextEdit::default();
    place.at = 0;
    // The words that go there are what the user writes next.
    composer::focus_note(s, tx);
}

fn on_key(s: &mut State, of: Of, event: &KeyEvent, tx: &mut Tx) -> bool {
    if of(s).closed {
        return false;
    }
    let (at, query) = {
        let place = of(s);
        (place.at, place.query.clone())
    };
    let probe = Place {
        query,
        ..Place::default()
    };
    let found = found(s, &probe);
    if found.is_empty() {
        return false;
    }
    let next = match event.key {
        Key::Down => (at + 1) % found.len(),
        Key::Up => (at + found.len() - 1) % found.len(),
        Key::Enter => {
            let target = found[at.min(found.len() - 1)].clone();
            choose(s, of, target, tx);
            return true;
        }
        Key::Escape => {
            of(s).closed = true;
            return true;
        }
        _ => return false,
    };
    of(s).at = next;
    tx.scroll_into_view_in("place-list", format!("place-{next}"));
    true
}

/// The field, or the choice with a button that takes it away.
pub fn view(s: &State, place: &Place, key: &'static str, hint: &str, of: Of) -> El {
    if let Some(chosen) = &place.chosen {
        let (name, _) = switcher::label(s, chosen);
        return row()
            .key(format!("{key}-chosen"))
            .w_full()
            .h(36.0)
            .pl(12.0)
            .pr(4.0)
            .gap(8.0)
            .center_y()
            .radius(8.0)
            .border(1.0, theme::input_edge())
            .child(switcher::mark(s, chosen, theme::text()))
            .child(
                text(name)
                    .font(theme::BODY_BOLD)
                    .color(theme::text())
                    .grow(1.0)
                    .shrink()
                    .truncate(),
            )
            .child(
                ui::icon_button(format!("{key}-clear"), "Choose another", Icon::Close).on_press(
                    move |s: &mut State, tx: &mut Tx| {
                        *of(s) = Place::default();
                        tx.focus_when_shown(key, false);
                    },
                ),
            );
    }
    let field = text_input(&place.query, theme::BODY)
        .key(key)
        .label(hint)
        .single_line()
        .autofocus()
        .color(theme::text())
        .placeholder(hint, theme::faint())
        .w_full()
        .h(36.0)
        .px(12.0)
        .align_y(Align::Center)
        .radius(8.0)
        .border(1.0, theme::input_edge())
        .focus_ring(2.0, -1.0, theme::link())
        .focus_ring_always()
        .active_descendant(format!("place-{}", place.at))
        .on_edit_opt(move |s: &mut State| Some(&mut of(s).query))
        .on_input_change(move |s: &mut State, _: &mut Tx| {
            let place = of(s);
            place.at = 0;
            place.closed = false;
        })
        .on_input_key(move |s: &mut State, event, tx: &mut Tx| on_key(s, of, event, tx));
    let found = if place.closed {
        Vec::new()
    } else {
        found(s, place)
    };
    let list = (!found.is_empty()).then(|| {
        let rows = found.into_iter().enumerate().map(|(at, target)| {
            let (name, detail) = switcher::label(s, &target);
            let on = at == place.at;
            row()
                .key(format!("place-{at}"))
                .role("option")
                .label(name.clone())
                .a11y_selected(on)
                .cursor(Cursor::Pointer)
                .w_full()
                .h(32.0)
                .px(20.0)
                .gap(8.0)
                .center_y()
                .fill(if on { theme::hover() } else { theme::CLEAR })
                .child(switcher::mark(s, &target, theme::text()))
                .child(text(name).font(theme::BODY_BOLD).color(theme::text()))
                .child(
                    text(detail)
                        .font(theme::BODY)
                        .color(theme::muted())
                        .shrink()
                        .truncate(),
                )
                .on_pointer_move(move |s: &mut State, _| of(s).at = at)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    choose(s, of, target.clone(), tx);
                })
        });
        ui::surface(col())
            .key("place-popup")
            .role("listbox")
            .label("Conversations and people")
            .anchored_fit(key, Side::Bottom, Align::Start, 2.0)
            .w(486.0)
            .max_h(226.0)
            .min_h(0.0)
            .child(ui::scroller("place-list").child(col().w_full().py(12.0).children(rows)))
    });
    let field = el().w_full().child(field);
    match list {
        Some(list) => field.portal(overlay::POPUPS, list),
        None => field,
    }
}
