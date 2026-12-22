//! Draws the content of a message. Search results, previews and profiles use it too.

use std::borrow::Cow;
use std::ops::Range;

use rune::{
    Color, El, InlineImage, Link, LinkPaint, PointerPress, Span, SurfaceFit, TextStyle, Tx, col,
    el, rich, row, text,
};
use taut_plugins::rules::clean_link;
use taut_slack::body::{self, Block, Body, Inline, Style};
use taut_slack::{Id, Ts, emoji};

use super::{files, look, when};
use crate::icons::Icon;
use crate::state::State;
use crate::{menus, theme, ui};

/// More emoji than this in a message keep their usual size.
const MAX_JUMBO: usize = 23;
const EMOJI: f32 = 22.0;
const JUMBO: f32 = 32.0;

/// How the text of one body looks.
#[derive(Clone, Copy)]
pub struct Paint {
    pub style: TextStyle,
    pub color: Color,
    /// Writes "(edited)" after the last word.
    pub edited: bool,
    /// Emoji that stand alone are large.
    pub jumbo: bool,
}

impl Default for Paint {
    fn default() -> Self {
        Self {
            style: theme::BODY,
            color: theme::text(),
            edited: false,
            jumbo: true,
        }
    }
}

pub fn view(s: &State, content: &Body) -> Vec<El> {
    draw(s, content, Paint::default())
}

/// The content as text, with mentions as names, for previews, copying and notifications.
pub fn plain(s: &State, content: &Body) -> String {
    let content = with_rules(s, content);
    body::plain_text(&content, |item| match item {
        Inline::User(user, _) => format!("@{}", s.user_name(user)),
        Inline::Channel { id, name, .. } => format!("#{}", channel_label(s, id, name.as_deref())),
        Inline::Usergroup { handle, .. } => group_label(handle.as_deref()),
        _ => String::new(),
    })
}

fn channel_label(s: &State, id: &Id, name: Option<&str>) -> String {
    match name {
        Some(name) if s.store().channel(id).is_none() => name.to_owned(),
        _ => s.channel_name(id).to_string(),
    }
}

fn group_label(handle: Option<&str>) -> String {
    format!("@{}", handle.unwrap_or("group").trim_start_matches('@'))
}

/// Applies the plugins' text and link rules. Without rules this copies nothing.
fn with_rules<'a>(s: &State, content: &'a Body) -> Cow<'a, Body> {
    let rules = look::rules(s);
    if rules.is_empty() {
        return Cow::Borrowed(content);
    }
    let replace = |text: &mut String| {
        for rule in &rules.text {
            if let Cow::Owned(next) = rule.apply(text) {
                *text = next;
            }
        }
    };
    let run = |items: &mut Vec<Inline>| {
        for item in items {
            match item {
                Inline::Text(text, _) => replace(text),
                Inline::Link { url, label, .. } => {
                    if let Cow::Owned(clean) = clean_link(url, &rules.links) {
                        if label.as_ref() == Some(url) {
                            *label = None;
                        }
                        *url = clean;
                    }
                    if let Some(label) = label {
                        replace(label);
                    }
                }
                _ => {}
            }
        }
    };
    let mut content = content.clone();
    for block in &mut content {
        match block {
            Block::Text(items)
            | Block::Quote(items)
            | Block::Context { text: items, .. }
            | Block::Thumb { text: items, .. } => run(items),
            Block::Header(text) | Block::Code(text) => replace(text),
            Block::List { items, .. } | Block::Fields(items) => items.iter_mut().for_each(run),
            Block::Table(rows) => rows.iter_mut().flatten().for_each(run),
            _ => {}
        }
    }
    Cow::Owned(content)
}

pub fn draw(s: &State, content: &Body, paint: Paint) -> Vec<El> {
    let content = with_rules(s, content);
    let last = content.len().saturating_sub(1);
    let jumbo = paint.jumbo && is_only_emoji(&content);
    let mut out = Vec::with_capacity(content.len() + 1);
    let mut marked = !paint.edited;
    for (at, block) in content.iter().enumerate() {
        let mark = paint.edited && at == last;
        let first = at == 0;
        match block {
            Block::Text(items) => {
                marked |= mark;
                let paint = Paint {
                    edited: mark,
                    jumbo,
                    ..paint
                };
                out.push(run(s, items, paint));
            }
            Block::Header(title) => out.push(
                text(title.clone())
                    .font(theme::HEADER)
                    .color(theme::text())
                    .w_full()
                    .wrap()
                    .mt(if first { 0.0 } else { 8.0 })
                    .mb(4.0)
                    .selectable(true),
            ),
            Block::Quote(items) => {
                marked |= mark;
                let paint = Paint {
                    edited: mark,
                    jumbo: false,
                    ..paint
                };
                out.push(quote(vec![run(s, items, paint)]));
            }
            Block::Code(code) => out.push(pre(code)),
            Block::List {
                ordered,
                indent,
                start,
                items,
            } => {
                for (number, item) in (*start..).zip(items) {
                    out.push(list_item(s, *ordered, *indent, number, item, paint));
                }
            }
            Block::Divider => out.push(el().w_full().h(1.0).my(8.0).fill(theme::edge())),
            Block::Image { picture, title } => {
                let mut image = col().w_full().gap(4.0).my(4.0);
                if let Some(title) = title {
                    let title = emoji::replace_shortcodes(title);
                    image = image.child(
                        text(title)
                            .font(theme::LABEL)
                            .color(theme::muted())
                            .w_full()
                            .wrap(),
                    );
                }
                out.push(image.child(files::picture(s, picture)));
            }
            Block::Context { icon, text } => {
                let small = Paint {
                    style: theme::LABEL,
                    color: theme::muted(),
                    edited: false,
                    jumbo: false,
                };
                let mut line = row().w_full().gap(8.0).items_start().my(4.0);
                if let Some(icon) = icon {
                    line =
                        line.child(files::square(s, &icon.url, 20.0, 2.0).help(icon.alt.clone()));
                }
                out.push(line.child(run(s, text, small).grow(1.0).shrink()));
            }
            Block::Fields(fields) => {
                let mut grid = col().w_full().gap(8.0).my(4.0);
                for pair in fields.chunks(2) {
                    let mut line = row().w_full().gap(16.0).items_start();
                    for field in pair {
                        line = line.child(run(s, field, inner(paint)).grow(1.0).shrink());
                    }
                    if pair.len() == 1 {
                        line = line.child(el().grow(1.0));
                    }
                    grid = grid.child(line);
                }
                out.push(grid);
            }
            Block::Thumb { text, picture } => out.push(
                row()
                    .w_full()
                    .gap(16.0)
                    .items_start()
                    .my(4.0)
                    .child(run(s, text, inner(paint)).grow(1.0).shrink())
                    .child(files::square(s, &picture.url, 88.0, 8.0).label(picture.alt.clone())),
            ),
            Block::Buttons(buttons) => {
                let mut line = row().w_full().flex_wrap().gap(8.0).my(4.0);
                for (at, button) in buttons.iter().enumerate() {
                    line = line.child(action(at, button));
                }
                out.push(line);
            }
            Block::Table(rows) => out.push(table(s, rows, paint)),
            Block::Unsupported(kind) => out.push(
                text(format!(
                    "This part of the message only shows in Slack ({kind})."
                ))
                .font(theme::LABEL)
                .color(theme::faint())
                .w_full()
                .wrap(),
            ),
        }
    }
    if !marked {
        out.push(text("(edited)").font(theme::LABEL).color(theme::faint()));
    }
    out
}

fn inner(paint: Paint) -> Paint {
    Paint {
        edited: false,
        jumbo: false,
        ..paint
    }
}

/// The bar on the left of quoted text.
pub fn quote(content: Vec<El>) -> El {
    row()
        .w_full()
        .my(4.0)
        .gap(12.0)
        .child(
            el().w(4.0)
                .self_stretch()
                .radius(8.0)
                .fill(theme::muted())
                .a11y_hidden(),
        )
        .child(col().grow(1.0).shrink().children(content))
}

/// A code block with a button that copies it.
pub fn pre(code: &str) -> El {
    let copied: std::rc::Rc<str> = code.into();
    el().hover_group()
        .w_full()
        .my(4.0)
        .padding(8.0)
        .radius(4.0)
        .fill(theme::code_wash())
        .border(1.0, theme::white(0.13))
        .child(
            text(code.to_owned())
                .font(theme::CODE)
                .color(theme::text())
                .w_full()
                .wrap_anywhere()
                .selectable(true),
        )
        .child(
            ui::icon_button("copy-code", "Copy code", Icon::Copy)
                .pin(None, Some(4.0), Some(4.0), None)
                .fill(theme::bg())
                .border(1.0, theme::border())
                .group_opacity(0.0, 1.0)
                .on_press(move |tx: &mut Tx| tx.copy(copied.to_string())),
        )
}

fn list_item(
    s: &State,
    ordered: bool,
    indent: u8,
    number: u32,
    item: &[Inline],
    paint: Paint,
) -> El {
    let marker = if ordered {
        match indent % 3 {
            0 => format!("{number}."),
            1 => format!("{}.", letters(number)),
            _ => format!("{}.", roman(number)),
        }
    } else {
        ["•", "◦", "▪"][usize::from(indent % 3)].to_owned()
    };
    let depth = f32::from(indent) * 28.0;
    let copied = format!("{}{marker} ", "    ".repeat(usize::from(indent)));
    row()
        .w_full()
        .items_start()
        .child(
            text(marker)
                .font(paint.style)
                .color(paint.color)
                .w(28.0 - 6.0)
                .ml(depth)
                .mr(6.0)
                .align(rune::Align::End)
                .a11y_hidden(),
        )
        .child(
            run(s, item, inner(paint))
                .grow(1.0)
                .shrink()
                .copy_prefix(copied),
        )
}

fn letters(number: u32) -> String {
    let mut out = String::new();
    let mut left = number.max(1);
    while left > 0 {
        left -= 1;
        out.insert(0, char::from(b'a' + (left % 26) as u8));
        left /= 26;
    }
    out
}

fn roman(number: u32) -> String {
    if !(1..4000).contains(&number) {
        return number.to_string();
    }
    let mut left = number;
    let mut out = String::new();
    for (value, digits) in [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ] {
        while left >= value {
            out.push_str(digits);
            left -= value;
        }
    }
    out
}

fn table(s: &State, rows: &[Vec<Vec<Inline>>], paint: Paint) -> El {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let mut out = col()
        .w_full()
        .my(4.0)
        .radius(8.0)
        .border(1.0, theme::border())
        .clip_rounded(8.0);
    for (at, cells) in rows.iter().enumerate() {
        if at > 0 {
            out = out.child(el().w_full().h(1.0).fill(theme::border()));
        }
        let mut line = row().w_full().items_stretch();
        if at == 0 {
            line = line.fill(theme::surface());
        }
        for column in 0..columns {
            if column > 0 {
                line = line.child(el().w(1.0).self_stretch().fill(theme::border()));
            }
            let mut paint = inner(paint);
            if at == 0 {
                paint.style = theme::BODY_BOLD;
            }
            let cell = cells.get(column).map_or(&[][..], Vec::as_slice);
            line = line.child(
                el().grow(1.0)
                    .shrink()
                    .px(12.0)
                    .py(6.0)
                    .child(run(s, cell, paint)),
            );
        }
        out = out.child(line);
    }
    out
}

fn action(at: usize, button: &body::Button) -> El {
    let look = if button.primary {
        ui::Look::Primary
    } else if button.danger {
        ui::Look::Danger
    } else {
        ui::Look::Plain
    };
    let out = ui::button(format!("action-{at}"), &button.label, look);
    match button.url.clone() {
        Some(url) => out
            .help(url.clone())
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_url(&url, tx)),
        None => out,
    }
}

fn is_only_emoji(content: &Body) -> bool {
    let [Block::Text(items)] = content.as_slice() else {
        return false;
    };
    let mut count = 0;
    items.iter().all(|item| match item {
        Inline::Emoji(_) => {
            count += 1;
            count <= MAX_JUMBO
        }
        Inline::Text(text, _) => text.trim().is_empty(),
        _ => false,
    }) && count > 0
}

/// One paragraph with its styles, links and inline pictures.
struct Run<'a> {
    s: &'a State,
    paint: Paint,
    text: String,
    spans: Vec<Span>,
    links: Vec<Link>,
    strikes: Vec<(usize, usize, Option<Color>)>,
    images: Vec<(Range<usize>, InlineImage)>,
    helps: Vec<(Range<usize>, String)>,
}

impl Run<'_> {
    fn push(&mut self, text: &str) -> Range<usize> {
        let start = self.text.len();
        self.text.push_str(text);
        start..self.text.len()
    }

    /// The span of a style, or `None` for plain text.
    fn styled(&mut self, range: &Range<usize>, style: Style) -> Option<Span> {
        if style.has(Style::STRIKE) {
            self.strikes.push((range.start, range.end, None));
        }
        if style == Style::default() || style == Style::STRIKE {
            return None;
        }
        let mut span = Span::new(range.start, range.end);
        if style.has(Style::BOLD) {
            span = span.weight(700.0);
        }
        if style.has(Style::ITALIC) {
            span = span.italic();
        }
        if style.has(Style::UNDERLINE) {
            span = span.underline(self.paint.color);
        }
        if style.has(Style::CODE) {
            span = span
                .mono()
                .size(theme::CODE.size)
                .color(theme::code())
                .bg(theme::code_wash(), 3.0);
        }
        Some(span)
    }

    fn mention(&mut self, label: &str, id: String, style: Style, me: bool) {
        let range = self.push(label);
        let (color, bg) = if me {
            (theme::orange(), theme::mention_wash())
        } else {
            (theme::link(), theme::link_wash())
        };
        let span = self
            .styled(&range, style)
            .unwrap_or_else(|| Span::new(range.start, range.end));
        self.spans.push(span.color(color).bg(bg, 2.0));
        if !id.is_empty() {
            let hover = if me {
                theme::mention_wash()
            } else {
                theme::link_wash_hover()
            };
            self.links
                .push(Link::new(range, id).hover(LinkPaint::new().bg(hover)));
        }
    }

    fn emoji(&mut self, name: &str) {
        let size = if self.paint.jumbo {
            JUMBO
        } else {
            EMOJI * self.paint.style.size / theme::BODY.size
        };
        let help = format!(":{name}:");
        if let Some(glyph) = standard_emoji(self.s, name) {
            let range = self.push(&glyph);
            // The glyphs of an emoji font are wider than the font's size.
            self.spans
                .push(Span::new(range.start, range.end).size(size * 0.82));
            self.helps.push((range, help));
            return;
        }
        let image = custom_emoji(self.s, name).and_then(|url| self.s.pictures.get(&url));
        let range = self.push(&help);
        if let Some(image) = image {
            let descent = size * 0.24;
            let image = InlineImage::new(image.pixels().clone(), size, size - descent, descent)
                .label(help.clone())
                .help(help);
            self.images.push((range, image));
        }
    }

    fn item(&mut self, item: &Inline) {
        match item {
            Inline::Text(text, style) => {
                let range = self.push(text);
                let span = self.styled(&range, *style);
                self.spans.extend(span);
            }
            Inline::Link { url, label, style } => {
                let range = self.push(label.as_deref().unwrap_or(url));
                let span = self
                    .styled(&range, *style)
                    .unwrap_or_else(|| Span::new(range.start, range.end));
                self.spans.push(span.color(theme::link()));
                let mut link = Link::new(range, url.clone())
                    .href(url.clone())
                    .hover(LinkPaint::new().underline(theme::link()));
                if label.as_deref().is_some_and(|label| label != url) {
                    link = link.help(url.clone());
                }
                self.links.push(link);
            }
            Inline::User(user, style) => {
                let me = self.s.store().me == *user;
                let label = format!("@{}", self.s.user_name(user));
                self.mention(&label, format!("u:{user}"), *style, me);
            }
            Inline::Channel { id, name, style } => {
                let label = format!("#{}", channel_label(self.s, id, name.as_deref()));
                self.mention(&label, format!("c:{id}"), *style, false);
            }
            Inline::Usergroup { handle, .. } => {
                let label = group_label(handle.as_deref());
                self.mention(&label, String::new(), Style::default(), false);
            }
            Inline::Broadcast(kind) => {
                let label = format!("@{}", kind.name());
                self.mention(&label, String::new(), Style::default(), true);
            }
            Inline::Emoji(name) => self.emoji(name),
            Inline::Date {
                secs,
                format,
                fallback,
            } => {
                let hours_24 = self.s.messages.hours_24.get();
                let shown = when::format(*secs, format, hours_24);
                let range = self.push(if shown.is_empty() { fallback } else { &shown });
                self.helps.push((range, when::full(*secs, hours_24)));
            }
        }
    }
}

/// Draws one paragraph.
pub fn run(s: &State, items: &[Inline], paint: Paint) -> El {
    let mut run = Run {
        s,
        paint,
        text: String::new(),
        spans: Vec::new(),
        links: Vec::new(),
        strikes: Vec::new(),
        images: Vec::new(),
        helps: Vec::new(),
    };
    for item in items {
        run.item(item);
    }
    let mut uncopied = None;
    if paint.edited {
        let range = run.push(" (edited)");
        run.spans.push(
            Span::new(range.start, range.end)
                .size(theme::LABEL.size)
                .color(theme::faint()),
        );
        uncopied = Some(range);
    }
    let mut style = paint.style;
    if paint.jumbo && !run.text.is_empty() {
        style.line_height = JUMBO + 8.0;
    }
    let has_url = run.links.iter().any(|link| link.href.is_some());
    let has_links = !run.links.is_empty();
    let mut out = rich(run.text, run.spans)
        .font(style)
        .color(paint.color)
        .w_full()
        .wrap_anywhere()
        .dir_by_paragraph()
        .selectable(true);
    if !run.strikes.is_empty() {
        out = out.strikes(run.strikes);
    }
    for link in run.links {
        out = out.link(link);
    }
    for (range, image) in run.images {
        out = out.inline_image(range, image);
    }
    for (range, help) in run.helps {
        out = out.text_help(range, help);
    }
    if let Some(range) = uncopied {
        out = out.uncopied(range);
    }
    if has_links {
        out = out.on_link(|s: &mut State, id, tx| follow(s, id, tx));
        // Rune's own menu for addresses opens or copies them.
        if !has_url {
            out = out.on_link_secondary(|s: &mut State, id, at, tx| link_menu(s, id, at, tx));
        }
    }
    out
}

/// Goes where a link or mention points.
pub fn follow(s: &mut State, id: &str, tx: &mut Tx) {
    match id.split_at_checked(2) {
        Some(("u:", user)) => s.open_profile(&Id::new(user), tx),
        Some(("c:", channel)) => s.open_channel(&Id::new(channel), tx),
        _ => match permalink(s, id) {
            Some((channel, ts, Some(root))) if root != ts => s.open_reply(&channel, root, ts, tx),
            Some((channel, ts, _)) => s.open_message(&channel, ts, tx),
            None => s.open_url(id, tx),
        },
    }
}

pub fn link_menu(s: &mut State, id: &str, at: PointerPress, tx: &mut Tx) {
    let target = match id.split_at_checked(2) {
        Some(("u:", user)) => menus::Target::User(Id::new(user)),
        Some(("c:", channel)) => menus::Target::Channel(Id::new(channel)),
        _ => return,
    };
    menus::open(s, target, [at.x, at.y], tx);
}

/// The message that `https://team.slack.com/archives/C1/p1712345678123456` names, in this workspace.
fn permalink(s: &State, url: &str) -> Option<(Id, Ts, Option<Ts>)> {
    let (host, path) = url.split_once("://")?.1.split_once('/')?;
    let domain = &s.store().team.domain;
    if host != format!("{domain}.slack.com") {
        return None;
    }
    let (channel, rest) = path.strip_prefix("archives/")?.split_once('/')?;
    let (ts, query) = rest.split_once('?').unwrap_or((rest, ""));
    let ts = Ts(ts.strip_prefix('p')?.parse().ok()?);
    s.store().channel(channel)?;
    let root = query
        .split('&')
        .find_map(|pair| pair.strip_prefix("thread_ts="))
        .and_then(Ts::parse);
    Some((Id::new(channel), ts, root))
}

/// The address of a custom emoji, through its aliases.
fn custom_emoji(s: &State, name: &str) -> Option<String> {
    let store = s.store();
    let mut name = name.split("::").next().unwrap_or(name);
    for _ in 0..4 {
        let url = store.emoji.get(name)?;
        match url.strip_prefix("alias:") {
            Some(other) => name = other,
            None => return Some(url.clone()),
        }
    }
    None
}

/// The glyph of an emoji, also where it is an alias for a standard one.
fn standard_emoji(s: &State, name: &str) -> Option<String> {
    emoji::unicode(name).or_else(|| {
        let store = s.store();
        emoji::unicode(store.emoji.get(name)?.strip_prefix("alias:")?)
    })
}

/// A standard or custom emoji by its name, without colons.
pub fn emoji(s: &State, name: &str, size: f32) -> El {
    if let Some(glyph) = standard_emoji(s, name) {
        let mut style = theme::BODY;
        style.size = size * 0.82;
        style.line_height = size;
        return el()
            .size(size, size)
            .center()
            .child(text(glyph).font(style));
    }
    let picture = el().size(size, size);
    match custom_emoji(s, name).and_then(|url| s.pictures.get(&url)) {
        Some(image) => picture.pixels_fit(image.pixels(), SurfaceFit::Fit),
        None => picture,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_markers() {
        assert_eq!([1, 26, 27, 52, 703].map(letters).join(" "), "a z aa az aaa");
        assert_eq!(
            [1, 4, 9, 14, 40, 1994].map(roman).join(" "),
            "i iv ix xiv xl mcmxciv"
        );
    }
}
