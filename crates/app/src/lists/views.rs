//! The views of a list: which one is open, what it hides, filters, sorts and groups. Also the
//! fields of the list.

use rune::{
    Align, Cursor, Cx, El, Key, KeyEvent, PayloadHoverPhase, Side, TextEdit, Tx, col, el, row,
    spacer, text, text_input,
};
use serde_json::{Value, json};
use taut_slack::Id;
use taut_slack::lists::{Column, Filter, Group, Kind, Layout, Shown, Sort, View};

use super::{Open, about, cells, fields, finish, item, load, pick, refresh, send, send_then};
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::overlay::{self, Confirm, Overlay};
use crate::state::State;
use crate::{theme, times, ui};

/// The panel that is open over a list.
pub struct Menu {
    list: Id,
    panel: Panel,
    anchor: String,
    /// The words of a filter that are open to write, with the filter's place.
    words: Option<(usize, TextEdit)>,
    /// Finds a field.
    query: TextEdit,
    /// The sort that somebody drags goes before this one.
    over: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Panel {
    Views,
    /// What the button with the sliders opens.
    Edit,
    Filter,
    Sort,
    Hide,
    Group,
}

/// The window that makes a view, or gives one another name.
pub struct Form {
    list: Id,
    /// `None` makes a new one.
    view: Option<String>,
    name: TextEdit,
    layout: Layout,
    group: Option<String>,
}

/// How long the name of a view can be.
const NAME: usize = 60;

// ---- changes ----

/// Changes the open view here and at Slack.
fn change(s: &mut State, id: &Id, change: impl FnOnce(&mut View), sent: &[&str]) {
    let Some(open) = s.lists.lists.get_mut(id) else {
        return;
    };
    let columns = open.list.columns.clone();
    let editable = open.can_edit();
    let Some(view) = open.view_mut() else { return };
    change(view);
    let key = |id: &str| {
        let column = columns.iter().find(|column| column.id == id);
        column.map_or(id, |column| &column.key).to_owned()
    };
    let mut params = vec![("list_id", id.to_string()), ("id", view.id.clone())];
    for name in sent {
        let value = match *name {
            "type" => {
                let layout = if view.layout == Layout::Board { "board" } else { "table" };
                params.push(("type", layout.to_owned()));
                continue;
            }
            "filter_set" => {
                let word = |any: bool| if any { "any" } else { "all" };
                let last = view.filters.iter().map(|filter| filter.group).max();
                let groups = (0..=last.unwrap_or(0)).filter_map(|group| {
                    let filters = view.filters.iter().filter(|filter| filter.group == group);
                    let filters: Vec<Value> = filters
                        .map(|filter| {
                            json!({"key": key(&filter.column), "column_id": filter.column,
                                "operator": filter.operator, "values": filter.values})
                        })
                        .collect();
                    let any = view.any_in.get(group) == Some(&true);
                    (group == 0 || !filters.is_empty())
                        .then(|| json!({"match": word(any), "filters": filters}))
                });
                let groups: Vec<Value> = groups.collect();
                params.push(("filters", "[]".into()));
                json!({"match": word(view.any), "groups": groups})
            }
            "sorts" => view
                .sorts
                .iter()
                .map(|sort| {
                    json!({"key": key(&sort.column), "column_id": sort.column, "ascending": sort.ascending})
                })
                .collect(),
            "grouping" => match &view.group {
                Some(group) => json!({"group_by": key(&group.column), "group_by_column_id": group.column,
                    "hide_empty_groups": group.hide_empty}),
                None => json!({"group_by": "", "group_by_column_id": "", "hide_empty_groups": false}),
            },
            "show_completed_items" => json!(view.show_done),
            "stick_column_left" => json!(view.frozen),
            _ => continue,
        };
        params.push((name, value.to_string()));
    }
    refresh(s, id);
    // A person who may only read changes what they see, and nobody else does.
    if editable {
        send(s, id, "lists.views.update", params, "change the view");
    }
}

/// Changes how the open view shows one column.
fn change_shown(s: &mut State, id: &Id, column: &str, change: Value) {
    let Some(open) = s.lists.lists.get_mut(id) else {
        return;
    };
    let Some(known) = open.list.column(column) else {
        return;
    };
    let key = known.key.clone();
    let editable = open.list.editable;
    let Some(view) = open.view_mut() else { return };
    if !view.columns.iter().any(|shown| shown.column == column) {
        view.columns.push(Shown {
            column: column.to_owned(),
            visible: true,
            width: None,
            wrap: false,
            position: "~".into(),
        });
    }
    for shown in view
        .columns
        .iter_mut()
        .filter(|shown| shown.column == column)
    {
        if let Some(visible) = change["visible"].as_bool() {
            shown.visible = visible;
        }
        if let Some(width) = change["width"].as_f64() {
            shown.width = Some(width as f32);
        }
        if let Some(wrap) = change["should_wrap_text"].as_bool() {
            shown.wrap = wrap;
        }
    }
    let view = view.id.clone();
    refresh(s, id);
    if !editable {
        return;
    }
    let mut change = change;
    change["key"] = json!(key);
    let params = vec![
        ("list_id", id.to_string()),
        ("id", view),
        ("column", change.to_string()),
    ];
    send(s, id, "lists.views.update", params, "change the view");
}

/// Follows the edge of a column that the user drags. The view keeps the width at the end.
pub fn resize(s: &mut State, id: &Id, column: &str, width: f32, done: bool) {
    let width = width.clamp(80.0, 1200.0).round();
    if done {
        return change_shown(s, id, column, json!({"width": width}));
    }
    if let Some(open) = s.lists.lists.get_mut(id) {
        for field in &mut open.columns {
            if field.column.id == column {
                field.width = width;
            }
        }
        open.version += 1;
    }
}

/// Puts a column before another one.
pub fn move_column(s: &mut State, id: &Id, column: &str, before: &str) {
    if column == before {
        return;
    }
    let Some(open) = s.lists.lists.get_mut(id) else {
        return;
    };
    // Slack counts all columns of the view, also the hidden ones.
    let Some(view) = open.view().cloned() else {
        return;
    };
    let mut every = view.clone();
    for shown in &mut every.columns {
        shown.visible = true;
    }
    let mut order: Vec<String> = open
        .list
        .shown(&every)
        .iter()
        .map(|(column, _)| column.id.clone())
        .collect();
    order.retain(|known| known != column);
    let to = order.iter().position(|known| known == before);
    let to = to.unwrap_or(order.len()).max(1);
    order.insert(to, column.to_owned());
    if let Some(view) = open.view_mut() {
        for (at, name) in order.iter().enumerate() {
            let position = format!("{:010}", 5_000_000_000 + at as i64);
            match view.columns.iter_mut().find(|shown| shown.column == *name) {
                Some(shown) => shown.position = position,
                None => view.columns.push(Shown {
                    column: name.clone(),
                    visible: true,
                    width: None,
                    wrap: false,
                    position,
                }),
            }
        }
    }
    change_shown(s, id, column, json!({"position": to}));
}

fn sort_by(s: &mut State, id: &Id, column: &str, ascending: bool) {
    let sort = Sort {
        column: column.to_owned(),
        ascending,
    };
    change(s, id, |view| view.sorts = vec![sort], &["sorts"]);
}

fn group_by(s: &mut State, id: &Id, column: Option<&str>) {
    let group = column.map(|column| Group {
        column: column.to_owned(),
        hide_empty: false,
    });
    change(s, id, |view| view.group = group, &["grouping"]);
}

fn can_group(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Select | Kind::User | Kind::Checkbox | Kind::Channel | Kind::Rating | Kind::Date
    )
}

fn first_group(open: &Open) -> Option<String> {
    let mut columns = open.list.columns.iter();
    let known = columns.find(|column| can_group(column.kind));
    known.map(|column| column.id.clone())
}

fn pick_layout(s: &mut State, id: &Id, layout: Layout) {
    let first = s.lists.lists.get(id).and_then(first_group);
    let lay = |view: &mut View| {
        view.layout = layout;
        if layout == Layout::Board && view.group.is_none() {
            view.group = first.map(|column| Group {
                column,
                hide_empty: false,
            });
        }
    };
    change(s, id, lay, &["type", "grouping"]);
}

/// Shows or hides the items that are done.
pub fn show_done(s: &mut State, id: &Id, view: &str, on: bool) {
    show(s, id, view);
    change(s, id, |view| view.show_done = on, &["show_completed_items"]);
}

/// Opens another view of the list.
pub fn show(s: &mut State, id: &Id, view: &str) {
    if let Some(open) = s.lists.lists.get_mut(id) {
        open.view = view.to_owned();
        open.at = None;
    }
    refresh(s, id);
}

// ---- the bar ----

fn button(key: impl rune::IntoMemoKey, label: &str) -> El {
    row()
        .key(key)
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .h(32.0)
        .px(12.0)
        .gap(6.0)
        .center()
        .radius(8.0)
        .border(1.0, theme::border())
        .hover_fill(theme::hover())
}

fn words(label: String) -> El {
    text(label)
        .font(theme::LABEL_BOLD)
        .color(theme::text())
        .max_w(260.0)
        .shrink()
        .truncate()
}

pub fn toolbar(s: &State, open: &Open) -> El {
    let id = &open.list.id;
    let Some(view) = open.view() else { return el() };
    let turned = s.lists.menu.as_ref().filter(|menu| menu.list == *id);
    let turned = turned.filter(|_| overlay::is_open(s, |one| matches!(one, Overlay::ListMenu)));
    let shows = |panel: Panel| turned.is_some_and(|menu| menu.panel == panel);
    let panel = |key: &'static str, label: &str, panel: Panel| {
        let id = id.clone();
        button(key, label)
            .on_press(move |s: &mut State, tx: &mut Tx| open_panel(s, &id, panel, key, tx))
    };
    let caret = || Icon::Down.el(14.0, theme::text());
    let views = panel("list-views", "Views", Panel::Views)
        .pl(15.0)
        .child(Icon::Folder.el(18.0, theme::text()))
        .child(words(view.name.clone()))
        .child(caret());
    let line = el()
        .w(2.0)
        .h(28.0)
        .mx(4.0)
        .radius(1.0)
        .fill(theme::border());
    let search_id = id.clone();
    let search = match &open.search {
        None => button("list-search", "Search this list")
            .w(50.0)
            .child(Icon::Search.el(20.0, theme::text()))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                finish(s, tx);
                if let Some(open) = s.lists.lists.get_mut(&search_id) {
                    open.search = Some(TextEdit::default());
                }
                tx.focus_when_shown("list-search-field", false);
            }),
        Some(query) => {
            let (edited, changed, keyed) = (id.clone(), id.clone(), id.clone());
            let closed = id.clone();
            row()
                .h(32.0)
                .w(260.0)
                .pl(12.0)
                .pr(2.0)
                .gap(8.0)
                .center_y()
                .radius(8.0)
                .border(1.0, theme::input_edge())
                .focus_within_ring(2.0, 0.0, theme::link())
                .child(Icon::Search.el(16.0, theme::muted()))
                .child(
                    text_input(query, theme::LABEL)
                        .key("list-search-field")
                        .label("Search this list")
                        .single_line()
                        .no_focus_ring()
                        .placeholder("Search this list", theme::faint())
                        .color(theme::text())
                        .grow(1.0)
                        .shrink()
                        .on_edit_opt(move |s: &mut State| {
                            s.lists.lists.get_mut(&edited)?.search.as_mut()
                        })
                        .on_input_change(move |s: &mut State, _: &mut Tx| refresh(s, &changed))
                        .on_input_key(move |s: &mut State, event: &KeyEvent, _: &mut Tx| {
                            let is_escape = event.key == Key::Escape;
                            if is_escape {
                                end_search(s, &keyed);
                            }
                            is_escape
                        }),
                )
                .child(
                    ui::icon_button("list-search-close", "Close the search", Icon::Close)
                        .on_press(move |s: &mut State| end_search(s, &closed)),
                )
        }
    };
    let filters = panel("list-filters", "Edit view", Panel::Edit)
        .w(46.0)
        .child(Icon::Sliders.el(20.0, theme::text()));
    let name = |column: &str| {
        let column = open.list.column(column);
        column.map(|column| column.name.clone()).unwrap_or_default()
    };
    let group = view.group.as_ref();
    let group = (group.is_some() || shows(Panel::Group)).then(|| {
        let by = group.map(|group| name(&group.column)).unwrap_or_default();
        panel("list-group", "Group by", Panel::Group)
            .child(words(format!("Group by: {by}")))
            .child(caret())
    });
    let filter = (!view.filters.is_empty() || shows(Panel::Filter)).then(|| {
        let label = match &view.filters[..] {
            [] => "Filter by".to_owned(),
            [one] => format!("{}: {}", name(&one.column), filter_words(s, open, one)),
            many => format!("Filters: {}", many.len()),
        };
        panel("list-filter", "Filter", Panel::Filter)
            .child(words(label))
            .child(caret())
    });
    let sort = (!view.sorts.is_empty() || shows(Panel::Sort)).then(|| {
        let label = match &view.sorts[..] {
            [] => "Sort by".to_owned(),
            [one] => format!("Sort by: {}", name(&one.column)),
            many => format!("Sorts: {}", many.len()),
        };
        panel("list-sort", "Sort", Panel::Sort)
            .child(words(label))
            .child(caret())
    });
    let hidden = view.columns.iter().filter(|shown| !shown.visible).count();
    let hide = (hidden > 0 || shows(Panel::Hide)).then(|| {
        panel("list-hide", "Hidden fields", Panel::Hide)
            .child(words(format!("Hidden: {hidden}")))
            .child(caret())
    });
    row()
        .w_full()
        .min_h(64.0)
        .py(16.0)
        .mt(8.0)
        .gap(8.0)
        .flex_wrap()
        .center_y()
        .child(views)
        .child(line)
        .child(search)
        .child(filters)
        .children(group)
        .children(filter)
        .children(sort)
        .children(hide)
}

fn end_search(s: &mut State, id: &Id) {
    if let Some(open) = s.lists.lists.get_mut(id) {
        open.search = None;
    }
    refresh(s, id);
}

fn open_panel(s: &mut State, id: &Id, panel: Panel, anchor: &str, tx: &mut Tx) {
    finish(s, tx);
    tx.instant();
    s.lists.menu = Some(Menu {
        list: id.clone(),
        panel,
        anchor: anchor.to_owned(),
        words: None,
        query: TextEdit::default(),
        over: None,
    });
    overlay::push(s, Overlay::ListMenu);
}

/// The button in the bar that a panel hangs on.
fn chip(panel: Panel) -> &'static str {
    match panel {
        Panel::Views => "list-views",
        Panel::Edit => "list-filters",
        Panel::Filter => "list-filter",
        Panel::Sort => "list-sort",
        Panel::Hide => "list-hide",
        Panel::Group => "list-group",
    }
}

/// Goes from the first panel to another one, which hangs on its own button.
fn turn(s: &mut State, panel: Panel, tx: &mut Tx) {
    if let Some(menu) = &mut s.lists.menu {
        menu.panel = panel;
        menu.anchor = chip(panel).to_owned();
    }
    if matches!(panel, Panel::Hide | Panel::Filter) {
        tx.focus_when_shown("list-panel-query", false);
    }
}

/// The menu of a column.
pub fn column_menu(s: &mut State, id: &Id, column: &str, anchor: &str, tx: &mut Tx) {
    let rows = column_rows(s, id, column, anchor);
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, anchor, Side::Bottom, Align::Start);
    menus::width(s, 320.0);
}

/// What a person can do with a field. New windows hang on the anchor.
pub fn column_rows(s: &State, id: &Id, column: &str, anchor: &str) -> Vec<Row> {
    let Some(open) = s.lists.lists.get(id) else {
        return Vec::new();
    };
    let (Some(known), Some(view)) = (open.list.column(column).cloned(), open.view().cloned())
    else {
        return Vec::new();
    };
    let here = || (id.clone(), column.to_owned());
    let editable = open.can_edit();
    let is_frozen = view.frozen;
    let mut rows: Vec<Row> = Vec::new();
    if editable {
        let ((list, name), near) = (here(), anchor.to_owned());
        rows.push(
            Item::new("Edit field", Icon::Edit, move |s, tx| {
                fields::edit(s, &list, &name, &near, tx);
            })
            .into(),
        );
        rows.push(Row::Line);
        if known.kind == Kind::User {
            let (list, name) = here();
            let on = known.notify;
            rows.push(
                Item::new("Notify people", Icon::Bell, move |s, _| {
                    fields::set_option(s, &list, &name, "notify_users", json!(!on));
                })
                .switch(on)
                .detail("If they have access to the list, people will be notified when mentioned in this field.")
                .into(),
            );
            rows.push(Row::Line);
        }
        let ((list, name), near) = (here(), anchor.to_owned());
        let is_primary = known.is_primary;
        rows.push(
            Item::more("Insert field", move |_| {
                let place = |label: &str, icon: Icon, place: fields::Place| -> Row {
                    let (list, near) = (list.clone(), near.clone());
                    Item::new(label, icon, move |s, tx| {
                        fields::add(s, &list, place.clone(), &near, tx);
                    })
                    .into()
                };
                let left = (!is_primary).then(|| {
                    let before = fields::Place::Before(name.clone());
                    place("Insert field left", Icon::ArrowLeft, before)
                });
                let after = fields::Place::After(name.clone());
                let right = place("Insert field right", Icon::ArrowRight, after);
                left.into_iter().chain([right]).collect()
            })
            .icon(Icon::Plus)
            .into(),
        );
    }
    let (list, name) = here();
    rows.push(
        Item::more("Sort field", move |_| {
            [
                ("Sort ascending", Icon::ArrowUp, true),
                ("Sort descending", Icon::ArrowDown, false),
            ]
            .map(|(label, icon, up)| {
                let (list, name) = (list.clone(), name.clone());
                let mut sorts = view.sorts.iter();
                let on = sorts.any(|sort| sort.column == name && sort.ascending == up);
                Item::new(label, icon, move |s, _| {
                    if on {
                        change(s, &list, |view| view.sorts.clear(), &["sorts"]);
                    } else {
                        sort_by(s, &list, &name, up);
                    }
                })
                .checked(on)
                .into()
            })
            .into()
        })
        .icon(Icon::Sort)
        .into(),
    );
    rows.push(Row::Line);
    let (list, name) = here();
    rows.push(
        Item::new("Filter", Icon::Sliders, move |s, tx| {
            add_filter(s, &list, Some(&name));
            open_panel(s, &list, Panel::Filter, chip(Panel::Filter), tx);
        })
        .into(),
    );
    if !known.is_primary {
        let (list, name) = here();
        rows.push(
            Item::new("Hide field", Icon::EyeOff, move |s, _| {
                change_shown(s, &list, &name, json!({"visible": false}));
            })
            .into(),
        );
    }
    if can_group(known.kind) {
        let (list, name) = here();
        rows.push(
            Item::new("Group by field", Icon::Group, move |s, _| {
                group_by(s, &list, Some(&name));
            })
            .into(),
        );
    }
    let is_wrapped = open
        .columns
        .iter()
        .any(|field| field.column.id == column && field.wrap);
    let (list, name) = here();
    rows.push(
        Item::new("Wrap field", Icon::Wrap, move |s, _| {
            change_shown(s, &list, &name, json!({"should_wrap_text": !is_wrapped}));
        })
        .checked(is_wrapped)
        .into(),
    );
    if known.is_primary {
        let (list, _) = here();
        rows.push(
            Item::new("Freeze field", Icon::Pin, move |s, _| {
                change(
                    s,
                    &list,
                    |view| view.frozen = !is_frozen,
                    &["stick_column_left"],
                );
            })
            .checked(is_frozen)
            .into(),
        );
        rows.push(Row::Line);
        rows.push(Row::View(|_| {
            text("This is the list’s primary field. It cannot be hidden or moved.")
                .font(theme::LABEL)
                .color(theme::muted())
                .px(24.0)
                .py(4.0)
                .wrap()
        }));
    } else if editable {
        rows.push(Row::Line);
        let (list, name) = here();
        rows.push(
            Item::new("Delete field", Icon::Trash, move |s, _| {
                fields::delete(s, &list, &name);
            })
            .danger()
            .into(),
        );
    }
    rows
}

// ---- panels ----

pub fn menu_view(s: &State, cx: &mut Cx<State>) -> El {
    let Some(menu) = &s.lists.menu else {
        return el();
    };
    let Some(open) = s.lists.lists.get(&menu.list) else {
        return el();
    };
    let Some(view) = open.view() else { return el() };
    let (width, title, body) = match menu.panel {
        Panel::Views => (400.0, "Views", views_panel(s, open, view)),
        Panel::Edit => (280.0, "Edit view", edit_panel(open, view)),
        Panel::Filter if view.filters.is_empty() => {
            (300.0, "Filter by field", first_filter(open, &menu.query))
        }
        Panel::Filter => (560.0, "Filter", filter_panel(s, open, view)),
        Panel::Sort => (464.0, "Sort fields", sort_panel(open, view, menu.over)),
        Panel::Hide => (300.0, "Hide fields", hide_panel(open, view, &menu.query)),
        Panel::Group => (300.0, "Group by", group_panel(open, view)),
    };
    let has_head = matches!(menu.panel, Panel::Views | Panel::Edit);
    let new = (menu.panel == Panel::Views && open.can_edit()).then(|| {
        let id = menu.list.clone();
        ui::icon_button("list-new-view", "New view", Icon::Plus).on_press(
            move |s: &mut State, tx: &mut Tx| {
                overlay::close(s, tx);
                show_form(s, &id, None, tx);
            },
        )
    });
    let head = has_head.then(|| {
        row()
            .w_full()
            .h(52.0)
            .pl(if menu.panel == Panel::Views {
                24.0
            } else {
                16.0
            })
            .pr(12.0)
            .gap(4.0)
            .center_y()
            .child(
                text(title)
                    .role("heading")
                    .font(theme::BODY_BOLD)
                    .color(theme::text())
                    .grow(1.0),
            )
            .children(new)
            .child(
                ui::icon_button("list-panel-close", "Close", Icon::Close).on_press(overlay::close),
            )
    });
    let surface = ui::surface(col())
        .key("list-panel")
        .role("dialog")
        .label(title)
        .w(width)
        .min_h(0.0)
        .max_h(560.0)
        .radius(6.0);
    ui::beside(
        s,
        cx,
        surface,
        &menu.anchor,
        Side::Bottom,
        Align::Start,
        4.0,
    )
    .modal_tx(true, overlay::close)
    .children(head)
    .child(
        ui::scroller("list-panel-rows")
            .pt(if has_head { 0.0 } else { 8.0 })
            .pb(if has_head { 12.0 } else { 8.0 })
            .children(body),
    )
}

/// The items that a view shows, for this user.
pub fn records_of(s: &State, open: &Open, view: &View) -> Vec<String> {
    let me = s.store().me.clone();
    let today = taut_slack::lists::date(times::day_of(times::now()));
    let look = taut_slack::lists::Look {
        me: &me,
        today: &today,
        archived: false,
        name: &|id| super::name(s, id),
    };
    let sections = open.list.sections(view, &look);
    let records = sections.iter().flat_map(|section| &section.records);
    records
        .map(|at| open.list.records[*at].id.clone())
        .collect()
}

fn views_panel(s: &State, open: &Open, here: &View) -> Vec<El> {
    let id = &open.list.id;
    let line = |view: &View| {
        let is_first = view.id == open.list.first_view;
        let is_here = view.id == here.id;
        let icon = match (is_first, view.layout) {
            (true, _) => Icon::Home,
            (_, Layout::Board) => Icon::Board,
            _ => Icon::Table,
        };
        let (color, quiet) = if is_here {
            (theme::link(), theme::link())
        } else {
            (theme::text(), theme::muted())
        };
        let (list, name) = (id.clone(), view.id.clone());
        let more_key = format!("list-view-more-{}", view.id);
        let (more_list, more_view, anchor) = (id.clone(), view.id.clone(), more_key.clone());
        row()
            .key(format!("list-view-{}", view.id))
            .role("menuitem")
            .label(view.name.clone())
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .hover_group()
            .w_full()
            .h(36.0)
            .pl(24.0)
            .pr(8.0)
            .gap(8.0)
            .center_y()
            .hover_fill(theme::hover())
            .on_press(move |s: &mut State, tx: &mut Tx| {
                overlay::close(s, tx);
                show(s, &list, &name);
            })
            .child(icon.el(20.0, color))
            .child(
                text(view.name.clone())
                    .font(theme::BODY_BOLD)
                    .color(color)
                    .shrink()
                    .truncate(),
            )
            .child(
                text(ui::count(records_of(s, open, view).len(), "item"))
                    .font(theme::LABEL)
                    .color(quiet),
            )
            .children(is_first.then(|| ui::label_tag("Default")))
            .children(is_here.then(|| Icon::Check.el(18.0, theme::link())))
            .child(spacer())
            .children(open.can_edit().then(|| {
                ui::icon_button(more_key, "More actions", Icon::More)
                    .group_opacity(0.0, 1.0)
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        let rows = view_actions(s, &more_list, &more_view);
                        menus::show(s, rows, [0.0; 2], tx);
                        menus::beside(s, anchor.clone(), Side::Bottom, Align::End);
                        menus::width(s, 240.0);
                    })
            }))
    };
    let (first, others): (Vec<&View>, Vec<&View>) = open
        .list
        .views
        .iter()
        .partition(|view| view.id == open.list.first_view);
    let both = !first.is_empty() && !others.is_empty();
    let mut out: Vec<El> = others.into_iter().map(line).collect();
    if both {
        out.push(ui::separator());
    }
    out.extend(first.into_iter().map(line));
    out
}

fn view_actions(s: &State, id: &Id, view: &str) -> Vec<Row> {
    let Some(open) = s.lists.lists.get(id) else {
        return Vec::new();
    };
    if open.list.view(view).is_none() {
        return Vec::new();
    }
    let here = || (id.clone(), view.to_owned());
    let mut rows: Vec<Row> = Vec::new();
    let (list, name) = here();
    rows.push(
        Item::new("Rename view", Icon::Edit, move |s, tx| {
            // The panel would lie over the window.
            overlay::close(s, tx);
            show_form(s, &list, Some(&name), tx);
        })
        .into(),
    );
    if open.list.first_view != view {
        let (list, name) = here();
        rows.push(
            Item::new("Set as default view", Icon::Pin, move |s, _| {
                if let Some(open) = s.lists.lists.get_mut(&list) {
                    open.list.first_view.clone_from(&name);
                }
                let params = vec![("list_id", list.to_string()), ("view_id", name.clone())];
                let what = "set the default view";
                send(s, &list, "lists.setDefaultView", params, what);
            })
            .into(),
        );
    }
    rows.push(Row::Line);
    let (list, name) = here();
    rows.push(
        Item::new("Copy link to view", Icon::Link, move |s, tx| {
            let link = format!("{}?view_id={name}", item::link(s, &list, None));
            menus::copy(s, link, "the link", tx);
        })
        .into(),
    );
    let (list, name) = here();
    rows.push(
        Item::new("Duplicate view", Icon::Copy, move |s, _| {
            duplicate(s, &list, &name)
        })
        .into(),
    );
    let (list, name) = here();
    rows.push(
        Item::new("Archive items in view", Icon::Archive, move |s, tx| {
            overlay::close(s, tx);
            about::archive_view(s, &list, &name);
        })
        .into(),
    );
    let first = &open.list.first_view;
    let others: Vec<&str> = open
        .list
        .views
        .iter()
        .map(|view| view.id.as_str())
        .filter(|id| id != first)
        .collect();
    if let Some(at) = others.iter().position(|id| *id == view) {
        rows.push(Row::Line);
        let step = |label: &str, icon: Icon, up: bool| {
            let (list, name) = here();
            Item::new(label, icon, move |s, _| step(s, &list, &name, up)).into()
        };
        if at > 0 {
            rows.push(step("Move view up", Icon::ArrowUp, true));
        }
        if at + 1 < others.len() {
            rows.push(step("Move view down", Icon::ArrowDown, false));
        }
        if at == 0 && others.len() == 1 {
            rows.pop();
        }
    }
    if open.list.views.len() > 1 {
        let (list, name) = here();
        rows.push(Row::Line);
        rows.push(
            Item::new("Delete view", Icon::Trash, move |s, tx| {
                overlay::close(s, tx);
                delete(s, &list, &name);
            })
            .danger()
            .into(),
        );
    }
    rows
}

fn delete(s: &mut State, id: &Id, view: &str) {
    let (list, name) = (id.clone(), view.to_owned());
    overlay::confirm(
        s,
        Confirm {
            title: "Are you sure you want to delete this view?".into(),
            text: "This view will be removed for everyone.".into(),
            ok: "Delete".into(),
            danger: true,
            run: std::rc::Rc::new(move |s, _| {
                if let Some(open) = s.lists.lists.get_mut(&list) {
                    open.list.views.retain(|view| view.id != name);
                }
                refresh(s, &list);
                let params = vec![("list_id", list.to_string()), ("id", name.clone())];
                send(s, &list, "lists.views.delete", params, "delete the view");
            }),
        },
    );
}

/// Moves a view up or down among the others.
fn step(s: &mut State, id: &Id, view: &str, up: bool) {
    let Some(open) = s.lists.lists.get_mut(id) else {
        return;
    };
    let views = &mut open.list.views;
    let Some(at) = views.iter().position(|known| known.id == view) else {
        return;
    };
    let first = open.list.first_view.clone();
    // The default view has its own place, below the others.
    let mut others = (0..views.len()).filter(|at| views[*at].id != first);
    let to = if up {
        others.rfind(|other| *other < at)
    } else {
        others.find(|other| *other > at)
    };
    let Some(to) = to else { return };
    let moved = views.remove(at);
    views.insert(to, moved);
    let place = |at: Option<usize>| Some(views.get(at?)?.position.clone());
    let (low, high) = (place(to.checked_sub(1)), place(Some(to + 1)));
    let position = taut_slack::lists::between(low.as_deref(), high.as_deref());
    views[to].position.clone_from(&position);
    let params = vec![
        ("list_id", id.to_string()),
        ("id", view.to_owned()),
        ("position", position),
    ];
    send(s, id, "lists.views.update", params, "move the view");
}

/// Makes another view that shows the same.
fn duplicate(s: &mut State, id: &Id, view: &str) {
    let known = s.lists.lists.get(id).and_then(|open| open.list.view(view));
    let Some(known) = known.cloned() else { return };
    make(s, id, format!("Copy of {}", known.name), known, view);
}

/// Makes a view at Slack, then gives it what the wanted one shows.
fn make(s: &mut State, id: &Id, name: String, wanted: View, like: &str) {
    let is_board = wanted.layout == Layout::Board;
    let mut params = vec![
        ("list_id", id.to_string()),
        ("name", name),
        ("type", if is_board { "board" } else { "table" }.to_owned()),
    ];
    let columns = s.lists.lists.get(id).and_then(|open| {
        let like = open.list.view(like)?;
        let columns = like.columns.iter().filter_map(|shown| {
            let column = open.list.column(&shown.column)?;
            Some(json!({"id": column.id, "key": column.key, "position": shown.position, "visible": shown.visible,
                "width": shown.width, "should_wrap_text": shown.wrap}))
        });
        Some(columns.collect::<Value>())
    });
    let columns = columns.unwrap_or_else(|| json!([]));
    params.push(("columns", columns.to_string()));
    if let Some(group) = &wanted.group {
        let key = s.lists.column(id, &group.column);
        let key = key.map_or(&group.column, |column| &column.key);
        let grouping = json!({"group_by": key, "group_by_column_id": group.column,
            "hide_empty_groups": group.hide_empty});
        params.push(("grouping", grouping.to_string()));
    }
    let list = id.clone();
    let landed = move |s: &mut State, answer: Result<Value, String>, tx: &mut Tx| match answer {
        Ok(made) => {
            let Some(open) = s.lists.lists.get_mut(&list) else {
                return;
            };
            let view = made["id"].as_str().or(made["view"]["id"].as_str());
            let view = view.unwrap_or_default().to_owned();
            open.view.clone_from(&view);
            let more = !(wanted.filters.is_empty() && wanted.sorts.is_empty());
            // The new view is here at once, and Slack's own words for it come after.
            let last = open
                .list
                .views
                .iter()
                .map(|view| view.position.as_str())
                .max();
            let position = taut_slack::lists::between(last, None);
            open.list.views.push(View {
                id: view,
                position,
                ..wanted
            });
            if more {
                change(
                    s,
                    &list,
                    |_| {},
                    &["filter_set", "sorts", "show_completed_items"],
                );
            }
            load(s, &list);
        }
        Err(error) => s.toast(format!("Could not add the view. {error}"), tx),
    };
    send_then(s, id, "lists.views.create", params, landed);
}

// ---- the window for a new view ----

fn show_form(s: &mut State, id: &Id, view: Option<&str>, tx: &mut Tx) {
    let Some(open) = s.lists.lists.get(id) else {
        return;
    };
    let known = view.and_then(|view| open.list.view(view));
    s.lists.form = Some(Form {
        list: id.clone(),
        view: view.map(str::to_owned),
        name: TextEdit::new(known.map_or("", |view| view.name.as_str())),
        layout: Layout::Table,
        group: None,
    });
    tx.instant();
    overlay::push(s, Overlay::ListView);
    tx.focus_when_shown("list-view-name", false);
}

fn save_form(s: &mut State, tx: &mut Tx) {
    let Some(form) = &s.lists.form else { return };
    let name = form.name.text.trim().to_owned();
    if name.is_empty() || name.chars().count() > NAME {
        return;
    }
    let Some(form) = s.lists.form.take() else {
        return;
    };
    overlay::close(s, tx);
    let id = form.list;
    if let Some(view) = form.view {
        if let Some(open) = s.lists.lists.get_mut(&id)
            && let Some(known) = open.list.views.iter_mut().find(|known| known.id == view)
        {
            known.name.clone_from(&name);
        }
        let params = vec![("list_id", id.to_string()), ("id", view), ("name", name)];
        return send(s, &id, "lists.views.update", params, "rename the view");
    }
    let Some(open) = s.lists.lists.get(&id) else {
        return;
    };
    let by = form
        .group
        .or_else(|| first_group(open).filter(|_| form.layout == Layout::Board));
    let like = open.view().map(|view| view.id.clone()).unwrap_or_default();
    let wanted = View {
        name: name.clone(),
        layout: form.layout,
        show_done: true,
        columns: open
            .list
            .view(&like)
            .map(|view| view.columns.clone())
            .unwrap_or_default(),
        group: by.map(|column| Group {
            column,
            hide_empty: false,
        }),
        ..View::default()
    };
    make(s, &id, name, wanted, &like);
}

pub fn form_view(s: &State, cx: &Cx<State>) -> El {
    let Some(form) = &s.lists.form else {
        return el();
    };
    let is_new = form.view.is_none();
    let left = NAME as i64 - form.name.text.chars().count() as i64;
    let ready = !form.name.text.trim().is_empty() && left >= 0;
    let label = |words: &'static str| text(words).font(theme::BODY).color(theme::text());
    let mut body = Vec::new();
    if is_new {
        body.push(
            text("Views can be seen by everyone with access to the list.")
                .font(theme::LABEL)
                .color(theme::muted())
                .wrap(),
        );
    }
    body.push(
        el().w_full()
            .child(ui::labeled_field(
                "list-view-name",
                "",
                "View name",
                &form.name,
                |s| s.lists.form.as_mut().map(|form| &mut form.name),
            ))
            .child(
                text(left.to_string())
                    .font(theme::LABEL)
                    .color(if left < 0 {
                        theme::danger()
                    } else {
                        theme::muted()
                    })
                    .pin(None, Some(9.0), Some(12.0), None),
            ),
    );
    if is_new {
        let layout = |label: &'static str, icon: Icon, layout: Layout| {
            layout_card(label, icon, form.layout == layout).on_press(move |s: &mut State| {
                if let Some(form) = &mut s.lists.form {
                    form.layout = layout;
                }
            })
        };
        body.push(label("Layout").mt(4.0));
        body.push(
            row()
                .w_full()
                .gap(8.0)
                .child(layout("Table", Icon::Table, Layout::Table))
                .child(layout("Board", Icon::Board, Layout::Board)),
        );
        let by = form.group.as_deref();
        let by = by.and_then(|by| s.lists.column(&form.list, by));
        let shown = by.map_or("Select an option…", |column| &column.name);
        let list = form.list.clone();
        body.push(label("Group by").mt(4.0));
        body.push(ui::select("list-view-group", shown).on_press(
            move |s: &mut State, tx: &mut Tx| {
                let chosen = s.lists.form.as_ref().and_then(|form| form.group.clone());
                let then = |s: &mut State, name: &str| {
                    if let Some(form) = &mut s.lists.form {
                        form.group = Some(name.to_owned());
                    }
                };
                let near = "list-view-group".to_owned();
                let chosen = chosen.unwrap_or_default();
                columns_menu(s, &list, near, &chosen, can_group, then, tx);
            },
        ));
    }
    let ok = ui::small_button(
        "list-view-save",
        if is_new { "Create" } else { "Save" },
        ui::Look::Primary,
    );
    let ok = if ready {
        ok.default_button().on_press(save_form)
    } else {
        ok.disabled(true).opacity(0.4)
    };
    let title = if is_new { "New view" } else { "Rename view" };
    let surface = ui::surface(col())
        .key("list-view-form")
        .role("dialog")
        .label(title)
        .w(300.0)
        .min_h(0.0)
        .padding(16.0)
        .gap(8.0);
    ui::beside(
        s,
        cx,
        surface,
        "list-views",
        Side::Bottom,
        Align::Start,
        4.0,
    )
    .modal_tx(true, overlay::close)
    .child(
        row()
            .w_full()
            .center_y()
            .child(
                text(title)
                    .role("heading")
                    .font(theme::BODY_BOLD)
                    .color(theme::text())
                    .grow(1.0),
            )
            .child(
                ui::icon_button("list-view-close", "Close", Icon::Close).on_press(overlay::close),
            ),
    )
    .children(body)
    .child(
        row()
            .w_full()
            .mt(12.0)
            .gap(8.0)
            .justify_end()
            .child(
                ui::small_button("list-view-cancel", "Cancel", ui::Look::Plain)
                    .on_press(overlay::close),
            )
            .child(ok),
    )
}

/// One of the big choices for how a view looks.
fn layout_card(label: &'static str, icon: Icon, on: bool) -> El {
    col()
        .key(format!("list-layout-{label}"))
        .role("radio")
        .label(label)
        .checked(on)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .grow(1.0)
        .flex_basis(0.0)
        .h(76.0)
        .gap(12.0)
        .center()
        .radius(8.0)
        .border(
            if on { 2.0 } else { 1.0 },
            if on { theme::link() } else { theme::edge() },
        )
        .hover_fill(theme::hover())
        .child(icon.el(20.0, theme::text()))
        .child(text(label).font(theme::BODY_BOLD).color(theme::text()))
}

fn entry(key: &'static str, icon: Icon, label: &str) -> El {
    ui::menu_row(key, label)
        .h(34.0)
        .px(16.0)
        .gap(14.0)
        .hover_fill(theme::hover())
        .child(icon.el(18.0, theme::muted()))
        .child(
            text(label.to_owned())
                .font(theme::BODY)
                .color(theme::text()),
        )
}

fn edit_panel(open: &Open, view: &View) -> Vec<El> {
    let go = |key, icon, label: &str, panel: Panel| {
        entry(key, icon, label).on_press(move |s: &mut State, tx: &mut Tx| turn(s, panel, tx))
    };
    let layout = |label: &'static str, icon: Icon, layout: Layout| {
        let id = open.list.id.clone();
        layout_card(label, icon, view.layout == layout)
            .on_press(move |s: &mut State| pick_layout(s, &id, layout))
    };
    vec![
        go("list-edit-filter", Icon::Filter, "Filter", Panel::Filter),
        go("list-edit-sort", Icon::Sort, "Sort", Panel::Sort),
        go("list-edit-hide", Icon::EyeOff, "Hide fields", Panel::Hide),
        go("list-edit-group", Icon::Group, "Group by", Panel::Group),
        ui::separator(),
        text("Layout")
            .font(theme::BODY_BOLD)
            .color(theme::muted())
            .px(16.0)
            .h(40.0)
            .align_y(Align::Center),
        row()
            .w_full()
            .px(16.0)
            .pt(4.0)
            .pb(4.0)
            .gap(8.0)
            .child(layout("Table", Icon::Table, Layout::Table))
            .child(layout("Board", Icon::Board, Layout::Board)),
    ]
}

/// A field of a panel that opens a menu.
fn select(key: String, label: String, width: f32) -> El {
    ui::select(&key, &label).w(width).h(32.0)
}

/// Opens a menu of the columns below the button with this key.
fn columns_menu(
    s: &mut State,
    id: &Id,
    anchor: String,
    chosen: &str,
    fits: fn(Kind) -> bool,
    then: impl Fn(&mut State, &str) + Clone + 'static,
    tx: &mut Tx,
) {
    let Some(open) = s.lists.lists.get(id) else {
        return;
    };
    let columns = open.list.columns.iter().filter(|column| fits(column.kind));
    let rows = columns.map(|column| {
        let (then, name) = (then.clone(), column.id.clone());
        Item::new(
            column.name.clone(),
            cells::icon(column.kind),
            move |s, _| {
                then(s, &name);
            },
        )
        .checked(column.id == chosen)
        .into()
    });
    let rows = rows.collect();
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, anchor, Side::Bottom, Align::Start);
    menus::width(s, 260.0);
}

fn group_panel(open: &Open, view: &View) -> Vec<El> {
    let id = &open.list.id;
    let here = view.group.as_ref();
    let line = |key: String, icon: Icon, label: &str, on: bool, column: Option<String>| {
        let id = id.clone();
        ui::menu_item(key, Some(icon), label)
            .h(34.0)
            .px(16.0)
            .hover_fill(theme::hover())
            .children(on.then(|| Icon::Check.el(18.0, theme::link())))
            .on_press(move |s: &mut State| group_by(s, &id, column.as_deref()))
    };
    let columns = open
        .list
        .columns
        .iter()
        .filter(|column| can_group(column.kind));
    let mut out: Vec<El> = columns
        .map(|column| {
            line(
                format!("list-group-by-{}", column.id),
                cells::icon(column.kind),
                &column.name,
                here.is_some_and(|group| group.column == column.id),
                Some(column.id.clone()),
            )
        })
        .collect();
    if let Some(group) = here {
        out.push(ui::separator());
        let (id, on) = (id.clone(), group.hide_empty);
        out.push(
            toggle("list-hide-empty".into(), "Hide empty groups", on).on_press(
                move |s: &mut State| {
                    let flip = |view: &mut View| {
                        if let Some(group) = &mut view.group {
                            group.hide_empty = !on;
                        }
                    };
                    change(s, &id, flip, &["grouping"]);
                },
            ),
        );
        if view.layout != Layout::Board {
            out.push(line(
                "list-no-group".into(),
                Icon::Close,
                "Remove group by",
                false,
                None,
            ));
        }
    }
    out
}

fn toggle(key: String, label: &str, on: bool) -> El {
    ui::menu_row(key, label)
        .role("switch")
        .checked(on)
        .h(34.0)
        .px(16.0)
        .hover_fill(theme::hover())
        .child(
            text(label.to_owned())
                .font(theme::BODY)
                .color(theme::text())
                .grow(1.0)
                .shrink()
                .truncate(),
        )
        .child(ui::track(on))
}

/// The field that finds a field in a panel.
fn field_query(query: &TextEdit, hint: &'static str) -> El {
    el().w_full()
        .px(12.0)
        .pt(4.0)
        .pb(8.0)
        .child(ui::search_field(
            query,
            "list-panel-query",
            hint,
            |s: &mut State| {
                let menu = s.lists.menu.get_or_insert_with(|| Menu {
                    list: Id::default(),
                    panel: Panel::Hide,
                    anchor: String::new(),
                    words: None,
                    query: TextEdit::default(),
                    over: None,
                });
                &mut menu.query
            },
        ))
}

fn hide_panel(open: &Open, view: &View, query: &TextEdit) -> Vec<El> {
    let words = query.text.trim().to_lowercase();
    let columns = open.list.columns.iter();
    let columns = columns.filter(|column| column.name.to_lowercase().contains(&words));
    let (shown, hidden): (Vec<&Column>, Vec<&Column>) = columns.partition(|column| {
        let shown = view.columns.iter().find(|shown| shown.column == column.id);
        column.is_primary || shown.is_none_or(|shown| shown.visible)
    });
    let line = |column: &Column, on: bool| {
        let (id, name) = (open.list.id.clone(), column.id.clone());
        let line = ui::menu_row(format!("list-shown-{}", column.id), &column.name)
            .role("switch")
            .checked(on)
            .h(28.0)
            .px(16.0)
            .gap(8.0)
            .child(cells::icon(column.kind).el(18.0, theme::text()))
            .child(
                text(column.name.clone())
                    .font(theme::BODY)
                    .color(theme::text())
                    .grow(1.0)
                    .shrink()
                    .truncate(),
            );
        if column.is_primary {
            return line;
        }
        let eye = if on { Icon::Eye } else { Icon::EyeOff };
        line.hover_fill(theme::hover())
            .child(eye.el(18.0, theme::text()))
            .on_press(move |s: &mut State| change_shown(s, &id, &name, json!({"visible": !on})))
    };
    let heading = |words: &'static str| {
        text(words)
            .font(theme::LABEL)
            .color(theme::muted())
            .px(16.0)
            .py(2.0)
    };
    let mut out = vec![field_query(query, "Search fields…")];
    if !shown.is_empty() {
        out.push(heading("Shown fields"));
        out.extend(shown.iter().map(|column| line(column, true)));
    }
    if !hidden.is_empty() {
        out.push(heading("Hidden fields").mt(8.0));
        out.extend(hidden.iter().map(|column| line(column, false)));
        out.push(ui::separator());
        let (id, names) = (
            open.list.id.clone(),
            hidden.iter().map(|column| column.id.clone()),
        );
        let names: Vec<String> = names.collect();
        out.push(
            entry("list-unhide", Icon::Eye, "Unhide all").on_press(move |s: &mut State| {
                for name in &names {
                    change_shown(s, &id, name, json!({"visible": true}));
                }
            }),
        );
    }
    out
}

/// The fields that the first filter can look at.
fn first_filter(open: &Open, query: &TextEdit) -> Vec<El> {
    let words = query.text.trim().to_lowercase();
    let columns = open.list.columns.iter();
    let columns = columns.filter(|column| column.name.to_lowercase().contains(&words));
    let lines = columns.map(|column| {
        let (id, name) = (open.list.id.clone(), column.id.clone());
        let icon = cells::icon(column.kind);
        ui::menu_item(
            format!("list-filter-by-{}", column.id),
            Some(icon),
            &column.name,
        )
        .h(28.0)
        .px(16.0)
        .hover_fill(theme::hover())
        .on_press(move |s: &mut State| add_filter(s, &id, Some(&name)))
    });
    [field_query(query, "Filter by field…")]
        .into_iter()
        .chain(lines)
        .collect()
}

/// A sort on its way to another place.
#[derive(Clone, Debug)]
struct DraggedSort(usize);

fn sort_panel(open: &Open, view: &View, over: Option<usize>) -> Vec<El> {
    let id = &open.list.id;
    let mut out: Vec<El> = view
        .sorts
        .iter()
        .enumerate()
        .map(|(at, sort)| {
            let name = open
                .list
                .column(&sort.column)
                .map(|column| column.name.clone());
            let key = format!("list-sort-column-{at}");
            let (list, anchor, chosen) = (id.clone(), key.clone(), sort.column.clone());
            let column = select(key, name.unwrap_or_default(), 228.0).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    let then_list = list.clone();
                    let then = move |s: &mut State, name: &str| {
                        let name = name.to_owned();
                        change(
                            s,
                            &then_list,
                            |view| view.sorts[at].column = name,
                            &["sorts"],
                        );
                    };
                    columns_menu(s, &list, anchor.clone(), &chosen, |_| true, then, tx);
                },
            );
            let up = sort.ascending;
            let list = id.clone();
            let order = if up { "Ascending" } else { "Descending" };
            let order = select(format!("list-sort-order-{at}"), order.into(), 135.0).on_press(
                move |s: &mut State| {
                    change(s, &list, |view| view.sorts[at].ascending = !up, &["sorts"]);
                },
            );
            let list = id.clone();
            let gone = ui::icon_button(format!("list-sort-gone-{at}"), "Remove", Icon::Trash)
                .on_press(move |s: &mut State| {
                    let cut = |view: &mut View| {
                        view.sorts.remove(at);
                    };
                    change(s, &list, cut, &["sorts"]);
                });
            let grip = el()
                .key(format!("list-sort-grip-{at}"))
                .role("button")
                .label("Move the sort")
                .cursor(Cursor::Grab)
                .size(16.0, 32.0)
                .center()
                .child(Icon::Grip.el(15.0, theme::muted()))
                .drag_payload(DraggedSort(at))
                .drag_preview_label("Sort")
                .on_payload_drag_end(|s: &mut State, _, _: &mut Tx| set_over(s, None));
            let list = id.clone();
            let mark = (over == Some(at)).then(|| {
                el().h(2.0)
                    .fill(theme::link())
                    .pin(Some(12.0), Some(0.0), Some(12.0), None)
            });
            panel_row()
                .accepts_payload(|_: &State, payload| {
                    payload.downcast_ref::<DraggedSort>().is_some()
                })
                .on_payload_hover(move |s: &mut State, hover, _: &mut Tx| {
                    let is_here = hover.phase() != PayloadHoverPhase::Leave;
                    set_over(s, is_here.then_some(at));
                })
                .on_payload_drop_as(move |s: &mut State, from: &DraggedSort, _, _: &mut Tx| {
                    set_over(s, None);
                    let from = from.0;
                    let put = |view: &mut View| {
                        if from < view.sorts.len() {
                            let moved = view.sorts.remove(from);
                            view.sorts
                                .insert(if from < at { at - 1 } else { at }, moved);
                        }
                    };
                    change(s, &list, put, &["sorts"]);
                })
                .child(grip)
                .child(column)
                .child(order)
                .child(gone)
                .children(mark)
        })
        .collect();
    if out.is_empty() {
        out.push(quiet("Items keep the order that people give them."));
    }
    let list = id.clone();
    out.push(
        more_row("list-add-sort", "Add sort").on_press(move |s: &mut State, tx: &mut Tx| {
            let then_list = list.clone();
            let then = move |s: &mut State, name: &str| {
                let sort = Sort {
                    column: name.to_owned(),
                    ascending: true,
                };
                change(s, &then_list, |view| view.sorts.push(sort), &["sorts"]);
            };
            columns_menu(s, &list, "list-add-sort".into(), "", |_| true, then, tx);
        }),
    );
    out
}

fn set_over(s: &mut State, over: Option<usize>) {
    if let Some(menu) = &mut s.lists.menu {
        menu.over = over;
    }
}

fn panel_row() -> El {
    row().w_full().px(16.0).py(4.0).gap(8.0).center_y()
}

fn quiet(words: &'static str) -> El {
    text(words)
        .font(theme::LABEL)
        .color(theme::muted())
        .px(16.0)
        .py(6.0)
}

fn more_row(key: &'static str, label: &str) -> El {
    entry(key, Icon::Plus, label)
}

/// The tests that a kind of column has, with their names.
fn operators(kind: Kind) -> &'static [(&'static str, &'static str)] {
    match kind {
        Kind::User | Kind::CreatedBy | Kind::EditedBy => &[
            ("equal", "is"),
            ("not_equal", "is not"),
            ("is_me", "is me"),
            ("is_not_me", "is not me"),
            ("is_empty", "is empty"),
            ("is_not_empty", "is not empty"),
        ],
        Kind::Number | Kind::Currency | Kind::Rating | Kind::Vote => &[
            ("equal", "="),
            ("not_equal", "≠"),
            ("greater_than", ">"),
            ("less_than", "<"),
            ("greater_than_or_equal", "≥"),
            ("less_than_or_equal", "≤"),
            ("is_empty", "is empty"),
            ("is_not_empty", "is not empty"),
        ],
        Kind::Checkbox => &[("equal", "is")],
        Kind::Select | Kind::Channel => &[
            ("equal", "is"),
            ("not_equal", "is not"),
            ("is_empty", "is empty"),
            ("is_not_empty", "is not empty"),
        ],
        Kind::Date | Kind::CreatedAt | Kind::EditedAt => &[
            ("equal", "is"),
            ("not_equal", "is not"),
            ("greater_than", "is after"),
            ("less_than", "is before"),
            ("is_empty", "is empty"),
            ("is_not_empty", "is not empty"),
        ],
        _ => &[
            ("contains", "contains"),
            ("does_not_contain", "does not contain"),
            ("equal", "is"),
            ("not_equal", "is not"),
            ("is_empty", "is empty"),
            ("is_not_empty", "is not empty"),
        ],
    }
}

const DAYS: &[(&str, &str)] = &[
    ("today", "Today"),
    ("yesterday", "Yesterday"),
    ("tomorrow", "Tomorrow"),
    ("this_week", "This week"),
    ("next_week", "Next week"),
    ("last_week", "Last week"),
    ("upcoming", "Upcoming"),
    ("overdue", "Overdue"),
];

fn needs_value(operator: &str) -> bool {
    !matches!(
        operator,
        "is_empty" | "is_not_empty" | "is_me" | "is_not_me"
    )
}

/// Whether a filter has all that it needs. The others hide nothing.
pub fn is_ready(filter: &Filter) -> bool {
    !needs_value(&filter.operator) || !filter.values.is_empty()
}

fn value_words(s: &State, column: &Column, values: &[String]) -> String {
    let words = values.iter().map(|value| match column.kind {
        Kind::Select => {
            let known = column.choices.iter().find(|choice| choice.id == *value);
            known.map_or_else(String::new, |choice| choice.label.clone())
        }
        Kind::User | Kind::CreatedBy | Kind::EditedBy if value == "viewer" => "Me".to_owned(),
        Kind::User | Kind::CreatedBy | Kind::EditedBy | Kind::Channel => super::name(s, value),
        Kind::Checkbox if value == "true" => "Checked".to_owned(),
        Kind::Checkbox => "Not checked".to_owned(),
        Kind::Date | Kind::CreatedAt | Kind::EditedAt => {
            let known = DAYS.iter().find(|(token, _)| token == value);
            known.map_or_else(|| cells::day(column, value), |(_, name)| (*name).to_owned())
        }
        _ => value.clone(),
    });
    words.collect::<Vec<_>>().join(", ")
}

fn filter_words(s: &State, open: &Open, filter: &Filter) -> String {
    let Some(column) = open.list.column(&filter.column) else {
        return String::new();
    };
    let operator = operators(column.kind)
        .iter()
        .find(|(operator, _)| *operator == filter.operator)
        .map_or("", |(_, name)| name);
    if needs_value(&filter.operator) {
        let values = value_words(s, column, &filter.values);
        let values = if values.is_empty() { "…" } else { &values };
        if operator == "is" {
            return values.to_owned();
        }
        return format!("{operator} {values}");
    }
    operator.to_owned()
}

fn add_filter(s: &mut State, id: &Id, column: Option<&str>) {
    let Some(open) = s.lists.lists.get(id) else {
        return;
    };
    let known = column
        .and_then(|column| open.list.column(column))
        .or_else(|| open.list.primary());
    let Some(column) = known else { return };
    let filter = Filter {
        column: column.id.clone(),
        operator: operators(column.kind)[0].0.to_owned(),
        values: match column.kind {
            Kind::Checkbox => vec!["true".into()],
            _ => Vec::new(),
        },
        group: 0,
    };
    change_filters(s, id, |view| view.filters.push(filter));
}

/// Changes the filters. One without a value waits here, and Slack does not hear of it.
fn change_filters(s: &mut State, id: &Id, run: impl FnOnce(&mut View)) {
    let Some(view) = s.lists.lists.get_mut(id).and_then(Open::view_mut) else {
        return;
    };
    let ready = |view: &View| -> Vec<Filter> {
        let filters = view.filters.iter().filter(|filter| is_ready(filter));
        filters.cloned().collect()
    };
    let before = (ready(view), view.any, view.any_in.clone());
    run(view);
    let after = (ready(view), view.any, view.any_in.clone());
    if before == after {
        return refresh(s, id);
    }
    let all = std::mem::replace(&mut view.filters, after.0);
    change(s, id, |_| {}, &["filter_set"]);
    if let Some(view) = s.lists.lists.get_mut(id).and_then(Open::view_mut) {
        view.filters = all;
    }
    refresh(s, id);
}

fn filter_panel(s: &State, open: &Open, view: &View) -> Vec<El> {
    let id = &open.list.id;
    let mut out: Vec<El> = Vec::new();
    for (at, filter) in view.filters.iter().enumerate() {
        let Some(column) = open.list.column(&filter.column) else {
            continue;
        };
        let key = format!("list-filter-column-{at}");
        let (list, anchor, chosen) = (id.clone(), key.clone(), column.id.clone());
        let which =
            select(key, column.name.clone(), 150.0).on_press(move |s: &mut State, tx: &mut Tx| {
                let then_list = list.clone();
                let then = move |s: &mut State, name: &str| {
                    let kind = s.lists.column(&then_list, name).map(|column| column.kind);
                    let operator = operators(kind.unwrap_or(Kind::Text))[0].0;
                    let filter = Filter {
                        column: name.to_owned(),
                        operator: operator.to_owned(),
                        values: Vec::new(),
                        group: 0,
                    };
                    change_filters(s, &then_list, |view| {
                        let group = view.filters[at].group;
                        view.filters[at] = Filter { group, ..filter };
                    });
                };
                columns_menu(s, &list, anchor.clone(), &chosen, |_| true, then, tx);
            });
        let known = operators(column.kind);
        let operator = known.iter().find(|(name, _)| *name == filter.operator);
        let key = format!("list-filter-operator-{at}");
        let (list, anchor, now) = (id.clone(), key.clone(), filter.operator.clone());
        let how = select(key, operator.map_or("", |(_, name)| name).to_owned(), 140.0).on_press(
            move |s: &mut State, tx: &mut Tx| {
                let rows = known.iter().map(|(operator, label)| {
                    let list = list.clone();
                    Item::plain(*label, move |s, _| {
                        change_filters(s, &list, |view| {
                            view.filters[at].operator = (*operator).to_owned();
                        });
                    })
                    .checked(*operator == now)
                    .into()
                });
                let rows = rows.collect();
                menus::show(s, rows, [0.0; 2], tx);
                menus::beside(s, anchor.clone(), Side::Bottom, Align::Start);
                menus::width(s, 200.0);
            },
        );
        let value = needs_value(&filter.operator).then(|| filter_value(s, id, at, column, filter));
        let list = id.clone();
        let gone = ui::icon_button(format!("list-filter-gone-{at}"), "Remove", Icon::Close)
            .on_press(move |s: &mut State| {
                change_filters(s, &list, |view| {
                    view.filters.remove(at);
                });
            });
        out.push(
            panel_row()
                .child(which)
                .child(how)
                .child(match value {
                    Some(value) => value,
                    None => spacer(),
                })
                .child(gone),
        );
    }
    if out.is_empty() {
        out.push(quiet("Show only the items that fit."));
    }
    let list = id.clone();
    out.push(
        more_row("list-add-filter", "Add filter")
            .on_press(move |s: &mut State| add_filter(s, &list, None)),
    );
    if view.filters.len() > 1 {
        let (list, any) = (id.clone(), view.any_in.first() == Some(&true));
        out.push(
            toggle("list-filter-any".into(), "One filter is enough", any).on_press(
                move |s: &mut State| {
                    change_filters(s, &list, |view| {
                        view.any = !any;
                        view.any_in.fill(!any);
                        view.any_in.resize(view.any_in.len().max(1), !any);
                    })
                },
            ),
        );
    }
    out
}

/// What a filter compares with.
fn filter_value(s: &State, id: &Id, at: usize, column: &Column, filter: &Filter) -> El {
    let key = format!("list-filter-value-{at}");
    let list = id.clone();
    let set = move |s: &mut State, values: Vec<String>| {
        change_filters(s, &list, |view| view.filters[at].values = values);
    };
    let label = value_words(s, column, &filter.values);
    let label = if label.is_empty() {
        "Choose…".to_owned()
    } else {
        label
    };
    let anchor = key.clone();
    let field = |label| {
        select(key.clone(), label, 0.0)
            .grow(1.0)
            .flex_basis(0.0)
            .shrink()
    };
    match column.kind {
        Kind::Select | Kind::User | Kind::Channel | Kind::CreatedBy | Kind::EditedBy => {
            let (list, chosen) = (id.clone(), filter.values.clone());
            let column_id = column.id.clone();
            let kind = match column.kind {
                Kind::CreatedBy | Kind::EditedBy => Kind::User,
                kind => kind,
            };
            field(label).on_press(move |s: &mut State, tx: &mut Tx| {
                let set = set.clone();
                let then = move |s: &mut State, chosen, _: &mut Tx| set(s, chosen);
                let then = std::rc::Rc::new(then);
                pick::open(
                    s,
                    &list,
                    (&*column_id, kind, true),
                    anchor.clone(),
                    chosen.clone(),
                    then,
                    tx,
                );
            })
        }
        Kind::Checkbox => {
            let on = filter.values.iter().any(|value| value == "true");
            field(label).on_press(move |s: &mut State| set(s, vec![(!on).to_string()]))
        }
        Kind::Date | Kind::CreatedAt | Kind::EditedAt => {
            let now = filter.values.clone();
            field(label).on_press(move |s: &mut State, tx: &mut Tx| {
                let mut rows: Vec<Row> = DAYS
                    .iter()
                    .map(|(token, label)| {
                        let set = set.clone();
                        Item::plain(*label, move |s, _| set(s, vec![(*token).to_owned()]))
                            .checked(now.iter().any(|value| value == token))
                            .into()
                    })
                    .collect();
                let (set, near) = (set.clone(), anchor.clone());
                rows.push(Row::Line);
                rows.push(
                    Item::plain("Pick a day…", move |s, tx| {
                        let set = set.clone();
                        let then = move |s: &mut State, day: i64, _: &mut Tx| {
                            set(s, vec![taut_slack::lists::date(day)]);
                        };
                        let today = times::day_of(times::now());
                        times::calendar(s, &near, today, std::rc::Rc::new(then), tx);
                    })
                    .into(),
                );
                menus::show(s, rows, [0.0; 2], tx);
                menus::beside(s, anchor.clone(), Side::Bottom, Align::Start);
                menus::width(s, 200.0);
            })
        }
        _ => {
            let menu = s.lists.menu.as_ref();
            let open = menu.and_then(|menu| menu.words.as_ref());
            if let Some((_, words)) = open.filter(|(place, _)| *place == at) {
                return text_input(words, theme::BODY)
                    .key("list-filter-words")
                    .label("Value")
                    .single_line()
                    .color(theme::text())
                    .grow(1.0)
                    .flex_basis(0.0)
                    .shrink()
                    .h(32.0)
                    .px(12.0)
                    .align_y(Align::Center)
                    .radius(8.0)
                    .border(1.0, theme::input_edge())
                    .focus_ring(2.0, -1.0, theme::link())
                    .focus_ring_always()
                    .on_edit_opt(|s: &mut State| {
                        let words = s.lists.menu.as_mut()?.words.as_mut()?;
                        Some(&mut words.1)
                    })
                    .on_input_key(|s: &mut State, event: &KeyEvent, _: &mut Tx| {
                        let is_enter = event.key == Key::Enter;
                        if is_enter {
                            keep_words(s);
                        }
                        is_enter
                    })
                    .on_focus_lost(|s: &mut State, _: &mut Tx| keep_words(s));
            }
            let now = filter.values.first().cloned();
            field(label).on_press(move |s: &mut State, tx: &mut Tx| {
                if let Some(menu) = &mut s.lists.menu {
                    let words = TextEdit::new(now.clone().unwrap_or_default());
                    menu.words = Some((at, words));
                    tx.focus_when_shown("list-filter-words", false);
                }
            })
        }
    }
}

/// Puts the words that the user wrote into their filter.
fn keep_words(s: &mut State) {
    let Some(menu) = &mut s.lists.menu else {
        return;
    };
    let Some((at, words)) = menu.words.take() else {
        return;
    };
    let id = menu.list.clone();
    let words = words.text.trim().to_owned();
    change_filters(s, &id, |view| {
        if let Some(filter) = view.filters.get_mut(at) {
            filter.values = if words.is_empty() {
                Vec::new()
            } else {
                vec![words]
            };
        }
    });
}

/// Opens the panel of a button, for the snapshots.
pub fn scene(s: &mut State, id: &Id, button: &'static str, tx: &mut Tx) {
    let panel = match button {
        "list-views" => Panel::Views,
        "list-filter" => Panel::Filter,
        "list-sort" => Panel::Sort,
        "list-hide" => Panel::Hide,
        "list-group" => Panel::Group,
        _ => Panel::Edit,
    };
    open_panel(s, id, panel, button, tx);
}

/// The window for a new view, for the snapshots.
pub fn scene_form(s: &mut State, id: &Id, tx: &mut Tx) {
    show_form(s, id, None, tx);
}
