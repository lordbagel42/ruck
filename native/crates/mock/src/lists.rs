//! Slack's lists. A list is a file whose metadata holds the columns and views; its records are here.

use std::collections::HashMap;

use serde_json::{Map, Value, json};

use crate::world::{Audience, Channel, World, now, ts};

type Params = HashMap<String, String>;

#[derive(Default)]
pub struct Records {
    records: Vec<Value>,
    next: u32,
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
    ];
    let mut cards = all;
    for at in [6, 7, 8, 9] {
        cards[at].1 = false;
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
}

fn items(value: &mut Value) -> &mut Vec<Value> {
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
        id
    }

    /// Puts a list in the tabs of a channel.
    pub fn add_tab(&mut self, channel: &str, kind: &str, file: &str) -> Option<Value> {
        let label = self.file_info.get(file)?["title"].clone();
        let info = &mut self.channels.get_mut(channel)?.info["properties"];
        // Newer channels have `tabz` with all of their tabs, older ones only `tabs`.
        if info["tabz"].is_null() {
            info["tabz"] = match &info["tabs"] {
                Value::Null => json!([]),
                tabs => tabs.clone(),
            };
        }
        let tabs = items(&mut info["tabz"]);
        let id = format!("Ct{:03}{file}", tabs.len());
        tabs.push(json!({"id": id, "type": kind, "label": label, "data": {"file_id": file}}));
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
            set_cell(record, &columns, cell)?;
            record["updated_by"] = json!(user);
            record["updated_timestamp"] = json!((now() / 1_000_000).to_string());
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
            sent.remove("position");
            columns.push(sent.into());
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
