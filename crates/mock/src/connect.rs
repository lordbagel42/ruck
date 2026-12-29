//! Two other companies: the people that share a channel with us, and the invitations.

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::seed::{self, ME};
use crate::world::{Channel, World, now};

type Params = HashMap<String, String>;
type Answer = Result<Value, &'static str>;

const DAY: i64 = 24 * 60 * 60;
const TEAMS: [(&str, &str, &str); 3] = [
    ("T0ACME0001", "Acme Robotics", "acme-robotics"),
    ("T0PIER0002", "Pier Nine", "pier-nine"),
    ("T0FERN0003", "Fernhill School", "fernhill"),
];
const PEOPLE: [(&str, &str, &str, &str); 3] = [
    ("UROBIN", "robin", "Robin Vale", "T0ACME0001"),
    ("UMIKA", "mika", "Mika Sund", "T0ACME0001"),
    ("UNOOR", "noor", "Noor Haddad", "T0PIER0002"),
];
/// The channel that the first two companies share with us.
const SHARED: &str = "C0006HARDWARE";

#[derive(Default)]
pub struct Connect {
    invites: Vec<Value>,
}

fn team(base: &str, id: &str) -> Value {
    let (id, name, domain) = *TEAMS
        .iter()
        .find(|(known, ..)| *known == id)
        .expect("a seeded team");
    let icon = format!("{base}/public/avatar/{id}.png");
    json!({"id": id, "name": name, "domain": domain, "is_verified": false, "date_created": 1_700_000_000,
        "icon": {"image_34": icon, "image_44": icon, "image_68": icon, "image_88": icon, "image_102": icon, "image_132": icon, "image_230": icon}})
}

impl World {
    fn connect_base(&self) -> &str {
        self.team["url"].as_str().unwrap_or_default()
    }

    pub fn seed_connect(&mut self, now: u64) {
        let base = self.connect_base().to_owned();
        let connected = [TEAMS[0].0, TEAMS[1].0];
        for (id, handle, name, team) in PEOPLE {
            let mut person = seed::user(id, handle, name, "", "", &base);
            person["team_id"] = json!(team);
            person["profile"]["team"] = json!(team);
            self.users.insert(id.into(), person);
        }
        if let Some(channel) = self.channels.get_mut(SHARED) {
            channel.info["is_shared"] = json!(true);
            channel.info["is_ext_shared"] = json!(true);
            channel.info["connected_team_ids"] = json!(connected);
            channel.members.extend(PEOPLE.map(|(id, ..)| id.to_owned()));
        }
        let at = now - 4 * 60_000_000;
        self.insert(
            SHARED,
            json!({
                "type": "message", "user": "UROBIN", "team": "T0ACME0001", "ts": crate::world::ts(at),
                "text": "The new badge :acme-badge: and :tada:",
                "blocks": [{"type": "rich_text", "elements": [{"type": "rich_text_section", "elements": [
                    {"type": "text", "text": "The new badge "},
                    {"type": "emoji", "name": "acme-badge", "display_team_id": "T0ACME0001",
                        "display_url": format!("{base}/public/emoji/acme-badge.png")},
                    {"type": "text", "text": " and "},
                    {"type": "emoji", "name": "tada", "unicode": "1f389"},
                ]}]}],
            }),
        )
        .expect("a seeded shared message");
        let now = (now / 1_000_000) as i64;
        let user = |world: &Self, id: &str| world.users[id].clone();
        let acme = team(&base, "T0ACME0001");
        let pier = team(&base, "T0PIER0002");
        let fern = team(&base, "T0FERN0003");
        let us = self.team.clone();
        let mut teacher = seed::user("UIRIS", "iris", "Iris Okafor", "Teacher", "", &base);
        teacher["team_id"] = json!("T0FERN0003");
        teacher["profile"]["team"] = json!("T0FERN0003");
        self.connect.invites = vec![
            json!({"id": "I0ROBOTARM", "sig": "sig-I0ROBOTARM", "direction": "incoming", "invite_type": "channel", "status": "sent",
                "date_created": now - 3 * 60 * 60, "date_invalid": now + 13 * DAY, "recipient_email": "you@example.com", "recipient_user_id": ME,
                "inviting_team": acme, "inviting_user": user(self, "UROBIN"),
                "invite_payload": {"channel": {"id": "C9ROBOTARM", "name": "robot-arm", "is_private": false}, "message": "The new arm needs your eyes before Friday!"},
                "acceptances": [], "connections": []}),
            json!({"id": "I0IRIS", "sig": "sig-I0IRIS", "direction": "incoming", "invite_type": "im", "status": "sent",
                "date_created": now - 2 * DAY, "date_invalid": now + 12 * DAY, "recipient_email": "you@example.com", "recipient_user_id": ME,
                "inviting_team": fern, "inviting_user": teacher, "invite_payload": {}, "acceptances": [], "connections": []}),
            json!({"id": "I0HARDWARE", "sig": "sig-I0HARDWARE", "direction": "outgoing", "invite_type": "channel", "status": "sent",
                "date_created": now - 5 * DAY, "date_invalid": now + 9 * DAY, "recipient_email": "team@fernhill.example",
                "inviting_team": us, "inviting_user": user(self, ME),
                "invite_payload": {"channel": {"id": SHARED, "name": "hardware", "is_private": false}},
                "acceptances": [], "connections": []}),
            json!({"id": "I0NOOR", "sig": "sig-I0NOOR", "direction": "outgoing", "invite_type": "channel", "status": "sent",
                "date_created": now - 20 * DAY, "date_invalid": now - 6 * DAY, "recipient_email": "noor@example.com", "recipient_user_id": "UNOOR",
                "inviting_team": us, "inviting_user": user(self, ME),
                "invite_payload": {"channel": {"id": SHARED, "name": "hardware", "is_private": false}},
                "acceptances": [{"approval_status": "approved", "accepting_team": pier, "accepting_user": user(self, "UNOOR"), "date_accepted": now - 19 * DAY, "date_invalid": 0, "reviews": []}], "connections": []}),
            json!({"id": "I0OLD", "sig": "sig-I0OLD", "direction": "outgoing", "invite_type": "im", "status": "expired",
                "date_created": now - 40 * DAY, "date_invalid": now - 26 * DAY, "recipient_email": "sofie@fernhill.example",
                "inviting_team": us, "inviting_user": user(self, ME), "invite_payload": {}, "acceptances": [], "connections": []}),
        ];
    }

    /// Whether a person works for another company.
    pub fn is_stranger(&self, user: &Value) -> bool {
        user["team_id"] != self.team["id"]
    }

    /// Answers the lookups of other companies.
    pub fn connect_find(&self, what: &str, input: &Value) -> Option<Value> {
        let base = self.connect_base();
        let query = input["query"].as_str().unwrap_or_default().to_lowercase();
        // Nobody here is connected to a company that the user is not.
        let known = self
            .channels
            .get(SHARED)
            .filter(|_| input["filter"] != "available");
        let known = known.and_then(|channel| channel.info["connected_team_ids"].as_array());
        let known = known.into_iter().flatten().filter_map(Value::as_str);
        match what {
            "externalTeams/list" | "externalTeams/search" => {
                let teams = known.map(|id| team(base, id));
                let teams: Vec<_> = teams
                    .filter(|team| {
                        let name = team["name"].as_str().unwrap_or_default();
                        name.to_lowercase().contains(&query)
                    })
                    .collect();
                let key = if what.ends_with("list") {
                    "results"
                } else {
                    "objects"
                };
                Some(json!({"ok": true, key: teams, "next_marker": ""}))
            }
            "externalTeams/counts" => {
                let count = json!({"total": 1, "conversations_member_of": 1, "public_channels_member_of": 1, "private_channels_member_of": 0});
                let counts: serde_json::Map<_, _> =
                    known.map(|id| (id.to_owned(), count.clone())).collect();
                Some(json!({"ok": true, "counts": counts, "next_marker": ""}))
            }
            "channels/membership" => {
                let channel = self.channels.get(input["channel"].as_str()?)?;
                let inside =
                    |id: &str| channel.members.contains(id) || self.crowd.holds(id, channel.crowd);
                let users = input["users"].as_array()?.iter();
                let (inside, outside): (Vec<_>, Vec<_>) =
                    users.partition(|user| user.as_str().is_some_and(inside));
                Some(json!({"ok": true, "members": inside, "non_members": outside}))
            }
            "users/counts" => {
                let channel = self.channels.get(input["channel"].as_str()?)?;
                let members = &channel.members;
                let is = |id: &String, what: &str| self.users[id][what] == true;
                let count = |what: &str| members.iter().filter(|id| is(id, what)).count();
                let (apps, guests) = (count("is_bot"), count("is_restricted"));
                let all = members.len() + channel.crowd;
                let counts = json!({
                    "members": all, "people": all - apps, "guests": guests,
                    "apps": apps, "agents": 0, "invited": 0,
                });
                Some(json!({"ok": true, "counts": counts}))
            }
            "emojis/info" | "emojis/list" | "emojis/search" => {
                let wanted = input["updated_ids"].as_object();
                let mut names: Vec<_> = self.emoji.iter().collect();
                names.retain(|(name, _)| {
                    wanted.is_none_or(|wanted| wanted.contains_key(*name)) && name.contains(&*query)
                });
                names.sort_unstable();
                // Small pages, so that a test workspace has more than one.
                let from = input["marker"].as_str().and_then(|at| at.parse().ok());
                let from: usize = from.unwrap_or(0);
                let count = input["count"].as_u64().unwrap_or(250) as usize;
                let most = match what {
                    "emojis/info" => usize::MAX,
                    "emojis/list" if self.crowd.len() == 0 => 5,
                    _ => count,
                };
                let next = Some(from.saturating_add(most)).filter(|next| *next < names.len());
                let page = names.into_iter().skip(from).take(most);
                let page = page.map(
                    |(name, value)| json!({"name": name, "value": value, "updated": 1_700_000_000}),
                );
                let failed = wanted.into_iter().flatten().map(|(name, _)| name);
                let failed: Vec<_> = failed
                    .filter(|name| !self.emoji.contains_key(*name))
                    .collect();
                let next = next.map(|next| next.to_string()).unwrap_or_default();
                Some(
                    json!({"ok": true, "results": page.collect::<Vec<_>>(), "failed_ids": failed, "next_marker": next}),
                )
            }
            _ => None,
        }
    }

    pub fn connect_call(&mut self, me: &str, method: &str, params: &Params) -> Answer {
        let text = |key: &str| params.get(key).map_or("", String::as_str);
        if method == "team.info" {
            let wanted = text("teams").split(',');
            let known = wanted.filter(|wanted| TEAMS.iter().any(|(id, ..)| id == wanted));
            let teams: Vec<_> = known.map(|id| team(self.connect_base(), id)).collect();
            return Ok(json!({"teams": teams}));
        }
        if method == "connectInvites.list" {
            let mine = if me == ME {
                &self.connect.invites[..]
            } else {
                &[]
            };
            let mut mine = mine.to_vec();
            for invite in &mut mine {
                invite["invite"] = json!({});
            }
            return Ok(json!({"connect_invites": mine}));
        }
        if method == "users.slackConnect.orgList" {
            return Ok(json!({"orgs": [], "response_metadata": {"next_cursor": ""}}));
        }
        let id = ["invite_id", "invite", "id"].map(text);
        let id = id.into_iter().find(|id| !id.is_empty());
        let id = id.ok_or("invalid_arguments")?;
        let invites = &mut self.connect.invites;
        let at = invites.iter().position(|invite| invite["id"] == id);
        let at = at.ok_or("invite_not_found")?;
        let accepts = method.contains("ccept");
        if accepts && text("sig") != invites[at]["sig"] {
            return Err("invalid_link");
        }
        if invites[at]["status"] != "sent" {
            return Err("invite_inactive");
        }
        match method {
            "conversations.ignoreInvite" | "sharedInvites.ignoreInvite" => {
                invites.remove(at);
                Ok(json!({}))
            }
            "conversations.revokeSharedInvite" | "sharedInvites.revoke" => {
                invites[at]["status"] = json!("revoked");
                Ok(json!({}))
            }
            "conversations.acceptSharedInvite" | "sharedInvites.accept" => {
                let now = (now() / 1_000_000) as i64;
                invites[at]["acceptances"] = json!([{"approval_status": "approved", "accepting_team": self.team, "accepting_user": self.users[me],
                    "date_accepted": now, "date_invalid": 0, "reviews": []}]);
                let invite = invites[at].clone();
                let from = invite["inviting_user"].clone();
                let other = from["id"].as_str().unwrap_or_default().to_owned();
                self.users.entry(other.clone()).or_insert(from);
                if method == "sharedInvites.accept" {
                    let id = format!("D9{other}");
                    let info = json!({"id": id, "is_im": true, "created": now});
                    self.join_up(&id, info, [me, &other]);
                    return Ok(json!({"channel": {"id": id}}));
                }
                let mut info = invite["invite_payload"]["channel"].clone();
                let id = info["id"].as_str().ok_or("internal_error")?.to_owned();
                if !text("channel_name").is_empty() {
                    info["name"] = json!(text("channel_name"));
                }
                info["is_channel"] = json!(true);
                info["is_shared"] = json!(true);
                info["is_ext_shared"] = json!(true);
                info["created"] = json!(now);
                info["creator"] = json!(other);
                info["connected_team_ids"] = json!([invite["inviting_team"]["id"]]);
                self.join_up(&id, info, [me, &other]);
                Ok(json!({"channel_id": id, "implicit_approval": true}))
            }
            _ => Err("unknown_method"),
        }
    }

    /// Makes the conversation that an accepted invitation opens.
    pub(crate) fn join_up(&mut self, id: &str, info: Value, members: [&str; 2]) {
        let kind = if info["is_im"] == true {
            "im_created"
        } else {
            "channel_joined"
        };
        let channel = Channel {
            info,
            members: members.map(str::to_owned).into(),
            ..Channel::default()
        };
        self.channels.insert(id.to_owned(), channel);
        let channel = self.channel_info(members[0], id);
        let event = json!({"type": kind, "user": members[1], "channel": channel});
        self.emit(crate::world::Audience::User(members[0].to_owned()), event);
    }
}
