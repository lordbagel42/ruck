//! Canvases, in the HTML that Slack makes of them and with the rules of `canvases.edit`.

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use serde_json::Value;

use crate::art;

#[derive(Clone, Default)]
pub struct Canvas {
    pub title: String,
    pub channel: Option<String>,
    parts: Vec<Part>,
    next: u64,
}

#[derive(Clone)]
struct Part {
    id: String,
    kind: Kind,
    html: String,
    /// The number of the box around it, and its column in a layout.
    frame: Option<(u64, Option<usize>)>,
}

#[derive(Clone, Debug, PartialEq)]
enum Kind {
    Text,
    Heading(u8),
    /// Slack's number for the kind of list, the depth and whether it is ticked.
    Item(u8, usize, bool),
    Quote,
    Code,
    Divider,
    Card,
    File,
    Table(Vec<Vec<(String, String)>>),
}

impl Canvas {
    pub fn new(title: &str, markdown: &str) -> Self {
        let mut canvas = Self {
            title: title.to_owned(),
            ..Self::default()
        };
        let heading = canvas.part(Kind::Heading(1), escape(title));
        canvas.parts.push(heading);
        let parts = canvas.read(markdown);
        canvas.parts.extend(parts);
        canvas
    }

    pub fn rename(&mut self, title: &str) {
        title.clone_into(&mut self.title);
        if let Some(heading) = self.parts.first_mut() {
            heading.html = escape(title);
        }
    }

    fn part(&mut self, kind: Kind, html: String) -> Part {
        Part {
            id: self.fresh(),
            kind,
            html,
            frame: None,
        }
    }

    fn fresh(&mut self) -> String {
        self.next += 1;
        let seed = format!("{}{}", self.title, self.next);
        format!("temp:C:{:016x}{:08x}", art::hash(&seed), self.next)
    }

    pub fn is_empty(&self) -> bool {
        self.parts
            .iter()
            .skip(1)
            .all(|part| part.html.is_empty() && matches!(part.kind, Kind::Text))
    }

    /// The ID of the section that holds this text.
    pub fn section(&self, text: &str) -> Option<String> {
        let found = self.parts.iter().find(|part| part.html.contains(text));
        found.map(|part| part.id.clone())
    }

    /// Applies one entry of `changes`.
    pub fn change(&mut self, change: &Value) -> Result<(), &'static str> {
        let operation = change["operation"].as_str().unwrap_or_default();
        if operation == "rename" {
            let title = change["title_content"]["markdown"]
                .as_str()
                .ok_or("invalid_arguments")?;
            self.title = title.to_owned();
            self.parts[0].html = escape(title);
            return Ok(());
        }
        let content = change["document_content"]["markdown"].as_str();
        let section = change["section_id"].as_str();
        let at = section
            .map(|id| self.parts.iter().position(|part| part.id == id))
            .map(|at| at.ok_or("canvas_editing_failed"));
        let new = content.map(|markdown| self.read(markdown));
        // What goes beside a part in a box is in the box too.
        let frame = match &at {
            Some(Ok(at)) => self.parts[*at].frame,
            _ => None,
        };
        let new = new.map(|mut new| {
            for part in &mut new {
                part.frame = part.frame.or(frame);
            }
            new
        });
        match (operation, at, new) {
            ("insert_at_start", _, Some(new)) => drop(self.parts.splice(1..1, new)),
            ("insert_at_end", _, Some(new)) => self.parts.extend(new),
            ("insert_after", Some(at), Some(new)) => {
                let at = at? + 1;
                self.parts.splice(at..at, new);
            }
            ("insert_before", Some(at), Some(new)) => {
                let at = at?;
                self.parts.splice(at..at, new);
            }
            ("delete", Some(Ok(at)), _) => drop(self.parts.remove(at)),
            // The last cell takes its row and its table along.
            ("delete", Some(Err(_)), _) => {
                let section = section.unwrap_or_default();
                let mut found = false;
                for part in &mut self.parts {
                    if let Kind::Table(rows) = &mut part.kind {
                        for row in rows.iter_mut() {
                            let count = row.len();
                            row.retain(|(id, _)| id != section);
                            found |= row.len() < count;
                        }
                        rows.retain(|row| !row.is_empty());
                    }
                }
                self.parts
                    .retain(|part| !matches!(&part.kind, Kind::Table(rows) if rows.is_empty()));
                found.then_some(()).ok_or("canvas_editing_failed")?;
            }
            ("replace", None, Some(new)) => {
                self.parts.truncate(1);
                self.parts.extend(new);
            }
            ("replace", Some(Ok(at)), Some(mut new)) => {
                // The first new section stays the old one, and a list item keeps its depth.
                if let Some(first) = new.first_mut() {
                    first.id.clone_from(&self.parts[at].id);
                    if let (Kind::Item(_, depth, _), Kind::Item(_, old, _)) =
                        (&mut first.kind, &self.parts[at].kind)
                    {
                        *depth = *old;
                    }
                }
                self.parts.splice(at..=at, new);
            }
            // A cell is a section too.
            ("replace", Some(Err(_)), Some(new)) => {
                let html: Vec<String> = new.into_iter().map(|part| part.html).collect();
                let cells = self
                    .parts
                    .iter_mut()
                    .filter_map(|part| match &mut part.kind {
                        Kind::Table(rows) => Some(rows.iter_mut().flatten()),
                        _ => None,
                    });
                let cell = cells.flatten().find(|(id, _)| Some(id.as_str()) == section);
                cell.ok_or("canvas_editing_failed")?.1 = html.join("<br>");
            }
            _ => return Err("invalid_arguments"),
        }
        Ok(())
    }

    /// Reads Markdown with its boxes: `::: {.callout}` or `::: {.layout}` with `::: {.column}`s.
    fn read(&mut self, markdown: &str) -> Vec<Part> {
        let mut out: Vec<Part> = Vec::new();
        let mut boxes: Vec<&str> = Vec::new();
        let mut frame = None;
        let mut text = String::new();
        for line in markdown.lines().chain([":::"]) {
            let Some(name) = line.trim().strip_prefix(":::") else {
                text.push_str(line);
                text.push('\n');
                continue;
            };
            for mut part in self.read_text(&std::mem::take(&mut text)) {
                part.frame = frame;
                out.push(part);
            }
            match name.trim() {
                "" => {
                    if boxes.pop() != Some("column") {
                        frame = None;
                    }
                }
                name => {
                    let name = name.trim_matches(['{', '}', '.']);
                    boxes.push(name);
                    self.next += 1;
                    frame = match (name, frame) {
                        ("callout", _) => Some((self.next, None)),
                        ("column", Some((number, column))) => {
                            Some((number, Some(column.map_or(0, |column: usize| column + 1))))
                        }
                        _ => Some((self.next, None)),
                    };
                }
            }
        }
        out
    }

    fn read_text(&mut self, markdown: &str) -> Vec<Part> {
        let mut out: Vec<Part> = Vec::new();
        let mut html = String::new();
        // For each open list: its kind and depth, and where the item's own part is.
        let mut lists: Vec<u8> = Vec::new();
        let mut open_item: Vec<bool> = Vec::new();
        let mut quote = false;
        let mut code = false;
        let mut picture = false;
        let mut rows: Vec<Vec<(String, String)>> = Vec::new();
        let options =
            Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
        // An item ends where its text ends, before the list inside it.
        let end_item = |this: &mut Self,
                        html: &mut String,
                        lists: &[u8],
                        open: &mut Vec<bool>,
                        out: &mut Vec<Part>| {
            let Some(waits) = open.last_mut() else { return };
            if !std::mem::take(waits) {
                return;
            }
            let mut style = *lists.last().unwrap_or(&5);
            let mut text = std::mem::take(html);
            let mut done = false;
            for (mark, ticked) in [("\u{1}", true), ("\u{2}", false)] {
                if let Some(rest) = text.strip_prefix(mark) {
                    (style, done, text) = (7, ticked, rest.to_owned());
                }
            }
            out.push(this.part(Kind::Item(style, lists.len() - 1, done), text));
        };
        for event in Parser::new_ext(markdown, options) {
            match event {
                Event::Start(Tag::Item) => open_item.push(true),
                Event::End(TagEnd::Item) => {
                    end_item(self, &mut html, &lists, &mut open_item, &mut out);
                    open_item.pop();
                }
                Event::Start(Tag::List(start)) => {
                    end_item(self, &mut html, &lists, &mut open_item, &mut out);
                    lists.push(if start.is_some() { 6 } else { 5 });
                }
                Event::End(TagEnd::List(_)) => {
                    lists.pop();
                }
                Event::Start(Tag::BlockQuote(_)) => quote = true,
                Event::End(TagEnd::BlockQuote(_)) => quote = false,
                Event::End(TagEnd::Paragraph) if lists.is_empty() => {
                    let kind = if quote {
                        Kind::Quote
                    } else if html.starts_with("Link URL:") {
                        Kind::Card
                    } else if html.starts_with("File ID:") {
                        Kind::File
                    } else {
                        Kind::Text
                    };
                    let part = self.part(kind, std::mem::take(&mut html));
                    out.push(part);
                }
                Event::End(TagEnd::Heading(level)) => {
                    let level = match level {
                        HeadingLevel::H1 => 1,
                        HeadingLevel::H2 => 2,
                        _ => 3,
                    };
                    let part = self.part(Kind::Heading(level), std::mem::take(&mut html));
                    out.push(part);
                }
                Event::Start(Tag::CodeBlock(
                    CodeBlockKind::Fenced(_) | CodeBlockKind::Indented,
                )) => {
                    code = true;
                }
                Event::End(TagEnd::CodeBlock) => {
                    code = false;
                    let text = std::mem::take(&mut html);
                    let text = text.trim_end_matches("<br>").to_owned();
                    let part = self.part(Kind::Code, text);
                    out.push(part);
                }
                Event::Rule => {
                    let part = self.part(Kind::Divider, String::new());
                    out.push(part);
                }
                Event::Start(Tag::Table(_)) => rows.clear(),
                Event::Start(Tag::TableHead | Tag::TableRow) => rows.push(Vec::new()),
                Event::End(TagEnd::TableCell) => {
                    let cell = (self.fresh(), std::mem::take(&mut html));
                    if let Some(row) = rows.last_mut() {
                        row.push(cell);
                    }
                }
                Event::End(TagEnd::Table) => {
                    let part = self.part(Kind::Table(std::mem::take(&mut rows)), String::new());
                    out.push(part);
                }
                Event::Start(Tag::Strong) => html.push_str("<b>"),
                Event::End(TagEnd::Strong) => html.push_str("</b>"),
                Event::Start(Tag::Emphasis) => html.push_str("<i>"),
                Event::End(TagEnd::Emphasis) => html.push_str("</i>"),
                Event::Start(Tag::Strikethrough) => html.push_str("<del>"),
                Event::End(TagEnd::Strikethrough) => html.push_str("</del>"),
                Event::Start(Tag::Link { dest_url, .. }) => {
                    html.push_str(&format!("<lnk href=\"{}\">", escape(&dest_url)));
                }
                Event::End(TagEnd::Link) => html.push_str("</lnk>"),
                Event::Start(Tag::Image { dest_url, .. }) => {
                    picture = true;
                    html.push_str(&if dest_url.starts_with(['@', '#']) {
                        format!("<control data-remapped=\"true\"><a>{dest_url}</a></control>")
                    } else if let Some(file) = file_of(&dest_url) {
                        format!("File ID: {file} File URL: {}", escape(&dest_url))
                    } else {
                        format!("Link URL: {}", escape(&dest_url))
                    });
                }
                Event::End(TagEnd::Image) => picture = false,
                Event::Code(text) => html.push_str(&format!("<code>{}</code>", escape(&text))),
                Event::TaskListMarker(done) => html.push(if done { '\u{1}' } else { '\u{2}' }),
                Event::Text(text) if !picture => {
                    let text = escape(&text);
                    html.push_str(&if code {
                        text.replace('\n', "<br>")
                    } else {
                        emoji(&text)
                    });
                }
                Event::SoftBreak | Event::HardBreak => html.push_str("<br>"),
                Event::InlineHtml(tag) if tag.starts_with("<br") => html.push_str("<br>"),
                _ => {}
            }
        }
        out
    }

    pub fn html(&self) -> String {
        let mut out = String::from("<div class=\"quip-canvas-content\">");
        // The style and depth of the list that is open.
        let mut list: Option<(u8, usize)> = None;
        let mut frame = None;
        for part in &self.parts {
            let Part { id, kind, html, .. } = part;
            let item = match kind {
                Kind::Item(style, depth, _) => Some((*style, *depth)),
                _ => None,
            };
            if let Some((style, depth)) = list
                && (part.frame != frame || item.is_none_or(|(new, _)| new != style))
            {
                out.push_str(&"</ul>".repeat(depth + 1));
                out.push_str("</div>");
                list = None;
            }
            if part.frame != frame {
                out.push_str(&between(frame, part.frame));
                frame = part.frame;
            }
            if let Some((style, depth)) = item {
                let open = match list {
                    Some((_, open)) => open as isize,
                    None => {
                        out.push_str(&format!("<div data-section-style='{style}' class=\"list-numbering-restart-at\" style=\"--indent0: 0\">"));
                        -1
                    }
                };
                let depth_now = depth as isize;
                out.push_str(&"<ul>".repeat((depth_now - open).max(0) as usize));
                out.push_str(&"</ul>".repeat((open - depth_now).max(0) as usize));
                list = Some((style, depth));
            }
            out.push_str(&match kind {
                Kind::Text => format!("<p id=\"{id}\" class=\"line\">{html}</p>"),
                Kind::Heading(level) => format!("<h{level} id=\"{id}\">{html}</h{level}>"),
                Kind::Item(_, _, done) => format!(
                    "<li id='{id}' class='{}'><span id=\"{id}\">{html}</span><br/></li>",
                    if *done { "checked" } else { "" }
                ),
                Kind::Quote => {
                    format!("<blockquote><p id=\"{id}\" class=\"line\">{html}</p></blockquote>")
                }
                Kind::Code => format!("<p id=\"{id}\" class=\"prettyprint line\">{html}</p>"),
                Kind::Divider => format!("<hr id=\"{id}\" style='width:100%'>"),
                Kind::File => format!("<p id=\"{id}\" class='embedded-file'>{html}</p>"),
                Kind::Card => format!("<p id=\"{id}\" class='embedded-link'>{html}</p>"),
                Kind::Table(rows) => {
                    let mut table = String::from("<table>");
                    for row in rows {
                        table.push_str("<tr>");
                        for (id, html) in row {
                            table.push_str(&format!(
                                "<td><p id=\"{id}\" class=\"line\">{html}</p></td>"
                            ));
                        }
                        table.push_str("</tr>");
                    }
                    table + "</table>"
                }
            });
        }
        if let Some((_, depth)) = list {
            out.push_str(&"</ul>".repeat(depth + 1));
            out.push_str("</div>");
        }
        out + &between(frame, None) + "</div>"
    }
}

/// Closes one box and opens the next. The names are the ones of Slack's editor.
fn between(from: Option<(u64, Option<usize>)>, to: Option<(u64, Option<usize>)>) -> String {
    let column = "<div class=\"flexbox-layout-column\">";
    if from.map(|(number, _)| number) == to.map(|(number, _)| number) {
        return format!("</div>{column}");
    }
    let close = if from.is_some() { "</div></div>" } else { "" };
    let open = match to {
        None => String::new(),
        Some((_, None)) => {
            "<div class=\"callout-layout-container\"><div class=\"callout-layout-column\">".into()
        }
        Some((_, Some(_))) => format!("<div class=\"flexbox-layout-container\">{column}"),
    };
    format!("{close}{open}")
}

/// The file behind a link to it, or its bare ID.
fn file_of(url: &str) -> Option<&str> {
    let id = |part: &&str| {
        part.len() > 8
            && part.starts_with('F')
            && part
                .bytes()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    };
    let is_plain = !url.contains(':') || url.contains("/files/") || url.contains("/mock/");
    url.split(['/', '-', '?']).find(id).filter(|_| is_plain)
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Turns `:name:` into Slack's emoji element.
fn emoji(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find(':') {
        let name = rest[start + 1..].split(':').next().unwrap_or_default();
        let ends = rest[start + 1 + name.len()..].starts_with(':');
        let valid = name.len() > 1
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "_-+".contains(c))
            && name.chars().any(|c| c.is_ascii_lowercase());
        if ends && valid {
            out.push_str(&rest[..start]);
            out.push_str(&format!("<control data-remapped=\"true\"><img alt=\"{name}\" data-is-slack>:{name}:</img></control>"));
            rest = &rest[start + name.len() + 2..];
        } else {
            out.push_str(&rest[..=start]);
            rest = &rest[start + 1..];
        }
    }
    out + rest
}
