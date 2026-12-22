//! Lists: Slack's tables of tasks, as a page, beside a conversation or in a tab of a channel.

mod about;
mod board;
mod cells;
mod edits;
mod fields;
mod files;
pub mod history;
pub mod import;
mod item;
pub mod keep;
mod pick;
pub mod scenes;
mod table;
pub mod templates;
#[cfg(test)]
mod tests;
mod views;

pub use item::{know_comments, open as open_item, pane, talk_head};
use std::cell::RefCell;
use std::collections::VecDeque;

use rune::{Cursor, Cx, El, TextEdit, Tx, col, el, row, text, text_input};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Value, json};
use taut_slack::engine::{Cmd, Event, Source};
use taut_slack::lists::{self as model, Cell, Column, Kind, Layout, List, Section, View};
use taut_slack::model::File;
use taut_slack::{Id, Ts};

use crate::icons::Icon;
use crate::state::{Page, Pane, State};
use crate::{documents, theme, times, ui};

pub use about::{details_view, pane as list_pane};
pub use edits::pane as item_history;
pub use fields::{set_emoji as set_field_emoji, view as field_view};
pub use pick::view as pick_view;
pub use views::{form_view, menu_view};

/// The room at the left of the content.
const LEFT: f32 = 36.0;

#[derive(Default)]
pub struct Ui {
    lists: FxHashMap<Id, Open>,
    failed: FxHashMap<Id, String>,
    asked: FxHashSet<Id>,
    /// Counts what this window sent and what came back, by list. A load that crossed a change
    /// is old when it lands.
    changes: FxHashMap<Id, u64>,
    /// Changes on their way, by list. The first one is at Slack, and the others wait for its
    /// answer: calls that run at the same time can arrive in another order.
    waiting: FxHashMap<Id, VecDeque<Change>>,
    /// Lists that a view wanted to draw and did not have.
    wanted: RefCell<Vec<Id>>,
    edit: Option<Edit>,
    edits: u64,
    drag: table::Drag,
    pick: Option<pick::Pick>,
    menu: Option<views::Menu>,
    field: Option<fields::Field>,
    form: Option<views::Form>,
    /// The list that the window with the details shows.
    details: Id,
    /// What Slack told about the files in the fields.
    files: FxHashMap<Id, File>,
    wanted_files: RefCell<Vec<Id>>,
    uploads: Vec<files::Upload>,
    templates: templates::Ui,
    import: import::Import,
    keep: keep::Ui,
    history: history::Ui,
    /// The history of the item in the side pane.
    item_edits: edits::Ui,
    /// Where people shared the item that is open.
    related: item::Related,
    /// The value that was copied last, with its kind of field.
    copied: Option<(Kind, Cell)>,
}

struct Change {
    method: String,
    params: Vec<(String, String)>,
    /// What to do with the answer.
    then: Option<Then>,
}

type Then = Box<dyn FnOnce(&mut State, Result<Value, String>, &mut Tx)>;

/// A list with how this window shows it.
struct Open {
    list: List,
    /// The open view.
    view: String,
    /// The headings whose items are away.
    folded: FxHashSet<String>,
    /// The items whose parts show.
    wide: FxHashSet<String>,
    search: Option<TextEdit>,
    /// The cell that the keyboard acts on, as item and column.
    at: Option<(String, String)>,
    sections: Vec<Section>,
    lines: Vec<table::Line>,
    columns: Vec<table::Field>,
    /// The comments on the items, by the root of their thread.
    talks: FxHashMap<Ts, item::Talk>,
    /// Shows the archive in place of the items. It says whether the archive is here.
    archive: Option<bool>,
    /// The versions of the list are open, and one of them shows.
    past: Option<history::Past>,
    undo: Vec<Step>,
    redo: Vec<Step>,
    /// Grows when `lines` changes.
    version: u64,
    look: ((u64, u64), i64),
}

/// A change of a value, to take it back.
#[derive(Clone)]
struct Step {
    record: String,
    column: String,
    before: Option<Cell>,
    after: Option<Cell>,
}

/// How many changes can be taken back.
const STEPS: usize = 100;

/// A text field that is open in place of a value.
struct Edit {
    list: Id,
    what: What,
    text: TextEdit,
    /// In the pane of the item, and not in the table.
    in_pane: bool,
    /// Tells this field from the one before it, whose focus goes away later.
    number: u64,
}

impl Edit {
    fn key(number: u64) -> String {
        format!("list-edit-{number}")
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum What {
    Title,
    About,
    Cell { record: String, column: String },
}

impl Open {
    /// Nobody writes in the archive or in an old version.
    fn can_edit(&self) -> bool {
        self.list.editable && self.archive.is_none() && self.past.is_none()
    }

    fn view(&self) -> Option<&View> {
        self.list
            .view(&self.view)
            .or_else(|| self.list.views.first())
    }

    fn view_mut(&mut self) -> Option<&mut View> {
        let id = self.view()?.id.clone();
        self.list.views.iter_mut().find(|view| view.id == id)
    }

    /// The items in the order that the view shows them, without the ones in closed groups.
    fn shown(&self) -> impl Iterator<Item = &str> {
        self.lines.iter().filter_map(|line| match line {
            table::Line::Record { at, .. } => Some(self.list.records[*at].id.as_str()),
            _ => None,
        })
    }
}

/// The key of a section, which stays the same when its items change.
fn section_key(section: &Section) -> String {
    match &section.value {
        Some(value) => format!("{value:?}"),
        None => String::new(),
    }
}

impl Ui {
    fn column(&self, list: &str, column: &str) -> Option<&Column> {
        self.lists.get(list)?.list.column(column)
    }

    /// The title, once the list is loaded.
    pub fn title(&self, list: &str) -> Option<&str> {
        self.lists.get(list).map(|open| open.list.title.as_str())
    }

    fn is_editing(&self, list: &Id, what: &What, in_pane: bool) -> Option<&Edit> {
        let edit = self.edit.as_ref()?;
        (edit.list == *list && edit.what == *what && edit.in_pane == in_pane).then_some(edit)
    }
}

/// Whether this is a list that is loaded.
pub fn is_here(s: &State, id: &Id) -> bool {
    s.lists.lists.contains_key(id)
}

/// The title of a list that may not be here yet.
pub fn title(s: &State, id: &Id) -> String {
    s.lists.title(id).unwrap_or("List").to_owned()
}

/// The name of an item, and a field with its value. A list that is not here loads.
pub fn peek(s: &State, id: &Id, record: &str, column: &str) -> (String, String) {
    let Some(open) = s.lists.lists.get(id) else {
        s.lists.wanted.borrow_mut().push(id.clone());
        return Default::default();
    };
    let list = &open.list;
    let value = list.column(column).map(|column| {
        let cell = list.record(record).and_then(|record| record.cell(column));
        let value = cell.map_or(String::new(), |cell| cells::plain(s, column, &cell));
        format!("{}: {value}", column.name)
    });
    (item::name(s, list, record), value.unwrap_or_default())
}

/// The first list in a tab of a channel, for snapshots.
pub fn first(s: &State) -> (Id, Id) {
    let store = s.store();
    let mut found = store.channels().filter_map(|channel| {
        let tab = channel.tabs.iter().find(|tab| tab.kind == "list")?;
        Some((channel.id.clone(), tab.file.clone()?))
    });
    found.next().unwrap_or_default()
}

/// Opens a list as the page.
pub fn open_page(s: &mut State, list: &Id, tx: &mut Tx) {
    if s.splits(tx) {
        return open_beside(s, list, tx);
    }
    load(s, list);
    s.go(Page::List(list.clone()), tx);
}

/// Opens a list beside the page or in the split card.
pub fn open_beside(s: &mut State, list: &Id, tx: &mut Tx) {
    load(s, list);
    s.open_pane(Some(Pane::List(list.clone())), tx);
}

/// Makes a list and opens it, in a tab of the channel if there is one.
fn make(
    s: &mut State,
    channel: Option<Id>,
    mut params: Vec<(&str, String)>,
    file: Option<(String, Source)>,
) {
    if let Some(channel) = &channel {
        params.push(("context_channel_id", channel.to_string()));
    }
    let then = move |s: &mut State, result: Result<Value, String>, tx: &mut Tx| match result {
        Ok(made) => {
            let id = Id::new(made["list"]["id"].as_str().unwrap_or_default());
            let Some(channel) = channel else {
                return open_page(s, &id, tx);
            };
            let params = vec![
                ("channel_id", channel.to_string()),
                ("type", "list".into()),
                ("data", json!({"file_id": id}).to_string()),
            ];
            s.ask("conversations.addTab", params, move |s, result, tx| {
                if let Err(error) = result {
                    s.toast(format!("Could not add the tab. {error}"), tx);
                    open_page(s, &id, tx);
                } else if s.shows_channel(&channel) {
                    let tab = crate::channel_tabs::Tab::List(id);
                    crate::channel_tabs::show(s, tab, tx);
                }
            });
        }
        Err(error) => s.toast(format!("Could not make a list. {error}"), tx),
    };
    match file {
        Some((name, file)) => s.ask_with_file("lists.create", params, ("file", name, file), then),
        None => s.ask("lists.create", params, then),
    }
}

// ---- loading ----

/// Asks Slack for the newest version.
pub fn load(s: &mut State, id: &Id) {
    s.lists.asked.insert(id.clone());
    s.send(Cmd::WatchList(id.clone()));
    let list = id.clone();
    let since = s.lists.changes.get(id).copied().unwrap_or(0);
    let params = vec![("file", id.to_string())];
    s.ask("files.info", params, move |s, result, _| match result {
        Ok(found) => {
            documents::learn(s, &found["file"]);
            match List::from_json(&found["file"]) {
                Some(about) => load_records(s, about, Vec::new(), String::new(), since),
                None => {
                    let error = "Slack sent something else".to_owned();
                    s.lists.failed.insert(list, error);
                }
            }
        }
        Err(error) => {
            s.lists.failed.insert(list, error);
        }
    });
}

fn load_records(s: &mut State, mut list: List, mut known: Vec<Value>, cursor: String, since: u64) {
    let mut params = vec![
        ("list_id", list.id.to_string()),
        ("include_subtasks", "true".into()),
        ("archived", "false".into()),
        ("include_is_subscribed", "true".into()),
        ("limit", "1000".into()),
    ];
    if !cursor.is_empty() {
        params.push(("cursor", cursor));
    }
    s.ask("lists.records.list", params, move |s, result, _| {
        let mut found = match result {
            Ok(found) => found,
            Err(error) => {
                s.lists.failed.insert(list.id, error);
                return;
            }
        };
        if let Value::Array(records) = found["records"].take() {
            known.extend(records);
        }
        let next = found["response_metadata"]["next_cursor"].as_str();
        if let Some(next) = next.filter(|next| !next.is_empty()) {
            return load_records(s, list, known, next.to_owned(), since);
        }
        if s.lists.changes.get(&list.id).copied().unwrap_or(0) != since {
            return load(s, &list.id);
        }
        list.set_records(&Value::Array(known));
        land(s, list);
    });
}

/// Shows a list that arrived, and keeps how the window showed the last version.
fn land(s: &mut State, list: List) {
    let id = list.id.clone();
    s.lists.failed.remove(&id);
    match s.lists.lists.get_mut(&id) {
        Some(open) => {
            let live = open.live();
            let old = std::mem::replace(live, list);
            // The archive loads on its own.
            let old = old.records.into_iter().filter(|record| record.archived);
            live.records.extend(old);
        }
        None => {
            let open = Open {
                view: list.first_view.clone(),
                list,
                folded: FxHashSet::default(),
                wide: FxHashSet::default(),
                search: None,
                at: None,
                sections: Vec::new(),
                lines: Vec::new(),
                columns: Vec::new(),
                talks: FxHashMap::default(),
                archive: None,
                past: None,
                undo: Vec::new(),
                redo: Vec::new(),
                version: 0,
                look: Default::default(),
            };
            s.lists.lists.insert(id.clone(), open);
        }
    }
    refresh(s, &id);
    item::load_talks(s, &id, None);
}

/// Handles what the engine says about lists.
pub fn landed(s: &mut State, event: &Event) {
    match event {
        Event::Other { kind, value } if kind.starts_with("list_") => {
            let id = Id::new(value["list_id"].as_str().unwrap_or_default());
            let Some(open) = s.lists.lists.get_mut(&id) else {
                return;
            };
            match open.live().apply(kind, value) {
                Some(()) => refresh(s, &id),
                None => load(s, &id),
            }
            history::changed(s, &id);
        }
        Event::Message {
            channel, message, ..
        } => {
            let Some(root) = message.thread_ts else {
                return;
            };
            let open = s.lists.lists.values();
            let mut open = open.map(|open| &open.list);
            if let Some(list) = open.find(|list| list.comments() == *channel) {
                item::load_talks(s, &list.id.clone(), Some(root));
            }
        }
        // Nobody told about the changes while the connection was gone.
        Event::Connected { first: false } => {
            let open: Vec<Id> = s.lists.lists.keys().cloned().collect();
            for id in &open {
                load(s, id);
            }
        }
        Event::FileChanged(id) if s.lists.lists.contains_key(id) => {
            load(s, id);
            history::changed(s, id);
        }
        Event::FileGone(id) if s.lists.lists.remove(id).is_some() => {
            let news = "Somebody deleted this list".to_owned();
            s.lists.failed.insert(id.clone(), news);
        }
        _ => {}
    }
}

/// Loads what the views asked for, and sorts again after a name or the day changed.
pub fn tick(s: &mut State) -> bool {
    for id in s.lists.wanted.take() {
        if !s.lists.asked.contains(&id) {
            load(s, &id);
        }
    }
    files::load(s);
    edits::tick(s);
    let moved = history::tick(s);
    let look = (s.look(), times::day_of(times::now()));
    let old = s.lists.lists.values().filter(|open| open.look != look);
    let old: Vec<Id> = old.map(|open| open.list.id.clone()).collect();
    for id in &old {
        refresh(s, id);
    }
    moved || !old.is_empty()
}

/// Works out what the open view shows. Call after each change.
fn refresh(s: &mut State, id: &Id) {
    let Some(mut open) = s.lists.lists.remove(id) else {
        return;
    };
    let day = times::day_of(times::now());
    open.look = (s.look(), day);
    let name = |id: &str| name(s, id);
    let me = s.store().me.clone();
    let today = model::date(day);
    let look = model::Look {
        me: &me,
        today: &today,
        archived: open.archive.is_some(),
        name: &name,
    };
    let mut view = open.view().cloned().unwrap_or_default();
    if open.archive.is_some() {
        view.group = None;
    }
    let mut ready = view.clone();
    ready.filters.retain(views::is_ready);
    let mut sections = open.list.sections(&ready, &look);
    if let Some(query) = &open.search {
        let query = query.text.trim().to_lowercase();
        for section in &mut sections {
            section.records.retain(|at| {
                let record = &open.list.records[*at];
                open.list.columns.iter().any(|column| {
                    record.cell(column).is_some_and(|cell| {
                        let words = model::words(column, &cell, &look);
                        words.to_lowercase().contains(&query)
                    })
                })
            });
        }
        if !query.is_empty() && view.group.is_some() {
            sections.retain(|section| !section.records.is_empty());
        }
    }
    let columns = open.list.shown(&view).into_iter();
    let wraps = |column: &Column| {
        let shown = view.columns.iter().find(|shown| shown.column == column.id);
        shown.is_some_and(|shown| shown.wrap)
    };
    let done = open.list.done_column().map(|column| column.id.clone());
    open.columns = columns
        // The mark before the name shows it.
        .filter(|(column, _)| Some(&column.id) != done.as_ref())
        .map(|(column, width)| table::Field {
            wrap: wraps(column),
            column: column.clone(),
            width,
        })
        .collect();
    open.lines = table::lines(&open, &view, &sections);
    open.sections = sections;
    open.version += 1;
    s.lists.lists.insert(id.clone(), open);
}

/// The name of a person or a channel.
fn name(s: &State, id: &str) -> String {
    if id.starts_with(['U', 'W']) {
        s.user_name(id).to_string()
    } else {
        s.channel_name(id).to_string()
    }
}

// ---- changes ----

/// Sends a change. When it fails, the list loads again and the user hears of it.
fn send(s: &mut State, id: &Id, method: &str, params: Vec<(&str, String)>, what: &'static str) {
    let list = id.clone();
    send_then(s, id, method, params, move |s, answer, tx| {
        if let Err(error) = answer {
            s.toast(format!("Could not {what}. {error}"), tx);
            load(s, &list);
        }
    });
}

/// Sends a change, after the ones before it, and gives its answer to `then`.
fn send_then(
    s: &mut State,
    id: &Id,
    method: &str,
    params: Vec<(&str, String)>,
    then: impl FnOnce(&mut State, Result<Value, String>, &mut Tx) + 'static,
) {
    *s.lists.changes.entry(id.clone()).or_default() += 1;
    let waiting = s.lists.waiting.entry(id.clone()).or_default();
    let params = params.into_iter();
    waiting.push_back(Change {
        method: method.to_owned(),
        params: params.map(|(key, value)| (key.to_owned(), value)).collect(),
        then: Some(Box::new(then)),
    });
    if waiting.len() == 1 {
        send_first(s, id);
    }
}

fn send_first(s: &mut State, id: &Id) {
    let waiting = s.lists.waiting.get_mut(id);
    let Some(change) = waiting.and_then(VecDeque::front_mut) else {
        return;
    };
    let (method, params) = (change.method.clone(), std::mem::take(&mut change.params));
    let then = change.then.take();
    let params = params.iter().map(|(key, value)| (&**key, value.clone()));
    let list = id.clone();
    s.ask(&method, params.collect(), move |s, answer, tx| {
        *s.lists.changes.entry(list.clone()).or_default() += 1;
        if let Some(waiting) = s.lists.waiting.get_mut(&list) {
            waiting.pop_front();
        }
        send_first(s, &list);
        if let Some(then) = then {
            then(s, answer, tx);
        }
    });
}

/// Puts a value into a cell, or clears it.
fn set_cell(s: &mut State, id: &Id, record: &str, column: &str, cell: Option<Cell>) {
    let known = s.lists.lists.get(id);
    let before = known.and_then(|open| open.list.record(record)?.cells.get(column).cloned());
    let after = cell.filter(|cell| !cell.is_empty());
    let people = match (&before, &after) {
        (Some(Cell::People(old)), Some(Cell::People(new))) => new
            .iter()
            .filter(|user| !old.contains(user))
            .cloned()
            .collect(),
        (None, Some(Cell::People(new))) => new.clone(),
        _ => Vec::new(),
    };
    if !write_cell(s, id, record, column, after.clone()) {
        return;
    }
    let is_vote = s
        .lists
        .column(id, column)
        .is_none_or(|column| column.kind != Kind::User);
    if !is_vote && !people.is_empty() {
        documents::share::offer(s, id, people);
    }
    if let Some(open) = s.lists.lists.get_mut(id) {
        open.redo.clear();
        if open.undo.len() >= STEPS {
            open.undo.remove(0);
        }
        open.undo.push(Step {
            record: record.to_owned(),
            column: column.to_owned(),
            before,
            after,
        });
    }
}

/// Takes the last change of a value back, or makes it again.
fn step_back(s: &mut State, id: &Id, again: bool, tx: &mut Tx) {
    let Some(open) = s.lists.lists.get_mut(id) else {
        return;
    };
    let from = if again {
        &mut open.redo
    } else {
        &mut open.undo
    };
    let Some(step) = from.pop() else { return };
    let to = if again {
        &mut open.undo
    } else {
        &mut open.redo
    };
    to.push(step.clone());
    let cell = if again { step.after } else { step.before };
    write_cell(s, id, &step.record, &step.column, cell);
    table::go(s, id, &step.record, &step.column, tx);
}

/// Changes a value here and at Slack. Returns whether that was possible.
fn write_cell(s: &mut State, id: &Id, record: &str, column: &str, cell: Option<Cell>) -> bool {
    let Some(open) = s.lists.lists.get_mut(id) else {
        return false;
    };
    let Some(column) = open.list.column(column).cloned() else {
        return false;
    };
    let editable = open.can_edit();
    let Some(known) = open.list.record_mut(record) else {
        return false;
    };
    let cell = cell.filter(|cell| !cell.is_empty());
    if !editable || column.kind.is_fixed() || known.cell(&column) == cell {
        return false;
    }
    let mut out = model::cell_json(&column, cell.as_ref());
    out["row_id"] = json!(record);
    known.set(&column, cell);
    refresh(s, id);
    let params = vec![
        ("list_id", id.to_string()),
        ("cells", json!([out]).to_string()),
    ];
    send(s, id, "lists.cells.update", params, "change the item");
    true
}

/// Adds an item at the end of a section, or as a part of another one, and writes its name.
fn add(s: &mut State, id: &Id, section: Option<Cell>, parent: Option<&str>, tx: &mut Tx) {
    finish(s, tx);
    let Some(open) = s.lists.lists.get(id).filter(|open| open.can_edit()) else {
        return;
    };
    let Some(view) = open.view() else { return };
    let mut cells = Vec::new();
    let group = view.group.as_ref().map(|group| group.column.as_str());
    if let (Some(group), Some(cell)) = (group, &section)
        && let Some(column) = open.list.column(group)
    {
        cells.push(model::cell_json(column, Some(cell)));
    }
    for (column, values) in fields::defaults(open) {
        if section.is_some() && Some(column.id.as_str()) == group {
            continue;
        }
        let ids = || values.iter().map(|id| Id::new(id)).collect();
        let cell = match column.kind {
            Kind::User => Cell::People(ids()),
            Kind::Channel => Cell::Channels(ids()),
            _ => Cell::Choices(values.clone()),
        };
        cells.push(model::cell_json(&column, Some(&cell)));
    }
    let last = open
        .list
        .records
        .iter()
        .map(|record| record.place(&view.id))
        .max();
    let mut params = vec![
        ("list_id", id.to_string()),
        ("position", model::between(last, None)),
        ("initial_fields", Value::from(cells).to_string()),
    ];
    if let Some(parent) = parent {
        params.push(("parent_record_id", parent.to_owned()));
    }
    let (list, in_pane) = (id.clone(), parent.is_some());
    send_then(
        s,
        id,
        "lists.records.create",
        params,
        move |s, result, tx| match result {
            Ok(made) => {
                let record = made["record"]["id"].as_str().unwrap_or_default().to_owned();
                let event = json!({"id": record, "record": made["record"]});
                let Some(open) = s.lists.lists.get_mut(&list) else {
                    return;
                };
                open.live().apply("list_record_created", &event);
                let column = open.list.primary().map(|column| column.id.clone());
                let is_board = open.view().is_some_and(|view| view.layout == Layout::Board);
                refresh(s, &list);
                if is_board {
                    item::open(s, &list, &record, tx);
                }
                let what = What::Cell {
                    record,
                    column: column.unwrap_or_default(),
                };
                start_edit(s, &list, what, in_pane || is_board, tx);
            }
            Err(error) => s.toast(format!("Could not add an item. {error}"), tx),
        },
    );
}

fn delete(s: &mut State, id: &Id, record: &str, tx: &mut Tx) {
    if let Some(open) = s.lists.lists.get_mut(id) {
        let gone = json!({"id": record});
        open.list.apply("list_record_removed", &gone);
        refresh(s, id);
    }
    if matches!(s.side_pane(), Some(Pane::Item { record: shown, .. }) if shown == record) {
        s.open_pane(None, tx);
    }
    let params = vec![("list_id", id.to_string()), ("ids", record.to_owned())];
    send(
        s,
        id,
        "lists.records.deleteMultiple",
        params,
        "delete the item",
    );
}

/// Moves an item before another one, or to the end of a section. A new section gives it a value.
fn put(
    s: &mut State,
    id: &Id,
    record: &str,
    before: Option<&str>,
    section: Option<(String, Option<Cell>)>,
) {
    let Some(open) = s.lists.lists.get_mut(id).filter(|open| open.can_edit()) else {
        return;
    };
    let Some(view) = open.view().cloned() else {
        return;
    };
    let holds = |section: &&Section| {
        let mut ids = section
            .records
            .iter()
            .map(|at| open.list.records[*at].id.as_str());
        before.is_some_and(|before| ids.any(|id| id == before))
    };
    let target = match &section {
        Some((key, _)) => open
            .sections
            .iter()
            .find(|section| section_key(section) == *key),
        None => open.sections.iter().find(holds),
    };
    let Some(target) = target else { return };
    let value = target.value.clone();
    let others: Vec<&str> = target
        .records
        .iter()
        .map(|at| open.list.records[*at].id.as_str())
        .filter(|id| *id != record)
        .collect();
    let at = before.and_then(|before| others.iter().position(|id| *id == before));
    let at = at.unwrap_or(others.len());
    let above = at.checked_sub(1).and_then(|at| others.get(at)).copied();
    let position = open.list.between(&view.id, above, others.get(at).copied());
    let mut params = vec![
        ("list_id", id.to_string()),
        ("id", record.to_owned()),
        ("view_id", view.id.clone()),
        ("position", position.clone()),
    ];
    let column = view
        .group
        .as_ref()
        .and_then(|group| open.list.column(&group.column))
        .cloned();
    let Some(moved) = open.list.record_mut(record) else {
        return;
    };
    if let Some(column) = column
        && moved.cell(&column) != value
    {
        let mut cell = model::cell_json(&column, value.as_ref());
        cell["row_id"] = json!(record);
        params.push(("cells", json!([cell]).to_string()));
        moved.set(&column, value);
    }
    moved
        .view_positions
        .retain(|(known, _)| *known != view.id.to_lowercase());
    moved
        .view_positions
        .push((view.id.to_lowercase(), position));
    refresh(s, id);
    send(s, id, "lists.records.reorder", params, "move the item");
}

// ---- text fields ----

/// Opens the text field of a value.
fn start_edit(s: &mut State, id: &Id, what: What, in_pane: bool, tx: &mut Tx) {
    finish(s, tx);
    let Some(open) = s.lists.lists.get(id).filter(|open| open.can_edit()) else {
        return;
    };
    let mut text = match &what {
        What::Title => TextEdit::new(open.list.title.clone()),
        What::About => TextEdit::new(open.list.description.clone()),
        What::Cell { record, column } => {
            let Some(record) = open.list.record(record) else {
                return;
            };
            let Some(column) = open.list.column(column) else {
                return;
            };
            cells::write(s, column.kind, record.cell(column).as_ref())
        }
    };
    text.set_caret(text.text.len());
    if let What::Cell { record, column } = &what {
        let at = Some((record.clone(), column.clone()));
        if let Some(open) = s.lists.lists.get_mut(id) {
            open.at = at;
        }
    }
    s.lists.edits += 1;
    let number = s.lists.edits;
    s.lists.edit = Some(Edit {
        list: id.clone(),
        what,
        text,
        in_pane,
        number,
    });
    tx.focus_when_shown(Edit::key(number), false);
}

/// Closes the text field and saves what it holds.
pub fn finish(s: &mut State, _: &mut Tx) {
    let Some(edit) = s.lists.edit.take() else {
        return;
    };
    let id = edit.list;
    let words = edit.text.text.trim().to_owned();
    match edit.what {
        What::Cell { record, column } => {
            let Some(known) = s.lists.column(&id, &column) else {
                return;
            };
            if let Some(cell) = cells::read(known, &edit.text) {
                set_cell(s, &id, &record, &column, cell);
            }
        }
        What::Title | What::About => {
            let Some(open) = s.lists.lists.get_mut(&id) else {
                return;
            };
            let (known, name) = if edit.what == What::Title {
                (&mut open.list.title, "name")
            } else {
                (&mut open.list.description, "description")
            };
            if *known == words || (edit.what == What::Title && words.is_empty()) {
                return;
            }
            known.clone_from(&words);
            let params = vec![("id", id.to_string()), (name, words)];
            send(s, &id, "lists.update", params, "change the list");
        }
    }
}

/// The open text field. The cell, title or description gives it its place.
fn field(s: &State, edit: &Edit, rich: bool) -> El {
    let number = edit.number;
    let input = if rich {
        crate::composer::rich_input(s, &edit.text)
    } else {
        text_input(&edit.text, theme::BODY)
            .no_focus_ring()
            .caret(theme::text(), theme::selection())
            .return_inserts_newline(true)
    };
    input
        .key(Edit::key(number))
        .color(theme::body())
        .on_edit_opt(|s: &mut State| s.lists.edit.as_mut().map(|edit| &mut edit.text))
        .on_input_key(table::edit_key)
        .on_focus_lost(move |s: &mut State, tx: &mut Tx| {
            if s.lists
                .edit
                .as_ref()
                .is_some_and(|edit| edit.number == number)
            {
                finish(s, tx);
            }
        })
}

// ---- view ----

/// The list with a header, as the page.
pub fn page(s: &State, id: &Id, cx: &mut Cx<State>) -> Vec<El> {
    let title = s.lists.title(id).unwrap_or("List").to_owned();
    let header = row()
        .w_full()
        .h(50.0)
        .px(20.0)
        .gap(8.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(Icon::CheckList.el(20.0, theme::link()))
        .child(
            text(title)
                .role("heading")
                .font(theme::TITLE)
                .color(theme::text())
                .shrink()
                .truncate(),
        );
    vec![header, view(s, id, cx)]
}

/// The list alone, for a tab of a channel.
pub fn view(s: &State, id: &Id, cx: &mut Cx<State>) -> El {
    let place = el()
        .key(format!("list-{id}"))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(theme::bg());
    let Some(open) = s.lists.lists.get(id) else {
        if let Some(error) = s.lists.failed.get(id) {
            let id = id.clone();
            return place.center().child(
                ui::notice(Icon::CheckList, "This list did not open", error).child(
                    ui::button("list-retry", "Try again", ui::Look::Plain)
                        .mt(12.0)
                        .on_press(move |s: &mut State| {
                            s.lists.failed.remove(&id);
                            load(s, &id);
                        }),
                ),
            );
        }
        s.lists.wanted.borrow_mut().push(id.clone());
        return place.child(ui::loading("Loading the list"));
    };
    let key = format!("list-{id}-scroll");
    let width = cx.layout_size(&key).map_or(900.0, |[width, _]| width);
    let is_board = open.view().is_some_and(|view| view.layout == Layout::Board);
    let is_archive = open.archive.is_some();
    let is_empty = open.sections.iter().all(|one| one.records.is_empty());
    let content = if is_archive && is_empty {
        el().w(width)
            .child(about::empty_archive(s, open))
            .sticky_left(0.0)
    } else if is_board && !is_archive {
        board::view(s, open)
    } else {
        table::view(s, open)
    };
    let list = id.clone();
    place
        .child(
            col()
                .key(key)
                .w_full()
                .h_full()
                .items_start()
                .scroll_xy()
                .on_background_press(|s: &mut State, tx: &mut Tx| {
                    finish(s, tx);
                    for open in s.lists.lists.values_mut() {
                        open.at = None;
                    }
                })
                .child(top(s, open).w(width).sticky_left(0.0))
                .child(content)
                .child(el().size(1.0, 80.0)),
        )
        .children(is_archive.then(|| about::archive_bar(id)))
        .children(history::bar_over(s, open))
        .children(open.can_edit().then(|| {
            ui::plain_button("list-add", "New item")
                .size(36.0, 36.0)
                .radius(18.0)
                .fill(s.prefs.chrome().window)
                .hover_brightness(1.2)
                .shadow(2.0, 8.0, theme::shadow())
                .child(Icon::Plus.el(20.0, s.prefs.chrome().on_window))
                .pin(None, None, Some(40.0), Some(40.0))
                .on_press(move |s: &mut State, tx: &mut Tx| add(s, &list, None, None, tx))
        }))
}

/// The title, the description and the buttons.
fn top(s: &State, open: &Open) -> El {
    let (list, id) = (&open.list, open.list.id.clone());
    let press = |what: What| {
        let id = id.clone();
        move |s: &mut State, tx: &mut Tx| start_edit(s, &id, what.clone(), false, tx)
    };
    let line = |what: What, label: &str, value: &str, hint: &str, font, color| {
        let past = open.past.as_ref();
        let is_other = past.is_some_and(|past| match what {
            What::Title => past.title,
            _ => past.about,
        });
        let line = el().w_full().max_w(760.0);
        let line = if is_other {
            line.fill(theme::changed())
        } else {
            line
        };
        match s.lists.is_editing(&id, &what, false) {
            Some(edit) => line.child(
                field(s, edit, false)
                    .w_full()
                    .font(font)
                    .label(label.to_owned())
                    .color(color),
            ),
            None => {
                let empty = value.is_empty();
                let shown = text(if empty { hint } else { value }.to_owned())
                    .font(font)
                    .color(if empty { theme::faint() } else { color })
                    .wrap();
                let line = line.child(shown);
                if open.can_edit() {
                    line.key(format!("list-{label}"))
                        .role("button")
                        .label(label.to_owned())
                        .cursor(Cursor::Text)
                        .on_press(press(what))
                } else {
                    line
                }
            }
        }
    };
    let mut title_font = theme::INTRO;
    title_font.line_height = 35.0;
    let more = id.clone();
    let names = if open.archive.is_some() {
        let title = if list.title.is_empty() {
            "Untitled list"
        } else {
            &list.title
        };
        col().grow(1.0).shrink().child(
            text(format!("{title} (Archive)"))
                .role("heading")
                .font(title_font)
                .color(theme::text())
                .truncate(),
        )
    } else {
        col()
            .grow(1.0)
            .shrink()
            .gap(8.0)
            .child(line(
                What::Title,
                "Title",
                &list.title,
                "Untitled list",
                title_font,
                theme::text(),
            ))
            .child(line(
                What::About,
                "Description",
                &list.description,
                "Describe how your team plans to use this list",
                theme::BODY,
                theme::text(),
            ))
    };
    let head = row()
        .w_full()
        .items_start()
        .gap(16.0)
        .child(names)
        .child(documents::share::button(s, &id).h(36.0).mx(0.0))
        .child(
            ui::plain_button("list-more", "More actions")
                .size(36.0, 36.0)
                .radius(8.0)
                .border(1.0, theme::border())
                .hover_fill(theme::hover())
                .child(Icon::More.el(20.0, theme::text()))
                .on_press(move |s: &mut State, tx: &mut Tx| about::menu(s, &more, tx)),
        );
    col()
        .pl(LEFT)
        .pr(24.0)
        .pt(24.0)
        .child(head)
        .child(if open.archive.is_some() {
            el().h(24.0)
        } else {
            views::toolbar(s, open)
        })
}
