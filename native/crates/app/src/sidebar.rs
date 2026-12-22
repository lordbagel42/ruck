//! The workspace's name and the list of conversations.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use rune::{Cursor, Cx, El, GrowthSpec, PointerPress, ScrollSpec, Tx, col, el, memo, row, text};
use taut_slack::Id;
use taut_slack::model::{Channel, ChannelKind};
use taut_slack::store::SidebarSection;

use crate::icons::Icon;
use crate::messages::body;
use crate::overlay::Overlay;
use crate::state::{Page, State, Tab};
use crate::{chrome, directory, menus, switcher, theme, ui};

const MIN_WIDTH: f32 = 180.0;
const ROW: f32 = 28.0;
const SECTION: f32 = 40.0;
/// A window narrower than this shows the sidebar over the page, and only when asked.
const NARROW: f32 = 760.0;
/// The side pane needs room too.
const NARROW_WITH_PANE: f32 = 1020.0;

#[derive(Default)]
pub struct Ui {
    /// The sidebar lies over the page. Only in a narrow window.
    pub drawer: bool,
    narrow: Cell<bool>,
    window: Cell<f32>,
    cache: RefCell<Cache>,
    visible: Range<usize>,
}

/// Sorting thousands of conversations takes long, so it happens once per change.
#[derive(Default)]
struct Cache {
    order: u64,
    sections: Rc<[SidebarSection]>,
    seen: Option<(u64, Page, usize)>,
    list: Rc<List>,
    waiting: Waiting,
}

/// What waits for the user, for the marks on the rail.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Waiting {
    pub channels: bool,
    /// Unread direct messages.
    pub direct: u32,
}

#[derive(Default)]
struct List {
    rows: Vec<Row>,
    version: u64,
    /// Indexes of the rows that wait for the user.
    unread: Vec<usize>,
}

enum Row {
    Threads,
    /// Its index in the sections.
    Section(usize),
    Channel(Id),
    AddChannel,
    AddPerson,
}

impl Row {
    fn key(&self, sections: &[SidebarSection]) -> String {
        match self {
            Self::Threads => "threads".into(),
            Self::Section(at) => format!("section-{}", sections[*at].id),
            Self::Channel(id) => format!("channel-{id}"),
            Self::AddChannel => "add-channel".into(),
            Self::AddPerson => "add-person".into(),
        }
    }
}

fn list(s: &State) -> (Rc<List>, Rc<[SidebarSection]>) {
    let store = s.store();
    let mut cache = s.sidebar.cache.borrow_mut();
    if cache.order != store.order_version {
        cache.order = store.order_version;
        cache.sections = store.sidebar().into();
        cache.seen = None;
    }
    let seen = (
        store.sidebar_version,
        s.page.clone(),
        s.prefs.collapsed.len(),
    );
    if cache.seen.as_ref() != Some(&seen) {
        cache.seen = Some(seen);
        let mut rows = vec![Row::Threads];
        let mut unread = Vec::new();
        for (at, section) in cache.sections.iter().enumerate() {
            rows.push(Row::Section(at));
            let closed = s.prefs.collapsed.contains(&section.id);
            for id in &section.channels {
                let waits = store.channel(id).is_some_and(|c| store.is_unread(c));
                let open = matches!(&s.page, Page::Channel(open) if open == id);
                // A closed section still shows what needs the user.
                if closed && !waits && !open {
                    continue;
                }
                if waits && !open {
                    unread.push(rows.len());
                }
                rows.push(Row::Channel(id.clone()));
            }
            match section.kind.as_str() {
                "channels" if !closed => rows.push(Row::AddChannel),
                "direct_messages" if !closed => rows.push(Row::AddPerson),
                _ => {}
            }
        }
        let mut waiting = Waiting {
            channels: store.threads_unread,
            direct: 0,
        };
        for channel in store.channels().filter(|c| store.is_unread(c)) {
            if channel.is_dm() {
                waiting.direct += channel.mentions.max(1);
            } else {
                waiting.channels = true;
            }
        }
        cache.waiting = waiting;
        let version = cache.list.version + 1;
        cache.list = Rc::new(List {
            rows,
            version,
            unread,
        });
    }
    (cache.list.clone(), cache.sections.clone())
}

/// The conversations in the order of the sidebar, for the arrow keys.
pub fn order(s: &State) -> Vec<Id> {
    let rows = &list(s).0.rows;
    let channels = rows.iter().filter_map(|row| match row {
        Row::Channel(id) => Some(id.clone()),
        _ => None,
    });
    channels.collect()
}

/// Every conversation with something unread.
pub fn unread(s: &State) -> Vec<Id> {
    let store = s.store();
    let unread = store.channels().filter(|channel| store.is_unread(channel));
    unread.map(|channel| channel.id.clone()).collect()
}

pub fn waiting(s: &State) -> Waiting {
    list(s);
    s.sidebar.cache.borrow().waiting
}

/// Scrolls to the open conversation.
pub fn reveal(s: &State, tx: &mut Tx) {
    if let Page::Channel(channel) = &s.page {
        tx.scroll_into_view_in("sidebar", format!("channel-{channel}"));
    }
}

pub fn toggle(s: &mut State) {
    if s.sidebar.narrow.get() {
        s.sidebar.drawer = !s.sidebar.drawer;
    } else {
        s.prefs.sidebar_hidden = !s.prefs.sidebar_hidden;
    }
}

/// Whether the sidebar has its own place beside the page.
pub fn is_docked(s: &State) -> bool {
    !s.sidebar.narrow.get() && !s.prefs.sidebar_hidden
}

/// Whether the window has too little room for the sidebar or for two panes side by side.
pub fn is_narrow(s: &State) -> bool {
    s.sidebar.narrow.get()
}

/// Decides where the sidebar goes. Call this before the views, because it measures the window.
pub fn measure(s: &State, cx: &Cx<State>) {
    let limit = if s.pane.is_some() {
        NARROW_WITH_PANE
    } else {
        NARROW
    };
    s.sidebar.narrow.set(cx.window_width() < limit);
    s.sidebar.window.set(cx.window_width());
}

fn width(s: &State) -> f32 {
    let most = (s.sidebar.window.get() * 0.4).max(MIN_WIDTH);
    s.prefs.sidebar_width.clamp(MIN_WIDTH, most)
}

/// The sidebar beside the page.
pub fn docked(s: &State) -> Option<El> {
    is_docked(s).then(|| {
        let edge = chrome::edge(
            "sidebar-edge",
            "Sidebar width",
            1.0,
            |s| s.prefs.sidebar_width,
            |s, width| s.prefs.sidebar_width = width.clamp(MIN_WIDTH, 600.0).round(),
        );
        el().h_full().w(width(s)).child(view(s)).child(edge.pin(
            None,
            Some(0.0),
            Some(-4.0),
            Some(0.0),
        ))
    })
}

/// The sidebar over the page, in a narrow window.
pub fn drawer(s: &State) -> Option<El> {
    let open = s.sidebar.drawer && s.sidebar.narrow.get();
    open.then(|| {
        el().key("drawer")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .fill(theme::scrim())
            .child(
                el().key("drawer-panel")
                    .h_full()
                    .w(280.0)
                    .fill(s.prefs.chrome().sidebar)
                    .shadow(0.0, 40.0, theme::shadow())
                    .modal(true, |s: &mut State| s.sidebar.drawer = false)
                    .child(view(s)),
            )
    })
}

fn view(s: &State) -> El {
    let panel = col()
        .key("sidebar")
        .role("navigation")
        .label("Sidebar")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(s.prefs.chrome().sidebar)
        .border_sides([0.0, 1.0, 0.0, 0.0], theme::CHROME_EDGE);
    match s.tab {
        Tab::Home => panel.child(top(s)).child(conversations(s)),
        Tab::Dms => panel.child(crate::dms::view(s)),
    }
}

/// A round-cornered button on the sidebar.
pub fn tool(key: &'static str, label: &str, icon: Icon) -> El {
    ui::icon_button(key, label, icon)
        .size(30.0, 30.0)
        .hover_fill(theme::CHROME_HOVER)
        .press_fill(theme::white(0.2))
}

fn top(s: &State) -> El {
    let name = s.store().team.name.clone();
    let name = if name.is_empty() {
        "Taut".to_owned()
    } else {
        name
    };
    let open = matches!(s.overlay, Some(Overlay::Workspace));
    row()
        .w_full()
        .h(49.0)
        .pl(8.0)
        .pr(12.0)
        .gap(4.0)
        .center_y()
        .child(
            row()
                .key("workspace")
                .role("button")
                .label(format!("{name}, workspace menu"))
                .expanded(open)
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .shrink()
                .h(32.0)
                .px(8.0)
                .gap(4.0)
                .center_y()
                .radius(6.0)
                .hover_fill(theme::CHROME_HOVER)
                .on_press(|s: &mut State| s.overlay = Some(Overlay::Workspace))
                .child(
                    text(name)
                        .font(theme::TITLE)
                        .color(theme::ON_CHROME)
                        .shrink()
                        .truncate(),
                )
                .child(Icon::Down.el(16.0, theme::ON_CHROME)),
        )
        .child(rune::spacer())
        .child(
            tool("new-message", "New message", Icon::Compose)
                .help_keys([crate::keys::name("N")])
                .on_press(switcher::open_people),
        )
}

fn conversations(s: &State) -> El {
    let (list, sections) = list(s);
    let loading = !s.store().booted && sections.iter().all(|section| section.channels.is_empty());
    if loading {
        return skeleton();
    }
    let above = list
        .unread
        .iter()
        .copied()
        .rfind(|at| *at < s.sidebar.visible.start);
    let below = list
        .unread
        .iter()
        .copied()
        .find(|at| *at >= s.sidebar.visible.end);
    let jump = |key: &'static str, label: &str, at: usize| {
        let target = list.rows[at].key(&sections);
        row()
            .key(key)
            .role("button")
            .label(label)
            .cursor(Cursor::Pointer)
            .h(26.0)
            .px(12.0)
            .radius(13.0)
            .center()
            .fill(s.prefs.chrome().selected)
            .hover_brightness(1.15)
            .shadow(2.0, 8.0, theme::shadow())
            .on_press(move |_: &mut State, tx: &mut Tx| tx.scroll_center(target.clone()))
            .child(text(label).font(theme::SMALL_BOLD).color(theme::text()))
    };
    let count = list.rows.len();
    let version = list.version;
    let (keys, rows, heights) = (list.clone(), list.clone(), list.clone());
    let (key_sections, row_sections) = (sections.clone(), sections.clone());
    let unread = list.clone();
    let scroller = col()
        .key("channels-viewport")
        .w_full()
        .h_full()
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_margin(ROW)
        .child(
            col()
                .key("channels")
                .role("list")
                .w_full()
                .growth(GrowthSpec::default())
                .virtual_rows(
                    count,
                    ROW,
                    move |_: &State, at| keys.rows[at].key(&key_sections).into(),
                    move |s: &State, at| draw(s, &rows.rows[at], &row_sections),
                )
                .virtual_row_heights(move |_: &State, at| match heights.rows[at] {
                    Row::Section(_) => SECTION,
                    _ => ROW,
                })
                .virtual_rows_version(version)
                .virtual_row_heights_version(version)
                .on_visible_rows(move |s: &mut State, now: Range<usize>| {
                    let sides = |range: &Range<usize>| {
                        let above = unread.unread.iter().rfind(|at| **at < range.start);
                        let below = unread.unread.iter().find(|at| **at >= range.end);
                        (above.copied(), below.copied())
                    };
                    let changed = sides(&s.sidebar.visible) != sides(&now);
                    s.sidebar.visible = now;
                    changed
                }),
        );
    let pill = |top: Option<f32>, bottom: Option<f32>, child: El| {
        row()
            .pin(Some(0.0), top, Some(0.0), bottom)
            .justify_center()
            .child(child)
    };
    el().w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(scroller)
        .children(above.map(|at| pill(Some(6.0), None, jump("unread-above", "↑ More unreads", at))))
        .children(
            below.map(|at| pill(None, Some(10.0), jump("unread-below", "↓ More unreads", at))),
        )
}

/// Grey bars while nothing is known yet.
fn skeleton() -> El {
    let widths = [0.5, 0.42, 0.62, 0.36, 0.55, 0.48, 0.66, 0.4, 0.52];
    col()
        .key("loading")
        .role("status")
        .label("Loading conversations")
        .w_full()
        .grow(1.0)
        .px(18.0)
        .py(10.0)
        .gap(16.0)
        .children(widths.map(|width| {
            el().w_frac(width)
                .h(12.0)
                .radius(6.0)
                .fill(theme::CHROME_HOVER)
        }))
}

fn draw(s: &State, row: &Row, sections: &[SidebarSection]) -> El {
    match row {
        Row::Threads => {
            let (unread, mentions) = {
                let store = s.store();
                (store.threads_unread, store.thread_mentions)
            };
            let selected = s.page == Page::Threads;
            entry(s, "threads", "Threads", Icon::Thread, selected, unread)
                .children((mentions > 0).then(|| ui::badge(s, mentions)))
                .on_press(|s: &mut State, tx: &mut Tx| s.open_threads(tx))
        }
        Row::AddChannel => adder(s, "add-channel", "Add channels")
            .on_press(|s: &mut State, tx: &mut Tx| directory::open(s, tx)),
        Row::AddPerson => {
            adder(s, "add-person", "Start a new message").on_press(switcher::open_people)
        }
        Row::Section(at) => section(s, &sections[*at]),
        Row::Channel(id) => channel(s, id),
    }
}

fn shell(s: &State, selected: bool) -> El {
    let row = row()
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .h(ROW)
        .mx(8.0)
        .pr(8.0)
        .gap(8.0)
        .center_y()
        .radius(6.0);
    if selected {
        row.fill(s.prefs.chrome().selected)
    } else {
        row.hover_fill(theme::CHROME_HOVER)
    }
}

fn ink(s: &State, selected: bool, unread: bool) -> (rune::TextStyle, rune::Color) {
    let font = if unread { theme::NAME } else { theme::BODY };
    let color = match (selected, unread) {
        (true, _) => s.prefs.chrome().on_selected,
        (_, true) => theme::ON_CHROME,
        _ => s.prefs.chrome().text,
    };
    (font, color)
}

fn entry(
    s: &State,
    key: &'static str,
    label: &'static str,
    icon: Icon,
    selected: bool,
    unread: bool,
) -> El {
    let (font, color) = ink(s, selected, unread);
    shell(s, selected)
        .key(key)
        .role("link")
        .label(label)
        .pl(8.0)
        .child(el().size(20.0, 20.0).center().child(icon.el(18.0, color)))
        .child(
            text(label)
                .font(font)
                .color(color)
                .grow(1.0)
                .shrink()
                .truncate(),
        )
}

/// The last line of a section, such as "Add channels".
fn adder(s: &State, key: &'static str, label: &'static str) -> El {
    shell(s, false)
        .key(key)
        .role("button")
        .label(label)
        .pl(24.0)
        .child(
            el().size(20.0, 20.0)
                .radius(4.0)
                .center()
                .fill(theme::white(0.1))
                .child(Icon::Plus.el(14.0, s.prefs.chrome().text)),
        )
        .child(
            text(label)
                .font(theme::BODY)
                .color(s.prefs.chrome().text)
                .shrink()
                .truncate(),
        )
}

fn section(s: &State, section: &SidebarSection) -> El {
    let closed = s.prefs.collapsed.contains(&section.id);
    let id = section.id.clone();
    let emoji = (!section.emoji.is_empty()).then(|| body::emoji(s, &section.emoji, 16.0));
    let chevron = if closed {
        Icon::CaretRight
    } else {
        Icon::CaretDown
    };
    let add = match section.kind.as_str() {
        "channels" => Some(
            tool("section-add", "Add channels", Icon::Plus)
                .on_press(|s: &mut State, tx: &mut Tx| directory::open(s, tx)),
        ),
        "direct_messages" => {
            Some(tool("section-add", "New message", Icon::Plus).on_press(switcher::open_people))
        }
        _ => None,
    };
    col()
        .key(format!("section-{}", section.id))
        .w_full()
        .h(SECTION)
        .justify_end()
        .child(
            row()
                .key("section-button")
                .role("button")
                .label(section.name.clone())
                .expanded(!closed)
                .hover_group()
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .h(ROW)
                .mx(8.0)
                .pl(8.0)
                .pr(4.0)
                .gap(8.0)
                .center_y()
                .radius(6.0)
                .on_press(move |s: &mut State| {
                    if !s.prefs.collapsed.remove(&id) {
                        s.prefs.collapsed.insert(id.clone());
                    }
                })
                .child(
                    el().size(20.0, 20.0)
                        .center()
                        .radius(4.0)
                        .group_fill(theme::CHROME_HOVER)
                        .child(chevron.el(16.0, s.prefs.chrome().text)),
                )
                .children(emoji)
                .child(
                    text(section.name.clone())
                        .font(theme::BODY)
                        .color(s.prefs.chrome().text)
                        .grow(1.0)
                        .shrink()
                        .truncate(),
                )
                .children(add.map(|add| add.size(24.0, 24.0).group_opacity(0.0, 1.0))),
        )
}

/// The mark before a conversation's name.
pub fn channel_mark(s: &State, channel: &Channel, color: rune::Color) -> El {
    let slot = el().size(20.0, 20.0).center();
    match (channel.kind, &channel.user) {
        (ChannelKind::Im, Some(user)) => slot.child(ui::avatar_with_presence(s, user, 20.0)),
        (ChannelKind::Mpim, _) => {
            let others = channel.people.len().saturating_sub(1);
            slot.child(
                el().size(18.0, 18.0)
                    .radius(4.0)
                    .fill(theme::white(0.25))
                    .center()
                    .child(
                        text(others.to_string())
                            .font(theme::SMALL_BOLD)
                            .color(theme::text()),
                    ),
            )
        }
        (ChannelKind::Private, _) => slot.child(Icon::Lock.el(15.0, color)),
        _ => slot.child(Icon::Hash.el(15.0, color)),
    }
}

fn channel(s: &State, id: &Id) -> El {
    let Some(channel) = s.store().channel(id).cloned() else {
        return el().h(ROW);
    };
    let selected = matches!(&s.page, Page::Channel(open) if open == id);
    let (unread, muted, active) = {
        let store = s.store();
        let user = channel.user.as_ref();
        (
            store.is_unread(&channel) && !selected,
            store.is_muted(id),
            user.is_some_and(|user| store.is_active(user)),
        )
    };
    let facts = (
        (s.look(), s.store().order_version),
        (selected, unread, muted, active, s.prefs.chrome().name),
        channel.mentions,
    );
    memo(format!("channel-{id}"), facts, || {
        let name = s.channel_name(id).to_string();
        let (font, color) = ink(s, selected, unread);
        let status = channel.user.as_ref().and_then(|user| {
            let emoji = s.store().user(user)?.status_emoji.clone();
            (!emoji.is_empty()).then(|| body::emoji(s, &emoji, 14.0))
        });
        let tags = s.plugins.channel_tags(&channel);
        let spoken = match (unread, channel.mentions) {
            (_, 1..) => format!("{name}, {} mentions", channel.mentions),
            (true, _) => format!("{name}, unread"),
            _ => name.clone(),
        };
        let (open, menu) = (id.clone(), id.clone());
        let row = shell(s, selected)
            .pl(24.0)
            .role("link")
            .label(spoken)
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_channel(&open, tx))
            .on_secondary_press(move |s: &mut State, at: PointerPress, tx: &mut Tx| {
                menus::open(s, menus::Target::Channel(menu.clone()), [at.x, at.y], tx);
            })
            .child(channel_mark(s, &channel, color))
            .child(
                row()
                    .grow(1.0)
                    .shrink()
                    .gap(6.0)
                    .center_y()
                    .child(text(name).font(font).color(color).shrink().truncate())
                    .children(status)
                    .children(tags.iter().map(ui::tag)),
            )
            .children((channel.mentions > 0 && !selected).then(|| ui::badge(s, channel.mentions)));
        if muted && !selected {
            row.opacity(0.5)
        } else {
            row
        }
    })
}
