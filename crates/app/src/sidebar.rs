//! The workspace's name and the list of conversations.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use ruck_slack::model::{Channel, ChannelKind};
use ruck_slack::store::{SidebarSection, Store};
use ruck_slack::{Id, Ts};
use rune::{
    Cursor, Cx, El, GrowthSpec, Key, KeyEvent, PointerPress, ScrollSpec, TextEdit, Tx, col, el,
    memo, row, text, text_input,
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::icons::Icon;
use crate::messages::body;
use crate::plugin_ui::{blur_of, blurred};
use crate::side_threads::{self, Line};
use crate::state::{Page, State, Tab};
use crate::ui::Look;
use crate::{chrome, directory, menus, theme, ui};

const MIN_WIDTH: f32 = 180.0;
pub const ROW: f32 = 28.0;
/// In the simplified layout, a row is a wide button with a gap below it.
const WIDE_ROW: f32 = 56.0;
const WIDE_SECTION: f32 = 44.0;
const SECTION: f32 = 38.0;
/// The first section has less room above it.
const FIRST: f32 = 33.0;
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
    /// The section under a dragged conversation.
    pub over: Option<String>,
    /// The conversation that the user drags.
    pub dragging: Option<Id>,
    /// A dragged conversation is over the first or last lines in view. Then the list goes on, up
    /// or down, at that time.
    edge: Option<(bool, f64)>,
    /// What the user picked while the sidebar changes. `None` is the normal sidebar.
    pub picked: Option<FxHashSet<Id>>,
    pub people: People,
    pub threads: RefCell<side_threads::Ui>,
    /// Only the conversations with this text in the name show.
    find: TextEdit,
}

/// Whose conversations the sidebar shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum People {
    #[default]
    Everyone,
    /// Without people of other companies.
    Inside,
    Outside,
}

/// What the rows were made from: the store, the open page, and how many
/// sections are closed and drafts wait. The last part is whether it changes, and its filters.
type Seen = (u64, Page, (usize, (usize, usize)), (bool, People, String));

/// Sorting thousands of conversations takes long, so it happens once per change.
#[derive(Default)]
struct Cache {
    order: u64,
    sections: Rc<[SidebarSection]>,
    seen: Option<Seen>,
    list: Rc<List>,
    waiting: Waiting,
    /// The unread conversations and threads that a click on "More unreads" went past, with their
    /// mentions at that time. They do not bring it back until they were read, or have more mentions.
    acknowledged: FxHashMap<(Id, Option<Ts>), u32>,
}

/// What waits for the user, for the marks on the rail.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Waiting {
    pub channels: bool,
    /// Conversations with unread direct messages.
    pub direct: u32,
}

#[derive(Default)]
struct List {
    rows: Vec<Row>,
    version: u64,
    /// The rows that wait for the user and that nobody acknowledged, and whether they hold a mention.
    unread: Vec<(usize, bool)>,
    /// The row of the first section.
    first_section: usize,
}

impl List {
    /// Where "More unreads" goes above and below the rows in view. As in Slack, this is the
    /// farthest mention, or else the farthest unread conversation.
    fn beyond(&self, seen: &Range<usize>) -> [Option<(usize, bool)>; 2] {
        let above = || self.unread.iter().filter(|(at, _)| *at < seen.start);
        let below = || self.unread.iter().rev().filter(|(at, _)| *at >= seen.end);
        [
            above().find(|(_, mention)| *mention).or(above().next()),
            below().find(|(_, mention)| *mention).or(below().next()),
        ]
        .map(Option::<&_>::copied)
    }
}

enum Row {
    Saved,
    Unreads,
    Threads,
    Huddles,
    Drafts,
    Directory,
    Divider,
    /// Its index in the sections.
    Section(usize),
    /// A conversation and the index of its section.
    Channel(Id, usize),
    /// A line under a conversation.
    Thread(Id, Line),
    /// The last line of a kind of section.
    Add(&'static Add),
}

struct Add {
    /// The section's kind.
    kind: &'static str,
    key: &'static str,
    label: &'static str,
    run: fn(&mut State, &mut Tx),
}

const ADDS: [Add; 3] = [
    Add {
        kind: "recent_apps",
        key: "add-apps",
        label: "Add apps",
        run: crate::workflows::open_apps,
    },
    Add {
        kind: "channels",
        key: "browse",
        label: "Add channels",
        run: |s, tx| crate::sections::open_add(s, "browse", tx),
    },
    Add {
        kind: "direct_messages",
        key: "invite-people",
        label: "Invite people",
        run: crate::invite::open,
    },
];

impl Row {
    fn key(&self, sections: &[SidebarSection]) -> String {
        match self {
            Self::Saved => "saved".into(),
            Self::Unreads => "unreads".into(),
            Self::Threads => "threads".into(),
            Self::Huddles => "huddles".into(),
            Self::Drafts => "drafts".into(),
            Self::Directory => "directory".into(),
            Self::Divider => "divider".into(),
            Self::Section(at) => format!("section-{}", sections[*at].id),
            Self::Channel(id, _) => format!("channel-{id}"),
            Self::Thread(id, line) => side_threads::key(id, line),
            Self::Add(add) => add.key.into(),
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
    let shown = (s.prefs.collapsed.len(), crate::drafts::counts(&store));
    let editing = s.sidebar.picked.is_some();
    let people = s.sidebar.people;
    let query = s.sidebar.query();
    let seen = (
        store.sidebar_version,
        s.page.clone(),
        shown,
        (editing, people, query.clone()),
    );
    if cache.seen.as_ref() != Some(&seen) {
        cache.seen = Some(seen);
        let on = |name: &str, default| store.pref_on(name, default);
        let mut rows = Vec::new();
        // Slack turns this on when the user keeps something for the first time.
        if on("has_starred_item", false) || s.page == Page::Saved {
            rows.push(Row::Saved);
        }
        if on("enable_unread_view", false) || s.page == Page::Unreads {
            rows.push(Row::Unreads);
        }
        let threads = !store.threads_loaded || !store.threads.is_empty();
        if threads && on("enable_threads_view", true) || s.page == Page::Threads {
            rows.push(Row::Threads);
        }
        if on("enable_huddles_home_view", false) || s.page == Page::Huddles {
            rows.push(Row::Huddles);
        }
        let drafts = shown.1 != (0, 0) || on("enable_sent_view", false);
        if drafts || s.page == Page::Drafts {
            rows.push(Row::Drafts);
        }
        if on("enable_unified_directory_view", false) || s.page == Page::Browse {
            rows.push(Row::Directory);
        }
        if editing || !query.is_empty() {
            rows.clear();
        }
        if !rows.is_empty() {
            rows.push(Row::Divider);
        }
        cache.acknowledged.retain(|(id, root), known| {
            // The conversations of another workspace stay as they are.
            store.channel(id).is_none()
                || unread_mentions(&store, id, *root).is_some_and(|mentions| {
                    *known = mentions.min(*known);
                    true
                })
        });
        let is_new = |id: &Id, root| {
            let known = cache.acknowledged.get(&(id.clone(), root));
            unread_mentions(&store, id, root).is_some_and(|now| known.is_none_or(|it| now > *it))
        };
        let boost = on("boost_mentions", false);
        let mut unread = Vec::new();
        for (at, section) in cache.sections.iter().enumerate() {
            if !query.is_empty() {
                let all = section.channels.iter().chain(&section.muted);
                let fits = all.filter(|id| name_has(s, &store, id, &query));
                let mut fits = fits.peekable();
                if fits.peek().is_some() {
                    rows.push(Row::Section(at));
                    rows.extend(fits.map(|id| Row::Channel(id.clone(), at)));
                }
                continue;
            }
            rows.push(Row::Section(at));
            let closed = s.prefs.collapsed.contains(&section.id);
            let mentions = |id: &&Id| boost && store.channel(id).is_some_and(|c| c.mentions > 0);
            let first = section.channels.iter().filter(mentions);
            let rest = section.channels.iter().filter(|id| !mentions(id));
            let muted = section.muted.iter().filter(|id| {
                let mentions = store.channel(id).is_some_and(|c| c.mentions > 0);
                mentions || matches!(&s.page, Page::Channel(open) if open == *id)
            });
            let show = store.section_shows(section);
            let month = crate::times::now() - 30 * 86_400;
            for id in first.chain(rest).chain(muted) {
                let channel = store.channel(id);
                let waits = channel.is_some_and(|c| store.is_unread(c));
                let mention = channel.is_some_and(|c| c.mentions > 0);
                let open = matches!(&s.page, Page::Channel(open) | Page::Thread { channel: open, .. } if open == id);
                let threads = store.unread_threads.of(id);
                let mention = mention || threads.iter().any(|thread| thread.mentions > 0);
                // A closed section still shows what needs the user.
                let shown = match show {
                    "hid" => waits || !closed && !threads.is_empty(),
                    "mentions" => mention,
                    "active" => {
                        waits || !closed && channel.is_some_and(|c| c.latest.secs() > month)
                    }
                    _ => waits || mention || !closed,
                };
                let shown = shown && channel.is_some_and(|one| people.fits(&store, one));
                if !shown && !open {
                    continue;
                }
                if !open && is_new(id, None) {
                    unread.push((rows.len(), mention));
                }
                rows.push(Row::Channel(id.clone(), at));
                if !editing {
                    for line in side_threads::lines(s, id) {
                        if let Line::Thread { root, .. } = &line
                            && let Some(thread) = threads.iter().find(|one| one.root == *root)
                            && is_new(id, Some(*root))
                        {
                            unread.push((rows.len(), thread.mentions > 0));
                        }
                        rows.push(Row::Thread(id.clone(), line));
                    }
                }
            }
            let add = ADDS.iter().find(|add| add.kind == section.kind);
            if let Some(add) = add.filter(|_| !closed && !editing) {
                rows.push(Row::Add(add));
            }
        }
        let mut waiting = Waiting {
            channels: store.threads_unread,
            direct: 0,
        };
        for channel in store.channels().filter(|c| store.is_unread(c)) {
            if channel.is_dm() {
                waiting.direct += 1;
            } else {
                waiting.channels = true;
            }
        }
        cache.waiting = waiting;
        let version = cache.list.version + 1;
        cache.list = Rc::new(List {
            first_section: rows
                .iter()
                .position(|row| matches!(row, Row::Section(_)))
                .unwrap_or(0),
            rows,
            version,
            unread,
        });
    }
    (cache.list.clone(), cache.sections.clone())
}

impl Ui {
    fn query(&self) -> String {
        self.find.text.trim().to_lowercase()
    }
}

/// Whether the name of a conversation, or the full name of its person, holds this text.
fn name_has(s: &State, store: &Store, id: &Id, query: &str) -> bool {
    if s.channel_name(id).to_lowercase().contains(query) {
        return true;
    }
    let person = store.channel(id).and_then(|channel| channel.user.as_ref());
    let person = person.and_then(|user| store.user(user));
    person.is_some_and(|person| person.real_name.to_lowercase().contains(query))
}

impl People {
    pub const ALL: [(Self, &str); 3] = [
        (Self::Everyone, "Everyone"),
        (Self::Inside, "Without external people"),
        (Self::Outside, "Including external people"),
    ];

    fn fits(self, store: &Store, channel: &Channel) -> bool {
        if self == Self::Everyone {
            return true;
        }
        let person = channel.user.as_ref().and_then(|user| store.user(user));
        let outside = channel.is_external
            || person.is_some_and(|person| person.is_from_outside(&store.home()));
        outside == (self == Self::Outside)
    }
}

/// The conversations in the order of the sidebar, for the arrow keys.
pub fn order(s: &State) -> Vec<Id> {
    let rows = &list(s).0.rows;
    let channels = rows.iter().filter_map(|row| match row {
        Row::Channel(id, _) => Some(id.clone()),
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

/// How many mentions wait in a conversation, or in one of its threads. None if all is read.
fn unread_mentions(store: &Store, id: &Id, root: Option<Ts>) -> Option<u32> {
    if let Some(root) = root {
        return Some(store.unread_threads.get(id, root)?.mentions);
    }
    let channel = store.channel(id)?;
    store.is_unread(channel).then_some(channel.mentions)
}

/// Remembers that the user knows about what is unread in these rows.
fn acknowledge(s: &State, rows: &[Row]) {
    let store = s.store();
    let mut cache = s.sidebar.cache.borrow_mut();
    for row in rows {
        let (id, root) = match row {
            Row::Channel(id, _) => (id, None),
            Row::Thread(id, Line::Thread { root, .. }) => (id, Some(*root)),
            _ => continue,
        };
        if let Some(mentions) = unread_mentions(&store, id, root) {
            cache.acknowledged.insert((id.clone(), root), mentions);
        }
    }
    cache.seen = None;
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
    let limit = if s.pane.is_some() || !s.split.is_empty() {
        NARROW_WITH_PANE
    } else {
        NARROW
    };
    s.sidebar.narrow.set(cx.window_width() < limit);
    s.sidebar.window.set(cx.window_width());
}

pub fn width(s: &State) -> f32 {
    let most = (s.sidebar.window.get() * 0.4).max(MIN_WIDTH);
    let wide = !matches!(s.tab, Tab::Home | Tab::Files | Tab::Tools);
    let width = if wide {
        // Slack takes this part of the window until the user drags the edge. Earlier versions kept
        // 457 for everybody.
        match s.prefs.list_width {
            0.0 | 457.0 => ((s.sidebar.window.get() - 74.0) * 0.38).floor(),
            width => width,
        }
    } else if s.prefs.sidebar_width > 0.0 {
        s.prefs.sidebar_width
    } else {
        // Slack stops here until the user drags the edge.
        ((s.sidebar.window.get() - 74.0) * 0.24).floor().min(450.0)
    };
    width.clamp(MIN_WIDTH, most)
}

/// Whether the page leaves room for it. A list that fills the page has none.
fn stands(s: &State) -> bool {
    is_docked(s) && !crate::view::is_wide(s)
}

/// How much of the window the sidebar beside the page takes.
pub fn docked_width(s: &State) -> f32 {
    if stands(s) { width(s) } else { 0.0 }
}

/// The sidebar beside the page.
pub fn docked(s: &State) -> Option<El> {
    // As in Slack, the results of a search take its place.
    (stands(s) && s.page != Page::Search).then(|| {
        let edge = chrome::edge("sidebar-edge", "Sidebar width", 1.0, width, |s, width| {
            let width = width.clamp(MIN_WIDTH, 600.0).round();
            if matches!(s.tab, Tab::Home | Tab::Files | Tab::Tools) {
                s.prefs.sidebar_width = width;
            } else {
                s.prefs.list_width = width;
            }
        });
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

pub fn view(s: &State) -> El {
    let panel = col()
        .key("sidebar")
        .role("navigation")
        .label("Sidebar")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(s.prefs.chrome().sidebar)
        .border_sides([0.0, 1.0, 0.0, 0.0], s.prefs.chrome().edge());
    panel.child(of_tab(s, s.tab))
}

/// What a tab shows in the sidebar.
pub fn of_tab(s: &State, tab: Tab) -> El {
    match tab {
        Tab::Home => col()
            .w_full()
            .h_full()
            .min_h(0.0)
            .child(top(s))
            .children(s.sidebar.picked.is_none().then(|| find(s)))
            .child(conversations(s))
            .children(edit_bar(s)),
        Tab::Dms => s.prefs.chrome().draw(|| crate::dms::view(s)),
        Tab::Activity => crate::activity::view(s),
        Tab::Files => crate::files::sidebar(s),
        Tab::Tools => crate::workflows::sidebar(s),
        Tab::Later => crate::later::view(s),
    }
}

/// A round-cornered button on the sidebar.
pub fn tool(s: &State, key: &'static str, label: &str, icon: Icon) -> El {
    let chrome = s.prefs.chrome();
    ui::plain_button(key, label)
        .size(30.0, 30.0)
        .hover_fill(chrome.hover())
        .press_fill(chrome.edge())
        .child(icon.el(17.0, chrome.text))
}

/// The title over a list in the sidebar.
pub fn title(s: &State, label: &str) -> El {
    text(label.to_owned())
        .role("heading")
        .font(theme::TITLE)
        .color(s.prefs.chrome().strong)
        .shrink()
        .truncate()
}

/// The title where it opens a menu.
pub fn title_button(s: &State, key: &'static str, label: &str) -> El {
    let chrome = s.prefs.chrome();
    row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .shrink()
        .h(30.0)
        .px(8.0)
        .gap(5.0)
        .center_y()
        .radius(6.0)
        .hover_fill(chrome.hover())
        .child(title(s, label))
        .child(Icon::Down.el(16.0, chrome.strong))
}

/// A field that searches the list under it.
pub fn search(
    s: &State,
    edit: &TextEdit,
    key: &'static str,
    hint: &str,
    of: fn(&mut State) -> &mut TextEdit,
) -> El {
    let chrome = s.prefs.chrome();
    row()
        .w_full()
        .h(28.0)
        .pl(9.0)
        .gap(2.0)
        .center_y()
        .radius(8.0)
        .fill(theme::alpha(theme::hex(0x10_12_14), 0.6))
        .border(1.0, theme::alpha(chrome.strong, 0.22))
        .focus_within_ring(2.0, 0.0, theme::link())
        .child(Icon::FindInPage.el(16.0, chrome.text))
        .child(
            text_input(edit, theme::LABEL)
                .key(key)
                .label(hint)
                .single_line()
                .placeholder(hint, chrome.text)
                .color(chrome.strong)
                .grow(1.0)
                .shrink()
                .h(26.0)
                .px(6.0)
                .align_y(rune::Align::Center)
                .on_edit(of),
        )
}

fn top(s: &State) -> El {
    let name = s.store().team.name.clone();
    let name = if name.is_empty() {
        "Ruck".to_owned()
    } else {
        name
    };
    row()
        .w_full()
        .h(50.0)
        .pl(8.0)
        .pr(6.0)
        .gap(4.0)
        .center_y()
        .child(
            title_button(s, "workspace", &name)
                .label(format!("{name}, workspace menu"))
                .on_press(chrome::open_workspace_menu),
        )
        .child(rune::spacer())
        .child(
            tool(s, "sidebar-settings", "Sidebar settings", Icon::Gear)
                .on_press(crate::sections::open_settings),
        )
        .child(
            tool(s, "new-message", "New message", Icon::Compose)
                .help_keys([crate::keys::name("N")])
                .on_press(crate::compose::open),
        )
}

/// The field that narrows down the list under it.
fn find(s: &State) -> El {
    const KEY: &str = "find-conversation";
    let chrome = s.prefs.chrome();
    let hint = "Find a conversation…";
    let input = text_input(&s.sidebar.find, theme::LABEL)
        .key(KEY)
        .label("Channel or user name")
        .single_line()
        .placeholder(hint, chrome.text)
        .color(chrome.strong)
        .grow(1.0)
        .shrink()
        .h(26.0)
        .align_y(rune::Align::Center)
        .on_edit(|s: &mut State| &mut s.sidebar.find)
        .on_key_preview(|s: &mut State, event: &KeyEvent, tx: &mut Tx| {
            let empty = s.sidebar.find.text.is_empty();
            match event.key {
                Key::Escape if !empty => s.sidebar.find = TextEdit::default(),
                Key::Escape => crate::composer::opened(s, tx),
                Key::Down => {
                    if let Some(first) = order(s).first() {
                        tx.focus(format!("channel-{first}"), false);
                    }
                }
                Key::Enter if !empty => {
                    let Some(first) = order(s).into_iter().next() else {
                        return false;
                    };
                    s.sidebar.find = TextEdit::default();
                    s.open_channel(&first, tx);
                }
                _ => return false,
            }
            true
        });
    let clear = (!s.sidebar.find.text.is_empty()).then(|| {
        ui::plain_button("clear-find", "Clear text")
            .size(20.0, 20.0)
            .on_press(|s: &mut State, tx: &mut Tx| {
                s.sidebar.find = TextEdit::default();
                tx.focus(KEY, false);
            })
            .child(
                el().size(16.0, 16.0)
                    .radius(8.0)
                    .center()
                    .fill(chrome.strong)
                    .child(Icon::Close.el(12.0, chrome.sidebar)),
            )
    });
    row().w_full().pt(8.0).pb(4.0).px(8.0).child(
        row()
            .w_full()
            .h(28.0)
            .pl(5.0)
            .pr(5.0)
            .gap(4.0)
            .center_y()
            .radius(8.0)
            .fill(theme::alpha(theme::hex(0x10_12_14), 0.6))
            .border(1.0, theme::alpha(chrome.strong, 0.22))
            .focus_within_ring(2.0, 0.0, theme::link())
            .child(Icon::FindInPage.el(16.0, chrome.strong))
            .child(input)
            .children(clear),
    )
}

/// What the list shows when no conversation has the text.
fn nothing_found(s: &State) -> El {
    let chrome = s.prefs.chrome();
    let label = format!("Search {}", s.store().team.name);
    col()
        .key("nothing-found")
        .w_full()
        .grow(1.0)
        .items_center()
        .pt(42.0)
        .px(16.0)
        .gap(12.0)
        .child(
            text("No conversations to show…")
                .font(theme::BODY)
                .color(chrome.text),
        )
        .child(
            ui::plain_button("search-everything", &label)
                .h(28.0)
                .px(12.0)
                .center()
                .border(1.0, theme::alpha(chrome.strong, 0.3))
                .hover_fill(chrome.hover())
                .on_press(|s: &mut State, tx: &mut Tx| {
                    let query = std::mem::take(&mut s.sidebar.find);
                    crate::switcher::open_search(s, query.text.trim(), tx);
                })
                .child(
                    text(label)
                        .font(theme::LABEL_BOLD)
                        .color(chrome.strong)
                        .shrink()
                        .truncate(),
                ),
        )
}

fn conversations(s: &State) -> El {
    let (list, sections) = list(s);
    let finding = !s.sidebar.find.text.trim().is_empty();
    if finding && list.rows.is_empty() {
        return nothing_found(s);
    }
    let loading = !s.store().booted && sections.iter().all(|section| section.channels.is_empty());
    if loading {
        return skeleton(s);
    }
    let chrome = s.prefs.chrome();
    let pills = s.sidebar.picked.is_none() && !finding && !theme::is_focus();
    let [above, below] = list.beyond(&s.sidebar.visible);
    let jump = |key: &'static str, icon: Icon, (at, mention): (usize, bool)| {
        let target = list.rows[at].key(&sections);
        let shown = list.clone();
        let label = if mention {
            "Unread mentions"
        } else {
            "More unreads"
        };
        let (fill, ink, edge) = if mention {
            (chrome.badge, chrome.on_badge, 0.0)
        } else {
            (chrome.window, chrome.on_window, 1.0)
        };
        row()
            .key(key)
            .role("button")
            .label(label)
            .cursor(Cursor::Pointer)
            .h(28.0)
            .pl(8.0)
            .pr(20.0)
            .gap(4.0)
            .radius(14.0)
            .center()
            .fill(fill)
            .border(edge, theme::alpha(ink, 0.22))
            .hover_brightness(1.08)
            .shadow(2.0, 8.0, theme::shadow())
            .on_press(move |s: &mut State, tx: &mut Tx| {
                // What the user saw until now, and all that the list scrolls past.
                let seen = &s.sidebar.visible;
                let end = seen.end.clamp(at + 1, shown.rows.len());
                acknowledge(s, &shown.rows[seen.start.min(at)..end]);
                tx.scroll_center(target.clone());
            })
            .child(icon.el(13.0, ink))
            .child(text(label).font(theme::LABEL_BOLD).color(ink))
    };
    let count = list.rows.len();
    let wide = s.prefs.simple;
    let version = list.version;
    let (keys, rows, heights) = (list.clone(), list.clone(), list.clone());
    let (key_sections, row_sections) = (sections.clone(), sections.clone());
    let unread = list.clone();
    let here = match &s.page {
        Page::Channel(open) => format!("channel-{open}"),
        Page::Thread { channel, root } => format!("thread-{channel}-{root}"),
        _ => String::new(),
    };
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
                .hover_group()
                .role("list")
                .label("Channels and direct messages")
                // One stop for the Tab key. The arrow keys go from line to line.
                .focus_group()
                .focus_group_active(here)
                .w_full()
                .growth(GrowthSpec::default())
                .virtual_rows(
                    count,
                    ROW,
                    move |_: &State, at| keys.rows[at].key(&key_sections).into(),
                    move |s: &State, at| {
                        let spot = Spot::new(s, &rows, at, &row_sections);
                        draw(s, &rows.rows[at], &row_sections, spot)
                    },
                )
                .virtual_row_heights(move |_: &State, at| match heights.rows[at] {
                    Row::Section(_) if wide => WIDE_SECTION,
                    Row::Section(0) if at == 0 => FIRST,
                    Row::Section(_) => SECTION,
                    Row::Divider => 13.0,
                    Row::Thread(..) => ROW,
                    _ if wide => WIDE_ROW,
                    _ => ROW,
                })
                .virtual_rows_version((version, wide))
                .virtual_row_heights_version((version, wide))
                .on_visible_rows(move |s: &mut State, now: Range<usize>| {
                    let changed = unread.beyond(&s.sidebar.visible) != unread.beyond(&now);
                    s.sidebar.visible = now;
                    changed
                }),
        );
    let dragging = s.sidebar.dragging.is_some();
    let pill = |top: Option<f32>, bottom: Option<f32>, child: El| {
        // The lines under it take what is dragged.
        let child = if dragging { child.inert() } else { child };
        row()
            .pin(Some(0.0), top, Some(0.0), bottom)
            .justify_center()
            .child(child)
    };
    el().w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(scroller)
        .children(
            above
                .filter(|_| pills)
                .map(|at| pill(Some(8.0), None, jump("unread-above", Icon::ArrowUp, at))),
        )
        .children(
            below
                .filter(|_| pills)
                .map(|at| pill(None, Some(9.0), jump("unread-below", Icon::ArrowDown, at))),
        )
}

/// What happens to the conversations that the user picked.
fn edit_bar(s: &State) -> Option<El> {
    let count = s.sidebar.picked.as_ref()?.len();
    let done = ui::button("sidebar-done", "Done", Look::Plain)
        .h(36.0)
        .grow(1.0)
        .on_press(|s: &mut State| s.sidebar.picked = None);
    let to = ui::button("sidebar-move", "Move to…", Look::Primary)
        .h(36.0)
        .grow(1.0)
        .on_press(crate::sections::open_move);
    let clear = |s: &mut State| s.sidebar.picked = Some(FxHashSet::default());
    Some(
        pick_bar(s, "sidebar-edit", count, clear).child(
            row()
                .w_full()
                .gap(8.0)
                .children((count > 0).then_some(to))
                .child(done),
        ),
    )
}

/// The place under the sidebar with the number of picked things. The buttons go into it.
pub fn pick_bar(s: &State, key: &'static str, count: usize, clear: fn(&mut State)) -> El {
    let chrome = s.prefs.chrome();
    let clear = || {
        row()
            .child(text(" | ").font(theme::LABEL).color(chrome.text))
            .child(
                text("Clear selection")
                    .key("sidebar-clear")
                    .role("button")
                    .focusable(true)
                    .press_on_return()
                    .cursor(Cursor::Pointer)
                    .font(theme::LABEL)
                    .color(chrome.text)
                    .border_sides([0.0, 0.0, 1.0, 0.0], chrome.text)
                    .on_press(clear),
            )
    };
    col()
        .key(key)
        .w_full()
        .px(16.0)
        .pt(16.0)
        .pb(24.0)
        .gap(14.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], chrome.edge())
        .child(
            row()
                .child(
                    text(format!("{count} selected"))
                        .role("status")
                        .font(theme::LABEL)
                        .color(chrome.text),
                )
                .children((count > 0).then(clear)),
        )
}

/// The box before a line while the sidebar changes.
pub fn pick_box(s: &State, on: bool) -> El {
    let chrome = s.prefs.chrome();
    let shape = el().size(14.0, 14.0).radius(3.0).center();
    if on {
        let mark = Icon::Check.el(12.0, chrome.selected);
        shape.fill(chrome.on_selected).child(mark)
    } else {
        shape.border(1.0, chrome.text)
    }
}

/// Grey bars while nothing is known yet.
fn skeleton(s: &State) -> El {
    let fill = s.prefs.chrome().hover();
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
        .children(widths.map(|width| el().w_frac(width).h(12.0).radius(6.0).fill(fill)))
}

fn draw(s: &State, line: &Row, sections: &[SidebarSection], spot: Option<Spot>) -> El {
    match line {
        Row::Saved => {
            let selected = s.page == Page::Saved;
            entry(s, "saved", "Saved", Icon::Bookmark, selected, false)
                .on_press(|s: &mut State, tx: &mut Tx| crate::later::open_saved(s, tx))
        }
        Row::Unreads => {
            let unread = s.sidebar.cache.borrow().waiting.channels;
            let selected = s.page == Page::Unreads;
            entry(s, "unreads", "Unreads", Icon::Unread, selected, unread)
                .on_press(|s: &mut State, tx: &mut Tx| crate::unreads::open(s, tx))
        }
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
        Row::Huddles => {
            let selected = s.page == Page::Huddles;
            let live = crate::huddles_page::live(s);
            let faces = live.first().map(|one| {
                let faces = crate::huddle::faces(s, one.people.iter().take(2));
                row().center_y().children(faces)
            });
            entry(s, "huddles", "Huddles", Icon::Headphones, selected, false)
                .children(faces)
                .on_press(|s: &mut State, tx: &mut Tx| crate::huddles_page::open(s, tx))
        }
        Row::Drafts => {
            let selected = s.page == Page::Drafts;
            let (drafts, later) = crate::drafts::counts(&s.store());
            let color = ink(s, selected, false).1;
            let count = |icon: Icon, count: usize| {
                (count > 0).then(|| {
                    row()
                        .gap(2.0)
                        .center_y()
                        .child(icon.el(14.0, color))
                        .child(text(count.to_string()).font(theme::BODY).color(color))
                })
            };
            entry(s, "drafts", "Drafts & sent", Icon::Drafts, selected, false)
                .children(count(Icon::Edit, drafts))
                .children(count(Icon::Schedule, later))
                .on_press(|s: &mut State, tx: &mut Tx| crate::drafts::open(s, tx))
        }
        Row::Directory => {
            let selected = s.page == Page::Browse;
            entry(
                s,
                "directory",
                "Directories",
                Icon::Directory,
                selected,
                false,
            )
            .on_press(|s: &mut State, tx: &mut Tx| directory::open(s, tx))
        }
        Row::Divider => el()
            .h(13.0)
            .px(8.0)
            .py(6.0)
            .child(el().w_full().h(1.0).fill(s.prefs.chrome().edge())),
        Row::Add(one) => match spot {
            Some(spot) => spot.dress(s, add(s, one)),
            None => add(s, one),
        },
        Row::Section(at) => {
            let first = *at == 0 && s.sidebar.cache.borrow().list.first_section == 0;
            section(s, &sections[*at], spot).h(if s.prefs.simple {
                WIDE_SECTION
            } else if first {
                FIRST
            } else {
                SECTION
            })
        }
        Row::Channel(id, at) => channel(s, id, &sections[*at].id, spot),
        Row::Thread(id, line) => side_threads::draw(s, id, line, spot),
    }
}

/// A line of the sidebar.
pub fn shell(s: &State, selected: bool) -> El {
    if s.prefs.simple {
        return crate::simple::plate(s)
            .h(WIDE_ROW - 12.0)
            .mb(12.0)
            .mx(12.0)
            .pr(6.0)
            .gap(6.0)
            .radius(6.0);
    }
    let row = row()
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .h(ROW)
        .mx(8.0)
        .pr(6.0)
        .gap(6.0)
        .center_y()
        .radius(6.0);
    if selected {
        row.fill(s.prefs.chrome().selected)
    } else {
        row.hover_fill(s.prefs.chrome().hover())
    }
}

pub fn ink(s: &State, selected: bool, unread: bool) -> (rune::TextStyle, rune::Color) {
    let unread = unread && !theme::is_focus();
    let font = if unread { theme::NAME } else { theme::BODY };
    let color = match (selected, unread) {
        (true, _) => s.prefs.chrome().on_selected,
        (_, true) => s.prefs.chrome().strong,
        _ => s.prefs.chrome().text,
    };
    (font, color)
}

pub fn entry(
    s: &State,
    key: impl rune::IntoMemoKey,
    label: &str,
    icon: Icon,
    selected: bool,
    unread: bool,
) -> El {
    let (font, color) = ink(s, selected, unread);
    shell(s, selected)
        .key(key)
        .role("link")
        .label(label.to_owned())
        .pl(6.0)
        .child(el().size(20.0, 20.0).center().child(icon.el(16.0, color)))
        .child(
            text(label.to_owned())
                .font(font)
                .color(color)
                .grow(1.0)
                .shrink()
                .truncate(),
        )
}

fn add(s: &State, one: &'static Add) -> El {
    let chrome = s.prefs.chrome();
    shell(s, false)
        .key(one.key)
        .role("button")
        .label(one.label)
        .pl(22.0)
        .on_press(one.run)
        .child(
            el().size(20.0, 20.0).center().child(
                el().size(16.0, 16.0)
                    .radius(4.0)
                    .center()
                    .fill(theme::alpha(theme::hex(0), 0.25))
                    .child(Icon::Plus.el(12.0, chrome.strong)),
            ),
        )
        .child(
            text(one.label)
                .font(theme::BODY)
                .color(chrome.text)
                .shrink()
                .truncate(),
        )
}

/// The line with the name of a section. Under the pointer, an arrow replaces its mark.
pub fn section_head(s: &State, name: &str, mark: El, closed: bool) -> El {
    let chrome = s.prefs.chrome();
    let chevron = if closed {
        Icon::CaretRight
    } else {
        Icon::CaretDown
    };
    let slot = || el().size(20.0, 20.0).center();
    row()
        .key("section-button")
        .role("button")
        .label(name.to_owned())
        .expanded(!closed)
        // Rune tells this state to no screen reader on Linux.
        .description(match closed {
            true if cfg!(target_os = "linux") => "Collapsed",
            false if cfg!(target_os = "linux") => "Expanded",
            _ => "",
        })
        .hover_group()
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .h(ROW)
        .mx(8.0)
        .pl(6.0)
        .pr(2.0)
        .gap(6.0)
        .center_y()
        .radius(6.0)
        .child(
            slot()
                .child(slot().child(mark).group_opacity(1.0, 0.0))
                .child(
                    slot()
                        .pin(Some(0.0), Some(0.0), None, None)
                        .child(chevron.el(16.0, chrome.text))
                        .group_opacity(0.0, 1.0),
                ),
        )
        .child(
            text(name.to_owned())
                .font(theme::BODY)
                .color(chrome.text)
                .shrink()
                .truncate(),
        )
}

fn section(s: &State, section: &SidebarSection, spot: Option<Spot>) -> El {
    let chrome = s.prefs.chrome();
    let closed = s.prefs.collapsed.contains(&section.id);
    let id = section.id.clone();
    let mark = match section.kind.as_str() {
        _ if !section.emoji.is_empty() => body::emoji(s, &section.emoji, 16.0),
        "stars" => Icon::Star.el(16.0, chrome.text),
        "channels" => Icon::HashBox.el(16.0, chrome.text),
        "direct_messages" => Icon::Dms.el(16.0, chrome.text),
        "slack_connect" => Icon::Shared.el(16.0, chrome.text),
        "recent_apps" => Icon::Agents.el(16.0, chrome.text),
        _ => Icon::Section.el(16.0, chrome.text),
    };
    let hidden = if closed {
        let store = s.store();
        let waits = |id: &&Id| store.channel(id).is_some_and(|c| store.is_unread(c));
        section.channels.iter().filter(|id| !waits(id)).count()
    } else {
        0
    };
    let menu = id.clone();
    let tools = row()
        .center_y()
        .group_opacity(0.0, 1.0)
        .child(
            tool(s, "section-more", "Section options", Icon::More)
                .size(24.0, 24.0)
                // The menu key on the name does the same.
                .tab_index(-1)
                .focus_group_item(false)
                .on_press({
                    let id = id.clone();
                    move |s: &mut State, tx: &mut Tx| {
                        let at = tx
                            .press_point()
                            .map_or([0.0, 0.0], |at| [at.window_x, at.window_y]);
                        crate::sections::open_menu(s, &id, at, tx);
                    }
                }),
        )
        .children(match section.kind.as_str() {
            "channels" => Some(
                tool(s, "section-add", "Add channels", Icon::Plus)
                    .size(24.0, 24.0)
                    .tab_index(-1)
                    .focus_group_item(false)
                    .on_press(|s: &mut State, tx: &mut Tx| {
                        crate::sections::open_add(s, "section-add", tx);
                    }),
            ),
            "direct_messages" => Some(
                tool(s, "section-add", "New message", Icon::Plus)
                    .size(24.0, 24.0)
                    .tab_index(-1)
                    .focus_group_item(false)
                    .on_press(crate::compose::open),
            ),
            _ => None,
        });
    let head = section_head(s, &section.name, mark, closed)
        .on_press(move |s: &mut State| {
            if !s.prefs.collapsed.remove(&id) {
                s.prefs.collapsed.insert(id.clone());
            }
        })
        .on_secondary_press(move |s: &mut State, at: PointerPress, tx: &mut Tx| {
            crate::sections::open_menu(s, &menu, [at.x, at.y], tx);
        })
        .children((hidden > 0).then(|| {
            text(hidden.to_string())
                .font(theme::SMALL)
                .color(chrome.text)
        }))
        .child(rune::spacer())
        .child(tools);
    col()
        .key(format!("section-{}", section.id))
        .w_full()
        .justify_end()
        .child(match spot {
            Some(spot) => spot.dress(s, head),
            None => head,
        })
}

/// A conversation that the user drags to another section.
pub struct Moved(pub Id);

/// What a line of the list is for a conversation that the user drags: a part of a section, which
/// takes it as a whole. Lines have none while nothing is dragged.
#[derive(Clone, Hash)]
pub struct Spot {
    section: String,
    /// The index of the line.
    at: usize,
    first: bool,
    last: bool,
    /// The section takes what is dropped.
    takes: bool,
    /// The pointer is over the section.
    pub over: bool,
}

impl Spot {
    fn new(s: &State, list: &List, at: usize, sections: &[SidebarSection]) -> Option<Self> {
        s.sidebar.dragging.as_ref()?;
        let section = list.rows[..=at].iter().rev().find_map(|row| match row {
            Row::Section(at) | Row::Channel(_, at) => Some(&sections[*at]),
            _ => None,
        })?;
        Some(Self {
            section: section.id.clone(),
            at,
            first: matches!(list.rows[at], Row::Section(_)),
            last: matches!(list.rows.get(at + 1), None | Some(Row::Section(_))),
            takes: !section.direct,
            over: s.sidebar.over.as_ref() == Some(&section.id),
        })
    }

    /// Lets a line take a conversation, and marks it while its section would get that.
    pub fn dress(self, s: &State, line: El) -> El {
        let Self { at, takes, .. } = self;
        let line = if self.over {
            let [top, bottom] = [self.first, self.last].map(|end| if end { 9.0 } else { 0.0 });
            line.fill(s.prefs.chrome().hover())
                .corners([top, top, bottom, bottom])
        } else {
            line
        };
        let (over, target) = (self.section.clone(), self.section);
        let line = line.cursor(Cursor::Default);
        // A section that does not take it still moves the list at its ends.
        line.accepts_payload(|_: &State, payload: &rune::DragPayload| payload.is::<Moved>())
            .on_payload_hover(
                move |s: &mut State, hover: &rune::PayloadHover, tx: &mut Tx| {
                    let ui = &mut s.sidebar;
                    if hover.phase() == rune::PayloadHoverPhase::Leave {
                        (ui.over, ui.edge) = (None, None);
                        return;
                    }
                    ui.over = takes.then(|| over.clone());
                    let up = at < ui.visible.start + 2;
                    let edge = up || at + 2 >= ui.visible.end;
                    if !edge {
                        ui.edge = None;
                    } else if ui.edge.is_none_or(|(was, _)| was != up) {
                        ui.edge = Some((up, tx.clock() + EDGE_REST));
                        tx.wake_at(tx.clock() + EDGE_REST);
                    }
                },
            )
            .on_payload_drop_as(
                move |s: &mut State, moved: &Moved, _: rune::PointerEvent, _: &mut Tx| {
                    let there = |one: &SidebarSection| {
                        one.id == target
                            && one
                                .channels
                                .iter()
                                .chain(&one.muted)
                                .any(|id| *id == moved.0)
                    };
                    if takes && !s.store().sidebar().iter().any(there) {
                        crate::sections::place(s, &moved.0, Some(&target));
                    }
                },
            )
    }
}

/// How long a dragged conversation rests at an end of the list before the list moves, and then
/// between two lines.
const EDGE_REST: f64 = 0.3;
const EDGE_STEP: f64 = 0.05;

/// Moves the list under a dragged conversation at its end.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) {
    let Some((up, due)) = s.sidebar.edge else {
        return;
    };
    if now >= due {
        let seen = &s.sidebar.visible;
        let next = if up {
            seen.start.checked_sub(1)
        } else {
            Some(seen.end)
        };
        let (list, sections) = list(s);
        let Some(row) = next.and_then(|at| list.rows.get(at)) else {
            s.sidebar.edge = None;
            return;
        };
        tx.scroll_into_view(row.key(&sections));
        s.sidebar.edge = Some((up, now + EDGE_STEP));
    }
    tx.wake_at(due.max(now + EDGE_STEP));
}

/// What follows the pointer while the user drags a conversation: its line, as in Slack.
fn ghost(s: &State, id: &Id) -> El {
    let Some(channel) = s.store().channel(id).cloned() else {
        return el();
    };
    let chrome = s.prefs.chrome();
    let (font, _) = ink(s, false, s.store().is_unread(&channel));
    let name = text(s.channel_name(id).to_string());
    row()
        .w_full()
        .h(ROW)
        .pl(22.0)
        .pr(6.0)
        .gap(6.0)
        .center_y()
        .radius(6.0)
        .fill(chrome.sidebar)
        .border(1.0, chrome.edge())
        .child(channel_mark(s, &channel, chrome.strong))
        .child(blurred(
            name.font(font).color(chrome.strong).shrink().truncate(),
            blur_of(s, id).name,
        ))
}

/// The mark before a conversation's name.
pub fn channel_mark(s: &State, channel: &Channel, color: rune::Color) -> El {
    let slot = el().size(20.0, 20.0).center();
    match (channel.kind, &channel.user) {
        (ChannelKind::Im, Some(user)) if s.store().pref_on("show_sidebar_avatars", false) => slot
            .child(ui::avatar_on(
                s,
                user,
                20.0,
                [s.prefs.chrome().presence, color],
            )),
        (ChannelKind::Im, Some(user)) if **user == *"USLACKBOT" => {
            slot.child(Icon::HeartFilled.el(16.0, color))
        }
        (ChannelKind::Im, Some(user)) => slot.child(ui::presence_dot_on(
            s.store().is_active(user),
            9.0,
            [s.prefs.chrome().presence, color],
        )),
        (ChannelKind::Mpim, _) => {
            let others = channel.people.len().saturating_sub(1);
            slot.child(
                el().size(16.0, 16.0)
                    .radius(4.0)
                    .fill(color)
                    .center()
                    .child(
                        text(others.to_string())
                            .font(theme::BADGE)
                            .color(theme::hex(if color.g > 0.5 {
                                0x10_12_14
                            } else {
                                0xff_ff_ff
                            })),
                    ),
            )
        }
        (ChannelKind::Private, _) => slot.child(Icon::Lock.el(16.0, color)),
        _ => slot.child(Icon::Hash.el(16.0, color)),
    }
}

/// What the pointer makes sharp where a plugin blurs names.
fn reveal_by(s: &State) -> String {
    let answer = s.plugins.setting("sidebar.reveal");
    answer
        .and_then(|answer| answer.as_str().map(str::to_owned))
        .unwrap_or_default()
}

fn channel(s: &State, id: &Id, section: &str, spot: Option<Spot>) -> El {
    let Some(channel) = s.store().channel(id).cloned() else {
        return el().h(ROW);
    };
    let picked = s.sidebar.picked.as_ref().map(|picked| picked.contains(id));
    let selected = match picked {
        Some(picked) => picked,
        None => matches!(&s.page, Page::Channel(open) if open == id),
    };
    let (unread, active) = {
        let store = s.store();
        let user = channel.user.as_ref();
        (
            store.is_unread(&channel),
            user.is_some_and(|user| store.is_active(user)),
        )
    };
    let draft = !selected && s.composer.has_draft(id);
    let huddle = s
        .store()
        .huddle(id)
        .filter(|one| !one.people.is_empty())
        .cloned();
    let dragged = s.sidebar.dragging.as_ref() == Some(id);
    let facts = (
        (
            s.look(),
            s.store().channels_version(),
            draft,
            s.prefs.simple,
        ),
        (selected, unread, active, picked),
        s.prefs.sidebar_theme.clone(),
        channel.mentions,
        huddle.as_ref().map(|huddle| huddle.people.clone()),
        s.pictures.changes() * u64::from(huddle.is_some()),
        (spot.clone(), dragged),
    );
    memo(format!("channel-{id}"), facts, || {
        let name = s.channel_name(id).to_string();
        let (font, mut color) = ink(s, selected, unread);
        // The mark of the section takes the place of the one of the open conversation.
        if selected && spot.as_ref().is_some_and(|spot| spot.over) {
            color = s.prefs.chrome().strong;
        }
        let status = channel.user.as_ref().and_then(|user| {
            let emoji = s.store().user(user)?.status_emoji.clone();
            (!emoji.is_empty()).then(|| body::emoji(s, &emoji, 14.0))
        });
        let tags = s.plugins.channel_tags(&channel);
        let spoken = match (unread, channel.mentions) {
            (_, 1..) => format!(", {}", ui::count(channel.mentions as usize, "mention")),
            (true, _) => ", unread".to_owned(),
            _ => String::new(),
        };
        let kind = match (channel.kind, channel.user.is_some()) {
            (ChannelKind::Im, true) if active => ", active",
            (ChannelKind::Im, true) => ", away",
            (ChannelKind::Private, _) => ", private channel",
            _ => "",
        };
        let spoken = format!("{name}{kind}{spoken}");
        let (open, menu) = (id.clone(), id.clone());
        let blur = if selected { 0.0 } else { blur_of(s, id).name };
        let line = match reveal_by(s).as_str() {
            _ if blur <= 0.0 => shell(s, selected),
            "channel" => shell(s, selected).hover_group(),
            "section" => shell(s, selected).hover_group_shared(format!("names-{section}")),
            // The whole list is one group.
            _ => shell(s, selected),
        };
        let line = match picked {
            Some(on) => line
                .pl(16.0)
                .role("checkbox")
                .checked(on)
                .child(pick_box(s, on).mr(8.0)),
            None if selected => line.pl(22.0).role("link").current(rune::Current::Page),
            None => line.pl(22.0).role("link"),
        };
        let ghosted = id.clone();
        let line = line
            .label(spoken)
            .on_press(
                move |s: &mut State, tx: &mut Tx| match &mut s.sidebar.picked {
                    Some(picked) => {
                        if !picked.remove(&open) {
                            picked.insert(open.clone());
                        }
                    }
                    None => s.open_channel(&open, tx),
                },
            )
            .drag_payload(Moved(id.clone()))
            .on_payload_drag_start(|s: &mut State, payload: &rune::DragPayload, _: &mut Tx| {
                let moved = payload.downcast_ref::<Moved>();
                s.sidebar.dragging = moved.map(|moved| moved.0.clone());
            })
            .on_payload_drag_end(|s: &mut State, _, _: &mut Tx| {
                let ui = &mut s.sidebar;
                (ui.dragging, ui.over, ui.edge) = (None, None, None);
                s.split_over = false;
            })
            .drag_preview(move |s: &State| ghost(s, &ghosted))
            .drag_preview_opacity(0.85)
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
                    .child(blurred(
                        text(name).font(font).color(color).shrink().truncate(),
                        blur,
                    ))
                    .children(status)
                    .children(tags.iter().map(ui::tag)),
            )
            .children(draft.then(|| Icon::Edit.el(14.0, color)))
            .children(huddle.map(|huddle| crate::huddle::sidebar_mark(s, &huddle, selected)))
            .children((channel.mentions > 0).then(|| ui::badge(s, channel.mentions)));
        let Some(spot) = spot else {
            return line;
        };
        let over = spot.over;
        let line = spot.dress(s, line);
        if dragged {
            line.fill(s.prefs.chrome().hover()).opacity(0.5)
        } else if selected && over {
            line.fill(rune::Color::TRANSPARENT)
        } else {
            line
        }
    })
}
