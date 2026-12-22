//! The views of a list: which one is open, what it hides, filters, sorts and groups. Also the
//! fields of the list.

use std::cell::Cell as Counter;

use rune::{
    Align, Cursor, Cx, El, Key, KeyEvent, Side, TextEdit, Tx, col, el, row, spacer, text,
    text_input,
};
use serde_json::{Value, json};
use taut_slack::lists::{Choice, Column, Filter, Group, Kind, Layout, Shown, Sort, View};
use taut_slack::{Id, Ts};

use super::{Open, cells, finish, item, load, pick, refresh, send};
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

/// The dialog that makes or changes a field.
pub struct Field {
    list: Id,
    /// `None` makes a new one.
    column: Option<String>,
    /// The new field goes after this one.
    after: Option<String>,
    name: TextEdit,
    kind: &'static str,
    many: bool,
    choices: Vec<(Choice, TextEdit)>,
    currency: String,
    max: u32,
    emoji: String,
}

/// The kinds of fields that a person can add, with Slack's names.
const KINDS: &[(&str, &str, Icon)] = &[
    ("text", "Text", Icon::Text),
    ("select", "Select", Icon::List),
    ("user", "People", Icon::People),
    ("date", "Date", Icon::Calendar),
    ("checkbox", "Checkbox", Icon::CheckBox),
    ("number", "Number", Icon::Hash),
    ("currency", "Currency", Icon::Hash),
    ("rating", "Rating", Icon::Star),
    ("vote", "Vote", Icon::Heart),
    ("link", "Link", Icon::Link),
    ("channel", "Channel", Icon::HashBox),
    ("message", "Message", Icon::Message),
    ("attachment", "Attachment", Icon::Paperclip),
    ("email", "Email", Icon::Mail),
    ("phone", "Phone", Icon::Phone),
    ("created_by", "Created by", Icon::Person),
    ("last_edited_by", "Last edited by", Icon::Person),
    ("created_time", "Created time", Icon::Clock),
    ("last_edited_time", "Last edited time", Icon::Clock),
];

const CURRENCIES: &[&str] = &[
    "AUD", "BRL", "CAD", "CHF", "CLP", "EUR", "GBP", "IDR", "INR", "JPY", "MXN", "THB", "USD",
    "ZAR",
];

/// An ID for a new label, as Slack's client makes them.
pub fn fresh_choice() -> String {
    thread_local! {
        static COUNT: Counter<u64> = const { Counter::new(0) };
    }
    let count = COUNT.get();
    COUNT.set(count + 1);
    let mut seed = Ts::now()
        .0
        .wrapping_add(count.wrapping_mul(0x9e37_79b9_7f4a_7c15))
        .wrapping_mul(0xbf58_476d_1ce4_e5b9);
    seed ^= seed >> 31;
    let letters = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let tail = (0..8).map(|_| {
        let letter = letters[(seed % 36) as usize];
        seed /= 36;
        char::from(letter)
    });
    format!("Opt{}", tail.collect::<String>())
}

/// The options of a column with its choices as they are now.
pub fn options(column: &Column) -> Value {
    let mut options = match &column.options {
        Value::Object(_) => column.options.clone(),
        _ => json!({}),
    };
    if column.kind == Kind::Select {
        let choices = column.choices.iter();
        options["choices"] = choices
            .map(|choice| json!({"value": choice.id, "label": choice.label, "color": choice.color}))
            .collect();
    }
    options
}

// ---- changes ----

/// Changes the open view here and at Slack.
fn change(s: &mut State, id: &Id, change: impl FnOnce(&mut View), sent: &[&str]) {
    let Some(open) = s.lists.lists.get_mut(id) else {
        return;
    };
    let columns = open.list.columns.clone();
    let editable = open.list.editable;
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
                let filters: Value = view
                    .filters
                    .iter()
                    .map(|filter| {
                        json!({"key": key(&filter.column), "column_id": filter.column,
                            "operator": filter.operator, "values": filter.values})
                    })
                    .collect();
                params.push(("filters", "[]".into()));
                let any = if view.any { "any" } else { "all" };
                json!({"match": any, "groups": [{"match": any, "filters": filters}]})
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

fn new_view(s: &mut State, id: &Id, layout: Layout, tx: &mut Tx) {
    let Some(open) = s.lists.lists.get(id) else {
        return;
    };
    let (kind, name) = if layout == Layout::Board {
        ("board", "Board")
    } else {
        ("table", "Table")
    };
    let mut name = name.to_owned();
    let mut count = 1;
    while open.list.views.iter().any(|view| view.name == name) {
        count += 1;
        let first = name.split(' ').next().unwrap_or_default();
        name = format!("{first} {count}");
    }
    let mut params = vec![
        ("list_id", id.to_string()),
        ("name", name),
        ("type", kind.to_owned()),
        ("columns", "[]".into()),
    ];
    if let Some(column) = first_group(open).filter(|_| layout == Layout::Board) {
        let grouping =
            json!({"group_by": column, "group_by_column_id": column, "hide_empty_groups": false});
        params.push(("grouping", grouping.to_string()));
    }
    tx.instant();
    let list = id.clone();
    s.ask(
        "lists.views.create",
        params,
        move |s, result, tx| match result {
            Ok(made) => {
                if let Some(open) = s.lists.lists.get_mut(&list) {
                    open.view = made["id"].as_str().unwrap_or_default().to_owned();
                }
                load(s, &list);
            }
            Err(error) => s.toast(format!("Could not add the view. {error}"), tx),
        },
    );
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
    let group = view.group.as_ref().map(|group| {
        panel("list-group", "Group by", Panel::Group)
            .child(words(format!("Group by: {}", name(&group.column))))
            .child(caret())
    });
    let filter = (!view.filters.is_empty()).then(|| {
        let label = match &view.filters[..] {
            [one] => format!("{}: {}", name(&one.column), filter_words(s, open, one)),
            many => format!("Filters: {}", many.len()),
        };
        panel("list-filter", "Filter", Panel::Filter)
            .child(words(label))
            .child(caret())
    });
    let sort = (!view.sorts.is_empty()).then(|| {
        let label = match &view.sorts[..] {
            [one] => format!("Sort by: {}", name(&one.column)),
            many => format!("Sorts: {}", many.len()),
        };
        panel("list-sort", "Sort", Panel::Sort)
            .child(words(label))
            .child(caret())
    });
    let hidden = view.columns.iter().filter(|shown| !shown.visible).count();
    let hide = (hidden > 0).then(|| {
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
    });
    overlay::push(s, Overlay::ListMenu);
}

/// Shows another panel in the same place.
fn turn(s: &mut State, panel: Panel) {
    if let Some(menu) = &mut s.lists.menu {
        menu.panel = panel;
    }
}

/// The menu at the top right of a list.
pub fn list_menu(s: &mut State, id: &Id, tx: &mut Tx) {
    finish(s, tx);
    let (link, gone, saved, shared) = (id.clone(), id.clone(), id.clone(), id.clone());
    let editable = s.lists.lists.get(id).is_some_and(|open| open.list.editable);
    let mut rows: Vec<Row> = vec![
        Item::new("Copy link to list", Icon::Link, move |s, tx| {
            let link = item::link(s, &link, None);
            menus::copy(s, link, "the link", tx);
        })
        .into(),
        Item::new("Share this list", Icon::Forward, move |s, tx| {
            crate::documents::share::open(s, &shared, tx);
        })
        .into(),
        Item::new("Copy as CSV", Icon::Download, move |s, tx| {
            let text = csv(s, &saved);
            menus::copy(s, text, "the items", tx);
        })
        .into(),
    ];
    if editable {
        let done = s.lists.lists.get(id).and_then(|open| {
            open.list.done_column()?;
            Some(open.view()?.show_done)
        });
        if let Some(on) = done {
            let id = id.clone();
            let label = if on {
                "Hide completed items"
            } else {
                "Show completed items"
            };
            rows.push(
                Item::new(label, Icon::CheckCircle, move |s, _| {
                    change(
                        s,
                        &id,
                        |view| view.show_done = !on,
                        &["show_completed_items"],
                    );
                })
                .into(),
            );
        }
        rows.push(Row::Line);
        rows.push(
            Item::new("Delete list…", Icon::Trash, move |s, _| {
                super::delete_list(s, &gone)
            })
            .danger()
            .into(),
        );
    }
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, "list-more", Side::Bottom, Align::End);
}

/// What the open view shows, for a spreadsheet.
fn csv(s: &State, id: &Id) -> String {
    let Some(open) = s.lists.lists.get(id) else {
        return String::new();
    };
    let quote = |words: String| {
        if words.contains([',', '"', '\n']) {
            format!("\"{}\"", words.replace('"', "\"\""))
        } else {
            words
        }
    };
    let names = open
        .columns
        .iter()
        .map(|field| quote(field.column.name.clone()));
    let mut out = names.collect::<Vec<_>>().join(",");
    for record in open.shown().filter_map(|id| open.list.record(id)) {
        let cells = open.columns.iter().map(|field| {
            let cell = record.cell(&field.column);
            quote(cell.map_or(String::new(), |cell| cells::plain(s, &field.column, &cell)))
        });
        out.push('\n');
        out.push_str(&cells.collect::<Vec<_>>().join(","));
    }
    out
}

/// The menu of a column.
pub fn column_menu(s: &mut State, id: &Id, column: &str, anchor: &str, tx: &mut Tx) {
    let Some(open) = s.lists.lists.get(id) else {
        return;
    };
    let (Some(known), Some(view)) = (open.list.column(column).cloned(), open.view().cloned())
    else {
        return;
    };
    let here = || (id.clone(), column.to_owned());
    let mut rows: Vec<Row> = Vec::new();
    if open.list.editable {
        let (list, name) = here();
        rows.push(
            Item::new("Edit field", Icon::Edit, move |s, tx| {
                edit_field(s, &list, &name, tx);
            })
            .into(),
        );
        rows.push(Row::Line);
        let ((list, name), near) = (here(), anchor.to_owned());
        rows.push(
            Item::new("Insert field", Icon::Plus, move |s, tx| {
                add_field(s, &list, Some(&name), &near, tx);
            })
            .into(),
        );
    }
    let (list, name) = here();
    rows.push(
        Item::more("Sort field", move |_| {
            [("Ascending", true), ("Descending", false)]
                .map(|(label, up)| {
                    let (list, name) = (list.clone(), name.clone());
                    let on = view
                        .sorts
                        .iter()
                        .any(|sort| sort.column == name && sort.ascending == up);
                    Item::plain(label, move |s, _| {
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
            open_panel(s, &list, Panel::Filter, "list-filters", tx);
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
    let label = if is_wrapped {
        "Unwrap field"
    } else {
        "Wrap field"
    };
    rows.push(
        Item::new(label, Icon::Wrap, move |s, _| {
            change_shown(s, &list, &name, json!({"should_wrap_text": !is_wrapped}));
        })
        .into(),
    );
    if open.list.editable && !known.is_primary {
        rows.push(Row::Line);
        let (list, name) = here();
        rows.push(
            Item::new("Delete field", Icon::Trash, move |s, _| {
                delete_field(s, &list, &name);
            })
            .danger()
            .into(),
        );
    }
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, anchor, Side::Bottom, Align::Start);
    menus::width(s, 320.0);
}

fn delete_field(s: &mut State, id: &Id, column: &str) {
    let Some(column) = s.lists.column(id, column).cloned() else {
        return;
    };
    let id = id.clone();
    overlay::confirm(
        s,
        Confirm {
            title: format!("Delete “{}”?", column.name),
            text: "Every item loses its value in this field. You cannot take it back.".into(),
            ok: "Delete".into(),
            danger: true,
            run: std::rc::Rc::new(move |s, _| {
                if let Some(open) = s.lists.lists.get_mut(&id) {
                    open.list.columns.retain(|known| known.id != column.id);
                    refresh(s, &id);
                }
                let params = vec![("list_id", id.to_string()), ("key", column.key.clone())];
                send(s, &id, "lists.columns.delete", params, "delete the field");
            }),
        },
    );
}

// ---- panels ----

pub fn menu_view(s: &State, _: &mut Cx<State>) -> El {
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
        Panel::Filter => (560.0, "Filter", filter_panel(s, open, view)),
        Panel::Sort => (440.0, "Sort", sort_panel(open, view)),
        Panel::Hide => (320.0, "Hide fields", hide_panel(open, view)),
        Panel::Group => (320.0, "Group by", group_panel(open, view)),
    };
    let new = (menu.panel == Panel::Views && open.list.editable).then(|| {
        let id = menu.list.clone();
        ui::icon_button("list-new-view", "New view", Icon::Plus).on_press(
            move |s: &mut State, tx: &mut Tx| {
                let rows = [
                    ("Table", Layout::Table, Icon::Table),
                    ("Board", Layout::Board, Icon::Board),
                ]
                .map(|(label, layout, icon)| {
                    let id = id.clone();
                    Item::new(label, icon, move |s, tx| {
                        overlay::close(s, tx);
                        new_view(s, &id, layout, tx);
                    })
                    .into()
                });
                menus::show(s, rows.into(), [0.0; 2], tx);
                menus::beside(s, "list-new-view", Side::Bottom, Align::End);
                menus::width(s, 200.0);
            },
        )
    });
    let back = matches!(
        menu.panel,
        Panel::Filter | Panel::Sort | Panel::Hide | Panel::Group
    ) && menu.anchor == "list-filters";
    let back = back.then(|| {
        ui::icon_button("list-panel-back", "Back", Icon::Left)
            .ml(-8.0)
            .on_press(|s: &mut State| turn(s, Panel::Edit))
    });
    ui::surface(col())
        .key("list-panel")
        .role("dialog")
        .label(title)
        .w(width)
        .min_h(0.0)
        .max_h(560.0)
        .radius(6.0)
        .anchored_fit(menu.anchor.clone(), Side::Bottom, Align::Start, 4.0)
        .modal_tx(true, overlay::close)
        .child(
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
                .children(back)
                .child(
                    text(title)
                        .role("heading")
                        .font(theme::BODY_BOLD)
                        .color(theme::text())
                        .grow(1.0),
                )
                .children(new)
                .child(
                    ui::icon_button("list-panel-close", "Close", Icon::Close)
                        .on_press(overlay::close),
                ),
        )
        .child(ui::scroller("list-panel-rows").pb(12.0).children(body))
}

fn count_of(s: &State, open: &Open, view: &View) -> usize {
    let me = s.store().me.clone();
    let today = taut_slack::lists::date(times::day_of(times::now()));
    let look = taut_slack::lists::Look {
        me: &me,
        today: &today,
        name: &|id| super::name(s, id),
    };
    let sections = open.list.sections(view, &look);
    sections.iter().map(|section| section.records.len()).sum()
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
                text(ui::count(count_of(s, open, view), "item"))
                    .font(theme::LABEL)
                    .color(quiet),
            )
            .children(is_first.then(|| ui::label_tag("Default")))
            .children(is_here.then(|| Icon::Check.el(18.0, theme::link())))
            .child(spacer())
            .children(open.list.editable.then(|| {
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
    let Some(known) = open.list.view(view) else {
        return Vec::new();
    };
    let here = || (id.clone(), view.to_owned());
    let mut rows: Vec<Row> = Vec::new();
    let ((list, name), title) = (here(), known.name.clone());
    rows.push(
        Item::new("Rename", Icon::Edit, move |s, tx| {
            // The panel would lie over the dialog.
            overlay::close(s, tx);
            s.lists.field = Some(Field {
                list: list.clone(),
                column: Some(name.clone()),
                kind: VIEW,
                name: TextEdit::new(title.clone()),
                ..Field::new(&list)
            });
            overlay::push(s, Overlay::ListField);
            tx.focus_when_shown("list-field-name", false);
        })
        .into(),
    );
    if open.list.first_view != view {
        let (list, name) = here();
        rows.push(
            Item::new("Set as default", Icon::Home, move |s, _| {
                if let Some(open) = s.lists.lists.get_mut(&list) {
                    open.list.first_view.clone_from(&name);
                }
                let params = vec![("list_id", list.to_string()), ("view_id", name.clone())];
                send(
                    s,
                    &list,
                    "lists.setDefaultView",
                    params,
                    "set the default view",
                );
            })
            .into(),
        );
    }
    if open.list.views.len() > 1 {
        let (list, name) = here();
        rows.push(Row::Line);
        rows.push(
            Item::new("Delete view", Icon::Trash, move |s, _| {
                if let Some(open) = s.lists.lists.get_mut(&list) {
                    open.list.views.retain(|view| view.id != name);
                }
                refresh(s, &list);
                let params = vec![("list_id", list.to_string()), ("id", name.clone())];
                send(s, &list, "lists.views.delete", params, "delete the view");
            })
            .danger()
            .into(),
        );
    }
    rows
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
        entry(key, icon, label).on_press(move |s: &mut State| turn(s, panel))
    };
    let layout = |label: &'static str, icon: Icon, layout: Layout| {
        let on = view.layout == layout;
        let id = open.list.id.clone();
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
                "Remove grouping",
                false,
                None,
            ));
        }
    }
    out
}

fn toggle(key: String, label: &str, on: bool) -> El {
    let track = row()
        .w(28.0)
        .h(16.0)
        .px(2.0)
        .center_y()
        .radius(8.0)
        .fill(if on {
            theme::green()
        } else {
            theme::input_edge()
        })
        .child(
            el().size(12.0, 12.0)
                .radius(6.0)
                .ml(if on { 12.0 } else { 0.0 })
                .fill(theme::on_color()),
        );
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
        .child(track)
}

fn hide_panel(open: &Open, view: &View) -> Vec<El> {
    let columns = open.list.columns.iter().filter(|column| !column.is_primary);
    let lines = columns.map(|column| {
        let shown = view.columns.iter().find(|shown| shown.column == column.id);
        let on = shown.is_none_or(|shown| shown.visible);
        let (id, name) = (open.list.id.clone(), column.id.clone());
        toggle(format!("list-shown-{}", column.id), &column.name, on)
            .on_press(move |s: &mut State| change_shown(s, &id, &name, json!({"visible": !on})))
    });
    lines.collect()
}

fn sort_panel(open: &Open, view: &View) -> Vec<El> {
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
            let column = select(key, name.unwrap_or_default(), 200.0).on_press(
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
            let order = select(format!("list-sort-order-{at}"), order.into(), 140.0).on_press(
                move |s: &mut State| {
                    change(s, &list, |view| view.sorts[at].ascending = !up, &["sorts"]);
                },
            );
            let list = id.clone();
            let gone = ui::icon_button(format!("list-sort-gone-{at}"), "Remove", Icon::Close)
                .on_press(move |s: &mut State| {
                    let cut = |view: &mut View| {
                        view.sorts.remove(at);
                    };
                    change(s, &list, cut, &["sorts"]);
                });
            panel_row().child(column).child(order).child(gone)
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
    let before = (ready(view), view.any);
    run(view);
    let after = (ready(view), view.any);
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
                    };
                    change_filters(s, &then_list, |view| view.filters[at] = filter);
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
        let (list, any) = (id.clone(), view.any);
        out.push(
            toggle("list-filter-any".into(), "One filter is enough", any)
                .on_press(move |s: &mut State| change_filters(s, &list, |view| view.any = !any)),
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
            let mut column = column.clone();
            column.many = true;
            column.kind = match column.kind {
                Kind::CreatedBy | Kind::EditedBy => Kind::User,
                kind => kind,
            };
            field(label).on_press(move |s: &mut State, tx: &mut Tx| {
                let set = set.clone();
                let then = move |s: &mut State, chosen, _: &mut Tx| set(s, chosen);
                let then = std::rc::Rc::new(then);
                pick::open(s, &list, &column, anchor.clone(), chosen.clone(), then, tx);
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

// ---- the dialog ----

/// The dialog renames a view, and does not change a field.
const VIEW: &str = "view";

impl Field {
    fn new(list: &Id) -> Self {
        Self {
            list: list.clone(),
            column: None,
            after: None,
            name: TextEdit::default(),
            kind: "text",
            many: false,
            choices: Vec::new(),
            currency: "USD".into(),
            max: 5,
            emoji: "star".into(),
        }
    }
}

/// Asks for the kind of a new field, then opens the dialog for it.
pub fn add_field(s: &mut State, id: &Id, after: Option<&str>, anchor: &str, tx: &mut Tx) {
    finish(s, tx);
    let rows = KINDS.iter().map(|(kind, label, icon)| {
        let (list, after) = (id.clone(), after.map(str::to_owned));
        Item::new(*label, *icon, move |s, tx| {
            let mut field = Field::new(&list);
            field.kind = kind;
            field.after.clone_from(&after);
            field.many = *kind == "user";
            if *kind == "select" {
                field.choices = ["Not started", "In progress", "Done"]
                    .into_iter()
                    .zip(["gray", "blue", "green"])
                    .map(|(label, color)| new_choice(label, color))
                    .collect();
            }
            s.lists.field = Some(field);
            overlay::push(s, Overlay::ListField);
            tx.focus_when_shown("list-field-name", false);
        })
        .into()
    });
    let rows = rows.collect();
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, anchor, Side::Bottom, Align::Start);
    menus::width(s, 260.0);
}

fn new_choice(label: &str, color: &str) -> (Choice, TextEdit) {
    let choice = Choice {
        id: fresh_choice(),
        label: label.to_owned(),
        color: color.to_owned(),
    };
    (choice, TextEdit::new(label))
}

pub fn edit_field(s: &mut State, id: &Id, column: &str, tx: &mut Tx) {
    let Some(known) = s.lists.column(id, column) else {
        return;
    };
    let choices = known.choices.iter();
    let kind = KINDS.iter().find(|(kind, ..)| *kind == known.kind_name);
    let field = Field {
        column: Some(known.id.clone()),
        name: TextEdit::new(known.name.clone()),
        // Slack's own fields have kinds that nobody can pick.
        kind: kind.map_or("", |(kind, ..)| kind),
        many: known.many,
        choices: choices
            .map(|choice| (choice.clone(), TextEdit::new(choice.label.clone())))
            .collect(),
        currency: known.currency.clone(),
        max: known.max,
        emoji: known.emoji.clone(),
        ..Field::new(id)
    };
    s.lists.field = Some(field);
    overlay::push(s, Overlay::ListField);
    tx.focus_when_shown("list-field-name", false);
}

/// Saves what the dialog holds.
fn save(s: &mut State, tx: &mut Tx) {
    let Some(field) = &s.lists.field else { return };
    let name = field.name.text.trim().to_owned();
    if name.is_empty() {
        return;
    }
    let Some(field) = s.lists.field.take() else {
        return;
    };
    overlay::close(s, tx);
    let id = field.list.clone();
    if field.kind == VIEW {
        let view = field.column.unwrap_or_default();
        if let Some(open) = s.lists.lists.get_mut(&id)
            && let Some(known) = open.list.views.iter_mut().find(|known| known.id == view)
        {
            known.name.clone_from(&name);
        }
        let params = vec![("list_id", id.to_string()), ("id", view), ("name", name)];
        return send(s, &id, "lists.views.update", params, "rename the view");
    }
    let known = field.column.as_deref();
    let known = known.and_then(|column| s.lists.column(&id, column).cloned());
    let mut options = known.as_ref().map(options).unwrap_or_else(|| json!({}));
    match field.kind {
        "select" => {
            let many = if field.many {
                "multi_select"
            } else {
                "single_select"
            };
            options["format"] = json!(many);
            options["choices"] = field
                .choices
                .iter()
                .filter(|(_, label)| !label.text.trim().is_empty())
                .map(|(choice, label)| {
                    json!({"value": choice.id, "label": label.text.trim(), "color": choice.color})
                })
                .collect();
        }
        "user" | "channel" => {
            let many = if field.many {
                "multi_entity"
            } else {
                "single_entity"
            };
            options["format"] = json!(many);
        }
        "currency" => options["currency"] = json!(field.currency),
        "rating" => {
            options["max"] = json!(field.max);
            options["emoji"] = json!(format!(":{}:", field.emoji));
        }
        _ => {}
    }
    let mut params = vec![
        ("list_id", id.to_string()),
        ("name", name),
        ("options", options.to_string()),
    ];
    let list = id.clone();
    let landed = move |s: &mut State, result: Result<Value, String>, tx: &mut Tx| {
        if let Err(error) = result {
            s.toast(format!("Could not save the field. {error}"), tx);
        }
        load(s, &list);
    };
    match known {
        Some(column) => {
            params.push(("key", column.key));
            s.ask("lists.columns.update", params, landed);
        }
        None => {
            params.push(("type", field.kind.to_owned()));
            let view = s.lists.lists.get(&id).and_then(Open::view);
            params.extend(view.map(|view| ("view_id", view.id.clone())));
            let place = field.after.and_then(|after| {
                let columns = &s.lists.lists.get(&id)?.columns;
                let at = columns.iter().position(|field| field.column.id == after)?;
                Some(at + 1)
            });
            params.extend(place.map(|place| ("position", place.to_string())));
            s.ask("lists.columns.create", params, landed);
        }
    }
}

pub fn field_view(s: &State) -> El {
    let Some(field) = &s.lists.field else {
        return el();
    };
    let kind = KINDS.iter().find(|(kind, ..)| *kind == field.kind);
    let title = match (field.kind, &field.column) {
        (VIEW, _) => "Rename view".to_owned(),
        (_, Some(_)) => "Edit field".to_owned(),
        _ => format!(
            "New {} field",
            kind.map_or("", |(_, name, _)| name).to_lowercase()
        ),
    };
    let mut body = vec![ui::labeled_field(
        "list-field-name",
        "Name",
        "",
        &field.name,
        |s| s.lists.field.as_mut().map(|field| &mut field.name),
    )];
    if field.kind == "select" {
        body.push(text("Options").font(theme::BODY_BOLD).color(theme::text()));
        body.push(col().w_full().gap(8.0).children(choices(field)));
    }
    if matches!(field.kind, "select" | "user" | "channel") {
        let on = field.many;
        body.push(
            toggle("list-field-many".into(), "Allow more than one", on)
                .px(0.0)
                .on_press(move |s: &mut State| {
                    if let Some(field) = &mut s.lists.field {
                        field.many = !on;
                    }
                }),
        );
    }
    if field.kind == "currency" {
        body.push(ui::select("list-field-currency", &field.currency).on_press(
            |s: &mut State, tx: &mut Tx| {
                let now = s.lists.field.as_ref().map(|field| field.currency.clone());
                let rows = CURRENCIES.iter().map(|currency| {
                    Item::plain(*currency, move |s, _| {
                        if let Some(field) = &mut s.lists.field {
                            field.currency = (*currency).to_owned();
                        }
                    })
                    .checked(now.as_deref() == Some(currency))
                    .into()
                });
                let rows = rows.collect();
                menus::show(s, rows, [0.0; 2], tx);
                menus::beside(s, "list-field-currency", Side::Bottom, Align::Start);
            },
        ));
    }
    if field.kind == "rating" {
        let step = |key: &'static str, label: &str, icon: Icon, by: i32| {
            ui::icon_button(key, label, icon).on_press(move |s: &mut State| {
                if let Some(field) = &mut s.lists.field {
                    field.max = field.max.saturating_add_signed(by).clamp(1, 10);
                }
            })
        };
        body.push(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text("Most points")
                        .font(theme::BODY)
                        .color(theme::text())
                        .grow(1.0),
                )
                .child(step("list-field-less", "Fewer", Icon::Minus, -1))
                .child(
                    text(field.max.to_string())
                        .font(theme::BODY_BOLD)
                        .color(theme::text())
                        .w(24.0)
                        .align(Align::Center),
                )
                .child(step("list-field-plus", "More", Icon::Plus, 1)),
        );
    }
    ui::modal(
        "list-field",
        &title,
        480.0,
        body,
        vec![
            ui::button("list-field-cancel", "Cancel", ui::Look::Plain).on_press(overlay::close),
            ui::button("list-field-save", "Save", ui::Look::Primary)
                .default_button()
                .on_press(save),
        ],
        overlay::close,
    )
}

fn choices(field: &Field) -> Vec<El> {
    let mut out: Vec<El> = Vec::new();
    for (at, (choice, label)) in field.choices.iter().enumerate() {
        let colors = cells::colors(&choice.color);
        let key = format!("list-choice-color-{at}");
        let (anchor, now) = (key.clone(), choice.color.clone());
        let color = ui::plain_button(key, "Colour")
            .size(36.0, 36.0)
            .radius(8.0)
            .border(1.0, theme::input_edge())
            .child(
                el().size(20.0, 20.0)
                    .radius(4.0)
                    .fill(colors.fill)
                    .border(1.0, colors.edge)
                    .center()
                    .child(text("A").font(theme::SMALL_BOLD).color(colors.text)),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let rows = cells::PALETTE.iter().map(|(color, name)| {
                    Item::plain(*name, move |s, _| {
                        let field = s.lists.field.as_mut();
                        let choice = field.and_then(|field| field.choices.get_mut(at));
                        if let Some((choice, _)) = choice {
                            choice.color = (*color).to_owned();
                        }
                    })
                    .checked(*color == now)
                    .into()
                });
                let rows = rows.collect();
                menus::show(s, rows, [0.0; 2], tx);
                menus::beside(s, anchor.clone(), Side::Bottom, Align::Start);
                menus::width(s, 200.0);
            });
        out.push(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(color)
                .child(
                    ui::labeled_field(
                        &format!("list-choice-{at}"),
                        "",
                        "Option",
                        label,
                        move |s| {
                            let field = s.lists.field.as_mut()?;
                            field.choices.get_mut(at).map(|(_, label)| label)
                        },
                    )
                    .grow(1.0)
                    .shrink(),
                )
                .child(
                    ui::icon_button(format!("list-choice-gone-{at}"), "Remove", Icon::Close)
                        .on_press(move |s: &mut State| {
                            if let Some(field) = &mut s.lists.field {
                                field.choices.remove(at);
                            }
                        }),
                ),
        );
    }
    out.push(
        ui::menu_item("list-add-choice", Some(Icon::Plus), "Add an option")
            .px(8.0)
            .h(36.0)
            .radius(6.0)
            .hover_fill(theme::hover())
            .on_press(|s: &mut State, tx: &mut Tx| {
                if let Some(field) = &mut s.lists.field {
                    let at = field.choices.len();
                    let color = cells::PALETTE[at % cells::PALETTE.len()].0;
                    field.choices.push(new_choice("", color));
                    tx.focus_when_shown(format!("list-choice-{at}"), false);
                }
            }),
    );
    out
}

/// Opens the panel of a button, for the snapshots.
pub fn scene(s: &mut State, id: &Id, button: &'static str, tx: &mut Tx) {
    let panel = match button {
        "list-views" => Panel::Views,
        "list-filter" => Panel::Filter,
        _ => Panel::Edit,
    };
    open_panel(s, id, panel, button, tx);
}
