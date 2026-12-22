//! The list that opens on a value to choose people, channels or labels.

use std::rc::Rc;

use rune::{Align, Cursor, Cx, El, Key, KeyEvent, Side, TextEdit, Tx, row, text, text_input};
use taut_slack::Id;
use taut_slack::lists::{Choice, Kind};

use super::{cells, fields, send};
use crate::icons::Icon;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::{theme, ui};

/// What to do with the choices each time that one changes.
type Then = Rc<dyn Fn(&mut State, Vec<String>, &mut Tx)>;

pub struct Pick {
    list: Id,
    column: String,
    kind: Kind,
    many: bool,
    /// The key of what it hangs on.
    anchor: String,
    chosen: Vec<String>,
    query: TextEdit,
    active: usize,
    then: Then,
}

pub fn open(
    s: &mut State,
    list: &Id,
    // The ID and the kind of the column, and whether it holds more than one value.
    (column, kind, many): (&str, Kind, bool),
    anchor: String,
    chosen: Vec<String>,
    then: Then,
    tx: &mut Tx,
) {
    s.lists.pick = Some(Pick {
        list: list.clone(),
        column: column.to_owned(),
        kind,
        many,
        anchor,
        chosen,
        query: TextEdit::default(),
        active: 0,
        then,
    });
    tx.instant();
    overlay::push(s, Overlay::ListPick);
    tx.focus_when_shown("list-pick-query", false);
}

/// The IDs that fit the search, with the chosen people first.
fn found(s: &State, pick: &Pick) -> Vec<String> {
    let query = pick.query.text.trim().to_lowercase();
    match pick.kind {
        Kind::Select => {
            let column = s.lists.column(&pick.list, &pick.column);
            let choices = column.into_iter().flat_map(|column| &column.choices);
            choices
                .filter(|choice| choice.label.to_lowercase().contains(&query))
                .map(|choice| choice.id.clone())
                .collect()
        }
        Kind::Channel => {
            let store = s.store();
            let mut found: Vec<(&str, &Id)> = store
                .channels()
                .filter(|channel| !channel.is_dm() && channel.is_member)
                .filter(|channel| channel.name.contains(&query))
                .map(|channel| (channel.name.as_str(), &channel.id))
                .collect();
            found.sort_unstable();
            let found = found.into_iter().take(50);
            found.map(|(_, id)| id.to_string()).collect()
        }
        _ => {
            let me = s.store().me.clone();
            let chosen = pick.chosen.iter().map(|id| (id.as_str().into(), 2));
            let mut near: rustc_hash::FxHashMap<Id, u8> = chosen.collect();
            *near.entry(me).or_default() += 1;
            let found = s.store().find_users(&query, 50, &near);
            found.iter().map(ToString::to_string).collect()
        }
    }
}

/// The name for a new label, where the search finds none like it.
fn fresh(s: &State, pick: &Pick) -> Option<String> {
    let name = pick.query.text.trim();
    let column = s.lists.column(&pick.list, &pick.column)?;
    let known = column.choices.iter().any(|choice| choice.label == name);
    (pick.kind == Kind::Select && !name.is_empty() && !known).then(|| name.to_owned())
}

fn toggle(s: &mut State, id: &str, tx: &mut Tx) {
    let Some(pick) = &mut s.lists.pick else {
        return;
    };
    match pick.chosen.iter().position(|chosen| chosen == id) {
        Some(at) => {
            pick.chosen.remove(at);
        }
        None => {
            if !pick.many {
                pick.chosen.clear();
            }
            pick.chosen.push(id.to_owned());
        }
    }
    let (then, chosen, many) = (pick.then.clone(), pick.chosen.clone(), pick.many);
    if many {
        pick.query = TextEdit::default();
        pick.active = 0;
    } else {
        overlay::close(s, tx);
    }
    then(s, chosen, tx);
}

/// Adds a label to the column and picks it.
fn make(s: &mut State, name: String, tx: &mut Tx) {
    let Some((list, column)) = s
        .lists
        .pick
        .as_ref()
        .map(|pick| (pick.list.clone(), pick.column.clone()))
    else {
        return;
    };
    let known = s.lists.lists.get_mut(&list);
    let Some(column) = known.and_then(|open| {
        let mut columns = open.list.columns.iter_mut();
        columns.find(|known| known.id == column)
    }) else {
        return;
    };
    let color = cells::PALETTE[column.choices.len() % cells::PALETTE.len()].0;
    let id = fields::fresh_choice();
    column.choices.push(Choice {
        id: id.clone(),
        label: name,
        color: color.to_owned(),
    });
    let params = vec![
        ("list_id", list.to_string()),
        ("key", column.key.clone()),
        ("options", fields::options(column).to_string()),
    ];
    send(s, &list, "lists.columns.update", params, "add the option");
    toggle(s, &id, tx);
}

fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(pick) = &s.lists.pick else {
        return false;
    };
    let ids = found(s, pick);
    let fresh = fresh(s, pick);
    let count = ids.len() + usize::from(fresh.is_some());
    let active = pick.active.min(count.saturating_sub(1));
    let next = match event.key {
        Key::Down if count > 0 => (active + 1) % count,
        Key::Up if count > 0 => (active + count - 1) % count,
        Key::Enter => {
            match (ids.get(active), fresh) {
                (Some(id), _) => toggle(s, id, tx),
                (None, Some(name)) => make(s, name, tx),
                _ => {}
            }
            return true;
        }
        _ => return false,
    };
    if let Some(pick) = &mut s.lists.pick {
        pick.active = next;
    }
    tx.scroll_into_view(format!("list-pick-{next}"));
    true
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let Some(pick) = &s.lists.pick else {
        return row();
    };
    let ids = found(s, pick);
    let hint = match pick.kind {
        Kind::Select => "Find or create an option",
        Kind::Channel => "Find a channel",
        _ => "Find people",
    };
    let line = |at: usize, label: String| {
        let line = row()
            .key(format!("list-pick-{at}"))
            .role("option")
            .label(label)
            .w_full()
            .min_h(34.0)
            .px(16.0)
            .gap(8.0)
            .center_y()
            .cursor(Cursor::Pointer)
            .on_hover(move |s: &mut State| {
                if let Some(pick) = &mut s.lists.pick {
                    pick.active = at;
                }
            });
        if at == pick.active {
            line.fill(theme::hover())
        } else {
            line
        }
    };
    let column = s.lists.column(&pick.list, &pick.column);
    let rows = ids.iter().enumerate().map(|(at, id)| {
        let (label, shown) = match pick.kind {
            Kind::Select => {
                let choices = column.into_iter().flat_map(|column| &column.choices);
                let known = choices.into_iter().find(|choice| choice.id == *id);
                let (label, color) = known.map_or(("", "gray"), |choice| {
                    (choice.label.as_str(), choice.color.as_str())
                });
                (label.to_owned(), cells::choice(label, color))
            }
            Kind::Channel => {
                let name = format!("#{}", s.channel_name(id));
                let shown = text(name.clone()).font(theme::BODY).color(theme::text());
                (name, shown)
            }
            _ => (
                s.user_name(id).to_string(),
                row()
                    .gap(8.0)
                    .center_y()
                    .child(ui::avatar_with_presence(s, id, 24.0))
                    .child(
                        text(s.user_name(id).to_string())
                            .font(theme::BODY)
                            .color(theme::text())
                            .shrink()
                            .truncate(),
                    ),
            ),
        };
        let on = pick.chosen.contains(id);
        let id = id.clone();
        line(at, label)
            .a11y_selected(on)
            .child(shown.shrink())
            .child(rune::spacer())
            .children(on.then(|| Icon::Check.el(18.0, theme::link())))
            .on_press(move |s: &mut State, tx: &mut Tx| toggle(s, &id, tx))
    });
    let fresh = fresh(s, pick).map(|name| {
        line(ids.len(), format!("Create {name}"))
            .child(Icon::Plus.el(18.0, theme::muted()))
            .child(text("Create").font(theme::BODY).color(theme::text()))
            .child(cells::choice(&name, "gray"))
            .on_press(move |s: &mut State, tx: &mut Tx| make(s, name.clone(), tx))
    });
    let empty = (ids.is_empty() && fresh.is_none()).then(|| {
        text("Nothing found")
            .font(theme::LABEL)
            .color(theme::muted())
            .px(16.0)
            .py(8.0)
    });
    let edited = (pick.kind == Kind::Select).then(|| {
        let (list, column) = (pick.list.clone(), pick.column.clone());
        let anchor = pick.anchor.clone();
        ui::menu_item("list-pick-edit", Some(Icon::Edit), "Edit options")
            .h(36.0)
            .px(16.0)
            .hover_fill(theme::hover())
            .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
            .on_press(move |s: &mut State, tx: &mut Tx| {
                overlay::close(s, tx);
                fields::edit(s, &list, &column, &anchor, tx);
            })
    });
    ui::surface(rune::col())
        .key("list-pick")
        .role("dialog")
        .label(hint)
        .w(300.0)
        .min_h(0.0)
        .max_h(400.0)
        .anchored_fit(pick.anchor.clone(), Side::Bottom, Align::Start, 2.0)
        .modal_tx(true, overlay::close)
        .child(
            row()
                .w_full()
                .h(40.0)
                .px(12.0)
                .gap(8.0)
                .center_y()
                .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
                .child(Icon::Search.el(16.0, theme::muted()))
                .child(
                    text_input(&pick.query, theme::BODY)
                        .key("list-pick-query")
                        .label(hint)
                        .single_line()
                        .no_focus_ring()
                        .placeholder(hint, theme::faint())
                        .color(theme::text())
                        .grow(1.0)
                        .shrink()
                        .on_edit_opt(|s: &mut State| {
                            s.lists.pick.as_mut().map(|pick| &mut pick.query)
                        })
                        .on_input_change(|s: &mut State, _: &mut Tx| {
                            if let Some(pick) = &mut s.lists.pick {
                                pick.active = 0;
                            }
                        })
                        .on_input_key(on_key),
                ),
        )
        .child(
            ui::scroller("list-pick-rows")
                .py(6.0)
                .children(rows)
                .children(fresh)
                .children(empty),
        )
        .children(edited)
}
