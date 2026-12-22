//! What surrounds the pages: the bar at the top with the search field, the rail of tabs, and the
//! menus that open from them.

use rune::{Align, Cursor, Cx, El, Side, SurfaceFit, Tx, col, el, row, spacer, text};
use taut_slack::engine::Cmd;

use crate::icons::Icon;
use crate::overlay::Overlay;
use crate::state::{Page, State, Tab};
use crate::{directory, keys, settings, sidebar, sign_in, switcher, theme, ui};

pub const TOP: f32 = 40.0;
pub const RAIL: f32 = 71.0;

// ---- the bar at the top ----

pub fn top(s: &State, cx: &Cx<State>) -> El {
    let arrow = |key: &'static str, label: &str, icon: Icon, forward: bool| {
        let button = small_button(s, key, label, icon).help_keys([keys::name(if forward {
            "]"
        } else {
            "["
        })]);
        if s.can_travel(forward) {
            button.on_press(move |s: &mut State, tx: &mut Tx| s.travel(forward, tx))
        } else {
            button.disabled(true).opacity(0.5)
        }
    };
    let team = s.store().team.name.clone();
    let chrome = s.prefs.chrome();
    let query = match s.page {
        Page::Search => s.search.query().to_owned(),
        _ => String::new(),
    };
    let label = if query.is_empty() {
        format!("Search {team}")
    } else {
        query.clone()
    };
    let field = row()
        .key("top-search")
        .role("button")
        .label(format!("Search {team}"))
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Text)
        .grow(1.0)
        .shrink()
        .h(28.0)
        .pl(11.0)
        .pr(6.0)
        .gap(8.0)
        .center_y()
        .radius(6.0)
        .fill(chrome.plate(0.3))
        .hover_fill(chrome.plate(0.38))
        .on_press({
            let query = query.clone();
            move |s: &mut State, tx: &mut Tx| switcher::open_search(s, &query, tx)
        })
        .child(Icon::Search.el(16.0, chrome.plate(0.8)))
        .child(
            text(label)
                .font(theme::LABEL)
                .color(chrome.on_window)
                .grow(1.0)
                .shrink()
                .truncate(),
        )
        .children((!query.is_empty()).then(|| {
            small_button(s, "clear-search", "Clear the search", Icon::Close)
                .size(20.0, 20.0)
                .on_press(|s: &mut State, tx: &mut Tx| s.travel(false, tx))
        }));
    // The field begins where the page does, as in Slack.
    let left = if sidebar::is_docked(s) {
        RAIL + sidebar::width(s) - 1.0
    } else {
        160.0
    };
    let room = cx.window_width() - left;
    row()
        .key("top-bar")
        .w_full()
        .h(TOP)
        .center_y()
        .window_drag()
        .child(
            row()
                .w(left)
                .pl(8.0)
                .pr(6.0)
                .gap(2.0)
                .center_y()
                .children(toggle_button(s))
                .child(spacer())
                .child(arrow("back", "Back in history", Icon::ArrowLeft, false))
                .child(arrow(
                    "forward",
                    "Forward in history",
                    Icon::ArrowRight,
                    true,
                ))
                .child(
                    small_button(s, "history", "History", Icon::Clock)
                        .expanded(matches!(s.overlay, Some(Overlay::History)))
                        .on_press(|s: &mut State| s.overlay = Some(Overlay::History)),
                ),
        )
        .child(row().w((room * 0.642).min(732.0)).child(field))
        .child(spacer())
        .child(
            small_button(s, "help", "Keyboard shortcuts", Icon::Help)
                .mr(7.0)
                .help_keys([keys::name("/")])
                .on_press(|s: &mut State| s.overlay = Some(Overlay::Shortcuts)),
        )
}

fn toggle_button(s: &State) -> Option<El> {
    (!sidebar::is_docked(s)).then(|| {
        small_button(s, "show-sidebar", "Show the sidebar", Icon::Sidebar)
            .help_keys([keys::name("Shift+D")])
            .on_press(sidebar::toggle)
    })
}

fn small_button(s: &State, key: &'static str, label: &str, icon: Icon) -> El {
    let chrome = s.prefs.chrome();
    let (size, color) = match icon {
        Icon::Clock | Icon::Help => (20.0, chrome.on_window),
        _ => (18.0, chrome.plate(0.8)),
    };
    ui::plain_button(key, label)
        .size(30.0, 28.0)
        .hover_fill(chrome.plate(0.1))
        .press_fill(chrome.plate(0.2))
        .child(icon.el(size, color))
}

// ---- the rail ----

pub fn rail(s: &State) -> El {
    let (team, me) = {
        let store = s.store();
        (store.team.clone(), store.me.clone())
    };
    let chrome = s.prefs.chrome();
    let counts = sidebar::waiting(s);
    let tab = |key: &'static str,
               label: &'static str,
               tab: Tab,
               icons: [Icon; 2],
               count: u32,
               dot: bool| {
        let here = s.tab == tab;
        let icon = icons[usize::from(here)];
        let button = tab_button(s, key, label, icon, here);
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
                    .pin(Some(35.0), Some(-4.0), None, None),
            )
        } else {
            dot.then(|| {
                el().size(6.0, 6.0).radius(3.0).fill(chrome.badge).pin(
                    Some(35.0),
                    Some(4.0),
                    None,
                    None,
                )
            })
        };
        button
            .children(mark)
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_tab(tab, tx))
    };
    let name = team.name.clone();
    col()
        .key("rail")
        .role("navigation")
        .label("Tabs")
        .w(RAIL - 1.0)
        .mr(1.0)
        .h_full()
        .pt(8.0)
        .pb(20.0)
        .items_center()
        .child(
            el().key("switch-workspace")
                .role("button")
                .label(format!("{name}, switch workspaces"))
                .help(name.clone())
                .help_side(Side::Right)
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .size(36.0, 36.0)
                .mb(26.0)
                .on_press(|s: &mut State| s.overlay = Some(Overlay::Switch))
                .child(workspace_icon(s, &name, team.icon.as_deref(), 36.0)),
        )
        .child(tab(
            "tab-home",
            "Home",
            Tab::Home,
            [Icon::Home, Icon::HomeFilled],
            0,
            counts.channels,
        ))
        .child(tab(
            "tab-dms",
            "DMs",
            Tab::Dms,
            [Icon::Dms, Icon::DmsFilled],
            counts.direct,
            false,
        ))
        .child(tab(
            "tab-activity",
            "Activity",
            Tab::Activity,
            [Icon::Bell, Icon::BellFilled],
            0,
            s.activity.is_unread(),
        ))
        .child(tab(
            "tab-files",
            "Files",
            Tab::Files,
            [Icon::Files, Icon::FilesFilled],
            0,
            false,
        ))
        .child(tab(
            "tab-later",
            "Later",
            Tab::Later,
            [Icon::Later, Icon::LaterFilled],
            0,
            false,
        ))
        .child(
            tab_button(
                s,
                "tab-more",
                "More",
                Icon::Dots,
                matches!(s.overlay, Some(Overlay::More)),
            )
            .on_press(|s: &mut State| s.overlay = Some(Overlay::More)),
        )
        .child(spacer())
        .child(
            el().key("create")
                .role("button")
                .label("Create new")
                .help("Create new")
                .help_side(Side::Right)
                .expanded(matches!(s.overlay, Some(Overlay::Create)))
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .size(36.0, 36.0)
                .center()
                .radius(18.0)
                .mb(16.0)
                .fill(chrome.plate(0.25))
                .hover_fill(chrome.plate(0.35))
                .on_press(|s: &mut State| s.overlay = Some(Overlay::Create))
                .child(Icon::Plus.el(20.0, chrome.plate(0.8))),
        )
        .child(
            el().key("me")
                .role("button")
                .label("Your profile and settings")
                .help(s.user_name(&me).to_string())
                .help_side(Side::Right)
                .expanded(matches!(s.overlay, Some(Overlay::Account)))
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .size(36.0, 36.0)
                .on_press(|s: &mut State| s.overlay = Some(Overlay::Account))
                .child(ui::avatar_on(s, &me, 36.0, chrome.on_window)),
        )
}

fn tab_button(s: &State, key: &'static str, label: &'static str, icon: Icon, here: bool) -> El {
    let chrome = s.prefs.chrome();
    let plate = el()
        .size(36.0, 36.0)
        .center()
        .radius(8.0)
        .group_fill(chrome.plate(if here { 0.28 } else { 0.16 }))
        .child(icon.el(20.0, chrome.on_window).group_scale(1.1));
    col()
        .key(key)
        .role("tab")
        .label(label)
        .focus_selected(here)
        .hover_group()
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w(52.0)
        .h(68.0)
        .gap(3.0)
        .items_center()
        .child(if here {
            plate.fill(chrome.plate(0.25))
        } else {
            plate
        })
        .child(text(label).font(theme::TINY_BOLD).color(chrome.on_window))
}

pub fn workspace_icon(s: &State, name: &str, url: Option<&str>, size: f32) -> El {
    let square = el().size(size, size).radius(size * 0.22);
    match url.and_then(|url| s.pictures.get(url)) {
        Some(image) => square.pixels_fit(image.pixels(), SurfaceFit::Fill),
        None => {
            let letters: String = name
                .split_whitespace()
                .take(2)
                .filter_map(|word| word.chars().next())
                .collect();
            square.fill(theme::hex(0xab_ab_ad)).center().child(
                text(letters)
                    .font(if size > 30.0 {
                        theme::TITLE
                    } else {
                        theme::LABEL_BOLD
                    })
                    .color(theme::hex(0x1d_1c_1d)),
            )
        }
    }
}

// ---- menus ----

/// Every workspace the user signed in to.
pub fn switch_menu(s: &State) -> El {
    let open = s.store().team.id.clone();
    let mut menu = ui::popover(
        "workspaces",
        "Workspaces",
        "switch-workspace",
        Side::Right,
        Align::Start,
    )
    .w(320.0);
    let known = s.workspaces.list.iter();
    let mut list: Vec<_> = known
        .map(|w| (w.id.clone(), w.name.clone(), w.icon.clone()))
        .collect();
    if s.workspaces.get(&open).is_none() {
        let team = s.store().team.clone();
        list.insert(0, (open.clone(), team.name, team.icon));
    }
    for (at, (id, name, icon)) in list.into_iter().enumerate() {
        let here = id == open;
        let detail = if here {
            let domain = s.store().team.domain.clone();
            if domain.is_empty() {
                "Open now".to_owned()
            } else {
                format!("{domain}.slack.com")
            }
        } else {
            keys::name(&(at + 1).to_string())
        };
        menu = menu.child(
            row()
                .key(format!("workspace-{id}"))
                .role("menuitemradio")
                .label(name.clone())
                .focus_selected(here)
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .w_full()
                .h(56.0)
                .px(16.0)
                .gap(12.0)
                .center_y()
                .focus_highlight(theme::hover())
                .on_press(move |s: &mut State| {
                    s.overlay = None;
                    if s.store().team.id != id {
                        s.open_workspace(&id);
                    }
                })
                .child(workspace_icon(s, &name, icon.as_deref(), 36.0))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .child(
                            text(name)
                                .font(theme::BODY_BOLD)
                                .color(theme::text())
                                .shrink()
                                .truncate(),
                        )
                        .child(text(detail).font(theme::LABEL).color(theme::muted())),
                )
                .children(here.then(|| Icon::Check.el(18.0, theme::muted()))),
        );
    }
    menu.child(ui::separator()).child(
        ui::menu_item("add-workspace", Some(Icon::Plus), "Add a workspace").on_press(
            |s: &mut State| {
                s.overlay = None;
                s.sign_in = sign_in::Ui::more();
            },
        ),
    )
}

/// The menu under the workspace's name in the sidebar.
pub fn workspace_menu(s: &State) -> El {
    let team = s.store().team.clone();
    let name = team.name.clone();
    let saved = s.workspaces.get(&team.id).is_some();
    let address = if team.domain.is_empty() {
        "On this computer".to_owned()
    } else {
        format!("{}.slack.com", team.domain)
    };
    let id = team.id.clone();
    ui::popover(
        "workspace-menu",
        &name,
        "workspace",
        Side::Bottom,
        Align::Start,
    )
    .w(300.0)
    .child(
        row()
            .px(20.0)
            .py(8.0)
            .gap(12.0)
            .center_y()
            .child(workspace_icon(s, &name, team.icon.as_deref(), 36.0))
            .child(
                col()
                    .shrink()
                    .child(
                        text(name.clone())
                            .font(theme::NAME)
                            .color(theme::text())
                            .truncate(),
                    )
                    .child(
                        text(address)
                            .font(theme::LABEL)
                            .color(theme::muted())
                            .truncate(),
                    ),
            ),
    )
    .child(ui::separator())
    .child(
        ui::menu_item("preferences", None, "Preferences")
            .child(ui::menu_keys(&keys::name(",")))
            .on_press(|s: &mut State| settings::open(s, "")),
    )
    .child(
        ui::menu_item("browse-channels", None, "Browse channels")
            .child(ui::menu_keys(&keys::name("Shift+L")))
            .on_press(|s: &mut State, tx: &mut Tx| {
                s.overlay = None;
                directory::open(s, tx);
            }),
    )
    .child(ui::separator())
    .child(
        ui::menu_item("add-workspace", None, "Sign in to another workspace").on_press(
            |s: &mut State| {
                s.overlay = None;
                s.sign_in = sign_in::Ui::more();
            },
        ),
    )
    .children(saved.then(|| {
        ui::menu_item(
            "remove-workspace",
            None,
            &format!("Remove {name} from Taut"),
        )
        .on_press(move |s: &mut State| {
            s.overlay = None;
            s.forget_workspace(&id);
        })
    }))
}

/// The menu of the user's own picture.
pub fn account_menu(s: &State) -> El {
    let me = s.store().me.clone();
    let active = s.store().is_active(&me);
    let name = s.user_name(&me).to_string();
    let status = s
        .store()
        .user(&me)
        .map(|user| (user.status_emoji.clone(), user.status_text.clone()));
    let (emoji, status) = status.unwrap_or_default();
    let status_row = row()
        .key("status")
        .role("menuitem")
        .label("Update your status")
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .mx(20.0)
        .my(8.0)
        .h(36.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .radius(8.0)
        .border(1.0, theme::edge())
        .hover_fill(theme::hover())
        .on_press(|s: &mut State, tx: &mut Tx| s.edit_status(tx))
        .child(if emoji.is_empty() {
            Icon::Smile.el(18.0, theme::muted())
        } else {
            crate::messages::body::emoji(s, &emoji, 18.0)
        })
        .child(
            text(if status.is_empty() {
                "Update your status".to_owned()
            } else {
                status
            })
            .font(theme::BODY)
            .color(theme::muted())
            .shrink()
            .truncate(),
        );
    let profile = me.clone();
    ui::popover(
        "account",
        "Your profile and settings",
        "me",
        Side::Right,
        Align::End,
    )
    .w(300.0)
    .child(
        row()
            .px(20.0)
            .pt(8.0)
            .gap(12.0)
            .center_y()
            .child(ui::avatar(
                &s.pictures,
                s.store().user(&me).map(|user| &**user),
                36.0,
            ))
            .child(
                col()
                    .shrink()
                    .child(text(name).font(theme::NAME).color(theme::text()).truncate())
                    .child(
                        row()
                            .gap(6.0)
                            .center_y()
                            .child(ui::presence_dot(active, 9.0))
                            .child(
                                text(if active { "Active" } else { "Away" })
                                    .font(theme::LABEL)
                                    .color(theme::muted()),
                            ),
                    ),
            ),
    )
    .child(status_row)
    .child(
        ui::menu_item(
            "presence",
            None,
            if active {
                "Set yourself as away"
            } else {
                "Set yourself as active"
            },
        )
        .on_press(move |s: &mut State| {
            s.overlay = None;
            s.send(Cmd::SetAway(active));
        }),
    )
    .child(
        ui::menu_item(
            "pause",
            None,
            if s.prefs.notifications {
                "Pause notifications"
            } else {
                "Resume notifications"
            },
        )
        .on_press(|s: &mut State| {
            s.overlay = None;
            s.prefs.notifications = !s.prefs.notifications;
        }),
    )
    .child(ui::separator())
    .child(
        ui::menu_item("profile", None, "Profile").on_press(move |s: &mut State, tx: &mut Tx| {
            s.overlay = None;
            s.open_profile(&profile, tx);
        }),
    )
    .child(
        ui::menu_item("preferences", None, "Preferences")
            .child(ui::menu_keys(&keys::name(",")))
            .on_press(|s: &mut State| settings::open(s, "")),
    )
}

pub fn more_menu(_: &State) -> El {
    ui::popover("more", "More", "tab-more", Side::Right, Align::Start)
        .w(320.0)
        .child(
            big_item(
                "more-channels",
                Icon::Hash,
                "Channels",
                "Browse and join the channels of the workspace",
            )
            .on_press(|s: &mut State, tx: &mut Tx| {
                s.overlay = None;
                directory::open(s, tx);
            }),
        )
}

pub fn create_menu(_: &State) -> El {
    ui::popover("create-menu", "Create", "create", Side::Right, Align::End)
        .w(320.0)
        .child(
            text("Create")
                .font(theme::TITLE)
                .color(theme::text())
                .px(20.0)
                .pt(8.0)
                .pb(8.0),
        )
        .child(
            big_item(
                "create-message",
                Icon::Compose,
                "Message",
                "Start a conversation in a DM or channel",
            )
            .on_press(|s: &mut State, tx: &mut Tx| {
                s.overlay = None;
                crate::compose::open(s, tx);
            }),
        )
        .child(
            big_item(
                "create-channel",
                Icon::Hash,
                "Channel",
                "Start a group conversation by topic",
            )
            .on_press(|s: &mut State, tx: &mut Tx| {
                s.overlay = None;
                crate::create::open(s, tx);
            }),
        )
}

/// A menu item with an icon plate and a line that explains it.
pub fn big_item(key: &'static str, icon: Icon, title: &str, detail: &str) -> El {
    row()
        .key(key)
        .role("menuitem")
        .label(title)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .px(20.0)
        .py(8.0)
        .gap(12.0)
        .center_y()
        .focus_highlight(theme::hover())
        .child(
            el().size(36.0, 36.0)
                .radius(18.0)
                .center()
                .fill(theme::hover())
                .child(icon.el(18.0, theme::text())),
        )
        .child(
            col()
                .shrink()
                .child(text(title).font(theme::BODY_BOLD).color(theme::text()))
                .child(
                    text(detail)
                        .font(theme::LABEL)
                        .color(theme::muted())
                        .shrink()
                        .truncate(),
                ),
        )
}

/// The pages and conversations the user was in, newest first.
pub fn history_menu(s: &State) -> El {
    let menu = ui::popover(
        "history-menu",
        "Recent",
        "history",
        Side::Bottom,
        Align::Start,
    )
    .w(320.0)
    .child(
        text("Recent")
            .font(theme::LABEL_BOLD)
            .color(theme::muted())
            .px(20.0)
            .py(4.0),
    );
    let store = s.store();
    let recent = s.recent.iter().filter_map(|id| store.channel(id));
    menu.children(recent.take(12).map(|channel| {
        let id = channel.id.clone();
        ui::menu_row(format!("recent-{id}"), &s.channel_name(&id))
            .child(sidebar::channel_mark(s, channel, theme::muted()))
            .child(
                text(s.channel_name(&id).to_string())
                    .font(theme::BODY)
                    .color(theme::text())
                    .shrink()
                    .truncate(),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| {
                s.overlay = None;
                s.open_channel(&id, tx);
            })
    }))
}

/// The list of keyboard shortcuts.
pub fn shortcuts(_: &State) -> El {
    let group = |(title, list): (&'static str, Vec<(&'static str, String)>)| {
        col()
            .w_full()
            .pb(12.0)
            .child(text(title).font(theme::NAME).color(theme::text()).pb(6.0))
            .children(list.into_iter().map(|(label, keys)| {
                row()
                    .w_full()
                    .h(36.0)
                    .center_y()
                    .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
                    .child(
                        text(label)
                            .font(theme::BODY)
                            .color(theme::text())
                            .grow(1.0)
                            .shrink()
                            .truncate(),
                    )
                    .child(ui::keycap(&keys))
            }))
    };
    ui::dialog(
        "shortcuts",
        "Keyboard shortcuts",
        520.0,
        [
            ui::dialog_title("Keyboard shortcuts"),
            ui::scroller("shortcut-list")
                .px(28.0)
                .pb(20.0)
                .children(keys::list().into_iter().map(group)),
        ],
    )
}

/// Drags the edge between two panes. `width` is the pane's width now and `side` is 1 where the
/// pane lies left of the edge, else -1.
pub fn edge(
    key: &'static str,
    label: &str,
    side: f32,
    get: fn(&State) -> f32,
    set: fn(&mut State, f32),
) -> El {
    el().key(key)
        .role("separator")
        .label(label)
        .cursor(Cursor::ResizeColumn)
        .w(8.0)
        .h_full()
        .on_drag(move |s: &mut State, drag: &mut rune::Drag, tx: &mut Tx| {
            if drag.phase == rune::Phase::Down {
                drag.data = get(s);
            }
            tx.instant();
            set(s, drag.data + side * (drag.x - drag.start_x));
        })
}
