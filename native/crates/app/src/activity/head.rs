//! What stands over the list: the title, the tabs, the filters and the actions on picked rows.

use rune::{Align, Cursor, El, PointerPress, Side, TextEdit, Tx, col, el, rich, row, spacer, text};
use taut_slack::Id;

use super::filter::{CHOICES, Choice, Filter, From, Kind, View};
use super::{change_filter, finish_picked, pick, set_dense, show_view, shown, turn_pref};
use crate::emoji_picker::{self, Then};
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::messages::body;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::ui::Look;
use crate::{settings, theme, ui};

/// Slack takes no longer name for a view.
const LONGEST: usize = 80;
const FILTERS: &str = "activity-filters";
const PLACES: &str = "activity-in";

/// A window of the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Window {
    Filters,
    /// Makes a view, or gives one another name.
    View,
}

/// The view that the user makes.
#[derive(Default)]
pub struct Make {
    /// The view that gets another name.
    id: Option<String>,
    name: TextEdit,
    emoji: String,
    filter: Filter,
    error: Option<String>,
    busy: bool,
    /// Shows the button for channels and sections.
    pub places: bool,
}

// ---- the title and the tabs ----

pub fn title(s: &State) -> El {
    let dense = s.activity.dense;
    let half = |key: &'static str, label: &str, icon: Icon, on: bool| {
        let color = if on { theme::text() } else { theme::faint() };
        let half = ui::plain_button(key, label)
            .role("radio")
            .checked(on)
            .size(30.0, 28.0)
            .radius(8.0)
            .child(icon.el(18.0, color));
        if on {
            half.fill(theme::bg()).border(1.0, theme::edge()).shadow(
                1.0,
                2.0,
                theme::alpha(theme::BLACK, 0.05),
            )
        } else {
            half
        }
    };
    let switch = row()
        .role("radiogroup")
        .label("Layout density")
        .radius(8.0)
        .fill(theme::raised())
        .child(
            half("activity-tall", "Multi-line view", Icon::Rows, !dense)
                .on_press(|s: &mut State| set_dense(s, false)),
        )
        .child(
            half("activity-dense", "Single-line view", Icon::Menu, dense)
                .on_press(|s: &mut State| set_dense(s, true)),
        );
    let head = row()
        .w_full()
        .h(53.0)
        .pl(16.0)
        .pr(16.0)
        .gap(6.0)
        .items_start()
        .child(
            text("Activity")
                .role("heading")
                .font(theme::TITLE)
                .color(theme::text())
                .mt(16.0),
        )
        .child(spacer())
        .child(switch.mt(11.0))
        .child(
            ui::icon_button("activity-settings", "Settings", Icon::More)
                .mt(11.0)
                .on_press(settings_menu),
        );
    let views = s.activity.views.iter().map(|view| tab(s, view));
    let add = ui::plain_button("activity-add", "Add new tab")
        .size(32.0, 32.0)
        .child(Icon::Plus.el(16.0, theme::muted()))
        .on_press(add_menu);
    col()
        .w_full()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(head)
        .child(
            row()
                .role("tablist")
                .focus_group()
                .w_full()
                .h(33.0)
                .px(16.0)
                .clip_x()
                .children(views)
                .child(add),
        )
}

fn tab(s: &State, view: &View) -> El {
    let here = s.activity.view().id == view.id;
    let color = if here { theme::text() } else { theme::muted() };
    let mark = if view.emoji.is_empty() {
        view.icon().map(|icon| icon.el(16.0, color))
    } else {
        Some(body::emoji(s, &view.emoji, 16.0))
    };
    let dot = (view.kind == "all" && s.activity.is_unread()).then(|| {
        el().size(7.0, 8.0)
            .ml(8.0)
            .radius(4.0)
            .fill(s.prefs.chrome().badge)
    });
    let (id, menu) = (view.id.clone(), view.clone());
    row()
        .key(format!("activity-tab-{}", view.id))
        .role("tab")
        .label(view.name.clone())
        .focus_selected(here)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .h(33.0)
        .px(8.0)
        .gap(4.0)
        .center_y()
        .corners([8.0, 8.0, 0.0, 0.0])
        .hover_fill(theme::hover())
        .children(mark)
        .child(
            text(view.name.clone())
                .font(theme::LABEL_BOLD)
                .color(color)
                .max_w(180.0)
                .truncate(),
        )
        .children(dot)
        .children(here.then(|| {
            el().h(2.0)
                .fill(s.prefs.chrome().line)
                .pin(Some(0.0), None, Some(0.0), Some(0.0))
        }))
        .on_press(move |s: &mut State, tx: &mut Tx| show_view(s, &id, tx))
        .on_secondary_press(move |s: &mut State, at: PointerPress, tx: &mut Tx| {
            tab_menu(s, &menu, [at.x, at.y], tx);
        })
}

/// The title of the list that shows while the pointer rests on the tab of the rail.
pub fn peek_title(s: &State) -> El {
    let count = super::count(s);
    row()
        .w_full()
        .h(50.0)
        .pl(16.0)
        .pr(12.0)
        .gap(8.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(text("Activity").font(theme::TITLE).color(theme::text()))
        .children((count > 0).then(|| ui::badge(s, count)))
        .child(spacer())
        .child(
            ui::switch(
                s,
                "activity-peek-unreads",
                "Unreads",
                s.activity.view().now.unread,
            )
            .on_press(|s: &mut State| change_filter(s, |filter| filter.unread ^= true)),
        )
}

fn settings_menu(s: &mut State, tx: &mut Tx) {
    let rows = |s: &State| -> Vec<Row> {
        let on = |name: &str, usual| s.store().pref_on(name, usual);
        let check = |label: &str, on: bool, name: &'static str| {
            let item = Item::plain(label, move |s, _| turn_pref(s, name)).checked(on);
            Row::from(item)
        };
        vec![
            Row::Heading("What to show in Activity".into()),
            check(
                "DMs and group DMs",
                !on("activity_dms_opt_out", false),
                "activity_dms_opt_out",
            ),
            check(
                "Channels set to “All new posts”",
                on("global_channels_in_activity", false),
                "global_channels_in_activity",
            ),
            check(
                "Reminders from to-dos",
                on("global_reminders_in_activity", true),
                "global_reminders_in_activity",
            ),
            Row::Line,
            Item::plain("See all notification settings", |s, _| {
                settings::open(s, "Notifications");
            })
            .into(),
        ]
    };
    menus::show(s, rows(s), [0.0; 2], tx);
    menus::beside(s, "activity-settings", Side::Bottom, Align::End);
}

fn add_menu(s: &mut State, tx: &mut Tx) {
    let mut rows = vec![Row::Heading("Default suggestions".into())];
    let has = |s: &State, name: &str| s.activity.views.iter().any(|view| view.name == name);
    let hidden = [
        ("dms", "DMs", Icon::Dms),
        ("mentions", "Mentions", Icon::Mention),
        ("threads", "Threads", Icon::Thread),
    ];
    for (kind, name, icon) in hidden {
        if !s.activity.views.iter().any(|view| view.kind == kind) {
            let show = move |s: &mut State, _: &mut Tx| {
                let params = vec![("view_type", kind.to_owned())];
                change_views(s, "activity.views.unhide", params, None);
            };
            rows.push(Item::new(name, icon, show).into());
        }
    }
    let mut suggest = |s: &State, name: String, icon: Icon, emoji: String, filter: Filter| {
        if has(s, &name) {
            return;
        }
        let (label, mark) = (name.clone(), emoji.clone());
        let item = Item::new(label, icon, move |s, _| {
            make(s, name.clone(), emoji.clone(), filter.clone());
        });
        rows.push(item.emoji(&mark).into());
    };
    let unread = Filter {
        unread: true,
        ..Filter::default()
    };
    suggest(s, "Unreads".into(), Icon::Unread, String::new(), unread);
    let reactions = Filter {
        kinds: vec![Kind::Reactions],
        ..Filter::default()
    };
    suggest(s, "Reactions".into(), Icon::Smile, String::new(), reactions);
    if rows.len() == 1 {
        rows.clear();
    }
    let sections = own_sections(s);
    let mut own = Vec::new();
    for (id, name, emoji, icon) in sections {
        if has(s, &name) {
            continue;
        }
        let filter = Filter {
            sections: vec![id],
            ..Filter::default()
        };
        let (label, mark) = (name.clone(), emoji.clone());
        let item = Item::new(label, icon, move |s, _| {
            make(s, name.clone(), emoji.clone(), filter.clone());
        });
        own.push(Row::from(item.emoji(&mark)));
    }
    if !own.is_empty() {
        if !rows.is_empty() {
            rows.push(Row::Line);
        }
        rows.push(Row::Heading("Suggestions from your sidebar".into()));
        rows.append(&mut own);
    }
    if !rows.is_empty() {
        rows.push(Row::Line);
    }
    rows.push(
        Item::new("Create a custom view", Icon::Plus, |s, tx| {
            start(s, None, Filter::default(), tx);
        })
        .into(),
    );
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, "activity-add", Side::Bottom, Align::Start);
    menus::width(s, 280.0);
}

/// The sections of the sidebar that the user made, and the starred one.
fn own_sections(s: &State) -> Vec<(String, String, String, Icon)> {
    let sections = s.store().sidebar().into_iter();
    let own = sections.filter(|one| matches!(one.kind.as_str(), "standard" | "stars"));
    let own = own.map(|one| {
        let (name, icon) = match one.kind.as_str() {
            "stars" => ("Starred".to_owned(), Icon::Star),
            _ => (one.name, Icon::Section),
        };
        (one.id, name, one.emoji, icon)
    });
    own.collect()
}

fn tab_menu(s: &mut State, view: &View, at: [f32; 2], tx: &mut Tx) {
    let rows: Vec<Row> = if view.is_custom() {
        let (name, gone) = (view.clone(), view.id.clone());
        vec![
            Item::plain("Rename view", move |s, tx| {
                start(s, Some(&name), name.saved.clone(), tx);
            })
            .into(),
            Item::plain("Delete view", move |s, _| {
                let params = vec![("view_id", gone.clone())];
                change_views(s, "activity.views.delete", params, None);
            })
            .danger()
            .into(),
        ]
    } else if view.kind == "all" {
        return;
    } else {
        let kind = view.kind.clone();
        vec![
            Item::plain("Hide view", move |s, _| {
                let params = vec![("view_type", kind.clone())];
                change_views(s, "activity.views.hide", params, None);
            })
            .danger()
            .into(),
        ]
    };
    menus::show(s, rows, at, tx);
    menus::width(s, 200.0);
}

// ---- the views of the user ----

/// Changes the tabs at Slack and loads them again. The tab with the name `next` opens then.
fn change_views(
    s: &mut State,
    method: &'static str,
    params: Vec<(&'static str, String)>,
    next: Option<String>,
) {
    s.activity.make.busy = true;
    s.ask(method, params, move |s, result, tx| {
        let making = overlay::is_open(s, |o| matches!(o, Overlay::Activity(Window::View)));
        s.activity.make.busy = false;
        if let Err(error) = result {
            let words = match error.as_str() {
                "duplicate_name" | "cannot_use_default_view_name" => {
                    "A view with this name already exists.".to_owned()
                }
                error => format!("Could not change the views. {error}"),
            };
            if making {
                s.activity.make.error = Some(words);
            } else {
                s.toast(words, tx);
            }
            return;
        }
        if making {
            overlay::close(s, tx);
        }
        s.ask("activity.views", Vec::new(), move |s, result, tx| {
            let Ok(found) = result else { return };
            super::take_views(s, &found);
            let made = s.activity.views.iter().rev();
            let made = made
                .into_iter()
                .find(|view| next.as_ref() == Some(&view.name));
            if let Some(id) = made.map(|view| view.id.clone()) {
                show_view(s, &id, tx);
            }
        });
    });
}

fn make(s: &mut State, name: String, emoji: String, filter: Filter) {
    let density = if s.activity.dense { "dense" } else { "compact" };
    let mut params = vec![
        ("name", name.clone()),
        ("sort", "newest".to_owned()),
        ("density", density.into()),
        ("filters", filter.json().to_string()),
    ];
    if !emoji.is_empty() {
        params.push(("emoji", emoji));
    }
    change_views(s, "activity.views.create", params, Some(name));
}

/// Opens the window for a new view, or for the name of one.
fn start(s: &mut State, view: Option<&View>, filter: Filter, tx: &mut Tx) {
    s.activity.make = Make {
        id: view.map(|view| view.id.clone()),
        name: TextEdit::new(view.map_or("", |view| &view.name)),
        emoji: view.map(|view| view.emoji.clone()).unwrap_or_default(),
        filter,
        places: s.activity.make.places,
        ..Make::default()
    };
    overlay::push(s, Overlay::Activity(Window::View));
    tx.focus_when_shown("activity-name", false);
}

fn save(s: &mut State, _: &mut Tx) {
    let name = s.activity.make.name.text.trim().to_owned();
    if name.is_empty() || s.activity.make.busy {
        return;
    }
    let emoji = s.activity.make.emoji.clone();
    match s.activity.make.id.clone() {
        Some(id) => {
            let params = vec![("view_id", id), ("name", name), ("emoji", emoji)];
            change_views(s, "activity.views.update", params, None);
        }
        None => {
            let filter = s.activity.make.filter.clone();
            make(s, name, emoji, filter);
        }
    }
}

// ---- the bar over the list ----

/// A control of the bar.
fn control(key: &str, label: &str) -> El {
    row()
        .key(key.to_owned())
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .h(32.0)
        .px(8.0)
        .gap(4.0)
        .center()
        .radius(8.0)
        .border(1.0, theme::border())
        .hover_fill(theme::hover())
}

pub fn bar(s: &State) -> El {
    let bar = row().w_full().h(48.0).pt(16.0).px(16.0).gap(8.0);
    let bar = bar.child(select(s));
    if s.activity.picked.is_some() {
        let action = |key: &str, icon: Icon, label: &str| {
            control(key, label)
                .child(icon.el(16.0, theme::text()))
                .child(
                    text(label.to_owned())
                        .font(theme::LABEL_BOLD)
                        .color(theme::text()),
                )
        };
        return bar
            .child(
                action(
                    "activity-read-picked",
                    Icon::MarkRead,
                    "Mark Selected as Read",
                )
                .on_press(|s: &mut State, tx: &mut Tx| finish_picked(s, false, tx)),
            )
            .child(
                action("activity-clear-picked", Icon::Eraser, "Clear Selected")
                    .on_press(|s: &mut State, tx: &mut Tx| finish_picked(s, true, tx)),
            );
    }
    let view = s.activity.view();
    let filter = &view.now;
    let ink = |on: bool| if on { theme::link() } else { theme::body() };
    let unread = (!view.is_custom()).then(|| {
        let unread = control("activity-unreads", "Unreads")
            .help("Filter unreads")
            .checked(filter.unread)
            .child(Icon::Unread.el(16.0, ink(filter.unread)))
            .child(
                text("Unreads")
                    .font(theme::LABEL_BOLD)
                    .color(ink(filter.unread)),
            );
        let unread = if filter.unread {
            unread.border(1.0, theme::link())
        } else {
            unread
        };
        unread.on_press(|s: &mut State| change_filter(s, |filter| filter.unread ^= true))
    });
    let count = filter.count();
    let opened = overlay::is_open(s, |o| matches!(o, Overlay::Activity(Window::Filters)));
    let filters = control(FILTERS, "Filter")
        .px(12.0)
        .child(Icon::Filter.el(16.0, theme::body()))
        .children((count > 0).then(|| {
            text(format!("({count})"))
                .font(theme::LABEL_BOLD)
                .color(theme::body())
        }))
        .child(if opened { Icon::Up } else { Icon::Down }.el(16.0, theme::body()))
        .on_press(|s: &mut State, tx: &mut Tx| {
            tx.instant();
            overlay::push(s, Overlay::Activity(Window::Filters));
        });
    let places = filter.channels.len() + filter.sections.len();
    let places = (places > 0 || s.activity.make.places).then(|| {
        let name = filter.channels.first().map(|id| ui::place_name(s, id));
        let name = name.or_else(|| {
            let id = filter.sections.first()?;
            let mut sections = own_sections(s).into_iter();
            sections.find(|one| one.0 == *id).map(|one| one.1)
        });
        let label = match (name, places) {
            (Some(name), 1) => format!("In: {name}"),
            (Some(name), more) => format!("In: {name} +{}", more - 1),
            (None, _) => "In".to_owned(),
        };
        control(PLACES, &label)
            .child(
                text(label.clone())
                    .font(theme::LABEL_BOLD)
                    .color(ink(places > 0))
                    .max_w(180.0)
                    .truncate(),
            )
            .child(Icon::Down.el(16.0, ink(places > 0)))
            .on_press(|s: &mut State, tx: &mut Tx| places_menu(s, PLACES, false, tx))
    });
    let bar = bar.children(unread).child(filters).children(places);
    let Some(find) = &s.activity.find else {
        return bar.child(
            control("activity-find", "Search")
                .w(38.0)
                .child(Icon::Search.el(18.0, theme::body()))
                .on_press(|s: &mut State, tx: &mut Tx| {
                    s.activity.find = Some(TextEdit::default());
                    tx.focus_when_shown("activity-words", false);
                }),
        );
    };
    bar.child(
        row()
            .grow(1.0)
            .shrink()
            .max_w(500.0)
            .h(32.0)
            .pl(8.0)
            .pr(4.0)
            .gap(8.0)
            .center_y()
            .radius(8.0)
            .border(1.0, theme::input_edge())
            .focus_within_ring(1.0, -1.0, theme::link())
            .child(ui::glow("activity-words"))
            .child(Icon::Search.el(18.0, theme::body()))
            .child(
                rune::text_input(find, theme::LABEL)
                    .key("activity-words")
                    .label("Type to filter")
                    .single_line()
                    .placeholder("Type to filter", theme::faint())
                    .color(theme::text())
                    .grow(1.0)
                    .shrink()
                    .h(30.0)
                    .align_y(Align::Center)
                    .on_edit_opt(|s: &mut State| s.activity.find.as_mut())
                    .on_escape(|s: &mut State, _: &mut Tx| s.activity.find = None),
            )
            .child(
                ui::plain_button("activity-find-end", "Close the search")
                    .size(24.0, 24.0)
                    .hover_fill(theme::hover())
                    .child(Icon::Close.el(16.0, theme::body()))
                    .on_press(|s: &mut State| s.activity.find = None),
            ),
    )
}

/// The box that picks all rows, with its menu.
fn select(s: &State) -> El {
    let picked = s.activity.picked.as_ref();
    let mark = match picked {
        None => Some(false),
        Some(picked) if picked.everything => Some(true),
        Some(picked) => (picked.keys.len() == shown(s).len()).then_some(true),
    };
    row()
        .key("activity-select")
        .h(32.0)
        .radius(8.0)
        .border(1.0, theme::border())
        .child(
            ui::plain_button("activity-select-all", "Select all")
                .role("checkbox")
                .checked(mark == Some(true))
                .size(29.0, 32.0)
                .child(ui::check_mark(16.0, mark))
                .on_press(|s: &mut State| {
                    if s.activity.picked.is_some() {
                        s.activity.picked = None;
                    } else {
                        pick(s, |_| true);
                    }
                }),
        )
        .child(
            ui::plain_button("activity-select-menu", "Select options")
                .size(25.0, 32.0)
                .border_sides([0.0, 0.0, 0.0, 1.0], theme::border())
                .child(Icon::Down.el(16.0, theme::text()))
                .on_press(|s: &mut State, tx: &mut Tx| {
                    let rows = vec![
                        Item::plain("Select all", |s, _| pick(s, |_| true)).into(),
                        Item::plain("Select reads", |s, _| pick(s, |item| !item.unread)).into(),
                        Item::plain("Select unreads", |s, _| pick(s, |item| item.unread)).into(),
                        Item::plain("Custom select", |s, _| pick(s, |_| false)).into(),
                    ];
                    menus::show(s, rows, [0.0; 2], tx);
                    menus::beside(s, "activity-select-menu", Side::Bottom, Align::Start);
                }),
        )
}

/// How many rows are picked, and the way to pick what is not loaded.
pub fn banner(s: &State) -> Option<El> {
    let picked = s.activity.picked.as_ref()?;
    let name = s.activity.view().name.clone();
    let line = |before: &str, after: &str, ink| {
        let words = format!("{before}{name}{after}");
        let bold = rune::Span::new(before.len(), before.len() + name.len()).weight(700.0);
        rich(words, vec![bold])
            .font(theme::LABEL)
            .color(ink)
            .shrink()
            .truncate()
    };
    let banner = row()
        .h(38.0)
        .mx(16.0)
        .mt(8.0)
        .px(8.0)
        .gap(4.0)
        .center_y()
        .radius(8.0)
        .fill(theme::raised());
    if picked.everything {
        return Some(banner.child(line("Everything in ", " is selected.", theme::body())));
    }
    let count = picked.keys.len();
    let items = ui::count(count, "item");
    Some(
        banner
            .child(
                text(format!("{items} selected on page."))
                    .font(theme::LABEL)
                    .color(theme::body()),
            )
            .children((count > 0).then(|| {
                line("Select everything in ", "", theme::link())
                    .key("activity-everything")
                    .role("link")
                    .focusable(true)
                    .press_on_return()
                    .cursor(Cursor::Pointer)
                    .on_press(|s: &mut State| {
                        if let Some(picked) = &mut s.activity.picked {
                            picked.everything = true;
                        }
                    })
            })),
    )
}

// ---- the filters ----

pub fn window(s: &State, window: Window) -> El {
    match window {
        Window::Filters => filters(s),
        Window::View => view_window(s),
    }
}

/// Changes the filter of the page, or the one of the view that the user makes.
fn change(s: &mut State, making: bool, change: impl FnOnce(&mut Filter)) {
    if making {
        change(&mut s.activity.make.filter);
    } else {
        change_filter(s, change);
    }
}

fn filter_of(s: &State, making: bool) -> &Filter {
    if making {
        &s.activity.make.filter
    } else {
        &s.activity.view().now
    }
}

/// A line with a box, for one filter.
fn check(
    key: String,
    label: &str,
    icon: Option<Icon>,
    on: Option<bool>,
    left: f32,
    turn: impl Fn(&mut State) + 'static,
) -> El {
    row()
        .key(key)
        .role("checkbox")
        .label(label)
        .checked(on == Some(true))
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .grow(1.0)
        .shrink()
        .h(28.0)
        .pl(left)
        .center_y()
        .child(ui::check_mark(13.0, on))
        .child(el().w(12.0))
        .children(icon.map(|icon| icon.el(20.0, theme::text()).mr(8.0)))
        .child(
            text(label.to_owned())
                .font(theme::BODY)
                .color(theme::text())
                .shrink()
                .truncate(),
        )
        .on_press(move |s: &mut State| turn(s))
}

fn choice(s: &State, making: bool, choice: &'static Choice, left: f32) -> Vec<El> {
    let filter = filter_of(s, making);
    let any = choice.kinds.iter().any(|kind| filter.kinds.contains(kind));
    let on = match filter.has(choice.kinds) {
        false if any => None,
        all => Some(all),
    };
    let key = |name: &str| format!("activity-{}-{name}", if making { "make" } else { "kind" });
    let whole = check(
        key(choice.label),
        choice.label,
        Some(choice.icon),
        on,
        left,
        move |s| change(s, making, |filter| filter.turn(choice.kinds)),
    );
    if choice.parts.is_empty() {
        return vec![row().w_full().child(whole)];
    }
    let open = making || s.activity.unfolded;
    let fold = (!making).then(|| {
        let icon = if open { Icon::Up } else { Icon::Down };
        ui::plain_button("activity-unfold", "Kinds of mentions")
            .size(28.0, 28.0)
            .mr(16.0)
            .hover_fill(theme::hover())
            .child(icon.el(16.0, theme::text()))
            .on_press(|s: &mut State| s.activity.unfolded ^= true)
    });
    let mut out = vec![row().w_full().child(whole).children(fold)];
    let parts = choice.parts.iter().filter(|_| open);
    out.extend(parts.map(|(label, kind)| {
        let on = filter.kinds.contains(kind);
        let turn = move |s: &mut State| change(s, making, |f| f.turn(std::slice::from_ref(kind)));
        row()
            .w_full()
            .child(check(key(label), label, None, Some(on), left + 28.0, turn))
    }));
    out
}

fn vip_and_cleared(s: &State, making: bool, left: f32) -> [El; 2] {
    let filter = filter_of(s, making);
    let key = |name: &str| format!("activity-{}-{name}", if making { "make" } else { "kind" });
    [
        check(
            key("vip"),
            "VIP",
            Some(Icon::Vip),
            Some(filter.vip),
            left,
            move |s| {
                change(s, making, |filter| filter.vip ^= true);
            },
        ),
        check(
            key("cleared"),
            "Cleared items",
            Some(Icon::Eraser),
            Some(filter.cleared),
            left,
            move |s| change(s, making, |filter| filter.cleared ^= true),
        ),
    ]
    .map(|line| row().w_full().child(line))
}

fn from(s: &State, making: bool) -> El {
    let key = if making {
        "activity-make-from"
    } else {
        "activity-from"
    };
    ui::select(key, filter_of(s, making).from.label()).on_press(
        move |s: &mut State, tx: &mut Tx| {
            let now = filter_of(s, making).from;
            let rows = From::ALL.map(|from| {
                Item::plain(from.label(), move |s, _| {
                    change(s, making, |filter| filter.from = from);
                })
                .checked(from == now)
                .into()
            });
            menus::show(s, rows.into(), [0.0; 2], tx);
            menus::beside(s, key, Side::Bottom, Align::Start);
        },
    )
}

fn filters(s: &State) -> El {
    let quiet = |words: &str| {
        text(words.to_owned())
            .font(theme::LABEL)
            .color(theme::faint())
            .px(16.0)
    };
    let changed = s.activity.view().now != s.activity.view().saved;
    let create = if changed {
        ui::button("activity-create", "Create Custom View", Look::Plain).on_press(
            |s: &mut State, tx: &mut Tx| {
                overlay::close(s, tx);
                let filter = s.activity.view().now.clone();
                start(s, None, filter, tx);
            },
        )
    } else {
        ui::off_button("activity-create", "Create Custom View").fill(theme::surface())
    };
    let choices = CHOICES.iter().flat_map(|one| choice(s, false, one, 16.0));
    ui::surface(col())
        .key("activity-filter")
        .role("dialog")
        .label("Filter by")
        .modal_tx(true, overlay::close)
        .anchored_fit(FILTERS, Side::Bottom, Align::Start, 4.0)
        .focus_return(FILTERS)
        .w(300.0)
        .min_h(0.0)
        .py(8.0)
        .child(
            row()
                .w_full()
                .h(32.0)
                .pl(16.0)
                .pr(8.0)
                .center_y()
                .child(
                    text("Filter by")
                        .font(theme::BODY_BOLD)
                        .color(theme::text())
                        .grow(1.0),
                )
                .child(
                    ui::plain_button("activity-filter-end", "Close")
                        .size(32.0, 32.0)
                        .radius(8.0)
                        .hover_fill(theme::hover())
                        .child(Icon::Close.el(18.0, theme::text()))
                        .on_press(overlay::close),
                ),
        )
        .child(
            ui::scroller("activity-filter-list")
                .shrink()
                .child(quiet("Notifications from").mt(2.0))
                .child(el().w_full().px(16.0).pt(8.0).pb(8.0).child(from(s, false)))
                .children(choices)
                .child(el().w_full().h(1.0).my(12.0).fill(theme::border()))
                .child(quiet("Additional Filters").mb(4.0))
                .children(vip_and_cleared(s, false, 16.0))
                .child(
                    row()
                        .key("activity-places")
                        .role("menuitem")
                        .label("Specific channel or section")
                        .focusable(true)
                        .press_on_return()
                        .cursor(Cursor::Pointer)
                        .w_full()
                        .h(28.0)
                        .pl(12.0)
                        .gap(12.0)
                        .center_y()
                        .child(Icon::Hash.el(20.0, theme::text()))
                        .child(
                            text("Specific channel or section")
                                .font(theme::BODY)
                                .color(theme::text()),
                        )
                        .on_press(|s: &mut State, tx: &mut Tx| {
                            overlay::close(s, tx);
                            s.activity.make.places = true;
                            places_menu(s, PLACES, false, tx);
                        }),
                )
                .child(
                    el().w_full()
                        .px(16.0)
                        .pt(12.0)
                        .pb(8.0)
                        .child(create.h(28.0).w_full()),
                ),
        )
}

/// Asks for channels and sections of the sidebar.
fn places_menu(s: &mut State, key: &'static str, making: bool, tx: &mut Tx) {
    let rows = move |s: &State| -> Vec<Row> {
        let words = s.menus.find().trim().trim_start_matches('#').to_lowercase();
        let filter = filter_of(s, making);
        let line = |id: &Id| {
            let on = filter.channels.contains(id);
            let turned = id.clone();
            let name = ui::place_name(s, id);
            Row::from(
                Item::plain(name, move |s, _| {
                    change(s, making, |filter| turn(&mut filter.channels, &turned));
                })
                .tick(on),
            )
        };
        let fits = |name: &str| words.is_empty() || name.to_lowercase().contains(&words);
        let mut out = Vec::new();
        let mut found: Vec<Id> = filter.channels.clone();
        if words.is_empty() {
            let recent = s.recent.iter().filter(|id| !filter.channels.contains(id));
            found.extend(recent.take(5).cloned());
        } else {
            let store = s.store();
            let known = store.channels().filter(|one| one.is_member && !one.is_dm());
            found = known.map(|one| one.id.clone()).collect();
            drop(store);
            found.retain(|id| fits(&s.channel_name(id)));
            found.sort_by_key(|id| s.channel_name(id).len());
            found.truncate(20);
        }
        if !found.is_empty() {
            let title = if words.is_empty() {
                "Recent"
            } else {
                "Channels"
            };
            out.push(Row::Heading(title.into()));
            out.extend(found.iter().map(line));
        }
        let sections = own_sections(s).into_iter().filter(|one| fits(&one.1));
        let sections = sections.map(|(id, name, emoji, _)| {
            let on = filter.sections.contains(&id);
            let item = Item::plain(name, move |s, _| {
                change(s, making, |filter| turn(&mut filter.sections, &id));
            });
            Row::from(item.emoji(&emoji).tick(on))
        });
        let sections: Vec<Row> = sections.collect();
        if !sections.is_empty() {
            out.push(Row::Heading("Sections".into()));
            out.extend(sections);
        }
        out
    };
    menus::show_find(s, rows, key, Align::Start, "Ex. #project-unicorn", tx);
}

fn turn<T: Clone + PartialEq>(list: &mut Vec<T>, one: &T) {
    let before = list.len();
    list.retain(|known| known != one);
    if list.len() == before {
        list.push(one.clone());
    }
}

/// Makes a view of filters, or gives one another name.
fn view_window(s: &State) -> El {
    let make = &s.activity.make;
    let left = LONGEST.saturating_sub(make.name.text.chars().count());
    let label = |words: &str| {
        text(words.to_owned())
            .font(theme::BODY_BOLD)
            .color(theme::text())
    };
    let mark = if make.emoji.is_empty() {
        Icon::Smile.el(20.0, theme::text())
    } else {
        body::emoji(s, &make.emoji, 20.0)
    };
    let name = row()
        .w_full()
        .h(36.0)
        .pl(6.0)
        .pr(12.0)
        .gap(4.0)
        .center_y()
        .radius(8.0)
        .border(1.0, theme::input_edge())
        .focus_within_ring(1.0, -1.0, theme::link())
        .child(ui::glow("activity-name"))
        .child(
            ui::plain_button("activity-emoji", "Choose an emoji")
                .size(28.0, 28.0)
                .hover_fill(theme::hover())
                .child(mark)
                .on_press(|s: &mut State, tx: &mut Tx| {
                    let take = |s: &mut State, name: String, _: &mut Tx| {
                        s.activity.make.emoji = name;
                    };
                    let then = Then(std::rc::Rc::new(take));
                    emoji_picker::open(s, emoji_picker::Target::Ask(then), "activity-emoji", tx);
                }),
        )
        .child(
            rune::text_input(&make.name, theme::BODY)
                .key("activity-name")
                .label("View name")
                .single_line()
                .max_len(LONGEST)
                .placeholder("New view", theme::faint())
                .color(theme::text())
                .grow(1.0)
                .shrink()
                .h(34.0)
                .align_y(Align::Center)
                .on_edit(|s: &mut State| {
                    s.activity.make.error = None;
                    &mut s.activity.make.name
                }),
        )
        .child(
            text(left.to_string())
                .font(theme::LABEL)
                .color(theme::faint()),
        );
    let mut parts = vec![
        col()
            .w_full()
            .gap(8.0)
            .child(
                row()
                    .gap(4.0)
                    .child(label("View name"))
                    .child(text("(required)").font(theme::BODY).color(theme::text())),
            )
            .child(name)
            .children(make.error.as_deref().map(ui::alert)),
    ];
    if make.id.is_none() {
        let unread = make.filter.unread;
        parts.push(
            row()
                .key("activity-only-unreads")
                .role("switch")
                .label("Only include unreads")
                .checked(unread)
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .w_full()
                .center_y()
                .child(label("Only include unreads").grow(1.0))
                .child(ui::wide_track(unread))
                .on_press(|s: &mut State| s.activity.make.filter.unread ^= true),
        );
        parts.push(
            col()
                .w_full()
                .gap(8.0)
                .child(label("Notifications from"))
                .child(from(s, true)),
        );
        let half = |from: usize, to: usize| {
            col().flex_basis(0.0).grow(1.0).min_w(0.0).children(
                CHOICES[from..to]
                    .iter()
                    .flat_map(|one| choice(s, true, one, 0.0)),
            )
        };
        parts.push(
            col().w_full().gap(4.0).child(label("Filter by")).child(
                row()
                    .w_full()
                    .gap(8.0)
                    .items_start()
                    .child(half(0, 3))
                    .child(half(3, CHOICES.len()).children(vip_and_cleared(s, true, 0.0))),
            ),
        );
        let chosen = make.filter.channels.iter().map(|id| ui::place_name(s, id));
        let sections = own_sections(s);
        let sections = sections.iter();
        let sections = sections.filter(|one| make.filter.sections.contains(&one.0));
        let chosen: Vec<String> = chosen.chain(sections.map(|one| one.1.clone())).collect();
        let field = if chosen.is_empty() {
            ui::select_empty("activity-make-in", "Channel or section…")
        } else {
            ui::select("activity-make-in", &chosen.join(", "))
        };
        parts.push(
            col()
                .w_full()
                .gap(8.0)
                .child(label("In"))
                .child(field.on_press(|s: &mut State, tx: &mut Tx| {
                    places_menu(s, "activity-make-in", true, tx);
                })),
        );
    }
    let ok = if make.name.text.trim().is_empty() || make.busy {
        ui::off_button("activity-save", "Save")
    } else {
        ui::button("activity-save", "Save", Look::Primary)
            .default_button()
            .on_press(save)
    };
    ui::modal(
        "activity-view",
        if make.id.is_some() {
            "Rename view"
        } else {
            "Create a new view"
        },
        520.0,
        parts,
        vec![
            ui::button("activity-cancel", "Cancel", Look::Plain).on_press(overlay::close),
            ok,
        ],
        overlay::close,
    )
}
