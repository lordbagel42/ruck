//! The history of an item: each change of a value, in the side pane.

use std::rc::Rc;

use rune::{Cursor, El, Tx, col, el, row, spacer, text};
use serde_json::Value;
use taut_slack::lists::{Cell, Column, Kind};
use taut_slack::{Id, Ts};

use super::cells::{self, Place, Spot};
use super::{item, load};
use crate::documents::history;
use crate::icons::Icon;
use crate::messages::when;
use crate::overlay::{self, Confirm};
use crate::state::{Pane, State};
use crate::theme;
use crate::ui::{self, Look};

#[derive(Default)]
pub struct Ui {
    list: Id,
    record: String,
    /// Nothing while they load. The newest is the first.
    edits: Option<Result<Vec<Edit>, String>>,
    chosen: Option<String>,
}

#[derive(Clone)]
struct Edit {
    id: String,
    author: Id,
    at: Ts,
    column: Option<Column>,
    before: Option<Cell>,
    after: Option<Cell>,
}

impl Edit {
    fn from_json(value: &Value) -> Option<Self> {
        let seconds = |name: &str| value[name].as_u64().filter(|secs| *secs > 0);
        let at = seconds("date_updated").or_else(|| seconds("date_created"))?;
        let column = Column::from_json(&value["column_config"]);
        let kind = column.as_ref().map_or(Kind::Unknown, |column| column.kind);
        Some(Self {
            id: match &value["id"] {
                Value::String(id) => id.clone(),
                id => id.to_string(),
            },
            author: Id::new(value["created_by"].as_str().unwrap_or_default()),
            at: Ts(at * 1_000_000),
            before: Cell::from_edit(kind, &value["old_value"]),
            after: Cell::from_edit(kind, &value["new_value"]),
            column,
        })
    }
}

pub fn open(s: &mut State, list: &Id, record: &str, tx: &mut Tx) {
    begin(s, list, record);
    let pane = Pane::Edits {
        list: list.clone(),
        record: record.to_owned(),
    };
    s.open_pane(Some(pane), tx);
}

fn begin(s: &mut State, list: &Id, record: &str) {
    s.lists.item_edits = Ui {
        list: list.clone(),
        record: record.to_owned(),
        ..Ui::default()
    };
    fetch(s);
}

fn fetch(s: &mut State) {
    let ui = &s.lists.item_edits;
    let (list, record) = (ui.list.clone(), ui.record.clone());
    let params = vec![
        ("list_id", list.to_string()),
        ("sort_dir", "DESC".to_owned()),
        ("edited_member_id", record.clone()),
    ];
    s.ask("lists.edits.list", params, move |s, answer, _| {
        let ui = &mut s.lists.item_edits;
        if ui.list != list || ui.record != record {
            return;
        }
        let edits = answer.map(|found| {
            let edits = found["edits"].as_array().into_iter().flatten();
            edits.filter_map(Edit::from_json).collect()
        });
        ui.edits = Some(edits);
    });
}

/// Loads the history of an item whose pane came back.
pub fn tick(s: &mut State) {
    if let Some(Pane::Edits { list, record }) = s.side_pane().cloned()
        && (s.lists.item_edits.list != list || s.lists.item_edits.record != record)
    {
        begin(s, &list, &record);
    }
}

fn ask_to_restore(s: &mut State, edit: &Edit) {
    let ui = &s.lists.item_edits;
    let (list, record, id) = (ui.list.clone(), ui.record.clone(), edit.id.clone());
    let text = format!(
        "This record will be updated to match the version last edited by {} {}",
        s.user_name(&edit.author),
        history::moment(s, edit.at)
    );
    let run = move |s: &mut State, _: &mut Tx| {
        let params = vec![
            ("list_id", list.to_string()),
            ("id", record.clone()),
            ("timestamp", id.clone()),
        ];
        let list = list.clone();
        s.ask("lists.records.restore", params, move |s, answer, tx| {
            let news = match answer {
                Ok(_) => {
                    s.lists.item_edits.chosen = None;
                    fetch(s);
                    load(s, &list);
                    "Record restored"
                }
                Err(error) if error.contains("unknown_method") => {
                    "Restore is not enabled for this workspace yet."
                }
                Err(error) if error.contains("file_upload_sharing_blocked") => {
                    "This record can’t be restored because it would bring back files, and your admin has turned off file uploads in Slack Connect conversations this list is shared in."
                }
                Err(_) => "Unable to restore record.",
            };
            s.toast(news.to_owned(), tx);
        });
    };
    overlay::confirm(
        s,
        Confirm {
            title: "Restore this record?".into(),
            text,
            ok: "Restore".into(),
            danger: false,
            run: Rc::new(run),
        },
    );
}

// ---- view ----

pub fn pane(s: &State, id: &Id, record: &str) -> El {
    let known = s.lists.lists.get(id);
    let name = known.map_or(String::new(), |open| item::name(s, &open.list, record));
    let name = if name.is_empty() {
        "Untitled item".to_owned()
    } else {
        name
    };
    let (list, shown) = (id.clone(), record.to_owned());
    let subtitle = row()
        .key("item-history-name")
        .role("link")
        .label(name.clone())
        .shrink()
        .gap(4.0)
        .center_y()
        .cursor(Cursor::Pointer)
        .child(Icon::CheckList.el(14.0, theme::muted()))
        .child(
            text(name)
                .font(theme::LABEL)
                .color(theme::muted())
                .shrink()
                .truncate(),
        )
        .on_press(move |s: &mut State, tx: &mut Tx| item::open(s, &list, &shown, tx));
    let head = row()
        .w_full()
        .h(58.0)
        .pl(if ui::has_back(s) { 16.0 } else { 20.0 })
        .pr(12.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .children(ui::back(s))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(
                    text("History")
                        .role("heading")
                        .font(theme::TITLE)
                        .color(theme::text()),
                )
                .child(subtitle),
        )
        .children(ui::pane_close(s, "item-history-close"));
    let pane = col()
        .key("item-history")
        .role("complementary")
        .label("History")
        .h_full()
        .min_h(0.0)
        .child(head);
    let ui = &s.lists.item_edits;
    let edits = match &ui.edits {
        None => return pane.child(ui::loading("Loading history")),
        Some(Err(error)) => {
            return pane.child(ui::notice(Icon::Clock, "The history did not load", error));
        }
        Some(Ok(edits)) if edits.is_empty() => {
            let hint = "Changes to this item show up here.";
            return pane.child(ui::notice(Icon::Clock, "No changes yet", hint));
        }
        Some(Ok(edits)) => edits,
    };
    let is_chosen = |edit: &&Edit| Some(&edit.id) == ui.chosen.as_ref();
    let chosen = edits.iter().find(is_chosen).unwrap_or(&edits[0]);
    let rows = edits.iter();
    let rows = rows.map(|edit| line(s, id, record, edit, edit.id == chosen.id));
    let list = ui::scroller(format!("item-history-{record}"))
        .grow(1.0)
        .padding(8.0)
        .children(rows);
    let editable = known.is_some_and(|open| open.can_edit());
    let restored = chosen.clone();
    let button = editable.then(|| {
        ui::small_button("item-restore", "Restore This Version", Look::Primary)
            .on_press(move |s: &mut State, _: &mut Tx| ask_to_restore(s, &restored))
    });
    let bar = history::bar(history::viewing(s, &chosen.author, chosen.at)).children(button);
    pane.child(list).child(bar.mx(16.0).mb(16.0))
}

fn line(s: &State, list: &Id, record: &str, edit: &Edit, chosen: bool) -> El {
    let author = s.store().user(&edit.author).cloned();
    let name = s.user_name(&edit.author).to_string();
    let hours_24 = s.store().prefs.hours_24;
    let time = when::short(edit.at.secs(), hours_24);
    let head = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(ui::avatar(&s.pictures, author.as_deref(), 20.0))
        .child(
            text(name)
                .font(theme::NAME)
                .color(theme::text())
                .shrink()
                .truncate(),
        )
        .child(text(time).font(theme::LABEL).color(theme::muted()))
        .child(spacer());
    let id = edit.id.clone();
    let line = col()
        .key(format!("item-edit-{}", edit.id))
        .role("button")
        .label(format!(
            "Select version from {}",
            history::moment(s, edit.at)
        ))
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .px(16.0)
        .py(12.0)
        .gap(12.0)
        .radius(12.0)
        .child(head)
        .child(card(s, list, record, edit))
        .on_press(move |s: &mut State| s.lists.item_edits.chosen = Some(id.clone()));
    if chosen {
        line.fill(theme::surface())
    } else {
        line.hover_fill(theme::hover())
    }
}

/// The name of the field, the value before and the value after.
fn card(s: &State, list: &Id, record: &str, edit: &Edit) -> El {
    let frame = col()
        .w_full()
        .max_w(594.0)
        .px(16.0)
        .py(12.0)
        .gap(4.0)
        .radius(8.0)
        .fill(theme::bg())
        .border(1.0, theme::border());
    let Some(column) = &edit.column else {
        return frame.child(
            text("This field is gone")
                .font(theme::BODY)
                .color(theme::muted()),
        );
    };
    let field = row()
        .gap(6.0)
        .center_y()
        .child(cells::icon(column.kind).el(16.0, theme::muted()))
        .child(
            text(column.name.clone())
                .font(theme::LABEL)
                .color(theme::muted())
                .shrink()
                .truncate(),
        );
    let old = edit.before.as_ref().map(|cell| {
        let words = cells::plain(s, column, cell);
        let end = words.len();
        text(words)
            .font(theme::BODY)
            .color(theme::muted())
            .strikes([(0, end, None)])
            .wrap()
    });
    let new = edit
        .after
        .as_ref()
        .map(|cell| value(s, list, record, column, cell));
    let nothing = new
        .is_none()
        .then(|| text("No value").font(theme::BODY).color(theme::muted()));
    frame
        .child(field)
        .children(old)
        .children(new)
        .children(nothing)
}

/// A value that a press does not change.
fn value(s: &State, list: &Id, record: &str, column: &Column, cell: &Cell) -> El {
    if matches!(column.kind, Kind::Rating | Kind::Vote | Kind::File) {
        return text(cells::plain(s, column, cell))
            .font(theme::BODY)
            .color(theme::body())
            .wrap();
    }
    let spot = Spot {
        list,
        record,
        column,
        place: Place::Pane,
        wrap: true,
    };
    el().w_full().child(cells::value(s, &spot, Some(cell)))
}

#[cfg(test)]
pub fn keys(s: &State) -> Vec<String> {
    let edits = s.lists.item_edits.edits.iter().flatten().flatten();
    edits.map(|edit| format!("item-edit-{}", edit.id)).collect()
}
