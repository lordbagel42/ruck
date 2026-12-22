//! What the pages around the conversations load: activity, saved messages, links and the
//! sections of the sidebar.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{Value, json};

use crate::world::{Audience, Channel, World, micros, now, ts};

type Params = HashMap<String, String>;

#[derive(Default)]
pub struct Pages {
    /// The state and the reminder of saved messages: `(state, date_due, date_created)`.
    pub later: BTreeMap<(String, u64), (String, i64, i64)>,
    pub bookmarks: BTreeMap<String, Vec<Value>>,
    /// Activity that the user has read one by one, by key.
    pub seen: BTreeSet<String>,
    /// When the pause of notifications ends.
    pub paused: i64,
    next: u32,
    /// The channels that the user left at once, to join them again.
    left: Vec<String>,
    /// The link that lets anybody join.
    link: Option<Value>,
    /// What the client sent with its last invitations.
    pub invited: Params,
}

impl World {
    fn number(&mut self) -> u32 {
        self.pages.next += 1;
        self.pages.next
    }

    pub fn tabs_changed(&mut self, channel: &str) {
        let event = json!({"type": "channel_updated", "channel": channel, "updates": {
            "properties": self.channels.get(channel).map(|state| state.info["properties"].clone())}});
        self.emit(Audience::Channel(channel.into()), event);
    }

    /// Answers a method that `server.rs` does not have.
    pub fn page(&mut self, me: &str, method: &str, params: &Params) -> Result<Value, &'static str> {
        let text = |key: &str| params.get(key).map_or("", String::as_str);
        let need = |key: &str| {
            let value = params.get(key).filter(|value| !value.is_empty());
            value.cloned().ok_or("invalid_arguments")
        };
        match method {
            "client.appCommands"
            | "apps.actions.v2.execute"
            | "apps.auth.external.userAuths.get"
            | "apps.auth.external.delete"
            | "apps.home.open"
            | "apps.home.dispatchOpenEvent"
            | "blocks.actions"
            | "blocks.suggestions"
            | "views.get"
            | "views.close"
            | "views.submit"
            | "chat.attachmentAction" => self.app_call(me, method, params),
            "search.modules.triggers" | "search.autocomplete.triggers" => {
                self.workflow_call(me, method, params)
            }
            _ if ["workflows.", "functions.", "avatars."]
                .iter()
                .any(|start| method.starts_with(start)) =>
            {
                self.workflow_call(me, method, params)
            }
            "connectInvites.list"
            | "users.slackConnect.orgList"
            | "conversations.acceptSharedInvite"
            | "conversations.ignoreInvite"
            | "conversations.revokeSharedInvite"
            | "team.info" => self.connect_call(me, method, params),
            "channels.prefs.get"
            | "channels.prefs.set"
            | "conversations.setProperties"
            | "conversations.moveTab" => self.admin_call(method, params),
            _ if method.starts_with("admin.roles.")
                || method.starts_with("conversations.emailaddresses.") =>
            {
                self.admin_call(method, params)
            }
            "users.profile.relationships.getOrgChart" => self.org_chart(&need("user")?),
            _ if method.starts_with("files.collections.")
                || method.starts_with("files.favorites.") =>
            {
                self.collection_call(method, params)
            }
            _ if method.starts_with("sharedInvites.") => self.connect_call(me, method, params),
            "entities.refs.list" => {
                Ok(self.links_to(params.get("entity_url").map_or("", String::as_str)))
            }
            _ if crate::list_history::takes(method) => self.list_history_call(me, method, params),
            _ if method.starts_with("lists.") => {
                let answer = self.list_call(me, method, params)?;
                let list = params.get("list_id").or(params.get("id"));
                if let Some(list) = list {
                    self.keep_list(me, list, crate::world::now());
                }
                Ok(answer)
            }
            "conversations.addTab" => {
                let data: Value = serde_json::from_str(text("data")).unwrap_or_default();
                let file = data["file_id"].as_str().unwrap_or_default();
                let channel = need("channel_id")?;
                if let Some(level) = data["access_level"].as_str() {
                    let place = HashMap::from([("channel_ids".to_owned(), channel.clone())]);
                    self.set_access(file, &place, Some(level));
                }
                let tabs = self.add_tab(&channel, &need("type")?, file);
                self.tabs_changed(&channel);
                Ok(json!({"tabz": tabs.ok_or("channel_not_found")?}))
            }
            "conversations.removeTab" => {
                let (channel, id) = (need("channel_id")?, need("id")?);
                let state = self.channels.get_mut(&channel).ok_or("channel_not_found")?;
                for key in ["tabz", "tabs"] {
                    if let Some(tabs) = state.info["properties"][key].as_array_mut() {
                        tabs.retain(|tab| tab["id"] != id.as_str());
                    }
                }
                self.tabs_changed(&channel);
                Ok(json!({}))
            }
            "pins.list" => {
                let channel = self
                    .channels
                    .get(&need("channel")?)
                    .ok_or("channel_not_found")?;
                let pinned = channel.messages.values().filter(|message| {
                    message["pinned_to"]
                        .as_array()
                        .is_some_and(|channels| !channels.is_empty())
                });
                let items: Vec<_> = pinned
                    .rev()
                    .map(|message| json!({"type": "message", "message": message}))
                    .collect();
                Ok(json!({"items": items}))
            }
            "dnd.info" | "dnd.setSnooze" | "dnd.endSnooze" => {
                let now = (now() / 1_000_000) as i64;
                match method {
                    "dnd.setSnooze" => {
                        let minutes: i64 = need("num_minutes")?.parse().map_err(|_| "too_long")?;
                        self.pages.paused = now + minutes * 60;
                    }
                    "dnd.endSnooze" => self.pages.paused = 0,
                    _ => {}
                }
                let until = self.pages.paused;
                Ok(
                    json!({"dnd_enabled": false, "snooze_enabled": until > now, "snooze_endtime": until}),
                )
            }
            "users.admin.inviteBulk" => {
                self.pages.invited = params.clone();
                let list: Vec<Value> =
                    serde_json::from_str(&need("invites")?).map_err(|_| "invalid_json")?;
                let known = |email: &Value| {
                    let mut users = self.users.values();
                    users.any(|user| user["profile"]["email"] == *email)
                };
                let answers: Vec<_> = list
                    .iter()
                    .map(|one| {
                        let known = known(&one["email"]);
                        let error = known.then_some("already_in_team");
                        json!({"email": one["email"], "ok": !known, "error": error})
                    })
                    .collect();
                Ok(json!({"invites": answers}))
            }
            // The path has the shape of Slack's, so that the code has its real size.
            "auth.magicLogins.create" => Ok(json!({"magic_login_url":
                format!("https://test.slack.com/z-app-{}-{}", "10".repeat(20), "f0".repeat(32))})),
            "auth.signout" => Ok(json!({"signed_out": true})),
            "users.sharedInvites.list" => {
                Ok(json!({"invites": self.pages.link.iter().collect::<Vec<_>>()}))
            }
            "users.admin.createSharedInvite" => {
                let days: u64 = need("expiration")?
                    .parse()
                    .map_err(|_| "invalid_arguments")?;
                let code = format!("zt-{}", self.number());
                let url = format!("https://join.slack.com/t/test/shared_invite/{code}");
                let link = json!({"code": code, "url": url, "inviter_id": me, "num_signups": 0,
                    "max_signups": 400, "date_expire": now() / 1_000_000 + days * 86_400});
                self.pages.link = Some(link.clone());
                Ok(link)
            }
            "users.admin.updateSharedInvite" | "users.sharedInvites.revoke" => {
                let code = need("code")?;
                let link = self.pages.link.as_mut().filter(|link| link["code"] == code);
                let link = link.ok_or("invite_not_found")?;
                if method == "users.sharedInvites.revoke" {
                    self.pages.link = None;
                } else {
                    let days: u64 = need("expiration")?
                        .parse()
                        .map_err(|_| "invalid_arguments")?;
                    link["date_expire"] = json!(now() / 1_000_000 + days * 86_400);
                }
                Ok(json!({}))
            }
            "bookmarks.list" => {
                let list = self.pages.bookmarks.get(&need("channel")?);
                Ok(json!({"bookmarks": list.cloned().unwrap_or_default()}))
            }
            "bookmarks.add" => {
                let channel = need("channel")?;
                let folder = text("type") == "local_folder";
                if !folder {
                    need("link")?;
                }
                let id = format!("Bk{:05}", self.number());
                let bookmark = json!({"id": id, "channel_id": channel, "title": need("title")?, "link": text("link"), "emoji": text("emoji"), "type": need("type")?, "parent_id": params.get("parent_id"), "shortcut_id": params.get("shortcut_id")});
                let list = self.pages.bookmarks.entry(channel).or_default();
                list.push(bookmark.clone());
                Ok(json!({"bookmark": bookmark}))
            }
            "bookmarks.remove" => {
                let id = need("bookmark")?;
                let list = self.pages.bookmarks.entry(need("channel")?).or_default();
                list.retain(|bookmark| bookmark["id"] != id && bookmark["parent_id"] != id);
                Ok(json!({}))
            }
            "conversations.create" => {
                let name = need("name")?;
                if self
                    .channels
                    .values()
                    .any(|channel| channel.info["name"] == name)
                {
                    return Err("name_taken");
                }
                let good =
                    |c: char| c.is_alphanumeric() && !c.is_uppercase() || matches!(c, '-' | '_');
                if !name.chars().all(good) {
                    return Err("invalid_name_specials");
                }
                let id = format!("CNEW{:05}", self.number());
                let private = text("is_private") == "true";
                let info = json!({"id": id, "name": name, "is_channel": true, "is_private": private, "is_archived": false,
                    "created": now() / 1_000_000, "creator": me, "topic": {"value": ""}, "purpose": {"value": ""}});
                self.channels.insert(
                    id.clone(),
                    Channel {
                        info,
                        members: [me.to_owned()].into(),
                        ..Channel::default()
                    },
                );
                Ok(json!({"channel": self.channel_info(me, &id)}))
            }
            "conversations.setTopic" | "conversations.setPurpose" => {
                let id = need("channel")?;
                let (key, kind) = if method == "conversations.setTopic" {
                    ("topic", "channel_topic")
                } else {
                    ("purpose", "channel_purpose")
                };
                let value = text(key).to_owned();
                let channel = self.channels.get_mut(&id).ok_or("channel_not_found")?;
                channel.info[key] = json!({"value": value});
                let word = if key == "topic" {
                    "topic"
                } else {
                    "description"
                };
                self.post(&id, json!({"subtype": kind, "user": me, "text": format!("set the channel {word}: {value}")}))?;
                Ok(json!({}))
            }
            "conversations.rename" => {
                let channel = self
                    .channels
                    .get_mut(&need("channel")?)
                    .ok_or("channel_not_found")?;
                channel.info["name"] = json!(need("name")?);
                Ok(json!({}))
            }
            "conversations.archive" | "conversations.unarchive" => {
                let id = need("channel")?;
                let archived = method == "conversations.archive";
                let channel = self.channels.get_mut(&id).ok_or("channel_not_found")?;
                channel.info["is_archived"] = json!(archived);
                let kind = if archived {
                    "channel_archive"
                } else {
                    "channel_unarchive"
                };
                self.emit(
                    Audience::Channel(id.clone()),
                    json!({"type": kind, "channel": id, "user": me}),
                );
                Ok(json!({}))
            }
            "conversations.invite" => {
                let id = need("channel")?;
                for user in need("users")?.split(',') {
                    let channel = self.channels.get_mut(&id).ok_or("channel_not_found")?;
                    if channel.members.insert(user.to_owned()) {
                        self.post(&id, json!({"subtype": "channel_join", "user": user, "inviter": me, "text": format!("<@{user}> has joined the channel")}))?;
                    }
                }
                Ok(json!({"channel": self.channel_info(me, &id)}))
            }
            "conversations.kick" => {
                let id = need("channel")?;
                let channel = self.channels.get_mut(&id).ok_or("channel_not_found")?;
                channel.members.remove(&need("user")?);
                Ok(json!({}))
            }
            "users.channelSections.create" => {
                let id = format!("SNEW{:05}", self.number());
                let section = json!({"channel_section_id": id, "name": need("name")?, "emoji": text("emoji").trim_matches(':'), "type": "standard",
                    "channel_ids_page": {"channel_ids": [], "count": 0}});
                if let Some(sections) = self.sections.as_array_mut() {
                    sections.insert(1.min(sections.len()), section);
                }
                Ok(json!({"channel_section_id": id}))
            }
            "users.channelSections.set" => {
                let id = need("channel_section_id")?;
                let sections = self.sections.as_array_mut().ok_or("not_allowed")?;
                let at = sections
                    .iter()
                    .position(|section| section["channel_section_id"] == id)
                    .ok_or("channel_section_not_found")?;
                let mut section = sections[at].clone();
                for key in ["name", "emoji"] {
                    if let Some(value) = params.get(key) {
                        section[key] = json!(value.trim_matches(':'));
                    }
                }
                if let Some(next) = params.get("next_channel_section_id") {
                    sections.remove(at);
                    let to = sections
                        .iter()
                        .position(|section| section["channel_section_id"] == *next)
                        .unwrap_or(sections.len());
                    sections.insert(to, section);
                } else {
                    sections[at] = section;
                }
                Ok(json!({"channel_section_id": id}))
            }
            "users.channelSections.delete" => {
                let id = need("channel_section_id")?;
                if let Some(sections) = self.sections.as_array_mut() {
                    sections.retain(|section| section["channel_section_id"] != id);
                }
                Ok(json!({}))
            }
            // Two channels that the user did not open for a long time.
            "conversations.leave.recommendations" => {
                let quiet = |(_, channel): &(&String, &Channel)| {
                    channel.members.contains(me)
                        && (channel.info["name"] == "music" || channel.info["name"] == "team-2")
                };
                let results = self.channels.iter().filter(quiet).zip([50, 200]);
                let results = results.map(|((id, _), days)| {
                    json!({"id": id, "last_read_abs": now() / 1_000_000 - days * 86_400})
                });
                Ok(json!({"results": results.collect::<Vec<_>>()}))
            }
            "conversations.bulkLeave" => {
                self.pages.left.clear();
                for id in need("channels")?.split(',') {
                    let channel = self.channels.get_mut(id).ok_or("channel_not_found")?;
                    channel.members.remove(me);
                    self.pages.left.push(id.to_owned());
                    let event = json!({"type": "channel_left", "channel": id});
                    self.emit(Audience::User(me.into()), event);
                }
                Ok(json!({}))
            }
            "conversations.bulkRejoin" => {
                for id in std::mem::take(&mut self.pages.left) {
                    let channel = self.channels.get_mut(&id).ok_or("channel_not_found")?;
                    channel.members.insert(me.into());
                    let info = self.channel_info(me, &id);
                    let event = json!({"type": "channel_joined", "channel": info});
                    self.emit(Audience::User(me.into()), event);
                }
                Ok(json!({}))
            }
            "users.channelSections.createLink" => {
                let name = need("section_name")?.replace(' ', "-");
                need("channels")?;
                Ok(json!({"url": format!("https://test.slack.com/shared/section/{name}")}))
            }
            "users.channelSections.validateShare" => {
                need("target_channel")?;
                Ok(json!({"validation_errors": []}))
            }
            "messages.list" => {
                let wanted: Value =
                    serde_json::from_str(&need("message_ids")?).map_err(|_| "invalid_arguments")?;
                let mut out = serde_json::Map::new();
                for one in wanted.as_array().into_iter().flatten() {
                    let id = one["channel"].as_str().unwrap_or_default();
                    let Some(channel) = self.channels.get(id) else {
                        continue;
                    };
                    let stamps = one["timestamps"].as_array().into_iter().flatten();
                    let found = stamps
                        .filter_map(|stamp| channel.messages.get(&micros(stamp.as_str()?)?))
                        .map(|message| self.personal(me, id, message));
                    let found: Vec<Value> = found.collect();
                    out.insert(id.to_owned(), json!({"messages": found}));
                }
                Ok(json!({"messages": {}, "messages_data": out}))
            }
            "messages.sent.list" => {
                let mine = self.channels.iter().flat_map(|(id, channel)| {
                    let mine = channel.messages.iter().filter(|(_, message)| {
                        message["user"] == me && message["subtype"].is_null()
                    });
                    mine.map(move |(at, message)| {
                        (*at, json!({"channel_id": id, "message_ts": message["ts"], "thread_ts": message["thread_ts"]}))
                    })
                });
                let mut mine: Vec<(u64, Value)> = mine.collect();
                mine.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
                let count = params
                    .get("count")
                    .and_then(|count| count.parse().ok())
                    .unwrap_or(25);
                let items: Vec<Value> = mine.into_iter().take(count).map(|(_, one)| one).collect();
                Ok(json!({"items": items, "pagination": {"next_cursor": ""}}))
            }
            "activity.feed" => Ok(self.activity(me, params)),
            "activity.markRead" | "activity.markAllRead" | "activity.mark" => {
                if method == "activity.markRead" {
                    need("type")?;
                    need("feed_ts")?;
                    self.pages.seen.insert(need("key")?);
                } else {
                    let all = self.activity(me, &Params::new());
                    let items = all["items"].as_array().into_iter().flatten();
                    let keys = items.filter_map(|item| Some(item["key"].as_str()?.to_owned()));
                    self.pages.seen.extend(keys.collect::<Vec<_>>());
                }
                Ok(json!({}))
            }
            "saved.list" => {
                let filter = match text("filter") {
                    "" | "saved" => "in_progress",
                    other => other,
                }
                .to_owned();
                let mut items = Vec::new();
                let mut counts = [0; 3];
                for (user, channel, at) in &self.saved {
                    if user != me {
                        continue;
                    }
                    let (state, due, created) = self
                        .pages
                        .later
                        .get(&(channel.clone(), *at))
                        .cloned()
                        .unwrap_or(("in_progress".into(), 0, (*at / 1_000_000) as i64));
                    match state.as_str() {
                        "archived" => counts[1] += 1,
                        "completed" => counts[2] += 1,
                        _ => counts[0] += 1,
                    }
                    if state == filter {
                        items.push(json!({"item_id": channel, "item_type": "message", "ts": ts(*at), "date_created": created, "date_due": due,
                            "date_completed": 0, "is_archived": state == "archived", "state": state}));
                    }
                }
                items.sort_by_key(|item| std::cmp::Reverse(item["ts"].as_str().map(str::to_owned)));
                Ok(
                    json!({"saved_items": items, "counts": {"uncompleted_count": counts[0], "archived_count": counts[1], "completed_count": counts[2]}}),
                )
            }
            "saved.update" => {
                let key = (
                    need("item_id")?,
                    micros(&need("ts")?).ok_or("invalid_arguments")?,
                );
                let created = (now() / 1_000_000) as i64;
                let entry =
                    self.pages
                        .later
                        .entry(key)
                        .or_insert(("in_progress".into(), 0, created));
                if let Some(due) = params.get("date_due") {
                    entry.1 = due.parse().map_err(|_| "invalid_arguments")?;
                }
                match text("mark") {
                    "" => {}
                    "completed" => entry.0 = "completed".into(),
                    "archived" => entry.0 = "archived".into(),
                    "uncompleted" | "unarchived" => entry.0 = "in_progress".into(),
                    _ => return Err("invalid_arguments"),
                }
                Ok(json!({}))
            }
            "saved.clearCompleted" => {
                let done: Vec<_> = self
                    .pages
                    .later
                    .iter()
                    .filter(|(_, (state, ..))| state == "completed")
                    .map(|(key, _)| key.clone())
                    .collect();
                for (channel, at) in done {
                    self.saved.remove(&(me.to_owned(), channel.clone(), at));
                    self.pages.later.remove(&(channel, at));
                }
                Ok(json!({}))
            }
            _ => Err("unknown_method"),
        }
    }

    fn activity(&self, me: &str, params: &Params) -> Value {
        let unread_only = params
            .get("mode")
            .is_some_and(|mode| mode.ends_with("unreads") && !mode.contains("reads_and"))
            || params.get("unread_only").is_some_and(|only| only == "true");
        let types = params.get("types").map_or("", String::as_str);
        let places = params.get("channel_ids").map_or("", String::as_str);
        let is_asked = |id: &str| places.is_empty() || places.split(',').any(|place| place == id);
        let mention = format!("<@{me}>");
        let mut out: Vec<(u64, Value)> = Vec::new();
        for (id, channel) in &self.channels {
            if !channel.members.contains(me) || !is_asked(id) {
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
            for (at, message) in &channel.messages {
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
            let Some(channel) = self.channels.get(id).filter(|_| user == me && is_asked(id)) else {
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
        out.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        let items: Vec<Value> = out
            .into_iter()
            .map(|(_, mut item)| {
                if self
                    .pages
                    .seen
                    .contains(item["key"].as_str().unwrap_or_default())
                {
                    item["is_unread"] = json!(false);
                }
                item
            })
            .filter(|item| !unread_only || item["is_unread"] == true)
            .filter(|item| {
                let kind = item["item"]["type"].as_str().unwrap_or_default();
                types.is_empty() || types.split(',').any(|one| one == kind)
            })
            .take(50)
            .collect();
        json!({"items": items, "response_metadata": {"next_cursor": ""}})
    }
}
