//! What a screen reader says for a message, on the Accessibility page.

use std::rc::Rc;

use rune::{Align, Cursor, Cx, El, Key, LiveRegion, Side, Tx, col, row, text};

use super::{mark, set};
use crate::icons::Icon;
use crate::keys::{self, MAC};
use crate::menus::{self, Item, Row};
use crate::messages::spoken::{self, NAME, Part};
use crate::overlay::{self, Confirm, Overlay};
use crate::state::State;
use crate::ui::{self, Look};
use crate::{chrome, theme};

const NOTE: rune::TextStyle = rune::TextStyle {
    line_height: 18.0,
    ..theme::SMALL
};

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let parts = spoken::chosen(&s.store());
    let count = parts.len();
    let rows = parts.into_iter().enumerate();
    let rows = rows.map(|(at, (part, on))| line(part, on, at > 0, at + 1 < count));
    let play = ui::button("verbosity-play", "Play Preview", Look::Plain)
        .gap(8.0)
        .on_press(|s: &mut State, tx: &mut Tx| {
            let words = spoken::example(s);
            tx.announce(words.clone(), LiveRegion::Assertive);
            // Somebody without a screen reader wants to know what it does.
            s.toast(words, tx);
        });
    let reset = ui::button("verbosity-reset", "Reset to Default", Look::Plain).on_press(reset);
    let sync = (s.places().len() > 1).then(|| {
        ui::icon_button("verbosity-sync", "Sync across workspaces", Icon::Retry)
            .size(36.0, 36.0)
            .border(1.0, theme::edge())
            .on_press(|s: &mut State, tx: &mut Tx| {
                s.settings.targets.clear();
                tx.instant();
                overlay::push(s, Overlay::VerbositySync);
            })
    });
    col()
        .w_full()
        .child(col().role("list").w_full().pl(24.0).children(rows))
        .child(
            row()
                .mt(8.0)
                .gap(8.0)
                .child(play)
                .child(reset)
                .children(sync),
        )
}

fn line(part: Part, on: bool, up: bool, down: bool) -> El {
    let [label, note] = part.label();
    let fixed = part.is_fixed();
    let ink = if fixed { theme::muted() } else { theme::body() };
    let words = col()
        .grow(1.0)
        .shrink()
        .child(text(label).font(theme::PREFS).color(ink).wrap())
        .children((!note.is_empty()).then(|| text(note).font(NOTE).color(theme::muted()).wrap()));
    let more = ui::icon_button(
        format!("verbosity-more-{}", part.id()),
        &format!("More actions for {label}"),
        Icon::Dots,
    );
    let more = more.on_press(move |s: &mut State, tx: &mut Tx| {
        let rows: Vec<Row> = [(up, "Move up", true), (down, "Move down", false)]
            .into_iter()
            .filter(|(can, ..)| *can)
            .map(|(_, label, up)| {
                let icon = if up { Icon::ArrowUp } else { Icon::ArrowDown };
                let run = move |s: &mut State, _: &mut Tx| step(s, part, up);
                Item::plain(label, run).icon(icon).into()
            })
            .collect();
        menus::show(s, rows, [0.0; 2], tx);
        let key = format!("verbosity-more-{}", part.id());
        menus::beside(s, key, Side::Bottom, Align::End);
    });
    let line = row()
        .key(format!("verbosity-{}", part.id()))
        .role("checkbox")
        .label(label)
        .help(format!(
            "{note} {} and {} move it.",
            keys::name("↑"),
            keys::name("↓")
        ))
        .checked(on)
        .focusable(true)
        .w_full()
        .py(6.0)
        .gap(12.0)
        .items_start()
        .hover_group()
        .hover_group_focus()
        .child(mark(on, false, !fixed).mt(5.0))
        .child(words)
        .child(more.group_opacity(0.0, 1.0))
        .on_key(move |s: &mut State, event, _: &mut Tx| {
            let held = if MAC { event.mods.cmd } else { event.mods.ctrl };
            let up = event.key == Key::Up;
            let moves = held && (up || event.key == Key::Down);
            if moves {
                step(s, part, up);
            }
            moves
        });
    if fixed {
        return line;
    }
    line.press_on_return()
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State, _: &mut Tx| {
            change(s, |parts| {
                let found = parts.iter_mut().find(|(known, _)| *known == part);
                if let Some((_, on)) = found {
                    *on = !*on;
                }
            });
        })
}

fn change(s: &State, change: impl FnOnce(&mut Vec<(Part, bool)>)) {
    let mut parts = spoken::chosen(&s.store());
    change(&mut parts);
    set(s, NAME, &spoken::save(&parts));
}

/// Moves a part by one place.
fn step(s: &State, part: Part, up: bool) {
    change(s, |parts| {
        let Some(at) = parts.iter().position(|(known, _)| *known == part) else {
            return;
        };
        let to = if up { at.checked_sub(1) } else { Some(at + 1) };
        if let Some(to) = to.filter(|to| *to < parts.len()) {
            parts.swap(at, to);
        }
    });
}

fn reset(s: &mut State, tx: &mut Tx) {
    let ask = Confirm {
        title: "Are you sure you want to set your verbosity settings to default?".into(),
        text: String::new(),
        ok: "Yes".into(),
        danger: true,
        run: Rc::new(|s, _| {
            let usual = Part::ALL.map(|part| (part, true));
            set(s, NAME, &spoken::save(&usual));
        }),
    };
    tx.instant();
    overlay::push(s, Overlay::Ask(ask, "No".into()));
}

/// The other workspaces that can get the same choice.
pub fn sync_view(s: &State) -> El {
    let places = s.places().into_iter();
    let others = places.filter(|place| !place.open && !place.signed_out);
    let rows = others.map(|place| {
        let on = s.settings.targets.contains(&place.id);
        let id = place.id.clone();
        let about = col()
            .shrink()
            .child(
                text(place.name.clone())
                    .font(theme::BODY_BOLD)
                    .color(theme::text())
                    .truncate(),
            )
            .child(
                text(place.address.clone())
                    .font(theme::LABEL)
                    .color(theme::muted())
                    .truncate(),
            );
        row()
            .key(format!("sync-{id}"))
            .role("checkbox")
            .label(place.name.clone())
            .checked(on)
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .w_full()
            .padding(8.0)
            .gap(12.0)
            .center_y()
            .radius(8.0)
            .hover_fill(theme::surface())
            .child(mark(on, false, true))
            .child(chrome::workspace_icon(
                s,
                &place.name,
                place.icon.as_deref(),
                36.0,
            ))
            .child(about)
            .on_press(move |s: &mut State, _: &mut Tx| {
                let targets = &mut s.settings.targets;
                if on {
                    targets.retain(|known| *known != id);
                } else {
                    targets.push(id.clone());
                }
            })
    });
    let save = ui::button("sync-save", "Save", Look::Primary);
    let save = if s.settings.targets.is_empty() {
        ui::off_button("sync-save", "Save")
    } else {
        save.default_button().on_press(sync)
    };
    ui::modal(
        "verbosity-sync-window",
        "Choose specific workspaces you want your verbosity settings applied to",
        520.0,
        rows.collect(),
        vec![
            ui::button("sync-close", "Close", Look::Plain).on_press(overlay::close),
            save,
        ],
        overlay::close,
    )
}

fn sync(s: &mut State, tx: &mut Tx) {
    let value = s.store().pref_text(NAME).to_owned();
    for team in std::mem::take(&mut s.settings.targets) {
        s.at(&team, |s| set(s, NAME, &value));
    }
    overlay::close(s, tx);
}
