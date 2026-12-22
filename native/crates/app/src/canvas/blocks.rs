//! What stands beside the text of a canvas: the handle of each block with its menu, the line that
//! shows where a dragged block goes, and the tools of a table.

use rune::{Align, Cursor, Drag, El, Key, KeyEvent, Phase, PointerEvent, Side, Tx, el, row};
use taut_slack::Id;
use taut_slack::body::Inline;
use taut_slack::canvas::{self, Frame};

use super::doc::Item as Style;
use super::doc::{Cell, Doc};
use super::{ITEMS, Spot, comments, keys, range, touched};
use crate::composer::draft;
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::state::State;
use crate::{theme, ui};

/// Blocks that the user drags.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Carry {
    canvas: Id,
    part: u64,
    /// They go before the part with this number.
    to: Option<usize>,
    /// The box of the part under the pointer, which takes them.
    frame: Option<Frame>,
}

/// One block with all that stands beside it.
pub fn view(s: &State, id: &Id, doc: &Doc, at: usize, content: El, edits: bool) -> El {
    let part = &doc.parts[at];
    let spot = Spot::new(id, part.key);
    let over = spot.clone();
    let picked = range::of(s, id)
        .and_then(|ends| ends.within(doc, at))
        .is_some();
    let tint = (picked && !part.has_text()).then(|| {
        el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .radius(8.0)
            .fill(theme::selection())
    });
    let carry = s.canvas.carry.as_ref().filter(|carry| carry.canvas == *id);
    let to = carry.and_then(|carry| carry.to);
    let is_carried = carry.is_some_and(|carry| carry.part == part.key);
    let line = |top: bool| {
        let (top, bottom) = if top {
            (Some(-5.0), None)
        } else {
            (None, Some(-5.0))
        };
        el().pin(Some(0.0), top, Some(0.0), bottom)
            .h(2.0)
            .radius(1.0)
            .fill(theme::link())
    };
    let is_last = at + 1 == doc.parts.len();
    let shows_handle = edits && !part.is_title;
    el().key(format!("canvas-block-{id}-{}", part.key))
        .w_full()
        .hover_group()
        .on_pointer_move_local(move |s: &mut State, event: PointerEvent, tx: &mut Tx| {
            moved(s, &over, &event, tx);
        })
        .child(content.opacity(if is_carried { 0.5 } else { 1.0 }))
        .children(tint)
        .children(shows_handle.then(|| handle(s, &spot, part.frame)))
        .children(comments::mark(s, &spot, doc, at))
        .children((to == Some(at)).then(|| line(true)))
        .children((is_last && to == Some(at + 1)).then(|| line(false)))
}

fn moved(s: &mut State, spot: &Spot, event: &PointerEvent, tx: &mut Tx) {
    if s.canvas.carry.is_none() {
        return range::moved(s, spot, event, tx);
    }
    let Some(doc) = s.canvas.docs.get(&spot.canvas) else {
        return;
    };
    let at = doc.at(spot.part);
    if let (Some(at), Some(carry)) = (at, &mut s.canvas.carry) {
        carry.frame = doc.parts[at].frame;
        // The title stays first.
        let to = at + usize::from(event.y > event.h / 2.0);
        let to = to.max(usize::from(doc.parts[0].is_title));
        if carry.canvas == spot.canvas && carry.to != Some(to) {
            carry.to = Some(to);
            tx.instant();
        }
    }
}

fn handle(s: &State, spot: &Spot, frame: Option<Frame>) -> El {
    // It stands beside the box of a callout, not on its edge.
    let in_callout = frame.is_some_and(|frame| frame.side == canvas::Side::Callout);
    let left = if in_callout { -38.0 } else { -24.0 };
    let key = format!("{}-handle", spot.key());
    let open = menus::is_open(s, &key);
    let (dragged, pressed) = (spot.clone(), spot.clone());
    let handle = row()
        .key(key)
        .role("button")
        .label("Drag to move, or press for more")
        .focusable(true)
        .pin(Some(left), Some(0.0), None, None)
        .size(20.0, 24.0)
        .center()
        .radius(4.0)
        .cursor(Cursor::Grab)
        .hover_fill(theme::hover())
        .child(Icon::Grip.el(16.0, theme::muted()))
        .on_drag(move |s: &mut State, drag: &mut Drag, tx: &mut Tx| {
            dragging(s, &dragged, drag, tx);
        })
        .on_key(move |s: &mut State, event: &KeyEvent, tx: &mut Tx| {
            let opens = matches!(event.key, Key::Enter);
            if opens {
                menu(s, &pressed, tx);
            }
            opens
        });
    if open {
        handle
    } else {
        handle.group_opacity(0.0, 1.0)
    }
}

fn dragging(s: &mut State, spot: &Spot, drag: &Drag, tx: &mut Tx) {
    match drag.phase {
        Phase::Down => {}
        Phase::Move => {
            let far = drag.dx.abs() + drag.dy.abs() > 4.0;
            if far && s.canvas.carry.is_none() {
                s.canvas.carry = Some(Carry {
                    canvas: spot.canvas.clone(),
                    part: spot.part,
                    to: None,
                    frame: None,
                });
            }
        }
        _ => match s.canvas.carry.take() {
            Some(carry) if !drag.escaped => drop_at(s, &carry, tx),
            Some(_) => {}
            None => menu(s, spot, tx),
        },
    }
}

fn drop_at(s: &mut State, carry: &Carry, tx: &mut Tx) {
    let (Some(to), id) = (carry.to, &carry.canvas) else {
        return;
    };
    let picked = range::of(s, id);
    let Some(doc) = s.canvas.docs.get_mut(id) else {
        return;
    };
    let Some(at) = doc.at(carry.part) else { return };
    let from = match picked {
        Some(ends) if (ends.first..=ends.last).contains(&at) => {
            ends.first.max(usize::from(doc.parts[0].is_title))..ends.last + 1
        }
        _ => at..at + 1,
    };
    doc.remember();
    doc.shift(from, to, carry.frame);
    touched(s, id, tx);
}

/// Moves a block one place up or down.
pub fn step(s: &mut State, spot: &Spot, up: bool, tx: &mut Tx) {
    let Some(doc) = s.canvas.docs.get_mut(&spot.canvas) else {
        return;
    };
    let Some(at) = doc.at(spot.part) else { return };
    let first = usize::from(doc.parts[0].is_title);
    if at < first {
        return;
    }
    let passed = if up { at.checked_sub(1) } else { Some(at + 1) };
    let frame = passed.and_then(|at| doc.parts.get(at)?.frame);
    // At the edge of a box it goes in or out, before it passes another part.
    let to = if frame != doc.parts[at].frame {
        Some(if up { at } else { at + 1 })
    } else if up {
        passed.filter(|to| *to >= first)
    } else {
        Some(at + 2).filter(|to| *to <= doc.parts.len())
    };
    let Some(to) = to else { return };
    doc.remember();
    doc.shift(at..at + 1, to, frame);
    touched(s, &spot.canvas, tx);
    tx.focus_when_shown(spot.key(), false);
    tx.scroll_into_view(format!("canvas-block-{}-{}", spot.canvas, spot.part));
}

pub fn delete(s: &mut State, spot: &Spot, tx: &mut Tx) {
    if let Some(doc) = s.canvas.docs.get_mut(&spot.canvas)
        && let Some(at) = doc.at(spot.part)
    {
        doc.remember();
        doc.remove(at);
        touched(s, &spot.canvas, tx);
    }
}

/// The menu of a block's handle.
fn menu(s: &mut State, spot: &Spot, tx: &mut Tx) {
    let Some(doc) = s.canvas.docs.get(&spot.canvas) else {
        return;
    };
    let Some(at) = doc.at(spot.part) else { return };
    let part = &doc.parts[at];
    let section = part.name().to_owned();
    let mut rows: Vec<Row> = Vec::new();
    if part.has_text() {
        let place = spot.clone();
        rows.push(
            Item::more("Turn into", move |s| styles(s, &place))
                .icon(Icon::Text)
                .into(),
        );
    }
    if !section.is_empty() {
        let (to, from) = (spot.clone(), spot.clone());
        rows.push(
            Item::new("Add comment", Icon::AddComment, move |s, tx| {
                comments::open(s, &to, tx);
            })
            .into(),
        );
        rows.push(
            Item::new("Copy link to section", Icon::Link, move |s, tx| {
                let link = super::link(s, &from.canvas);
                let link = format!("{link}?focus_section_id={section}");
                menus::copy(s, link, "the link", tx);
            })
            .into(),
        );
    }
    rows.push(Row::Line);
    let (up, down, gone) = (spot.clone(), spot.clone(), spot.clone());
    rows.push(
        Item::new("Move up", Icon::ArrowUp, move |s, tx| {
            step(s, &up, true, tx)
        })
        .into(),
    );
    rows.push(
        Item::new("Move down", Icon::ArrowDown, move |s, tx| {
            step(s, &down, false, tx);
        })
        .into(),
    );
    rows.push(Row::Line);
    rows.push(
        Item::new("Delete", Icon::Trash, move |s, tx| delete(s, &gone, tx))
            .danger()
            .into(),
    );
    menus::show(s, rows, [0.0, 0.0], tx);
    menus::beside(
        s,
        format!("{}-handle", spot.key()),
        Side::Bottom,
        Align::Start,
    );
}

/// The styles that a block can have.
fn styles(s: &State, spot: &Spot) -> Vec<Row> {
    let doc = s.canvas.docs.get(&spot.canvas);
    let kind = doc.and_then(|doc| Some(doc.parts[doc.at(spot.part)?].kind.clone()));
    let frame = doc.and_then(|doc| doc.parts[doc.at(spot.part)?].frame);
    let row = |(style, name, icon): &(Style, &str, Icon)| {
        let (style, spot) = (*style, spot.clone());
        let here = kind.as_ref().is_some_and(|kind| style.is(kind));
        Item::new(*name, *icon, move |s, tx| {
            if here {
                return;
            }
            s.canvas.last = Some(spot.clone());
            s.canvas.range = None;
            keys::pick(s, &spot.canvas, style, tx);
        })
        .checked(here)
        .into()
    };
    let alone = |style: Style| matches!(style, Style::Divider | Style::Table);
    let items = ITEMS
        .iter()
        .filter(|(style, ..)| !alone(*style) && super::goes_in(*style, frame));
    items.map(row).collect()
}

// ---- tables ----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// A new row or column at this place.
    AddRow(usize),
    AddColumn(usize),
    DeleteRow(usize),
    DeleteColumn(usize),
}

/// Changes the shape of a table. The caret goes to the new cells, or stays near.
pub fn reshape(s: &mut State, spot: &Spot, change: Change, tx: &mut Tx) {
    let id = spot.canvas.clone();
    let next = keys::with(s, &id, |s, doc| {
        doc.remember();
        let (row, column) = spot.cell.unwrap_or_default();
        let blank = || Cell::blank(s);
        doc.reshape(spot.part, |cells| match change {
            Change::AddRow(at) => {
                let columns = cells.first().map_or(1, Vec::len);
                cells.insert(at.min(cells.len()), (0..columns).map(|_| blank()).collect());
            }
            Change::AddColumn(at) => {
                for row in cells {
                    row.insert(at.min(row.len()), blank());
                }
            }
            Change::DeleteRow(at) if at < cells.len() => drop(cells.remove(at)),
            Change::DeleteColumn(at) => {
                for row in cells {
                    if at < row.len() {
                        row.remove(at);
                    }
                }
            }
            Change::DeleteRow(_) => {}
        });
        let cells = &doc.parts.get(doc.at(spot.part)?)?.cells;
        let (row, column) = match change {
            Change::AddRow(at) => (at, column),
            Change::AddColumn(at) => (row, at),
            _ => (row, column),
        };
        let row = row.min(cells.len().checked_sub(1)?);
        Some((row, column.min(cells[row].len().checked_sub(1)?)))
    });
    if let Some(cell) = next.flatten() {
        let next = Spot {
            cell: Some(cell),
            ..spot.clone()
        };
        keys::go(s, &next, usize::MAX, tx);
    }
    touched(s, &id, tx);
}

fn clear(s: &mut State, spot: &Spot, tx: &mut Tx) {
    let changed = keys::with(s, &spot.canvas, |s, doc| {
        doc.remember();
        let part = doc.part_mut(spot.part)?;
        let (row, column) = spot.cell?;
        let edit = &mut part.cells.get_mut(row)?.get_mut(column)?.edit;
        *edit = draft::paragraph(s, &[] as &[Inline]);
        Some(())
    });
    if changed.flatten().is_some() {
        touched(s, &spot.canvas, tx);
    }
}

/// The button in the cell with the caret, which opens the options of the table.
pub fn cell_button(s: &State, spot: &Spot) -> Option<El> {
    let key = format!("{}-options", spot.key());
    let here = s.canvas.last.as_ref() == Some(spot);
    if !here {
        return None;
    }
    let at = spot.clone();
    Some(
        ui::icon_button(key, "Table options", Icon::More)
            .size(20.0, 20.0)
            .fill(theme::bg())
            .pin(None, Some(8.0), Some(4.0), None)
            .on_press(move |s: &mut State, tx: &mut Tx| table_menu(s, &at, tx)),
    )
}

pub fn table_menu(s: &mut State, spot: &Spot, tx: &mut Tx) {
    let Some((row, column)) = spot.cell else {
        return;
    };
    let item = |label: &str, icon: Icon, change: Change| -> Row {
        let spot = spot.clone();
        Item::new(label, icon, move |s, tx| reshape(s, &spot, change, tx)).into()
    };
    let (clears, gone) = (
        spot.clone(),
        Spot {
            cell: None,
            ..spot.clone()
        },
    );
    let rows = vec![
        item("Insert row above", Icon::ArrowUp, Change::AddRow(row)),
        item("Insert row below", Icon::ArrowDown, Change::AddRow(row + 1)),
        item("Insert column left", Icon::Left, Change::AddColumn(column)),
        item(
            "Insert column right",
            Icon::Right,
            Change::AddColumn(column + 1),
        ),
        Row::Line,
        Item::new("Clear contents", Icon::Close, move |s, tx| {
            clear(s, &clears, tx);
        })
        .into(),
        item("Delete row", Icon::Trash, Change::DeleteRow(row)),
        item("Delete column", Icon::Trash, Change::DeleteColumn(column)),
        Row::Line,
        Item::new("Delete table", Icon::Trash, move |s, tx| {
            delete(s, &gone, tx);
        })
        .danger()
        .into(),
    ];
    menus::show(s, rows, [0.0, 0.0], tx);
    menus::beside(
        s,
        format!("{}-options", spot.key()),
        Side::Bottom,
        Align::End,
    );
}

/// The bars at the right and the lower side of a table, which add a column and a row.
pub fn adders(spot: &Spot, rows: usize, columns: usize) -> Vec<El> {
    let bar = |name: &'static str, change: Change| {
        let spot = spot.clone();
        ui::plain_button(format!("{}-{name}", spot.key()), name)
            .center()
            .radius(4.0)
            .fill(theme::surface())
            .hover_fill(theme::hover())
            .group_opacity(0.0, 1.0)
            .child(Icon::Plus.el(12.0, theme::muted()))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let last = Spot {
                    cell: Some((rows.saturating_sub(1), columns.saturating_sub(1))),
                    ..spot.clone()
                };
                reshape(s, &last, change, tx);
            })
    };
    vec![
        bar("Add column", Change::AddColumn(columns)).w(14.0).pin(
            None,
            Some(0.0),
            Some(-18.0),
            Some(0.0),
        ),
        bar("Add row", Change::AddRow(rows))
            .h(14.0)
            .pin(Some(0.0), None, Some(0.0), Some(-18.0)),
    ]
}
