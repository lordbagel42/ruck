//! Turns the text field's content into a message, and back for editing.

use std::ops::Range;

use ruck_slack::Id;
use ruck_slack::body::{self, Block, Body, Broadcast, Inline, Style};
use ruck_slack::emoji;
use rune::{Block as Line, Mark, MarkRange, TextEdit};

use crate::state::State;

/// An empty text field with the formats that a message can hold.
pub fn blank() -> TextEdit {
    rich(TextEdit::new(""))
}

fn rich(edit: TextEdit) -> TextEdit {
    let levels = 0..=5;
    let lines = levels.flat_map(|level| [Line::Bullet(level), Line::Numbered(level)]);
    marked(edit).allow_blocks(lines.chain([
        Line::Paragraph,
        Line::Quote,
        Line::Code,
        Line::Rule,
        Line::Heading(1),
        Line::Heading(2),
        Line::Heading(3),
    ]))
}

fn marked(edit: TextEdit) -> TextEdit {
    edit.rich()
        .allow_marks([
            Mark::Bold,
            Mark::Italic,
            Mark::Underline,
            Mark::Strike,
            Mark::Code,
            Mark::Link(String::new()),
            Mark::Pill(String::new()),
        ])
        .allow_color(false)
        .with_return_inserts_newline(true)
}

/// The pill of a mention or emoji: what it stands for, and the text it shows.
pub fn pill(s: &State, item: &Inline) -> Option<(String, String)> {
    Some(match item {
        Inline::User(user, _) => (format!("@{user}"), format!("@{}", s.user_name(user))),
        Inline::Channel { id, name, .. } => {
            // A plugin can offer a channel that the store does not know.
            let known = s.store().channel(id).is_some();
            let name = name.clone().filter(|_| !known);
            let name = name.unwrap_or_else(|| s.channel_name(id).to_string());
            (format!("#{id}"), format!("#{name}"))
        }
        Inline::Usergroup { id, handle: sent } => {
            let store = s.store();
            let known = store.usergroup(id);
            let handle = known.map(|group| group.handle.as_str());
            let handle = handle.or(sent.as_deref()).unwrap_or("group");
            (
                format!("!{id}"),
                format!("@{}", handle.trim_start_matches('@')),
            )
        }
        Inline::Broadcast(kind) => (format!("!{}", kind.name()), format!("@{}", kind.name())),
        Inline::Token { id, kind } => {
            let label = crate::builder::label(s, id);
            (format!("{id}{kind}"), format!("{{ }} {label}"))
        }
        Inline::Emoji(name) | Inline::EmojiPicture { name, .. } => {
            let glyph = emoji::unicode(name);
            let shown = glyph.unwrap_or_else(|| format!(":{name}:"));
            (format!(":{name}:"), shown)
        }
        // The address alone says which message it is. It shows until Slack sent the message.
        Inline::Message {
            channel, ts, url, ..
        } if !url.is_empty() && matches!(s.store().linked(channel, *ts), Some(Some(_))) => {
            (url.clone(), crate::messages::body::name(s, item))
        }
        _ => return None,
    })
}

/// Finds the custom emoji that Ruck did not know yet when the user wrote them.
pub fn with_emoji(s: &State, mut content: Body) -> Body {
    let store = s.store();
    let split = |items: &mut Vec<Inline>| {
        let old = std::mem::take(items);
        for item in old {
            let Inline::Text(text, style) = &item else {
                items.push(item);
                continue;
            };
            if style.has(Style::CODE) || !text.contains(':') {
                items.push(item);
                continue;
            }
            let (mut plain, mut at) = (0, 0);
            while let Some(open) = text[at..].find(':').map(|open| at + open) {
                let name = text[open + 1..].split(':').next().unwrap_or_default();
                let end = open + 1 + name.len();
                if end < text.len() && store.emoji.contains_key(name) {
                    if open > plain {
                        items.push(Inline::Text(text[plain..open].to_owned(), *style));
                    }
                    items.push(Inline::Emoji(name.to_owned()));
                    (plain, at) = (end + 1, end + 1);
                } else {
                    at = open + 1;
                }
            }
            if plain < text.len() {
                items.push(Inline::Text(text[plain..].to_owned(), *style));
            }
        }
    };
    for block in &mut content {
        match block {
            Block::Text(items) | Block::Quote(items) | Block::Heading { items, .. } => split(items),
            Block::List { items, .. } => items.iter_mut().for_each(split),
            _ => {}
        }
    }
    content
}

/// What a pill stands for.
pub fn pill_item(id: &str, style: Style) -> Option<Inline> {
    if id.starts_with("http") {
        return crate::routes::message(id, style);
    }
    let (kind, rest) = id.split_at_checked(1)?;
    Some(match kind {
        "@" => Inline::User(Id::new(rest), style),
        "#" => Inline::Channel {
            id: Id::new(rest),
            name: None,
            style,
        },
        "{" => {
            let end = id.find("}}")? + 2;
            Inline::Token {
                id: id[..end].to_owned(),
                kind: id[end..].to_owned(),
            }
        }
        ":" => Inline::Emoji(rest.trim_end_matches(':').to_owned()),
        "!" => match rest {
            "here" => Inline::Broadcast(Broadcast::Here),
            "channel" => Inline::Broadcast(Broadcast::Channel),
            "everyone" => Inline::Broadcast(Broadcast::Everyone),
            _ => Inline::Usergroup {
                id: Id::new(rest),
                handle: None,
            },
        },
        _ => return None,
    })
}

/// The content of the field as a message. It has no blocks where there is nothing to send.
pub fn read(edit: &TextEdit) -> Body {
    let mut out = Body::new();
    // How far each level of an ordered list has counted, for a list that goes on after a nested one.
    let mut counts = [0_u32; 16];
    for line in edit.paragraphs() {
        let items = inlines(edit, line.range.clone());
        let list = match line.block {
            Line::Bullet(level) => Some((false, level)),
            Line::Numbered(level) => Some((true, level)),
            _ => None,
        };
        if list.is_none() {
            counts = [0; 16];
        }
        match line.block {
            Line::Code => {
                let text = &edit.text[line.range];
                match out.last_mut() {
                    Some(Block::Code(code)) => {
                        code.push('\n');
                        code.push_str(text);
                    }
                    _ => out.push(Block::Code(text.to_owned())),
                }
            }
            Line::Bullet(level) | Line::Numbered(level) => {
                let ordered = list.is_some_and(|(ordered, _)| ordered);
                let level = level.min(8);
                if line.soft_break
                    && let Some(Block::List { items: known, .. }) = out.last_mut()
                    && let Some(last) = known.last_mut()
                {
                    push_text(last, "\n", Style::default());
                    append(last, items);
                    continue;
                }
                let count = &mut counts[level as usize];
                *count += 1;
                let start = *count;
                counts[level as usize + 1..].fill(0);
                match out.last_mut() {
                    Some(Block::List {
                        ordered: known,
                        indent,
                        items: list,
                        ..
                    }) if *known == ordered && *indent == level => list.push(items),
                    _ => {
                        if !ordered {
                            counts[level as usize] = 0;
                        }
                        out.push(Block::List {
                            ordered,
                            indent: level,
                            start: if ordered { start } else { 1 },
                            items: vec![items],
                        });
                    }
                }
            }
            Line::Rule => out.push(Block::Divider),
            Line::Heading(level) => {
                let level = level.clamp(1, 3);
                let is_plain = |item: &Inline| matches!(item, Inline::Text(_, style) if *style == Style::default());
                out.push(if items.iter().all(is_plain) {
                    Block::Header(edit.text[line.range].trim().to_owned(), level)
                } else {
                    Block::Heading { level, items }
                });
            }
            Line::Quote => match out.last_mut() {
                Some(Block::Quote(known)) => {
                    push_text(known, "\n", Style::default());
                    append(known, items);
                }
                _ => out.push(Block::Quote(items)),
            },
            _ => match out.last_mut() {
                Some(Block::Text(known)) => {
                    push_text(known, "\n", Style::default());
                    append(known, items);
                }
                _ => out.push(Block::Text(items)),
            },
        }
    }
    trim(&mut out);
    out
}

fn append(to: &mut Vec<Inline>, items: Vec<Inline>) {
    for item in items {
        match item {
            Inline::Text(text, style) => push_text(to, &text, style),
            item => to.push(item),
        }
    }
}

fn push_text(to: &mut Vec<Inline>, text: &str, style: Style) {
    if text.is_empty() {
        return;
    }
    if let Some(Inline::Text(last, known)) = to.last_mut()
        && *known == style
    {
        last.push_str(text);
        return;
    }
    to.push(Inline::Text(text.to_owned(), style));
}

/// Removes the space around the message, and the blocks that hold nothing.
fn trim(content: &mut Body) {
    let blank = |items: &Vec<Inline>| {
        items
            .iter()
            .all(|item| matches!(item, Inline::Text(text, _) if text.trim().is_empty()))
    };
    for block in &mut *content {
        if let Block::Text(items) | Block::Quote(items) = block {
            while let Some(Inline::Text(text, _)) = items.first_mut() {
                // Only whole blank lines go, so that the first line keeps its indent.
                let line = text.len() - text.trim_start().len();
                let from = text[..line].rfind('\n').map_or(0, |at| at + 1);
                text.drain(..from);
                if !text.is_empty() {
                    break;
                }
                items.remove(0);
            }
            while let Some(Inline::Text(text, _)) = items.last_mut() {
                text.truncate(text.trim_end().len());
                if !text.is_empty() {
                    break;
                }
                items.pop();
            }
        }
    }
    content.retain(|block| match block {
        Block::Text(items) | Block::Quote(items) | Block::Heading { items, .. } => !blank(items),
        Block::Code(text) | Block::Header(text, _) => !text.trim().is_empty(),
        Block::List { items, .. } => !items.iter().all(blank),
        _ => true,
    });
}

/// A field for one paragraph, which can hold line breaks but no lists or quotes.
pub fn paragraph(s: &State, items: &[Inline]) -> TextEdit {
    let mut parts = Parts::default();
    parts.line(Line::Paragraph);
    parts.items(s, items, Line::Paragraph);
    marked(TextEdit::from_parts(parts.text, parts.marks, parts.lines))
        .allow_blocks([Line::Paragraph])
}

/// The styled text, links and pills in a part of the field.
pub fn inlines(edit: &TextEdit, range: Range<usize>) -> Vec<Inline> {
    let marks: Vec<&MarkRange> = edit
        .marks()
        .iter()
        .filter(|mark| mark.start < range.end && mark.end > range.start)
        .collect();
    let mut edges = vec![range.start, range.end];
    for mark in &marks {
        edges.extend([mark.start.max(range.start), mark.end.min(range.end)]);
    }
    edges.sort_unstable();
    edges.dedup();
    let mut out = Vec::new();
    for edge in edges.windows(2) {
        let (from, to) = (edge[0], edge[1]);
        let mut style = Style::default();
        let (mut link, mut pill) = (None, None);
        for mark in marks.iter().filter(|m| m.start <= from && m.end >= to) {
            match &mark.mark {
                Mark::Bold => style = style.with(Style::BOLD),
                Mark::Italic => style = style.with(Style::ITALIC),
                Mark::Underline => style = style.with(Style::UNDERLINE),
                Mark::Strike => style = style.with(Style::STRIKE),
                Mark::Code => style = style.with(Style::CODE),
                Mark::Link(url) => link = Some(url),
                Mark::Pill(id) => pill = Some(id),
                _ => {}
            }
        }
        let text = &edit.text[from..to];
        if let Some(item) = pill.and_then(|id| pill_item(id, style)) {
            out.push(item);
        } else if let Some(url) = link {
            // One link can hold several styles. Slack keeps one, so the first counts.
            match out.last_mut() {
                Some(Inline::Link {
                    url: known,
                    label: Some(label),
                    ..
                }) if known == url => label.push_str(text),
                _ => out.push(Inline::Link {
                    url: url.clone(),
                    label: Some(text.to_owned()),
                    style,
                }),
            }
        } else if style.has(Style::CODE) {
            push_text(&mut out, text, style);
        } else {
            for part in emoji::split_glyphs(text) {
                match part {
                    Ok(text) => push_text(&mut out, text, style),
                    Err(name) => out.push(Inline::Emoji(name)),
                }
            }
        }
    }
    for item in &mut out {
        if let Inline::Link { url, label, .. } = item
            && label.as_ref() == Some(url)
        {
            *label = None;
        }
    }
    body::link_addresses(out)
}

/// Content that is being written into the parts of a text field.
#[derive(Default)]
struct Parts {
    text: String,
    marks: Vec<MarkRange>,
    lines: Vec<Line>,
    soft: Vec<u32>,
}

impl Parts {
    fn line(&mut self, line: Line) {
        if !self.lines.is_empty() {
            self.text.push('\n');
        }
        self.lines.push(line);
    }

    fn mark(&mut self, text: &str, mark: Mark) {
        self.marks.push(MarkRange::new(
            self.text.len()..self.text.len() + text.len(),
            mark,
        ));
    }

    fn styles(&mut self, text: &str, style: Style) {
        for (bit, mark) in [
            (Style::BOLD, Mark::Bold),
            (Style::ITALIC, Mark::Italic),
            (Style::UNDERLINE, Mark::Underline),
            (Style::STRIKE, Mark::Strike),
            (Style::CODE, Mark::Code),
        ] {
            if style.has(bit) {
                self.mark(text, mark);
            }
        }
    }

    fn items(&mut self, s: &State, items: &[Inline], line: Line) {
        for item in items {
            if let Some((id, label)) = pill(s, item) {
                let style = match item {
                    Inline::User(_, style)
                    | Inline::Channel { style, .. }
                    | Inline::Message { style, .. } => *style,
                    _ => Style::default(),
                };
                self.styles(&label, style);
                self.mark(&label, Mark::Pill(id));
                self.text.push_str(&label);
                continue;
            }
            match item {
                Inline::Text(text, style) => {
                    for (at, part) in text.split('\n').enumerate() {
                        if at > 0 {
                            self.line(line);
                            if line.is_list() {
                                self.soft.push(self.lines.len() as u32 - 1);
                            }
                        }
                        if !part.is_empty() {
                            self.styles(part, *style);
                            self.text.push_str(part);
                        }
                    }
                }
                Inline::Link { url, label, style } => {
                    let label = label.as_deref().unwrap_or(url).replace('\n', " ");
                    self.styles(&label, *style);
                    // A bare address stays text, so that the user can change it as text.
                    if label != *url {
                        self.mark(&label, Mark::Link(url.clone()));
                    }
                    self.text.push_str(&label);
                }
                Inline::Message { url, style, .. } => {
                    self.styles(url, *style);
                    self.text.push_str(url);
                }
                Inline::Date { fallback, .. } => self.text.push_str(fallback),
                _ => {}
            }
        }
    }
}

/// A text field that holds this content, with the caret at its end.
pub fn fill(s: &State, content: &[Block]) -> TextEdit {
    let mut parts = Parts::default();
    for block in content {
        match block {
            Block::Text(items) | Block::Context { text: items, .. } => {
                parts.line(Line::Paragraph);
                parts.items(s, items, Line::Paragraph);
            }
            Block::Quote(items) => {
                parts.line(Line::Quote);
                parts.items(s, items, Line::Quote);
            }
            Block::Code(code) => {
                for line in code.split('\n') {
                    parts.line(Line::Code);
                    parts.text.push_str(line);
                }
            }
            Block::List {
                ordered,
                indent,
                items,
                ..
            } => {
                let level = (*indent).min(5);
                let line = if *ordered {
                    Line::Numbered(level)
                } else {
                    Line::Bullet(level)
                };
                for item in items {
                    parts.line(line);
                    parts.items(s, item, line);
                }
            }
            Block::Divider => parts.line(Line::Rule),
            Block::Header(text, level) => {
                parts.line(Line::Heading(*level));
                parts.text.push_str(text);
            }
            Block::Heading { level, items } => {
                parts.line(Line::Heading(*level));
                parts.items(s, items, Line::Heading(*level));
            }
            _ => {}
        }
    }
    if parts.lines.is_empty() {
        return blank();
    }
    let end = parts.text.len();
    let mut edit = rich(TextEdit::from_parts(parts.text, parts.marks, parts.lines));
    edit.set_soft_breaks(parts.soft);
    edit.set_caret(end);
    edit
}
