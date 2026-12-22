//! Huddles as Slack describes them: who is in which one. `taut-huddle` carries the sound.

use std::fmt;

use prost::Message as _;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::id::{Id, Ts};

/// A huddle, which Slack calls a room.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Huddle {
    pub id: String,
    pub channel: Id,
    pub started_by: Id,
    /// Its topic, or nothing.
    pub name: String,
    /// In Unix seconds. The end is 0 while the huddle runs.
    pub started: i64,
    pub ended: i64,
    pub people: Vec<Id>,
    /// Everyone who was in it at some time.
    pub history: Vec<Id>,
    pub cameras: Vec<Id>,
    pub shares: Vec<Id>,
    /// People who were asked to come, with Slack's word for their answer.
    pub invited: Vec<(Id, String)>,
    /// People who asked to be let in, with Slack's word for the answer.
    pub knocks: Vec<(Id, String)>,
    /// The ID of the picture behind the faces.
    pub theme: String,
    /// The language of its captions, such as `en-US`.
    pub language: String,
    /// The message whose thread belongs to the huddle.
    pub thread: Option<Ts>,
    pub link: String,
}

impl Huddle {
    /// Reads a room, or the shorter form that `huddles/list` gives.
    pub fn from_json(value: &Value) -> Option<Self> {
        let text = |keys: &[&str]| {
            let mut found = keys.iter().filter_map(|key| value[key].as_str());
            found.find(|text| !text.is_empty()).unwrap_or_default()
        };
        let ids = |keys: &[&str]| -> Vec<Id> {
            let found = keys.iter().find_map(|key| value[key].as_array());
            let ids = found.into_iter().flatten().filter_map(Value::as_str);
            ids.map(Id::new).collect()
        };
        let number = |keys: &[&str]| keys.iter().find_map(|key| value[key].as_i64()).unwrap_or(0);
        let channel = value["channel_id"]
            .as_str()
            .or(value["channels"][0].as_str())?;
        // The second list also has those who said no.
        let mut invited: Vec<(Id, String)> = Vec::new();
        for key in ["last_invite_status_by_user", "pending_invitees"] {
            for (user, status) in value[key].as_object().into_iter().flatten() {
                if !invited.iter().any(|(known, _)| **known == **user) {
                    invited.push((Id::new(user), status.as_str().unwrap_or("pending").into()));
                }
            }
        }
        let knocks = value["knocks"].as_object().into_iter().flatten();
        let knocks = knocks.filter_map(|(user, status)| {
            Some((
                Id::new(user),
                status.as_str().or(status["status"].as_str())?.to_owned(),
            ))
        });
        let ended = number(&["date_end"]);
        Some(Self {
            id: Some(text(&["id", "call_id", "room_id"]))
                .filter(|id| !id.is_empty())?
                .into(),
            channel: Id::new(channel),
            started_by: Id::new(text(&["created_by"])),
            name: text(&["name"]).into(),
            started: number(&["date_start", "start_date"]),
            ended: if value["has_ended"] == true {
                ended.max(1)
            } else {
                ended
            },
            people: ids(&["participants", "active_members"]),
            history: ids(&["participant_history"]),
            cameras: ids(&["participants_camera_on"]),
            shares: ids(&["participants_screenshare_on"]),
            invited,
            knocks: knocks.collect(),
            theme: text(&["background_id"]).into(),
            language: text(&["locale"]).into(),
            // Slack writes a zero time where there is no thread yet.
            thread: Ts::parse(text(&["thread_root_ts"])).filter(|ts| ts.0 > 0),
            link: text(&["huddle_link"]).into(),
        })
    }

    pub fn is_open(&self) -> bool {
        self.ended == 0
    }

    /// Whether this user was asked to come and did not answer yet.
    pub fn rings(&self, user: &str) -> bool {
        self.is_open()
            && !self.people.iter().any(|id| **id == *user)
            && self
                .invited
                .iter()
                .any(|(id, status)| **id == *user && status == "pending")
    }
}

/// What Slack gives to somebody who comes into a huddle.
#[derive(Clone, PartialEq)]
pub struct Entry {
    pub huddle: Huddle,
    pub attendee: String,
    /// Opens the media server, so it is a secret.
    pub token: String,
    pub signaling_url: String,
    pub audio_host: String,
}

impl fmt::Debug for Entry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Entry")
            .field("huddle", &self.huddle)
            .field("attendee", &self.attendee)
            .finish_non_exhaustive()
    }
}

impl Entry {
    /// Reads the answer of `huddles.readiness`, whose meeting has no room.
    pub fn for_test(value: &Value) -> Option<Self> {
        Self::from_json(&Id::default(), &serde_json::json!({"call": value}))
    }

    /// Reads the answer of `rooms.join`.
    pub fn from_json(channel: &Id, value: &Value) -> Option<Self> {
        let media = &value["call"]["free_willy"];
        let text = |path: &str| Some(media.pointer(path)?.as_str()?.to_owned());
        let mut huddle = Huddle::from_json(&value["huddle"]).unwrap_or_default();
        huddle.channel = channel.clone();
        if let Some(id) = value["call"]["call_id"].as_str() {
            huddle.id = id.into();
        }
        Some(Self {
            huddle,
            attendee: text("/attendee/AttendeeId")?,
            token: text("/attendee/JoinToken")?,
            signaling_url: text("/meeting/MediaPlacement/SignalingUrl")?,
            audio_host: text("/meeting/MediaPlacement/AudioHostUrl")?,
        })
    }
}

/// The Slack user behind an attendee, whose name in the call is `TEAM-ROOM-USER`.
pub fn attendee_user(external: &str) -> Option<Id> {
    let own = external.split('#').next().unwrap_or(external);
    let mut parts = own.split('-').rev();
    let user = parts.find(|part| part.starts_with(['U', 'W']) && part.len() > 2);
    user.map(Id::new)
}

/// The topic of what shows for a moment, such as a reaction.
pub const MOMENTS: &str = "data-channel";
/// The topic of what stays, such as a raised hand.
pub const STAYS: &str = "awareness-sync-channel";
/// The field that holds a sticker.
const STICKER: &str = "stickyEmoji";

/// What the people in a huddle send each other over the call, in Slack's own format.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Peer {
    #[prost(message, optional, tag = "1")]
    pub reaction: Option<Reaction>,
    #[prost(message, optional, tag = "2")]
    pub draw: Option<Draw>,
    #[prost(string, tag = "4")]
    pub from: String,
    #[prost(message, optional, tag = "5")]
    pub allows: Option<Allows>,
    /// Asks somebody to mute.
    #[prost(message, optional, tag = "10")]
    pub mute: Option<Whom>,
    #[prost(message, optional, tag = "11")]
    pub state: Option<PeerState>,
    /// Asks everyone for their state.
    #[prost(message, optional, tag = "12")]
    pub query: Option<PeerName>,
    #[prost(message, optional, tag = "13")]
    pub gone: Option<PeerName>,
    /// What the sender shares.
    #[prost(message, optional, tag = "15")]
    pub share: Option<Shared>,
    /// Somebody was removed.
    #[prost(message, optional, tag = "18")]
    pub kick: Option<Kicked>,
}

/// One step of a line on a shared screen. Places are parts of its width and height.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Draw {
    #[prost(enumeration = "DrawKind", tag = "1")]
    pub kind: i32,
    #[prost(message, optional, tag = "2")]
    pub curve: Option<Curve>,
    #[prost(int32, tag = "3")]
    pub hue: i32,
    /// The attendee who shares the screen.
    #[prost(string, tag = "4")]
    pub on: String,
    #[prost(double, tag = "5")]
    pub x: f64,
    #[prost(double, tag = "6")]
    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
pub enum DrawKind {
    Unknown = 0,
    /// One more curve.
    New = 1,
    /// Another form of the last curve.
    Edit = 2,
    /// The pen leaves the screen.
    End = 3,
    Hue = 4,
    /// The pen moves and does not draw.
    Position = 5,
}

/// A cubic Bézier curve.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Curve {
    #[prost(message, optional, tag = "1")]
    pub a: Option<Spot>,
    #[prost(message, optional, tag = "2")]
    pub b: Option<Spot>,
    #[prost(message, optional, tag = "3")]
    pub c: Option<Spot>,
    #[prost(message, optional, tag = "4")]
    pub d: Option<Spot>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Spot {
    #[prost(double, tag = "1")]
    pub x: f64,
    #[prost(double, tag = "2")]
    pub y: f64,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Allows {
    /// Whether the others can draw on the sender's screen.
    #[prost(bool, tag = "1")]
    pub drawing: bool,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Shared {
    /// For example `desktop:screen`.
    #[prost(string, tag = "1")]
    pub kind: String,
    #[prost(string, tag = "2")]
    pub on: String,
}

impl Draw {
    pub fn of(kind: DrawKind) -> Self {
        Self {
            kind: kind as i32,
            ..Self::default()
        }
    }

    pub fn pen([x, y]: [f64; 2]) -> Self {
        Self {
            x,
            y,
            ..Self::of(DrawKind::Position)
        }
    }

    pub fn curve(points: [[f64; 2]; 4]) -> Self {
        let [a, b, c, d] = points.map(|[x, y]| Some(Spot { x, y }));
        Self {
            curve: Some(Curve { a, b, c, d }),
            ..Self::of(DrawKind::New)
        }
    }

    pub fn points(&self) -> Option<[[f64; 2]; 4]> {
        let Curve { a, b, c, d } = self.curve.clone()?;
        // A corner at 0, 0 is empty, and the format can leave it out.
        Some([a, b, c, d].map(|spot| spot.map_or([0.0; 2], |spot| [spot.x, spot.y])))
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Kicked {
    #[prost(string, tag = "1")]
    pub user: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Reaction {
    #[prost(string, tag = "1")]
    pub emoji: String,
    #[prost(enumeration = "ReactionKind", tag = "2")]
    pub kind: i32,
    #[prost(string, tag = "3")]
    pub url: String,
    #[prost(string, tag = "4")]
    pub to: String,
    #[prost(uint32, tag = "5")]
    pub variant: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
pub enum ReactionKind {
    Unknown = 0,
    /// Covers the whole huddle, such as confetti.
    Effect = 1,
    Standard = 2,
    Gif = 3,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Whom {
    #[prost(string, tag = "1")]
    pub peer: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct PeerName {
    /// The ID of the huddle.
    #[prost(string, tag = "1")]
    pub channel: String,
    #[prost(string, tag = "2")]
    pub user: String,
}

/// All that stays on about a person. It replaces what they said before.
#[derive(Clone, PartialEq, prost::Message)]
pub struct PeerState {
    #[prost(string, tag = "1")]
    pub channel: String,
    #[prost(string, tag = "2")]
    pub user: String,
    #[prost(message, repeated, tag = "3")]
    pub fields: Vec<PeerField>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct PeerField {
    #[prost(string, tag = "1")]
    pub name: String,
    #[prost(string, tag = "2")]
    pub value: String,
    #[prost(int64, tag = "3")]
    pub at_ms: i64,
}

/// The topic on which the media server sends what it wrote down.
pub const TRANSCRIPT: &str = "aws:chime:transcription";

/// What the media server says about the captions, in the format of Amazon Chime.
#[derive(Clone, PartialEq, prost::Message)]
pub struct Transcript {
    #[prost(message, repeated, tag = "1")]
    pub events: Vec<TranscriptEvent>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct TranscriptEvent {
    #[prost(message, optional, tag = "1")]
    pub status: Option<TranscriptStatus>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct TranscriptStatus {
    /// 1 is started, and 4 is stopped.
    #[prost(int32, tag = "1")]
    pub kind: i32,
    #[prost(int64, tag = "2")]
    pub at_ms: i64,
    /// JSON.
    #[prost(string, tag = "4")]
    pub settings: String,
}

impl Transcript {
    pub fn read(data: &[u8]) -> Option<Self> {
        Self::decode(data).ok()
    }
}

impl TranscriptStatus {
    /// Whether the captions run now, or nothing for other news.
    pub fn runs(&self) -> Option<bool> {
        match self.kind {
            1 => Some(true),
            4 => Some(false),
            _ => None,
        }
    }

    pub fn language(&self) -> Option<String> {
        let settings: Value = serde_json::from_str(&self.settings).ok()?;
        let code = settings.pointer("/EngineTranscribeSettings/LanguageCode")?;
        Some(code.as_str()?.to_owned())
    }
}

impl Peer {
    pub fn read(data: &[u8]) -> Option<Self> {
        Self::decode(data).ok()
    }

    pub fn write(&self) -> Vec<u8> {
        self.encode_to_vec()
    }

    pub fn react(from: &str, emoji: &str, kind: ReactionKind) -> Self {
        Self {
            reaction: Some(Reaction {
                emoji: emoji.into(),
                kind: kind as i32,
                ..Reaction::default()
            }),
            from: from.into(),
            ..Self::default()
        }
    }

    pub fn draws(from: &str, draw: Draw) -> Self {
        Self {
            draw: Some(draw),
            from: from.into(),
            ..Self::default()
        }
    }

    pub fn lets_draw(from: &str, drawing: bool) -> Self {
        Self {
            allows: Some(Allows { drawing }),
            from: from.into(),
            ..Self::default()
        }
    }

    /// Says that the sender shares a screen from a desktop app.
    pub fn shares(from: &str) -> Self {
        Self {
            share: Some(Shared {
                kind: "desktop:screen".into(),
                on: from.into(),
            }),
            from: from.into(),
            ..Self::default()
        }
    }

    pub fn ask(huddle: &str, user: &str) -> Self {
        Self {
            query: Some(PeerName {
                channel: huddle.into(),
                user: user.into(),
            }),
            ..Self::default()
        }
    }

    pub fn sticker(huddle: &str, user: &str, sticker: Option<&str>, at_ms: i64) -> Self {
        let field = |emoji: &str| PeerField {
            name: STICKER.into(),
            value: emoji.into(),
            at_ms,
        };
        Self {
            state: Some(PeerState {
                channel: huddle.into(),
                user: user.into(),
                fields: sticker.map(field).into_iter().collect(),
            }),
            ..Self::default()
        }
    }
}

impl PeerState {
    pub fn get_sticker(&self) -> Option<&str> {
        let field = self.fields.iter().find(|field| field.name == STICKER)?;
        (!field.value.is_empty()).then_some(field.value.as_str())
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn reads_both_forms_of_a_room() {
        // The first is what the socket sends, the second what `huddles/list` answers.
        let room = json!({
            "id": "R1", "channels": ["C1"], "created_by": "U1", "date_start": 1794526177, "date_end": 0,
            "has_ended": false, "participants": ["U1", "U2"], "participants_camera_on": ["U2"],
            "last_invite_status_by_user": {"U3": "pending", "U4": "declined"},
            "pending_invitees": {"U3": "pending"}, "thread_root_ts": "0000000000.000000",
        });
        let brief = json!({
            "call_id": "R1", "channel_id": "C1", "created_by": "U1", "start_date": 1794526177,
            "active_members": ["U1", "U2"], "pending_invitees": {"U3": "pending"},
            "thread_root_ts": "1794526178.065219",
        });
        let room = Huddle::from_json(&room).unwrap();
        let brief = Huddle::from_json(&brief).unwrap();
        assert_eq!(
            (&room.id, &room.channel, room.started),
            (&brief.id, &brief.channel, brief.started)
        );
        assert_eq!(room.people, brief.people);
        assert_eq!((room.thread, brief.thread.is_some()), (None, true));
        assert!(room.rings("U3") && brief.rings("U3"));
        assert!(!room.rings("U4") && !room.rings("U2"));
        assert!(room.is_open() && brief.is_open());
    }

    #[test]
    fn a_raised_hand_has_the_bytes_of_slacks_format() {
        // Written by hand from the field numbers of Slack's `PeerMessage`.
        let mut state = vec![0x0a, 2];
        state.extend(b"R1");
        state.extend([0x12, 2]);
        state.extend(b"U1");
        let mut field = vec![0x0a, 11];
        field.extend(b"stickyEmoji");
        field.extend([0x12, 11]);
        field.extend(b"raised_hand");
        field.extend([0x18, 5]);
        state.extend([0x1a, field.len() as u8]);
        state.extend(field);
        let mut bytes = vec![0x5a, state.len() as u8];
        bytes.extend(state);
        let peer = Peer::sticker("R1", "U1", Some("raised_hand"), 5);
        assert_eq!(peer.write(), bytes);
        let read = Peer::read(&bytes).unwrap().state.unwrap();
        assert_eq!(read.get_sticker(), Some("raised_hand"));
    }

    #[test]
    fn finds_the_user_of_an_attendee() {
        let user = |name: &str| attendee_user(name).map(|id| id.to_string());
        assert_eq!(user("T1-R123-U0ME").as_deref(), Some("U0ME"));
        assert_eq!(user("T1-R123-W0ME#content").as_deref(), Some("W0ME"));
        assert_eq!(user("T1-R123-"), None);
    }

    #[test]
    fn an_ended_room_is_closed_even_without_a_time() {
        let room = json!({"id": "R1", "channels": ["C1"], "has_ended": true});
        assert!(!Huddle::from_json(&room).unwrap().is_open());
    }
}
