//! What surrounds the pages: the bar at the top with the search field, the rail of tabs, and the
//! menus that open from them.

use std::rc::Rc;

use ruck_slack::engine::Cmd;
use rune::{Align, Cursor, Cx, El, Side, SurfaceFit, Tx, col, el, row, spacer, text};

use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::overlay::{self, Confirm, Overlay};
use crate::persist::team_of;
use crate::state::{Page, State, Tab};
use crate::{
    builder, focus, invite, keys, menubar, notify, settings, sidebar, sign_in, switcher, theme, ui,
    update,
};
use ruck_plugins::{Entry, Place, Target};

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
    let field = search_field(s);
    let (left, wide) = search_place(s, cx);
    row()
        .key("top-bar")
        .role("banner")
        .label("Top bar")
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
                .children(menubar::button(s))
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
        .child(row().w(wide).child(field))
        .child(spacer())
        .children(update::button(s))
        .children(plugin_buttons(s))
        .child(crate::feedback::request_button(s))
        .child(crate::feedback::button(s))
        .children(crate::whats_new::button(s))
        .child(
            small_button(s, "help", "Help", Icon::Help)
                .mr(7.0)
                .on_press(crate::help::toggle),
        )
}

/// The field that opens the search.
pub fn search_field(s: &State) -> El {
    let team = s.store().team.name.clone();
    let chrome = s.prefs.chrome();
    let query = match s.page {
        Page::Search => s.search.query().to_owned(),
        _ => String::new(),
    };
    let label = if query.is_empty() {
        format!("Search {team}")
    } else {
        format!("Search: {query}")
    };
    row()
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
        .radius(4.0)
        .fill(chrome.plate(0.3))
        .hover_fill(chrome.plate(0.38))
        .on_press({
            let query = query.clone();
            move |s: &mut State, tx: &mut Tx| switcher::open_search(s, &query, tx)
        })
        .child(if query.is_empty() {
            Icon::Search.el(16.0, chrome.plate(0.8))
        } else {
            el().w(1.0)
        })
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
                .on_press(|s: &mut State, tx: &mut Tx| s.leave_page(tx))
        }))
}

/// Where the search field begins and how wide it is. As in Slack, it begins where the page does,
/// and a wide window has it in the middle.
pub fn search_place(s: &State, cx: &Cx<State>) -> (f32, f32) {
    const WIDEST: f32 = 1000.0;
    let window = cx.window_width();
    let left = if sidebar::is_docked(s) {
        RAIL + sidebar::width(s) - 1.0
    } else {
        176.0
    };
    let wide = (window - left - 78.0) * 2.0 / 3.0;
    if wide < WIDEST {
        (left, wide)
    } else {
        (left.max((window - WIDEST) / 2.0 - 1.0), WIDEST)
    }
}

fn plugin_buttons(s: &State) -> Vec<El> {
    let open = s.shared.open.borrow().clone();
    let entries = s.plugins.entries(Place::WindowButton, Target::Open(&open));
    let button = |(at, entry): (usize, Entry)| {
        let icon = entry.icon.as_deref().and_then(Icon::named);
        let button = ui::plain_button(format!("plugin-button-{at}"), &entry.label)
            .size(30.0, 28.0)
            .mr(4.0)
            .hover_fill(s.prefs.chrome().plate(0.1))
            .press_fill(s.prefs.chrome().plate(0.2))
            .checked(entry.active)
            .child(
                icon.unwrap_or(Icon::Bolt)
                    .el(20.0, s.prefs.chrome().on_window),
            );
        button.on_press(move |s: &mut State, tx: &mut Tx| {
            let open = s.shared.open.borrow().clone();
            let target = Target::Open(&open);
            s.plugins.run(&entry.plugin, &entry.item, target, tx);
        })
    };
    entries.into_iter().enumerate().map(button).collect()
}

fn toggle_button(s: &State) -> Option<El> {
    (!sidebar::is_docked(s)).then(|| {
        small_button(s, "show-sidebar", "Show the sidebar", Icon::Sidebar)
            .help_keys([keys::name("Shift+D")])
            .on_press(sidebar::toggle)
    })
}

pub fn small_button(s: &State, key: &'static str, label: &str, icon: Icon) -> El {
    let chrome = s.prefs.chrome();
    let (size, color) = match icon {
        Icon::Clock | Icon::Help | Icon::Bug | Icon::Megaphone => (20.0, chrome.on_window),
        Icon::ArrowLeft | Icon::ArrowRight => (18.0, chrome.on_window),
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
    let creates = menus::is_open(s, "create");
    let chrome = s.prefs.chrome();
    let counts = sidebar::waiting(s);
    let (compact, home_dot) = {
        let store = s.store();
        let compact = store.pref_on("ia4_compact_mode", false);
        (compact, store.pref_on("home_unread_dot", true))
    };
    let tab = |key: &'static str,
               label: &'static str,
               tab: Tab,
               icons: [Icon; 2],
               count: u32,
               dot: bool| {
        // As in Slack, the results of a search belong to no tab.
        let here = s.tab == tab && s.page != Page::Search;
        let icon = icons[usize::from(here)];
        let flash = (tab == Tab::Activity)
            .then(|| crate::activity::flash(s))
            .flatten();
        let spoken = match (count, dot) {
            (0, false) => label.to_owned(),
            (0, true) => format!("{label}, unread"),
            (count, _) => format!("{label}, {count} unread"),
        };
        let button = tab_button(s, key, label, icon, here, flash).label(spoken);
        // As in Slack, only the number of the direct messages is quieter in a tab that is not open.
        let (fill, ink) = if here || tab == Tab::Activity {
            (chrome.badge, chrome.on_badge)
        } else {
            (chrome.plate(0.25), chrome.on_window)
        };
        let mark = if theme::is_focus() && count > 0 {
            let dot = el().size(8.0, 8.0).radius(4.0).fill(fill);
            Some(dot.pin(Some(34.0), Some(1.0), None, None))
        } else if count > 0 && !compact {
            Some(
                el().size(16.0, 16.0)
                    .radius(8.0)
                    .center()
                    .fill(fill)
                    .child(
                        text(if count > 9 {
                            "9+".to_owned()
                        } else {
                            count.to_string()
                        })
                        .font(theme::TINY_BOLD)
                        .color(ink),
                    )
                    .a11y_hidden()
                    .pin(Some(35.0), Some(-4.0), None, None),
            )
        } else {
            (dot || count > 0).then(|| {
                el().size(6.0, 6.0)
                    .radius(3.0)
                    .fill(fill)
                    .pin(Some(35.0), Some(4.0), None, None)
            })
        };
        button
            .children(mark)
            .children(crate::peek::anchor(s, tab))
            .on_hover_change(move |s: &mut State, on, tx| crate::peek::hover(s, tab, on, tx))
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_tab(tab, tx))
    };
    let name = team.name.clone();
    let others = [(0.778, 6.0, 0.3), (0.889, 3.0, 0.45)];
    let others = others.into_iter().take(s.sides.len());
    let marks = s.side_marks();
    // The edge of the window cuts 3 points off, as in Slack.
    let elsewhere = if marks.mentions > 0 {
        let count = match marks.mentions {
            count @ 1..=99 => count.to_string(),
            _ => "99+".to_owned(),
        };
        Some(
            row()
                .h(16.0)
                .px(5.0)
                .corners([0.0, 8.0, 8.0, 0.0])
                .center()
                .fill(chrome.badge)
                .child(text(count).font(theme::TINY_BOLD).color(chrome.on_badge))
                .pin(Some(-20.0), Some(10.0), None, None),
        )
    } else {
        marks.unread.then(|| {
            el().size(8.0, 8.0)
                .corners([0.0, 4.0, 4.0, 0.0])
                .fill(chrome.strong)
                .pin(Some(-20.0), Some(14.0), None, None)
        })
    };
    let news = match (marks.mentions, marks.unread) {
        (0, false) => String::new(),
        (0, true) => ", new messages in others".to_owned(),
        (count, _) => format!(", {} in others", ui::count(count as usize, "mention")),
    };
    let mut shown = settings::rail(s);
    shown.retain(|one| settings::shows_tab(s, one));
    let tabs = col()
        .role("tablist")
        .label("Tabs")
        .focus_group()
        .no_focus_follows()
        .items_center()
        .children(shown.iter().map(|one| {
            let (count, dot) = match one.tab {
                Tab::Home => (0, counts.channels && home_dot),
                Tab::Dms => (counts.direct, false),
                Tab::Activity => (crate::activity::count(s), s.activity.is_unread()),
                Tab::Later => (crate::later::count(s), false),
                Tab::Files | Tab::Tools => (0, false),
            };
            tab(one.key, one.label, one.tab, one.icons, count, dot)
        }))
        .children(has_more(s).then(|| {
            let here = menus::is_open(s, "tab-more");
            tab_button(s, "tab-more", "More", Icon::Dots, here, None).on_press(open_more_menu)
        }));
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
                .label(format!("{name}, switch workspaces{news}"))
                .help(name.clone())
                .help_side(Side::Right)
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .size(36.0, 36.0)
                .mb(26.0)
                .on_press(|s: &mut State| s.overlay = Some(Overlay::Switch))
                .children(others.map(|(scale, down, shade)| {
                    // The other workspaces look out from under the open one.
                    let side = 36.0 * scale;
                    let (left, top) = ((36.0 - side) / 2.0, 36.0 - side + down);
                    el().size(side, side)
                        .radius(6.0)
                        .fill(chrome.plate(shade))
                        .pin(Some(left), Some(top), None, None)
                }))
                .child(workspace_icon(s, &name, team.icon.as_deref(), 36.0).pin(
                    Some(0.0),
                    Some(0.0),
                    None,
                    None,
                ))
                .children(elsewhere),
        )
        .child(tabs)
        .child(spacer())
        .child(
            el().key("create")
                .role("button")
                .label("Create new")
                .help("Create new")
                .help_side(Side::Right)
                .expanded(creates)
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .size(36.0, 36.0)
                .center()
                .radius(18.0)
                .mb(16.0)
                .fill(chrome.plate(if creates { 0.85 } else { 0.25 }))
                .hover_fill(chrome.plate(if creates { 0.85 } else { 0.35 }))
                .on_press(open_create_menu)
                .child(if creates {
                    Icon::Close.el(18.0, chrome.window)
                } else {
                    Icon::Plus.el(20.0, chrome.plate(0.8))
                }),
        )
        .child(focus::button(s))
        .child(
            el().key("me")
                .role("button")
                .label("Your profile and settings")
                .help(s.user_name(&me).to_string())
                .help_side(Side::Right)
                .expanded(menus::is_open(s, "me"))
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .size(36.0, 36.0)
                .on_press(open_account_menu)
                .child(ui::avatar_on(
                    s,
                    &me,
                    36.0,
                    [chrome.presence, chrome.on_window],
                )),
        )
}

fn tab_button(
    s: &State,
    key: &'static str,
    label: &'static str,
    icon: Icon,
    here: bool,
    flash: Option<&str>,
) -> El {
    let chrome = s.prefs.chrome();
    let compact = s.store().pref_on("ia4_compact_mode", false);
    // As in Slack, a new reaction pops in place of the bell and then leaves again.
    let art = match flash {
        Some(name) => {
            crate::messages::body::emoji(s, name, 20.0).key(format!("{key}-reaction-{name}"))
        }
        None => icon.el(20.0, chrome.on_window),
    }
    .transition(rune::Transition::scale(0.35).combined(rune::Transition::opacity()));
    let plate = el()
        .size(36.0, 36.0)
        .center()
        .radius(8.0)
        .group_fill(chrome.plate(if here { 0.28 } else { 0.16 }))
        .child(el().size(20.0, 20.0).group_scale(1.1).child(art.pin(
            Some(0.0),
            Some(0.0),
            None,
            None,
        )));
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
        .h(match label {
            _ if compact => 44.0,
            "Agents & tools" => 80.0,
            _ => 68.0,
        })
        .gap(3.0)
        .items_center()
        .child(if here {
            plate.fill(chrome.plate(0.25))
        } else {
            plate
        })
        .children((!compact).then(|| {
            let label = label.replace("Agents &", "Agents\n&");
            let label = text(label).font(theme::TINY_BOLD).color(chrome.on_window);
            label.wrap().align(Align::Center)
        }))
}

pub fn workspace_icon(s: &State, name: &str, url: Option<&str>, size: f32) -> El {
    let square = el().size(size, size).radius(ui::corner(size)).a11y_hidden();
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

/// How many mentions wait, with an edge in the colour of what is under it.
fn badge(count: u32, edge: rune::Color) -> Option<El> {
    let count = match count {
        0 => return None,
        1..=99 => count.to_string(),
        _ => "99+".to_owned(),
    };
    let number = text(count)
        .font(theme::TINY_BOLD)
        .color(theme::hex(0xff_ff_ff));
    let pill = row()
        .h(16.0)
        .min_w(16.0)
        .px(5.0)
        .radius(8.0)
        .center()
        .fill(theme::hex(0xcd_25_53))
        .child(number);
    Some(row().padding(2.0).radius(10.0).fill(edge).child(pill))
}

/// Every workspace the user signed in to.
pub fn switch_menu(s: &State) -> El {
    let mut menu = ui::popover(
        "workspaces",
        "Workspaces",
        "switch-workspace",
        Side::Right,
        Align::Start,
    )
    .w(320.0);
    for (at, place) in s.places().into_iter().enumerate() {
        let id = place.id;
        let ring = place.open.then(|| {
            el().size(44.0, 44.0)
                .radius(12.0)
                .border(2.0, theme::muted())
                .pin(Some(-4.0), Some(-4.0), None, None)
        });
        let mark = badge(place.marks.mentions, theme::raised()).or_else(|| {
            place.marks.unread.then(|| {
                el().size(16.0, 16.0)
                    .radius(8.0)
                    .center()
                    .fill(theme::raised())
                    .child(el().size(10.0, 10.0).radius(5.0).fill(theme::muted()))
            })
        });
        let news = match (place.signed_out, place.marks.mentions, place.marks.unread) {
            (true, ..) => "Signed out",
            (_, 0, true) => "Has new messages",
            _ => "",
        };
        let news = match place.marks.mentions {
            0 => news.to_owned(),
            count => ui::count(count as usize, "new mention"),
        };
        let detail = if place.signed_out {
            "Signed out".to_owned()
        } else if place.address.is_empty() {
            "On this computer".to_owned()
        } else {
            place.address
        };
        let detail = match place.person {
            Some(person) => format!("{person} · {detail}"),
            None => detail,
        };
        let icon = el()
            .size(36.0, 36.0)
            .child(workspace_icon(s, &place.name, place.icon.as_deref(), 36.0))
            .children(ring)
            .children(mark.map(|mark| mark.pin(None, Some(-7.0), Some(-7.0), None)));
        let label = if news.is_empty() {
            place.name.clone()
        } else {
            format!("{}, {news}", place.name)
        };
        menu = menu.child(
            row()
                .key(format!("workspace-{id}"))
                .role("menuitemradio")
                .label(label)
                .focus_selected(place.open)
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .w_full()
                .h(60.0)
                .px(20.0)
                .gap(12.0)
                .center_y()
                .focus_highlight(theme::hover())
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.overlay = None;
                    s.open_workspace(&id, tx);
                })
                .child(icon)
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .child(
                            text(place.name)
                                .font(theme::BODY_BOLD)
                                .color(theme::text())
                                .shrink()
                                .truncate(),
                        )
                        .child(
                            text(detail)
                                .font(theme::LABEL)
                                .color(theme::muted())
                                .shrink()
                                .truncate(),
                        ),
                )
                .children((at < 9).then(|| {
                    text(keys::name(&(at + 1).to_string()))
                        .font(theme::LABEL)
                        .color(theme::muted())
                })),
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

fn settings_url(team: &str, domain: &str, path: &str) -> String {
    if team.starts_with('E') {
        let section = match path {
            "admin" => Some("people"),
            "admin/audit_logs" => Some("security/audit-logs"),
            _ => None,
        };
        if let Some(section) = section {
            return format!("https://app.slack.com/manage/{team}/{section}");
        }
    }
    format!("https://{domain}.slack.com/{path}")
}

#[test]
fn organization_admin_links_use_the_enterprise_id() {
    assert_eq!(
        settings_url("E123", "example", "admin"),
        "https://app.slack.com/manage/E123/people"
    );
    assert_eq!(
        settings_url("E123", "example", "admin/audit_logs"),
        "https://app.slack.com/manage/E123/security/audit-logs"
    );
    assert_eq!(
        settings_url("T123", "example", "admin"),
        "https://example.slack.com/admin"
    );
    assert_eq!(
        settings_url("E123", "example", "admin/settings"),
        "https://example.slack.com/admin/settings"
    );
}

/// Opens the menu under the workspace's name in the sidebar.
pub fn open_workspace_menu(s: &mut State, tx: &mut Tx) {
    let team = s.store().team.clone();
    let name = team.name.clone();
    let mut rows = vec![Row::View(workspace_head), Row::Line];
    rows.push(Item::plain(format!("Invite people to {name}"), invite::open).into());
    rows.push(Row::Line);
    let settings = Item::plain("Preferences", |s, _| settings::open(s, ""));
    rows.push(settings.keys(keys::name(",")).into());
    if !team.domain.is_empty() {
        rows.push(
            Item::more("Tools & settings", |s| {
                let link = |label: &str, path: &str| {
                    let team = &s.store().team;
                    let url = settings_url(&team.id, &team.domain, path);
                    let open = move |s: &mut State, tx: &mut Tx| s.open_url(&url, tx);
                    Row::from(Item::plain(label, open))
                };
                vec![
                    Row::Heading("Tools".into()),
                    link("Analytics", "stats"),
                    link("Workflow Builder", "workflows"),
                    Row::Line,
                    Row::Heading("Settings".into()),
                    link("Organization", "admin/settings"),
                    link("Workspace", "admin/settings"),
                    Row::Line,
                    Row::Heading("Administration".into()),
                    link("Manage installed apps", "apps/manage"),
                    link("Manage workflows", "workflows"),
                    link("Manage channels", "admin/channels"),
                    link("Manage members", "admin"),
                    link("Audit logs", "admin/audit_logs"),
                ]
            })
            .into(),
        );
    }
    rows.push(Row::Line);
    rows.push(Item::plain("Sign in on mobile", crate::mobile::open).into());
    rows.push(Item::plain("Add another account", |s, _| add_account(s)).into());
    rows.push(
        Item::plain("Sign in to another workspace", |s, _| {
            s.sign_in = sign_in::Ui::more();
        })
        .into(),
    );
    rows.push(Row::Line);
    if s.workspaces.get(&s.link.account).is_some() {
        let id = s.link.account.clone();
        rows.push(
            Item::plain(format!("Remove {name} from Ruck"), move |s, tx| {
                s.forget_workspace(&id, tx)
            })
            .detail("Your browser stays signed in")
            .into(),
        );
    }
    let sign_out = if has_other_account(s) {
        Item::plain(
            format!("Sign out of {}", s.user_name(&s.store().me)),
            sign_out,
        )
    } else {
        Item::plain("Sign out", sign_out)
    };
    rows.push(sign_out.into());
    menus::show(s, rows, [RAIL - 12.0, TOP + 49.0], tx);
    menus::width(s, 320.0);
}

fn workspace_head(s: &State) -> El {
    let team = s.store().team.clone();
    let address = if team.domain.is_empty() {
        "On this computer".to_owned()
    } else {
        format!("{}.slack.com", team.domain)
    };
    head(
        workspace_icon(s, &team.name, team.icon.as_deref(), 36.0),
        &team.name,
        text(address).font(theme::LABEL).color(theme::muted()),
    )
}

/// Whether a workspace has another account signed in beside the open one.
fn has_other_account(s: &State) -> bool {
    let team = team_of(&s.link.account);
    s.places()
        .iter()
        .any(|place| !place.open && *place.team == *team)
}

/// Opens the form that adds another account of the workspace that is open.
fn add_account(s: &mut State) {
    let address = match &s.link.session {
        Some(session) => session.base_url.clone(),
        None => {
            let domain = &s.store().team.domain;
            if domain.is_empty() {
                String::new()
            } else {
                format!("https://{domain}.slack.com")
            }
        }
    };
    s.sign_in = sign_in::Ui::account(&address);
}

/// Ends the session, once the user is sure.
fn sign_out(s: &mut State, _: &mut Tx) {
    let team = s.store().team.clone();
    let id = s.link.account.clone();
    let name = s.user_name(&s.store().me).to_string();
    let other = has_other_account(s);
    let run = move |s: &mut State, _: &mut Tx| {
        let id = id.clone();
        s.ask_account("auth.signout", Vec::new(), move |s, result, tx| {
            match result {
                Ok(_) => s.forget_workspace(&id, tx),
                Err(error) => s.toast(format!("Could not sign out. {error}"), tx),
            };
        });
    };
    let (title, text) = if other {
        (
            format!("Sign out of {name}?"),
            format!(
                "Your other account in {} stays signed in. This also signs out the browser that \
                 you took the session from.",
                team.name
            ),
        )
    } else {
        (
            format!("Sign out of {}?", team.name),
            "This also signs out the browser that you took the session from.".into(),
        )
    };
    let ask = Confirm {
        title,
        text,
        ok: "Sign out".into(),
        danger: true,
        run: Rc::new(run),
    };
    overlay::push(s, Overlay::Confirm(ask));
}

/// A picture with a name and a quiet line, at the top of a menu.
fn head(picture: El, name: &str, detail: El) -> El {
    row()
        .w_full()
        .px(24.0)
        .py(8.0)
        .gap(12.0)
        .center_y()
        .child(picture)
        .child(
            col()
                .shrink()
                .child(
                    text(name.to_owned())
                        .font(theme::BODY_BOLD)
                        .color(theme::body())
                        .truncate(),
                )
                .child(detail),
        )
}

/// Opens the menu of the user's own picture.
pub fn open_account_menu(s: &mut State, tx: &mut Tx) {
    let me = s.store().me.clone();
    let my_name = s.user_name(&me).to_string();
    let active = s.store().is_active(&me);
    let mut rows = vec![Row::View(account_head), Row::View(status_box)];
    let word = if active { "away" } else { "active" };
    let presence = format!("Set yourself as {word}");
    let presence = Item::plain(presence, move |s, _| s.send(Cmd::SetAway(active)));
    rows.push(presence.bold(word).into());
    let paused = notify::paused_until(s);
    let pause = Item::more("Pause notifications", notify::pause_rows);
    rows.push(
        match paused {
            Some(until) => pause.detail(format!("Paused until {until}")),
            None => pause,
        }
        .into(),
    );
    rows.push(Row::Line);
    rows.push(Item::plain("Profile", move |s, tx| s.open_profile(&me, tx)).into());
    let settings = Item::plain("Preferences", |s, _| settings::open(s, ""));
    rows.push(settings.keys(keys::name(",")).into());
    let downloads = Item::plain("Downloads", crate::downloads::open);
    rows.push(downloads.keys(keys::name("Shift+J")).into());
    let domain = s.store().team.domain.clone();
    if !domain.is_empty() {
        let url = format!("https://{domain}.slack.com/account/settings");
        let account = Item::plain("Account settings", move |s, tx| s.open_url(&url, tx));
        rows.push(account.outside().into());
    }
    rows.push(Row::Line);
    // The user's other accounts in this workspace.
    let mut others = s.places();
    others.retain(|place| !place.open && *team_of(&s.link.account) == *place.team);
    let other = !others.is_empty();
    for place in others {
        let name = place.person.unwrap_or_else(|| "your other account".into());
        let switch = move |s: &mut State, tx: &mut Tx| s.open_workspace(&place.id, tx);
        rows.push(Item::plain(format!("Switch to {name}"), switch).into());
    }
    rows.push(Item::plain("Add another account", |s, _| add_account(s)).into());
    let team = s.store().team.name.clone();
    let label = if other {
        format!("Sign out of {my_name}")
    } else {
        format!("Sign out of {team}")
    };
    rows.push(Item::plain(label, sign_out).into());
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, "me", Side::Right, Align::End);
    menus::gap(s, 12.0);
}

fn account_head(s: &State) -> El {
    let me = s.store().me.clone();
    let active = s.store().is_active(&me);
    let presence = row()
        .gap(6.0)
        .center_y()
        .child(ui::presence_dot(active, 9.0))
        .child(
            text(if active { "Active" } else { "Away" })
                .font(theme::LABEL)
                .color(theme::muted()),
        );
    let picture = ui::avatar(&s.pictures, s.store().user(&me).map(|user| &**user), 36.0);
    head(picture, &s.user_name(&me), presence)
}

fn status_box(s: &State) -> El {
    let me = s.store().me.clone();
    let status = s
        .store()
        .user(&me)
        .map(|user| (user.status_emoji.clone(), user.status_text.clone()));
    let (emoji, status) = status.unwrap_or_default();
    let (label, color) = if status.is_empty() {
        ("Update your status".to_owned(), theme::muted())
    } else {
        (status, theme::text())
    };
    row()
        .key("status")
        .role("button")
        .label("Update your status")
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .mx(20.0)
        .my(8.0)
        .h(40.0)
        .px(12.0)
        .gap(10.0)
        .center_y()
        .radius(4.0)
        .border(1.0, theme::edge())
        .hover_fill(theme::hover())
        .on_press(|s: &mut State, tx: &mut Tx| {
            crate::overlay::close(s, tx);
            s.edit_status(tx);
        })
        .child(if emoji.is_empty() {
            Icon::Smile.el(20.0, theme::muted())
        } else {
            crate::messages::body::emoji(s, &emoji, 20.0)
        })
        .child(
            text(label)
                .font(theme::BODY)
                .color(color)
                .shrink()
                .truncate(),
        )
}

/// Whether the rail needs a menu for the tabs that the user took off it.
pub fn has_more(s: &State) -> bool {
    settings::rail(s)
        .iter()
        .any(|one| !settings::shows_tab(s, one))
}

/// Opens the tabs that the user took off the rail.
pub fn open_more_menu(s: &mut State, tx: &mut Tx) {
    let mut rows = vec![Row::View(|_| menu_title("More"))];
    for one in settings::rail(s) {
        let detail = match one.tab {
            _ if settings::shows_tab(s, one) => continue,
            Tab::Files => "Canvases, documents and pictures",
            Tab::Later => "What you saved for later",
            Tab::Tools => "Create and find workflows and apps",
            Tab::Home | Tab::Dms | Tab::Activity => "Your direct messages",
        };
        let open = |s: &mut State, tx: &mut Tx| s.open_tab(one.tab, tx);
        let row = Item::new(one.label, one.icons[0], open);
        rows.push(row.detail(detail).plate().into());
    }
    rows.push(Row::Line);
    let customize = |s: &mut State, _: &mut Tx| settings::open(s, "Navigation");
    rows.push(
        Item::plain("Customize navigation bar", customize)
            .link()
            .into(),
    );
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, "tab-more", Side::Right, Align::Center);
    menus::width(s, 360.0);
}

/// Opens what the user can make.
pub fn open_create_menu(s: &mut State, tx: &mut Tx) {
    let big = |icon, tint, title: &str, detail: &str, run: fn(&mut State, &mut Tx)| {
        Row::from(Item::new(title, icon, run).detail(detail).tint(tint))
    };
    let mut rows = vec![
        Row::View(|_| menu_title("Create").px(16.0).h(44.0).align_y(Align::Center)),
        big(
            Icon::Compose,
            theme::aubergine_plate(),
            "Message",
            "Start a conversation in a DM or channel",
            crate::compose::open,
        ),
        big(
            Icon::Hash,
            theme::gray_plate(),
            "Channel",
            "Start a group conversation by topic",
            crate::create::open,
        ),
    ];
    // A huddle needs a conversation, so it starts in the open one.
    if matches!(s.page, Page::Channel(_)) {
        rows.push(big(
            Icon::Headphones,
            theme::jade_plate(),
            "Huddle",
            "Start a video or audio chat",
            |s, tx| {
                if let Page::Channel(id) = s.page.clone() {
                    crate::huddle::enter(s, &id, tx);
                }
            },
        ));
    }
    rows.extend([
        big(
            Icon::Canvas,
            theme::ocean_plate(),
            "Canvas",
            "Create and share content",
            menubar::new_canvas,
        ),
        big(
            Icon::CheckList,
            theme::honeycomb_plate(),
            "List",
            "Track and manage projects",
            |s, tx| crate::lists::templates::open(s, None, tx),
        ),
        big(
            Icon::Play,
            theme::tomato_plate(),
            "Workflow",
            "Automate everyday tasks",
            builder::create,
        ),
        Row::Line,
        Item::new("Invite people", Icon::AddPerson, invite::open)
            .tint([rune::Color::TRANSPARENT, theme::muted()])
            .into(),
    ]);
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, "create", Side::Right, Align::End);
    menus::gap(s, 12.0);
    menus::width(s, 360.0);
}

fn menu_title(title: &str) -> El {
    text(title.to_owned())
        .font(theme::NAME)
        .color(theme::text())
        .px(24.0)
        .py(6.0)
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
    .w(360.0)
    .child(
        text("Recent")
            .font(theme::LABEL)
            .color(theme::muted())
            .px(24.0)
            .py(3.0),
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
            // `drag.x` counts from the edge itself, which moves with the drag.
            set(s, drag.data + side * drag.dx);
        })
}
