//! Draws the content of a message. Search results, previews and profiles use it too.

use std::borrow::Cow;
use std::ops::Range;

use rune::{
    Color, El, GridTrack, InlineImage, LineHeightMode, Link, LinkPaint, PillStyle, PointerPress,
    Span, SpanBox, SurfaceFit, TextStyle, Tx, col, el, rich, row, text,
};
use taut_plugins::rules::clean_link;
use taut_slack::body::{self, Block, Body, Inline, Style};
use taut_slack::{Id, Ts, emoji};

use super::{apps, files, look, when};
use crate::blocks::{self, Host};
use crate::icons::Icon;
use crate::state::State;
use crate::{links, menus, profile, search, theme, ui, workflows};

/// More emoji than this in a message keep their usual size.
const MAX_JUMBO: usize = 23;
const EMOJI: f32 = 22.0;
const JUMBO: f32 = 32.0;
/// How far each level of a list moves in.
const LIST_STEP: f32 = 28.0;

/// How the text of one body looks.
#[derive(Clone, Copy)]
pub struct Paint<'a> {
    pub style: TextStyle,
    pub color: Color,
    /// Writes "(edited)" after the last word.
    pub edited: bool,
    /// Emoji that stand alone are large.
    pub jumbo: bool,
    /// Marks the words that the user searched for.
    pub found: bool,
    /// Who hears what the user does with the controls of an app.
    pub host: Option<Host<'a>>,
}

impl Default for Paint<'_> {
    fn default() -> Self {
        Self {
            style: theme::BODY,
            color: theme::body(),
            edited: false,
            jumbo: true,
            found: false,
            host: None,
        }
    }
}

/// The content as text, with mentions as names, for previews, copying and notifications.
pub fn plain(s: &State, content: &Body) -> String {
    let content = with_rules(s, content);
    body::plain_text(&content, |item| name(s, item))
}

/// What a mention says as text.
pub fn name(s: &State, item: &Inline) -> String {
    match item {
        Inline::User(user, _) => format!("@{}", s.user_name(user)),
        Inline::Channel { id, name, .. } => format!("#{}", channel_label(s, id, name.as_deref())),
        Inline::Usergroup { handle, .. } => group_label(handle.as_deref()),
        Inline::Token { id, .. } => crate::builder::label(s, id),
        _ => String::new(),
    }
}

const LOCK: rune::Icon = rune::Icon {
    name: "lock",
    view: 20.0,
    body: r#"<path fill="none" stroke="currentColor" stroke-width="1.4" d="M4.800 8.800h10.400a.8.8 0 0 1 .8.8v6.600a.8.8 0 0 1-.8.8H4.800a.8.8 0 0 1-.8-.8V9.600a.8.8 0 0 1 .8-.8zM6.800 8.800V6.200a3.200 3.200 0 0 1 6.400 0v2.600"/>"#,
};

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
            | Block::Thumb { text: items, .. }
            | Block::Aside { text: items, .. }
            | Block::Alert { text: items, .. } => run(items),
            Block::Header(text, _) | Block::Code(text) => replace(text),
            Block::List { items, .. } | Block::Fields(items) => items.iter_mut().for_each(run),
            Block::Table(rows) => rows.iter_mut().flatten().for_each(run),
            Block::Cards(cards) => cards.iter_mut().for_each(|card| {
                [&mut card.title, &mut card.subtitle, &mut card.text]
                    .into_iter()
                    .for_each(run);
            }),
            _ => {}
        }
    }
    Cow::Owned(content)
}

pub fn draw(s: &State, content: &Body, paint: Paint) -> Vec<El> {
    let content = with_rules(s, content);
    let last = content.len().saturating_sub(1);
    // The blocks of an app keep their distance. A person's words do not.
    let app = content.iter().any(|block| {
        matches!(
            block,
            Block::Header(_, 0)
                | Block::Fields(_)
                | Block::Controls(_)
                | Block::Thumb { .. }
                | Block::Context { .. }
                | Block::Aside { .. }
                | Block::Alert { .. }
                | Block::Cards(_)
        )
    });
    let prefs = s.store().prefs;
    let large = prefs.jumbo_emoji && !prefs.compact && !prefs.plain_emoji;
    let jumbo = paint.jumbo && large && is_only_emoji(&content);
    let mut out = Vec::with_capacity(content.len() + 1);
    let mut marked = !paint.edited;
    for (at, block) in content.iter().enumerate() {
        let mark = paint.edited && at == last;
        match block {
            Block::Text(items) => {
                marked |= mark;
                let paint = Paint {
                    edited: mark,
                    jumbo,
                    ..paint
                };
                let text = run(s, items, paint);
                out.push(if app { text.mt(4.0).mb(8.0) } else { text });
            }
            Block::Header(title, level) => out.push(
                text(title.clone())
                    .font(match level {
                        1 => theme::HEADER,
                        2 => theme::HEADER_MEDIUM,
                        _ => theme::NAME,
                    })
                    .color(paint.color)
                    .w_full()
                    .wrap()
                    .mt(4.0)
                    .mb(8.0)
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
                out.push(files::block(s, picture, title.as_deref()));
            }
            Block::Context { icons, text } => {
                let small = Paint {
                    style: theme::LABEL,
                    color: theme::time(),
                    edited: false,
                    jumbo: false,
                    found: paint.found,
                    host: None,
                };
                let mut line = row().w_full().gap(4.0).items_center().mt(8.0).mb(2.0);
                for icon in icons {
                    line =
                        line.child(files::square(s, &icon.url, 20.0, 2.0).help(icon.alt.clone()));
                }
                let gap = if icons.is_empty() { 0.0 } else { 4.0 };
                out.push(line.child(run(s, text, small).grow(1.0).shrink().pl(gap)));
            }
            Block::Fields(fields) => {
                let mut grid = col().w_full().max_w(600.0).gap(8.0).mt(4.0).mb(8.0);
                for pair in fields.chunks(2) {
                    let mut line = row().w_full().items_start();
                    for field in pair {
                        line = line.child(run(s, field, inner(paint)).w_frac(0.5).pr(8.0));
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
                    .mt(4.0)
                    .mb(8.0)
                    .child(run(s, text, inner(paint)).grow(1.0).shrink())
                    .child(files::square(s, &picture.url, 88.0, 8.0).label(picture.alt.clone())),
            ),
            Block::Controls(controls) => out.push(
                row()
                    .w_full()
                    .flex_wrap()
                    .gap(8.0)
                    .mt(4.0)
                    .mb(8.0)
                    .items_start()
                    .children(
                        controls
                            .iter()
                            .map(|control| blocks::control(s, paint.host, control, false)),
                    ),
            ),
            Block::Input {
                label,
                hint,
                optional,
                control,
            } => out.push(blocks::input(
                s,
                paint.host,
                (label, hint, *optional),
                control,
            )),
            Block::Table(rows) => out.push(table(s, rows, paint)),
            Block::Aside { text, control } => out.push(apps::aside(s, text, control, paint)),
            Block::Alert { level, text } => out.push(apps::alert(s, level, text, paint)),
            Block::Cards(cards) => out.push(apps::cards(s, cards, paint)),
            Block::Video(video) => out.push(apps::video(s, video, paint)),
            Block::Call(call) => out.push(apps::call(s, call)),
            Block::Contact(user) => out.push(apps::contact(s, user)),
            Block::Section {
                name,
                emoji,
                channels,
            } => out.push(apps::section(s, name, emoji, channels)),
            Block::Unsupported(_) => out.push(apps::unknown()),
        }
    }
    if !marked {
        out.push(text("(edited)").font(theme::LABEL).color(theme::edited()));
    }
    out
}

pub(super) fn inner(paint: Paint<'_>) -> Paint<'_> {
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
        .padding(9.0)
        .radius(4.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .child(
            text(code.to_owned())
                .font(theme::CODE)
                .color(theme::body())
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
    let (marker, sign) = if ordered {
        let number = match indent % 3 {
            0 => format!("{number}."),
            1 => format!("{}.", letters(number)),
            _ => format!("{}.", roman(number)),
        };
        let label = text(number.clone())
            .font(paint.style)
            .color(paint.color)
            .w(LIST_STEP - 12.0)
            .mr(12.0)
            .align(rune::Align::End);
        (number, label)
    } else {
        // Drawn, because the dots of the font are smaller than Slack's.
        let dot = el().size(6.0, 6.0).mt(paint.style.line_height / 2.0 - 2.0);
        let dot = match indent % 3 {
            0 => dot.radius(3.0).fill(paint.color),
            1 => dot.radius(3.0).border(1.0, paint.color),
            _ => dot.fill(paint.color),
        };
        let sign = ["•", "◦", "▪"][usize::from(indent % 3)];
        (sign.to_owned(), dot.ml(8.0).mr(LIST_STEP - 14.0))
    };
    let copied = format!("{}{marker} ", "    ".repeat(usize::from(indent)));
    row()
        .w_full()
        .items_start()
        .pl(f32::from(indent) * LIST_STEP)
        .child(sign.a11y_hidden())
        .child(
            run(s, item, inner(paint))
                .grow(1.0)
                .shrink()
                .copy_prefix(copied),
        )
}

pub fn letters(number: u32) -> String {
    let mut out = String::new();
    let mut left = number.max(1);
    while left > 0 {
        left -= 1;
        out.insert(0, char::from(b'a' + (left % 26) as u8));
        left /= 26;
    }
    out
}

pub fn roman(number: u32) -> String {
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
    let mut grid = el()
        .grid_columns(&vec![GridTrack::auto(); columns])
        .role("table");
    for (at, cells) in rows.iter().enumerate() {
        for column in 0..columns {
            let mut paint = inner(paint);
            if at == 0 {
                paint.style = theme::BODY_BOLD;
            }
            let cell = cells.get(column).map_or(&[][..], Vec::as_slice);
            let edges = [
                if at == 0 { 0.0 } else { 1.0 },
                0.0,
                0.0,
                if column == 0 { 0.0 } else { 1.0 },
            ];
            grid = grid.child(
                el().px(12.0)
                    .pt(if at == 0 { 2.75 } else { 3.75 })
                    .pb(1.75)
                    .border_sides(edges, theme::border())
                    .role(if at == 0 { "columnheader" } else { "cell" })
                    .child(run(s, cell, paint)),
            );
        }
    }
    el().self_start()
        .max_w_full()
        .my(4.0)
        .padding(1.0)
        .radius(4.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .scroll_x()
        .child(grid)
}

/// The first colour in the text, such as `#e01e5a`, and where it ends.
fn color_code(text: &str) -> Option<(usize, Color)> {
    let part = |c: char| c.is_alphanumeric() || matches!(c, '#' | '_' | '&' | '/');
    text.match_indices('#').find_map(|(at, _)| {
        let digits = text.get(at + 1..at + 7)?;
        let starts = !text[..at].chars().next_back().is_some_and(part);
        let ends = !text[at + 7..].chars().next().is_some_and(part);
        let fits = starts && ends && digits.bytes().all(|byte| byte.is_ascii_hexdigit());
        let color = theme::color(digits).filter(|_| fits)?;
        Some((at + 7, color))
    })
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
    paint: Paint<'a>,
    text: String,
    spans: Vec<Span>,
    links: Vec<Link>,
    strikes: Vec<(usize, usize, Option<Color>)>,
    images: Vec<(Range<usize>, InlineImage)>,
    locked: Vec<Range<usize>>,
    helps: Vec<(Range<usize>, String)>,
    boxes: Vec<(Range<usize>, SpanBox)>,
}

impl<'a> Run<'a> {
    fn new(s: &'a State, paint: Paint<'a>) -> Self {
        Self {
            s,
            paint,
            text: String::new(),
            spans: Vec::new(),
            links: Vec::new(),
            strikes: Vec::new(),
            images: Vec::new(),
            locked: Vec::new(),
            helps: Vec::new(),
            boxes: Vec::new(),
        }
    }

    fn push(&mut self, text: &str) -> Range<usize> {
        let start = self.text.len();
        self.text.push_str(text);
        start..self.text.len()
    }

    fn words(&mut self, text: &str, style: Style) {
        let range = self.push(text);
        let span = self.styled(&range, style);
        self.spans.extend(span);
    }

    /// A small square of a colour that the text names.
    fn sample(&mut self, color: Color) {
        self.push("\u{2009}");
        let range = self.push("\u{2003}");
        let square = SpanBox::new()
            .bg(color)
            .border(theme::border(), 1.0)
            .vpad(-2.0)
            .radius(3.0);
        self.boxes.push((range, square));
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
            span = span.mono().size(theme::CODE.size).color(theme::code());
            self.boxes.push((
                range.clone(),
                SpanBox::new()
                    .bg(theme::bg())
                    .border(theme::border(), 1.0)
                    .pad(4.0)
                    .vpad(3.0)
                    .radius(3.0),
            ));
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
        self.spans.push(span.color(color));
        self.boxes.push((
            range.clone(),
            SpanBox::new().bg(bg).pad(2.0).vpad(1.0).radius(2.0),
        ));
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

    /// Slack's grey label for a channel that the user cannot see.
    fn missing_channel(&mut self, label: &str) {
        let range = self.push(label);
        self.locked.push(range.clone());
        let help = "You don\u{2019}t have access to this channel (ex. it\u{2019}s private or in a workspace you\u{2019}re not a part of), so its name isn\u{2019}t shown";
        self.helps.push((range, help.into()));
    }

    fn emoji(&mut self, name: &str) {
        let size = if self.paint.jumbo {
            JUMBO
        } else {
            EMOJI * self.paint.style.size / theme::BODY.size
        };
        let help = format!(":{name}:");
        if self.s.store().prefs.plain_emoji {
            self.push(&help);
            return;
        }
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
                let mut rest = text.as_str();
                if self.s.store().prefs.color_samples {
                    while let Some((end, color)) = color_code(rest) {
                        self.words(&rest[..end], *style);
                        self.sample(color);
                        rest = &rest[end..];
                    }
                }
                self.words(rest, *style);
            }
            Inline::Link { url, label, style } => {
                let short = match label {
                    None if self.s.store().prefs.short_links => links::shorten(url),
                    _ => None,
                };
                let shown = label.as_ref().or(short.as_ref()).unwrap_or(url);
                let range = self.push(shown);
                let span = self
                    .styled(&range, *style)
                    .unwrap_or_else(|| Span::new(range.start, range.end));
                let span = span.color(theme::link());
                self.spans.push(if self.s.store().prefs.underline_links {
                    span.underline(theme::link())
                } else {
                    span
                });
                let id = links::id(url, label.as_deref());
                let mut link = Link::new(range, id)
                    .href(url.clone())
                    .hover(LinkPaint::new().underline(theme::link()));
                if shown != url {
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
                let label = channel_label(self.s, id, name.as_deref());
                if self.s.store().channel(id).is_none() {
                    return self.missing_channel(&label);
                }
                let label = format!("#{label}");
                self.mention(&label, format!("c:{id}"), *style, false);
            }
            Inline::Usergroup { id, handle } => {
                let label = group_label(handle.as_deref());
                self.mention(&label, format!("g:{id}"), Style::default(), false);
            }
            Inline::Token { id, .. } => {
                let label = crate::builder::label(self.s, id);
                self.mention(&label, String::new(), Style::default(), false);
            }
            Inline::Broadcast(kind) => {
                let label = format!("@{}", kind.name());
                self.mention(&label, String::new(), Style::BOLD, true);
            }
            Inline::Emoji(name) => self.emoji(name),
            Inline::Date {
                secs,
                format,
                fallback,
            } => {
                let hours_24 = self.s.store().prefs.hours_24;
                let shown = when::format(*secs, format, hours_24);
                let range = self.push(if shown.is_empty() { fallback } else { &shown });
                self.helps.push((range, when::full(*secs, hours_24)));
            }
        }
    }
}

/// Draws the text of a preview, with the workspace's own emoji as pictures.
pub fn line(s: &State, words: &str, style: TextStyle, color: Color) -> El {
    let paint = Paint {
        style,
        color,
        jumbo: false,
        ..Paint::default()
    };
    let mut run = Run::new(s, paint);
    let mut rest = words;
    while let Some(start) = rest.find(':') {
        let (before, after) = rest.split_at(start + 1);
        let name = after.split_once(':').map(|(name, _)| name);
        match name.filter(|name| s.store().custom_emoji(name).is_some()) {
            Some(name) => {
                run.push(&before[..start]);
                run.emoji(name);
                rest = &after[name.len() + 1..];
            }
            None => {
                run.push(before);
                rest = after;
            }
        }
    }
    run.push(rest);
    let mut out = rich(run.text, run.spans).font(style).color(color);
    for (range, image) in run.images {
        out = out.inline_image(range, image);
    }
    out
}

/// Draws all of a message as 2 lines at most, after some words of the app. Nothing in it reacts.
pub fn preview(s: &State, lead: &str, content: &Body, paint: Paint) -> El {
    let mut items = vec![Inline::Text(lead.to_owned(), Style::default())];
    for block in content {
        match block {
            Block::Text(own) | Block::Quote(own) => items.extend(own.iter().cloned()),
            other => {
                let words = plain(s, &vec![other.clone()]).replace('\n', " ");
                items.push(Inline::Text(words, Style::default()));
            }
        }
        items.push(Inline::Text(" ".into(), Style::default()));
    }
    items.pop();
    run(s, &items, paint).max_lines(2).inert()
}

/// Draws one paragraph.
pub fn run(s: &State, items: &[Inline], paint: Paint) -> El {
    let mut run = Run::new(s, paint);
    for item in items {
        run.item(item);
    }
    if paint.found {
        let marks = search::matches(s.search.query(), &run.text);
        let mark = SpanBox::new().bg(theme::mention_wash()).radius(2.0);
        run.boxes
            .extend(marks.into_iter().map(|range| (range, mark)));
    }
    let mut uncopied = None;
    if paint.edited {
        let range = run.push(" (edited)");
        run.spans.push(
            Span::new(range.start, range.end)
                .size(theme::LABEL.size)
                .color(theme::edited()),
        );
        uncopied = Some(range);
    }
    let mut style = paint.style;
    if paint.jumbo && !run.text.is_empty() {
        style.line_height = JUMBO;
    }
    let has_url = run.links.iter().any(|link| link.href.is_some());
    let has_links = !run.links.is_empty();
    let backwards = rune::Direction::of(&run.text) == Some(rune::Direction::Rtl);
    let mut out = rich(run.text, run.spans)
        .font(style)
        .color(paint.color)
        .w_full()
        .wrap_anywhere()
        .line_height_mode(LineHeightMode::Absolute)
        .selectable(true);
    if !run.strikes.is_empty() {
        out = out.strikes(run.strikes);
    }
    for link in run.links {
        out = out.link(link);
    }
    for range in run.locked {
        let grey = PillStyle::new().bg(theme::raised()).fg(theme::muted());
        let grey = grey.icon(&LOCK).radius(2.0).pad_x(2.0).margin_x(0.0);
        out = out.pill(range, grey);
    }
    for (range, image) in run.images {
        out = out.inline_image(range, image);
    }
    if !run.boxes.is_empty() {
        out = out.span_boxes(run.boxes);
    }
    for (range, help) in run.helps {
        out = out.text_help(range, help);
    }
    if let Some(range) = uncopied {
        out = out.uncopied(range);
    }
    if has_links {
        let on = match paint.host {
            Some(Host::Message(channel, message)) => Some((channel.clone(), message.ts)),
            _ => None,
        };
        out = out
            .on_link(move |s: &mut State, id, tx| {
                if !workflows::open_link(s, id, on.clone(), tx) {
                    follow(s, id, tx);
                }
            })
            .on_link_hover(profile::hover_link);
        // Rune's own menu for addresses opens or copies them.
        if !has_url {
            out = out.on_link_secondary(|s: &mut State, id, at, tx| link_menu(s, id, at, tx));
        }
    }
    // Slack keeps such text at the left, though its words run from the right.
    if backwards {
        out.w_fit().max_w_full().self_start()
    } else {
        out
    }
}

/// Goes where a link or mention points.
pub fn follow(s: &mut State, id: &str, tx: &mut Tx) {
    let Some(id) = links::check(s, id, tx) else {
        return;
    };
    match id.split_at_checked(2) {
        Some(("u:", user)) => s.open_profile(&Id::new(user), tx),
        Some(("c:", channel)) => s.open_channel(&Id::new(channel), tx),
        Some(("g:", group)) => profile::group::open(s, &Id::new(group), tx),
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
        let url = store.custom_emoji(name)?;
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
        let name = emoji::split_tone(name).0;
        emoji::unicode(store.custom_emoji(name)?.strip_prefix("alias:")?)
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
    fn colors_in_text() {
        let end = |text| color_code(text).map(|(end, _)| end);
        assert_eq!(end("use #e01e5a here"), Some(11));
        assert_eq!(end("#1234567 (#36C5F0)"), Some(17));
        for none in ["#general", "a#e01e5a", "#e01e5", "#e01e5az", "é#ééé"] {
            assert_eq!(end(none), None, "{none}");
        }
    }

    #[test]
    fn list_markers() {
        assert_eq!([1, 26, 27, 52, 703].map(letters).join(" "), "a z aa az aaa");
        assert_eq!(
            [1, 4, 9, 14, 40, 1994].map(roman).join(" "),
            "i iv ix xiv xl mcmxciv"
        );
    }
}
