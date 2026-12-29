//! Draws the content of a message. Search results, previews and profiles use it too.

use std::borrow::Cow;
use std::ops::Range;

use ruck_plugins::rules::clean_link;
use ruck_slack::body::{self, Block, Body, Inline, Style};
use ruck_slack::model::ChannelKind;
use ruck_slack::{Id, Ts, emoji};
use rune::{
    Color, El, GridTrack, InlineImage, LineHeightMode, Link, LinkPaint, PillStyle, PointerPress,
    PopupItem, PopupMenu, Span, SpanBox, SurfaceFit, TextStyle, Tx, col, el, rich, row, text,
};

use super::{apps, files, find, look, when};
use crate::blocks::{self, Host};
use crate::icons::Icon;
use crate::menus::Item;
use crate::state::State;
use crate::{cards, documents, images, keys, links, menus, profile, search, theme, ui, workflows};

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
    /// Marks these words, which the user looks for in a thread.
    pub find: Option<(&'a str, Color)>,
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
            find: None,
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
        Inline::Usergroup { id, handle } => group_label(s, id, handle.as_deref()),
        Inline::Token { id, .. } => crate::builder::label(s, id),
        Inline::Canvas(id, _) => documents::name(s, id).to_owned(),
        Inline::Message {
            channel, ts, url, ..
        } => match message_label(s, channel, *ts) {
            Some(label) => label.words(s, channel),
            None => url.clone(),
        },
        _ => String::new(),
    }
}

const LOCK: rune::Icon = rune::Icon {
    name: "lock",
    view: 20.0,
    body: r#"<path fill="none" stroke="currentColor" stroke-width="1.4" d="M4.800 8.800h10.400a.8.8 0 0 1 .8.8v6.600a.8.8 0 0 1-.8.8H4.800a.8.8 0 0 1-.8-.8V9.600a.8.8 0 0 1 .8-.8zM6.800 8.800V6.200a3.200 3.200 0 0 1 6.400 0v2.600"/>"#,
};

const LOCKED: rune::Icon = rune::Icon {
    name: "lock-filled",
    view: 20.0,
    body: r#"<path fill="none" stroke="currentColor" stroke-width="1.6" d="M6.600 9V6.200a3.400 3.400 0 0 1 6.800 0V9"/><path fill="currentColor" d="M5 8.200h10A1.500 1.500 0 0 1 16.500 9.700v6.300A1.500 1.500 0 0 1 15 17.500H5A1.500 1.500 0 0 1 3.500 16V9.700A1.500 1.500 0 0 1 5 8.200z"/>"#,
};

pub const MESSAGE: rune::Icon = rune::Icon {
    name: "message",
    view: 20.0,
    body: r#"<path fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round" d="M10 17.200a7.200 7.200 0 1 1 7.200-7.200c0 1.600-.400 2.900-1.200 4.100l1 3-3-.900c-1.200.600-2.500 1-4 1z"/>"#,
};

const CANVAS: rune::Icon = rune::Icon {
    name: "canvas",
    view: 20.0,
    body: r#"<path fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" d="M5 2.700h10a2.300 2.300 0 0 1 2.300 2.300v7.300l-5 5H5A2.300 2.300 0 0 1 2.700 15V5A2.300 2.300 0 0 1 5 2.700zM12.300 17v-3.200a1.500 1.500 0 0 1 1.500-1.500h3.200M6 6.800h8M6 10h5"/>"#,
};

/// What a link to a message says.
enum MessageLabel {
    /// Slack does not show the message to the user.
    Hidden,
    /// In a direct message, only who wrote it.
    By(String),
    /// Who wrote it, `in` or `with`, and whether the channel is private.
    At(String, &'static str, bool),
}

impl MessageLabel {
    fn words(self, s: &State, channel: &Id) -> String {
        match self {
            Self::Hidden => "Private message".into(),
            Self::By(author) => author,
            Self::At(author, link, _) => {
                let name = s.channel_name(channel);
                let known = s.store().channel(channel).map(|channel| channel.kind);
                let mark = match known {
                    Some(ChannelKind::Public) => "#",
                    _ => "",
                };
                format!("{author} {link} {mark}{name}")
            }
        }
    }
}

/// The label of a link to a message, once the message is loaded.
fn message_label(s: &State, channel: &Id, ts: Ts) -> Option<MessageLabel> {
    let Some(message) = s.store().linked(channel, ts)? else {
        return Some(MessageLabel::Hidden);
    };
    let author = match ui::author(s, &message) {
        name if name.is_empty() => "Unknown author".into(),
        name => name,
    };
    let store = s.store();
    let mine = message.user.as_ref() == Some(&store.me);
    let kind = store.channel(channel).map(|channel| channel.kind);
    Some(match kind {
        Some(ChannelKind::Im) if !mine => MessageLabel::By(author),
        Some(ChannelKind::Im | ChannelKind::Mpim) => MessageLabel::At(author, "with", false),
        _ => MessageLabel::At(author, "in", kind == Some(ChannelKind::Private)),
    })
}

fn channel_label(s: &State, id: &Id, name: Option<&str>) -> String {
    match name {
        Some(name) if s.store().channel(id).is_none() => name.to_owned(),
        _ => s.channel_name(id).to_string(),
    }
}

/// Slack's messages often have only the ID of a group.
fn group_label(s: &State, id: &Id, handle: Option<&str>) -> String {
    let store = s.store();
    let known = store.usergroup(id).map(|group| group.handle.as_str());
    let handle = known.or(handle).unwrap_or("group");
    format!("@{}", handle.trim_start_matches('@'))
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
            | Block::Heading { items, .. }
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
    // An app's window has its own distances.
    let view = matches!(paint.host, Some(Host::View(_)));
    for (at, block) in content.iter().enumerate() {
        let mark = paint.edited && at == last;
        let (above, below) = match (view, at) {
            (true, _) => (4.0, 8.0),
            (false, 0) => (0.0, 4.0),
            (false, _) => (8.0, 4.0),
        };
        match block {
            Block::Text(items) => {
                marked |= mark;
                let paint = Paint {
                    edited: mark,
                    jumbo,
                    ..paint
                };
                let text = run(s, items, paint);
                out.push(if app { text.mt(above).mb(below) } else { text });
            }
            Block::Header(title, level) => {
                let paint = Paint {
                    style: match level {
                        1 => theme::HEADER,
                        2 => theme::HEADER_MEDIUM,
                        _ => theme::NAME,
                    },
                    ..inner(paint)
                };
                out.push(
                    run(s, &body::with_emoji(title), paint)
                        .mt(if view || at == 0 { 4.0 } else { 15.0 })
                        .mb(below),
                );
            }
            Block::Heading { level, items } => {
                marked |= mark;
                let style = match level {
                    1 => theme::HEADER,
                    2 => theme::NAME,
                    _ => theme::BODY_BOLD,
                };
                let paint = Paint {
                    style,
                    edited: mark,
                    ..inner(paint)
                };
                let above = if at == 0 { 0.0 } else { style.size };
                out.push(run(s, items, paint).mt(above).mb(4.0));
            }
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
                    find: paint.find,
                    host: None,
                };
                let high = if icons.is_empty() { 22.5 } else { 25.5 };
                let mut line = row().w_full().gap(4.0).min_h(high).my(4.0);
                for icon in icons {
                    line = line.child(
                        files::square(s, &icon.url, 20.0, 2.0)
                            .role("img")
                            .help(icon.alt.clone()),
                    );
                }
                let text = run(s, text, small).grow(1.0).shrink();
                out.push(line.child(text.pt(4.0).pb(2.5)));
            }
            Block::Fields(fields) => {
                let mut grid = col().w_full().max_w(600.0).gap(8.0).mt(above).mb(below);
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
                    .mt(above)
                    .mb(below)
                    .child(run(s, text, inner(paint)).grow(1.0).shrink())
                    .child(
                        files::square(s, &picture.url, 88.0, 8.0)
                            .role("img")
                            .label(picture.alt.clone()),
                    ),
            ),
            Block::Controls(controls) => out.push(
                row()
                    .w_full()
                    .flex_wrap()
                    .gap(8.0)
                    .mt(if view { 4.0 } else { 8.0 })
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
            Block::Aside { text, control } => {
                out.push(apps::aside(s, text, control, paint).mt(above))
            }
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
        Inline::Emoji(_) | Inline::EmojiPicture { .. } => {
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
    pills: Vec<(Range<usize>, PillStyle)>,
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
            pills: Vec::new(),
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

    /// A link to a message, as who wrote it and where.
    fn message(&mut self, channel: &Id, ts: Ts, root: Option<Ts>, url: &str, style: Style) {
        let label = message_label(self.s, channel, ts);
        let active = matches!(label, Some(MessageLabel::By(_) | MessageLabel::At(..)));
        let (color, bg) = match active {
            true => (theme::link(), theme::link_wash()),
            false => (theme::body(), theme::surface()),
        };
        let chip = PillStyle::new().bg(bg).fg(color);
        let chip = chip.radius(2.0).pad_x(2.0).margin_x(0.0);
        let hidden = label.is_some() && !active;
        let start = self.text.len();
        let split = match label {
            // Room for the words that are on their way.
            None => {
                self.push(&"\u{2003}".repeat(8));
                None
            }
            // The lock is in the middle, and a pill has its icon at the start. The room that both
            // have makes a whole space of the thin one.
            Some(MessageLabel::At(author, link, true)) => {
                let at = self.push(&format!("{author} {link}\u{200a}")).end;
                self.push(&self.s.channel_name(channel));
                Some(at)
            }
            Some(label) => {
                self.push(&label.words(self.s, channel));
                None
            }
        };
        let range = start..self.text.len();
        let span = self.styled(&range, style);
        self.spans.extend(span);
        self.pills
            .push((start..split.unwrap_or(range.end), chip.icon(&MESSAGE)));
        if let Some(at) = split {
            self.pills.push((at..range.end, chip.icon(&LOCKED)));
        }
        if hidden {
            self.helps.push((range.clone(), cards::NO_ACCESS.into()));
        }
        if !active {
            return;
        }
        let linked = self.s.store().linked(channel, ts).flatten();
        let root = root.or(linked.as_ref().and_then(|message| message.thread_ts));
        let mut id = format!("slack://channel?id={channel}&message={ts}");
        if let Some(root) = root {
            id.push_str(&format!("&thread_ts={root}"));
        }
        let mut link = Link::new(range, id).hover(LinkPaint::new().bg(theme::link_wash_hover()));
        if !url.is_empty() {
            link = link.href(url.to_owned());
        }
        self.links.push(link);
    }

    /// A link to a canvas, as its title.
    fn canvas(&mut self, id: &Id, style: Style) {
        let range = self.push(documents::name(self.s, id));
        let span = self.styled(&range, style);
        self.spans.extend(span);
        let chip = PillStyle::new().bg(theme::link_wash()).fg(theme::link());
        let chip = chip.icon(&CANVAS).radius(2.0).pad_x(2.0).margin_x(0.0);
        self.pills.push((range.clone(), chip));
        let hover = LinkPaint::new().bg(theme::link_wash_hover());
        self.links
            .push(Link::new(range, format!("f:{id}")).hover(hover));
    }

    /// Slack's grey label for a channel that the user cannot see.
    fn missing_channel(&mut self, label: &str) {
        let range = self.push(label);
        let grey = PillStyle::new().bg(theme::raised()).fg(theme::muted());
        let grey = grey.icon(&LOCK).radius(2.0).pad_x(2.0).margin_x(0.0);
        self.pills.push((range.clone(), grey));
        let help = "You don\u{2019}t have access to this channel (ex. it\u{2019}s private or in a workspace you\u{2019}re not a part of), so its name isn\u{2019}t shown";
        self.helps.push((range, help.into()));
    }

    fn emoji(&mut self, name: &str) {
        self.draw_emoji(name, None);
    }

    fn emoji_picture(&mut self, name: &str, url: &str) {
        self.draw_emoji(name, Some(url));
    }

    fn draw_emoji(&mut self, name: &str, picture: Option<&str>) {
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
        if picture.is_none()
            && let Some(glyph) = standard_emoji(self.s, name)
        {
            let range = self.push(&glyph);
            // The glyphs of an emoji font are wider than the font's size.
            self.spans
                .push(Span::new(range.start, range.end).size(size * 0.82));
            self.helps.push((range, help));
            return;
        }
        let image = match picture {
            Some(url) => self.s.pictures.emoji(url),
            None => custom_emoji(self.s, name).and_then(|url| self.s.pictures.emoji(&url)),
        };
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
                // The pointer opens a card with the address.
                let link = Link::new(range, id)
                    .href(url.clone())
                    .hover(LinkPaint::new().underline(theme::link()));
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
                let label = group_label(self.s, id, handle.as_deref());
                let me = self.s.store().in_group(id);
                self.mention(&label, format!("g:{id}"), Style::default(), me);
            }
            Inline::Token { id, .. } => {
                let label = crate::builder::label(self.s, id);
                self.mention(&label, String::new(), Style::default(), false);
            }
            Inline::Broadcast(kind) => {
                let label = format!("@{}", kind.name());
                self.mention(&label, String::new(), Style::BOLD, true);
            }
            Inline::Message {
                channel,
                ts,
                root,
                url,
                style,
            } => self.message(channel, *ts, *root, url, *style),
            Inline::Canvas(id, style) => self.canvas(id, *style),
            Inline::Emoji(name) => self.emoji(name),
            Inline::EmojiPicture { name, url } => self.emoji_picture(name, url),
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
            Block::Text(own) | Block::Quote(own) | Block::Heading { items: own, .. } => {
                items.extend(own.iter().cloned())
            }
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
    let mark = SpanBox::new().bg(theme::mention_wash()).radius(2.0);
    run.boxes.extend(
        keyword_matches(s.store().pref_text("global_keywords"), &run.text)
            .into_iter()
            .map(|range| (range, mark)),
    );
    if paint.found {
        let marks = search::matches(s.search.query(), &run.text);
        let mark = SpanBox::new().bg(theme::mention_wash()).radius(2.0);
        run.boxes
            .extend(marks.into_iter().map(|range| (range, mark)));
    }
    if let Some((words, color)) = paint.find {
        let mark = SpanBox::new().bg(color);
        let marks = find::places(words, &run.text);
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
    finish(run, uncopied)
}

/// Finds the user's notification keywords as whole words.
pub fn keyword_matches(keywords: &str, text: &str) -> Vec<Range<usize>> {
    let text = text.to_lowercase();
    let mut matches = Vec::new();
    for word in keywords
        .split(',')
        .map(str::trim)
        .filter(|word| !word.is_empty())
    {
        let word = word.to_lowercase();
        for (at, found) in text.match_indices(&word) {
            let before = text[..at].chars().next_back();
            let after = text[at + found.len()..].chars().next();
            let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
            if edge(before) && edge(after) {
                matches.push(at..at + found.len());
            }
        }
    }
    matches
}

/// A part of a line that Slack itself writes in a conversation.
pub enum Word<'a> {
    Text(String),
    /// The name of a person, which looks like the words around it.
    Person(&'a Id, String),
    /// Some people without their names, which a tooltip tells.
    Others(String, String),
    Items(&'a [Inline]),
}

/// Draws such a line, and the time after it.
pub fn notice(s: &State, words: &[Word], time: Option<i64>) -> El {
    let mut style = theme::LABEL;
    style.line_height = 19.5;
    let mut run = Run::new(
        s,
        Paint {
            style,
            color: theme::muted(),
            jumbo: false,
            ..Paint::default()
        },
    );
    for word in words {
        match word {
            Word::Text(words) => run.words(words, Style::default()),
            Word::Person(user, name) => {
                let range = run.push(name);
                let hover = LinkPaint::new().underline(theme::muted());
                run.links
                    .push(Link::new(range, format!("u:{user}")).hover(hover));
            }
            Word::Others(words, names) => {
                let range = run.push(words);
                run.helps.push((range, names.clone()));
            }
            Word::Items(items) => items.iter().for_each(|item| run.item(item)),
        }
    }
    let uncopied = time.map(|secs| {
        let hours_24 = s.store().prefs.hours_24;
        // Slack leaves 8 points. This space takes them at its size.
        let gap = run.push("\u{2003}");
        run.spans.push(Span::new(gap.start, gap.end).size(11.0));
        let range = run.push(&when::clock(secs, hours_24));
        run.spans.push(
            Span::new(range.start, range.end)
                .size(theme::SMALL.size)
                .color(theme::time()),
        );
        run.helps.push((range.clone(), when::full(secs, hours_24)));
        gap.start..range.end
    });
    finish(run, uncopied)
}

/// The element of a paragraph.
fn finish(run: Run, uncopied: Option<Range<usize>>) -> El {
    let paint = run.paint;
    let mut style = paint.style;
    if paint.jumbo && !run.text.is_empty() {
        style.line_height = JUMBO;
    }
    let addresses: Vec<_> = run
        .links
        .iter()
        .map(|link| (link.id.clone(), link.href.clone()))
        .collect();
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
    for (range, style) in run.pills {
        out = out.pill(range, style);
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
        // Rune's own menu for addresses yields to the menu of the message.
        out = out
            .on_link_secondary(move |s: &mut State, id, at, tx| {
                let of = addresses.iter().find(|(other, _)| *other == id);
                link_menu(
                    s,
                    id,
                    of.and_then(|(_, address)| address.as_deref()),
                    at,
                    tx,
                );
            })
            .on_link(move |s: &mut State, id, tx| {
                profile::close_card(s);
                if !workflows::open_link(s, id, on.clone(), tx) {
                    follow(s, id, tx);
                }
            })
            .on_link_hover(profile::hover_link);
    }
    // On a Mac, the menu of the message opens beside the words, and that of the system on them.
    // Slack keeps such text at the left, though its words run from the right.
    if backwards || keys::MAC {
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
        Some(("f:", canvas)) => documents::open_canvas(s, &Id::new(canvas), tx),
        _ => s.open_url(id, tx),
    }
}

/// The menu of a person, a channel, or the address of any other link. macOS shows its own for an
/// address, as it does in Slack.
pub fn link_menu(s: &mut State, id: &str, address: Option<&str>, at: PointerPress, tx: &mut Tx) {
    if let Some(address) = address {
        profile::close_card(s);
        let (label, what, text) = match address.strip_prefix("mailto:") {
            Some(email) => ("Copy email address", "the email address", email.to_owned()),
            None => ("Copy link", "the link", address.to_owned()),
        };
        let id = id.to_owned();
        if keys::MAC {
            let label = match what {
                "the link" => "Copy Link",
                _ => "Copy Email Address",
            };
            let menu = PopupMenu::new()
                .item(PopupItem::new("copy", label))
                .item(PopupItem::new("open", "Open Link"));
            return tx.popup_menu(
                menu,
                (at.x, at.y),
                move |s: &mut State, picked, tx| match picked {
                    Some("copy") => tx.copy(text),
                    Some("open") => follow(s, &id, tx),
                    _ => {}
                },
            );
        }
        let rows = vec![
            Item::plain(label, move |s, tx| menus::copy(s, text.clone(), what, tx)).into(),
            Item::plain("Open link", move |s, tx| follow(s, &id, tx)).into(),
        ];
        return menus::show(s, rows, [at.x, at.y], tx);
    }
    let target = match id.split_at_checked(2) {
        Some(("u:", user)) => menus::Target::User(Id::new(user)),
        Some(("c:", channel)) => menus::Target::Channel(Id::new(channel)),
        _ => return,
    };
    menus::open(s, target, [at.x, at.y], tx);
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
    let load = |url: String| match size {
        ..=images::EMOJI => s.pictures.emoji(&url),
        _ => s.pictures.get(&url),
    };
    match custom_emoji(s, name).and_then(load) {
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

    #[test]
    fn notification_keywords_match_whole_words_case_insensitively() {
        let found = keyword_matches(
            "intern,3D printer",
            "An INTERN uses a 3D printer, not interns.",
        );
        assert_eq!(
            found,
            vec![3..9, 17..27],
            "keywords should match words, not parts of words"
        );
    }
}
