//! Canvases: Slack's documents. Slack gives one as HTML in which every paragraph, list item and
//! table cell has an ID, and takes changes to one of those at a time as Markdown.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::body::{self, Inline, Style};
use crate::id::Id;
use crate::model::File;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Canvas {
    pub id: Id,
    pub title: String,
    pub editable: bool,
    pub blocks: Vec<Block>,
    /// The files that `Kind::File` names.
    pub files: Vec<File>,
    /// What Slack's list of files says about it.
    pub info: serde_json::Value,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Block {
    /// What a change names. Empty where Slack gives none.
    pub id: String,
    pub kind: Kind,
    pub text: Vec<Inline>,
    /// The box around it.
    #[serde(default)]
    pub frame: Option<Frame>,
}

/// A box that holds blocks. The blocks of one box follow each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Frame {
    /// Tells the boxes of a canvas apart.
    pub number: u32,
    pub side: Side,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Side {
    Callout,
    /// A column of a layout, from 0.
    Column(u8),
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    Text,
    /// From 1 to 3.
    Heading(u8),
    Bullet {
        depth: u8,
    },
    Number {
        depth: u8,
        number: u32,
    },
    Check {
        depth: u8,
        done: bool,
    },
    Quote,
    Code,
    Divider,
    /// Rows of cells. A cell is a text block of its own.
    Table(Vec<Vec<Block>>),
    File(Id),
    /// A web page shown as a card.
    Card(String),
}

/// One change to a canvas. Slack takes them one by one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    Replace { section: String, markdown: String },
    InsertAfter { section: String, markdown: String },
    InsertBefore { section: String, markdown: String },
    Append { markdown: String },
    Delete { section: String },
    Rename { title: String },
}

impl Change {
    pub fn to_json(&self) -> Value {
        let content = |markdown: &str| json!({"type": "markdown", "markdown": markdown});
        match self {
            Self::Replace { section, markdown } => {
                json!({"operation": "replace", "section_id": section, "document_content": content(markdown)})
            }
            Self::InsertAfter { section, markdown } => {
                json!({"operation": "insert_after", "section_id": section, "document_content": content(markdown)})
            }
            Self::InsertBefore { section, markdown } => {
                json!({"operation": "insert_before", "section_id": section, "document_content": content(markdown)})
            }
            Self::Append { markdown } => {
                json!({"operation": "insert_at_end", "document_content": content(markdown)})
            }
            Self::Delete { section } => json!({"operation": "delete", "section_id": section}),
            Self::Rename { title } => {
                json!({"operation": "rename", "title_content": content(title)})
            }
        }
    }
}

// ---- reading ----

/// Reads the HTML that Slack makes of a canvas.
pub fn parse(html: &str) -> Vec<Block> {
    let mut reader = Reader::default();
    for token in Tokens(html) {
        match token {
            Token::Open(tag) => reader.open(&tag),
            Token::Close(name) => reader.close(name),
            Token::Text(text) => reader.text(text),
        }
    }
    reader.flush();
    reader.out
}

pub(crate) enum Token<'a> {
    Open(Tag<'a>),
    Close(&'a str),
    Text(&'a str),
}

pub(crate) struct Tag<'a> {
    pub name: &'a str,
    /// What follows the name, up to the closing bracket.
    rest: &'a str,
}

impl Tag<'_> {
    pub fn attr(&self, wanted: &str) -> Option<String> {
        let mut rest = self.rest;
        while let Some((name, after)) = rest.split_once('=') {
            let after = after.trim_start();
            let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''));
            let (value, next) = match quote {
                Some(quote) => after[1..].split_once(quote).unwrap_or((&after[1..], "")),
                None => after.split_once(char::is_whitespace).unwrap_or((after, "")),
            };
            // A name without a value can stand in front.
            let name = name.split_whitespace().next_back().unwrap_or_default();
            if name.eq_ignore_ascii_case(wanted) {
                return Some(decode(value));
            }
            rest = next;
        }
        None
    }

    fn has_class(&self, class: &str) -> bool {
        self.attr("class")
            .is_some_and(|classes| classes.split_whitespace().any(|known| known == class))
    }
}

/// Splits HTML into tags and text. A bracket that starts no tag is text: Slack leaves mentions as
/// `<@U123>`.
pub(crate) struct Tokens<'a>(pub &'a str);

impl<'a> Iterator for Tokens<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        loop {
            let html = self.0;
            if html.is_empty() {
                return None;
            }
            if let Some(rest) = html.strip_prefix("<!--") {
                self.0 = rest.split_once("-->").map_or("", |(_, rest)| rest);
                continue;
            }
            if starts_tag(html)
                && let Some(end) = tag_end(html)
            {
                self.0 = &html[end + 1..];
                let inner = &html[1..end];
                if let Some(name) = inner.strip_prefix('/') {
                    return Some(Token::Close(name.trim()));
                }
                let inner = inner.trim_end_matches('/');
                let name = inner
                    .find(|c: char| !c.is_ascii_alphanumeric())
                    .unwrap_or(inner.len());
                return Some(Token::Open(Tag {
                    name: &inner[..name],
                    rest: &inner[name..],
                }));
            }
            let end = html
                .char_indices()
                .skip(1)
                .find(|(at, c)| {
                    *c == '<' && (starts_tag(&html[*at..]) || html[*at..].starts_with("<!--"))
                })
                .map_or(html.len(), |(at, _)| at);
            self.0 = &html[end..];
            return Some(Token::Text(&html[..end]));
        }
    }
}

fn starts_tag(html: &str) -> bool {
    let mut chars = html.chars();
    chars.next() == Some('<')
        && match chars.next() {
            Some('/') => chars.next().is_some_and(|c| c.is_ascii_alphabetic()),
            Some('!') => html
                .get(..9)
                .is_some_and(|start| start.eq_ignore_ascii_case("<!doctype")),
            Some(c) => c.is_ascii_alphabetic(),
            None => false,
        }
}

/// The closing bracket of the tag, which can also stand inside a quoted value.
fn tag_end(html: &str) -> Option<usize> {
    let mut quote = None;
    for (at, c) in html.char_indices() {
        match (quote, c) {
            (None, '>') => return Some(at),
            (None, '"' | '\'') => quote = Some(c),
            (Some(open), c) if c == open => quote = None,
            _ => {}
        }
    }
    None
}

pub(crate) fn decode(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let known = rest.find(';').filter(|end| *end < 12).and_then(|end| {
            let name = &rest[1..end];
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => ' ',
                _ if !name.starts_with('#') => named(name)?,
                _ => {
                    let code = &name[1..];
                    let code = match code.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => code.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((c, end + 1))
        });
        let (c, length) = known.unwrap_or(('&', 1));
        out.push(c);
        rest = &rest[length..];
    }
    out.push_str(rest);
    out
}

/// The character with this name in HTML, such as `ndash`. The Markdown reader knows all of them.
fn named(name: &str) -> Option<char> {
    let entity = format!("&{name};");
    let known = pulldown_cmark::Parser::new(&entity).filter_map(|event| match event {
        pulldown_cmark::Event::Text(text) => Some(text.to_string()),
        _ => None,
    });
    let known: String = known.collect();
    let mut chars = known.chars();
    chars.next().filter(|_| chars.next().is_none())
}

#[derive(Default)]
struct Reader {
    out: Vec<Block>,
    /// The block that text goes to.
    block: Option<Block>,
    /// The style of each open list wrapper, and how deep the item is.
    lists: Vec<(u8, u32)>,
    list_style: u8,
    quote: u32,
    styles: Vec<(String, Style)>,
    link: Option<String>,
    table: Option<Vec<Vec<Block>>>,
    table_id: String,
    /// For each open `div`, the frame outside it.
    divs: Vec<Option<Frame>>,
    frame: Option<Frame>,
    frames: u32,
    /// Inside a mention, emoji or date.
    control: bool,
    hidden: bool,
}

const BULLETS: u8 = 5;
const NUMBERS: u8 = 6;
const CHECKS: u8 = 7;

impl Reader {
    fn start(&mut self, id: Option<String>, kind: Kind) {
        self.flush();
        self.block = Some(Block {
            id: id.unwrap_or_default(),
            kind,
            frame: self.frame,
            ..Block::default()
        });
    }

    /// A `div` can be a callout, a layout or one of its columns.
    fn enter(&mut self, tag: &Tag) {
        self.divs.push(self.frame);
        let is = |names: [&str; 2]| names.iter().any(|name| tag.has_class(name));
        let new = |this: &mut Self, side| {
            this.flush();
            this.frames += 1;
            this.frame = Some(Frame {
                number: this.frames,
                side,
            });
        };
        if is(["callout-layout-container", "callout"]) {
            new(self, Side::Callout);
        } else if is(["flexbox-layout-container", "layout"]) {
            new(self, Side::Column(u8::MAX));
        } else if is(["flexbox-layout-column", "column"])
            && let Some(Some(Frame {
                side: Side::Column(_),
                ..
            })) = self.divs.last()
        {
            // The frame of the layout counts its columns.
            self.flush();
            let mut outer = self.divs.pop().flatten();
            if let Some(Frame {
                side: Side::Column(last),
                ..
            }) = &mut outer
            {
                *last = last.wrapping_add(1);
            }
            self.divs.push(outer);
            self.frame = outer;
        }
    }

    fn leave(&mut self) {
        let Some(outer) = self.divs.pop() else {
            return;
        };
        if outer != self.frame {
            self.flush();
        }
        self.frame = outer;
    }

    fn open(&mut self, tag: &Tag) {
        let id = tag.attr("id");
        match tag.name {
            "head" | "style" | "script" => self.hidden = true,
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" if self.table.is_none() => {
                let level = tag.name.as_bytes()[1] - b'0';
                self.start(id, Kind::Heading(level.min(3)));
            }
            "p" | "pre" if tag.has_class("prettyprint") => self.start(id, Kind::Code),
            "p" if tag.has_class("embedded-file") => self.start(id, Kind::File(Id::default())),
            "p" if tag.has_class("embedded-link") => self.start(id, Kind::Card(String::new())),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "pre" => {
                // A list item or cell can hold its text in a paragraph, whose ID is the useful one.
                let empty = self
                    .block
                    .as_ref()
                    .is_some_and(|block| block.text.is_empty());
                match &mut self.block {
                    Some(block) if self.table.is_some() && empty => {
                        block.id = id.unwrap_or_default();
                    }
                    Some(_) if !self.lists.is_empty() || self.table.is_some() => self.text("\n"),
                    _ => {
                        let kind = if self.quote > 0 {
                            Kind::Quote
                        } else {
                            Kind::Text
                        };
                        self.start(id, kind);
                    }
                }
            }
            "div" => {
                self.enter(tag);
                if let Some(style) = tag.attr("data-section-style") {
                    self.list_style = style.parse().unwrap_or(BULLETS);
                }
            }
            "ul" | "ol" => {
                let style = if tag.name == "ol" {
                    NUMBERS
                } else {
                    self.list_style
                };
                self.lists.push((style, 0));
            }
            "li" => {
                let depth = self.lists.len().saturating_sub(1) as u8;
                let given = tag.attr("value").and_then(|value| value.parse().ok());
                let (style, number) = match self.lists.last_mut() {
                    Some((style, count)) => {
                        *count = given.unwrap_or(*count + 1);
                        (*style, *count)
                    }
                    None => (BULLETS, 1),
                };
                let kind = match style {
                    NUMBERS => Kind::Number { depth, number },
                    CHECKS => Kind::Check {
                        depth,
                        done: tag.has_class("checked"),
                    },
                    _ => Kind::Bullet { depth },
                };
                self.start(id, kind);
            }
            "blockquote" => {
                self.quote += 1;
                self.start(id, Kind::Quote);
            }
            "hr" => {
                self.start(id, Kind::Divider);
                self.flush();
            }
            "table" => {
                self.flush();
                self.table = Some(Vec::new());
                self.table_id = id.unwrap_or_default();
            }
            "tr" => {
                if let Some(rows) = &mut self.table {
                    rows.push(Vec::new());
                }
            }
            "td" | "th" => {
                self.block = Some(Block {
                    id: id.unwrap_or_default(),
                    ..Block::default()
                });
            }
            "br" => self.text("\n"),
            "a" | "lnk" => self.link = tag.attr("href"),
            "control" => self.control = true,
            "img" => {
                if let Some(name) = tag.attr("alt").filter(|_| self.control) {
                    self.push(Inline::Emoji(name));
                    // The name follows once more as text.
                    self.hidden = true;
                }
            }
            "b" | "strong" => self.style(tag.name, Style::BOLD),
            "i" | "em" => self.style(tag.name, Style::ITALIC),
            "u" => self.style(tag.name, Style::UNDERLINE),
            "del" | "s" => self.style(tag.name, Style::STRIKE),
            "code" => self.style(tag.name, Style::CODE),
            _ => {}
        }
    }

    fn style(&mut self, tag: &str, style: Style) {
        self.styles.push((tag.to_owned(), style));
    }

    fn close(&mut self, name: &str) {
        match name {
            "head" | "style" | "script" | "img" => self.hidden = false,
            "control" => {
                self.control = false;
                self.hidden = false;
            }
            "a" | "lnk" => self.link = None,
            "div" => self.leave(),
            "ul" | "ol" => {
                self.flush();
                self.lists.pop();
            }
            "blockquote" => {
                self.quote = self.quote.saturating_sub(1);
                self.flush();
            }
            "td" | "th" => {
                let cell = self.block.take().map(trimmed);
                if let (Some(cell), Some(row)) =
                    (cell, self.table.as_mut().and_then(|rows| rows.last_mut()))
                {
                    row.push(cell);
                }
            }
            "table" => {
                if let Some(rows) = self.table.take() {
                    self.out.push(Block {
                        id: std::mem::take(&mut self.table_id),
                        kind: Kind::Table(rows),
                        frame: self.frame,
                        ..Block::default()
                    });
                }
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "pre" | "li" => {
                if self.table.is_none() && (self.lists.is_empty() || name == "li") {
                    self.flush();
                }
            }
            _ => {
                if let Some(at) = self.styles.iter().rposition(|(tag, _)| tag == name) {
                    self.styles.remove(at);
                }
            }
        }
    }

    fn text(&mut self, raw: &str) {
        if self.hidden {
            return;
        }
        let Some(kind) = self.block.as_ref().map(|block| &block.kind) else {
            return;
        };
        // Line ends in the source only separate tags, except in code.
        let text = if raw == "\n" || matches!(kind, Kind::Code) {
            decode(raw)
        } else {
            decode(&raw.replace('\n', " "))
        };
        let text = text.replace('\u{200b}', "");
        let style = self
            .styles
            .iter()
            .fold(Style::default(), |all, (_, style)| all.with(*style));
        if self.control
            && let Some(mention) = mention(&text, style)
        {
            return self.push(mention);
        }
        if let Some(url) = &self.link {
            let url = url.clone();
            return self.push(Inline::Link {
                url,
                label: Some(text),
                style,
            });
        }
        let mut rest = text.as_str();
        let mut from = 0;
        while let Some(at) = rest[from..].find('<').map(|at| at + from) {
            let end = rest[at..].find('>').map(|end| at + end);
            let found = end.and_then(|end| Some((mention(&rest[at + 1..end], style)?, end + 1)));
            let Some((found, end)) = found else {
                from = at + 1;
                continue;
            };
            self.push_text(&rest[..at], style);
            self.push(found);
            rest = &rest[end..];
            from = 0;
        }
        self.push_text(rest, style);
    }

    fn push_text(&mut self, text: &str, style: Style) {
        if text.is_empty() {
            return;
        }
        let Some(block) = &mut self.block else { return };
        match block.text.last_mut() {
            Some(Inline::Text(last, known)) if *known == style => last.push_str(text),
            _ => block.text.push(Inline::Text(text.to_owned(), style)),
        }
    }

    fn push(&mut self, item: Inline) {
        if let Some(block) = &mut self.block {
            block.text.push(item);
        }
    }

    fn flush(&mut self) {
        let Some(block) = self.block.take() else {
            return;
        };
        let mut block = trimmed(block);
        let text = body::plain_text(&[body::Block::Text(block.text.clone())], |_| String::new());
        let word = |label: &str| {
            let (_, after) = text.split_once(label)?;
            after.split_whitespace().next().map(str::to_owned)
        };
        match &mut block.kind {
            Kind::File(file) => {
                *file = Id::new(&word("File ID:").unwrap_or_default());
                block.text.clear();
            }
            Kind::Card(url) => {
                *url = word("Link URL:").unwrap_or_default();
                block.text.clear();
            }
            // A quote holds paragraphs, which are blocks of their own.
            Kind::Quote if block.text.is_empty() => return,
            _ => {}
        }
        self.out.push(block);
    }
}

/// Without the line break that ends an item.
fn trimmed(mut block: Block) -> Block {
    while let Some(Inline::Text(last, _)) = block.text.last_mut() {
        let length = last.trim_end_matches(['\n', ' ']).len();
        last.truncate(length);
        if length > 0 {
            break;
        }
        block.text.pop();
    }
    block
}

/// `@U123` or `#C123`.
fn mention(text: &str, style: Style) -> Option<Inline> {
    let text = text.trim();
    let id = text.get(1..)?;
    let plain = id.len() > 1
        && id
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    match text.as_bytes()[0] {
        b'@' if plain && id.starts_with(['U', 'W']) => Some(Inline::User(Id::new(id), style)),
        b'#' if plain && id.starts_with(['C', 'G']) => Some(Inline::Channel {
            id: Id::new(id),
            name: None,
            style,
        }),
        _ => None,
    }
}

// ---- writing ----

impl Block {
    /// The block as Slack's canvas Markdown.
    pub fn markdown(&self) -> String {
        let text = || markdown(&self.text);
        match &self.kind {
            Kind::Text => text(),
            Kind::Heading(level) => format!("{} {}", "#".repeat(usize::from(*level)), text()),
            Kind::Bullet { .. } => format!("- {}", text()),
            Kind::Number { number, .. } => format!("{number}. {}", text()),
            Kind::Check { done, .. } => {
                format!("- [{}] {}", if *done { 'x' } else { ' ' }, text())
            }
            Kind::Quote => format!("> {}", text().replace('\n', "\n> ")),
            Kind::Code => {
                let code =
                    body::plain_text(&[body::Block::Text(self.text.clone())], |_| String::new());
                format!("```\n{code}\n```")
            }
            Kind::Divider => "---".into(),
            Kind::Table(rows) => {
                let line = |cells: Vec<String>| format!("|{}|", cells.join("|"));
                let mut lines = Vec::with_capacity(rows.len() + 1);
                for (index, row) in rows.iter().enumerate() {
                    let cells = row.iter().map(|cell| {
                        markdown(&cell.text)
                            .replace('|', "\\|")
                            .replace('\n', "<br>")
                    });
                    lines.push(line(cells.collect()));
                    if index == 0 {
                        lines.push(line(vec!["---".into(); row.len()]));
                    }
                }
                lines.join("\n")
            }
            Kind::File(id) => format!("![]({id})"),
            Kind::Card(url) => format!("![]({url})"),
        }
    }
}

/// Several new blocks as one piece of Markdown, with the boxes around them.
pub fn join(blocks: &[Block]) -> String {
    let number = |block: &Block| block.frame.map(|frame| frame.number);
    let parts = blocks.chunk_by(|a, b| number(a) == number(b));
    let parts = parts.map(|blocks| match blocks[0].frame.map(|frame| frame.side) {
        None => run(blocks),
        Some(Side::Callout) => format!("::: {{.callout}}\n{}\n:::", run(blocks)),
        Some(Side::Column(_)) => {
            let columns = blocks.chunk_by(|a, b| a.frame == b.frame);
            let columns: Vec<String> = columns
                .map(|blocks| format!("::: {{.column}}\n{}\n:::", run(blocks)))
                .collect();
            format!("::: {{.layout}}\n{}\n:::", columns.join("\n"))
        }
    });
    parts.collect::<Vec<_>>().join("\n\n")
}

/// Blocks that are in the same box.
fn run(blocks: &[Block]) -> String {
    let mut out = String::new();
    let mut before: Option<&Kind> = None;
    for block in blocks {
        let depth = block.kind.depth();
        if let Some(before) = before {
            let tight = depth.is_some() && before.depth().is_some();
            out.push_str(if tight { "\n" } else { "\n\n" });
        }
        let indent = "    ".repeat(usize::from(depth.unwrap_or(0)));
        let mut markdown = block.markdown();
        if markdown.is_empty() {
            // Markdown has no empty paragraph.
            markdown.push('\u{200b}');
        }
        for (at, line) in markdown.split('\n').enumerate() {
            if at > 0 {
                out.push('\n');
            }
            out.push_str(&indent);
            out.push_str(line);
        }
        before = Some(&block.kind);
    }
    out
}

impl Kind {
    /// How deep a list item is. Other blocks have no depth.
    pub fn depth(&self) -> Option<u8> {
        match self {
            Self::Bullet { depth } | Self::Number { depth, .. } | Self::Check { depth, .. } => {
                Some(*depth)
            }
            _ => None,
        }
    }
}

/// Text as Slack's canvas Markdown.
pub fn markdown(items: &[Inline]) -> String {
    let mut out = String::new();
    for item in items {
        match item {
            Inline::Text(text, style) => styled(&mut out, text, *style),
            Inline::Link { url, label, style } => {
                let mut name = String::new();
                styled(&mut name, label.as_deref().unwrap_or(url), *style);
                out.push_str(&format!("[{name}]({url})"));
            }
            Inline::Message { url, .. } => out.push_str(&format!("[{url}]({url})")),
            Inline::User(id, _) => out.push_str(&format!("![](@{id})")),
            Inline::Channel { id, .. } => out.push_str(&format!("![](#{id})")),
            Inline::Usergroup { handle, .. } => {
                out.push_str(&format!("@{}", handle.as_deref().unwrap_or_default()));
            }
            Inline::Broadcast(kind) => out.push_str(&format!("@{}", kind.name())),
            Inline::Emoji(name) | Inline::EmojiPicture { name, .. } => {
                out.push_str(&format!(":{name}:"))
            }
            Inline::Date { fallback, .. } => out.push_str(fallback),
            // Only a workflow and a message have these.
            Inline::Token { id, .. } => out.push_str(id),
            Inline::Canvas(id, _) => out.push_str(id),
        }
    }
    out
}

/// Marks touch the words, because Markdown ignores a mark beside a space.
fn styled(out: &mut String, text: &str, style: Style) {
    let words = text.trim();
    if words.is_empty() {
        out.push_str(text);
        return;
    }
    let start = text.len() - text.trim_start().len();
    let marks = [
        (Style::BOLD, "**"),
        (Style::ITALIC, "*"),
        (Style::STRIKE, "~~"),
    ];
    out.push_str(&text[..start]);
    for (bit, mark) in marks {
        if style.has(bit) {
            out.push_str(mark);
        }
    }
    if style.has(Style::CODE) {
        out.push('`');
        out.push_str(words);
        out.push('`');
    } else {
        for c in words.chars() {
            if matches!(c, '\\' | '*' | '_' | '~' | '`' | '[' | ']') {
                out.push('\\');
            }
            out.push(c);
        }
    }
    for (bit, mark) in marks.into_iter().rev() {
        if style.has(bit) {
            out.push_str(mark);
        }
    }
    out.push_str(&text[start + words.len()..]);
}

// ---- the clipboard ----

/// Blocks as plain text, with a mark before each list item. `name` resolves mentions.
pub fn plain(blocks: &[Block], name: &dyn Fn(&Inline) -> String) -> String {
    let text = |items: &[Inline]| body::plain_text(&[body::Block::Text(items.to_vec())], name);
    let line = |block: &Block| {
        let indent = "    ".repeat(usize::from(block.kind.depth().unwrap_or(0)));
        match &block.kind {
            Kind::Bullet { .. } => format!("{indent}• {}", text(&block.text)),
            Kind::Number { number, .. } => format!("{indent}{number}. {}", text(&block.text)),
            Kind::Check { done, .. } => {
                let mark = if *done { "x" } else { " " };
                format!("{indent}[{mark}] {}", text(&block.text))
            }
            Kind::Divider => "---".into(),
            Kind::Table(rows) => {
                let row = |row: &Vec<Block>| {
                    let cells = row.iter().map(|cell| text(&cell.text).replace('\n', " "));
                    cells.collect::<Vec<_>>().join("\t")
                };
                rows.iter().map(row).collect::<Vec<_>>().join("\n")
            }
            Kind::Card(url) => url.clone(),
            _ => text(&block.text),
        }
    };
    blocks.iter().map(line).collect::<Vec<_>>().join("\n")
}

/// Blocks as HTML for other programs, which [`parse`] can read back.
pub fn html(blocks: &[Block], name: &dyn Fn(&Inline) -> String) -> String {
    let mut out = String::new();
    // The style of the open list, and how many levels are open.
    let mut list: Option<(u8, u8)> = None;
    let end = |out: &mut String, list: &mut Option<(u8, u8)>| {
        if let Some((style, levels)) = list.take() {
            let tag = if style == NUMBERS { "</ol>" } else { "</ul>" };
            out.push_str(&tag.repeat(usize::from(levels)));
            out.push_str("</div>");
        }
    };
    for block in blocks {
        let text = inline_html(&block.text, name);
        let style = match block.kind {
            Kind::Bullet { .. } => Some(BULLETS),
            Kind::Number { .. } => Some(NUMBERS),
            Kind::Check { .. } => Some(CHECKS),
            _ => None,
        };
        let (Some(style), Some(depth)) = (style, block.kind.depth()) else {
            end(&mut out, &mut list);
            out.push_str(&match &block.kind {
                Kind::Heading(level) => format!("<h{level}>{text}</h{level}>"),
                Kind::Quote => format!("<blockquote><p>{text}</p></blockquote>"),
                Kind::Code => format!("<pre class=\"prettyprint\">{text}</pre>"),
                Kind::Divider => "<hr>".into(),
                Kind::Table(rows) => {
                    let mut table = String::from("<table>");
                    for row in rows {
                        table.push_str("<tr>");
                        for cell in row {
                            let text = inline_html(&cell.text, name);
                            table.push_str(&format!("<td><p>{text}</p></td>"));
                        }
                        table.push_str("</tr>");
                    }
                    table + "</table>"
                }
                Kind::Card(url) => {
                    let url = encode(url);
                    format!("<p><a href=\"{url}\">{url}</a></p>")
                }
                _ => format!("<p>{text}</p>"),
            });
            continue;
        };
        if list.is_some_and(|(open, _)| open != style) {
            end(&mut out, &mut list);
        }
        let (open, close) = if style == NUMBERS {
            ("<ol>", "</ol>")
        } else {
            ("<ul>", "</ul>")
        };
        let levels = match list {
            Some((_, levels)) => levels,
            None => {
                out.push_str(&format!("<div data-section-style=\"{style}\">"));
                0
            }
        };
        out.push_str(&open.repeat(usize::from((depth + 1).saturating_sub(levels))));
        out.push_str(&close.repeat(usize::from(levels.saturating_sub(depth + 1))));
        list = Some((style, depth + 1));
        out.push_str(&match block.kind {
            Kind::Check { done: true, .. } => format!("<li class=\"checked\">{text}</li>"),
            _ => format!("<li>{text}</li>"),
        });
    }
    end(&mut out, &mut list);
    out
}

fn inline_html(items: &[Inline], name: &dyn Fn(&Inline) -> String) -> String {
    let styled = |text: String, style: Style| {
        let marks = [
            (Style::BOLD, "b"),
            (Style::ITALIC, "i"),
            (Style::UNDERLINE, "u"),
            (Style::STRIKE, "s"),
            (Style::CODE, "code"),
        ];
        let marks = marks.iter().filter(|(bit, _)| style.has(*bit));
        marks.fold(text, |text, (_, tag)| format!("<{tag}>{text}</{tag}>"))
    };
    let item = |item: &Inline| match item {
        Inline::Text(text, style) => styled(encode(text).replace('\n', "<br>"), *style),
        Inline::Link { url, label, style } => {
            let label = encode(label.as_deref().unwrap_or(url));
            styled(format!("<a href=\"{}\">{label}</a>", encode(url)), *style)
        }
        item => encode(&body::plain_text(
            &[body::Block::Text(vec![item.clone()])],
            name,
        )),
    };
    items.iter().map(item).collect()
}

fn encode(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Plain text as blocks, one for each line. The marks of Markdown make headings and lists.
pub fn lines(text: &str) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    let mut code = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            code = !code;
            if code {
                out.push(Block {
                    kind: Kind::Code,
                    ..Block::default()
                });
            }
            continue;
        }
        if code && let Some(block) = out.last_mut() {
            let text = match block.text.pop() {
                Some(Inline::Text(text, _)) => format!("{text}\n{line}"),
                _ => line.to_owned(),
            };
            block.text = vec![Inline::Text(text, Style::default())];
            continue;
        }
        if line.trim().is_empty() {
            continue;
        }
        let words = line.trim_start();
        let depth = ((line.len() - words.len()) / 2).min(5) as u8;
        let depth = depth.min(match out.last() {
            Some(before) => before.kind.depth().map_or(0, |depth| depth + 1),
            None => 0,
        });
        let marks = [
            ("### ", Kind::Heading(3)),
            ("## ", Kind::Heading(2)),
            ("# ", Kind::Heading(1)),
            ("> ", Kind::Quote),
            ("- [ ] ", Kind::Check { depth, done: false }),
            ("[ ] ", Kind::Check { depth, done: false }),
            ("- [x] ", Kind::Check { depth, done: true }),
            ("[x] ", Kind::Check { depth, done: true }),
            ("- ", Kind::Bullet { depth }),
            ("* ", Kind::Bullet { depth }),
            ("• ", Kind::Bullet { depth }),
        ];
        let marked = marks.into_iter().find_map(|(mark, kind)| {
            let rest = words.strip_prefix(mark)?;
            Some((kind, rest))
        });
        let digits = words.bytes().take_while(u8::is_ascii_digit).count();
        let number = || {
            let rest = words[digits..].strip_prefix(". ")?;
            let number = words[..digits].parse().ok()?;
            Some((Kind::Number { depth, number }, rest))
        };
        let (kind, text) = match marked.or_else(number) {
            Some(found) => found,
            None if matches!(words, "---" | "***") => (Kind::Divider, ""),
            None => (Kind::Text, line.trim_end()),
        };
        let text = (!text.is_empty()).then(|| Inline::Text(text.to_owned(), Style::default()));
        out.push(Block {
            kind,
            text: text.into_iter().collect(),
            ..Block::default()
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(html: &str) -> Vec<String> {
        parse(html).iter().map(Block::markdown).collect()
    }

    #[test]
    fn every_block_kind() {
        let html = r#"<div class="quip-canvas-content"><h1 id="temp:C:a">Plan</h1>
<p id="temp:C:b" class="line">A <b>bold <i>both</i></b> <code>x*y</code> &amp; <lnk href="https://a.example/?a=1&amp;b=2">link</lnk>.</p>
<div data-section-style='5' class="x" style="--indent0: 0"><ul id='temp:C:u'><li id='temp:C:c' value='1'><span id="temp:C:c">One</span><br/></li><ul><li id='temp:C:d'><span>Inner</span><br/></li></ul><li>Two<br/></li></ul></div>
<div data-section-style='6'><ul><li value='1'>First<br/></li><li>Second<br/></li></ul></div>
<div data-section-style='7'><ul><li class='checked'>Done<br/></li><li class=''>Open<br/></li></ul></div>
<p id="temp:C:e" class="prettyprint line">fn a() {<br>    1 &lt; 2<br>}</p>
<blockquote><p id="temp:C:q" class="line">Said</p></blockquote><hr style='width:100%'>
<p class='embedded-file'>File ID: F08TY7LMG0J File URL: https://t.slack.com/files/a.gif</p>
<p class='embedded-link'>Link URL: https://github.com/a/b</p></div>"#;
        assert_eq!(
            shown(html),
            [
                "# Plan",
                "A **bold** ***both*** `x*y` & [link](https://a.example/?a=1&b=2).",
                "- One",
                "- Inner",
                "- Two",
                "1. First",
                "2. Second",
                "- [x] Done",
                "- [ ] Open",
                "```\nfn a() {\n    1 < 2\n}\n```",
                "> Said",
                "---",
                "![](F08TY7LMG0J)",
                "![](https://github.com/a/b)",
            ]
        );
        let blocks = parse(html);
        assert_eq!(blocks[3].kind, Kind::Bullet { depth: 1 });
        assert_eq!(blocks[2].id, "temp:C:c");
        assert_eq!(blocks[10].id, "temp:C:q");
    }

    #[test]
    fn tables_keep_the_id_of_each_cell() {
        let blocks = parse(
            "<table><tr><td><p id='temp:C:1' class='line'>Name</p></td><td><p id='temp:C:2'>A|B</p></td></tr>\
             <tr><td><p id='temp:C:3'><b>x</b></p></td><td><p id='temp:C:4'>\u{200b}</p></td></tr></table>",
        );
        assert_eq!(blocks[0].markdown(), "|Name|A\\|B|\n|---|---|\n|**x**||");
        let Kind::Table(rows) = &blocks[0].kind else {
            panic!("not a table");
        };
        assert_eq!(rows[1][1].id, "temp:C:4");
    }

    #[test]
    fn callouts_and_columns() {
        let html = r#"<p id="a">Before</p>
<div class="callout-layout-container"><div class="callout-layout-column"><p id="b">Mind the <b>gap</b></p>
<div data-section-style='5'><ul><li id="c">One<br/></li></ul></div></div></div>
<div class="flexbox-layout-container"><div class="flexbox-layout-column"><p id="d">Left</p><p id="e">More</p></div>
<div class="flexbox-layout-column"><p id="f">\u{200b}</p></div></div><p id="g">After</p>"#;
        let blocks = parse(&html.replace("\\u{200b}", "\u{200b}"));
        let frames: Vec<_> = blocks
            .iter()
            .map(|block| {
                (
                    block.id.as_str(),
                    block.frame.map(|one| (one.number, one.side)),
                )
            })
            .collect();
        assert_eq!(
            frames,
            [
                ("a", None),
                ("b", Some((1, Side::Callout))),
                ("c", Some((1, Side::Callout))),
                ("d", Some((2, Side::Column(0)))),
                ("e", Some((2, Side::Column(0)))),
                ("f", Some((2, Side::Column(1)))),
                ("g", None),
            ]
        );
        assert_eq!(
            join(&blocks),
            "Before\n\n::: {.callout}\nMind the **gap**\n\n- One\n:::\n\n::: {.layout}\n\
             ::: {.column}\nLeft\n\nMore\n:::\n::: {.column}\n\u{200b}\n:::\n:::\n\nAfter"
        );
    }

    #[test]
    fn mentions_and_emoji() {
        let html = r#"<p><control data-remapped="true"><a>@U023L3A4UKX</a></control> in <control><a>#CNMU9L92Q</a></control> <control><img src="x" alt="+1" data-is-slack style="width: 18px">:+1:</img></control> ok &lt;3 <@U1ABC></p>"#;
        assert_eq!(
            shown(html),
            ["![](@U023L3A4UKX) in ![](#CNMU9L92Q) :+1: ok <3 ![](@U1ABC)"]
        );
    }

    #[test]
    fn text_is_not_read_as_markdown() {
        assert_eq!(shown("<p>2*3*4 a_b [x]</p>"), ["2\\*3\\*4 a\\_b \\[x\\]"]);
    }
}
