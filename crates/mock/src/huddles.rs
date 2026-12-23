//! Slack's side of a huddle: the room, who is in it, and who is invited. `chime.rs` carries the
//! sound and the pictures.

use std::collections::{BTreeMap, HashMap};

use serde_json::{Map, Value, json};

use crate::world::{Audience, World, micros, now, ts};

#[derive(Default)]
pub struct Huddles {
    /// Rooms by ID, the newest last.
    pub rooms: BTreeMap<String, Room>,
    /// The meetings of the call test: their IDs, with the token and the user of their only guest.
    trials: HashMap<String, (String, String)>,
    next: u32,
}

pub struct Room {
    pub channel: String,
    /// The huddle's message, whose thread belongs to the huddle.
    pub message: u64,
    /// Slack's room object.
    pub info: Value,
    /// Join tokens, with the attendee and the user that each belongs to.
    pub tokens: HashMap<String, (String, String)>,
}

/// What the media server needs to know about one attendee, in Amazon's words.
fn media(id: &str, attendee: &str, token: &str, name: &str, base: &str) -> Value {
    let host = base.trim_start_matches("http://");
    json!({
        "attendee": {
            "AttendeeId": attendee, "ExternalUserId": name, "JoinToken": token,
            "Capabilities": {"Audio": "SendReceive", "Content": "SendReceive", "Video": "SendReceive"},
        },
        "meeting": {
            "MeetingId": id, "ExternalMeetingId": id, "MediaRegion": "us-east-1", "is_prewarmed": false,
            "MediaPlacement": {
                "SignalingUrl": format!("ws://{host}/chime/{id}"), "AudioHostUrl": host,
                "AudioFallbackUrl": "", "TurnControlUrl": "", "EventIngestionUrl": "",
                "ScreenDataUrl": "", "ScreenSharingUrl": "", "ScreenViewingUrl": "",
            },
        },
    })
}

fn list(info: &mut Value, key: &str) -> Vec<Value> {
    info[key].as_array().cloned().unwrap_or_default()
}

/// Adds or removes a user in one of the room's lists.
fn put(info: &mut Value, key: &str, user: &str, here: bool) -> bool {
    let mut users = list(info, key);
    let had = users.iter().any(|other| other == user);
    if here == had {
        return false;
    }
    if here {
        users.push(user.into());
    } else {
        users.retain(|other| other != user);
    }
    info[key] = users.into();
    true
}

impl Room {
    pub fn open(&self) -> bool {
        self.info["has_ended"] != true
    }

    pub fn has(&self, user: &str) -> bool {
        self.info["participants"]
            .as_array()
            .is_some_and(|users| users.iter().any(|other| other == user))
    }

    /// The short form that `huddles/list` answers with.
    fn brief(&self) -> Value {
        let info = &self.info;
        json!({
            "channel_id": self.channel,
            "call_id": info["id"],
            "created_by": info["created_by"],
            "start_date": info["date_start"],
            "active_members": info["participants"],
            "dropped_members": [],
            "pending_invitees": info["pending_invitees"],
            "last_invite_status_by_user": info["last_invite_status_by_user"],
            "knocks": {},
            "background_id": info["background_id"],
            "name": info["name"],
            "is_private": false,
            "is_scheduled": false,
            "locale": "en-US",
            "recording": info["recording"],
            "thread_root_ts": info["thread_root_ts"],
            "expiration": 0,
            "updated": 0,
        })
    }
}

impl World {
    /// The huddles that a user can see.
    pub fn huddles(&self, user: &str, channels: Option<&[Value]>) -> Vec<Value> {
        self.huddles
            .rooms
            .values()
            .filter(|room| {
                room.open()
                    && self.channels[&room.channel].members.contains(user)
                    && channels.is_none_or(|ids| ids.iter().any(|id| *id == room.channel.as_str()))
            })
            .map(Room::brief)
            .collect()
    }

    /// The huddles that a user was in or was asked to, the newest first.
    fn past_huddles(&self, me: &str, params: &HashMap<String, String>) -> Value {
        let text = |key: &str| params.get(key).map_or("", String::as_str);
        let ids = |key: &str| -> Vec<&str> {
            let list = text(key).trim_matches(['[', ']']).split(',');
            let ids = list.map(|id| id.trim_matches(['"', ' ']));
            ids.filter(|id| !id.is_empty()).collect()
        };
        let (users, channels) = (ids("users"), ids("channels"));
        let on = |key: &str| matches!(text(key), "true" | "1");
        let time = |key: &str| text(key).parse::<i64>().ok();
        let (after, before) = (time("start_date_ts"), time("end_date_ts"));
        let mut rooms: Vec<&Value> = (self.huddles.rooms.values())
            .filter(|room| {
                let info = &room.info;
                let was = |user: &str| {
                    let mut people = info["participant_history"].as_array().into_iter().flatten();
                    people.any(|one| one == user)
                };
                let missed = info["missed_participants"][me].is_object();
                let start = info["date_start"].as_i64().unwrap_or(0);
                let others = info["participant_history"].as_array().map_or(0, Vec::len);
                let replies = || {
                    let messages = &self.channels[&room.channel].messages;
                    messages[&room.message]["reply_count"].as_u64() > Some(0)
                };
                (was(me) || missed)
                    && (missed || !on("missed_huddles_only"))
                    && users.iter().all(|user| was(user))
                    && (!on("users_only") || others == users.len() + 1)
                    && (channels.is_empty() || channels.contains(&room.channel.as_str()))
                    && after.is_none_or(|after| start >= after)
                    && before.is_none_or(|before| start <= before)
                    && (!on("has_thread_replies") || replies())
                    && (!on("has_artifacts") || info["attached_file_ids"][0].is_string())
                    && !on("has_huddle_notes")
            })
            .map(|room| &room.info)
            .collect();
        rooms.sort_by_key(|info| -info["date_start"].as_i64().unwrap_or(0));
        let from: usize = text("cursor").parse().unwrap_or(0);
        let limit = text("limit").parse().unwrap_or(30).clamp(1, 30);
        let next = Some(from + limit).filter(|next| *next < rooms.len());
        let next = next.map_or_else(String::new, |next| next.to_string());
        let page: Vec<_> = rooms.into_iter().skip(from).take(limit).collect();
        json!({"huddles": page, "response_metadata": {"next_cursor": next}})
    }

    /// Adds a huddle that is over: when it began, its minutes, who came, what they wrote in its
    /// thread, and its topic. A user who is not among them missed it.
    pub fn add_past_huddle(
        &mut self,
        channel: &str,
        (at, took): (u64, u64),
        people: &[&str],
        thread: &[&str],
        topic: &str,
    ) {
        let kind = &self.channels[channel].info;
        let kind = [
            ("is_im", "im"),
            ("is_mpim", "mpim"),
            ("is_private", "private"),
        ]
        .into_iter()
        .find(|(key, _)| kind[*key] == true)
        .map_or("public", |(_, name)| name);
        let me = crate::seed::ME;
        let missed = (!people.contains(&me)).then(|| (me.to_owned(), json!({"reason": "invited"})));
        let id = format!("RPAST{:05}", self.huddles.rooms.len() + 1);
        let info = json!({
            "id": id, "name": topic, "app_id": "A00", "call_family": "huddle",
            "media_backend_type": "free_willy", "external_unique_id": id,
            "channels": [channel], "channel_type": kind, "created_by": people[0],
            "date_start": at / 1_000_000, "date_end": (at + took * 60_000_000) / 1_000_000,
            "has_ended": true, "background_id": "GRADIENT_03", "attached_file_ids": [],
            "participants": [], "participant_history": people,
            "missed_participants": missed.into_iter().collect::<Map<_, _>>(),
            "pending_invitees": {}, "last_invite_status_by_user": {}, "knocks": {},
            "is_dm_call": self.is_dm(channel), "is_scheduled": false, "locale": "en-US",
            "recording": {"can_record_summary": "unavailable"},
            "thread_root_ts": ts(at), "canvas_thread_ts": ts(at),
        });
        let root = json!({
            "type": "message", "ts": ts(at), "subtype": "huddle_thread", "user": "USLACKBOT",
            "text": "", "no_notifications": true, "room": info,
        });
        self.insert(channel, root).expect("a seeded channel");
        for (index, words) in thread.iter().enumerate() {
            let reply = json!({
                "type": "message", "ts": ts(at + (index as u64 + 1) * 90_000_000),
                "thread_ts": ts(at), "user": people[index % people.len()], "text": words,
            });
            self.insert(channel, reply).expect("a seeded thread");
        }
        self.huddles.rooms.insert(
            id,
            Room {
                channel: channel.into(),
                message: at,
                info,
                tokens: HashMap::new(),
            },
        );
    }

    /// The open huddle of a channel.
    pub fn huddle_in(&self, channel: &str) -> Option<&str> {
        let mut rooms = self.huddles.rooms.iter();
        rooms
            .find(|(_, room)| room.channel == channel && room.open())
            .map(|(id, _)| id.as_str())
    }

    /// Changes a room, and tells everyone in the channel.
    pub fn change_room(
        &mut self,
        id: &str,
        kind: &str,
        user: &str,
        change: impl FnOnce(&mut Value),
    ) {
        let Some(room) = self.huddles.rooms.get_mut(id) else {
            return;
        };
        change(&mut room.info);
        let (channel, at, info) = (room.channel.clone(), room.message, room.info.clone());
        let stamp = ts(now());
        self.emit(
            Audience::Channel(channel.clone()),
            json!({"type": kind, "user": user, "huddle": {"channel_id": channel},
                "room": info, "ts": stamp, "event_ts": stamp}),
        );
        let changed = self.change(&channel, at, |message| {
            message["room"] = info;
            Ok(())
        });
        if let Ok(message) = changed {
            self.emit(
                Audience::Channel(channel.clone()),
                json!({"type": "message", "subtype": "message_changed", "hidden": true,
                    "channel": channel, "message": message}),
            );
        }
    }

    /// Starts the channel's huddle, or finds the one that runs. It can belong to a thread.
    fn start_huddle(
        &mut self,
        me: &str,
        channel: &str,
        thread: Option<&str>,
    ) -> Result<String, &'static str> {
        if let Some(id) = self.huddle_in(channel) {
            return Ok(id.to_owned());
        }
        self.huddles.next += 1;
        let id = format!("R{:09}", self.huddles.next);
        let started = now() / 1_000_000;
        let link = format!(
            "https://app.slack.com/huddle/{}/{channel}",
            self.team["id"].as_str().unwrap_or_default()
        );
        let mut info = json!({
            "id": id, "name": "", "app_id": "A00", "call_family": "huddle",
            "media_backend_type": "free_willy", "media_server": "", "display_id": "",
            "external_unique_id": id, "huddle_link": link, "channels": [channel],
            "created_by": me, "date_start": started, "date_end": 0, "has_ended": false,
            // Slack chooses a gradient until somebody chooses a theme.
            "background_id": "GRADIENT_03", "canvas_background": "GRADIENT_03",
            "attached_file_ids": [], "knocks": {}, "locale": "en-US",
            "participants": [], "participant_history": [], "participants_events": {},
            "participants_camera_on": [], "participants_camera_off": [],
            "participants_screenshare_on": [], "participants_screenshare_off": [],
            "pending_invitees": {}, "last_invite_status_by_user": {},
            "is_dm_call": self.is_dm(channel), "is_prewarmed": false, "is_scheduled": false,
            "recording": {"can_record_summary": "unavailable"},
            "was_accepted": false, "was_missed": false, "was_rejected": false,
            "canvas_thread_ts": "0000000000.000000", "thread_root_ts": "0000000000.000000",
        });
        // In a direct message, starting a huddle calls the other people.
        if self.is_dm(channel) {
            let others: Map<_, _> = self.channels[channel]
                .members
                .iter()
                .filter(|user| *user != me)
                .map(|user| (user.clone(), json!("pending")))
                .collect();
            info["pending_invitees"] = others.clone().into();
            info["last_invite_status_by_user"] = others.into();
        }
        if let Some(root) = thread {
            info["thread_root_ts"] = root.into();
            info["canvas_thread_ts"] = root.into();
        }
        let mut message = json!({
            "subtype": "huddle_thread", "user": "USLACKBOT", "text": "",
            "no_notifications": true, "suppress_notification": true, "room": info,
            "metadata": {"event_type": "slack_system.huddle.started"},
            "blocks": [{"type": "rich_text", "elements": [{"type": "rich_text_section",
                "elements": [{"type": "text", "text": "A huddle started"}]}]}],
        });
        if let Some(root) = thread {
            message["subtype"] = "thread_broadcast".into();
            message["thread_ts"] = root.into();
            message["room_id"] = id.as_str().into();
        }
        let message = self.post(channel, message)?;
        if thread.is_none() {
            info["thread_root_ts"] = message["ts"].clone();
            info["canvas_thread_ts"] = message["ts"].clone();
        }
        let at = message["ts"].as_str().and_then(micros).unwrap_or_default();
        self.huddles.rooms.insert(
            id.clone(),
            Room {
                channel: channel.into(),
                message: at,
                info,
                tokens: HashMap::new(),
            },
        );
        Ok(id)
    }

    /// Opens a place that only exists for a huddle with somebody who has no account. Returns the
    /// conversation and the guest.
    pub fn open_outside(&mut self, base: &str) -> (&'static str, &'static str) {
        let (channel, guest) = ("C0900OUTSIDE", "U0900PIPER");
        let mut info = crate::seed::user(guest, "piper", "Piper Lane", "", "", base);
        info["is_restricted"] = true.into();
        info["restricted_user_type"] = "external_guest".into();
        self.users.insert(guest.into(), info);
        let me = self.me.clone();
        let info = json!({
            "id": channel, "name": "huddle-0900", "is_channel": true, "is_private": true,
            "created": now() / 1_000_000, "creator": me, "topic": {"value": ""},
            "purpose": {"value": ""}, "properties": {"huddles": {"is_huddle_channel": true}},
        });
        self.join_up(channel, info, [&me, "UADA"]);
        if let Some(state) = self.channels.get_mut(channel) {
            state.members.insert(guest.into());
        }
        // Who starts it can also end it for everyone.
        let _ = self.start_huddle(&me, channel, None);
        (channel, guest)
    }

    /// Gives a user the credentials for a channel's huddle, as `rooms.join` answers them.
    pub fn join_huddle(
        &mut self,
        me: &str,
        channel: &str,
        thread: Option<&str>,
        base: &str,
    ) -> Result<Value, &'static str> {
        if !self
            .channels
            .get(channel)
            .ok_or("channel_not_found")?
            .members
            .contains(me)
        {
            return Err("not_in_channel");
        }
        let id = self.start_huddle(me, channel, thread)?;
        let team = self.team["id"].as_str().unwrap_or_default().to_owned();
        let room = self.huddles.rooms.get_mut(&id).ok_or("room_not_found")?;
        let number = room.tokens.len() + 1;
        let (attendee, token) = (
            format!("{id}-{number}"),
            format!("mock-token-{id}-{number}"),
        );
        room.tokens
            .insert(token.clone(), (attendee.clone(), me.into()));
        Ok(json!({
            "call": {"call_id": id, "survey_percent": 0,
                "free_willy": media(&id, &attendee, &token, &format!("{team}-{id}-{me}"), base)},
            "huddle": room.info,
            "canvas": {"canvas_file_id": "", "root_thread_ts": room.info["thread_root_ts"], "thread_channel_id": room.channel},
        }))
    }

    /// The attendee and the user that a token of a meeting belongs to.
    pub fn holder(&self, meeting: &str, token: &str) -> Option<(String, String)> {
        if let Some((known, user)) = self.huddles.trials.get(meeting) {
            return (known == token).then(|| (format!("{meeting}-1"), user.clone()));
        }
        let room = self.huddles.rooms.get(meeting).filter(|room| room.open())?;
        room.tokens.get(token).cloned()
    }

    /// The media of a user connected.
    pub fn enter_huddle(&mut self, id: &str, user: &str) {
        self.change_room(id, "sh_room_join", user, |info| {
            put(info, "participants", user, true);
            put(info, "participant_history", user, true);
            for key in ["pending_invitees", "last_invite_status_by_user"] {
                if let Some(users) = info[key].as_object_mut() {
                    users.remove(user);
                }
            }
        });
        self.emit(
            Audience::User(user.into()),
            json!({"type": "huddle_invite_cancel", "channel_id": self.huddles.rooms.get(id).map(|room| &room.channel)}),
        );
    }

    pub fn exit_huddle(&mut self, id: &str, user: &str) {
        if !self
            .huddles
            .rooms
            .get(id)
            .is_some_and(|room| room.has(user))
        {
            return;
        }
        self.change_room(id, "sh_room_leave", user, |info| {
            for key in [
                "participants",
                "participants_camera_on",
                "participants_screenshare_on",
            ] {
                put(info, key, user, false);
            }
        });
    }

    /// Ends a huddle, whoever is in it.
    pub fn close_huddle(&mut self, id: &str) {
        let people = self
            .huddles
            .rooms
            .get(id)
            .map(|room| room.info["participants"].clone());
        for user in people.iter().flat_map(|all| all.as_array()).flatten() {
            self.exit_huddle(id, user.as_str().unwrap_or_default());
        }
        self.end_huddle(id);
    }

    /// Ends a huddle that nobody is in.
    pub fn end_huddle(&mut self, id: &str) {
        let room = self.huddles.rooms.get(id);
        if !room.is_some_and(|room| {
            room.open() && list(&mut room.info.clone(), "participants").is_empty()
        }) {
            return;
        }
        let by = room
            .and_then(|room| room.info["created_by"].as_str())
            .unwrap_or_default()
            .to_owned();
        self.change_room(id, "sh_room_update", &by, |info| {
            info["has_ended"] = true.into();
            info["date_end"] = (now() / 1_000_000).into();
            info["pending_invitees"] = json!({});
        });
    }

    /// Marks a camera or a screen share as on or off. Slack copies this from the media server.
    pub fn show_in_huddle(&mut self, id: &str, user: &str, key: &str, on: bool) {
        let known = self
            .huddles
            .rooms
            .get_mut(id)
            .is_some_and(|room| put(&mut room.info, key, user, on));
        if known {
            self.change_room(id, "sh_room_update", user, |_| {});
        }
    }

    pub fn huddle_call(
        &mut self,
        me: &str,
        method: &str,
        params: &HashMap<String, String>,
        base: &str,
    ) -> Result<Value, &'static str> {
        let text = |key: &str| params.get(key).map_or("", String::as_str);
        let channel = [text("channel_id"), text("id")]
            .into_iter()
            .find(|id| !id.is_empty())
            .unwrap_or_default();
        let room = |world: &Self| {
            let named = ["room_id", "call_id", "room", "huddle_id"].map(text);
            let named = named.into_iter().find(|id| !id.is_empty());
            named
                .or_else(|| world.huddle_in(channel))
                .filter(|id| world.huddles.rooms.contains_key(*id))
                .map(str::to_owned)
                .ok_or("room_not_found")
        };
        match method {
            // The meeting of the call test, which nobody else hears about.
            "huddles.readiness" => {
                self.huddles.next += 1;
                let id = format!("RTEST{:05}", self.huddles.next);
                let token = format!("mock-token-{id}");
                let media = media(
                    &id,
                    &format!("{id}-1"),
                    &token,
                    &format!("test-{id}-{me}"),
                    base,
                );
                self.huddles.trials.insert(id.clone(), (token, me.into()));
                return Ok(json!({"call_id": id, "free_willy": media}));
            }
            "rooms.join" => {
                let thread = params.get("thread_ts").map(String::as_str);
                let thread = thread.filter(|root| micros(root).is_some_and(|root| root > 0));
                return self.join_huddle(me, channel, thread, base);
            }
            "rooms.leave" => {
                let id = room(self)?;
                self.exit_huddle(&id, me);
                self.end_huddle(&id);
            }
            "rooms.notifyMember" => {
                let user = text("user_id").to_owned();
                if !self.users.contains_key(&user) {
                    return Err("invalid_user");
                }
                let id = room(self)?;
                let channel = self.huddles.rooms[&id].channel.clone();
                self.emit(
                    Audience::User(user.clone()),
                    json!({"type": "huddle_invite", "channel_id": channel, "sender_user_id": me, "call_id": id}),
                );
                self.change_room(&id, "sh_room_update", me, |info| {
                    info["pending_invitees"][&user] = "pending".into();
                    info["last_invite_status_by_user"][&user] = "pending".into();
                });
            }
            "rooms.inviteResponse" => {
                let id = room(self)?;
                let answer = text("response").to_owned();
                self.change_room(&id, "sh_room_update", me, |info| {
                    if answer == "decline"
                        && let Some(users) = info["pending_invitees"].as_object_mut()
                    {
                        users.remove(me);
                    }
                    info["last_invite_status_by_user"][me] = match answer.as_str() {
                        "decline" => "declined",
                        other => other,
                    }
                    .into();
                });
            }
            "rooms.getLink" => {
                let id = room(self)?;
                return Ok(json!({"link": self.huddles.rooms[&id].info["huddle_link"]}));
            }
            "screenhero.rooms.info" => {
                let id = room(self)?;
                return Ok(json!({"room": self.huddles.rooms[&id].info}));
            }
            "screenhero.rooms.rename" => {
                let id = room(self)?;
                let name = text("room_name").to_owned();
                self.change_room(&id, "sh_room_update", me, |info| info["name"] = name.into());
            }
            "huddles.get" => {
                let id = room(self)?;
                return Ok(json!({"huddle": self.huddles.rooms[&id].info}));
            }
            "huddles.history" => {
                return Ok(self.past_huddles(me, params));
            }
            "huddles.update" => {
                let id = room(self)?;
                let sent = [("background_id", "background_id"), ("name", "topic")];
                let sent = sent.map(|(field, param)| (field, params.get(param).cloned()));
                self.change_room(&id, "sh_room_update", me, |info| {
                    for (field, value) in sent {
                        if let Some(value) = value {
                            info[field] = value.into();
                        }
                    }
                });
            }
            "huddles.listBackgrounds" => {
                let places = [
                    ("Gradients", "Gradient 01"),
                    ("Gradients", "Gradient 02"),
                    ("Gradients", "Gradient 03"),
                    ("Calm places", "Garden office"),
                    ("Calm places", "Night sky"),
                    ("Calm places", "Quiet harbour"),
                    ("Calm places", "Pine hills"),
                    ("Far away", "Red desert"),
                    ("Far away", "Ice field"),
                ];
                let categories = ["Gradients", "Calm places", "Far away"];
                let list = places.iter().map(|(category, name)| {
                    let id = name.to_uppercase().replace(' ', "_");
                    let kind = match *category {
                        "Gradients" => "gradient",
                        _ => "scene",
                    };
                    let picture = format!("{base}/public/{kind}/{id}.png");
                    json!({"id": id, "name": name, "artist": null,
                        "category_id": category, "category_name": category,
                        "category_order": categories.iter().position(|known| known == category),
                        "url": picture, "preview_url": picture})
                });
                return Ok(json!({"backgrounds": list.collect::<Vec<_>>()}));
            }
            _ => return Err("unknown_method"),
        }
        Ok(json!({}))
    }
}
