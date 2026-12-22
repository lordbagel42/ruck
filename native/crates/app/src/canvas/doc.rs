//! A canvas while the user edits it: a text field for each paragraph, what Slack has of it, and
//! the changes that bring Slack up to date.

use std::rc::Rc;

use rune::TextEdit;
use rustc_hash::FxHashMap;
use taut_slack::Id;
use taut_slack::body::{Inline, Style};
use taut_slack::canvas::{self, Block, Canvas, Change, Frame, Kind, Side};
use taut_slack::model::File;

use crate::composer::draft;
use crate::state::State;

#[derive(Default)]
pub struct Doc {
    pub title: String,
    pub editable: bool,
    pub files: Vec<File>,
    pub parts: Vec<Part>,
    /// Sections that the user removed and Slack still has.
    gone: Vec<String>,
    /// When to save, in the app's time.
    pub due: Option<f64>,
    /// Slack works on changes, and its answer will bring the new IDs.
    pub saving: bool,
    last_key: u64,
    /// Parts that the user removed while they were on their way to Slack, without their IDs.
    lost: Vec<Block>,
    history: History,
}

/// A field of the canvas: its part, and the row and column in a table.
pub type Address = (u64, Option<(usize, usize)>);

/// What brings the canvas back to how it was.
enum Step {
    Field(Address, Box<TextEdit>),
    All(Vec<Part>),
}

#[derive(Default)]
struct History {
    back: Vec<Step>,
    forth: Vec<Step>,
    /// The field with the caret, as it is after the last change.
    field: Option<(Address, TextEdit)>,
    /// Where the user types, and since when nothing changed there.
    typing: Option<(Address, f64)>,
}

/// How many steps the user can take back.
const STEPS: usize = 200;
/// A rest of this many seconds ends a step.
const PAUSE: f64 = 1.0;

/// A block of the canvas.
#[derive(Clone)]
pub struct Part {
    pub key: u64,
    /// Slack's ID. New parts have none until Slack answers, and tables never have one.
    id: String,
    /// What Slack has, or will have once it answers. `None` for a part it never saw.
    base: Option<(Kind, Vec<Inline>)>,
    /// The canvas's title, which is also its first heading.
    pub is_title: bool,
    /// A table's cells are in `cells`, not here.
    pub kind: Kind,
    pub edit: TextEdit,
    pub cells: Vec<Vec<Cell>>,
    /// The name of the file that is on its way to this place.
    pub uploads: Option<String>,
    /// The box around it.
    pub frame: Option<Frame>,
}

/// The boxes that Slack does not have yet count from here.
const NEW_FRAMES: u32 = 1 << 30;

#[derive(Clone)]
pub struct Cell {
    id: String,
    base: Vec<Inline>,
    pub edit: TextEdit,
}

impl Cell {
    pub fn blank(s: &State) -> Self {
        Self {
            id: String::new(),
            base: Vec::new(),
            edit: draft::paragraph(s, &[]),
        }
    }
}

fn read(edit: &TextEdit) -> Vec<Inline> {
    draft::inlines(edit, 0..edit.text.len())
}

fn field(s: &State, kind: &Kind, text: &[Inline]) -> TextEdit {
    match kind {
        Kind::Code => TextEdit::new(taut_slack::body::plain_text(
            &[taut_slack::body::Block::Text(text.to_vec())],
            |_| String::new(),
        ))
        .with_return_inserts_newline(true),
        _ => draft::paragraph(s, text),
    }
}

/// A number depends on the place, so it says nothing about the content.
fn plain_kind(kind: &Kind) -> Kind {
    match kind {
        Kind::Number { depth, .. } => Kind::Number {
            depth: *depth,
            number: 1,
        },
        Kind::Table(_) => Kind::Table(Vec::new()),
        kind => kind.clone(),
    }
}

impl Part {
    fn new(s: &State, key: u64, block: &Block) -> Self {
        let kind = plain_kind(&block.kind);
        let cells = match &block.kind {
            Kind::Table(rows) => {
                let cell = |cell: &Block| {
                    let edit = draft::paragraph(s, &cell.text);
                    Cell {
                        id: cell.id.clone(),
                        base: read(&edit),
                        edit,
                    }
                };
                rows.iter()
                    .map(|row| row.iter().map(cell).collect())
                    .collect()
            }
            _ => Vec::new(),
        };
        Self {
            key,
            id: String::new(),
            base: None,
            is_title: false,
            edit: field(s, &kind, &block.text),
            kind,
            cells,
            uploads: None,
            frame: block.frame,
        }
    }

    /// A part as Slack has it.
    fn known(s: &State, key: u64, block: &Block) -> Self {
        let mut part = Self::new(s, key, block);
        part.id.clone_from(&block.id);
        // Read back, because a field cannot hold everything that Slack's text can.
        part.base = Some(part.content());
        part
    }

    pub fn text(&self) -> Vec<Inline> {
        match self.kind {
            Kind::Code => vec![Inline::Text(self.edit.text.clone(), Style::default())],
            _ => read(&self.edit),
        }
    }

    /// Gives the part another text. The caret goes to its start.
    pub fn write(&mut self, s: &State, text: &[Inline]) {
        let focused = self.edit.focused;
        self.edit = field(s, &self.kind, text);
        self.edit.focused = focused;
    }

    /// Whether its text can be bold and so on.
    pub fn takes_marks(&self) -> bool {
        self.has_text() && self.kind != Kind::Code
    }

    fn content(&self) -> (Kind, Vec<Inline>) {
        (self.kind.clone(), self.text())
    }

    pub fn block(&self) -> Block {
        let (mut kind, text) = self.content();
        if let Kind::Table(rows) = &mut kind {
            let cell = |cell: &Cell| Block {
                id: cell.id.clone(),
                text: read(&cell.edit),
                ..Block::default()
            };
            *rows = self
                .cells
                .iter()
                .map(|row| row.iter().map(cell).collect())
                .collect();
        }
        Block {
            id: self.id.clone(),
            kind,
            text,
            frame: self.frame,
        }
    }

    /// Whether the user can write in it.
    pub fn has_text(&self) -> bool {
        !matches!(
            self.kind,
            Kind::Divider | Kind::Table(_) | Kind::File(_) | Kind::Card(_)
        )
    }

    pub fn is_blank(&self) -> bool {
        self.kind == Kind::Text && self.edit.text.trim().is_empty()
    }

    /// Whether Slack cannot take it yet: an empty line, or a file that is on its way.
    fn waits(&self) -> bool {
        let uploads = matches!(&self.kind, Kind::File(id) if id.is_empty());
        uploads || self.is_blank()
    }

    fn is_table(&self) -> bool {
        matches!(self.kind, Kind::Table(_))
    }

    /// What finds a part of Slack's canvas again: its ID, or that of a table's first cell.
    pub fn name(&self) -> &str {
        match self.cells.first().and_then(|row| row.first()) {
            Some(cell) => &cell.id,
            None => &self.id,
        }
    }
}

fn name(block: &Block) -> &str {
    match &block.kind {
        Kind::Table(rows) => rows
            .first()
            .and_then(|row| row.first())
            .map_or("", |cell| &cell.id),
        _ => &block.id,
    }
}

impl Doc {
    fn key(&mut self) -> u64 {
        self.last_key += 1;
        self.last_key
    }

    pub fn at(&self, key: u64) -> Option<usize> {
        self.parts.iter().position(|part| part.key == key)
    }

    pub fn part_mut(&mut self, key: u64) -> Option<&mut Part> {
        self.parts.iter_mut().find(|part| part.key == key)
    }

    /// Puts a new part at a place and returns its key. It goes into the box of the part above it.
    pub fn insert(&mut self, s: &State, at: usize, kind: Kind, text: Vec<Inline>) -> u64 {
        let key = self.key();
        let above = at.checked_sub(1).and_then(|at| self.parts.get(at));
        let block = Block {
            // Slack puts no table into a box.
            frame: above
                .and_then(|part| part.frame)
                .filter(|_| !matches!(kind, Kind::Table(_))),
            kind,
            text,
            ..Block::default()
        };
        self.parts.insert(at, Part::new(s, key, &block));
        key
    }

    pub fn remove(&mut self, at: usize) -> Part {
        let part = self.parts.remove(at);
        self.forget(&part);
        part
    }

    /// Lets Slack remove what it has of a part.
    fn forget(&mut self, part: &Part) {
        if part.name().is_empty() {
            if part.base.is_some() {
                self.lost.push(bare(&part.block()));
            }
        } else if part.id.is_empty() {
            let cells = part.cells.iter().flatten();
            self.gone.extend(cells.map(|cell| cell.id.clone()));
        } else {
            self.gone.push(part.id.clone());
        }
    }

    /// Changes the rows and columns of a table. Slack can only change the text of a cell, so a new
    /// table takes the place of the old one there.
    pub fn reshape(&mut self, key: u64, change: impl FnOnce(&mut Vec<Vec<Cell>>)) {
        let Some(at) = self.at(key) else { return };
        let old = self.parts[at].clone();
        self.forget(&old);
        let part = &mut self.parts[at];
        renew(part);
        change(&mut part.cells);
        if part.cells.first().is_none_or(Vec::is_empty) {
            self.parts.remove(at);
        }
    }

    /// Gives a part another kind. Returns its key, which can be a new one.
    pub fn turn(&mut self, s: &State, at: usize, kind: Kind) -> u64 {
        let part = &mut self.parts[at];
        if (kind == Kind::Code) == (part.kind == Kind::Code) {
            part.kind = kind;
            return part.key;
        }
        // Code holds no formats, so the field starts over with the plain text.
        let text = part.text();
        let key = self.insert(s, at + 1, kind, text);
        self.remove(at);
        key
    }

    // ---- boxes ----

    /// How many parts from here on are in a box that fits.
    pub fn length(&self, at: usize, fits: impl Fn(Frame) -> bool) -> usize {
        let parts = self.parts[at..].iter();
        parts
            .take_while(|part| part.frame.is_some_and(&fits))
            .count()
    }

    /// Whether the layout has another column at the right of this one.
    pub fn goes_on_right(&self, frame: Frame) -> bool {
        let Side::Column(here) = frame.side else {
            return false;
        };
        let mut frames = self.parts.iter().filter_map(|part| part.frame);
        frames.any(|other| {
            other.number == frame.number
                && matches!(other.side, Side::Column(there) if there > here)
        })
    }

    /// Whether the part starts its callout or column.
    pub fn starts_frame(&self, at: usize) -> bool {
        let frame = self.parts[at].frame;
        frame.is_some()
            && at
                .checked_sub(1)
                .is_none_or(|at| self.parts[at].frame != frame)
    }

    /// Whether the part ends its callout or column.
    fn ends_frame(&self, at: usize) -> bool {
        let frame = self.parts[at].frame;
        frame.is_some()
            && self
                .parts
                .get(at + 1)
                .is_none_or(|part| part.frame != frame)
    }

    /// Puts a part into a new callout, or into the first of some columns.
    pub fn enclose(&mut self, s: &State, at: usize, columns: Option<u8>) {
        if self.parts[at].frame.is_some() || self.parts[at].is_title {
            return;
        }
        let number = NEW_FRAMES + self.key() as u32;
        let side = columns.map_or(Side::Callout, |_| Side::Column(0));
        self.put_in(at, Some(Frame { number, side }));
        for column in 1..columns.unwrap_or(1) {
            let at = at + usize::from(column);
            self.insert(s, at, Kind::Text, Vec::new());
            let side = Side::Column(column);
            self.parts[at].frame = Some(Frame { number, side });
        }
    }

    /// Gives a part another box. Slack cannot move it, so it goes out as a new one.
    fn put_in(&mut self, at: usize, frame: Option<Frame>) {
        if self.parts[at].frame == frame {
            return;
        }
        let old = self.parts[at].clone();
        self.forget(&old);
        renew(&mut self.parts[at]);
        self.parts[at].frame = frame;
    }

    /// Return on the empty last line of a box, or Backspace in an empty box: the line goes on
    /// below it, or takes its place. Returns whether there was a box to leave.
    pub fn leave_frame(&mut self, at: usize, back: bool) -> bool {
        let Some(frame) = self.parts[at].frame else {
            return false;
        };
        if !self.parts[at].is_blank() {
            return false;
        }
        let here = |part: &Part| part.frame.is_some_and(|one| one.number == frame.number);
        if back {
            // The columns go together, once nothing is in them.
            let all: Vec<usize> = (0..self.parts.len())
                .filter(|at| here(&self.parts[*at]))
                .collect();
            if all.iter().any(|at| !self.parts[*at].is_blank()) {
                return false;
            }
            self.put_in(at, None);
            for other in all.into_iter().rev().filter(|other| *other != at) {
                self.remove(other);
            }
            return true;
        }
        if self.starts_frame(at) || !self.ends_frame(at) {
            return false;
        }
        let end = self.parts.iter().rposition(here).unwrap_or(at);
        self.put_in(at, None);
        let part = self.parts.remove(at);
        self.parts.insert(end, part);
        true
    }

    /// Whether Slack has the box, so that a part can go in beside one that is there.
    fn is_known(&self, frame: Frame) -> bool {
        let mut parts = self.parts.iter().filter(|part| part.frame == Some(frame));
        parts.any(|part| part.base.is_some())
    }

    /// Moves parts to stand before the part `to`, in a box or outside. Slack gets them as new ones.
    pub fn shift(&mut self, from: std::ops::Range<usize>, to: usize, frame: Option<Frame>) {
        let parts = &self.parts[from.clone()];
        let is_edge = to == from.start || to == from.end;
        let stays = is_edge && parts.iter().all(|part| part.frame == frame);
        // Slack puts no table into a box.
        let is_barred = frame.is_some() && parts.iter().any(Part::is_table);
        if (from.contains(&to) && !is_edge) || stays || is_barred {
            return;
        }
        let count = from.len();
        let mut moved: Vec<Part> = self.parts.drain(from.clone()).collect();
        for part in &mut moved {
            let old = part.clone();
            self.forget(&old);
            renew(part);
            part.frame = frame;
        }
        let to = if to >= from.end { to - count } else { to };
        self.parts.splice(to..to, moved);
    }

    // ---- steps back ----

    fn field_mut(&mut self, (key, cell): Address) -> Option<&mut TextEdit> {
        let part = self.part_mut(key)?;
        match cell {
            Some((row, column)) => Some(&mut part.cells.get_mut(row)?.get_mut(column)?.edit),
            None => Some(&mut part.edit),
        }
    }

    /// Keeps how a field is now, so that a change to it can go back.
    pub fn watch(&mut self, at: Address) {
        let edit = self.field_mut(at).map(|edit| edit.clone());
        self.history.field = edit.map(|edit| (at, edit));
    }

    fn push(&mut self, step: Step) {
        self.history.forth.clear();
        self.history.back.push(step);
        if self.history.back.len() > STEPS {
            self.history.back.remove(0);
        }
    }

    /// The user typed in a field. What comes without a rest is one step.
    pub fn typed(&mut self, at: Address, now: f64) {
        let goes_on =
            matches!(self.history.typing, Some((place, until)) if place == at && now < until);
        self.history.typing = Some((at, now + PAUSE));
        if !goes_on && let Some((_, edit)) = self.history.field.take_if(|(place, _)| *place == at) {
            self.push(Step::Field(at, Box::new(edit)));
        }
    }

    /// Keeps how the canvas is now. Call it before each change of its parts.
    pub fn remember(&mut self) {
        self.history.typing = None;
        self.push(Step::All(self.parts.clone()));
    }

    /// The same after the user typed over more than one part, which already changed the field.
    pub fn remember_typed(&mut self, at: Address) {
        self.history.typing = None;
        let mut parts = self.parts.clone();
        if let Some((place, edit)) = self.history.field.take()
            && place == at
            && let Some(part) = parts.iter_mut().find(|part| part.key == at.0)
        {
            part.edit = edit;
        }
        self.push(Step::All(parts));
    }

    /// Goes one step back, or forth again. Returns the field that changed.
    pub fn undo(&mut self, forth: bool) -> Option<Address> {
        self.history.typing = None;
        let history = &mut self.history;
        let steps = if forth {
            &mut history.forth
        } else {
            &mut history.back
        };
        let (inverse, place) = match steps.pop()? {
            Step::Field(at, old) => {
                let edit = self.field_mut(at)?;
                let focused = edit.focused;
                let now = std::mem::replace(edit, *old);
                edit.focused = focused;
                (Step::Field(at, Box::new(now)), at)
            }
            Step::All(parts) => {
                let now = self.parts.clone();
                let changed = self.restore(parts);
                (Step::All(now), (changed, None))
            }
        };
        let history = &mut self.history;
        let steps = if forth {
            &mut history.back
        } else {
            &mut history.forth
        };
        steps.push(inverse);
        Some(place)
    }

    /// Puts old parts back in place. Returns the key of the first one that differs.
    fn restore(&mut self, parts: Vec<Part>) -> u64 {
        let mut now: Vec<Part> = std::mem::take(&mut self.parts);
        let mut changed = None;
        for (at, mut part) in parts.into_iter().enumerate() {
            let known = now.iter().position(|here| here.key == part.key);
            let same = known.is_some_and(|known| {
                now[known].kind == part.kind && now[known].edit.text == part.edit.text
            });
            if (!same || known != Some(0)) && changed.is_none() {
                changed = Some((at, part.key));
            }
            let shape = |part: &Part| part.cells.iter().map(Vec::len).collect::<Vec<_>>();
            match known.map(|known| now.remove(known)) {
                Some(here) if shape(&here) == shape(&part) => {
                    part.id = here.id;
                    part.base = here.base;
                    let cells = part.cells.iter_mut().flatten();
                    for (cell, here) in cells.zip(here.cells.into_iter().flatten()) {
                        cell.id = here.id;
                        cell.base = here.base;
                    }
                }
                Some(here) => {
                    self.forget(&here);
                    renew(&mut part);
                }
                // Slack still has what it did not hear about yet.
                None if !part.id.is_empty() && self.gone.contains(&part.id) => {
                    self.gone.retain(|id| *id != part.id);
                }
                None => renew(&mut part),
            }
            self.parts.push(part);
        }
        for part in &now {
            self.forget(part);
        }
        changed.map_or_else(
            || self.parts.first().map_or(0, |part| part.key),
            |(_, key)| key,
        )
    }

    /// The number that a list item shows.
    pub fn number(&self, at: usize) -> u32 {
        let Kind::Number { depth, .. } = self.parts[at].kind else {
            return 1;
        };
        let mut number = 1;
        for part in self.parts[..at].iter().rev() {
            match part.kind.depth() {
                Some(other) if other > depth => {}
                Some(other) if other == depth && matches!(part.kind, Kind::Number { .. }) => {
                    number += 1;
                }
                _ => break,
            }
        }
        number
    }

    /// The changes that bring Slack up to date. From here on they count as made.
    pub fn changes(&mut self) -> Vec<Change> {
        while let Some(at) = self.stuck() {
            self.loosen(at);
        }
        let mut out = Vec::new();
        let mut at = 0;
        while at < self.parts.len() {
            if self.parts[at].base.is_none() {
                at = self.add(at, &mut out);
                continue;
            }
            self.update(at, &mut out);
            at += 1;
        }
        for section in std::mem::take(&mut self.gone) {
            out.push(Change::Delete { section });
        }
        out
    }

    /// A new part can only go beside one with an ID that is outside of all boxes too. Returns the
    /// place of the box or table above new parts that have no such neighbour.
    fn stuck(&self) -> Option<usize> {
        let is_new = |part: &Part| {
            part.base.is_none() && part.frame.is_none_or(|frame| !self.is_known(frame))
        };
        let holds = |part: Option<&Part>| {
            part.is_some_and(|part| part.frame.is_none() && !part.id.is_empty())
        };
        let mut from = 0;
        while from < self.parts.len() {
            let count = self.parts[from..].iter().take_while(|part| is_new(part));
            let end = from + count.count();
            let goes_out = self.parts[from..end].iter().any(|part| !part.waits());
            if goes_out && end < self.parts.len() && !holds(self.parts.get(end)) {
                let above = from.checked_sub(1);
                let above = above.filter(|above| !holds(self.parts.get(*above)));
                let is_whole = |part: &Part| part.is_table() || part.frame.is_some();
                if let Some(above) = above.filter(|above| is_whole(&self.parts[*above])) {
                    return Some(above);
                }
            }
            from = end + 1;
        }
        None
    }

    /// Lets a box or table go out again as a new one, together with what is new below it.
    fn loosen(&mut self, at: usize) {
        let number = |part: &Part| part.frame.map(|frame| frame.number);
        let here = number(&self.parts[at]);
        let is_in = |part: &&Part| here.is_some() && number(part) == here;
        let count = self.parts[..at].iter().rev().take_while(is_in).count();
        for at in at - count..=at {
            let old = self.parts[at].clone();
            self.forget(&old);
            renew(&mut self.parts[at]);
        }
    }

    /// Adds the new parts from here to the next part that Slack has, or to the edge of a box that
    /// it has.
    fn add(&mut self, from: usize, out: &mut Vec<Change>) -> usize {
        let known = |part: &Part| part.frame.filter(|frame| self.is_known(*frame));
        let frame = known(&self.parts[from]);
        let next = self.parts[from..]
            .iter()
            .position(|part| part.base.is_some() || known(part) != frame)
            .map_or(self.parts.len(), |length| from + length);
        let is_new = |part: &Part| frame.is_none() && part.frame.is_some();
        let new: Vec<Block> = self.parts[from..next]
            .iter_mut()
            // Markdown has no empty paragraph, so one waits until it holds text.
            .filter(|part| !part.waits() || is_new(part) && part.is_blank())
            .map(|part| {
                part.base = Some(part.content());
                for cell in part.cells.iter_mut().flatten() {
                    cell.base = read(&cell.edit);
                }
                part.block()
            })
            .collect();
        if new.is_empty() {
            return next;
        }
        // Markdown names a file by its address.
        let mut new = new;
        for block in &mut new {
            if let Kind::File(id) = &block.kind
                && let Some(file) = self.files.iter().find(|file| file.id == *id)
                && !file.permalink.is_empty()
            {
                block.kind = Kind::Card(file.permalink.clone());
            }
        }
        if frame.is_some() {
            // They go beside a part that is in the box already.
            new.iter_mut().for_each(|block| block.frame = None);
        }
        let markdown = canvas::join(&new);
        let id = |at: Option<usize>| {
            let part = self.parts.get(at?)?;
            let is_here = part.frame == frame && !part.id.is_empty();
            is_here.then(|| part.id.clone())
        };
        out.push(if let Some(section) = id(from.checked_sub(1)) {
            Change::InsertAfter { section, markdown }
        } else if let Some(section) = id(Some(next)) {
            Change::InsertBefore { section, markdown }
        } else {
            Change::Append { markdown }
        });
        next
    }

    fn update(&mut self, at: usize, out: &mut Vec<Change>) {
        let part = &mut self.parts[at];
        for cell in part.cells.iter_mut().flatten() {
            let text = read(&cell.edit);
            if text != cell.base && !cell.id.is_empty() {
                out.push(Change::Replace {
                    section: cell.id.clone(),
                    markdown: canvas::markdown(&text),
                });
                cell.base = text;
            }
        }
        let content = part.content();
        // Without an ID it waits for the answer that brings one.
        if part.is_table() || part.id.is_empty() || part.base.as_ref() == Some(&content) {
            return;
        }
        let depth = content.0.depth();
        let old_depth = part.base.as_ref().and_then(|(kind, _)| kind.depth());
        part.base = Some(content);
        if part.is_title {
            out.push(Change::Rename {
                title: part.edit.text.trim().to_owned(),
            });
            return;
        }
        if depth.is_some() && depth != old_depth {
            return self.nest(at, out);
        }
        let part = &self.parts[at];
        out.push(Change::Replace {
            section: part.id.clone(),
            markdown: if part.is_blank() {
                "\u{200b}".to_owned()
            } else {
                part.block().markdown()
            },
        });
    }

    /// Moves a list item in or out. Slack keeps the depth of an item that it replaces, so the item
    /// goes in again together with the one that it belongs to.
    fn nest(&mut self, at: usize, out: &mut Vec<Change>) {
        let (depth, frame) = (self.parts[at].kind.depth(), self.parts[at].frame);
        let parent = self.parts[..at]
            .iter()
            .rposition(|part| {
                part.kind.depth() < depth || part.id.is_empty() || part.frame != frame
            })
            .filter(|parent| self.parts[*parent].kind.depth().is_some())
            .filter(|parent| self.parts[*parent].frame == frame);
        let from = parent.unwrap_or(at);
        let inside = |part: &Part| Block {
            frame: None,
            ..part.block()
        };
        let blocks: Vec<Block> = self.parts[from..=at].iter().map(inside).collect();
        let markdown = canvas::join(&blocks);
        let before = from.checked_sub(1).map(|at| &self.parts[at]);
        let before = before.filter(|part| part.frame == frame && !part.id.is_empty());
        let before = before.map(|part| part.id.clone());
        match (parent, before) {
            // At the top level there is no depth to keep, so a new item takes its place.
            (None, Some(section)) => out.push(Change::InsertAfter { section, markdown }),
            _ => {
                let section = std::mem::take(&mut self.parts[from].id);
                out.push(Change::Replace { section, markdown });
            }
        }
        for part in &mut self.parts[from..=at] {
            part.base = Some(part.content());
            let section = std::mem::take(&mut part.id);
            if !section.is_empty() {
                out.push(Change::Delete { section });
            }
        }
    }

    /// Takes over what Slack has, and keeps what the user changed since.
    pub fn merge(&mut self, s: &State, canvas: Canvas) {
        self.saving = false;
        self.title = canvas.title;
        self.editable = canvas.editable;
        // A file that the user just put in is not in Slack's version yet.
        let old = std::mem::replace(&mut self.files, canvas.files);
        let new = |file: &File| self.files.iter().all(|known| known.id != file.id);
        let kept: Vec<File> = old.into_iter().filter(new).collect();
        self.files.extend(kept);
        let old = std::mem::take(&mut self.parts);
        let owner = owners(&old, &canvas.blocks);

        // New parts stay behind the part that they followed.
        let mut waiting: FxHashMap<Option<usize>, Vec<Part>> = FxHashMap::default();
        let mut kept: Vec<Option<Part>> = canvas.blocks.iter().map(|_| None).collect();
        let mut last = None;
        let mut lost = false;
        for (part, block) in old.into_iter().zip(owner) {
            if let Some(block) = block {
                kept[block] = Some(part);
                last = Some(block);
            } else if part.base.is_none() {
                waiting.entry(last).or_default().push(part);
            } else if part.id.is_empty() && !part.is_table() {
                // Slack did not take it. It stays here and goes out with the next edit.
                lost = true;
                waiting
                    .entry(last)
                    .or_default()
                    .push(Part { base: None, ..part });
            }
        }
        if lost {
            self.due = None;
        }
        self.parts.extend(waiting.remove(&None).unwrap_or_default());
        for (at, (block, part)) in canvas.blocks.iter().zip(kept).enumerate() {
            // Boxes have other numbers now. A new part stays in the box of the part above it.
            let old_frame = part.as_ref().and_then(|part| part.frame);
            for part in waiting.get_mut(&Some(at)).into_iter().flatten() {
                if part.frame == old_frame {
                    part.frame = block.frame;
                }
            }
            let key = part.as_ref().map(|part| part.key);
            let fresh = Part::known(s, key.unwrap_or_else(|| self.key()), block);
            let was_removed = part.is_none().then(|| {
                let block = bare(&fresh.block());
                self.lost.iter().position(|lost| *lost == block)
            });
            if let Some(lost) = was_removed.flatten() {
                self.lost.remove(lost);
                self.forget(&fresh);
                self.due = Some(0.0);
                self.parts
                    .extend(waiting.remove(&Some(at)).unwrap_or_default());
                continue;
            }
            self.parts.push(match part {
                Some(part) => join(part, fresh),
                None => fresh,
            });
            self.parts
                .extend(waiting.remove(&Some(at)).unwrap_or_default());
        }
        self.lost.clear();
        for part in &mut self.parts {
            part.is_title = false;
        }
        if let Some(first) = self.parts.first_mut()
            && first.kind == Kind::Heading(1)
            && first.edit.text.trim() == self.title.trim()
        {
            first.is_title = true;
        }
    }

    pub fn file(&self, id: &str) -> Option<&File> {
        self.files.iter().find(|file| *file.id == *id)
    }
}

/// A block without what only Slack gives.
fn bare(block: &Block) -> Block {
    let mut kind = plain_kind(&block.kind);
    if let (Kind::Table(rows), Kind::Table(old)) = (&mut kind, &block.kind) {
        *rows = old
            .iter()
            .map(|row| row.iter().map(bare).collect())
            .collect();
    }
    Block {
        kind,
        text: block.text.clone(),
        ..Block::default()
    }
}

/// Slack does not have this part any more, so it goes out as a new one.
fn renew(part: &mut Part) {
    part.id.clear();
    part.base = None;
    for cell in part.cells.iter_mut().flatten() {
        cell.id.clear();
    }
}

/// For each old part, the block that it is now.
fn owners(old: &[Part], blocks: &[Block]) -> Vec<Option<usize>> {
    let ids: FxHashMap<&str, usize> = blocks
        .iter()
        .enumerate()
        .map(|(at, block)| (name(block), at))
        .filter(|(name, _)| !name.is_empty())
        .collect();
    let mut taken = vec![false; blocks.len()];
    let mut owner: Vec<Option<usize>> = old
        .iter()
        .map(|part| {
            let block = *ids.get(part.name())?;
            taken[block] = true;
            Some(block)
        })
        .collect();
    // The rest have new IDs, and follow the part that they followed before.
    let mut next = 0;
    for (part, owner) in old.iter().zip(&mut owner) {
        if owner.is_none() && part.base.is_some() && taken.get(next) == Some(&false) {
            taken[next] = true;
            *owner = Some(next);
        }
        if let Some(block) = owner {
            next = *block + 1;
        }
    }
    owner
}

/// One part from what the window shows and what Slack has.
fn join(mut mine: Part, slacks: Part) -> Part {
    if mine.is_table() || slacks.is_table() {
        let same = mine.cells.len() == slacks.cells.len()
            && mine.cells.first().map(Vec::len) == slacks.cells.first().map(Vec::len);
        if !same {
            return slacks;
        }
        mine.frame = slacks.frame;
        let cells = mine.cells.iter_mut().flatten();
        for (cell, slacks) in cells.zip(slacks.cells.into_iter().flatten()) {
            cell.id = slacks.id;
            let text = read(&cell.edit);
            if text == cell.base && text != slacks.base && !cell.edit.focused {
                cell.edit = slacks.edit;
            }
            cell.base = slacks.base;
        }
        return mine;
    }
    mine.frame = slacks.frame;
    let now = mine.content();
    let clean = mine.base.as_ref() == Some(&now);
    mine.id = slacks.id;
    if clean && Some(&now) != slacks.base.as_ref() && !mine.edit.focused {
        mine.kind = slacks.kind;
        mine.edit = slacks.edit;
        mine.base = slacks.base;
    } else if !clean {
        mine.base = slacks.base;
    }
    mine
}

/// What the user can put into a canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item {
    Text,
    Big,
    Medium,
    Small,
    Bullets,
    Numbers,
    Checks,
    Quote,
    Code,
    Divider,
    Table,
    /// Opens the system's window for files.
    File,
    Callout,
    TwoColumns,
    ThreeColumns,
}

impl Item {
    pub fn kind(self, depth: u8) -> Kind {
        match self {
            Self::Text | Self::Callout | Self::TwoColumns | Self::ThreeColumns => Kind::Text,
            Self::Big => Kind::Heading(1),
            Self::Medium => Kind::Heading(2),
            Self::Small => Kind::Heading(3),
            Self::Bullets => Kind::Bullet { depth },
            Self::Numbers => Kind::Number { depth, number: 1 },
            Self::Checks => Kind::Check { depth, done: false },
            Self::Quote => Kind::Quote,
            Self::Code => Kind::Code,
            Self::Divider => Kind::Divider,
            Self::File => Kind::File(Id::default()),
            Self::Table => {
                let row = || vec![Block::default(); 3];
                Kind::Table(vec![row(), row(), row()])
            }
        }
    }

    pub fn is(self, kind: &Kind) -> bool {
        match (self, kind) {
            (Self::Checks, Kind::Check { .. }) => true,
            (Self::Callout | Self::TwoColumns | Self::ThreeColumns, _) => false,
            _ => self.kind(kind.depth().unwrap_or(0)) == *kind,
        }
    }
}

/// The text of a part as one string, for the name of a field.
pub fn label(part: &Part) -> Rc<str> {
    match part.kind {
        Kind::Heading(_) => "Heading".into(),
        Kind::Code => "Code".into(),
        Kind::Quote => "Quote".into(),
        _ if part.kind.depth().is_some() => "List item".into(),
        _ => "Text".into(),
    }
}
