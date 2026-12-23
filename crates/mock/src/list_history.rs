//! What Slack keeps of the changes to a list: whole versions, and each change of a value.

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::lists::items;
use crate::world::{World, now};

type Params = HashMap<String, String>;

/// Changes of one person within this time make one version, in microseconds.
const SITTING: u64 = 5 * 60 * 1_000_000;

#[derive(Default)]
pub struct History {
    /// The oldest first.
    versions: Vec<Version>,
    edits: Vec<Value>,
}

#[derive(Clone)]
struct Version {
    author: String,
    from: u64,
    until: u64,
    title: Value,
    about: Value,
    records: Vec<Value>,
    changed: Vec<Value>,
}

pub fn takes(method: &str) -> bool {
    method.starts_with("lists.history.")
        || matches!(method, "lists.edits.list" | "lists.records.restore")
}

/// The value of a cell as an edit names it.
fn plain(column: &Value, cell: &Value) -> Value {
    let first = |name: &str| cell[name][0].clone();
    match column["type"].as_str().unwrap_or_default() {
        "text" | "rich_text" => match &cell["rich_text"] {
            Value::Null => Value::Null,
            words => json!(words.to_string()),
        },
        "number" | "currency" => first("number"),
        "rating" => first("rating"),
        "select" | "multi_select" => first("select"),
        "date" | "due_date" | "todo_due_date" => first("date"),
        "user" | "assignee" | "todo_assignee" | "vote" => first("user"),
        "checkbox" | "completed" | "todo_completed" => json!(cell["checkbox"] == true),
        "attachment" => first("attachment"),
        "link" => first("link")["original_url"].clone(),
        _ => Value::Null,
    }
}

fn field<'a>(record: &'a Value, column: &Value) -> &'a Value {
    let fields = record["fields"].as_array().into_iter().flatten();
    let mut fields = fields.filter(|field| field["column_id"] == *column);
    fields.next().unwrap_or(&Value::Null)
}

/// What is different between two versions, named as what the newer one did.
fn compare(old: &Version, new: &Version) -> Vec<Value> {
    let mut out = Vec::new();
    let mut tell = |kind: &str, action: &str, more: Value| {
        let mut entry =
            json!({"entity_type": kind, "action": action, "date_created": new.until / 1_000_000});
        for (key, value) in more.as_object().into_iter().flatten() {
            entry[key] = value.clone();
        }
        out.push(entry);
    };
    if old.title != new.title {
        tell(
            "list",
            "update",
            json!({"action_subtype": "list_title_updated"}),
        );
    }
    if old.about["description"] != new.about["description"] {
        tell(
            "list",
            "update",
            json!({"action_subtype": "list_description_updated"}),
        );
    }
    let columns = |version: &Version| {
        let schema = version.about["schema"].as_array().cloned();
        schema.unwrap_or_default()
    };
    let (before, after) = (columns(old), columns(new));
    let with = |all: &[Value], id: &Value| all.iter().find(|one| one["id"] == *id).cloned();
    for column in &before {
        match with(&after, &column["id"]) {
            None => tell("column", "delete", json!({"column_id": column["id"]})),
            Some(now) if now != *column => {
                tell("column", "update", json!({"column_id": column["id"]}));
            }
            _ => {}
        }
    }
    for column in &after {
        if with(&before, &column["id"]).is_none() {
            tell("column", "add", json!({"column_id": column["id"]}));
        }
    }
    for record in &old.records {
        let Some(now) = with(&new.records, &record["id"]) else {
            tell("row", "delete", json!({"row_id": record["id"]}));
            continue;
        };
        if now["archived"] != record["archived"] {
            tell("row", "archive", json!({"row_id": record["id"]}));
        }
        for column in &after {
            if field(record, &column["id"]) != field(&now, &column["id"]) {
                let place = json!({"row_id": record["id"], "column_id": column["id"]});
                tell("cell", "update", place);
            }
        }
    }
    for record in &new.records {
        if with(&old.records, &record["id"]).is_none() {
            tell("row", "add", json!({"row_id": record["id"]}));
        }
    }
    out
}

impl World {
    fn version_now(&self, author: &str, list: &str, at: u64) -> Option<Version> {
        let file = self.file_info.get(list)?;
        Some(Version {
            author: author.to_owned(),
            from: at,
            until: at,
            title: file["title"].clone(),
            about: file["list_metadata"].clone(),
            records: self.records(list).to_vec(),
            changed: Vec::new(),
        })
    }

    /// Keeps what a list is now as a version, with the changes of values since the last one.
    pub fn keep_list(&mut self, author: &str, list: &str, at: u64) {
        let Some(mut new) = self.version_now(author, list, at) else {
            return;
        };
        let history = self.list_history.entry(list.to_owned()).or_default();
        if let Some(last) = history.versions.last() {
            new.changed = compare(last, &new);
            if new.changed.is_empty() {
                return;
            }
            for change in &new.changed {
                if change["entity_type"] != "cell" {
                    continue;
                }
                let of = |version: &Version| {
                    let mut records = version.records.iter();
                    records.find(|one| one["id"] == change["row_id"]).cloned()
                };
                let schema = new.about["schema"].as_array().into_iter().flatten();
                let mut schema = schema.filter(|one| one["id"] == change["column_id"]);
                let (Some(old), Some(now), Some(column)) = (of(last), of(&new), schema.next())
                else {
                    continue;
                };
                let id = &column["id"];
                let number = history.edits.len() as u64;
                history.edits.push(json!({
                    "id": (at + number).to_string(), "record_id": change["row_id"], "edit_key": column["key"],
                    "column_config": column, "created_by": author, "date_created": at / 1_000_000,
                    "old_value": plain(column, field(&old, id)), "new_value": plain(column, field(&now, id)),
                }));
            }
        }
        if let Some(last) = history.versions.last_mut()
            && last.author == author
            && at < last.from + SITTING
        {
            last.changed.append(&mut new.changed);
            (new.from, new.changed) = (last.from, std::mem::take(&mut last.changed));
            *last = new;
            return;
        }
        history.versions.push(new);
    }

    /// Lets a seeded list have a past: three people worked on it over the last days.
    pub fn seed_history(&mut self, list: &str, now: u64) {
        const HOUR: u64 = 60 * 60 * 1_000_000;
        self.list_history.remove(list);
        let Some(last) = self.version_now("", list, now) else {
            return;
        };
        type Cells<'a> = &'a [(usize, &'a str, Value)];
        let steps: [(&str, u64, Cells, usize); 4] = [
            (
                "UADA",
                76,
                &[
                    (1, "Col0STATE", json!({"select": ["Opt0IDEA"]})),
                    (3, "Col0STATE", json!({"select": ["Opt0NEXT"]})),
                    (3, "Col0OWNER", json!({"user": ["UBRAM"]})),
                    (3, "Col0NOTES", Value::Null),
                    (3, "Col0COST", json!({"number": [300]})),
                ],
                2,
            ),
            (
                "UBRAM",
                27,
                &[
                    (3, "Col0STATE", json!({"select": ["Opt0WORK"]})),
                    (3, "Col0NOTES", Value::Null),
                ],
                1,
            ),
            (
                "USAM",
                26,
                &[(3, "Col0STATE", json!({"select": ["Opt0WORK"]}))],
                0,
            ),
            ("UBRAM", 3, &[], 0),
        ];
        for (author, hours, cells, missing) in steps {
            let mut records = last.records.clone();
            for (at, column, value) in cells {
                let fields = items(&mut records[*at]["fields"]);
                fields.retain(|field| field["column_id"] != *column);
                if let Some(value) = value.as_object() {
                    let mut field = json!({"column_id": column, "key": column});
                    for (key, value) in value {
                        field[key] = value.clone();
                    }
                    fields.push(field);
                }
            }
            for _ in 0..missing {
                let at = records
                    .iter()
                    .rposition(|one| one["parent_record_id"] == "" && one["archived"] == false);
                records.remove(at.expect("a seeded record"));
            }
            let first = hours == 76;
            if let Some(file) = self.file_info.get_mut(list) {
                file["title"] = if first {
                    json!("Launch")
                } else {
                    last.title.clone()
                };
            }
            self.put_records(list, records);
            self.keep_list(author, list, now - hours * HOUR);
        }
    }

    fn list_version(&self, list: &str, at: &str) -> Result<Version, &'static str> {
        let at: u64 = at.parse().map_err(|_| "invalid_arguments")?;
        let versions = self
            .list_history
            .get(list)
            .map(|history| &history.versions[..]);
        let mut versions = versions.unwrap_or_default().iter();
        let found = versions.find(|version| version.until == at);
        found.cloned().ok_or("version_not_found")
    }

    pub fn list_history_call(
        &mut self,
        me: &str,
        method: &str,
        params: &Params,
    ) -> Result<Value, &'static str> {
        let text = |key: &str| params.get(key).map_or("", String::as_str);
        let list = text("list_id").to_owned();
        let file = self.file_info.get(&list).ok_or("list_not_found")?.clone();
        let history = self.list_history.get(&list);
        match method {
            "lists.history.list" => {
                let versions = history.map(|history| &history.versions[..]);
                let versions = versions.unwrap_or_default().iter().rev();
                let from: usize = text("cursor").parse().unwrap_or(0);
                let limit: usize = text("limit").parse().unwrap_or(30);
                let count = versions.len();
                let versions = versions.skip(from).take(limit).map(|version| {
                    json!({"author": version.author, "window_start": version.from, "window_end": version.until,
                        "edited_entities": version.changed})
                });
                let versions: Vec<Value> = versions.collect();
                let next = if from + versions.len() < count {
                    (from + versions.len()).to_string()
                } else {
                    String::new()
                };
                Ok(json!({"versions": versions, "response_metadata": {"next_cursor": next}}))
            }
            "lists.history.load" => {
                let version = self.list_version(&list, text("timestamp"))?;
                let now = self
                    .version_now(me, &list, now())
                    .ok_or("version_not_found")?;
                let mut old = file;
                old["title"] = version.title.clone();
                old["list_metadata"] = version.about.clone();
                old["list_records"] = json!(version.records);
                // Named as what a restore would do.
                Ok(json!({"list": old, "edited_entities_vs_current": compare(&now, &version)}))
            }
            "lists.history.restorePreview" => {
                let version = self.list_version(&list, text("restore_timestamp_micros"))?;
                let live = self
                    .version_now(me, &list, now())
                    .ok_or("version_not_found")?;
                let changes = compare(&live, &version);
                let of = |kind: &str, action: &str| {
                    let same = changes.iter().filter(|change| {
                        change["entity_type"] == kind && change["action"] == action
                    });
                    same.cloned().collect::<Vec<_>>()
                };
                let named = |version: &Version, changes: &[Value]| -> Vec<Value> {
                    let schema = version.about["schema"].as_array().into_iter().flatten();
                    let of = |column: &&Value| {
                        changes
                            .iter()
                            .any(|change| change["column_id"] == column["id"])
                    };
                    let named = schema.filter(of);
                    named
                        .map(|column| json!({"column_id": column["id"], "column_name": column["name"], "name": column["name"]}))
                        .collect()
                };
                let cells = of("cell", "update");
                let empty = |change: &&Value| {
                    let mut records = version.records.iter();
                    let record = records.find(|one| one["id"] == change["row_id"]);
                    record.is_none_or(|record| field(record, &change["column_id"]).is_null())
                };
                let cleared = cells.iter().filter(empty).count();
                let (back, gone, other) = (
                    of("column", "add"),
                    of("column", "delete"),
                    of("column", "update"),
                );
                Ok(json!({
                    "preview_token": format!("{list}-{}", version.until),
                    "row_resurrect_count": of("row", "add").len(), "row_delete_count": of("row", "delete").len(),
                    "column_resurrect_count": back.len(), "columns_to_resurrect": named(&version, &back),
                    "column_delete_count": gone.len(), "columns_to_delete": named(&live, &gone),
                    "column_revert_count": other.len(), "columns_to_revert_options": named(&version, &other),
                    "columns_to_rename": [], "columns_to_revert_type": [],
                    "cell_revert_count": cells.len() - cleared, "cell_clear_count": cleared,
                }))
            }
            "lists.history.restoreExecute" => {
                let version = self.list_version(&list, text("restore_timestamp_micros"))?;
                if text("preview_token") != format!("{list}-{}", version.until) {
                    return Err("invalid_preview");
                }
                let file = self.file_info.get_mut(&list).ok_or("list_not_found")?;
                (file["title"], file["list_metadata"]) = (version.title, version.about);
                self.put_records(&list, version.records);
                self.file_changed(&list);
                self.keep_list(me, &list, now());
                Ok(json!({}))
            }
            "lists.edits.list" => {
                let edits = history.map(|history| &history.edits[..]);
                let edits = edits.unwrap_or_default().iter().rev();
                let edits = edits.filter(|edit| edit["record_id"] == text("edited_member_id"));
                Ok(json!({"edits": edits.collect::<Vec<_>>()}))
            }
            "lists.records.restore" => {
                // The item goes back to what it was right after this change.
                let edits = history.map(|history| history.edits.clone());
                let edits = edits.unwrap_or_default();
                let at = edits
                    .iter()
                    .position(|edit| edit["id"] == text("timestamp"));
                let later = edits[at.ok_or("version_not_found")? + 1..].iter().rev();
                let later = later.filter(|edit| edit["record_id"] == text("id"));
                let mut records = self.records(&list).to_vec();
                let record = records.iter_mut().find(|one| one["id"] == text("id"));
                let record = record.ok_or("record_not_found")?;
                for edit in later {
                    put_back(record, edit);
                }
                self.put_records(&list, records);
                self.file_changed(&list);
                self.keep_list(me, &list, now());
                Ok(json!({}))
            }
            _ => Err("unknown_method"),
        }
    }
}

/// Undoes an edit in a record.
fn put_back(record: &mut Value, edit: &Value) {
    let (column, old) = (&edit["column_config"], &edit["old_value"]);
    let fields = items(&mut record["fields"]);
    fields.retain(|field| field["column_id"] != column["id"]);
    if old.is_null() || *old == false {
        return;
    }
    let name = match column["type"].as_str().unwrap_or_default() {
        "text" | "rich_text" => {
            let words: Value =
                serde_json::from_str(old.as_str().unwrap_or_default()).unwrap_or_default();
            fields
                .push(json!({"column_id": column["id"], "key": column["key"], "rich_text": words}));
            return;
        }
        "currency" => "number",
        "todo_due_date" | "due_date" => "date",
        "todo_assignee" | "assignee" | "vote" => "user",
        "todo_completed" | "completed" | "checkbox" => {
            fields.push(json!({"column_id": column["id"], "key": column["key"], "checkbox": old}));
            return;
        }
        other => other,
    };
    let mut field = json!({"column_id": column["id"], "key": column["key"]});
    field[name] = json!([old]);
    fields.push(field);
}
