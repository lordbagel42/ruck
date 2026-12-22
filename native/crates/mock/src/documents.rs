//! What Slack keeps around a canvas or list: comments on sections, old versions, templates, and
//! who may open it.

use std::collections::{BTreeMap, HashMap};

use serde_json::{Value, json};

use crate::canvas::Canvas;
use crate::world::{Channel, World, micros, now, ts};

/// Changes of one person within this time make one version, in microseconds.
const SITTING: u64 = 5 * 60 * 1_000_000;

#[derive(Default)]
pub struct Documents {
    /// Versions of each canvas, the oldest first.
    versions: BTreeMap<String, Vec<Version>>,
    /// Canvases and lists that people can start from, with the kind of Slack's answer.
    pub templates: Vec<(String, &'static str)>,
}

impl Documents {
    /// Drops the versions of a canvas, before older ones go in.
    pub fn forget(&mut self, id: &str) {
        self.versions.remove(id);
    }
}

struct Version {
    id: String,
    at: u64,
    author: String,
    canvas: Canvas,
}

/// The channel that holds the comments on a file.
pub fn comments(file: &str) -> String {
    format!("C{}", &file[1..])
}

pub fn takes(method: &str) -> bool {
    method.starts_with("quip.")
        || matches!(
            method,
            "canvases.getTemplates"
                | "canvases.access.set"
                | "canvases.access.delete"
                | "slackLists.access.set"
                | "slackLists.access.delete"
                | "files.share"
                | "files.getShares"
        )
}

fn list(text: &str) -> Vec<String> {
    let json: Option<Vec<String>> = serde_json::from_str(text).ok();
    let split = || {
        let parts = text.split(',').filter(|part| !part.is_empty());
        parts.map(str::to_owned).collect()
    };
    json.unwrap_or_else(split)
}

impl World {
    /// Makes the channel for the comments on a canvas.
    pub fn add_comments(&mut self, file: &str, user: &str) {
        let id = comments(file);
        let info = json!({"id": id, "name": "", "is_channel": true, "is_private": true, "is_list": true,
            "is_file": true, "created": now() / 1_000_000, "creator": user});
        self.channels.insert(
            id,
            Channel {
                info,
                members: self.users.keys().cloned().collect(),
                ..Channel::default()
            },
        );
    }

    /// The thread of a section. Slack starts it when somebody opens it.
    pub fn section_thread(
        &mut self,
        channel: &str,
        section: &str,
        words: &str,
        at: u64,
    ) -> Result<u64, &'static str> {
        let plain = |id: &str| {
            id.trim_start_matches("temp:")
                .trim_start_matches("t:")
                .to_owned()
        };
        let section = plain(section);
        let place = self.channels.get(channel).ok_or("channel_not_found")?;
        let known = place.messages.iter().find(|(_, message)| {
            let id = message["document_comment"]["thread_id"].as_str();
            id.is_some_and(|id| plain(id) == section)
        });
        if let Some((at, _)) = known {
            return Ok(*at);
        }
        let root = json!({"type": "message", "subtype": "document_comment_root", "ts": ts(at), "user": "USLACKBOT",
            "text": words,
            "document_comment": {"thread_id": format!("temp:{section}"), "is_archived": false, "authors": [],
                "most_recent_editor": "", "last_seen": 0}});
        self.insert(channel, root)?;
        Ok(at)
    }

    /// Keeps what a canvas is now as a version.
    pub fn keep_version(&mut self, id: &str, author: &str, at: u64) {
        let Some(canvas) = self.canvases.get(id).cloned() else {
            return;
        };
        let versions = self.documents.versions.entry(id.to_owned()).or_default();
        if let Some(last) = versions.last_mut()
            && last.author == author
            && at < last.at + SITTING
        {
            (last.at, last.canvas) = (at, canvas);
            return;
        }
        versions.push(Version {
            id: format!("V{}{:04}", &id[1..], versions.len() + 1),
            at,
            author: author.to_owned(),
            canvas,
        });
    }

    pub fn set_access(&mut self, id: &str, params: &HashMap<String, String>, level: Option<&str>) {
        let text = |key: &str| params.get(key).map_or("", String::as_str);
        let (users, channels) = (list(text("user_ids")), list(text("channel_ids")));
        let Some(info) = self.file_info.get_mut(id) else {
            return;
        };
        let mut people = info["dm_mpdm_users_with_file_access"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        people.retain(|entry| !users.iter().any(|user| entry["user_id"] == user.as_str()));
        if let Some(level) = level {
            people.extend(
                users
                    .iter()
                    .map(|user| json!({"user_id": user, "access": level})),
            );
        }
        info["dm_mpdm_users_with_file_access"] = people.into();
        for channel in channels {
            info["shares"]["private"][&channel] = match level {
                Some(level) => json!([{"access": level}]),
                None => Value::Null,
            };
        }
        self.file_changed(id);
    }

    pub fn document_call(
        &mut self,
        me: &str,
        method: &str,
        params: &HashMap<String, String>,
    ) -> Result<Value, &'static str> {
        let text = |key: &str| params.get(key).map_or("", String::as_str);
        let known = |world: &Self, key: &str| {
            let id = text(key).to_owned();
            world
                .file_info
                .contains_key(&id)
                .then_some(id)
                .ok_or("file_not_found")
        };
        match method {
            "quip.thread.archive" | "quip.thread.unarchive" => {
                let at = micros(text("thread_ts")).ok_or("invalid_arguments")?;
                let message = self.change(text("channel"), at, |message| {
                    message["document_comment"]["is_archived"] =
                        (method == "quip.thread.archive").into();
                    Ok(())
                })?;
                Ok(json!({"message": message}))
            }
            "quip.history.getVersions" => {
                let id = known(self, "file_id")?;
                let versions = self.documents.versions.get(&id).into_iter().flatten().rev();
                let versions: Vec<Value> = versions
                    .enumerate()
                    .map(|(number, version)| {
                        json!({"version_id": version.id, "sequence": number,
                            "created_ms": version.at / 1000, "author": version.author})
                    })
                    .collect();
                Ok(json!({"versions": versions}))
            }
            "quip.history.restoreVersion" => {
                let id = known(self, "file_id")?;
                let versions = self.documents.versions.get(&id).into_iter().flatten();
                let mut versions = versions.filter(|version| version.id == text("version_id"));
                let old = versions.next().ok_or("version_not_found")?.canvas.clone();
                self.file_info.get_mut(&id).ok_or("file_not_found")?["title"] = json!(old.title);
                self.canvases.insert(id.clone(), old);
                let at = now();
                self.keep_version(&id, me, at);
                self.file_changed(&id);
                Ok(json!({"created_version_id": format!("V{at}")}))
            }
            "canvases.getTemplates" => {
                let of = |kind: &str| -> Vec<&Value> {
                    let templates = self.documents.templates.iter();
                    let templates = templates.filter(|(_, known)| *known == kind);
                    let files = templates.filter_map(|(id, _)| self.file_info.get(id));
                    files.collect()
                };
                let (canned, own, shared, org) = (
                    of("canned_templates"),
                    of("created_by_user"),
                    of("shared_with_user"),
                    of("created_by_org"),
                );
                Ok(json!({
                    "total_number_of_canned_templates": canned.len(), "canned_templates": canned,
                    "total_number_of_created_by_user": own.len(), "created_by_user": own,
                    "total_number_of_shared_with_user": shared.len(), "shared_with_user": shared,
                    "total_number_of_created_by_org": org.len(), "created_by_org": org,
                }))
            }
            "quip.cloneCanvas" => {
                let id = known(self, "file_id")?;
                let mut canvas = self.canvases.get(&id).ok_or("canvas_not_found")?.clone();
                let title = match text("title") {
                    "" if text("keep_original_title") == "true" => canvas.title.clone(),
                    "" => format!("[Copy] {}", canvas.title),
                    title => title.to_owned(),
                };
                canvas.rename(&title);
                let target = text("target_file_id");
                let id = if target.is_empty() {
                    self.add_canvas(me, None, canvas)
                } else {
                    canvas.channel = self
                        .canvases
                        .get(target)
                        .and_then(|old| old.channel.clone());
                    self.canvases.insert(target.to_owned(), canvas);
                    self.file_info.get_mut(target).ok_or("file_not_found")?["title"] = json!(title);
                    self.file_changed(target);
                    target.to_owned()
                };
                Ok(json!({"file": self.file_info[&id]}))
            }
            "canvases.access.set" | "slackLists.access.set" => {
                let id = known(
                    self,
                    if method.starts_with('c') {
                        "canvas_id"
                    } else {
                        "list_id"
                    },
                )?;
                let level = text("access_level");
                if !matches!(level, "read" | "write" | "owner") {
                    return Err("invalid_arguments");
                }
                self.set_access(&id, params, Some(level));
                Ok(json!({}))
            }
            "canvases.access.delete" | "slackLists.access.delete" => {
                let id = known(
                    self,
                    if method.starts_with('c') {
                        "canvas_id"
                    } else {
                        "list_id"
                    },
                )?;
                self.set_access(&id, params, None);
                Ok(json!({}))
            }
            "files.getShares" => {
                let id = known(self, "file_id")?;
                let shares: Vec<Value> = self
                    .channels
                    .iter()
                    .filter(|(_, channel)| channel.info["is_list"] != true)
                    .filter(|(_, channel)| {
                        channel.messages.values().any(|message| {
                            let files = message["files"].as_array().into_iter().flatten();
                            files.into_iter().any(|file| file["id"] == id.as_str())
                        })
                    })
                    .map(|(channel, _)| json!({"channel_id": channel}))
                    .collect();
                Ok(
                    json!({"conversation_shares": shares, "tab_shares": [], "file_channel_shares": []}),
                )
            }
            "files.share" => {
                let ids = list(text("files"));
                // A guess at what Slack does. It shows a client that does not wait.
                if ids.iter().any(|id| self.making.contains(id)) {
                    return Err("file_not_found");
                }
                let files: Vec<Value> = ids
                    .iter()
                    .filter_map(|id| self.file_info.get(id).cloned())
                    .collect();
                if files.is_empty() {
                    return Err("file_not_found");
                }
                let grants: Value = serde_json::from_str(text("permissions")).unwrap_or_default();
                for grant in grants.as_array().into_iter().flatten() {
                    let (Some(id), Some(level)) =
                        (grant["file_id"].as_str(), grant["grant"].as_str())
                    else {
                        continue;
                    };
                    let place =
                        HashMap::from([("channel_ids".to_owned(), text("channel").to_owned())]);
                    self.set_access(id, &place, Some(level));
                }
                let blocks: Value = serde_json::from_str(text("blocks")).unwrap_or_default();
                let attached: Value = serde_json::from_str(text("attachments")).unwrap_or_default();
                for channel in list(text("channel")) {
                    let mut message =
                        json!({"user": me, "text": "", "files": files, "upload": true});
                    if blocks.is_array() {
                        message["blocks"] = blocks.clone();
                    }
                    if attached[0].is_object() {
                        message["attachments"] = attached.clone();
                    }
                    for name in ["thread_ts", "client_msg_id"] {
                        if let Some(value) = params.get(name) {
                            message[name] = json!(value);
                        }
                    }
                    if text("broadcast") == "true" {
                        message["subtype"] = "thread_broadcast".into();
                    }
                    self.post(&channel, message)?;
                }
                Ok(json!({}))
            }
            _ => Err("unknown_method"),
        }
    }
}
