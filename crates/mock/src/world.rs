//! The workspace's data and the rules of Slack that change it. Everything is plain JSON in Slack's
//! own shape, on purpose: the client's types must not leak into the server that tests them.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{Value, json};

use crate::canvas::Canvas;

/// Who receives an event.
#[derive(Clone, Debug)]
pub enum Audience {
    Everyone,
    Channel(String),
    User(String),
}

#[derive(Clone, Debug)]
pub struct Broadcast {
    pub audience: Audience,
    pub event: Value,
}

#[derive(Default)]
pub struct Channel {
    /// Slack's channel object, without per-user fields.
    pub info: Value,
    pub members: BTreeSet<String>,
    /// How many people of the crowd are here too.
    pub crowd: usize,
    /// Every message and reply, by timestamp in microseconds.
    pub messages: BTreeMap<u64, Value>,
}

/// A file's bytes, or how to draw them when someone asks.
#[derive(Clone)]
pub enum Content {
    Bytes(Vec<u8>),
    Scene {
        seed: String,
        width: u32,
        height: u32,
    },
}

/// One user's view of a thread.
#[derive(Clone, Default)]
pub struct Subscription {
    pub last_read: u64,
}

#[derive(Default)]
pub struct World {
    pub team: Value,
    /// The user that a client signs in as by default.
    pub me: String,
    pub users: BTreeMap<String, Value>,
    pub crowd: crate::crowd::Crowd,
    pub channels: BTreeMap<String, Channel>,
    pub emoji: BTreeMap<String, String>,
    pub sections: Value,
    pub muted: Vec<String>,
    /// The settings that the user changed.
    /// Messages that are not sent, by their owner and id.
    pub drafts: BTreeMap<(String, String), serde_json::Value>,
    pub prefs: serde_json::Map<String, serde_json::Value>,
    /// The address for emails, as Slack sends it.
    pub email_token: Option<serde_json::Value>,
    /// How people say their names: in words, and the id of a recording.
    pub said: BTreeMap<String, (String, Option<String>)>,
    /// The settings for all notifications.
    pub notify: serde_json::Map<String, serde_json::Value>,
    /// The same for single channels.
    pub channel_notify: serde_json::Map<String, serde_json::Value>,
    pub active: BTreeSet<String>,
    /// `(user, channel)` to the last message read.
    pub reads: HashMap<(String, String), u64>,
    pub subscriptions: BTreeMap<(String, String, u64), Subscription>,
    /// The to-dos and the saved items of everybody.
    pub saved: BTreeMap<crate::saved::Key, crate::saved::Saved>,
    pub pages: crate::pages::Pages,
    pub apps: crate::apps::Apps,
    pub workflows: crate::workflows::Workflows,
    pub connect: crate::connect::Connect,
    pub admin: crate::channel_admin::Admin,
    /// The sections of the Files sidebar, the highest first.
    pub collections: Vec<Value>,
    pub files: HashMap<String, Content>,
    pub file_info: HashMap<String, Value>,
    pub canvases: BTreeMap<String, Canvas>,
    pub lists: BTreeMap<String, crate::lists::Records>,
    pub list_history: BTreeMap<String, crate::list_history::History>,
    pub uploads: HashMap<String, (String, String)>,
    /// Uploaded files that `file_created` did not name yet.
    pub making: std::collections::BTreeSet<String>,
    pub huddles: crate::huddles::Huddles,
    pub documents: crate::documents::Documents,
    pub next_file: u32,
    pub last_ts: u64,
    pub outbox: Vec<Broadcast>,
}

pub fn ts(micros: u64) -> String {
    format!("{}.{:06}", micros / 1_000_000, micros % 1_000_000)
}

pub fn micros(ts: &str) -> Option<u64> {
    let (secs, frac) = ts.split_once('.').unwrap_or((ts, "0"));
    Some(
        secs.parse::<u64>().ok()? * 1_000_000
            + format!("{frac:0<6}").get(..6)?.parse::<u64>().ok()?,
    )
}

pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_micros() as u64)
}

impl World {
    pub fn person(&self, id: &str) -> Option<Value> {
        let known = self.users.get(id).cloned();
        known.or_else(|| self.crowd.person(id))
    }

    /// A timestamp that no other message has.
    pub fn next_ts(&mut self) -> u64 {
        self.last_ts = now().max(self.last_ts + 1);
        self.last_ts
    }

    pub fn emit(&mut self, audience: Audience, event: Value) {
        self.outbox.push(Broadcast { audience, event });
    }

    pub fn is_dm(&self, channel: &str) -> bool {
        self.channels
            .get(channel)
            .is_some_and(|channel| channel.info["is_im"] == true || channel.info["is_mpim"] == true)
    }

    /// Adds a message and tells everyone who can see it.
    pub fn post(&mut self, channel: &str, mut message: Value) -> Result<Value, &'static str> {
        let at = self.next_ts();
        message["type"] = json!("message");
        message["ts"] = json!(ts(at));
        message["team"] = self.team["id"].clone();
        if message["thread_ts"].is_null()
            && let Some(room) = message.get_mut("room")
        {
            room["thread_root_ts"] = json!(ts(at));
            room["canvas_thread_ts"] = json!(ts(at));
        }
        self.insert(channel, message.clone())?;
        let mut event = message.clone();
        event["channel"] = json!(channel);
        event["event_ts"] = json!(ts(at));
        self.emit(Audience::Channel(channel.into()), event);
        if let Some(root) = message["thread_ts"].as_str().and_then(micros)
            && let Some(root) = self.channels[channel].messages.get(&root).cloned()
        {
            self.emit(
                Audience::Channel(channel.into()),
                json!({"type": "message", "subtype": "message_replied", "hidden": true, "channel": channel, "message": root, "ts": ts(at)}),
            );
        }
        Ok(message)
    }

    /// Stores a message and updates its thread, without an event. The seed uses this directly.
    pub fn insert(&mut self, channel: &str, mut message: Value) -> Result<(), &'static str> {
        let message_ts = message["ts"].as_str().map(str::to_owned);
        let author = message["user"].clone();
        for file in list_mut(&mut message, "files") {
            let Some(info) = file["id"]
                .as_str()
                .and_then(|id| self.file_info.get_mut(id))
            else {
                continue;
            };
            let at = message_ts.as_deref().and_then(micros).unwrap_or(0);
            info["created"] = json!(at / 1_000_000);
            info["user"] = author.clone();
            info["channels"] = json!([channel]);
        }
        for (index, attachment) in list_mut(&mut message, "attachments").enumerate() {
            attachment["id"] = json!(index + 1);
        }
        let at = message["ts"]
            .as_str()
            .and_then(micros)
            .ok_or("invalid_ts")?;
        self.last_ts = self.last_ts.max(at.min(now()));
        let author = message["user"].as_str().map(str::to_owned);
        let root_ts = message["thread_ts"].as_str().and_then(micros);
        let state = self.channels.get_mut(channel).ok_or("channel_not_found")?;
        if let Some(root_ts) = root_ts {
            let root = state.messages.get_mut(&root_ts).ok_or("thread_not_found")?;
            root["thread_ts"] = json!(ts(root_ts));
            root["reply_count"] = json!(root["reply_count"].as_u64().unwrap_or(0) + 1);
            root["latest_reply"] = json!(ts(at));
            let mut repliers = root["reply_users"].as_array().cloned().unwrap_or_default();
            if let Some(author) = &author
                && !repliers.contains(&json!(author))
            {
                repliers.push(json!(author));
            }
            root["reply_users_count"] = json!(repliers.len());
            root["reply_users"] = json!(repliers);
            let starter = root["user"].as_str().map(str::to_owned);
            for (user, read) in [(starter, 0), (author.clone(), at)] {
                let Some(user) = user else { continue };
                let subscription = self
                    .subscriptions
                    .entry((user, channel.into(), root_ts))
                    .or_default();
                subscription.last_read = subscription.last_read.max(read);
            }
        }
        state.messages.insert(at, message);
        if let Some(author) = author
            && root_ts.is_none()
        {
            self.reads.insert((author, channel.into()), at);
        }
        Ok(())
    }

    pub fn change(
        &mut self,
        channel: &str,
        at: u64,
        change: impl FnOnce(&mut Value) -> Result<(), &'static str>,
    ) -> Result<Value, &'static str> {
        let message = self
            .channels
            .get_mut(channel)
            .ok_or("channel_not_found")?
            .messages
            .get_mut(&at)
            .ok_or("message_not_found")?;
        change(message)?;
        Ok(message.clone())
    }

    pub fn edit(
        &mut self,
        channel: &str,
        at: u64,
        user: &str,
        text: &str,
        blocks: Option<Value>,
    ) -> Result<(), &'static str> {
        let message = self.change(channel, at, |message| {
            if message["user"] != user {
                return Err("cant_update_message");
            }
            message["text"] = json!(text);
            message["edited"] = json!({"user": user, "ts": ts(now())});
            match blocks {
                Some(blocks) => message["blocks"] = blocks,
                None => {
                    message
                        .as_object_mut()
                        .map(|message| message.remove("blocks"));
                }
            }
            Ok(())
        })?;
        self.emit(
            Audience::Channel(channel.into()),
            json!({"type": "message", "subtype": "message_changed", "hidden": true, "channel": channel, "message": message}),
        );
        Ok(())
    }

    /// Stops the replies to a message, or permits them again.
    pub fn lock(&mut self, channel: &str, at: u64, on: bool) -> Result<(), &'static str> {
        self.change(channel, at, |message| {
            message["is_locked"] = json!(on);
            Ok(())
        })?;
        self.emit(
            Audience::Channel(channel.into()),
            json!({"type": "message", "subtype": "message_locked", "hidden": true, "channel": channel, "thread_ts": ts(at), "is_locked": on, "locked_by_team_id": self.team["id"]}),
        );
        Ok(())
    }

    pub fn pin(
        &mut self,
        channel: &str,
        at: u64,
        user: &str,
        on: bool,
    ) -> Result<(), &'static str> {
        let message = self.change(channel, at, |message| {
            if message["pinned_to"].is_array() == on {
                return Err(if on { "already_pinned" } else { "no_pin" });
            }
            if on {
                message["pinned_to"] = json!([channel]);
                message["pinned_info"] =
                    json!({"channel": channel, "pinned_by": user, "pinned_ts": now() / 1_000_000});
            } else if let Some(message) = message.as_object_mut() {
                message.remove("pinned_to");
                message.remove("pinned_info");
            }
            Ok(())
        })?;
        let kind = if on { "pin_added" } else { "pin_removed" };
        self.emit(
            Audience::Channel(channel.into()),
            json!({"type": kind, "user": user, "channel_id": channel, "item": {"type": "message", "channel": channel, "message": message}}),
        );
        Ok(())
    }

    /// Takes a file out of a message. The file itself stays.
    pub fn remove_file(
        &mut self,
        channel: &str,
        at: u64,
        user: &str,
        id: &str,
    ) -> Result<(), &'static str> {
        let message = self.change(channel, at, |message| {
            if message["user"] != user {
                return Err("cant_update_message");
            }
            if let Some(files) = message["files"].as_array_mut() {
                files.retain(|file| file["id"] != id);
            }
            Ok(())
        })?;
        self.emit(
            Audience::Channel(channel.into()),
            json!({"type": "message", "subtype": "message_changed", "hidden": true, "channel": channel, "message": message}),
        );
        Ok(())
    }

    pub fn delete_attachment(
        &mut self,
        channel: &str,
        at: u64,
        user: &str,
        id: u64,
    ) -> Result<(), &'static str> {
        let message = self.change(channel, at, |message| {
            if message["user"] != user {
                return Err("cant_update_message");
            }
            if let Some(attachments) = message["attachments"].as_array_mut() {
                attachments.retain(|attachment| attachment["id"] != id);
            }
            Ok(())
        })?;
        self.emit(
            Audience::Channel(channel.into()),
            json!({"type": "message", "subtype": "message_changed", "hidden": true, "channel": channel, "message": message}),
        );
        Ok(())
    }

    pub fn delete(
        &mut self,
        channel: &str,
        at: u64,
        user: Option<&str>,
    ) -> Result<(), &'static str> {
        let state = self.channels.get_mut(channel).ok_or("channel_not_found")?;
        let message = state.messages.get(&at).ok_or("message_not_found")?;
        if message["is_ephemeral"] == true {
            return Err("message_not_found");
        }
        if user.is_some_and(|user| message["user"] != user) {
            return Err("cant_delete_message");
        }
        let removed = state.messages.remove(&at);
        self.emit(
            Audience::Channel(channel.into()),
            json!({"type": "message", "subtype": "message_deleted", "hidden": true, "channel": channel, "deleted_ts": ts(at), "previous_message": removed}),
        );
        Ok(())
    }

    pub fn react(
        &mut self,
        channel: &str,
        at: u64,
        user: &str,
        name: &str,
        add: bool,
    ) -> Result<(), &'static str> {
        self.change(channel, at, |message| {
            let mut reactions = message["reactions"].as_array().cloned().unwrap_or_default();
            let index = reactions
                .iter()
                .position(|reaction| reaction["name"] == name);
            let mut users: Vec<Value> = index
                .and_then(|index| reactions[index]["users"].as_array().cloned())
                .unwrap_or_default();
            let mine = users.iter().position(|known| known == user);
            match (mine, add) {
                (Some(_), true) => return Err("already_reacted"),
                (None, false) => return Err("no_reaction"),
                (None, true) => users.push(json!(user)),
                (Some(mine), false) => {
                    users.remove(mine);
                }
            }
            let reaction = json!({"name": name, "count": users.len(), "users": users});
            match index {
                Some(index) if users.is_empty() => {
                    reactions.remove(index);
                }
                Some(index) => reactions[index] = reaction,
                None => reactions.push(reaction),
            }
            message["reactions"] = json!(reactions);
            Ok(())
        })?;
        let kind = if add {
            "reaction_added"
        } else {
            "reaction_removed"
        };
        self.emit(
            Audience::Channel(channel.into()),
            json!({"type": kind, "user": user, "reaction": name, "item": {"type": "message", "channel": channel, "ts": ts(at)}, "event_ts": ts(now())}),
        );
        Ok(())
    }

    pub fn typing(&mut self, channel: &str, user: &str, thread: Option<&str>) {
        let mut event = json!({"type": "user_typing", "channel": channel, "user": user});
        if let Some(thread) = thread {
            event["thread_ts"] = json!(thread);
        }
        self.emit(Audience::Channel(channel.into()), event);
    }

    /// `(unread messages, mentions, newest message)` for a user.
    pub fn unread(&self, user: &str, channel: &str) -> (usize, usize, u64) {
        let Some(state) = self.channels.get(channel) else {
            return (0, 0, 0);
        };
        let read = self.last_read(user, channel);
        let direct = self.is_dm(channel);
        let mention = format!("<@{user}>");
        let mut unread = 0;
        let mut mentions = 0;
        let shows = |message: &Value| {
            message["thread_ts"].is_null()
                || message["thread_ts"] == message["ts"]
                || message["subtype"] == "thread_broadcast"
        };
        for (_, message) in state.messages.range(read + 1..) {
            if !shows(message) || message["user"] == user {
                continue;
            }
            unread += 1;
            let text = message["text"].as_str().unwrap_or_default();
            mentions += usize::from(
                direct
                    || text.contains(&mention)
                    || text.contains("<!channel>")
                    || text.contains("<!here>"),
            );
        }
        let newest = state
            .messages
            .iter()
            .rev()
            .find(|(_, message)| shows(message))
            .map_or(0, |(at, _)| *at);
        (unread, mentions, newest)
    }

    pub fn last_read(&self, user: &str, channel: &str) -> u64 {
        self.reads
            .get(&(user.into(), channel.into()))
            .copied()
            .unwrap_or(0)
    }

    pub fn mark(&mut self, user: &str, channel: &str, at: u64) {
        self.reads.insert((user.into(), channel.into()), at);
        let (unread, mentions, _) = self.unread(user, channel);
        let kind = if self
            .channels
            .get(channel)
            .is_some_and(|c| c.info["is_im"] == true)
        {
            "im_marked"
        } else {
            "channel_marked"
        };
        self.emit(
            Audience::User(user.into()),
            json!({"type": kind, "channel": channel, "ts": ts(at), "unread_count": unread, "unread_count_display": unread, "mention_count": mentions, "mention_count_display": mentions}),
        );
    }

    /// A message as one user sees it: thread roots carry the user's own read state.
    pub fn personal(&self, user: &str, channel: &str, message: &Value) -> Value {
        let mut message = message.clone();
        if let Some(at) = message["ts"].as_str().and_then(micros)
            && let Some(saved) = self.saved_message(user, channel, at)
        {
            message["saved"] = saved.json();
        }
        if message["reply_count"].as_u64().unwrap_or(0) > 0
            && let Some(root) = message["ts"].as_str().and_then(micros)
        {
            let key = (user.to_owned(), channel.to_owned(), root);
            let subscription = self.subscriptions.get(&key);
            message["subscribed"] = json!(subscription.is_some());
            if let Some(subscription) = subscription {
                message["last_read"] = json!(ts(subscription.last_read));
            }
        }
        message
    }

    /// The channel object for one user.
    pub fn channel_info(&self, user: &str, id: &str) -> Option<Value> {
        let channel = self.channels.get(id)?;
        let mut info = channel.info.clone();
        let (unread, mentions, newest) = self.unread(user, id);
        info["is_member"] = json!(channel.members.contains(user));
        info["num_members"] = json!(channel.members.len() + channel.crowd);
        info["last_read"] = json!(ts(self.last_read(user, id)));
        info["latest"] = json!(ts(newest));
        info["unread_count_display"] = json!(unread);
        info["mention_count"] = json!(mentions);
        if info["is_im"] == true {
            let other = channel.members.iter().find(|member| *member != user);
            info["user"] = json!(other.map_or(user, String::as_str));
            info["is_open"] = json!(true);
        }
        if info["is_mpim"] == true {
            info["members"] = json!(channel.members);
        }
        Some(info)
    }

    pub fn direct_message(&mut self, people: &BTreeSet<String>) -> Result<String, &'static str> {
        if people.iter().any(|user| self.person(user).is_none()) {
            return Err("user_not_found");
        }
        let existing = self
            .channels
            .iter()
            .find(|(_, channel)| {
                channel.members == *people
                    && (channel.info["is_im"] == true || channel.info["is_mpim"] == true)
            })
            .map(|(id, _)| id.clone());
        if let Some(id) = existing {
            return Ok(id);
        }
        let group = people.len() > 2;
        let id = format!(
            "{}NEW{:05}",
            if group { "G" } else { "D" },
            self.channels.len()
        );
        let handles: Vec<_> = people
            .iter()
            .filter_map(|user| Some(self.person(user)?["name"].as_str()?.to_owned()))
            .collect();
        let info = if group {
            json!({"id": id, "name": format!("mpdm-{}-1", handles.join("--")), "is_mpim": true, "is_private": true, "created": now() / 1_000_000})
        } else {
            json!({"id": id, "is_im": true, "created": now() / 1_000_000})
        };
        self.channels.insert(
            id.clone(),
            Channel {
                info,
                members: people.clone(),
                ..Channel::default()
            },
        );
        Ok(id)
    }

    pub fn join(&mut self, user: &str, channel: &str) -> Result<(), &'static str> {
        let state = self.channels.get_mut(channel).ok_or("channel_not_found")?;
        if state.info["is_private"] == true {
            return Err("method_not_supported_for_channel_type");
        }
        if state.members.insert(user.into()) {
            self.emit(
                Audience::Channel(channel.into()),
                json!({"type": "member_joined_channel", "channel": channel, "user": user}),
            );
            self.post(
                channel,
                json!({"subtype": "channel_join", "user": user, "text": format!("<@{user}> has joined the channel")}),
            )?;
        }
        Ok(())
    }

    pub fn mute(&mut self, user: &str, channel: &str, on: bool) {
        self.muted.retain(|muted| muted != channel);
        if on {
            self.muted.push(channel.into());
        }
        let muted = self.muted.join(",");
        self.emit(
            Audience::User(user.into()),
            json!({"type": "pref_change", "name": "muted_channels", "value": muted}),
        );
    }

    /// What Slack keeps in `all_notifications_prefs`.
    pub fn notifications(&self) -> String {
        let mut channels = self.channel_notify.clone();
        for id in &self.muted {
            channels.entry(id.as_str()).or_insert_with(|| json!({}))["muted"] = json!(true);
        }
        json!({"channels": channels, "global": self.notify}).to_string()
    }

    /// Takes channels out of sidebar sections and puts them into others.
    pub fn move_channels(
        &mut self,
        user: &str,
        remove: &Value,
        insert: &Value,
    ) -> Result<(), &'static str> {
        for (change, add) in [(remove, false), (insert, true)] {
            for change in change.as_array().into_iter().flatten() {
                let section = self
                    .sections
                    .as_array_mut()
                    .into_iter()
                    .flatten()
                    .find(|section| section["channel_section_id"] == change["channel_section_id"])
                    .ok_or("channel_section_not_found")?;
                let page = &mut section["channel_ids_page"]["channel_ids"];
                let moved = change["channel_ids"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default();
                let mut channels = page.as_array().cloned().unwrap_or_default();
                channels.retain(|channel| !moved.contains(channel));
                if add {
                    channels.extend(moved);
                }
                *page = json!(channels);
            }
        }
        self.emit(
            Audience::User(user.into()),
            json!({"type": "channel_sections_channels_upserted"}),
        );
        Ok(())
    }

    pub fn update_user(&mut self, user: &str, change: impl FnOnce(&mut Value)) {
        if let Some(info) = self.users.get_mut(user) {
            change(info);
            info["updated"] = json!(now() / 1_000_000);
            let event = json!({"type": "user_change", "user": info.clone()});
            self.emit(Audience::Everyone, event);
        }
    }

    pub fn set_presence(&mut self, user: &str, active: bool) {
        let changed = if active {
            self.active.insert(user.into())
        } else {
            self.active.remove(user)
        };
        if changed {
            let presence = if active { "active" } else { "away" };
            self.emit(
                Audience::Everyone,
                json!({"type": "presence_change", "user": user, "presence": presence}),
            );
            self.emit(
                Audience::User(user.into()),
                json!({"type": "manual_presence_change", "presence": presence}),
            );
        }
    }

    /// Adds a canvas, which is also a file. With a channel it becomes that channel's canvas.
    pub fn add_canvas(&mut self, user: &str, channel: Option<&str>, mut canvas: Canvas) -> String {
        self.next_file += 1;
        let id = format!("F{:08}CANVAS", self.next_file);
        canvas.channel = channel.map(str::to_owned);
        let url = format!(
            "{}/files/{id}/canvas",
            self.team["url"].as_str().unwrap_or_default()
        );
        let at = now() / 1_000_000;
        self.file_info.insert(
            id.clone(),
            json!({
                "id": id, "name": canvas.title, "title": canvas.title, "mimetype": "application/vnd.slack-docs",
                "filetype": "quip", "pretty_type": "Canvas", "mode": "quip", "user": user, "size": 0,
                "created": at, "updated": at, "timestamp": at, "editable": true, "access": "owner",
                "url_private": url, "url_private_download": url, "permalink": url, "is_channel_space": channel.is_some(),
            }),
        );
        if let Some(channel) = channel
            && let Some(state) = self.channels.get_mut(channel)
        {
            state.info["properties"]["canvas"] =
                json!({"file_id": id, "is_empty": canvas.is_empty(), "quip_thread_id": id});
            state.info["properties"]["tabs"] =
                json!([{"id": "canvas", "type": "canvas", "label": "", "data": {"file_id": id}}]);
        }
        self.canvases.insert(id.clone(), canvas);
        self.add_comments(&id, user);
        self.keep_version(&id, user, now());
        id
    }

    pub fn edit_canvas(&mut self, id: &str, change: &Value) -> Result<(), &'static str> {
        let canvas = self.canvases.get_mut(id).ok_or("canvas_not_found")?;
        canvas.change(change)?;
        if let Some(info) = self.file_info.get_mut(id) {
            info["title"] = json!(canvas.title);
            info["name"] = json!(canvas.title);
            info["updated"] = json!(now() / 1_000_000);
        }
        self.file_changed(id);
        Ok(())
    }

    pub fn file_changed(&mut self, id: &str) {
        self.emit(
            Audience::Everyone,
            json!({"type": "file_change", "file_id": id, "file": {"id": id}, "event_ts": ts(now())}),
        );
    }

    /// The ID of a new file.
    pub fn next_file(&mut self) -> String {
        self.next_file += 1;
        format!("F{:08}", self.next_file)
    }

    /// Registers a file and returns Slack's file object.
    pub fn add_file(&mut self, name: &str, mimetype: &str, content: Content, base: &str) -> Value {
        let id = self.next_file();
        self.add_file_as(&id, name, mimetype, content, base)
    }

    pub fn add_file_as(
        &mut self,
        id: &str,
        name: &str,
        mimetype: &str,
        content: Content,
        base: &str,
    ) -> Value {
        let url = format!("{base}/files/{id}/{name}");
        let extension = name.rsplit_once('.').map_or("", |(_, extension)| extension);
        let mut info = json!({
            "id": id, "name": name, "title": name, "mimetype": mimetype, "filetype": extension,
            "pretty_type": extension.to_uppercase(), "mode": "hosted",
            "url_private": url, "url_private_download": url, "permalink": url,
        });
        match &content {
            Content::Bytes(bytes) => info["size"] = json!(bytes.len()),
            Content::Scene { width, height, .. } => {
                info["size"] = json!(width * height * 4);
                info["original_w"] = json!(width);
                info["original_h"] = json!(height);
                info["thumb_tiny"] = json!("AwAwADA=");
                for side in [64, 80, 360, 480, 720, 960, 1024] {
                    let name = format!("thumb_{side}");
                    if side > 80 && side >= *(width.max(height)) && side > 360 {
                        break;
                    }
                    let scale = (f64::from(side) / f64::from(*width.max(height))).min(1.0);
                    info[format!("{name}_w")] = json!((f64::from(*width) * scale).round());
                    info[format!("{name}_h")] = json!((f64::from(*height) * scale).round());
                    info[name] = json!(url);
                }
            }
        }
        self.files.insert(id.to_owned(), content);
        self.file_info.insert(id.to_owned(), info.clone());
        info
    }
}

fn list_mut<'a>(value: &'a mut Value, key: &str) -> impl Iterator<Item = &'a mut Value> {
    value
        .get_mut(key)
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
}
