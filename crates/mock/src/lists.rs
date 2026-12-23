//! Slack's lists. A list is a file whose metadata holds the columns and views; its records are here.

use std::collections::HashMap;

use serde_json::{Map, Value, json};

use crate::world::{Audience, Channel, Content, World, now, ts};

type Params = HashMap<String, String>;

#[derive(Default)]
pub struct Records {
    pub records: Vec<Value>,
    next: u32,
    /// Who hears of changes, by record.
    followers: HashMap<String, Vec<String>>,
    /// Who got an item from whom, for the activity.
    assigned: Vec<Assigned>,
}

pub struct Assigned {
    pub user: String,
    pub at: u64,
    /// The item of the activity.
    pub item: Value,
}

impl Assigned {
    pub fn key(&self) -> String {
        let row = &self.item["list_payload"]["row_id"];
        format!("list-{}-{}", row.as_str().unwrap_or_default(), self.at)
    }
}

/// Whether the people in a cell are the ones who do the work.
fn is_owner(columns: &Value, cell: &Value) -> bool {
    let mut columns = columns.as_array().into_iter().flatten();
    columns.any(|column| {
        let kind = column["type"].as_str().unwrap_or_default();
        column["id"] == cell["column_id"] && (kind == "user" || kind == "todo_assignee")
    })
}

/// The people that a cell names.
fn people(cell: &Value) -> Vec<String> {
    let people = cell["user"].as_array().into_iter().flatten();
    people
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// A template with its fields and a few items: ID, name, description, icon.
const TEMPLATES: [(&str, &str, &str, &str); 3] = [
    (
        "Ft0PROJECT",
        "Project tracker",
        "Plan the steps of a project, and see who does what",
        "dart",
    ),
    (
        "Ft0IDEAS",
        "Idea board",
        "Collect ideas and vote for the best ones",
        "bulb",
    ),
    (
        "Ft0ONBOARD",
        "Welcome plan",
        "Everything that a new person needs in the first week",
        "wave",
    ),
];

/// The fields of a template, and what its items hold.
fn template(id: &str) -> Option<(Value, Vec<Value>)> {
    let text = |id: &str, name: &str| {
        json!({"id": id, "key": if id == "Col0NAME" { "name" } else { id }, "name": name, "type": "text",
            "is_primary_column": id == "Col0NAME", "options": {}})
    };
    let state = |labels: &[(&str, &str)]| {
        let choices = labels.iter().enumerate().map(|(at, (label, color))| {
            json!({"value": format!("Opt{at}"), "label": label, "color": color})
        });
        json!({"id": "Col0STATE", "key": "Col0STATE", "name": "Status", "type": "select",
            "options": {"format": "single_select", "choices": choices.collect::<Vec<_>>()}})
    };
    let field = |id: &str, name: &str, kind: &str| json!({"id": id, "key": id, "name": name, "type": kind, "options": {}});
    let steps = [
        ("To do", "gray"),
        ("In progress", "blue"),
        ("Done", "green"),
    ];
    let item = |name: &str, state: &str| json!([{"column_id": "Col0NAME", "rich_text": words(name), "text": name}, {"column_id": "Col0STATE", "select": [state]}]);
    Some(match id {
        "Ft0PROJECT" => (
            json!([
                text("Col0NAME", "Task"),
                state(&steps),
                field("Col0OWNER", "Owner", "user"),
                field("Col0DUE", "Due", "date")
            ]),
            vec![
                item("Write down the goal", "Opt2"),
                item("Draw the first sketch", "Opt1"),
                item("Build a small version", "Opt0"),
            ],
        ),
        "Ft0IDEAS" => (
            json!([
                text("Col0NAME", "Idea"),
                state(&[("New", "yellow"), ("Chosen", "green")]),
                field("Col0VOTES", "Votes", "vote")
            ]),
            vec![
                item("A map of all workshops", "Opt0"),
                item("A radio for the lab", "Opt1"),
            ],
        ),
        "Ft0ONBOARD" => (
            json!([
                text("Col0NAME", "Step"),
                state(&steps),
                field("Col0OWNER", "Helper", "user"),
                text("Col0NOTES", "Notes")
            ]),
            vec![
                item("Say hello in #general", "Opt0"),
                item("Get a key for the door", "Opt0"),
                item("Choose a first project", "Opt0"),
            ],
        ),
        _ => return None,
    })
}

/// A place in a list, as Slack writes it.
fn place(at: usize) -> String {
    format!("{:010}", 5_000_000_000_u64 + at as u64)
}

/// The channel that holds the comments on a list's records.
fn comments(list: &str) -> String {
    format!("C{}", list.trim_start_matches('F'))
}

/// A value that a client sent as JSON, or as plain text.
fn read(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| json!(text))
}

fn merge(into: &mut Value, from: &Map<String, Value>) {
    for (key, value) in from {
        into[key] = value.clone();
    }
}

/// The day of a time in seconds, as `2026-12-22`.
fn day(secs: u64) -> String {
    // Howard Hinnant's `civil_from_days`, for days after 1970.
    let days = secs / 86_400 + 719_468;
    let (era, of_era) = (days / 146_097, days % 146_097);
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_year = of_era - (365 * year + year / 4 - year / 100);
    let shifted = (5 * of_year + 2) / 153;
    let day = of_year - (153 * shifted + 2) / 5 + 1;
    let month = if shifted < 10 {
        shifted + 3
    } else {
        shifted - 9
    };
    let year = year + era * 400 + u64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// Text for a cell.
fn words(text: &str) -> Value {
    json!([{"type": "rich_text", "elements": [{"type": "rich_text_section", "elements": [{"type": "text", "text": text}]}]}])
}

/// A plan in the tabs of `#ship`, and a list of things to do that Quinn shared in `#events`.
pub fn seed(world: &mut World, now: u64) {
    let secs = now / 1_000_000;
    let due = |days: i64| day(secs.saturating_add_signed(days * 86_400));
    let choice =
        |id: &str, label: &str, color: &str| json!({"value": id, "label": label, "color": color});
    // Slack's own columns have a name as their key.
    let key = |id: &str| match id {
        "Col0NAME" => "name".to_owned(),
        "Col01" => "todo_assignee".to_owned(),
        "Col02" => "todo_due_date".to_owned(),
        id => id.to_owned(),
    };
    let shown = |columns: &[(&str, bool, u32)]| -> Value {
        let columns = columns.iter().enumerate();
        columns
            .map(|(at, (id, visible, width))| json!({"id": id, "key": key(id), "position": place(at), "visible": visible, "width": width}))
            .collect()
    };
    let all = [
        ("Col0NAME", true, 340),
        ("Col0STATE", true, 128),
        ("Col0OWNER", true, 200),
        ("Col0DUE", true, 150),
        ("Col0PRIO", true, 140),
        ("Col0COST", true, 120),
        ("Col0VOTES", true, 96),
        ("Col0LINK", true, 220),
        ("Col0NOTES", true, 250),
        ("Col0EDIT", true, 200),
        ("Col0FILES", true, 220),
        ("Col0WHEN", true, 260),
    ];
    let mut cards = all;
    for (_, visible, _) in &mut cards[6..] {
        *visible = false;
    }
    let states = [
        ("Opt0IDEA", "Idea", "gray"),
        ("Opt0NEXT", "Next up", "yellow"),
        ("Opt0WORK", "In progress", "blue"),
        ("Opt0STUCK", "Blocked", "red"),
        ("Opt0DONE", "Shipped", "green"),
    ];
    let states: Vec<Value> = states
        .map(|(id, label, color)| choice(id, label, color))
        .into();
    let about = json!({
        "icon": "rocket", "description": "Everything between us and the launch", "todo_mode": false, "default_view": "View0ALL",
        "schema": [
            {"id": "Col0NAME", "key": "name", "name": "Task", "type": "text", "is_primary_column": true, "options": {}},
            {"id": "Col0STATE", "key": "Col0STATE", "name": "Status", "type": "select", "options": {"format": "single_select", "choices": states}},
            {"id": "Col0OWNER", "key": "Col0OWNER", "name": "Owner", "type": "user", "options": {"format": "multi_entity", "show_member_name": true}},
            {"id": "Col0DUE", "key": "Col0DUE", "name": "Due", "type": "date", "options": {"format": "single"}},
            {"id": "Col0PRIO", "key": "Col0PRIO", "name": "Priority", "type": "rating", "options": {"max": 3, "emoji": ":fire:"}},
            {"id": "Col0COST", "key": "Col0COST", "name": "Budget", "type": "currency", "options": {"currency": "EUR", "precision": 0}},
            {"id": "Col0VOTES", "key": "Col0VOTES", "name": "Votes", "type": "vote", "options": {"emoji": ":sparkling_heart:"}},
            {"id": "Col0LINK", "key": "Col0LINK", "name": "Link", "type": "link", "options": {}},
            {"id": "Col0NOTES", "key": "Col0NOTES", "name": "Notes", "type": "rich_text", "options": {}},
            {"id": "Col0EDIT", "key": "Col0EDIT", "name": "Last edited by", "type": "last_edited_by", "options": {}},
            {"id": "Col0FILES", "key": "Col0FILES", "name": "Files", "type": "attachment", "options": {}},
            {"id": "Col0WHEN", "key": "Col0WHEN", "name": "Work on it", "type": "date", "options": {"format": "range", "date_format": "default"}},
        ],
        "views": [
            {"id": "View0ALL", "name": "All items", "type": "table", "is_all_items_view": true, "default_view_key": "all_items", "position": place(0), "columns": shown(&all),
             "calculations": [{"key": "Col0COST", "column_id": "Col0COST", "operator": "total"}]},
            {"id": "View0BOARD", "name": "Board", "type": "board", "position": place(1), "columns": shown(&cards),
             "grouping": {"group_by": "Col0STATE", "group_by_column_id": "Col0STATE", "hide_empty_groups": false}},
            {"id": "View0STATE", "name": "By status", "type": "table", "position": place(2), "columns": shown(&all),
             "grouping": {"group_by": "Col0STATE", "group_by_column_id": "Col0STATE", "hide_empty_groups": true}},
            {"id": "View0MINE", "name": "Mine", "type": "table", "position": place(3), "columns": shown(&all),
             "filters": [{"key": "Col0OWNER", "column_id": "Col0OWNER", "operator": "is_me", "values": []}],
             "sorts": [{"key": "Col0DUE", "column_id": "Col0DUE", "ascending": true}]},
        ],
    });
    // Task, state, owners, days until it is due, priority, budget and votes.
    type Task = (
        &'static str,
        &'static str,
        &'static [&'static str],
        Option<i64>,
        u32,
        u32,
        &'static [&'static str],
    );
    let tasks: [Task; 12] = [
        (
            "Write the launch post",
            "Opt0WORK",
            &["UWREN"],
            Some(2),
            3,
            0,
            &["UADA", "U0ME", "UESME"],
        ),
        (
            "Record a demo of the new scroller",
            "Opt0WORK",
            &["U0ME"],
            Some(1),
            3,
            0,
            &["ULEO", "UROSA"],
        ),
        (
            "Order stickers",
            "Opt0NEXT",
            &["UQUINN"],
            Some(5),
            1,
            180,
            &["UHUGO", "UZOE", "UTOMO", "UFARID"],
        ),
        (
            "Load test with 10,000 people",
            "Opt0STUCK",
            &["UBRAM", "USAM"],
            Some(-1),
            3,
            420,
            &["UADA"],
        ),
        (
            "Check every colour for contrast",
            "Opt0WORK",
            &["UPRIYA"],
            Some(3),
            2,
            0,
            &[],
        ),
        (
            "Translate the welcome page",
            "Opt0IDEA",
            &[],
            None,
            1,
            250,
            &["UINES", "UCHIYO"],
        ),
        (
            "Move the docs to the new domain",
            "Opt0DONE",
            &["UMINA"],
            Some(-4),
            2,
            12,
            &["U0ME"],
        ),
        (
            "Fix the crash on empty channels",
            "Opt0DONE",
            &["UADA", "ULEO"],
            Some(-6),
            3,
            0,
            &["UBRAM"],
        ),
        (
            "Draw an icon for the desktop app",
            "Opt0NEXT",
            &["UCHIYO"],
            Some(4),
            2,
            0,
            &["UROSA", "UWREN"],
        ),
        (
            "Ask Hack Club for a slot in the newsletter",
            "Opt0NEXT",
            &["UESME", "U0ME"],
            Some(8),
            2,
            0,
            &[],
        ),
        (
            "Rent a projector",
            "Opt0IDEA",
            &["UQUINN"],
            Some(9),
            1,
            75,
            &[],
        ),
        (
            "Say thank you to everyone who tested",
            "Opt0IDEA",
            &["U0ME"],
            Some(12),
            2,
            0,
            &["UADA", "UBRAM", "UESME", "UGRACE", "ULEO"],
        ),
    ];
    let named = |name: &str| {
        let mut files = world.file_info.values();
        let file = files.find(|file| file["name"] == name);
        file.map(|file| file["id"].clone())
    };
    let pictures: Vec<Value> = ["sunset-render.png"]
        .into_iter()
        .filter_map(named)
        .collect();
    let records = tasks.map(|(task, state, owners, days, priority, budget, votes)| {
        let mut cells = vec![
            json!({"column_id": "Col0NAME", "rich_text": words(task), "text": task}),
            json!({"column_id": "Col0STATE", "select": [state]}),
            json!({"column_id": "Col0OWNER", "user": owners}),
            json!({"column_id": "Col0PRIO", "rating": [priority]}),
            json!({"column_id": "Col0VOTES", "user": votes}),
        ];
        cells.extend(days.map(|days| json!({"column_id": "Col0DUE", "date": [due(days)]})));
        if budget > 0 {
            cells.push(json!({"column_id": "Col0COST", "number": [budget]}));
        }
        if state == "Opt0STUCK" {
            cells.push(json!({"column_id": "Col0NOTES", "rich_text": words("Waits for the bigger machine. Bram asked twice."), "text": ""}));
        }
        if task.starts_with("Record") {
            cells.push(json!({"column_id": "Col0FILES", "attachment": pictures}));
            cells.push(json!({"column_id": "Col0WHEN", "date": [due(-1), due(1)]}));
        }
        if task.starts_with("Move") {
            let link = json!([{"original_url": "https://example.com/docs", "display_as_url": false, "display_name": "The new docs"}]);
            cells.push(json!({"column_id": "Col0LINK", "link": link}));
        }
        Value::from(cells)
    });
    let plan = world.add_list("UADA", "Launch plan", about, records.into());
    world.add_tab("C0003SHIP", "list", &plan);
    let load = world.records(&plan)[3].clone();
    let parent = load["id"].as_str().unwrap_or_default();
    for (at, part) in ["Write the script", "Rent the machine", "Run it at night"]
        .into_iter()
        .enumerate()
    {
        let state = if at == 0 { "Opt0DONE" } else { "Opt0NEXT" };
        let cells = [
            json!({"column_id": "Col0NAME", "rich_text": words(part), "text": part}),
            json!({"column_id": "Col0STATE", "select": [state]}),
        ];
        world
            .add_record("UBRAM", &plan, &place(at), parent, &cells)
            .expect("a seeded part");
    }
    for (user, text) in [
        (
            "UBRAM",
            "The provider says Thursday. I do not believe them.",
        ),
        (
            "USAM",
            "We could split it over two small ones :thinking_face:",
        ),
    ] {
        let at = world.next_ts();
        let reply = json!({"type": "message", "user": user, "text": text, "thread_ts": load["thread_ts"], "ts": ts(at)});
        world
            .insert(&comments(&plan), reply)
            .expect("a seeded thread");
    }

    // Somebody shared the item in a conversation, which makes it a related thread.
    let link = world.file_info[&plan]["permalink"]
        .as_str()
        .unwrap_or_default();
    let text = format!(
        "The load test is still stuck: <{link}?record_id={parent}|Load test with 10,000 people>"
    );
    let shared =
        json!({"type": "message", "user": "UBRAM", "text": text, "ts": ts(now - 140 * 60_000_000)});
    world.insert("C0004CODE", shared).expect("a seeded channel");
    let old = json!([{"column_id": "Col0NAME", "rich_text": words("Pick a name for the release"), "text": "Pick a name for the release"},
        {"column_id": "Col0STATE", "select": ["Opt0DONE"]}]);
    let old = old.as_array().map_or(&[][..], Vec::as_slice);
    world
        .add_record("UADA", &plan, &place(90), "", old)
        .expect("a seeded record");
    let known = world.lists.get_mut(&plan).expect("a seeded list");
    if let Some(record) = known.records.last_mut() {
        record["archived"] = json!(true);
    }

    let columns = [
        ("Col0NAME", true, 400),
        ("Col01", true, 220),
        ("Col02", true, 180),
    ];
    let about = json!({
        "icon": "pizza", "description": "", "todo_mode": true, "default_view": "View0OPEN",
        "schema": [
            {"id": "Col0NAME", "key": "name", "name": "Task", "type": "text", "is_primary_column": true, "options": {}},
            {"id": "Col00", "key": "todo_completed", "name": "Completed", "type": "todo_completed", "options": {}},
            {"id": "Col01", "key": "todo_assignee", "name": "Assignee", "type": "todo_assignee", "options": {"format": "single_entity"}},
            {"id": "Col02", "key": "todo_due_date", "name": "Due date", "type": "todo_due_date", "options": {}},
        ],
        "views": [
            {"id": "View0OPEN", "name": "Open", "type": "table", "default_view_key": "incomplete_items", "position": place(0), "columns": shown(&columns)},
            {"id": "View0ALL", "name": "All items", "type": "table", "is_all_items_view": true, "default_view_key": "all_items", "position": place(1), "columns": shown(&columns)},
            {"id": "View0DONE", "name": "Completed", "type": "table", "default_view_key": "completed_items", "position": place(2), "columns": shown(&columns)},
        ],
    });
    let tasks = [
        ("Book the room", true, "UQUINN", -3),
        ("Order 12 pizzas", false, "U0ME", 1),
        ("Test the microphone", false, "UJONAS", 1),
        ("Print name tags", false, "UESME", 0),
        ("Find a host for the evening", true, "UESME", -2),
    ];
    let records = tasks.map(|(task, done, owner, days)| {
        json!([
            {"column_id": "Col0NAME", "rich_text": words(task), "text": task},
            {"column_id": "Col00", "checkbox": done},
            {"column_id": "Col01", "user": [owner]},
            {"column_id": "Col02", "date": [due(days)]},
        ])
    });
    let night = world.add_list("UQUINN", "Demo night to-dos", about, records.into());
    let file = world.file_info[&night].clone();
    let message = json!({"type": "message", "user": "UQUINN", "text": "Who takes what for demo night? Put your name on something:", "files": [file], "ts": ts(now - 95 * 60_000_000)});
    world
        .insert("C0013EVENTS", message)
        .expect("a seeded channel");

    world.seed_history(&plan, now);

    // One old assignment is enough news for each person.
    for known in world.lists.values_mut() {
        let mut told = Vec::new();
        known.assigned.retain_mut(|one| {
            let is_first = !told.contains(&one.user);
            told.push(one.user.clone());
            one.at = now - 300 * 60_000_000;
            world.pages.activity.read.insert(one.key());
            is_first
        });
    }
}

pub fn items(value: &mut Value) -> &mut Vec<Value> {
    if !value.is_array() {
        *value = json!([]);
    }
    value.as_array_mut().expect("it is an array now")
}

fn set_cell(record: &mut Value, columns: &Value, cell: &Value) -> Result<(), &'static str> {
    let id = &cell["column_id"];
    let columns = columns.as_array().ok_or("invalid_schema")?;
    let column = columns
        .iter()
        .find(|column| column["id"] == *id)
        .ok_or("column_not_found")?;
    let mut cell = cell.as_object().cloned().ok_or("invalid_arguments")?;
    cell.remove("row_id");
    cell.insert("key".into(), column["key"].clone());
    let fields = items(&mut record["fields"]);
    fields.retain(|field| field["column_id"] != *id);
    let is_empty = |(key, value): (&String, &Value)| {
        matches!(key.as_str(), "column_id" | "key" | "text")
            || *value == json!([])
            || *value == false
    };
    if !cell.iter().all(is_empty) {
        fields.push(cell.into());
    }
    Ok(())
}

impl World {
    /// Adds a list, which is also a file. The records are lists of cells.
    pub fn add_list(
        &mut self,
        user: &str,
        title: &str,
        about: Value,
        records: Vec<Value>,
    ) -> String {
        self.next_file += 1;
        let id = format!("F{:08}LIST", self.next_file);
        let at = now() / 1_000_000;
        let team = self.team["id"].as_str().unwrap_or_default();
        let url = format!(
            "{}/lists/{team}/{id}",
            self.team["url"].as_str().unwrap_or_default()
        );
        self.file_info.insert(
            id.clone(),
            json!({
                "id": id, "name": title, "title": title, "mimetype": "application/vnd.slack-list",
                "filetype": "list", "pretty_type": "List", "mode": "list", "user": user, "size": 0,
                "created": at, "updated": at, "timestamp": at, "editable": true, "access": "owner",
                "permalink": url, "list_metadata": about,
                "list_limits": {"row_count": records.len(), "row_count_limit": 1000, "column_count_limit": 30, "view_count_limit": 50},
            }),
        );
        self.channels.insert(
            comments(&id),
            Channel {
                info: json!({"id": comments(&id), "name": "", "is_channel": true, "is_private": true, "is_list": true, "created": at, "creator": user}),
                members: self.users.keys().cloned().collect(),
                ..Channel::default()
            },
        );
        self.lists.insert(id.clone(), Records::default());
        for (at, cells) in records.iter().enumerate() {
            let cells = cells.as_array().map_or(&[][..], Vec::as_slice);
            self.add_record(user, &id, &place(at), "", cells)
                .expect("a seeded record");
        }
        self.keep_list(user, &id, now());
        id
    }

    /// Puts other records into a list, as a restored version does.
    pub fn put_records(&mut self, list: &str, records: Vec<Value>) {
        if let Some(known) = self.lists.get_mut(list) {
            known.records = records;
        }
    }

    /// Puts a list in the tabs of a channel.
    pub fn add_tab(&mut self, channel: &str, kind: &str, file: &str) -> Option<Value> {
        let label = self.file_info.get(file).map(|file| file["title"].clone());
        let info = &mut self.channels.get_mut(channel)?.info["properties"];
        // Newer channels have `tabz` with all of their tabs, older ones only `tabs`.
        if info["tabz"].is_null() {
            info["tabz"] = match &info["tabs"] {
                Value::Null => json!([]),
                tabs => tabs.clone(),
            };
        }
        let tabs = items(&mut info["tabz"]);
        let id = format!("Ct{:03}{kind}{file}", tabs.len());
        let data = if file.is_empty() {
            json!({})
        } else {
            json!({"file_id": file})
        };
        tabs.push(
            json!({"id": id, "type": kind, "label": label.unwrap_or_default(), "data": data}),
        );
        Some(info["tabz"].clone())
    }

    pub fn add_record(
        &mut self,
        user: &str,
        list: &str,
        position: &str,
        parent: &str,
        cells: &[Value],
    ) -> Result<Value, &'static str> {
        let columns =
            self.file_info.get(list).ok_or("list_not_found")?["list_metadata"]["schema"].clone();
        let at = self.next_ts();
        let known = self.lists.get_mut(list).ok_or("list_not_found")?;
        known.next += 1;
        let id = format!("Rec{:03}{}", known.next, &list[1..]);
        let mut record = json!({
            "id": id, "list_id": list, "date_created": at / 1_000_000, "created_by": user, "updated_by": user,
            "updated_timestamp": (at / 1_000_000).to_string(), "position": position, "view_positions": {},
            "parent_record_id": parent, "thread_ts": ts(at), "archived": false, "fields": [],
        });
        for cell in cells {
            set_cell(&mut record, &columns, cell)?;
        }
        for cell in cells {
            if is_owner(&columns, cell) {
                known.assign(user, list, &id, cell, &[]);
            }
        }
        known.records.push(record.clone());
        let count = known.records.len();
        self.file_info.get_mut(list).ok_or("list_not_found")?["list_limits"]["row_count"] =
            json!(count);
        let root = json!({
            "type": "message", "subtype": "list_record_comment", "user": user, "text": "", "ts": ts(at),
            "slack_list": {"list_id": list, "list_record_id": id},
        });
        self.insert(&comments(list), root)?;
        self.emit(
            Audience::Everyone,
            json!({"type": "list_record_created", "list_id": list, "record": record}),
        );
        Ok(record)
    }

    /// Changes cells as `lists.cells.update` does.
    pub fn set_cells(&mut self, user: &str, list: &str, cells: &Value) -> Result<(), &'static str> {
        let columns =
            self.file_info.get(list).ok_or("list_not_found")?["list_metadata"]["schema"].clone();
        let known = self.lists.get_mut(list).ok_or("list_not_found")?;
        let cells = cells.as_array().ok_or("invalid_arguments")?;
        if cells.is_empty() || cells.len() > 100 {
            return Err("invalid_arguments");
        }
        for cell in cells {
            let record = known
                .records
                .iter_mut()
                .find(|record| record["id"] == cell["row_id"]);
            let record = record.ok_or("record_not_found")?;
            let old = record["fields"].as_array().into_iter().flatten();
            let mut old = old.filter(|old| old["column_id"] == cell["column_id"]);
            let old = old.next().map_or(Vec::new(), people);
            set_cell(record, &columns, cell)?;
            record["updated_by"] = json!(user);
            record["updated_timestamp"] = json!((now() / 1_000_000).to_string());
            let row = cell["row_id"].as_str().unwrap_or_default();
            if is_owner(&columns, cell) {
                known.assign(user, list, row, cell, &old);
            }
        }
        self.emit(
            Audience::Everyone,
            json!({"type": "list_cells_updated", "list_id": list, "cells": cells}),
        );
        Ok(())
    }

    pub fn records(&self, list: &str) -> &[Value] {
        self.lists
            .get(list)
            .map_or(&[], |known| known.records.as_slice())
    }

    pub fn list_call(
        &mut self,
        me: &str,
        method: &str,
        params: &Params,
    ) -> Result<Value, &'static str> {
        let text = |key: &str| params.get(key).map_or("", String::as_str);
        let json = |key: &str| params.get(key).map_or(Value::Null, |text| read(text));
        if method == "lists.create" {
            return self.create_list(me, params);
        }
        if method == "lists.import" {
            return self.read_csv(params.get("file").map_or("", String::as_str));
        }
        if method == "lists.templates" {
            let known = TEMPLATES.map(|(id, name, description, icon)| {
                let (schema, items) = template(id).unwrap_or_default();
                let records: Vec<Value> = items.iter().map(|cells| json!({"fields": cells})).collect();
                json!({"id": id, "name": name, "description": description, "icon": icon, "schema": schema, "previewRecords": records})
            });
            return Ok(
                json!({"templates": [], "starter_templates": [], "template_files": known, "starter_template_files": []}),
            );
        }
        let list = if method == "lists.update" {
            text("id")
        } else {
            text("list_id")
        }
        .to_owned();
        if !self.lists.contains_key(&list) {
            return Err("list_not_found");
        }
        let ids = || -> Vec<String> {
            let ids = text("ids").split(',').chain([text("id")]);
            ids.filter(|id| !id.is_empty()).map(str::to_owned).collect()
        };
        match method {
            "lists.open" => {
                let about = &self.file_info[&list]["list_metadata"];
                Ok(
                    json!({"last_read_timestamp": "0", "resolved_default_view": about["default_view"], "pinned_view_ids": []}),
                )
            }
            "lists.records.list" => {
                let archived = text("archived") == "true";
                let records = self.records(&list).iter();
                let records: Vec<&Value> = records
                    .filter(|record| record["archived"] == archived)
                    .collect();
                let followers = self.lists.get(&list).map(|known| &known.followers);
                let follows = |id: &Value| {
                    let followers = followers.and_then(|all| all.get(id.as_str()?));
                    followers.is_some_and(|users| users.iter().any(|user| user == me))
                };
                let records: Vec<Value> = records
                    .into_iter()
                    .map(|record| {
                        let mut record = record.clone();
                        record["is_subscribed"] = json!(follows(&record["id"]));
                        record
                    })
                    .collect();
                Ok(json!({"records": records, "response_metadata": {"next_cursor": ""}}))
            }
            "lists.records.info" => {
                let record = self
                    .records(&list)
                    .iter()
                    .find(|record| record["id"] == text("id"));
                let record = record.ok_or("record_not_found")?;
                Ok(json!({"record": record, "list": self.file_info[&list]}))
            }
            "lists.addToList" => {
                let (channel, at) = (text("channel_id"), text("message_ts"));
                let known = self.channels.get(channel).ok_or("channel_not_found")?;
                let at: u64 = at
                    .replace('.', "")
                    .parse()
                    .map_err(|_| "message_not_found")?;
                let said = known.messages.get(&at).ok_or("message_not_found")?["text"].clone();
                let said = said.as_str().unwrap_or_default().to_owned();
                let file = self.file_info.get_mut(&list).ok_or("list_not_found")?;
                let base = file["permalink"].as_str().unwrap_or_default();
                let base = base.split("/lists/").next().unwrap_or_default();
                let link = format!("{base}/archives/{channel}/p{at}");
                let schema = items(&mut file["list_metadata"]["schema"]);
                if !schema.iter().any(|column| column["type"] == "message") {
                    schema.push(json!({"id": "Col0SAID", "key": "Col0SAID", "name": "Message", "type": "message", "options": {}}));
                }
                let id_of = |found: Option<&Value>| found.map(|column| column["id"].clone());
                let message = id_of(schema.iter().find(|column| column["type"] == "message"));
                let primary = id_of(
                    schema
                        .iter()
                        .find(|column| column["is_primary_column"] == true),
                );
                let cells = [
                    json!({"column_id": primary, "rich_text": words(&said), "text": said}),
                    json!({"column_id": message, "message": [link]}),
                ];
                let count = self.records(&list).len();
                let record = self.add_record(me, &list, &place(count), "", &cells)?;
                Ok(json!({"record": record, "list": self.file_info[&list]}))
            }
            "lists.records.subscriptions.get"
            | "lists.records.subscriptions.add"
            | "lists.records.subscriptions.remove" => {
                let known = self.lists.get_mut(&list).ok_or("list_not_found")?;
                let users = known.followers.entry(text("id").to_owned()).or_default();
                if method.ends_with("get") {
                    return Ok(json!({"subscribers": users}));
                }
                users.retain(|user| user != me);
                if method.ends_with("add") {
                    users.push(me.to_owned());
                }
                Ok(json!({}))
            }
            "lists.cells.update" => {
                self.set_cells(me, &list, &json("cells"))?;
                Ok(json!({"cells": json("cells")}))
            }
            "lists.records.create" => {
                let cells = json("initial_fields");
                let cells = cells.as_array().map_or(&[][..], Vec::as_slice);
                let position = text("position");
                let count = self.records(&list).len();
                let position = if position.is_empty() {
                    place(count)
                } else {
                    position.to_owned()
                };
                let record =
                    self.add_record(me, &list, &position, text("parent_record_id"), cells)?;
                Ok(json!({"record": record}))
            }
            "lists.records.delete" | "lists.records.deleteMultiple" => {
                let ids = ids();
                if let Some(known) = self.lists.get_mut(&list) {
                    let gone = |id: &Value| {
                        id.as_str()
                            .is_some_and(|id| ids.iter().any(|gone| gone == id))
                    };
                    known.records.retain(|record| {
                        !gone(&record["id"]) && !gone(&record["parent_record_id"])
                    });
                }
                for id in ids {
                    self.emit(
                        Audience::Everyone,
                        json!({"type": "list_record_removed", "list_id": list, "id": id}),
                    );
                }
                Ok(json!({}))
            }
            "lists.records.archive" => {
                let (ids, restore) = (ids(), text("restore") == "true");
                for record in self
                    .lists
                    .get_mut(&list)
                    .into_iter()
                    .flat_map(|known| &mut known.records)
                {
                    if record["id"]
                        .as_str()
                        .is_some_and(|id| ids.iter().any(|known| known == id))
                    {
                        record["archived"] = json!(!restore);
                    }
                }
                self.emit(
                    Audience::Everyone,
                    json!({"type": "list_records_archived", "list_id": list, "ids": ids, "restore": restore}),
                );
                Ok(json!({}))
            }
            "lists.records.reorder" => {
                if params.contains_key("cells") {
                    self.set_cells(me, &list, &json("cells"))?;
                }
                let known = self.lists.get_mut(&list).ok_or("list_not_found")?;
                let record = known
                    .records
                    .iter_mut()
                    .find(|record| record["id"] == text("id"));
                let record = record.ok_or("record_not_found")?;
                record["view_positions"][text("view_id")] = json!(text("position"));
                let event = json!({"type": "list_record_updated", "list_id": list, "id": record["id"], "record": record});
                self.emit(Audience::Everyone, event);
                Ok(json!({}))
            }
            _ => {
                let file = self.file_info.get_mut(&list).ok_or("list_not_found")?;
                let made = change_about(file, method, params)?;
                let out = json!({"list": file, "id": made});
                self.file_changed(&list);
                Ok(out)
            }
        }
    }

    fn create_list(&mut self, me: &str, params: &Params) -> Result<Value, &'static str> {
        let text = |key: &str| params.get(key).map_or("", String::as_str);
        let title = if text("name").is_empty() {
            "Untitled list"
        } else {
            text("name")
        };
        let copied = params.get("copy_from_list_id");
        if let Some(from) = copied {
            let mut about =
                self.file_info.get(from).ok_or("list_not_found")?["list_metadata"].clone();
            about["description"] = json!("");
            let records = self.records(from).iter();
            let records = records
                .filter(|record| record["archived"] != true && record["parent_record_id"] == "")
                .filter(|_| text("include_copied_list_records") == "true");
            let records = records.map(|record| record["fields"].clone()).collect();
            let id = self.add_list(me, title, about, records);
            return Ok(json!({"list": self.file_info[&id]}));
        }
        if let Some((schema, items)) = template(text("template_file_id")) {
            let known = TEMPLATES
                .iter()
                .find(|(id, ..)| *id == text("template_file_id"));
            let about = json!({
                "schema": schema, "icon": known.map(|(.., icon)| icon), "description": "", "default_view": "View001",
                "views": [{"id": "View001", "name": "All items", "type": "table", "is_all_items_view": true, "default_view_key": "all_items", "position": place(0), "columns": []}],
            });
            let id = self.add_list(me, title, about, items);
            return Ok(json!({"list": self.file_info[&id]}));
        }
        if params.contains_key("file") {
            return self.import_list(me, title, params);
        }
        let mut schema = json!([{"id": "Col0NAME001", "key": "name", "name": "Name", "type": "text", "is_primary_column": true, "options": {}}]);
        let todo = text("todo_mode") == "true";
        if todo {
            schema = json!([
                {"id": "Col0NAME001", "key": "name", "name": "Task", "type": "text", "is_primary_column": true, "options": {}},
                {"id": "Col00", "key": "todo_completed", "name": "Completed", "type": "todo_completed", "options": {}},
                {"id": "Col01", "key": "todo_assignee", "name": "Assignee", "type": "todo_assignee", "options": {"format": "single_entity"}},
                {"id": "Col02", "key": "todo_due_date", "name": "Due date", "type": "todo_due_date", "options": {}},
            ]);
        }
        let about = json!({
            "schema": schema, "icon": text("icon"), "description": text("description"), "todo_mode": todo, "default_view": "View001",
            "views": [{"id": "View001", "name": "All items", "type": "table", "is_all_items_view": true, "default_view_key": "all_items", "position": place(0), "columns": []}],
        });
        let id = self.add_list(me, title, about, Vec::new());
        Ok(json!({"list": self.file_info[&id]}))
    }

    /// The items that a user got from others, as the activity shows them.
    pub fn assigned(&self, me: &str) -> impl Iterator<Item = &Assigned> {
        let all = self.lists.values().flat_map(|known| &known.assigned);
        all.filter(move |one| one.user == me)
    }

    /// What is in the file of a form, by its address.
    fn text_of(&self, file: &str) -> Option<String> {
        let id = file.split("/files/").nth(1)?.split('/').next()?;
        match self.files.get(id)? {
            Content::Bytes(bytes) => Some(String::from_utf8_lossy(bytes).into_owned()),
            Content::Scene { .. } => None,
        }
    }

    /// The columns of a CSV file, each with its name in the first row.
    fn read_csv(&self, file: &str) -> Result<Value, &'static str> {
        let csv = self.text_of(file).ok_or("file_not_found")?;
        let rows: Vec<Vec<String>> = csv.lines().map(split).collect();
        let names = rows.first().ok_or("invalid_file")?;
        let columns = (0..names.len()).map(|at| {
            let cells: Vec<&str> = rows
                .iter()
                .map(|row| row.get(at).map_or("", String::as_str))
                .collect();
            let is_number = cells[1..].iter().all(|cell| cell.parse::<f64>().is_ok());
            json!({"rows": cells, "type": if is_number { "number" } else { "text" }})
        });
        Ok(json!({"columns": columns.collect::<Vec<_>>()}))
    }

    /// Makes a list of a CSV file with the fields that the user chose for its columns.
    fn import_list(
        &mut self,
        me: &str,
        title: &str,
        params: &Params,
    ) -> Result<Value, &'static str> {
        let text = |key: &str| params.get(key).map_or("", String::as_str);
        let csv = self.text_of(text("file")).ok_or("file_not_found")?;
        let mut schema: Vec<Value> =
            serde_json::from_str(text("schema")).map_err(|_| "invalid_schema")?;
        for column in &mut schema {
            let is_primary = column["key"] == "name";
            column["id"] = if is_primary {
                json!("Col0NAME")
            } else {
                column["key"].clone()
            };
            column["is_primary_column"] = json!(is_primary);
        }
        let records = csv.lines().skip(1).map(|line| {
            let cells = split(line);
            let cells = schema
                .iter()
                .zip(&cells)
                .filter(|(_, cell)| !cell.is_empty());
            let cells = cells.filter_map(|(column, cell)| {
                let id = &column["id"];
                Some(match column["type"].as_str()? {
                    "number" => json!({"column_id": id, "number": [cell.parse::<f64>().ok()?]}),
                    "select" => {
                        let choices = column["options"]["choices"].as_array()?.iter();
                        let labels: Vec<&str> = cell.split(',').map(str::trim).collect();
                        let chosen = choices.filter(|one| {
                            let label = one["label"].as_str().unwrap_or_default();
                            label == cell || labels.contains(&label)
                        });
                        let chosen: Vec<&Value> = chosen.map(|one| &one["value"]).collect();
                        json!({"column_id": id, "select": chosen})
                    }
                    _ => json!({"column_id": id, "rich_text": words(cell), "text": cell}),
                })
            });
            cells.collect::<Value>()
        });
        let records = records.collect();
        let about = json!({
            "schema": schema, "icon": "", "description": text("description"), "default_view": "View001",
            "views": [{"id": "View001", "name": "All items", "type": "table", "is_all_items_view": true, "default_view_key": "all_items", "position": place(0), "columns": []}],
        });
        let id = self.add_list(me, title, about, records);
        Ok(json!({"list": self.file_info[&id]}))
    }

    /// The messages that link to an address, as `entities.refs.list` tells them.
    pub fn links_to(&self, url: &str) -> Value {
        let mut refs = Vec::new();
        for (id, channel) in &self.channels {
            for message in channel.messages.values() {
                let text = message["text"].as_str().unwrap_or_default();
                if !url.is_empty() && text.contains(url) {
                    refs.push(json!({"channel_id": id, "timestamp": message["ts"]}));
                }
            }
        }
        json!({"refs": refs})
    }
}

impl Records {
    /// Keeps who got an item with this cell.
    fn assign(&mut self, by: &str, list: &str, row: &str, cell: &Value, old: &[String]) {
        let new = people(cell).into_iter();
        for user in new.filter(|user| user != by && !old.contains(user)) {
            let facts = json!({"list_id": list, "row_id": row, "column_id": cell["column_id"], "assigned_by": by});
            self.assigned.push(Assigned {
                user,
                at: now(),
                item: json!({"type": "list_record_assigned", "list_payload": facts}),
            });
        }
    }
}

/// The cells of a line of a CSV file.
fn split(line: &str) -> Vec<String> {
    let (mut cells, mut quoted) = (vec![String::new()], false);
    for letter in line.chars() {
        match letter {
            '"' => quoted = !quoted,
            ',' if !quoted => cells.push(String::new()),
            letter => cells.last_mut().expect("one is always there").push(letter),
        }
    }
    cells
}

/// Changes the columns, the views or the name. Answers with the ID of what is new.
fn change_about(
    file: &mut Value,
    method: &str,
    params: &Params,
) -> Result<Option<String>, &'static str> {
    let text = |key: &str| params.get(key).map_or("", String::as_str);
    // Everything that the client sent, with JSON where it is JSON. Names and places are text.
    let mut sent = Map::new();
    for (key, value) in params {
        let value = match key.as_str() {
            "token" | "list_id" | "id" | "key" | "view_id" | "reason" => continue,
            "name" | "position" | "icon" | "description" | "default_view" => json!(value),
            _ => read(value),
        };
        sent.insert(key.clone(), value);
    }
    let about = &mut file["list_metadata"];
    let fresh = |known: &Vec<Value>, kind: &str| {
        let taken = |id: &str| known.iter().any(|item| item["id"] == id);
        (1..)
            .map(|at| format!("{kind}{at:08}"))
            .find(|id| !taken(id))
    };
    match method {
        "lists.update" => {
            if let Some(name) = sent.remove("name") {
                file["title"] = name.clone();
                file["name"] = name;
            }
            merge(&mut file["list_metadata"], &sent);
        }
        "lists.columns.create" => {
            let columns = items(&mut about["schema"]);
            let id = fresh(columns, "Col").ok_or("invalid_arguments")?;
            sent.insert("id".into(), json!(id));
            sent.insert("key".into(), json!(id));
            let to = sent.remove("position");
            columns.push(sent.into());
            let columns = about["schema"].clone();
            let views = items(&mut about["views"]).iter_mut();
            for view in views.filter(|view| view["id"] == text("view_id")) {
                let to = to.as_ref().and_then(|to| to.as_str()?.parse::<u64>().ok());
                let change = json!({"key": id, "visible": true, "position": to});
                change_shown(view, &columns, &change)?;
            }
            return Ok(Some(id));
        }
        "lists.columns.update" => {
            let columns = items(&mut about["schema"]);
            let column = columns
                .iter_mut()
                .find(|column| column["key"] == text("key"));
            sent.remove("backfill_missing_cells_with_default");
            merge(column.ok_or("column_not_found")?, &sent);
        }
        "lists.columns.delete" => {
            let columns = items(&mut about["schema"]);
            let known = columns.iter().find(|column| column["key"] == text("key"));
            if known.ok_or("column_not_found")?["is_primary_column"] == true {
                return Err("invalid_primary_column");
            }
            columns.retain(|column| column["key"] != text("key"));
        }
        "lists.views.create" => {
            let views = items(&mut about["views"]);
            let id = fresh(views, "View").ok_or("invalid_arguments")?;
            sent.insert("id".into(), json!(id));
            sent.insert("position".into(), json!(place(views.len())));
            views.push(sent.into());
            return Ok(Some(id));
        }
        "lists.views.update" => {
            let columns = about["schema"].clone();
            let views = items(&mut about["views"]);
            let view = views.iter_mut().find(|view| view["id"] == text("id"));
            let view = view.ok_or("view_not_found")?;
            if let Some(change) = sent.remove("column") {
                change_shown(view, &columns, &change)?;
            }
            merge(view, &sent);
        }
        "lists.views.delete" => {
            let views = items(&mut about["views"]);
            let before = views.len();
            views.retain(|view| view["id"] != text("id"));
            if views.len() == before {
                return Err("view_not_found");
            }
        }
        "lists.setDefaultView" => about["default_view"] = json!(text("view_id")),
        _ => return Err("unknown_method"),
    }
    Ok(None)
}

/// Changes how a view shows one column. The position is a place in the row of columns.
fn change_shown(view: &mut Value, columns: &Value, change: &Value) -> Result<(), &'static str> {
    let columns = columns.as_array().ok_or("invalid_schema")?;
    let column = columns.iter().find(|column| column["key"] == change["key"]);
    let column = column.ok_or("column_not_found")?;
    let shown = items(&mut view["columns"]);
    for known in columns {
        if !shown.iter().any(|shown| shown["id"] == known["id"]) {
            shown.push(
                json!({"id": known["id"], "key": known["key"], "position": "~", "visible": true}),
            );
        }
    }
    shown.sort_by_key(|shown| shown["position"].as_str().unwrap_or_default().to_owned());
    let at = shown.iter().position(|shown| shown["id"] == column["id"]);
    let mut own = shown.remove(at.ok_or("column_not_found")?);
    let mut change = change.as_object().cloned().ok_or("invalid_arguments")?;
    let to = change.remove("position").and_then(|to| to.as_u64());
    merge(&mut own, &change);
    let to = to
        .map_or(at.unwrap_or(0), |to| to as usize)
        .min(shown.len());
    shown.insert(to, own);
    for (at, shown) in shown.iter_mut().enumerate() {
        shown["position"] = json!(place(at));
    }
    Ok(())
}
