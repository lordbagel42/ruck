//! The Activity page: what happened to the user, filtered and by pages, and the views that the
//! user made of it.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::pages::Params;
use crate::world::{Audience, Broadcast, World, micros, now, ts};

/// The views that Slack makes for everybody: ID, kind, name and what they hold.
const VIEWS: [(&str, &str, &str, &[&str]); 4] = [
    ("Av0ALL", "all", "All", &[]),
    ("Av0DMS", "dms", "DMs", &["dm", "mpdm", "bot_dm_bundle"]),
    (
        "Av0MENTIONS",
        "mentions",
        "Mentions",
        &[
            "at_user",
            "at_user_group",
            "at_channel",
            "at_everyone",
            "keyword",
            "list_record_assigned",
            "list_user_mentioned",
            "list_todo_notification",
        ],
    ),
    (
        "Av0THREADS",
        "threads",
        "Threads",
        &["thread_v2", "thread_reply"],
    ),
];

pub struct Activity {
    /// Items that the user has read, or marked as unread again, by key.
    pub read: BTreeSet<String>,
    unread: BTreeSet<String>,
    /// What "Clear" took off the page.
    cleared: BTreeSet<String>,
    views: Vec<Value>,
    prefs: Value,
    made: u32,
    /// What the last "Clear all" took away, for its undo.
    last: Vec<String>,
}

impl Default for Activity {
    fn default() -> Self {
        let views = VIEWS
            .iter()
            .enumerate()
            .map(|(at, view)| default_view(view, at));
        Self {
            read: BTreeSet::new(),
            unread: BTreeSet::new(),
            cleared: BTreeSet::new(),
            views: views.collect(),
            prefs: json!({"sort": "newest", "density": "compact"}),
            made: 0,
            last: Vec::new(),
        }
    }
}

fn default_view((id, kind, name, types): &(&str, &str, &str, &[&str]), at: usize) -> Value {
    json!({"id": id, "name": name, "view_type": kind, "position": at.to_string(), "density": "compact", "sort": "newest",
        "filters": if types.is_empty() { json!({}) } else { json!({"entry_types": types}) }})
}

/// The words of a list that the client sends as JSON or with commas between.
fn words(value: &str) -> Vec<String> {
    let list = serde_json::from_str::<Vec<String>>(value).ok();
    list.unwrap_or_else(|| {
        let parts = value.split(',').filter(|part| !part.is_empty());
        parts.map(str::to_owned).collect()
    })
}

impl World {
    pub fn activity_call(
        &mut self,
        me: &str,
        method: &str,
        params: &Params,
    ) -> Result<Value, &'static str> {
        let text = |key: &str| params.get(key).map_or("", String::as_str);
        let json_of = |key: &str| serde_json::from_str::<Value>(text(key)).unwrap_or_default();
        match method {
            "activity.feed" => Ok(self.feed(me, params)),
            "activity.feed.sync" => Ok(json!({"items": [], "removed_items": [], "new_items": []})),
            "activity.markRead"
            | "activity.markUnread"
            | "activity.archive"
            | "activity.unarchive" => {
                let mut keys: Vec<String> = Vec::new();
                for entry in json_of("entries").as_array().into_iter().flatten() {
                    keys.extend(entry["key"].as_str().map(str::to_owned));
                }
                if keys.is_empty() {
                    if text("key").is_empty() || text("type").is_empty() {
                        return Err("invalid_arguments");
                    }
                    keys.push(text("key").to_owned());
                }
                let marks = &mut self.pages.activity;
                for key in &keys {
                    match method {
                        "activity.markRead" => {
                            marks.unread.remove(key);
                            marks.read.insert(key.clone());
                        }
                        "activity.markUnread" => {
                            marks.read.remove(key);
                            marks.unread.insert(key.clone());
                        }
                        "activity.archive" => {
                            marks.cleared.insert(key.clone());
                        }
                        _ => {
                            marks.cleared.remove(key);
                        }
                    }
                }
                Ok(json!({}))
            }
            "activity.markAllRead" | "activity.mark" => {
                let keys = self.keys_of(me, params);
                let marks = &mut self.pages.activity;
                for key in keys {
                    marks.unread.remove(&key);
                    marks.read.insert(key);
                }
                Ok(json!({}))
            }
            "activity.clearAll" | "activity.clearBefore" => {
                if !text("undo_key").is_empty() {
                    let marks = &mut self.pages.activity;
                    for key in std::mem::take(&mut marks.last) {
                        marks.cleared.remove(&key);
                    }
                    return Ok(json!({}));
                }
                let keys = self.keys_of(me, params);
                let marks = &mut self.pages.activity;
                marks.cleared.extend(keys.iter().cloned());
                marks.last = keys;
                Ok(json!({"undo_key": "undo"}))
            }
            "activity.prefs.update" => {
                let marks = &mut self.pages.activity;
                for key in ["sort", "density"] {
                    if let Some(value) = params.get(key) {
                        marks.prefs[key] = json!(value);
                        for view in &mut marks.views {
                            view[key] = json!(value);
                        }
                    }
                }
                Ok(json!({"prefs": marks.prefs}))
            }
            "activity.views" => {
                let marks = &self.pages.activity;
                Ok(json!({"views": marks.views, "prefs": marks.prefs}))
            }
            "activity.views.create" => {
                let name = text("name").trim().to_owned();
                self.name_view(&name, "")?;
                let marks = &mut self.pages.activity;
                marks.made += 1;
                let id = format!("Av{:08}", marks.made);
                let mut view = json!({"id": id, "name": name, "view_type": "custom", "position": marks.views.len().to_string(),
                    "sort": text("sort"), "density": text("density"), "filters": json_of("filters")});
                if !text("emoji").is_empty() {
                    view["emoji"] = json!(text("emoji"));
                }
                marks.views.push(view.clone());
                Ok(json!({"view": view}))
            }
            "activity.views.update" => {
                let id = text("view_id");
                if params.contains_key("name") {
                    self.name_view(text("name").trim(), id)?;
                }
                let marks = &mut self.pages.activity;
                let place = marks.views.iter().position(|view| view["id"] == id);
                let place = place.ok_or("view_not_found")?;
                let view = &mut marks.views[place];
                for key in ["name", "emoji", "sort", "density"] {
                    if let Some(value) = params.get(key) {
                        view[key] = json!(value.trim());
                    }
                }
                for (key, value) in json_of("filters").as_object().into_iter().flatten() {
                    view["filters"][key] = value.clone();
                }
                let view = view.clone();
                if let Some(next) = params.get("next_view_id") {
                    marks.views.remove(place);
                    let to = marks.views.iter().position(|view| view["id"] == *next);
                    let to = to.unwrap_or(marks.views.len());
                    marks.views.insert(to, view.clone());
                }
                Ok(json!({"view": view}))
            }
            "activity.views.delete" => {
                let id = text("view_id");
                let views = &mut self.pages.activity.views;
                let place = views.iter().position(|view| view["id"] == id);
                let place = place.ok_or("view_not_found")?;
                if views[place]["view_type"] != "custom" {
                    return Err("cannot_delete_default_view");
                }
                views.remove(place);
                Ok(json!({}))
            }
            "activity.views.hide" | "activity.views.unhide" => {
                let kind = text("view_type");
                let known = VIEWS
                    .iter()
                    .position(|view| view.1 == kind && kind != "all");
                let known = known.ok_or("invalid_arguments")?;
                let views = &mut self.pages.activity.views;
                views.retain(|view| view["view_type"] != kind);
                if method.ends_with("unhide") {
                    let to = known.min(views.len());
                    views.insert(to, default_view(&VIEWS[known], known));
                }
                Ok(json!({}))
            }
            _ => Err("unknown_method"),
        }
    }

    fn name_view(&self, name: &str, own: &str) -> Result<(), &'static str> {
        if name.is_empty() {
            return Err("name_required");
        }
        if name.chars().count() > 80 {
            return Err("name_too_long");
        }
        let same = |other: &str| other.eq_ignore_ascii_case(name);
        if VIEWS.iter().any(|view| same(view.2)) {
            return Err("cannot_use_default_view_name");
        }
        let views = &self.pages.activity.views;
        let taken = |view: &&Value| view["id"] != own && view["name"].as_str().is_some_and(same);
        match views.iter().find(taken) {
            Some(_) => Err("duplicate_name"),
            None => Ok(()),
        }
    }

    /// The items that the parameters of a "do it to all" fit.
    fn keys_of(&self, me: &str, params: &Params) -> Vec<String> {
        let mut all = Params::new();
        if let Some(types) = params.get("types") {
            all.insert("types".into(), types.clone());
        }
        let filters = params.get("filters").map_or("", String::as_str);
        let filters: Value = serde_json::from_str(filters).unwrap_or_default();
        for (key, value) in filters.as_object().into_iter().flatten() {
            let key = if key == "entry_types" { "types" } else { key };
            let value = value
                .as_str()
                .map_or_else(|| value.to_string(), str::to_owned);
            all.insert(key.into(), value);
        }
        let before = params.get("before_ts").cloned();
        let items = self.happened(me).into_iter();
        items
            .filter(|(at, _)| before.as_ref().is_none_or(|before| ts(*at) < *before))
            .filter(|(_, item)| self.fits(item, &all))
            .filter_map(|(_, item)| Some(item["key"].as_str()?.to_owned()))
            .collect()
    }

    /// How many unread items there are of each kind.
    pub fn activity_counts(&self, me: &str) -> Value {
        let mut counts = json!({});
        for (_, item) in self.happened(me) {
            if item["is_unread"] == true && item["is_archived"] != true {
                let kind = item["item"]["type"].as_str().unwrap_or_default();
                counts[kind] = json!(counts[kind].as_u64().unwrap_or(0) + 1);
            }
        }
        counts
    }

    /// Whether an item belongs to what the client asks for.
    fn fits(&self, item: &Value, params: &Params) -> bool {
        let is = |key: &str| params.get(key).is_some_and(|value| value == "true");
        let list = |key: &str| {
            params
                .get(key)
                .map(|value| words(value))
                .unwrap_or_default()
        };
        let kind = item["item"]["type"].as_str().unwrap_or_default();
        let types = list("types");
        let mode = params.get("mode").map_or("", String::as_str);
        let unread_only =
            is("unread_only") || mode.ends_with("unreads") && !mode.contains("reads_and");
        let (channel, author) = self.place_of(item);
        let mut channels = list("channel_ids");
        let sections = list("channel_section_ids");
        for section in self.sections.as_array().into_iter().flatten() {
            let id = section["channel_section_id"].as_str().unwrap_or_default();
            if sections.iter().any(|one| one == id) {
                let held = section["channel_ids_page"]["channel_ids"].as_array();
                let held = held.into_iter().flatten().filter_map(Value::as_str);
                channels.extend(held.map(str::to_owned));
            }
        }
        let vip = self.prefs.get("vip_users").and_then(Value::as_str);
        let by_vip = vip.is_some_and(|vip| vip.split(',').any(|id| !id.is_empty() && id == author));
        let by_app = self
            .person(&author)
            .is_some_and(|user| user["is_bot"] == true);
        // Only the newer page knows these kinds.
        let new = matches!(kind, "dm" | "channel" | "saved_reminder");
        (types.is_empty() && !new || types.iter().any(|one| one == kind))
            && (!unread_only || item["is_unread"] == true)
            && is("archive_only") == (item["is_archived"] == true)
            && (channels.is_empty() && sections.is_empty() || channels.contains(&channel))
            && (!is("priority_only") || by_vip)
            && (!is("automations_only") || by_app)
            && (!is("exclude_automations") || !by_app)
            && !is("only_salesforce_channels")
    }

    /// The conversation of an item, and who made it happen.
    fn place_of(&self, item: &Value) -> (String, String) {
        let item = &item["item"];
        let payload = &item["bundle_info"]["payload"];
        let thread = &payload["thread_entry"];
        let messages = [
            &item["message"],
            &payload["message"],
            &payload["dm_entry"]["latest_message"],
            &payload["channel_entry"]["latest_message"],
        ];
        let message = messages.into_iter().find(|one| one["channel"].is_string());
        let empty = Value::Null;
        let message = message.unwrap_or(&empty);
        let channel = message["channel"]
            .as_str()
            .or(thread["channel_id"].as_str());
        let channel = channel.unwrap_or_default().to_owned();
        let at = message["ts"].as_str().or(thread["latest_ts"].as_str());
        let at = at.and_then(crate::world::micros);
        let said = at.and_then(|at| self.channels.get(&channel)?.messages.get(&at));
        let user = item["reaction"]["user"].as_str();
        let user = user.or(said.and_then(|said| said["user"].as_str()));
        (channel, user.unwrap_or_default().to_owned())
    }

    fn feed(&self, me: &str, params: &Params) -> Value {
        let number = |key: &str| {
            params
                .get(key)
                .and_then(|value| value.parse::<usize>().ok())
        };
        let from = number("cursor").unwrap_or(0);
        let limit = number("limit").unwrap_or(50);
        let all = self.happened(me).into_iter();
        let mut items: Vec<Value> = all
            .map(|(_, item)| item)
            .filter(|item| self.fits(item, params))
            .collect();
        let mode = params.get("mode").map_or("", String::as_str);
        if mode.starts_with("priority") {
            items.sort_by_key(|item| item["is_unread"] != true);
        }
        let next = from + limit;
        let more = next < items.len();
        let items: Vec<Value> = items.into_iter().skip(from).take(limit).collect();
        json!({"items": items, "response_metadata": {"next_cursor": if more { next.to_string() } else { String::new() }}})
    }

    /// Tells the people who listen what the events that go out now put on their page.
    pub fn activity_news(&self) -> Vec<Broadcast> {
        let mut out = Vec::new();
        let listeners = self
            .active
            .iter()
            .filter_map(|one| one.strip_prefix("client:"));
        for user in listeners {
            let mut told = BTreeSet::new();
            for sent in &self.outbox {
                let event = &sent.event;
                let kind = event["type"].as_str().unwrap_or_default();
                let about = match kind {
                    "message"
                        if event["subtype"].is_null() || event["subtype"] == "channel_join" =>
                    {
                        event
                    }
                    "reaction_added" | "reaction_removed" => &event["item"],
                    "list_cells_updated" | "list_record_created" => event,
                    _ => continue,
                };
                let channel = about["channel"].as_str().unwrap_or_default();
                let at = about["ts"].as_str().and_then(micros).unwrap_or(0);
                for (when, item) in self.happened_at(user, Some((channel, at))) {
                    let what = item["item"]["type"].as_str().unwrap_or_default();
                    let fits = match kind {
                        "message" => when == at,
                        "reaction_added" => {
                            what == "message_reaction"
                                && item["item"]["reaction"]["name"] == event["reaction"]
                        }
                        "reaction_removed" => false,
                        _ => what.starts_with("list_") && when + 5_000_000 > now(),
                    };
                    let key = item["key"].as_str().unwrap_or_default().to_owned();
                    if fits && told.insert(key.clone()) {
                        out.push(Broadcast {
                            audience: Audience::User(user.to_owned()),
                            event: json!({"type": "activity", "subtype": "activity_updated", "key": key, "entry": item}),
                        });
                    }
                }
            }
        }
        out
    }

    /// Everything that happened to the user, the newest first.
    fn happened(&self, me: &str) -> Vec<(u64, Value)> {
        self.happened_at(me, None)
    }

    /// The same, or only what belongs to one message.
    fn happened_at(&self, me: &str, only: Option<(&str, u64)>) -> Vec<(u64, Value)> {
        let mention = format!("<@{me}>");
        let mut out: Vec<(u64, Value)> = Vec::new();
        for (id, channel) in &self.channels {
            if !channel.members.contains(me) || only.is_some_and(|(only, _)| only != id) {
                continue;
            }
            let read = self.last_read(me, id);
            // What an app wrote to the user comes as one line.
            if let Some((at, _)) = channel.messages.last_key_value()
                && channel.info["is_im"] == true
                && channel
                    .members
                    .iter()
                    .any(|user| self.person(user).is_some_and(|user| user["is_bot"] == true))
            {
                let unread = channel.messages.range(read + 1..).count();
                out.push((*at, json!({"key": format!("bot_dm_bundle-{id}"), "feed_ts": ts(*at), "is_unread": unread > 0,
                    "item": {"type": "bot_dm_bundle", "bundle_info": {"unread_count": unread, "payload": {"message": {"channel": id, "ts": ts(*at)}}}}})));
            }
            // The newer page has a line for each direct conversation, and for each channel of which
            // the user wants to know every message.
            let every = self.channel_notify.get(id);
            let wanted = self.prefs.get("global_channels_in_activity") == Some(&json!(true));
            let every = wanted && every.is_some_and(|one| one["desktop"] == "everything");
            let bot = channel
                .members
                .iter()
                .any(|user| self.person(user).is_some_and(|user| user["is_bot"] == true));
            if let Some((at, message)) = channel.messages.last_key_value()
                && (self.is_dm(id) && !bot || every)
            {
                let kind = if self.is_dm(id) { "dm" } else { "channel" };
                let latest =
                    json!({"channel": id, "ts": ts(*at), "author_user_id": message["user"]});
                out.push((*at, json!({"key": format!("{kind}-{id}"), "feed_ts": ts(*at), "is_unread": *at > read,
                    "item": {"type": kind, "bundle_info": {"payload": {format!("{kind}_entry"): {"latest_message": latest}}}}})));
            }
            let range = only.map_or(0..=u64::MAX, |(_, at)| at..=at);
            for (at, message) in channel.messages.range(range) {
                let text = message["text"].as_str().unwrap_or_default();
                let mine = message["user"] == me;
                let place = json!({"ts": ts(*at), "channel": id, "thread_ts": message["thread_ts"], "author_user_id": message["user"]});
                if mine && message["subtype"] == "channel_join" && message["inviter"].is_string() {
                    out.push((*at, json!({"key": format!("invite-{id}-{at}"), "feed_ts": ts(*at), "is_unread": *at > read,
                        "item": {"type": "internal_channel_invite", "message": place.clone()}})));
                }
                if !mine && !self.is_dm(id) {
                    let kind = if text.contains(&mention) {
                        "at_user"
                    } else if text.contains("<!here>") || text.contains("<!channel>") {
                        "at_channel"
                    } else {
                        ""
                    };
                    if !kind.is_empty() {
                        let item = json!({"key": format!("{kind}-{id}-{at}"), "feed_ts": ts(*at), "is_unread": *at > read, "item": {"type": kind, "message": place}});
                        out.push((*at, item));
                    }
                }
                if mine {
                    for (nth, reaction) in message["reactions"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .enumerate()
                    {
                        let users = reaction["users"].as_array().into_iter().flatten();
                        let Some(user) = users.filter_map(Value::as_str).find(|user| *user != me)
                        else {
                            continue;
                        };
                        let when = at + 60_000_000 * (nth as u64 + 1);
                        let name = &reaction["name"];
                        out.push((when, json!({"key": format!("reaction-{id}-{at}-{name}"), "feed_ts": ts(when), "is_unread": when > read,
                            "item": {"type": "message_reaction", "message": place, "reaction": {"user": user, "name": name}}})));
                    }
                }
            }
        }
        for ((user, id, root), subscription) in &self.subscriptions {
            let wanted = user == me && only.is_none_or(|(only, _)| only == id);
            let Some(channel) = self.channels.get(id).filter(|_| wanted) else {
                continue;
            };
            let root_ts = ts(*root);
            let replies = channel
                .messages
                .range(root + 1..)
                .filter(|(_, message)| message["thread_ts"] == root_ts && message["user"] != me);
            let Some((latest, _)) = replies.clone().next_back() else {
                continue;
            };
            let unread = replies
                .filter(|(at, _)| **at > subscription.last_read)
                .count();
            out.push((*latest, json!({"key": format!("thread-{id}-{root}"), "feed_ts": ts(*latest), "is_unread": unread > 0,
                "item": {"type": "thread_v2", "bundle_info": {"payload": {"thread_entry": {"channel_id": id, "thread_ts": root_ts, "latest_ts": ts(*latest), "unread_msg_count": unread}}}}})));
        }
        for one in self.assigned(me) {
            let item = json!({"key": one.key(), "feed_ts": ts(one.at), "is_unread": true, "item": one.item});
            out.push((one.at, item));
        }
        for (user, channel, at) in &self.saved {
            let due = self
                .pages
                .later
                .get(&(channel.clone(), *at))
                .map_or(0, |one| one.1);
            let when = due.max(0) as u64 * 1_000_000;
            if user == me && due > 0 && when <= now() {
                out.push((when, json!({"key": format!("reminder-{channel}-{at}-{due}"), "feed_ts": ts(when), "is_unread": true,
                    "item": {"type": "saved_reminder", "linked_item_id": format!("{channel}-{at}"),
                        "saved_reminder_payload": {"item_id": channel, "item_type": "message", "item_id_2": ts(*at), "date_due": due}}})));
            }
        }
        out.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        let marks = &self.pages.activity;
        for (_, item) in &mut out {
            let key = item["key"].as_str().unwrap_or_default().to_owned();
            if marks.read.contains(&key) {
                item["is_unread"] = json!(false);
            }
            if marks.unread.contains(&key) {
                item["is_unread"] = json!(true);
            }
            item["is_archived"] = json!(marks.cleared.contains(&key));
        }
        out
    }
}
