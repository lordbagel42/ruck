//! The sections that a person sorts files into. Slack calls them collections.

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::world::{World, now};

type Params = HashMap<String, String>;

/// The section "Starred", which everybody has.
const STARRED: &str = "Fs00";

fn collection(id: &str, kind: &str, name: &str, emoji: &str, position: u64) -> Value {
    json!({"id": id, "type": kind, "name": name, "emoji": emoji, "position": position.to_string(),
        "sort": "date_added", "is_collapsed": false, "files": []})
}

fn position(value: &Value) -> u64 {
    let text = value["position"].as_str().unwrap_or_default();
    text.parse().unwrap_or(0)
}

impl World {
    pub fn seed_collections(&mut self) {
        self.collections = vec![
            collection(STARRED, "starred", "Starred", "", 5_000_000_000),
            collection("Fs0DEMO", "custom", "Demo night", "sparkles", 4_000_000_000),
        ];
        for (section, title) in [
            (0, "Release checklist"),
            (0, "badge-v2.pdf"),
            (1, "Demo night"),
            (1, "Demo night to-dos"),
        ] {
            let mut files = self.file_info.values();
            if let Some(file) = files.find(|file| file["title"] == title) {
                let id = file["id"].as_str().unwrap_or_default().to_owned();
                self.put(section, &id);
            }
        }
    }

    /// Puts a file on top of a section. A file is in one section at most.
    fn put(&mut self, section: usize, file: &str) {
        self.drop_file(None, file);
        let Some(files) = self.collections[section]["files"].as_array_mut() else {
            return;
        };
        let top = files.first().map_or(1_000_000_000, position);
        let added = now() / 1_000_000;
        let entry = json!({"id": file, "position": (top + 1000).to_string(), "date_added": added});
        files.insert(0, entry);
    }

    fn drop_file(&mut self, section: Option<&str>, file: &str) {
        for collection in &mut self.collections {
            if section.is_none_or(|id| collection["id"] == id)
                && let Some(files) = collection["files"].as_array_mut()
            {
                files.retain(|entry| entry["id"] != file);
            }
        }
    }

    pub fn collection_call(
        &mut self,
        method: &str,
        params: &Params,
    ) -> Result<Value, &'static str> {
        let need = |key: &str| {
            let value = params.get(key).filter(|value| !value.is_empty());
            value.cloned().ok_or("invalid_arguments")
        };
        let find = |world: &Self, id: &str| {
            let mut all = world.collections.iter();
            let found = all.position(|collection| collection["id"] == id);
            found.ok_or("collection_not_found")
        };
        match method {
            "files.favorites.add" => {
                let (id, file) = (need("collection_id")?, need("file_id")?);
                let at = find(self, &id)?;
                if !self.file_info.contains_key(&file) {
                    return Err("file_not_found");
                }
                self.put(at, &file);
                Ok(json!({}))
            }
            "files.favorites.remove" => {
                let (id, file) = (need("collection_id")?, need("file_id")?);
                find(self, &id)?;
                self.drop_file(Some(&id), &file);
                Ok(json!({}))
            }
            "files.collections.list" => Ok(json!({"collections": self.collections})),
            "files.collections.create" => {
                let lowest = self.collections.iter().map(position).min().unwrap_or(0);
                let id = format!("Fs{:06}", now() % 1_000_000);
                let emoji = params.get("emoji").map_or("", String::as_str);
                let made = collection(&id, "custom", &need("name")?, emoji, lowest - 1_000_000);
                self.collections.push(made.clone());
                Ok(json!({"collections": [made]}))
            }
            "files.collections.update" => {
                let at = find(self, &need("collection")?)?;
                let collection = &mut self.collections[at];
                for key in ["name", "emoji", "sort"] {
                    if let Some(value) = params.get(key) {
                        collection[key] = json!(value);
                    }
                }
                if let Some(value) = params.get("is_collapsed") {
                    collection["is_collapsed"] = json!(matches!(value.as_str(), "true" | "1"));
                }
                Ok(json!({"collection": collection}))
            }
            "files.collections.bulkUpdate" => {
                let updates: Vec<Value> =
                    serde_json::from_str(&need("updates")?).map_err(|_| "invalid_arguments")?;
                for update in updates {
                    let at = find(self, update["collection_id"].as_str().unwrap_or_default())?;
                    self.collections[at]["is_collapsed"] = update["is_collapsed"].clone();
                }
                Ok(json!({}))
            }
            "files.collections.delete" => {
                let id = need("collection")?;
                if id == STARRED {
                    return Err("cannot_delete_starred");
                }
                let at = find(self, &id)?;
                self.collections.remove(at);
                Ok(json!({}))
            }
            // The left one is below and the right one is above.
            "files.collections.reorder" => {
                let at = find(self, &need("target_collection")?)?;
                let place = |key: &str| {
                    let id = params.get(key).filter(|id| !id.is_empty())?;
                    find(self, id)
                        .ok()
                        .map(|at| position(&self.collections[at]))
                };
                let low = place("left_collection").unwrap_or(1_000_000_000);
                let high = place("right_collection").unwrap_or(9_000_000_000);
                self.collections[at]["position"] = json!(low.midpoint(high).to_string());
                let moved = self.collections[at].clone();
                self.collections
                    .sort_by_key(|collection| std::cmp::Reverse(position(collection)));
                Ok(json!({"collection": moved}))
            }
            _ => Err("unknown_method"),
        }
    }
}
