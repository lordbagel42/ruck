//! What the user keeps: to-dos and saved items, which are messages, files, items of lists and
//! notes that the user wrote.

use std::cmp::Reverse;

use serde_json::{Value, json};

use crate::pages::Params;
use crate::world::{Audience, World, micros, now, ts};

/// The user, the ID of the item, and the time of a message or the ID of a row in a list.
pub type Key = (String, String, String);

#[derive(Clone, Default)]
pub struct Saved {
    pub kind: String,
    /// What the user wrote, as blocks.
    pub description: Value,
    /// Unix seconds, as all the times here. A to-do without a reminder has the time of its
    /// creation, and a saved item has 0.
    pub due: i64,
    pub created: i64,
    pub updated: i64,
    /// 0 where it is not done.
    pub completed: i64,
    pub is_archived: bool,
    pub is_todo: bool,
}

impl Saved {
    fn todo_state(&self) -> &'static str {
        match (self.completed > 0, self.is_todo) {
            (true, _) => "completed",
            (_, true) => "to_do",
            _ => "saved",
        }
    }

    /// When it reminds the user. 0 where it does not.
    pub fn reminds(&self) -> i64 {
        if self.due == self.created {
            0
        } else {
            self.due
        }
    }

    fn is_late(&self) -> bool {
        self.completed == 0 && !self.is_archived && (1..=seconds()).contains(&self.reminds())
    }

    fn state(&self) -> &'static str {
        match (self.completed > 0, self.is_archived) {
            (true, _) => "completed",
            (_, true) => "archived",
            _ => "in_progress",
        }
    }

    /// Slack's object, without what tells the item from others.
    pub fn json(&self) -> Value {
        json!({"item_type": self.kind, "date_due": self.due, "date_created": self.created, "date_updated": self.updated,
            "date_completed": self.completed, "is_archived": self.is_archived, "state": self.state(), "todo_state": self.todo_state()})
    }

    fn fits(&self, filter: &str) -> bool {
        let state = self.todo_state();
        match filter {
            "todo" => state == "to_do" && !self.is_archived,
            "todo_with_completed" => state != "saved" && !self.is_archived,
            "saved_with_archived" => state == "saved",
            "completed" => state == "completed",
            "archived" => self.is_archived,
            _ => state != "completed" && !self.is_archived,
        }
    }
}

fn seconds() -> i64 {
    (now() / 1_000_000) as i64
}

impl World {
    pub fn saved_message(&self, user: &str, channel: &str, at: u64) -> Option<&Saved> {
        self.saved.get(&(user.into(), channel.into(), ts(at)))
    }

    fn saved_json(&self, key: &Key) -> Value {
        let Some(saved) = self.saved.get(key) else {
            return Value::Null;
        };
        let (_, id, detail) = key;
        let mut out = saved.json();
        out["item_id"] = json!(id);
        if !detail.is_empty() {
            out["ts"] = json!(detail);
        }
        if saved.kind == "reminder" {
            out["description"] = saved.description.clone();
        }
        if saved.kind == "message" {
            let channel = self.channels.get(id);
            let known = channel.zip(micros(detail));
            let here = known.is_some_and(|(channel, at)| channel.messages.contains_key(&at));
            out["is_tombstoned"] = json!(!here);
        }
        out
    }

    fn mine(&self, me: &str) -> impl Iterator<Item = (&Key, &Saved)> {
        self.saved.iter().filter(move |((user, ..), _)| user == me)
    }

    pub fn saved_counts(&self, me: &str) -> Value {
        let count =
            |fits: &dyn Fn(&Saved) -> bool| self.mine(me).filter(|(_, one)| fits(one)).count();
        json!({
            "uncompleted_count": count(&|one| one.fits("saved")),
            "uncompleted_overdue_count": count(&Saved::is_late),
            "archived_count": count(&|one| one.is_archived),
            "completed_count": count(&|one| one.completed > 0),
            "todo_count": count(&|one| one.fits("todo") && self.is_shown(one)),
            "todo_unfiltered_count": count(&|one| one.fits("todo")),
            "total_count": count(&|_| true),
        })
    }

    /// Whether the filters of the user, which are preferences, show a to-do.
    fn is_shown(&self, one: &Saved) -> bool {
        let on = |name: &str| self.prefs.get(name).and_then(Value::as_bool);
        if one.completed > 0 {
            return on("later_todo_show_completed") != Some(false);
        }
        let hidden = match one.reminds() {
            0 => "later_todo_hide_no_reminder",
            due if due <= seconds() => "later_todo_hide_overdue",
            _ => "later_todo_hide_pending",
        };
        on("later_todo_show_in_progress") != Some(false) && on(hidden) != Some(true)
    }

    fn tell_saved(&mut self, me: &str, kind: &str, saved: Value, client: Option<&String>) {
        let mut event = json!({"type": kind, "saved": saved, "counts": self.saved_counts(me)});
        if let Some(client) = client {
            event["client_id"] = json!(client);
        }
        self.emit(Audience::User(me.into()), event);
    }

    /// Answers the methods of saved items.
    pub fn saved_call(
        &mut self,
        me: &str,
        method: &str,
        params: &Params,
    ) -> Result<Value, &'static str> {
        let text = |name: &str| params.get(name).map_or("", String::as_str);
        let number = |name: &str| -> Result<Option<i64>, &'static str> {
            let value = params.get(name).filter(|value| !value.is_empty());
            value
                .map(|value| value.parse().map_err(|_| "invalid_arguments"))
                .transpose()
        };
        let key: Key = (me.into(), text("item_id").into(), text("ts").into());
        match method {
            "saved.list" => self.saved_list(me, params),
            "saved.get" => Ok(json!({"saved_items": [self.saved_json(&key)]})),
            "saved.add" => {
                let kind = params.get("item_type").ok_or("invalid_arguments")?;
                let created = seconds();
                let due = number("date_due")?.unwrap_or(0);
                let mut key = key;
                let mut description = Value::Null;
                match kind.as_str() {
                    "reminder" => {
                        description = serde_json::from_str(text("description"))
                            .map_err(|_| "invalid_arguments")?;
                        key.1 = format!("Sa{:X}", now());
                    }
                    "message" => {
                        let at = micros(&key.2).ok_or("param_required_ts")?;
                        let channel = self.channels.get(&key.1).ok_or("channel_not_found")?;
                        channel.messages.get(&at).ok_or("message_not_found")?;
                    }
                    "file" if !self.file_info.contains_key(&key.1) => return Err("file_not_found"),
                    "file" | "list_record" | "canvas_section" => {}
                    _ => return Err("invalid_arguments"),
                }
                if self.saved.contains_key(&key) {
                    return Err("already_exists");
                }
                let is_todo = match text("todo_state") {
                    "" => due > 0,
                    state => state == "to_do",
                };
                // The client sends the time of now for "no reminder".
                let created = if is_todo && (created - due).abs() < 60 {
                    due
                } else {
                    created
                };
                let due = if is_todo && due == 0 { created } else { due };
                let saved = Saved {
                    kind: kind.clone(),
                    description,
                    due,
                    created,
                    updated: created,
                    is_todo,
                    ..Saved::default()
                };
                self.saved.insert(key.clone(), saved);
                let item = self.saved_json(&key);
                self.tell_saved(me, "saved_added", item.clone(), params.get("client_id"));
                Ok(json!({"item": item, "counts": self.saved_counts(me)}))
            }
            "saved.update" => {
                let (due, now) = (number("date_due")?, seconds());
                let saved = self.saved.get_mut(&key).ok_or("saved_not_found")?;
                if let Some(description) = params.get("description") {
                    saved.description =
                        serde_json::from_str(description).map_err(|_| "invalid_arguments")?;
                }
                match text("mark") {
                    "" => {}
                    "completed" => saved.completed = now,
                    "archived" => saved.is_archived = true,
                    "uncompleted" => (saved.completed, saved.is_todo) = (0, true),
                    "unarchived" => saved.is_archived = false,
                    _ => return Err("invalid_arguments"),
                }
                if let Some(due) = due {
                    saved.is_todo |= due > 0;
                    saved.due = due;
                }
                match text("todo_state") {
                    "" => {}
                    "to_do" => (saved.is_todo, saved.completed) = (true, 0),
                    "saved" => (saved.is_todo, saved.completed) = (false, 0),
                    "completed" => saved.completed = now,
                    _ => return Err("invalid_arguments"),
                }
                if saved.is_todo && saved.due == 0 {
                    saved.due = saved.created;
                }
                saved.updated = now;
                let item = self.saved_json(&key);
                self.tell_saved(me, "saved_updated", item.clone(), None);
                Ok(json!({"item": item, "counts": self.saved_counts(me)}))
            }
            "saved.delete" => {
                let item = self.saved_json(&key);
                self.saved.remove(&key).ok_or("saved_not_found")?;
                self.tell_saved(me, "saved_deleted", item, None);
                Ok(json!({"counts": self.saved_counts(me)}))
            }
            // Moves all items since a time between to-dos and saved items.
            "saved.bulkUpdate" => {
                let since = number("timestamp")?.unwrap_or(0);
                let to_todo = match text("direction") {
                    "to_todo" => true,
                    "to_saved" => false,
                    _ => return Err("invalid_arguments"),
                };
                for ((user, ..), saved) in &mut self.saved {
                    let fits = saved.fits(if to_todo {
                        "saved_with_archived"
                    } else {
                        "todo"
                    });
                    if user == me && fits && saved.created >= since {
                        saved.is_todo = to_todo;
                        saved.is_archived = false;
                        saved.due = if to_todo { saved.created } else { 0 };
                    }
                }
                self.saved_changed(me)
            }
            "saved.bulkDelete" => {
                let filter = text("filter");
                self.saved
                    .retain(|(user, ..), saved| user != me || !saved.fits(filter));
                self.saved_changed(me)
            }
            "saved.clearCompleted" => {
                self.saved
                    .retain(|(user, ..), saved| user != me || saved.completed == 0);
                self.saved_changed(me)
            }
            "saved.markCompleted" => {
                let now = seconds();
                for ((user, ..), saved) in &mut self.saved {
                    // Slack's client asks for all of them with "none".
                    let fits = match text("filter") {
                        "todo_overdue_all" => saved.is_late(),
                        "todo_overdue" => saved.is_late() && saved.due <= now - 30 * 86_400,
                        "none" => true,
                        _ => return Err("invalid_arguments"),
                    };
                    if user == me && fits && saved.fits("todo") {
                        saved.completed = now;
                    }
                }
                self.saved_changed(me)
            }
            _ => Err("unknown_method"),
        }
    }

    fn saved_changed(&mut self, me: &str) -> Result<Value, &'static str> {
        let counts = self.saved_counts(me);
        let event = json!({"type": "saved_bulk_updated", "counts": counts});
        self.emit(Audience::User(me.into()), event);
        Ok(json!({"counts": counts}))
    }

    fn saved_list(&self, me: &str, params: &Params) -> Result<Value, &'static str> {
        let text = |name: &str| params.get(name).map_or("", String::as_str);
        let (filter, all) = (text("filter"), text("include_filtered_items") == "true");
        let mut found: Vec<(&Key, &Saved)> = self
            .mine(me)
            .filter(|(_, one)| one.fits(filter))
            .filter(|(_, one)| all || !filter.starts_with("todo") || self.is_shown(one))
            .collect();
        let latest_first = text("sort_direction") == "desc";
        found.sort_by_key(|(_, one)| {
            let turn = |at: i64| if latest_first { -at } else { at };
            let order = match (text("sort_by"), one.reminds()) {
                _ if one.completed > 0 => (3, -one.completed),
                _ if !filter.starts_with("todo") => (0, -one.created),
                ("date_created", _) => (0, turn(one.created)),
                (_, 0) => (1, -one.created),
                (_, due) => (0, turn(due)),
            };
            (order, Reverse(one.created))
        });
        let from: usize = text("cursor").parse().unwrap_or(0);
        let limit = text("limit").parse::<usize>().unwrap_or(15).clamp(1, 50);
        let more = found.len() > from + limit;
        let items = found.into_iter().skip(from).take(limit);
        let items: Vec<Value> = items.map(|(key, _)| self.saved_json(key)).collect();
        let next = if more {
            (from + limit).to_string()
        } else {
            String::new()
        };
        Ok(
            json!({"saved_items": items, "counts": self.saved_counts(me), "response_metadata": {"next_cursor": next}}),
        )
    }
}
