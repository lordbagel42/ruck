//! A selection that goes over more than one part of a canvas. The field where it starts keeps the
//! caret and shows its own share. The others only show a highlight.

use rune::{ClipboardContent, InputPress, Key, KeyEvent, Mark, PointerEvent, Tx};
use taut_slack::Id;
use taut_slack::body::Inline;
use taut_slack::canvas::{self, Block, Kind};

use super::doc::{Doc, Item, Part};
use super::{Spot, keys, touched};
use crate::composer::draft;
use crate::state::State;

/// A part's key, and a place in its text.
pub type Place = (u64, usize);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Range {
    pub canvas: Id,
    pub anchor: Place,
    pub focus: Place,
}

/// A range in the order of the canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ends {
    pub first: usize,
    pub from: usize,
    pub last: usize,
    pub to: usize,
}

impl Range {
    pub fn ends(&self, doc: &Doc) -> Option<Ends> {
        let (anchor, focus) = (doc.at(self.anchor.0)?, doc.at(self.focus.0)?);
        let ((first, from), (last, to)) = if anchor <= focus {
            ((anchor, self.anchor.1), (focus, self.focus.1))
        } else {
            ((focus, self.focus.1), (anchor, self.anchor.1))
        };
        (first != last).then_some(Ends {
            first,
            from,
            last,
            to,
        })
    }
}

impl Ends {
    /// The bytes that are selected in a part. For a part without text, whether it is.
    pub fn within(&self, doc: &Doc, at: usize) -> Option<(usize, usize)> {
        if at < self.first || at > self.last {
            return None;
        }
        let length = doc.parts[at].edit.text.len();
        let from = if at == self.first { self.from } else { 0 };
        let to = if at == self.last { self.to } else { length };
        Some((from.min(length), to.min(length)))
    }
}

/// The range of a canvas, where it has one.
pub fn of(s: &State, id: &Id) -> Option<Ends> {
    let range = s
        .canvas
        .range
        .as_ref()
        .filter(|range| range.canvas == *id)?;
    range.ends(s.canvas.docs.get(id)?)
}

/// What a field shows as selected. The one where the range starts does that itself.
pub fn shade(s: &State, spot: &Spot) -> Option<std::ops::Range<usize>> {
    let range = s.canvas.range.as_ref()?;
    if range.canvas != spot.canvas || spot.cell.is_some() || range.anchor.0 == spot.part {
        return None;
    }
    let doc = s.canvas.docs.get(&spot.canvas)?;
    let (from, to) = range.ends(doc)?.within(doc, doc.at(spot.part)?)?;
    Some(from..to)
}

/// The field where the range starts selects up to its end, so that a typed letter takes its place.
fn hold(s: &mut State) {
    let Some(range) = s.canvas.range.clone() else {
        return;
    };
    let Some(doc) = s.canvas.docs.get_mut(&range.canvas) else {
        return;
    };
    let forward = doc.at(range.anchor.0) <= doc.at(range.focus.0);
    if let Some(part) = doc.part_mut(range.anchor.0) {
        let length = part.edit.text.len();
        let anchor = range.anchor.1.min(length);
        let end = if forward { length } else { 0 };
        if (part.edit.anchor, part.edit.focus) != (anchor, end) {
            part.edit.set_selection(anchor, end);
        }
    }
}

fn set(s: &mut State, id: &Id, anchor: Place, focus: Place) {
    s.canvas.range = (anchor.0 != focus.0).then(|| Range {
        canvas: id.clone(),
        anchor,
        focus,
    });
    s.canvas.menu = None;
    hold(s);
}

/// The caret moved in a field.
pub fn selected(s: &mut State, spot: &Spot) {
    let Some(range) = &s.canvas.range else { return };
    if range.canvas == spot.canvas && range.anchor.0 == spot.part && spot.cell.is_none() {
        hold(s);
    } else {
        s.canvas.range = None;
    }
}

// ---- the pointer ----

/// A press in a field starts a range, or with Shift ends the one that starts at the caret.
pub fn pressed(s: &mut State, spot: &Spot, press: &InputPress) -> bool {
    let offset = press.offset().unwrap_or(0);
    let last = s.canvas.last.clone();
    if press.mods().shift
        && let Some(last) = last.filter(|last| last.canvas == spot.canvas && last.cell.is_none())
        && last.part != spot.part
        && spot.cell.is_none()
    {
        let anchor = match &s.canvas.range {
            Some(range) => range.anchor,
            None => {
                let edit = s.canvas.edit_mut(&last);
                (last.part, edit.map_or(0, |edit| edit.anchor))
            }
        };
        set(s, &spot.canvas, anchor, (spot.part, offset));
        return true;
    }
    s.canvas.range = None;
    s.canvas.pressed = spot.cell.is_none().then(|| (spot.clone(), offset));
    false
}

/// The pointer moves over a part.
pub fn moved(s: &mut State, spot: &Spot, event: &PointerEvent, tx: &mut Tx) {
    if !event.pressing {
        s.canvas.pressed = None;
    }
    let Some((start, offset)) = s.canvas.pressed.clone() else {
        return tx.live_only();
    };
    if start.canvas != spot.canvas {
        return tx.live_only();
    }
    if start.part == spot.part {
        if s.canvas.range.take().is_none() {
            tx.live_only();
        }
        return;
    }
    let has_text = s.canvas.part_mut(spot).is_some_and(|part| part.has_text());
    let (id, part) = (spot.canvas.clone(), spot.part);
    if !has_text {
        return set(s, &id, (start.part, offset), (part, 0));
    }
    let (x, y) = (event.window_x, event.window_y);
    tx.text_offset_at(spot.key(), x, y, move |s: &mut State, at, _| {
        if let Some(at) = at {
            set(s, &id, (start.part, offset), (part, at));
        }
    });
}

// ---- keys ----

/// Shift and an arrow on the edge of a field, or Ctrl+A in a field that is all selected.
pub fn start(s: &mut State, spot: &Spot, event: &KeyEvent, tx: &mut Tx) -> bool {
    if spot.cell.is_some() || s.canvas.range.is_some() {
        return false;
    }
    let Some(doc) = s.canvas.docs.get(&spot.canvas) else {
        return false;
    };
    let Some(at) = doc.at(spot.part) else {
        return false;
    };
    let edit = &doc.parts[at].edit;
    let (from, to) = edit.range();
    if event.is_command('a') && !event.mods.shift {
        let all = from == 0 && to == edit.text.len();
        if !all || doc.parts.len() < 2 {
            return false;
        }
        all_of(s, &spot.canvas, tx);
        return true;
    }
    if !event.mods.shift || event.mods.alt || event.mods.ctrl || event.mods.cmd {
        return false;
    }
    let end = edit.text.len();
    // Until the end of its text the field does it alone.
    let back = match event.key {
        Key::Up | Key::Left if edit.focus == 0 => true,
        Key::Down | Key::Right if edit.focus == end => false,
        _ => return false,
    };
    let next = if back {
        at.checked_sub(1)
    } else {
        Some(at + 1)
    };
    let Some(next) = next.and_then(|next| doc.parts.get(next)) else {
        return false;
    };
    let line = matches!(event.key, Key::Up | Key::Down);
    let length = next.edit.text.len();
    let focus = match (back, line) {
        (true, true) | (false, false) => 0,
        (true, false) | (false, true) => length,
    };
    let (anchor, focus) = ((spot.part, edit.anchor), (next.key, focus));
    set(s, &spot.canvas, anchor, focus);
    true
}

/// Selects from one place to another one.
pub fn between(s: &mut State, id: &Id, from: Place, to: Place, tx: &mut Tx) {
    s.canvas.last = Some(Spot::new(id, from.0));
    tx.focus(Spot::new(id, from.0).key(), false);
    set(s, id, from, to);
}

/// Selects the whole canvas.
fn all_of(s: &mut State, id: &Id, tx: &mut Tx) {
    let Some(doc) = s.canvas.docs.get(id) else {
        return;
    };
    let text = |part: &&Part| part.has_text();
    let (Some(first), Some(last)) = (doc.parts.iter().find(text), doc.parts.last()) else {
        return;
    };
    let (first, last) = ((first.key, 0), (last.key, last.edit.text.len()));
    between(s, id, first, last, tx);
}

/// A key while a range is there. Returns nothing where the field takes the key.
pub fn on_key(s: &mut State, spot: &Spot, event: &KeyEvent, tx: &mut Tx) -> Option<bool> {
    let id = spot.canvas.clone();
    let range = s.canvas.range.clone().filter(|range| range.canvas == id)?;
    let ends = of(s, &id)?;
    let mods = &event.mods;
    if let Some(mark) = keys::shortcut(event).filter(|_| mods.ctrl || mods.cmd) {
        mark_all(s, &id, &mark, tx);
        return Some(true);
    }
    if let Key::Command(typed) = event.key {
        return match typed.to_ascii_lowercase() {
            'a' => {
                all_of(s, &id, tx);
                Some(true)
            }
            // An empty selection in the first field would copy nothing.
            'c' | 'x' if !mods.shift => {
                tx.copy_rich(copy(s, &id)?);
                if typed.eq_ignore_ascii_case(&'x') {
                    delete(s, &id, tx);
                }
                Some(true)
            }
            _ => None,
        };
    }
    if mods.ctrl || mods.cmd || mods.alt {
        return None;
    }
    match event.key {
        Key::Backspace | Key::Delete => delete(s, &id, tx),
        Key::Enter => {
            delete(s, &id, tx);
            if let Some(spot) = s.canvas.last.clone() {
                keys::split(s, &spot, tx);
            }
        }
        Key::Tab => nest_all(s, &id, ends, mods.shift, tx),
        Key::Escape => collapse(s, &id, range.focus, tx),
        Key::Left | Key::Right | Key::Up | Key::Down if mods.shift => {
            let doc = s.canvas.docs.get(&id)?;
            let focus = extend(doc, range.focus, &event.key)?;
            if focus.0 == range.anchor.0 {
                s.canvas.range = None;
                let edit = s.canvas.edit_mut(&Spot::new(&id, focus.0))?;
                edit.set_selection(range.anchor.1, focus.1);
            } else {
                set(s, &id, range.anchor, focus);
                tx.scroll_into_view(Spot::new(&id, focus.0).key());
            }
        }
        Key::Left | Key::Up | Key::Right | Key::Down if !mods.shift => {
            let doc = s.canvas.docs.get(&id)?;
            let place = if matches!(event.key, Key::Left | Key::Up) {
                (doc.parts[ends.first].key, ends.from)
            } else {
                (doc.parts[ends.last].key, ends.to)
            };
            collapse(s, &id, place, tx);
        }
        _ => return None,
    }
    Some(true)
}

/// Where the moving end goes. A line key goes to the end of a part, and then to the next one.
fn extend(doc: &Doc, (key, offset): Place, by: &Key) -> Option<Place> {
    let at = doc.at(key)?;
    let text = &doc.parts[at].edit.text;
    let back = matches!(by, Key::Left | Key::Up);
    let edge = if back { 0 } else { text.len() };
    if offset.min(text.len()) != edge {
        let step = match by {
            Key::Left => text[..offset].char_indices().next_back().map(|(at, _)| at),
            Key::Right => text[offset..].chars().next().map(|c| offset + c.len_utf8()),
            _ => Some(edge),
        };
        return Some((key, step.unwrap_or(edge)));
    }
    let next = if back {
        at.checked_sub(1)
    } else {
        Some(at + 1)
    };
    let Some(next) = next.and_then(|next| doc.parts.get(next)) else {
        return Some((key, edge));
    };
    let length = next.edit.text.len();
    let offset = match by {
        Key::Left | Key::Down => length,
        _ => 0,
    };
    Some((next.key, offset))
}

fn collapse(s: &mut State, id: &Id, (part, offset): Place, tx: &mut Tx) {
    s.canvas.range = None;
    keys::go(s, &Spot::new(id, part), offset, tx);
}

// ---- what a range does ----

/// The selected blocks. The first and the last one have only their selected text.
fn blocks(doc: &Doc, ends: Ends) -> Vec<Block> {
    let parts = (ends.first..=ends.last).filter_map(|at| {
        let part = &doc.parts[at];
        let mut block = part.block();
        if part.has_text() {
            let (from, to) = ends.within(doc, at)?;
            block.text = draft::inlines(&part.edit, from..to);
            if let Kind::Number { number, .. } = &mut block.kind {
                *number = doc.number(at);
            }
        }
        block.id.clear();
        Some(block)
    });
    parts.collect()
}

pub fn copy(s: &mut State, id: &Id) -> Option<ClipboardContent> {
    let ends = of(s, id)?;
    let blocks = blocks(s.canvas.docs.get(id)?, ends);
    let name = |item: &Inline| draft::pill(s, item).map_or_else(String::new, |(_, label)| label);
    let plain = canvas::plain(&blocks, &name);
    let html = canvas::html(&blocks, &name);
    s.canvas.copied = Some((plain.clone(), blocks));
    Some(ClipboardContent::new(plain).with_html(html))
}

/// Removes the range. What is left of the last part goes behind what is left of the first.
pub fn delete(s: &mut State, id: &Id, tx: &mut Tx) {
    let Some(ends) = of(s, id) else { return };
    if let Some(doc) = s.canvas.docs.get_mut(id) {
        doc.remember();
    }
    join(s, id, ends, tx);
}

fn join(s: &mut State, id: &Id, ends: Ends, tx: &mut Tx) {
    s.canvas.range = None;
    let place = keys::with(s, id, |s, doc| {
        let tail = {
            let part = &doc.parts[ends.last];
            let length = part.edit.text.len();
            if part.has_text() {
                draft::inlines(&part.edit, ends.to.min(length)..length)
            } else {
                Vec::new()
            }
        };
        for at in (ends.first + 1..=ends.last).rev() {
            doc.remove(at);
        }
        if !doc.parts[ends.first].has_text() {
            let key = doc.insert(s, ends.first + 1, Kind::Text, tail);
            doc.remove(ends.first);
            return (key, 0);
        }
        let part = &mut doc.parts[ends.first];
        let from = ends.from.min(part.edit.text.len());
        let mut text = draft::inlines(&part.edit, 0..from);
        text.extend(tail);
        part.write(s, &text);
        (part.key, from)
    });
    if let Some((part, caret)) = place {
        keys::go(s, &Spot::new(id, part), caret, tx);
    }
    touched(s, id, tx);
}

/// The user typed over a range. The field where it starts already has the new text in place of its
/// share, so the rest of the range goes.
pub fn typed(s: &mut State, spot: &Spot, tx: &mut Tx) -> bool {
    let id = spot.canvas.clone();
    let (Some(range), Some(ends)) = (s.canvas.range.clone(), of(s, &id)) else {
        return false;
    };
    let Some(doc) = s.canvas.docs.get(&id) else {
        return false;
    };
    let first = doc.parts[ends.first].key;
    if first == range.anchor.0 {
        let from = doc.parts[ends.first].edit.text.len();
        join(s, &id, Ends { from, ..ends }, tx);
    } else {
        let caret = doc.parts[ends.last].edit.focus;
        join(s, &id, Ends { to: 0, ..ends }, tx);
        keys::go(s, &Spot::new(&id, first), ends.from + caret, tx);
    }
    true
}

fn nest_all(s: &mut State, id: &Id, ends: Ends, out: bool, tx: &mut Tx) {
    if let Some(doc) = s.canvas.docs.get_mut(id) {
        doc.remember();
        let spots: Vec<_> = doc.parts[ends.first..=ends.last]
            .iter()
            .map(|part| Spot::new(id, part.key))
            .collect();
        for spot in spots {
            keys::nest(s, &spot, out, tx);
        }
    }
}

/// Gives all the text a format, or takes it away where all of it has the format.
pub fn mark_all(s: &mut State, id: &Id, mark: &Mark, tx: &mut Tx) {
    let Some(ends) = of(s, id) else { return };
    let Some(doc) = s.canvas.docs.get_mut(id) else {
        return;
    };
    doc.remember();
    let places: Vec<_> = (ends.first..=ends.last)
        .filter_map(|at| Some((at, ends.within(doc, at)?)))
        .filter(|(at, (from, to))| from < to && doc.parts[*at].takes_marks())
        .collect();
    for (at, (from, to)) in &places {
        doc.parts[*at].edit.set_selection(*from, *to);
    }
    let all = places
        .iter()
        .all(|(at, _)| doc.parts[*at].edit.has_mark(mark));
    for (at, _) in &places {
        let edit = &mut doc.parts[*at].edit;
        if all {
            edit.remove_mark(mark);
        } else {
            edit.set_mark(mark.clone());
        }
    }
    hold(s);
    touched(s, id, tx);
}

/// Gives each part of the range a style, such as a list.
pub fn pick_all(s: &mut State, id: &Id, item: Item, tx: &mut Tx) {
    let Some(ends) = of(s, id) else { return };
    let changed = keys::with(s, id, |s, doc| {
        doc.remember();
        let places: Vec<usize> = (ends.first..=ends.last)
            .filter(|at| doc.parts[*at].has_text() && !doc.parts[*at].is_title)
            .collect();
        let all = places.iter().all(|at| item.is(&doc.parts[*at].kind));
        for at in places {
            let depth = doc.parts[at].kind.depth().unwrap_or(0);
            let kind = if all { Kind::Text } else { item.kind(depth) };
            doc.turn(s, at, kind);
        }
    });
    if changed.is_some() {
        hold(s);
        touched(s, id, tx);
    }
}

// ---- pasting ----

/// Takes a paste that has more than one block, or that goes over a range.
pub fn paste(s: &mut State, spot: &Spot, content: &ClipboardContent, tx: &mut Tx) -> bool {
    let id = spot.canvas.clone();
    if spot.cell.is_some() {
        return false;
    }
    let over = of(s, &id).is_some();
    let code = s
        .canvas
        .part_mut(spot)
        .is_some_and(|part| part.kind == Kind::Code);
    if code && !over {
        return false;
    }
    let blocks = read(s, content);
    if blocks.is_empty() || (blocks.len() == 1 && blocks[0].kind == Kind::Text && !over) {
        return false;
    }
    if let Some(doc) = s.canvas.docs.get_mut(&id) {
        doc.remember();
    }
    let mut spot = spot.clone();
    if let Some(ends) = of(s, &id) {
        join(s, &id, ends, tx);
        spot = s.canvas.last.clone().unwrap_or(spot);
    }
    let place = keys::with(s, &id, |s, doc| {
        let at = doc.at(spot.part)?;
        Some(insert(s, doc, at, blocks))
    });
    if let Some((part, caret)) = place.flatten() {
        keys::go(s, &Spot::new(&id, part), caret, tx);
    }
    touched(s, &id, tx);
    true
}

/// The blocks of the clipboard: a canvas's own, those of a web page, or a line each.
fn read(s: &State, content: &ClipboardContent) -> Vec<Block> {
    let plain = content.text();
    if let Some((text, blocks)) = &s.canvas.copied
        && same(text, plain)
    {
        return blocks.clone();
    }
    let letters = |text: &str| text.chars().filter(|c| !c.is_whitespace()).count();
    if let Some(html) = content.html() {
        let blocks = canvas::parse(html);
        let text = canvas::plain(&blocks, &|_| String::new());
        // Text outside of blocks gets lost, and then the plain text is better.
        if letters(&text) * 10 >= letters(plain) * 9 {
            return blocks;
        }
    }
    canvas::lines(plain)
}

/// Some systems change the line ends of what they keep.
fn same(a: &str, b: &str) -> bool {
    a.lines().eq(b.lines())
}

/// Puts blocks in at the caret of a part. Returns the place behind them.
fn insert(s: &State, doc: &mut Doc, at: usize, blocks: Vec<Block>) -> Place {
    let part = &mut doc.parts[at];
    let mut at = at;
    let mut tail = Vec::new();
    if part.has_text() {
        let (from, to) = part.edit.range();
        let length = part.edit.text.len();
        tail = draft::inlines(&part.edit, to..length);
        if to < length || from < to {
            let head = draft::inlines(&part.edit, 0..from);
            part.write(s, &head);
        }
    }
    let mut blocks = blocks.into_iter().peekable();
    let mut place = (part.key, part.edit.text.len());
    let blank = part.is_blank() && !part.is_title;
    if !blank && part.has_text() && blocks.peek().is_some_and(|block| block.kind == Kind::Text) {
        // Plain text goes on in the same line.
        if let Some(block) = blocks.next() {
            let mut text = part.text();
            text.extend(block.text);
            part.write(s, &text);
            place.1 = part.edit.text.len();
        }
    }
    let mut last = at;
    for block in blocks {
        last += 1;
        let key = doc.insert(s, last, block.kind, block.text);
        place = (key, doc.parts[last].edit.text.len());
    }
    if blank && last > at {
        doc.remove(at);
        last -= 1;
        at = last;
    } else {
        at = last;
    }
    if !tail.is_empty() || !doc.parts[at].has_text() {
        if doc.parts[at].has_text() {
            let part = &mut doc.parts[at];
            let mut text = part.text();
            text.extend(tail);
            part.write(s, &text);
        } else {
            place = (doc.insert(s, at + 1, Kind::Text, tail), 0);
        }
    }
    place
}
