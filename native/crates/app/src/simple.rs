//! Slack's simplified layout: one part of the window at a time, with large targets. The tabs come
//! first, then the list of a tab, then a page. A line at the top leads back.

use rune::{Cursor, Cx, El, Tx, col, el, row, text};

use crate::icons::Icon;
use crate::overlay::{self, Overlay};
use crate::state::{Pane, State, Tab};
use crate::ui::{self, Look};
use crate::{chrome, settings, sidebar, theme};

/// The zoom levels that Slack offers, from -3 to 5.
pub const ZOOMS: [(i8, f32); 9] = [
    (-3, 0.7),
    (-2, 0.8),
    (-1, 0.9),
    (0, 1.0),
    (1, 1.1),
    (2, 1.25),
    (3, 1.5),
    (4, 1.75),
    (5, 2.0),
];

pub fn zoom(s: &State) -> f32 {
    let known = ZOOMS.iter().find(|(level, _)| *level == s.prefs.zoom);
    known.map_or(1.0, |(_, factor)| *factor)
}

/// Changes the zoom by some levels. Zero goes back to the usual size.
pub fn zoom_by(s: &mut State, levels: i8) {
    s.prefs.zoom = match levels {
        0 => 0,
        levels => (s.prefs.zoom + levels).clamp(-3, 5),
    };
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Level {
    #[default]
    Tabs,
    List,
    Page,
}

#[derive(Default)]
pub struct Ui {
    level: Level,
    /// How many pages the user opened from other pages, without the list.
    deep: usize,
    step: usize,
}

pub fn start(s: &mut State, tx: &mut Tx) {
    s.prefs.simple = true;
    s.simple = Ui::default();
    tx.instant();
    s.pane = None;
    s.moved();
    s.overlay = Some(Overlay::Simple);
}

pub fn stop(s: &mut State, tx: &mut Tx) {
    tx.instant();
    s.prefs.simple = false;
}

/// Goes to the list of tabs.
pub fn home(s: &mut State, tx: &mut Tx) {
    show(s, Level::Tabs, tx);
}

fn show(s: &mut State, level: Level, tx: &mut Tx) {
    tx.instant();
    s.pane = None;
    s.simple.level = level;
    s.simple.deep = 0;
    s.moved();
}

/// A page opens.
pub fn page_opened(s: &mut State, other: bool) {
    if s.simple.level == Level::Page {
        s.simple.deep += usize::from(other);
    } else {
        s.simple.deep = 0;
    }
    s.simple.level = Level::Page;
}

/// A tab opens.
pub fn tab_opened(s: &mut State) {
    s.pane = None;
    s.simple.level = Level::List;
    s.simple.deep = 0;
}

/// Goes back by one step: out of a side pane, to the page before, to the list, to the tabs.
pub fn back(s: &mut State, tx: &mut Tx) {
    if s.pane.is_some() {
        return s.open_pane(None, tx);
    }
    match s.simple.level {
        Level::Page if s.simple.deep > 0 && s.can_travel(false) => {
            let deep = s.simple.deep - 1;
            s.travel(false, tx);
            s.simple.deep = deep;
        }
        Level::Page => show(s, Level::List, tx),
        Level::List => show(s, Level::Tabs, tx),
        Level::Tabs => {}
    }
}

pub fn can_go_back(s: &State) -> bool {
    s.pane.is_some() || s.simple.level != Level::Tabs
}

/// Whether the messages of the open page are on the screen.
pub fn shows_page(s: &State) -> bool {
    !s.prefs.simple || s.simple.level == Level::Page && s.pane.is_none()
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    s.card_width[0].set(cx.window_width());
    let chrome = s.prefs.chrome();
    let (content, fill) = match (&s.pane, s.simple.level) {
        (Some(pane), _) => (crate::view::pane(s, pane, cx), theme::bg()),
        (None, Level::Tabs) => (tabs(s), chrome.sidebar),
        (None, Level::List) => (sidebar::view(s), chrome.sidebar),
        (None, Level::Page) => (crate::view::page(s, cx), theme::bg()),
    };
    let panel = row()
        .key("panes")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(fill)
        .child(content.w_full());
    col()
        .key("shell")
        .w_full()
        .h_full()
        .min_h(0.0)
        .px(40.0)
        .pb(4.0)
        .child(top(s))
        .children((s.simple.level != Level::Tabs || s.pane.is_some()).then(|| crumbs(s)))
        .child(panel)
        .children(crate::huddle::bar(s))
}

/// The bar at the top.
fn top(s: &State) -> El {
    let chrome = s.prefs.chrome();
    let button = |key: &'static str, label: &'static str, icon: Icon| {
        ui::plain_button(key, label)
            .size(32.0, 28.0)
            .radius(4.0)
            .fill(chrome.plate(0.3))
            .hover_fill(chrome.plate(0.38))
            .child(icon.el(18.0, chrome.on_window))
    };
    let back = button("back", "Back in history", Icon::ArrowLeft);
    let back = if can_go_back(s) {
        back.on_press(back_pressed)
    } else {
        back.disabled(true).opacity(0.5)
    };
    let forward = button("forward", "Forward in history", Icon::ArrowRight);
    let forward = if s.can_travel(true) {
        forward.on_press(|s: &mut State, tx: &mut Tx| s.travel(true, tx))
    } else {
        forward.disabled(true).opacity(0.5)
    };
    let me = s.store().me.clone();
    row()
        .key("top-bar")
        .w_full()
        .h(chrome::TOP)
        .gap(6.0)
        .center_y()
        .window_drag()
        .child(back)
        .child(forward)
        .child(
            button("history", "History", Icon::Clock)
                .expanded(matches!(s.overlay, Some(Overlay::History)))
                .on_press(|s: &mut State| s.overlay = Some(Overlay::History)),
        )
        .child(chrome::search_field(s).ml(2.0).mr(2.0))
        .children(crate::update::button(s))
        .child(
            el().key("me")
                .role("button")
                .label("Your profile and settings")
                .help(s.user_name(&me).to_string())
                .expanded(crate::menus::is_open(s, "me"))
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .size(28.0, 28.0)
                .on_press(chrome::open_account_menu)
                .child(ui::avatar_on(
                    s,
                    &me,
                    28.0,
                    [chrome.presence, chrome.on_window],
                )),
        )
        .child(button("create", "Create new", Icon::Plus).on_press(chrome::open_create_menu))
        .child(button("help", "Help", Icon::Help).on_press(crate::help::toggle))
        .child(button("exit-simple", "Exit Simplified layout mode", Icon::Exit).on_press(stop))
}

fn back_pressed(s: &mut State, tx: &mut Tx) {
    back(s, tx);
}

/// Where the user is, as links that lead back.
fn crumbs(s: &State) -> El {
    let chrome = s.prefs.chrome();
    let waiting = sidebar::waiting(s);
    let link = |key: &'static str, label: String, here: bool| {
        let line = if here { 0.0 } else { 0.7 };
        el().key(key)
            .role("link")
            .label(label.clone())
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .shrink()
            .border_sides([0.0, 0.0, 1.0, 0.0], chrome.plate(line))
            .hover_border(chrome.on_window)
            .child(
                text(label)
                    .font(if here { theme::BODY_BOLD } else { theme::BODY })
                    .color(chrome.on_window)
                    .shrink()
                    .truncate(),
            )
    };
    let arrow = || Icon::Right.el(14.0, chrome.on_window);
    let level = s.simple.level;
    let team = s.store().team.name.clone();
    let count = waiting.direct + s.activity.count(false);
    let mut line = row()
        .key("breadcrumbs")
        .role("navigation")
        .label("Breadcrumbs")
        .w_full()
        .h(32.0)
        .px(12.0)
        .pb(4.0)
        .gap(6.0)
        .center_y()
        .child(link("crumb-tabs", team, false).on_press(home))
        .children((count > 0).then(|| {
            row()
                .h(16.0)
                .min_w(16.0)
                .px(5.0)
                .radius(8.0)
                .center()
                .fill(chrome.badge)
                .child(
                    text(count.to_string())
                        .font(theme::TINY_BOLD)
                        .color(chrome.on_badge),
                )
        }))
        .child(arrow())
        .child(
            link(
                "crumb-list",
                tab_name(s.tab).to_owned(),
                level == Level::List,
            )
            .on_press(|s: &mut State, tx: &mut Tx| show(s, Level::List, tx)),
        );
    if level == Level::Page {
        let name = s.page_name();
        line = line.child(arrow()).child(
            link("crumb-page", name, s.pane.is_none())
                .on_press(|s: &mut State, tx: &mut Tx| s.open_pane(None, tx)),
        );
    }
    if let Some(pane) = &s.pane {
        let name = match pane {
            Pane::Thread { .. } => "Thread",
            Pane::Channel(_) => "Conversation",
            Pane::Profile(_) => "Profile",
            Pane::Group(_) => "User group",
            Pane::Canvas(_) => "Canvas",
            Pane::Shortcuts => "Keyboard shortcuts",
            Pane::Help => "Help",
            Pane::Comments(_) => "Comments",
            Pane::Versions(_) | Pane::Edits { .. } => "History",
            Pane::Item { .. } => "Item",
            Pane::List(_) => "List",
        };
        line = line
            .child(arrow())
            .child(link("crumb-pane", name.to_owned(), true));
    }
    line
}

fn tab_name(tab: Tab) -> &'static str {
    match tab {
        Tab::Home => "Home",
        Tab::Dms => "DMs",
        Tab::Activity => "Activity",
        Tab::Files => "Files",
        Tab::Tools => "Tools",
        Tab::Later => "Later",
    }
}

/// The first part: every tab as a large button.
fn tabs(s: &State) -> El {
    let chrome = s.prefs.chrome();
    let counts = sidebar::waiting(s);
    let team = s.store().team.clone();
    let threads = s
        .store()
        .pref_on("activity_include_threads_in_badge_count", false);
    let face = |key: &'static str, label: &'static str, icon: Icon, count: u32, dot: bool| {
        let mark = if count > 0 {
            Some(
                el().size(16.0, 16.0)
                    .radius(8.0)
                    .center()
                    .fill(chrome.badge)
                    .child(
                        text(if count > 9 {
                            "9+".to_owned()
                        } else {
                            count.to_string()
                        })
                        .font(theme::TINY_BOLD)
                        .color(chrome.on_badge),
                    )
                    .pin(None, Some(-4.0), Some(-4.0), None),
            )
        } else {
            dot.then(|| {
                el().size(8.0, 8.0).radius(4.0).fill(chrome.badge).pin(
                    None,
                    Some(0.0),
                    Some(0.0),
                    None,
                )
            })
        };
        let tile = el()
            .size(36.0, 36.0)
            .center()
            .radius(8.0)
            .fill(chrome.plate(0.25))
            .child(icon.el(20.0, chrome.on_window))
            .children(mark);
        plate(s)
            .key(key)
            .role("tab")
            .label(label)
            .h(62.0)
            .px(16.0)
            .gap(12.0)
            .radius(12.0)
            .child(tile)
            .child(
                text(label)
                    .font(if count > 0 || dot {
                        theme::HEADING
                    } else {
                        theme::HEADING_PLAIN
                    })
                    .color(chrome.on_window),
            )
    };
    let tab = |key, label, tab: Tab, icon, count, dot| {
        face(key, label, icon, count, dot)
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_tab(tab, tx))
    };
    let shows = |name| settings::shows_tab(s, name);
    let active = s.activity.is_unread();
    col()
        .key("simple-tabs")
        .role("navigation")
        .label("Tabs")
        .w_full()
        .h_full()
        .min_h(0.0)
        .scroll(rune::ScrollSpec {
            stick_bottom: false,
        })
        .child(
            col()
                .w_full()
                .px(20.0)
                .pt(6.0)
                .pb(20.0)
                .gap(8.0)
                .child(
                    row()
                        .key("switch-workspace")
                        .role("button")
                        .label(format!("{}, switch workspaces", team.name))
                        .focusable(true)
                        .press_on_return()
                        .cursor(Cursor::Pointer)
                        .h(50.0)
                        .px(10.0)
                        .mx(8.0)
                        .mb(5.0)
                        .gap(10.0)
                        .center_y()
                        .radius(8.0)
                        .hover_fill(chrome.hover())
                        .on_press(|s: &mut State| s.overlay = Some(Overlay::Switch))
                        .child(chrome::workspace_icon(
                            s,
                            &team.name,
                            team.icon.as_deref(),
                            36.0,
                        ))
                        .child(
                            text(team.name.clone())
                                .role("heading")
                                .font(theme::HEADING)
                                .color(chrome.strong)
                                .shrink()
                                .truncate(),
                        ),
                )
                .child(tab(
                    "tab-home",
                    "Home",
                    Tab::Home,
                    Icon::Home,
                    0,
                    counts.channels,
                ))
                .children(
                    shows("dms")
                        .then(|| tab("tab-dms", "DMs", Tab::Dms, Icon::Dms, counts.direct, false)),
                )
                .child(tab(
                    "tab-activity",
                    "Activity",
                    Tab::Activity,
                    Icon::Bell,
                    s.activity.count(threads),
                    active,
                ))
                .children(
                    shows("unified-files")
                        .then(|| tab("tab-files", "Files", Tab::Files, Icon::Files, 0, false)),
                )
                .child(tab("tab-later", "Later", Tab::Later, Icon::Later, 0, false))
                .child(
                    face("tab-more", "More", Icon::Dots, 0, false).on_press(chrome::open_more_menu),
                ),
        )
}

/// A wide button on the sidebar's colour.
pub fn plate(s: &State) -> El {
    let chrome = s.prefs.chrome();
    row()
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .center_y()
        .fill(theme::alpha(chrome.on_window, 0.17))
        .hover_fill(theme::alpha(chrome.on_window, 0.25))
        .border(1.0, theme::alpha(chrome.on_window, 0.2))
}

/// The three steps after the user turns the layout on.
pub fn tour(s: &State) -> El {
    let next = |label: &'static str| {
        ui::button("tour-next", label, Look::Primary)
            .default_button()
            .on_press(|s: &mut State, tx: &mut Tx| {
                if s.simple.step == 2 {
                    overlay::close(s, tx);
                } else {
                    s.simple.step += 1;
                }
            })
    };
    let before = || {
        ui::button("tour-back", "Go Back", Look::Plain).on_press(|s: &mut State| s.simple.step -= 1)
    };
    let words = |words: &'static str| {
        text(words)
            .font(theme::BODY)
            .color(theme::body())
            .w_full()
            .wrap()
    };
    let (title, body, buttons) = match s.simple.step {
        0 => (
            "Welcome to Simplified layout mode",
            vec![
                picture(),
                words(
                    "Simplified layout mode helps you focus by showing one section of Slack at a time. You choose the size of click targets and how message actions are displayed.",
                ),
            ],
            vec![next("Next")],
        ),
        1 => (
            "Let’s set your zoom level:",
            zooms(s, 3),
            vec![before(), next("Next")],
        ),
        _ => (
            "Choose how to display message actions",
            vec![actions(s)],
            vec![before(), next("Done")],
        ),
    };
    ui::modal("simple-tour", title, 520.0, body, buttons, overlay::close)
}

/// A choice for each zoom level.
pub fn zooms(s: &State, usual: i8) -> Vec<El> {
    let option = |(level, factor): (i8, f32)| {
        let percent = (factor * 100.0).round();
        let label = if level == usual {
            format!("*{percent}%* Default")
        } else {
            format!("{percent}%")
        };
        settings::option(
            format!("zoom-{level}"),
            &label,
            "",
            s.prefs.zoom == level,
            true,
        )
        .on_press(move |s: &mut State| s.prefs.zoom = level)
    };
    ZOOMS.into_iter().map(option).collect()
}

/// Whether the actions of a message wait behind one button.
pub fn actions(s: &State) -> El {
    let option = |key, label, note, hover: bool| {
        let on = s.prefs.simple_hover == hover;
        settings::option(key, label, note, on, true)
            .on_press(move |s: &mut State| s.prefs.simple_hover = hover)
    };
    col()
        .w_full()
        .gap(6.0)
        .child(option(
            "actions-menu",
            "Always show collapsed menu",
            "Doesn’t support one click reactions",
            false,
        ))
        .child(option(
            "actions-hover",
            "Show full action menu on hover only",
            "Supports one click reaction",
            true,
        ))
}

/// Three large rows, for the first step.
fn picture() -> El {
    let line = |color: u32, width: f32| {
        row()
            .h(40.0)
            .w(260.0)
            .px(10.0)
            .gap(10.0)
            .center_y()
            .radius(8.0)
            .fill(theme::hex(0xff_ff_ff))
            .child(el().size(24.0, 24.0).radius(6.0).fill(theme::hex(color)))
            .child(
                el().h(6.0)
                    .w(width)
                    .radius(3.0)
                    .fill(theme::hex(0xcf_d2_d8)),
            )
    };
    col()
        .w_full()
        .h(190.0)
        .center()
        .gap(10.0)
        .radius(8.0)
        .fill(theme::hex(0xdf_ee_fa))
        .child(line(0xf2_9c_a8, 170.0))
        .child(line(0x4f_b8_98, 120.0))
        .child(line(0xf0_c0_5c, 150.0))
}
