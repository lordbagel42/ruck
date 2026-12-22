//! What keys, typed marks and buttons do to the parts of a canvas.

use rune::{Block as Line, Key, KeyEvent, Mark, TextEdit, Tx};
use taut_slack::Id;
use taut_slack::body::Inline;
use taut_slack::canvas::Kind;

use super::doc::{Doc, Item};
use super::{Menu, Spot, files, found, range, touched};
use crate::composer::{complete, draft};
use crate::state::State;

const MAX_DEPTH: u8 = 5;

/// Runs a change on a canvas that also needs the state.
pub(super) fn with<T>(
    s: &mut State,
    id: &Id,
    change: impl FnOnce(&State, &mut Doc) -> T,
) -> Option<T> {
    let mut doc = s.canvas.docs.remove(id)?;
    let out = change(s, &mut doc);
    s.canvas.docs.insert(id.clone(), doc);
    Some(out)
}

/// Puts the caret into a part, at a place in its text.
pub(super) fn go(s: &mut State, spot: &Spot, caret: usize, tx: &mut Tx) {
    if let Some(edit) = s.canvas.edit_mut(spot) {
        edit.set_caret(caret.min(edit.text.len()));
    }
    s.canvas.last = Some(spot.clone());
    s.canvas.menu = None;
    if let Some(doc) = s.canvas.docs.get_mut(&spot.canvas) {
        doc.watch((spot.part, spot.cell));
    }
    tx.focus_when_shown(spot.key(), false);
}

pub fn write_at_end(s: &mut State, id: &Id, tx: &mut Tx) {
    let Some(doc) = s.canvas.docs.get(id).filter(|doc| doc.editable) else {
        return;
    };
    let last = doc.parts.last();
    let last = last.filter(|part| part.is_blank() && part.frame.is_none());
    let key = match last {
        Some(part) => Some(part.key),
        None => with(s, id, |s, doc| {
            let at = doc.parts.len();
            let key = doc.insert(s, at, Kind::Text, Vec::new());
            doc.parts[at].frame = None;
            key
        }),
    };
    if let Some(key) = key {
        go(s, &Spot::new(id, key), 0, tx);
    }
}

/// A key in a text field of the canvas. Returns whether it did something here.
pub fn on_key(s: &mut State, spot: &Spot, event: &KeyEvent, tx: &mut Tx) -> bool {
    if let Some(Menu::Slash(active)) = s.canvas.menu
        && let Some(done) = on_menu_key(s, spot, active, event, tx)
    {
        return done;
    }
    let place = complete::Field::Canvas(spot.clone());
    if complete::on_key(s, &place, event, tx) {
        return true;
    }
    let redo = event.is_command('y') || (event.is_command('z') && event.mods.shift);
    if redo || event.is_command('z') {
        undo(s, &spot.canvas, redo, tx);
        return true;
    }
    if let Some(done) = range::on_key(s, spot, event, tx) {
        return done;
    }
    if range::start(s, spot, event, tx) {
        return true;
    }
    let mods = &event.mods;
    let command = mods.cmd || mods.ctrl;
    if command {
        if let Some(mark) = shortcut(event) {
            toggle(s, spot, &mark, tx);
            return true;
        }
        if mods.alt
            && let Key::Command(digit) = event.key
            && let Some(item) = match digit {
                '0' => Some(Item::Text),
                '1' => Some(Item::Big),
                '2' => Some(Item::Medium),
                '3' => Some(Item::Small),
                _ => None,
            }
        {
            pick(s, &spot.canvas, item, tx);
            return true;
        }
        return false;
    }
    if mods.alt {
        return false;
    }
    let top = event.key == Key::Up;
    if (top || event.key == Key::Down)
        && !mods.shift
        && tx.input_at_visual_edge(&spot.key(), top) == Some(true)
    {
        return step(s, spot, top, tx);
    }
    if spot.cell.is_some() {
        return match event.key {
            Key::Tab => step_cell(s, spot, mods.shift, tx),
            _ => false,
        };
    }
    let Some(part) = s.canvas.part_mut(spot) else {
        return false;
    };
    let (kind, text) = (part.kind.clone(), &part.edit);
    let (from, to) = text.range();
    let (at_start, at_end) = (to == 0, from == text.text.len());
    match event.key {
        Key::Enter if !mods.shift => {
            if kind == Kind::Code {
                // An empty last line leaves the block.
                if !(at_end && text.text.ends_with('\n')) {
                    return false;
                }
                let length = text.text.len();
                cut(&mut part.edit, length - 1..length);
                add_below(s, spot, Kind::Text, tx);
            } else {
                split(s, spot, tx);
            }
            true
        }
        Key::Backspace if at_start => {
            back(s, spot, &kind, tx);
            true
        }
        Key::Delete if at_end && from == to => {
            let next = with(s, &spot.canvas, |_, doc| {
                let next = doc.parts.get(doc.at(spot.part)? + 1)?;
                next.has_text().then_some(next.key)
            });
            match next.flatten() {
                Some(next) => merge_up(s, &Spot::new(&spot.canvas, next), tx),
                None => false,
            }
        }
        Key::Tab if kind.depth().is_some() => {
            if let Some(doc) = s.canvas.docs.get_mut(&spot.canvas) {
                doc.remember();
            }
            nest(s, spot, mods.shift, tx);
            true
        }
        Key::Tab if kind == Kind::Code && !mods.shift => {
            part.edit.insert("    ");
            touched(s, &spot.canvas, tx);
            true
        }
        Key::Left if at_start && from == to && !mods.shift => step(s, spot, true, tx),
        Key::Right if at_end && from == to && !mods.shift => step(s, spot, false, tx),
        _ => false,
    }
}

fn undo(s: &mut State, id: &Id, forth: bool, tx: &mut Tx) {
    s.canvas.range = None;
    let doc = s.canvas.docs.get_mut(id);
    let Some((part, cell)) = doc.and_then(|doc| doc.undo(forth)) else {
        return;
    };
    let spot = Spot {
        cell,
        ..Spot::new(id, part)
    };
    let caret = s.canvas.edit_mut(&spot).map_or(0, |edit| edit.focus);
    go(s, &spot, caret, tx);
    touched(s, id, tx);
}

fn on_menu_key(
    s: &mut State,
    spot: &Spot,
    active: usize,
    event: &KeyEvent,
    tx: &mut Tx,
) -> Option<bool> {
    let items = found(s, spot);
    let count = items.len();
    match event.key {
        Key::Up | Key::Down if count > 0 => {
            let step = if event.key == Key::Down { 1 } else { count - 1 };
            s.canvas.menu = Some(Menu::Slash((active + step) % count));
        }
        Key::Enter | Key::Tab if count > 0 => {
            cut_slash(s);
            pick(s, &spot.canvas, items[active.min(count - 1)], tx);
        }
        Key::Escape => s.canvas.menu = None,
        _ => return None,
    }
    Some(true)
}

/// Keys on a part without text.
pub fn on_block_key(s: &mut State, spot: &Spot, event: &KeyEvent, tx: &mut Tx) -> bool {
    match event.key {
        Key::Backspace | Key::Delete => {
            step(s, spot, true, tx);
            with(s, &spot.canvas, |_, doc| {
                doc.remember();
                if let Some(at) = doc.at(spot.part) {
                    doc.remove(at);
                }
            });
            touched(s, &spot.canvas, tx);
            true
        }
        Key::Enter => {
            add_below(s, spot, Kind::Text, tx);
            true
        }
        Key::Up | Key::Left => step(s, spot, true, tx),
        Key::Down | Key::Right => step(s, spot, false, tx),
        _ => false,
    }
}

pub(super) fn shortcut(event: &KeyEvent) -> Option<Mark> {
    let Key::Command(typed) = event.key else {
        return None;
    };
    Some(match (typed.to_ascii_lowercase(), event.mods.shift) {
        ('b', false) => Mark::Bold,
        ('i', false) => Mark::Italic,
        ('u', false) => Mark::Underline,
        ('x', true) => Mark::Strike,
        ('c', true) => Mark::Code,
        _ => return None,
    })
}

fn cut(edit: &mut TextEdit, range: std::ops::Range<usize>) {
    edit.set_selection(range.start, range.end);
    edit.insert("");
}

/// Removes what the user typed to open the menu.
pub fn cut_slash(s: &mut State) {
    if let Some(spot) = s.canvas.last.clone()
        && let Some(edit) = s.canvas.edit_mut(&spot)
    {
        let length = edit.text.len();
        cut(edit, 0..length);
    }
}

/// The caret goes to the part above or below, and keeps its column.
fn step(s: &mut State, spot: &Spot, up: bool, tx: &mut Tx) -> bool {
    let cell = |row: usize, column: usize| Some((row, column));
    let next = with(s, &spot.canvas, |_, doc| {
        let at = doc.at(spot.part)?;
        if let Some((row, column)) = spot.cell {
            let row = if up {
                row.checked_sub(1)
            } else {
                Some(row + 1)
            };
            if let Some(row) = row.filter(|row| *row < doc.parts[at].cells.len()) {
                return Some(Spot {
                    cell: cell(row, column),
                    ..spot.clone()
                });
            }
        }
        let mut others: Box<dyn Iterator<Item = _>> = if up {
            Box::new(doc.parts[..at].iter().rev())
        } else {
            Box::new(doc.parts[at + 1..].iter())
        };
        let part = others.find(|part| part.has_text() || !part.cells.is_empty())?;
        let row = if up {
            part.cells.len().saturating_sub(1)
        } else {
            0
        };
        Some(Spot {
            cell: (!part.cells.is_empty()).then_some((row, 0)),
            ..Spot::new(&spot.canvas, part.key)
        })
    });
    let Some(next) = next.flatten() else {
        return false;
    };
    let x = tx.input_caret(&spot.key()).map(|[x, ..]| x);
    let end = if up { usize::MAX } else { 0 };
    go(s, &next, end, tx);
    if let Some(x) = x {
        let key = next.key();
        tx.text_offset_on_edge_line(key, !up, x, move |s: &mut State, at, _| {
            if let (Some(at), Some(edit)) = (at, s.canvas.edit_mut(&next)) {
                edit.set_caret(at);
            }
        });
    }
    true
}

/// Goes through the cells of a table. After the last one the text goes on.
fn step_cell(s: &mut State, spot: &Spot, back: bool, tx: &mut Tx) -> bool {
    let Some((row, column)) = spot.cell else {
        return false;
    };
    let next = s.canvas.part_mut(spot).and_then(|part| {
        let columns = part.cells.first()?.len();
        let at = row * columns + column;
        let next = if back { at.checked_sub(1)? } else { at + 1 };
        (next < columns * part.cells.len()).then_some((next / columns, next % columns))
    });
    match next {
        Some(cell) => {
            let next = Spot {
                cell: Some(cell),
                ..spot.clone()
            };
            go(s, &next, usize::MAX, tx);
            true
        }
        None => {
            let outside = Spot {
                cell: None,
                ..spot.clone()
            };
            step(s, &outside, back, tx)
        }
    }
}

fn add_below(s: &mut State, spot: &Spot, kind: Kind, tx: &mut Tx) {
    let new = with(s, &spot.canvas, |s, doc| {
        doc.remember();
        let at = doc.at(spot.part)?;
        Some(doc.insert(s, at + 1, kind, Vec::new()))
    });
    if let Some(new) = new.flatten() {
        go(s, &Spot::new(&spot.canvas, new), 0, tx);
    }
    touched(s, &spot.canvas, tx);
}

/// Return: the text behind the caret goes to a new part.
pub(super) fn split(s: &mut State, spot: &Spot, tx: &mut Tx) {
    let new = with(s, &spot.canvas, |s, doc| {
        doc.remember();
        let at = doc.at(spot.part)?;
        let part = &mut doc.parts[at];
        if part.edit.text.is_empty() && part.kind != Kind::Text {
            // An empty item ends the list.
            part.kind = Kind::Text;
            return None;
        }
        if part.edit.text.is_empty() && doc.leave_frame(at, false) {
            return Some(spot.part);
        }
        let part = &mut doc.parts[at];
        let (from, to) = part.edit.range();
        let length = part.edit.text.len();
        let rest = draft::inlines(&part.edit, to..length);
        // At the start the new part goes above, so that this one keeps its ID.
        if from == 0 && length > to && to == 0 && !part.is_title {
            let kind = match &part.kind {
                kind if kind.depth().is_some() => fresh(kind),
                _ => Kind::Text,
            };
            doc.insert(s, at, kind, Vec::new());
            return None;
        }
        let kind = match &part.kind {
            Kind::Heading(_) => Kind::Text,
            kind => fresh(kind),
        };
        cut(&mut part.edit, from..length);
        Some(doc.insert(s, at + 1, kind, rest))
    });
    if let Some(new) = new.flatten() {
        go(s, &Spot::new(&spot.canvas, new), 0, tx);
    }
    touched(s, &spot.canvas, tx);
}

/// The kind for the item after this one, which is not done yet.
fn fresh(kind: &Kind) -> Kind {
    match kind {
        Kind::Check { depth, .. } => Kind::Check {
            depth: *depth,
            done: false,
        },
        kind => kind.clone(),
    }
}

/// Backspace at the start: first the format goes, then the line joins the one above.
fn back(s: &mut State, spot: &Spot, kind: &Kind, tx: &mut Tx) {
    match kind {
        Kind::Text => {
            merge_up(s, spot, tx);
        }
        kind if kind.depth().is_some_and(|depth| depth > 0) => nest(s, spot, true, tx),
        _ => {
            if let Some(doc) = s.canvas.docs.get_mut(&spot.canvas) {
                doc.remember();
            }
            if let Some(part) = s.canvas.part_mut(spot).filter(|part| !part.is_title) {
                part.kind = Kind::Text;
                touched(s, &spot.canvas, tx);
            }
        }
    }
}

/// Joins a part with the one above it.
fn merge_up(s: &mut State, spot: &Spot, tx: &mut Tx) -> bool {
    enum To {
        Text(u64, usize),
        Block,
        Nothing,
    }
    let to = with(s, &spot.canvas, |s, doc| {
        let Some(at) = doc.at(spot.part).filter(|at| *at > 0) else {
            return To::Nothing;
        };
        doc.remember();
        if doc.leave_frame(at, true) {
            return To::Text(spot.part, 0);
        }
        if doc.starts_frame(at) {
            // What is in a box stays there.
            return To::Block;
        }
        let above = &doc.parts[at - 1];
        if doc.parts[at].frame != above.frame && !doc.parts[at].is_blank() {
            return To::Block;
        }
        if !above.has_text() {
            // A divider goes at once. A table or file stays, and an empty line below it goes.
            if above.kind == Kind::Divider {
                doc.remove(at - 1);
            } else if doc.parts[at].is_blank() {
                doc.remove(at);
            }
            return To::Block;
        }
        let part = doc.remove(at);
        let above = &mut doc.parts[at - 1];
        let caret = above.edit.text.len();
        let text: Vec<Inline> = above.text().into_iter().chain(part.text()).collect();
        above.edit = if above.kind == Kind::Code {
            let mut edit = above.edit.clone();
            edit.set_caret(caret);
            edit.insert(&part.edit.text);
            edit
        } else {
            draft::paragraph(s, &text)
        };
        To::Text(above.key, caret)
    });
    match to {
        Some(To::Text(key, caret)) => go(s, &Spot::new(&spot.canvas, key), caret, tx),
        Some(To::Block) => {}
        _ => return false,
    }
    touched(s, &spot.canvas, tx);
    true
}

pub(super) fn nest(s: &mut State, spot: &Spot, out: bool, tx: &mut Tx) {
    let changed = with(s, &spot.canvas, |_, doc| {
        let at = doc.at(spot.part)?;
        // An item goes at most one step deeper than the one above it.
        let above = at.checked_sub(1).and_then(|at| doc.parts[at].kind.depth());
        let limit = above.map_or(0, |depth| depth + 1).min(MAX_DEPTH);
        match &mut doc.parts[at].kind {
            Kind::Bullet { depth } | Kind::Number { depth, .. } | Kind::Check { depth, .. } => {
                let next = if out {
                    depth.saturating_sub(1)
                } else {
                    (*depth + 1).min(limit)
                };
                (next != *depth).then(|| *depth = next)
            }
            _ => None,
        }
    });
    if changed.flatten().is_some() {
        touched(s, &spot.canvas, tx);
    }
}

/// Puts an item in, or gives the part with the caret that format.
pub fn pick(s: &mut State, id: &Id, item: Item, tx: &mut Tx) {
    s.canvas.menu = None;
    let last = s.canvas.last.clone().filter(|spot| spot.canvas == *id);
    let alone = matches!(item, Item::Divider | Item::Table);
    let Some(spot) = last else {
        write_at_end(s, id, tx);
        if s.canvas.last.is_some() {
            pick(s, id, item, tx);
        }
        return;
    };
    if item == Item::File {
        return files::pick(&spot, tx);
    }
    if !alone && range::of(s, id).is_some() {
        range::pick_all(s, id, item, tx);
        return tx.focus(spot.key(), false);
    }
    let next = with(s, id, |s, doc| {
        doc.remember();
        let at = doc.at(spot.part)?;
        let columns = match item {
            Item::Callout => Some(None),
            Item::TwoColumns => Some(Some(2)),
            Item::ThreeColumns => Some(Some(3)),
            _ => None,
        };
        if let Some(columns) = columns {
            let mut at = at;
            if doc.parts[at].is_title || !doc.parts[at].has_text() {
                at += 1;
                doc.insert(s, at, Kind::Text, Vec::new());
                doc.parts[at].frame = None;
            }
            doc.enclose(s, at, columns);
            return Some(doc.parts[at].key);
        }
        let part = &mut doc.parts[at];
        if alone || !part.has_text() || part.is_title {
            let blank = part.is_blank();
            let mut new = doc.insert(s, at + 1, item.kind(0), Vec::new());
            if alone && item == Item::Divider {
                new = doc.insert(s, at + 2, Kind::Text, Vec::new());
            }
            if blank {
                doc.remove(at);
            }
            return Some(new);
        }
        let depth = part.kind.depth().unwrap_or(0);
        let kind = if item.is(&part.kind) {
            Kind::Text
        } else {
            item.kind(depth)
        };
        Some(doc.turn(s, at, kind))
    });
    if let Some(key) = next.flatten() {
        let next = Spot {
            cell: (item == Item::Table).then_some((0, 0)),
            ..Spot::new(id, key)
        };
        let caret = s.canvas.edit_mut(&next).map_or(0, |edit| edit.focus);
        go(s, &next, caret, tx);
    }
    touched(s, id, tx);
}

/// Gives the selected text a format.
pub fn mark(s: &mut State, id: &Id, mark: Mark, tx: &mut Tx) {
    let last = s.canvas.last.clone().filter(|spot| spot.canvas == *id);
    if let Some(spot) = last {
        if range::of(s, id).is_some() {
            range::mark_all(s, id, &mark, tx);
        } else {
            toggle(s, &spot, &mark, tx);
        }
        tx.focus(spot.key(), false);
    }
}

fn toggle(s: &mut State, spot: &Spot, mark: &Mark, tx: &mut Tx) {
    if let Some(doc) = s.canvas.docs.get_mut(&spot.canvas) {
        doc.remember();
    }
    if let Some(edit) = s.canvas.edit_mut(spot) {
        edit.toggle_mark(mark.clone());
        touched(s, &spot.canvas, tx);
    }
}

/// Turns typed marks at the start of a line into a format, such as `# ` or `[] `.
pub fn shape(s: &mut State, spot: &Spot, tx: &mut Tx) -> bool {
    let Some(part) = s.canvas.part_mut(spot) else {
        return false;
    };
    let depth = part.kind.depth().unwrap_or(0);
    let caret = part.edit.focus;
    let typed = part.edit.text.get(..caret).unwrap_or_default();
    let item = match (&part.kind, typed) {
        (Kind::Text, "# ") => Item::Big,
        (Kind::Text, "## ") => Item::Medium,
        (Kind::Text, "### ") => Item::Small,
        (Kind::Text, "- " | "* ") => Item::Bullets,
        (Kind::Text, "1. " | "1) ") => Item::Numbers,
        (Kind::Text | Kind::Bullet { .. }, "[] " | "[ ] ") => Item::Checks,
        (Kind::Text, "> ") => Item::Quote,
        (Kind::Text, "```") => Item::Code,
        (Kind::Text, "---") => Item::Divider,
        _ => return false,
    };
    if let Some(doc) = s.canvas.docs.get_mut(&spot.canvas) {
        doc.remember();
    }
    let Some(part) = s.canvas.part_mut(spot) else {
        return false;
    };
    cut(&mut part.edit, 0..caret);
    part.edit.set_block(Line::Paragraph);
    if matches!(item, Item::Code | Item::Divider) {
        s.canvas.last = Some(spot.clone());
        pick(s, &spot.canvas, item, tx);
    } else {
        part.kind = item.kind(depth);
    }
    true
}
