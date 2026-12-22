//! A canvas while the user edits it: a text field for each paragraph, what Slack has of it, and
//! the changes that bring Slack up to date.

use std::rc::Rc;

use rune::TextEdit;
use rustc_hash::FxHashMap;
use taut_slack::body::{Inline, Style};
use taut_slack::canvas::{self, Block, Canvas, Change, Kind};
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
}

/// A block of the canvas.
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
}

pub struct Cell {
    id: String,
    base: Vec<Inline>,
    pub edit: TextEdit,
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

    fn content(&self) -> (Kind, Vec<Inline>) {
        (self.kind.clone(), self.text())
    }

    fn block(&self) -> Block {
        let (mut kind, text) = self.content();
        if let Kind::Table(rows) = &mut kind {
            let cell = |cell: &Cell| Block {
                id: cell.id.clone(),
                kind: Kind::Text,
                text: read(&cell.edit),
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

    fn is_table(&self) -> bool {
        matches!(self.kind, Kind::Table(_))
    }

    /// What finds a part of Slack's canvas again: its ID, or that of a table's first cell.
    fn name(&self) -> &str {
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

    /// Puts a new part at a place and returns its key.
    pub fn insert(&mut self, s: &State, at: usize, kind: Kind, text: Vec<Inline>) -> u64 {
        let key = self.key();
        let block = Block {
            id: String::new(),
            kind,
            text,
        };
        self.parts.insert(at, Part::new(s, key, &block));
        key
    }

    pub fn remove(&mut self, at: usize) -> Part {
        let part = self.parts.remove(at);
        if !part.id.is_empty() {
            self.gone.push(part.id.clone());
        }
        part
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

    /// Adds the new parts from here to the next part that Slack has.
    fn add(&mut self, from: usize, out: &mut Vec<Change>) -> usize {
        let next = self.parts[from..]
            .iter()
            .position(|part| part.base.is_some())
            .map_or(self.parts.len(), |length| from + length);
        let new: Vec<Block> = self.parts[from..next]
            .iter_mut()
            // Markdown has no empty paragraph, so one waits until it holds text.
            .filter(|part| !part.is_blank())
            .map(|part| {
                part.base = Some(part.content());
                part.block()
            })
            .collect();
        if new.is_empty() {
            return next;
        }
        let markdown = canvas::join(&new);
        let id = |at: Option<usize>| {
            let part = self.parts.get(at?)?;
            (!part.id.is_empty()).then(|| part.id.clone())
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
        let depth = self.parts[at].kind.depth();
        let parent = self.parts[..at]
            .iter()
            .rposition(|part| part.kind.depth() < depth || part.id.is_empty())
            .filter(|parent| self.parts[*parent].kind.depth().is_some());
        let from = parent.unwrap_or(at);
        let blocks: Vec<Block> = self.parts[from..=at].iter().map(Part::block).collect();
        let markdown = canvas::join(&blocks);
        let before = from.checked_sub(1).map(|at| self.parts[at].id.clone());
        let before = before.filter(|id| !id.is_empty());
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
        self.files = canvas.files;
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
            let key = part.as_ref().map(|part| part.key);
            let fresh = Part::known(s, key.unwrap_or_else(|| self.key()), block);
            self.parts.push(match part {
                Some(part) => join(part, fresh),
                None => fresh,
            });
            self.parts
                .extend(waiting.remove(&Some(at)).unwrap_or_default());
        }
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
}

impl Item {
    pub fn kind(self, depth: u8) -> Kind {
        match self {
            Self::Text => Kind::Text,
            Self::Big => Kind::Heading(1),
            Self::Medium => Kind::Heading(2),
            Self::Small => Kind::Heading(3),
            Self::Bullets => Kind::Bullet { depth },
            Self::Numbers => Kind::Number { depth, number: 1 },
            Self::Checks => Kind::Check { depth, done: false },
            Self::Quote => Kind::Quote,
            Self::Code => Kind::Code,
            Self::Divider => Kind::Divider,
            Self::Table => {
                let row = || vec![Block::default(); 3];
                Kind::Table(vec![row(), row(), row()])
            }
        }
    }

    pub fn is(self, kind: &Kind) -> bool {
        match (self, kind) {
            (Self::Checks, Kind::Check { .. }) => true,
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
