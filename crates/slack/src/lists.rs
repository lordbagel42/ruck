//! Lists: Slack's tables of tasks and records. This is the model, with what a view of a list
//! shows, and how changes are written for Slack.

use std::cmp::Ordering;

use rustc_hash::FxHashMap;
use serde_json::{Value, json};

use crate::body::{self, Body, Inline};
use crate::id::Id;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct List {
    pub id: Id,
    pub title: String,
    pub description: String,
    /// The name of an emoji.
    pub icon: String,
    pub editable: bool,
    pub columns: Vec<Column>,
    pub views: Vec<View>,
    /// The view to open first.
    pub first_view: String,
    pub records: Vec<Record>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub id: String,
    /// What `lists.columns.*` calls name.
    pub key: String,
    pub name: String,
    pub kind: Kind,
    /// Slack's name of the kind.
    pub kind_name: String,
    pub is_primary: bool,
    pub choices: Vec<Choice>,
    /// Holds more than one person or choice.
    pub many: bool,
    /// Tells people that somebody put them into this field.
    pub notify: bool,
    /// Shows the names of people, and not only their pictures.
    pub names: bool,
    /// Holds a first and a last day.
    pub range: bool,
    pub precision: usize,
    pub currency: String,
    /// The most stars of a rating.
    pub max: u32,
    pub emoji: String,
    pub date_format: String,
    /// As Slack sent them. A change has to send all of them.
    pub options: Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Text,
    Number,
    Currency,
    Select,
    Date,
    User,
    Checkbox,
    Email,
    Phone,
    Channel,
    Rating,
    Vote,
    File,
    Link,
    Message,
    Reference,
    CreatedBy,
    EditedBy,
    CreatedAt,
    EditedAt,
    Unknown,
}

impl Kind {
    fn new(name: &str) -> Self {
        match name {
            "text" | "rich_text" => Self::Text,
            "number" => Self::Number,
            "currency" => Self::Currency,
            "select" | "multi_select" => Self::Select,
            "date" | "due_date" | "todo_due_date" => Self::Date,
            "user" | "assignee" | "todo_assignee" => Self::User,
            "checkbox" | "completed" | "todo_completed" => Self::Checkbox,
            "email" => Self::Email,
            "phone" => Self::Phone,
            "channel" => Self::Channel,
            "rating" => Self::Rating,
            "vote" => Self::Vote,
            "attachment" | "canvas" => Self::File,
            "link" => Self::Link,
            "message" => Self::Message,
            "reference" => Self::Reference,
            "created_by" => Self::CreatedBy,
            "last_edited_by" => Self::EditedBy,
            "created_time" => Self::CreatedAt,
            "last_edited_time" => Self::EditedAt,
            _ => Self::Unknown,
        }
    }

    /// Slack fills these in itself.
    pub fn is_fixed(self) -> bool {
        matches!(
            self,
            Self::CreatedBy
                | Self::EditedBy
                | Self::CreatedAt
                | Self::EditedAt
                | Self::Reference
                | Self::Unknown
        )
    }

    fn is_time(self) -> bool {
        matches!(self, Self::Date | Self::CreatedAt | Self::EditedAt)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Choice {
    pub id: String,
    pub label: String,
    pub color: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Record {
    pub id: String,
    pub parent: Option<String>,
    pub created: i64,
    pub created_by: Id,
    pub edited: i64,
    pub edited_by: Id,
    pub position: String,
    pub view_positions: Vec<(String, String)>,
    /// The root of its comments, in the list's own channel.
    pub thread: Option<crate::id::Ts>,
    pub archived: bool,
    /// Whether the user hears of changes.
    pub follows: bool,
    pub cells: FxHashMap<String, Cell>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Text(Body),
    Number(f64),
    Choices(Vec<String>),
    /// Days such as `2026-12-22`. A range has two.
    Days(Vec<String>),
    /// Seconds since 1970.
    Time(i64),
    People(Vec<Id>),
    Check(bool),
    Words(String),
    Channels(Vec<Id>),
    Files(Vec<Id>),
    Links(Vec<(String, String)>),
    /// Addresses of messages.
    Messages(Vec<String>),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Layout {
    #[default]
    Table,
    Board,
    Other,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub id: String,
    pub name: String,
    pub layout: Layout,
    pub show_done: bool,
    /// `incomplete_items` and `completed_items` pick by the check box of a to-do list.
    pub built_in: String,
    pub columns: Vec<Shown>,
    pub filters: Vec<Filter>,
    /// Whether one group of filters is enough.
    pub any: bool,
    /// Whether one filter of a group is enough, by group.
    pub any_in: Vec<bool>,
    /// The first column stays while the others scroll.
    pub frozen: bool,
    pub sorts: Vec<Sort>,
    pub group: Option<Group>,
    pub sums: Vec<(String, String)>,
    pub position: String,
}

/// How a view shows a column.
#[derive(Clone, Debug, PartialEq)]
pub struct Shown {
    pub column: String,
    pub visible: bool,
    pub width: Option<f32>,
    pub wrap: bool,
    pub position: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Filter {
    pub column: String,
    pub operator: String,
    pub values: Vec<String>,
    /// Which group of filters it belongs to.
    pub group: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sort {
    pub column: String,
    pub ascending: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub column: String,
    pub hide_empty: bool,
}

/// Records under one heading of a grouped view.
#[derive(Clone, Debug, PartialEq)]
pub struct Section {
    /// What the records have in common. `None` is for those without a value.
    pub value: Option<Cell>,
    /// Places in `List::records`.
    pub records: Vec<usize>,
}

// ---- reading ----

fn string(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn strings(value: &Value) -> Vec<String> {
    match value {
        Value::Array(items) => items
            .iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect(),
        Value::String(item) => vec![item.clone()],
        _ => Vec::new(),
    }
}

/// Slack writes some times as text and some as numbers.
fn seconds(value: &Value) -> i64 {
    value
        .as_i64()
        .or_else(|| value.as_f64().map(|secs| secs as i64))
        .or_else(|| {
            let (secs, _) = value
                .as_str()?
                .split_once('.')
                .unwrap_or((value.as_str()?, ""));
            secs.parse().ok()
        })
        .unwrap_or(0)
}

fn array(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

impl Column {
    pub fn from_json(value: &Value) -> Option<Self> {
        let options = &value["options"];
        let kind_name = value["type"].as_str()?;
        let format = options["format"].as_str().unwrap_or_default();
        Some(Self {
            id: string(&value["id"]),
            key: value["key"].as_str().or(value["id"].as_str())?.to_owned(),
            name: string(&value["name"]),
            kind: Kind::new(kind_name),
            kind_name: kind_name.to_owned(),
            is_primary: value["is_primary_column"] == true,
            choices: array(&options["choices"])
                .map(|choice| Choice {
                    id: string(&choice["value"]),
                    label: string(&choice["label"]),
                    color: string(&choice["color"]),
                })
                .collect(),
            many: kind_name == "multi_select" || format.starts_with("multi") || kind_name == "vote",
            notify: options["notify_users"] != false,
            names: options["show_member_name"] != false,
            range: format == "range",
            precision: options["precision"].as_u64().unwrap_or(0).min(5) as usize,
            currency: string(&options["currency"]),
            max: options["max"].as_u64().unwrap_or(5).clamp(1, 10) as u32,
            emoji: options["emoji"]
                .as_str()
                .unwrap_or(match kind_name {
                    "vote" => "sparkling_heart",
                    _ => "star",
                })
                .trim_matches(':')
                .to_owned(),
            date_format: string(&options["date_format"]),
            options: options.clone(),
        })
    }
}

impl Cell {
    fn from_json(kind: Kind, value: &Value) -> Option<Self> {
        let first = |name: &str| array(&value[name]).next().cloned();
        let ids = |name: &str| -> Vec<Id> {
            strings(&value[name]).iter().map(|id| Id::new(id)).collect()
        };
        let cell = match kind {
            Kind::Text => {
                let text = value["text"].as_str().unwrap_or_default();
                Self::Text(body::parse(&value["rich_text"], text))
            }
            Kind::Number | Kind::Currency => Self::Number(first("number")?.as_f64()?),
            Kind::Rating => Self::Number(first("rating")?.as_f64()?),
            Kind::Select => Self::Choices(strings(&value["select"])),
            Kind::Date => match first("timestamp").map(|time| seconds(&time)) {
                Some(time) if time > 0 => Self::Time(time),
                _ => Self::Days(strings(&value["date"])),
            },
            Kind::User | Kind::Vote | Kind::CreatedBy | Kind::EditedBy => Self::People(ids("user")),
            Kind::Checkbox => Self::Check(value["checkbox"] == true),
            Kind::Email => Self::Words(strings(&value["email"]).into_iter().next()?),
            Kind::Phone => Self::Words(strings(&value["phone"]).into_iter().next()?),
            Kind::Channel => Self::Channels(ids("channel")),
            Kind::File => Self::Files(ids("attachment")),
            Kind::Link => Self::Links(
                array(&value["link"])
                    .map(|link| {
                        let url = string(&link["original_url"]);
                        let name = link["display_name"]
                            .as_str()
                            .filter(|name| !name.is_empty());
                        (url.clone(), name.map_or(url, str::to_owned))
                    })
                    .collect(),
            ),
            Kind::Message => Self::Messages(
                array(&value["message"])
                    .filter_map(|message| message.as_str().or(message["value"].as_str()))
                    .map(str::to_owned)
                    .collect(),
            ),
            Kind::CreatedAt | Kind::EditedAt => Self::Time(seconds(&first("timestamp")?)),
            Kind::Reference | Kind::Unknown => Self::Words(string(&value["text"])),
        };
        (!cell.is_empty()).then_some(cell)
    }

    /// Reads a value as the history of an item writes it: one text, with `|` between its parts.
    pub fn from_edit(kind: Kind, value: &Value) -> Option<Self> {
        let words = match value {
            Value::Null => return None,
            Value::String(words) => words.clone(),
            Value::Array(items) => strings(&json!(items)).join("|"),
            other => other.to_string(),
        };
        let parts = || words.split('|').filter(|part| !part.is_empty());
        let field = match kind {
            Kind::Text => match serde_json::from_str::<Value>(&words) {
                Ok(blocks @ (Value::Array(_) | Value::Object(_))) => json!({"rich_text": blocks}),
                _ => json!({"text": words}),
            },
            Kind::Number | Kind::Currency => json!({"number": [words.parse::<f64>().ok()?]}),
            Kind::Rating => json!({"rating": [words.parse::<f64>().ok()?]}),
            Kind::Select => json!({"select": parts().collect::<Vec<_>>()}),
            Kind::Date => match words.parse::<i64>() {
                Ok(time) => json!({"timestamp": [time]}),
                Err(_) => json!({"date": parts().collect::<Vec<_>>()}),
            },
            Kind::User | Kind::Vote | Kind::CreatedBy | Kind::EditedBy => {
                json!({"user": parts().collect::<Vec<_>>()})
            }
            Kind::Checkbox => json!({"checkbox": words == "true"}),
            Kind::Email => json!({"email": [words]}),
            Kind::Phone => json!({"phone": [words]}),
            Kind::Channel => json!({"channel": parts().collect::<Vec<_>>()}),
            Kind::File => json!({"attachment": parts().collect::<Vec<_>>()}),
            Kind::Link => json!({"link": [{"original_url": words}]}),
            Kind::Message => json!({"message": parts().collect::<Vec<_>>()}),
            _ => json!({"text": words}),
        };
        Self::from_json(kind, &field)
    }

    pub fn is_empty(&self) -> bool {
        match self {
            Self::Text(text) => body::plain_text(text, |_| "x".into()).trim().is_empty(),
            Self::Number(_) | Self::Time(_) => false,
            Self::Check(on) => !on,
            Self::Choices(items) | Self::Days(items) | Self::Messages(items) => items.is_empty(),
            Self::People(ids) | Self::Channels(ids) | Self::Files(ids) => ids.is_empty(),
            Self::Words(text) => text.trim().is_empty(),
            Self::Links(links) => links.is_empty(),
        }
    }
}

/// A cell for `lists.cells.update`. No value clears it.
pub fn cell_json(column: &Column, cell: Option<&Cell>) -> Value {
    let mut out = json!({"column_id": column.id});
    let (name, value) = match (column.kind, cell) {
        (Kind::Text, Some(Cell::Text(text))) => ("rich_text", body::to_blocks(text)),
        (Kind::Text, _) => ("rich_text", json!([])),
        (Kind::Number | Kind::Currency, Some(Cell::Number(number))) => ("number", json!([number])),
        (Kind::Number | Kind::Currency, _) => ("number", json!([])),
        (Kind::Rating, Some(Cell::Number(stars))) => ("rating", json!([*stars as u32])),
        (Kind::Rating, _) => ("rating", json!([])),
        (Kind::Select, Some(Cell::Choices(choices))) => ("select", json!(choices)),
        (Kind::Select, _) => ("select", json!([])),
        (Kind::Date, Some(Cell::Time(time))) => ("timestamp", json!([time])),
        (Kind::Date, Some(Cell::Days(days))) => ("date", json!(days)),
        (Kind::Date, _) => ("date", json!([])),
        (Kind::User | Kind::Vote, Some(Cell::People(people))) => ("user", json!(people)),
        (Kind::User | Kind::Vote, _) => ("user", json!([])),
        (Kind::Checkbox, cell) => ("checkbox", json!(cell == Some(&Cell::Check(true)))),
        (Kind::Email, Some(Cell::Words(text))) => ("email", json!([text.trim()])),
        (Kind::Email, _) => ("email", json!([])),
        (Kind::Phone, Some(Cell::Words(text))) => ("phone", json!([text.trim()])),
        (Kind::Phone, _) => ("phone", json!([])),
        (Kind::Channel, Some(Cell::Channels(channels))) => ("channel", json!(channels)),
        (Kind::Channel, _) => ("channel", json!([])),
        (Kind::File, Some(Cell::Files(files))) => ("attachment", json!(files)),
        (Kind::File, _) => ("attachment", json!([])),
        (Kind::Link, Some(Cell::Links(links))) => (
            "link",
            links
                .iter()
                .map(|(url, name)| {
                    json!({"original_url": url, "display_as_url": url == name, "display_name": name})
                })
                .collect(),
        ),
        (Kind::Link, _) => ("link", json!([])),
        (Kind::Message, Some(Cell::Messages(messages))) => ("message", json!(messages)),
        (Kind::Message, _) => ("message", json!([])),
        _ => return out,
    };
    out[name] = value;
    out
}

impl Record {
    fn from_json(columns: &[Column], value: &Value) -> Option<Self> {
        let mut record = Self {
            id: value["id"].as_str()?.to_owned(),
            parent: value["parent_record_id"]
                .as_str()
                .filter(|parent| !parent.is_empty())
                .map(str::to_owned),
            created: seconds(&value["date_created"]),
            created_by: Id::new(value["created_by"].as_str().unwrap_or_default()),
            edited: seconds(&value["updated_timestamp"]),
            edited_by: Id::new(value["updated_by"].as_str().unwrap_or_default()),
            position: string(&value["position"]),
            view_positions: value["view_positions"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(view, position)| (view.to_lowercase(), string(position)))
                .collect(),
            thread: value["thread_ts"].as_str().and_then(crate::id::Ts::parse),
            archived: value["archived"] == true,
            follows: value["is_subscribed"] == true,
            cells: FxHashMap::default(),
        };
        for field in array(&value["fields"]) {
            record.set_json(columns, field);
        }
        Some(record)
    }

    fn set_json(&mut self, columns: &[Column], field: &Value) {
        let name = field["column_id"].as_str().or(field["key"].as_str());
        let column = columns
            .iter()
            .find(|column| Some(column.id.as_str()) == name || Some(column.key.as_str()) == name);
        if let Some(column) = column {
            self.set(column, Cell::from_json(column.kind, field));
        }
    }

    pub fn set(&mut self, column: &Column, cell: Option<Cell>) {
        match cell.filter(|cell| !cell.is_empty()) {
            Some(cell) => self.cells.insert(column.id.clone(), cell),
            None => self.cells.remove(&column.id),
        };
    }

    /// The value in a column, also for the ones that Slack fills in.
    pub fn cell(&self, column: &Column) -> Option<Cell> {
        let known = self.cells.get(&column.id).cloned();
        known.or_else(|| match column.kind {
            Kind::CreatedBy => Some(Cell::People(vec![self.created_by.clone()])),
            Kind::EditedBy => Some(Cell::People(vec![self.edited_by.clone()])),
            Kind::CreatedAt => Some(Cell::Time(self.created)),
            Kind::EditedAt => Some(Cell::Time(self.edited)),
            _ => None,
        })
    }

    /// Its place in a view. Slack compares these as text.
    pub fn place(&self, view: &str) -> &str {
        let view = view.to_lowercase();
        let own = self.view_positions.iter().find(|(id, _)| *id == view);
        own.map_or(&self.position, |(_, position)| position)
    }

    fn is_done(&self, list: &List) -> bool {
        let check = list.done_column();
        check.is_some_and(|check| self.cells.get(&check.id) == Some(&Cell::Check(true)))
    }
}

impl View {
    fn from_json(columns: &[Column], value: &Value) -> Option<Self> {
        // Newer lists name a column by ID, older ones by key.
        let column = |value: &Value, id: &str, key: &str| {
            let name = value[id]
                .as_str()
                .filter(|id| !id.is_empty())
                .or(value[key].as_str())?;
            let known = columns
                .iter()
                .find(|column| column.id == name || column.key == name);
            known.map(|column| column.id.clone())
        };
        let filter = |group: usize, value: &Value| {
            Some(Filter {
                column: column(value, "column_id", "key")?,
                operator: string(&value["operator"]),
                values: strings(&value["values"]),
                group,
            })
        };
        let groups = || array(&value["filter_set"]["groups"]);
        let mut filters: Vec<Filter> = groups()
            .enumerate()
            .flat_map(|(at, group)| array(&group["filters"]).map(move |value| (at, value)))
            .filter_map(|(at, value)| filter(at, value))
            .collect();
        if filters.is_empty() {
            let old = array(&value["filters"]);
            filters = old.filter_map(|value| filter(0, value)).collect();
        }
        let grouping = &value["grouping"];
        Some(Self {
            id: value["id"].as_str()?.to_owned(),
            name: string(&value["name"]),
            layout: match value["type"].as_str() {
                Some("table" | "list") | None => Layout::Table,
                Some("board") => Layout::Board,
                _ => Layout::Other,
            },
            show_done: value["show_completed_items"] != false,
            built_in: string(&value["default_view_key"]),
            columns: array(&value["columns"])
                .filter_map(|shown| {
                    Some(Shown {
                        column: column(shown, "id", "key")?,
                        visible: shown["visible"] != false,
                        width: shown["width"].as_f64().map(|width| width as f32),
                        wrap: shown["should_wrap_text"] == true,
                        position: string(&shown["position"]),
                    })
                })
                .collect(),
            any: value["filter_set"]["match"] == "any",
            any_in: groups().map(|group| group["match"] == "any").collect(),
            frozen: value["stick_column_left"] == true,
            filters,
            sorts: array(&value["sorts"])
                .filter_map(|sort| {
                    Some(Sort {
                        column: column(sort, "column_id", "key")?,
                        ascending: sort["ascending"] != false,
                    })
                })
                .collect(),
            group: column(grouping, "group_by_column_id", "group_by").map(|column| Group {
                column,
                hide_empty: grouping["hide_empty_groups"] == true,
            }),
            sums: array(&value["calculations"])
                .filter_map(|sum| {
                    Some((column(sum, "column_id", "key")?, string(&sum["operator"])))
                })
                .collect(),
            position: string(&value["position"]),
        })
    }
}

impl List {
    /// Reads the file object of a list. The records come with [`List::set_records`].
    pub fn from_json(file: &Value) -> Option<Self> {
        let about = &file["list_metadata"];
        let columns: Vec<Column> = array(&about["schema"])
            .filter_map(Column::from_json)
            .collect();
        let mut views: Vec<View> = array(&about["views"])
            .filter(|view| !matches!(view["type"].as_str(), Some("record" | "canvas_inline")))
            .filter_map(|view| View::from_json(&columns, view))
            .collect();
        views.sort_by(|a, b| a.position.cmp(&b.position));
        Some(Self {
            id: Id::new(file["id"].as_str()?),
            title: string(&file["title"]),
            description: string(&about["description"]),
            icon: string(&about["icon"]).trim_matches(':').to_owned(),
            editable: file["access"] != "read",
            first_view: string(&about["default_view"]),
            columns,
            views,
            records: Vec::new(),
        })
    }

    pub fn set_records(&mut self, records: &Value) {
        self.records = array(records)
            .filter_map(|record| Record::from_json(&self.columns, record))
            .collect();
    }

    /// Adds the rows and columns that exist only in a newer version, at their places there.
    pub fn add_newer(&mut self, newer: &Self, rows: &[String], columns: &[String]) {
        for id in columns {
            let Some(column) = newer.column(id).filter(|_| self.column(id).is_none()) else {
                continue;
            };
            self.columns.push(column.clone());
            for view in &mut self.views {
                let shown = newer
                    .view(&view.id)
                    .into_iter()
                    .flat_map(|view| &view.columns);
                view.columns
                    .extend(shown.filter(|shown| shown.column == *id).cloned());
            }
        }
        for id in rows {
            let record = newer.record(id).filter(|_| self.record(id).is_none());
            self.records.extend(record.cloned());
        }
    }

    pub fn column(&self, id: &str) -> Option<&Column> {
        self.columns.iter().find(|column| column.id == id)
    }

    pub fn view(&self, id: &str) -> Option<&View> {
        self.views.iter().find(|view| view.id == id)
    }

    pub fn record(&self, id: &str) -> Option<&Record> {
        self.records.iter().find(|record| record.id == id)
    }

    pub fn record_mut(&mut self, id: &str) -> Option<&mut Record> {
        self.records.iter_mut().find(|record| record.id == id)
    }

    pub fn primary(&self) -> Option<&Column> {
        let primary = self.columns.iter().find(|column| column.is_primary);
        primary.or_else(|| self.columns.first())
    }

    /// The check box that says that a record is done.
    pub fn done_column(&self) -> Option<&Column> {
        self.columns
            .iter()
            .find(|column| matches!(column.kind_name.as_str(), "todo_completed" | "completed"))
    }

    /// The channel that holds the comments on the records.
    pub fn comments(&self) -> Id {
        Id::new(&format!(
            "C{}",
            self.id.strip_prefix('F').unwrap_or(&self.id)
        ))
    }

    /// Takes over a socket event about this list. Returns `None` where the list has to load again.
    pub fn apply(&mut self, kind: &str, event: &Value) -> Option<()> {
        match kind {
            "list_record_created" | "list_record_updated" => {
                let id = event["id"].as_str().or(event["record"]["id"].as_str())?;
                if event["deleted"] == true {
                    self.records.retain(|record| record.id != id);
                    return Some(());
                }
                let new = Record::from_json(&self.columns, &event["record"])?;
                match self.record_mut(id) {
                    // Only the answer to the user says what they follow.
                    Some(record) => {
                        *record = Record {
                            follows: record.follows,
                            ..new
                        }
                    }
                    None => self.records.push(new),
                }
            }
            "list_record_removed" => {
                let id = event["id"].as_str()?;
                self.records.retain(|record| record.id != id);
            }
            "list_records_archived" => {
                let ids = strings(&event["ids"]);
                for record in &mut self.records {
                    if ids.contains(&record.id) {
                        record.archived = event["restore"] != true;
                    }
                }
            }
            "list_cells_updated" => {
                if let Some(column) = Column::from_json(&event["column"]) {
                    let known = self
                        .columns
                        .iter_mut()
                        .find(|known| known.key == column.key);
                    match known {
                        Some(known) => *known = column,
                        None => self.columns.push(column),
                    }
                }
                for cell in array(&event["cells"]) {
                    let id = cell["row_id"].as_str().unwrap_or_default();
                    let Self {
                        records, columns, ..
                    } = self;
                    if let Some(record) = records.iter_mut().find(|record| record.id == id) {
                        record.set_json(columns, cell);
                    }
                }
            }
            _ => return None,
        }
        Some(())
    }

    // ---- views ----

    /// The columns that a view shows, in their order, with their widths.
    pub fn shown(&self, view: &View) -> Vec<(&Column, f32)> {
        let mut out: Vec<(&Column, Option<&Shown>)> = self
            .columns
            .iter()
            .map(|column| {
                let shown = view.columns.iter().find(|shown| shown.column == column.id);
                (column, shown)
            })
            .filter(|(_, shown)| shown.is_none_or(|shown| shown.visible))
            .collect();
        out.sort_by(|(a, one), (b, other)| {
            let place = |shown: &Option<&Shown>| {
                shown.map_or("~".to_owned(), |shown| shown.position.clone())
            };
            (!a.is_primary)
                .cmp(&!b.is_primary)
                .then_with(|| place(one).cmp(&place(other)))
        });
        out.into_iter()
            .map(|(column, shown)| {
                let (usual, least) = width(column);
                let own = shown.and_then(|shown| shown.width);
                (column, own.unwrap_or(usual).max(least))
            })
            .collect()
    }

    /// The records of a view, in groups. A view without groups has one section.
    pub fn sections(&self, view: &View, look: &Look<'_>) -> Vec<Section> {
        let mut records: Vec<usize> = (0..self.records.len())
            .filter(|at| {
                let record = &self.records[*at];
                // A part can be in the archive while its task is not.
                let is_shown = record.parent.is_none() || look.archived;
                is_shown && record.archived == look.archived && self.fits(view, record, look)
            })
            .collect();
        let sorts: Vec<(&Column, bool)> = view
            .sorts
            .iter()
            .filter_map(|sort| Some((self.column(&sort.column)?, sort.ascending)))
            .collect();
        records.sort_by(|a, b| {
            let (a, b) = (&self.records[*a], &self.records[*b]);
            sorts
                .iter()
                .map(|(column, ascending)| {
                    let order = compare(column, a.cell(column), b.cell(column), look);
                    if *ascending { order } else { order.reverse() }
                })
                .find(|order| order.is_ne())
                .unwrap_or(Ordering::Equal)
                .then_with(|| a.place(&view.id).cmp(b.place(&view.id)))
                .then_with(|| a.created.cmp(&b.created))
        });
        let by = view
            .group
            .as_ref()
            .and_then(|group| Some((group, self.column(&group.column)?)));
        let Some((group, column)) = by else {
            return vec![Section {
                value: None,
                records,
            }];
        };
        let mut sections: Vec<Section> = match column.kind {
            Kind::Select => column
                .choices
                .iter()
                .map(|choice| Some(Cell::Choices(vec![choice.id.clone()])))
                .collect(),
            Kind::Checkbox => vec![Some(Cell::Check(true))],
            Kind::Rating => (1..=column.max)
                .map(|stars| Some(Cell::Number(f64::from(stars))))
                .collect(),
            _ => Vec::new(),
        }
        .into_iter()
        .map(|value| Section {
            value,
            records: Vec::new(),
        })
        .collect();
        let listed = sections.len();
        let mut rest = Vec::new();
        for at in records {
            let Some(value) = self.records[at].cell(column) else {
                rest.push(at);
                continue;
            };
            match sections
                .iter_mut()
                .find(|section| section.value.as_ref() == Some(&value))
            {
                Some(section) => section.records.push(at),
                None => sections.push(Section {
                    value: Some(value),
                    records: vec![at],
                }),
            }
        }
        sections[listed..].sort_by(|a, b| compare(column, a.value.clone(), b.value.clone(), look));
        sections.push(Section {
            value: None,
            records: rest,
        });
        sections.retain(|section| {
            let is_empty = section.records.is_empty();
            !is_empty || !(group.hide_empty || section.value.is_none())
        });
        sections
    }

    /// The parts of a record, in order.
    pub fn parts<'a>(&'a self, parent: &'a str) -> Vec<&'a Record> {
        let mut parts: Vec<&Record> = self
            .records
            .iter()
            .filter(|record| record.parent.as_deref() == Some(parent) && !record.archived)
            .collect();
        parts.sort_by(|a, b| (&a.position, a.created).cmp(&(&b.position, b.created)));
        parts
    }

    fn fits(&self, view: &View, record: &Record, look: &Look<'_>) -> bool {
        if look.archived {
            return true;
        }
        let done = record.is_done(self);
        match view.built_in.as_str() {
            "incomplete_items" if done => return false,
            "completed_items" if !done => return false,
            _ if done && !view.show_done => return false,
            _ => {}
        }
        if view.filters.is_empty() {
            return true;
        }
        let fits = |filter: &Filter| {
            let Some(column) = self.column(&filter.column) else {
                return true;
            };
            matches(column, record.cell(column).as_ref(), filter, look)
        };
        let last = view.filters.iter().map(|filter| filter.group).max();
        let mut groups = (0..=last.unwrap_or(0)).filter_map(|group| {
            let mut filters = view.filters.iter().filter(|filter| filter.group == group);
            filters.clone().next()?;
            Some(if view.any_in.get(group) == Some(&true) {
                filters.any(fits)
            } else {
                filters.all(fits)
            })
        });
        if view.any {
            groups.any(|fits| fits)
        } else {
            groups.all(|fits| fits)
        }
    }

    /// A place for a record between two others of a view.
    pub fn between(&self, view: &str, before: Option<&str>, after: Option<&str>) -> String {
        let place = |id: Option<&str>| Some(self.record(id?)?.place(view).to_owned());
        between(place(before).as_deref(), place(after).as_deref())
    }
}

/// What the answers of a view depend on besides the list.
pub struct Look<'a> {
    pub me: &'a str,
    /// Today as `2026-12-22`.
    pub today: &'a str,
    /// Shows the items in the archive, and not the others.
    pub archived: bool,
    /// The name of a person or channel.
    pub name: &'a dyn Fn(&str) -> String,
}

/// The usual and the least width of a column.
fn width(column: &Column) -> (f32, f32) {
    if column.is_primary {
        return (384.0, 200.0);
    }
    match column.kind {
        Kind::Rating => {
            let width = 32.0 * column.max as f32 + 32.0;
            (width, width)
        }
        Kind::Date | Kind::CreatedAt | Kind::EditedAt => (200.0, 120.0),
        Kind::User | Kind::CreatedBy | Kind::EditedBy => (230.0, 100.0),
        Kind::Select | Kind::Channel => (128.0, 80.0),
        Kind::Checkbox if column.kind_name == "todo_completed" => (32.0, 32.0),
        Kind::Checkbox => (128.0, 80.0),
        Kind::Message => (160.0, 80.0),
        Kind::Vote => (96.0, 96.0),
        _ => (250.0, 80.0),
    }
}

/// The words of a cell, for search, filters and sorting.
pub fn words(column: &Column, cell: &Cell, look: &Look<'_>) -> String {
    let names = |ids: &[Id]| {
        let names: Vec<String> = ids.iter().map(|id| (look.name)(id)).collect();
        names.join(", ")
    };
    match cell {
        Cell::Text(text) => body::plain_text(text, |item| match item {
            Inline::User(id, _) | Inline::Channel { id, .. } => (look.name)(id),
            _ => String::new(),
        }),
        Cell::Number(number) => format!("{number}"),
        Cell::Choices(ids) => {
            let labels = ids.iter().filter_map(|id| {
                let choice = column.choices.iter().find(|choice| choice.id == *id)?;
                Some(choice.label.as_str())
            });
            labels.collect::<Vec<_>>().join(", ")
        }
        Cell::Days(days) => days.join(" – "),
        Cell::Time(time) => day(*time),
        Cell::People(ids) | Cell::Channels(ids) => names(ids),
        Cell::Check(on) => on.to_string(),
        Cell::Words(text) => text.clone(),
        Cell::Files(files) => files.len().to_string(),
        Cell::Links(links) => {
            let names: Vec<&str> = links.iter().map(|(_, name)| name.as_str()).collect();
            names.join(", ")
        }
        Cell::Messages(messages) => messages.join(", "),
    }
}

/// Empty cells come last in an ascending sort.
fn compare(column: &Column, a: Option<Cell>, b: Option<Cell>, look: &Look<'_>) -> Ordering {
    let (a, b) = match (a, b) {
        (None, None) => return Ordering::Equal,
        (None, Some(_)) => return Ordering::Greater,
        (Some(_), None) => return Ordering::Less,
        (Some(a), Some(b)) => (a, b),
    };
    match (&a, &b) {
        (Cell::Number(a), Cell::Number(b)) => a.total_cmp(b),
        (Cell::Choices(a), Cell::Choices(b)) => {
            let place = |ids: &[String]| {
                let first = ids.first();
                column
                    .choices
                    .iter()
                    .position(|choice| Some(&choice.id) == first)
            };
            place(a).cmp(&place(b))
        }
        (Cell::People(a), Cell::People(b)) if column.kind == Kind::Vote => a.len().cmp(&b.len()),
        (Cell::Check(a), Cell::Check(b)) => a.cmp(b),
        _ if column.kind.is_time() => start(&a).cmp(&start(&b)),
        _ => {
            let (a, b) = (words(column, &a, look), words(column, &b, look));
            a.to_lowercase().cmp(&b.to_lowercase())
        }
    }
}

/// The first day of a date.
fn start(cell: &Cell) -> String {
    match cell {
        Cell::Days(days) => days.first().cloned().unwrap_or_default(),
        Cell::Time(time) => day(*time),
        _ => String::new(),
    }
}

fn matches(column: &Column, cell: Option<&Cell>, filter: &Filter, look: &Look<'_>) -> bool {
    let is_me =
        |cell: &Cell| matches!(cell, Cell::People(ids) if ids.iter().any(|id| **id == *look.me));
    let number = |text: &str| text.trim().parse::<f64>().ok();
    // Whether the cell has one of the filter's values.
    let equal = || {
        let Some(cell) = cell else {
            return filter.values.iter().any(|value| value == "false");
        };
        filter.values.iter().any(|value| match cell {
            Cell::Choices(ids) => ids.contains(value),
            Cell::People(ids) | Cell::Channels(ids) => {
                let value = if value == "viewer" { look.me } else { value };
                ids.iter().any(|id| **id == *value)
            }
            Cell::Check(on) => on.to_string() == *value,
            Cell::Number(known) => number(value) == Some(*known),
            Cell::Days(_) | Cell::Time(_) => within(&start(cell), value, look.today),
            _ => words(column, cell, look).to_lowercase() == value.to_lowercase(),
        })
    };
    let contains = || {
        cell.is_some_and(|cell| {
            let text = words(column, cell, look).to_lowercase();
            let mut values = filter.values.iter();
            values.any(|value| text.contains(&value.to_lowercase()))
        }) || equal()
    };
    let order = || {
        let (cell, value) = (cell?, filter.values.first()?);
        match cell {
            Cell::Number(known) => known.partial_cmp(&number(value)?),
            Cell::People(ids) if column.kind == Kind::Vote => {
                (ids.len() as f64).partial_cmp(&number(value)?)
            }
            Cell::Days(_) | Cell::Time(_) => {
                let day = token(value, look.today).map_or(value.clone(), |(from, _)| from);
                Some(start(cell).cmp(&day))
            }
            _ => None,
        }
    };
    match filter.operator.as_str() {
        "equal" => equal(),
        "not_equal" => !equal(),
        "contains" => contains(),
        "does_not_contain" => !contains(),
        "is_empty" => cell.is_none(),
        "is_not_empty" => cell.is_some(),
        "is_me" => cell.is_some_and(is_me),
        "is_not_me" => !cell.is_some_and(is_me),
        "greater_than" => order() == Some(Ordering::Greater),
        "less_than" => order() == Some(Ordering::Less),
        "greater_than_or_equal" => order().is_some_and(Ordering::is_ge),
        "less_than_or_equal" => order().is_some_and(Ordering::is_le),
        // A filter that this app does not know must not hide anything.
        _ => true,
    }
}

fn within(day: &str, value: &str, today: &str) -> bool {
    match token(value, today) {
        Some((from, to)) => *day >= *from && *day <= *to,
        None => day == value,
    }
}

/// The days that a word such as `this_week` stands for.
fn token(word: &str, today: &str) -> Option<(String, String)> {
    let now = number(today)?;
    // Weeks start on Sunday. The first day of 1970 was a Thursday.
    let week = now - (now + 4).rem_euclid(7);
    let (from, to) = match word {
        "today" => (now, now),
        "yesterday" => (now - 1, now - 1),
        "tomorrow" => (now + 1, now + 1),
        "this_week" => (week, week + 6),
        "next_week" => (week + 7, week + 13),
        "last_week" => (week - 7, week - 1),
        "upcoming" | "later" => (now + 1, 2_900_000),
        "overdue" => (-700_000, now - 1),
        _ => return None,
    };
    Some((date(from), date(to)))
}

// ---- days ----

/// The day of a time in seconds, as `2026-12-22` in UTC.
pub fn day(secs: i64) -> String {
    date(secs.div_euclid(86_400))
}

/// The day with this number, counted from 1970.
pub fn date(number: i64) -> String {
    // Years that start in March have the leap day at their end.
    let days = number + 719_468;
    let era = days.div_euclid(146_097);
    let of_era = days.rem_euclid(146_097);
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * of_year + 2) / 153;
    let day = of_year - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// The number of a day such as `2026-12-22`, counted from 1970.
pub fn number(date: &str) -> Option<i64> {
    let mut parts = date.splitn(3, '-');
    let mut next = || parts.next()?.parse::<i64>().ok();
    let (year, month, day) = (next()?, next()?, next()?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    Some(era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468)
}

// ---- places ----

const DIGITS: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";

/// A place that sorts between two others: ten digits, then a fraction where they are neighbours.
pub fn between(before: Option<&str>, after: Option<&str>) -> String {
    let split = |place: &str| -> (i64, Vec<usize>) {
        let (whole, rest) = place.split_once('.').unwrap_or((place, ""));
        let digit = |c: u8| DIGITS.iter().position(|digit| *digit == c).unwrap_or(0);
        (
            whole.parse().unwrap_or(5_000_000_000),
            rest.bytes().map(digit).collect(),
        )
    };
    let before = before.filter(|place| !place.is_empty()).map(split);
    let after = after.filter(|place| !place.is_empty()).map(split);
    let (low, high) = match (before, after) {
        (None, None) => return "5000000000".to_owned(),
        (None, Some((whole, _))) => return format!("{:010}", whole - 1),
        (Some((whole, _)), None) => return format!("{:010}", whole + 1),
        (Some(low), Some(high)) => (low, high),
    };
    if high.0 - low.0 > 1 {
        return format!("{:010}", low.0 + (high.0 - low.0) / 2);
    }
    // Both share the whole part, or the high one only closes the gap above the low one.
    let mut fraction = Vec::new();
    let mut open = high.0 > low.0;
    for at in 0.. {
        let from = low.1.get(at).copied().unwrap_or(0);
        let to = if open {
            DIGITS.len()
        } else {
            high.1.get(at).copied().unwrap_or(DIGITS.len())
        };
        if to > from + 1 {
            fraction.push(from + (to - from) / 2);
            break;
        }
        open |= to > from;
        fraction.push(from);
        // Two equal places leave no room, so the new one goes right after them.
        if at > 250 {
            break;
        }
    }
    let fraction: String = fraction
        .into_iter()
        .map(|digit| char::from(DIGITS[digit]))
        .collect();
    format!("{:010}.{fraction}", low.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list() -> List {
        let mut list = List::from_json(&json!({
            "id": "F1", "title": "Plan", "access": "owner",
            "list_metadata": {
                "schema": [
                    {"id": "Name", "key": "name", "name": "Name", "type": "text", "is_primary_column": true},
                    {"id": "State", "key": "state", "name": "State", "type": "select", "options": {"format": "single_select",
                        "choices": [{"value": "O1", "label": "To do", "color": "gray"}, {"value": "O2", "label": "Done", "color": "green"}]}},
                    {"id": "Who", "key": "who", "name": "Who", "type": "user", "options": {"format": "multi_entity"}},
                    {"id": "Due", "key": "due", "name": "Due", "type": "date"},
                    {"id": "Cost", "key": "cost", "name": "Cost", "type": "number"},
                ],
                "views": [{"id": "View1", "name": "All", "type": "table", "columns": [
                    {"id": "Due", "position": "2", "visible": true, "width": 60},
                    {"id": "State", "position": "1", "visible": true},
                    {"id": "Cost", "position": "3", "visible": false}]}],
            },
        }))
        .unwrap();
        let record = |id: &str, place: &str, fields: Value| json!({"id": id, "position": place, "date_created": 1, "fields": fields});
        list.set_records(&json!([
            record("R1", "3", json!([{"column_id": "Name", "text": "third"}, {"key": "state", "select": ["O2"]}, {"column_id": "Cost", "number": [10]}])),
            record("R2", "1", json!([{"column_id": "Name", "text": "first"}, {"column_id": "Who", "user": ["U1", "U2"]}, {"column_id": "Due", "date": ["2026-12-24"]}])),
            record("R3", "2", json!([{"column_id": "Name", "text": "Second"}, {"column_id": "State", "select": ["O1"]}, {"column_id": "Cost", "number": [9]}])),
        ]));
        list
    }

    fn ids(list: &List, view: &View) -> Vec<Vec<String>> {
        let look = Look {
            me: "U2",
            today: "2026-12-22",
            archived: false,
            name: &|id| id.to_owned(),
        };
        let sections = list.sections(view, &look);
        let ids = |section: &Section| {
            let records = section.records.iter();
            records.map(|at| list.records[*at].id.clone()).collect()
        };
        sections.iter().map(ids).collect()
    }

    #[test]
    fn views_order_group_and_filter() {
        let list = list();
        let mut view = list.views[0].clone();
        assert_eq!(ids(&list, &view), [["R2", "R3", "R1"]]);

        // Numbers sort as numbers, and records without one come last.
        view.sorts = vec![Sort {
            column: "Cost".into(),
            ascending: true,
        }];
        assert_eq!(ids(&list, &view), [["R3", "R1", "R2"]]);
        view.sorts.clear();

        view.group = Some(Group {
            column: "State".into(),
            hide_empty: false,
        });
        assert_eq!(ids(&list, &view), [["R3"], ["R1"], ["R2"]]);
        view.group = None;

        let filters: [(&str, &str, &[&str], &[&str]); 9] = [
            ("Who", "is_me", &[], &["R2"]),
            ("Who", "equal", &["viewer"], &["R2"]),
            ("State", "not_equal", &["O1"], &["R2", "R1"]),
            ("Due", "equal", &["this_week"], &["R2"]),
            ("Due", "equal", &["overdue"], &[]),
            ("Due", "is_empty", &[], &["R3", "R1"]),
            ("Cost", "less_than", &["10"], &["R3"]),
            ("Name", "contains", &["SEC"], &["R3"]),
            ("Name", "from_the_future", &[], &["R2", "R3", "R1"]),
        ];
        for (column, operator, values, expected) in filters {
            view.filters = vec![Filter {
                column: column.into(),
                operator: operator.into(),
                values: values.iter().map(|value| (*value).to_owned()).collect(),
                group: 0,
            }];
            assert_eq!(ids(&list, &view), [expected], "{column} {operator}");
        }

        // (nobody and cheap) or (a name with S): the groups keep their own rule.
        let filter = |column: &str, operator: &str, value: &str, group| Filter {
            column: column.into(),
            operator: operator.into(),
            values: vec![value.to_owned()],
            group,
        };
        view.filters = vec![
            filter("Who", "is_empty", "", 0),
            filter("Cost", "less_than", "10", 0),
            filter("Name", "contains", "first", 1),
        ];
        view.any = true;
        view.any_in = vec![false, true];
        assert_eq!(ids(&list, &view), [["R2", "R3"]]);
    }

    #[test]
    fn columns_follow_the_view() {
        let list = list();
        let shown = list.shown(&list.views[0]);
        let shown: Vec<(&str, f32)> = shown.iter().map(|(c, w)| (c.id.as_str(), *w)).collect();
        // The first column leads, a hidden one is away, and none is too narrow.
        assert_eq!(
            shown,
            [
                ("Name", 384.0),
                ("State", 128.0),
                ("Due", 120.0),
                ("Who", 230.0)
            ]
        );
    }

    #[test]
    fn cells_go_out_as_they_came_in() {
        let list = list();
        for record in &list.records {
            for column in &list.columns {
                let cell = record.cell(column);
                let json = cell_json(column, cell.as_ref());
                assert_eq!(Cell::from_json(column.kind, &json), cell, "{json}");
            }
        }
    }

    #[test]
    fn events_change_the_list() {
        let mut list = list();
        let cells = json!({"cells": [{"row_id": "R1", "column_id": "State", "select": []}, {"row_id": "R3", "column_id": "Cost", "number": [4]}]});
        list.apply("list_cells_updated", &cells).unwrap();
        assert_eq!(list.record("R1").unwrap().cells.get("State"), None);
        assert_eq!(list.record("R3").unwrap().cells["Cost"], Cell::Number(4.0));
        list.apply("list_record_removed", &json!({"id": "R1"}))
            .unwrap();
        assert!(list.record("R1").is_none());
        assert!(list.apply("list_contents_merged", &json!({})).is_none());
    }

    #[test]
    fn places_fit_between() {
        let mut places = vec!["5000000000".to_owned(), "5000000001".to_owned()];
        // Always in the same gap, which is the hardest case.
        for turn in 0..300 {
            let at = if turn % 3 == 0 { 1 } else { places.len() / 2 };
            let new = between(Some(&places[at - 1]), Some(&places[at]));
            assert!(places[at - 1] < new && new < places[at], "{new}");
            assert!(!new.contains('.') || !new.ends_with('0'), "{new}");
            places.insert(at, new);
        }
        assert_eq!(between(None, Some("5000000000")), "4999999999");
        assert_eq!(between(Some("5000000000"), None), "5000000001");
        assert_eq!(
            between(Some("5000000000"), Some("5000000010")),
            "5000000005"
        );
    }

    #[test]
    fn days_count_both_ways() {
        for (days, name) in [
            (0, "1970-01-01"),
            (20_809, "2026-12-22"),
            (19_782, "2024-02-29"),
            (-1, "1969-12-31"),
        ] {
            assert_eq!(date(days), name);
            assert_eq!(number(name), Some(days));
        }
        assert_eq!(number("soon"), None);
    }
}
