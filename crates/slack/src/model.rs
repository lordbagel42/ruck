//! Workspace data, decoded from Slack's JSON into the shape the UI reads.

use std::sync::Arc;

use rustc_hash::FxHashMap;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Value, json};

use crate::body::{self, Block, Body, Inline};
use crate::huddles::Huddle;
use crate::id::{Id, Ts};
use crate::report;

/// Reads a value and treats `null` and a wrong type as the default. Slack's responses mix both in.
fn lenient<'de, D: Deserializer<'de>, T: serde::de::DeserializeOwned + Default>(
    deserializer: D,
) -> Result<T, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(deserializer)?).unwrap_or_default())
}

/// Reads an array and skips the entries that do not decode.
pub(crate) fn decode_each<T: serde::de::DeserializeOwned>(value: Value) -> Vec<T> {
    match value {
        Value::Array(items) => items
            .into_iter()
            .filter_map(|item| {
                let decoded = serde_json::from_value(item).ok();
                if decoded.is_none() {
                    report::unread::<T>();
                }
                decoded
            })
            .collect(),
        _ => Vec::new(),
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Team {
    pub id: Id,
    pub name: String,
    pub domain: String,
    pub icon: Option<String>,
    /// The workspace does not want recorded messages of these kinds.
    #[serde(default)]
    pub no_audio_clips: bool,
    #[serde(default)]
    pub no_video_clips: bool,
    /// The workspace permits Slack's GIF search.
    #[serde(default)]
    pub gifs: bool,
    /// Whether people can take a workflow out as a file.
    pub exports_workflows: bool,
    /// The workspace shows who reports to whom.
    #[serde(default)]
    pub org_chart: bool,
    /// The user's own workspace, where this is an organization with several ones.
    #[serde(default)]
    pub workspace: Id,
}

/// The file of an earlier build can still have the names as people wrote them.
fn calm<'de, D: Deserializer<'de>>(from: D) -> Result<String, D::Error> {
    String::deserialize(from).map(body::calm)
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct User {
    pub id: Id,
    pub handle: String,
    #[serde(deserialize_with = "calm")]
    pub real_name: String,
    #[serde(deserialize_with = "calm")]
    pub display_name: String,
    #[serde(deserialize_with = "calm")]
    pub title: String,
    #[serde(deserialize_with = "calm")]
    pub pronouns: String,
    pub phone: String,
    pub email: String,
    #[serde(deserialize_with = "calm")]
    pub status_text: String,
    pub status_emoji: String,
    /// When Slack clears the status, in Unix seconds. 0 keeps it.
    #[serde(default)]
    pub status_until: i64,
    pub avatar: Option<String>,
    pub avatar_large: Option<String>,
    pub tz_label: String,
    pub tz_offset: i32,
    pub color: String,
    pub is_bot: bool,
    /// The app behind a bot user, where Slack says it.
    #[serde(default)]
    pub api_app_id: String,
    /// An app that people talk to as to a person.
    #[serde(default)]
    pub is_agent: bool,
    pub is_admin: bool,
    pub is_guest: bool,
    /// Has no account, and came with the link of a huddle.
    #[serde(default)]
    pub is_outsider: bool,
    pub deleted: bool,
    pub updated: i64,
    /// The company that the person works for, where Slack tells it.
    #[serde(default)]
    pub home: Id,
}

impl Team {
    pub fn from_json(value: &Value) -> Self {
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        // Slack draws letters where the workspace has no picture of its own.
        let own = value["icon"]["image_default"] != true;
        let icon = |size: &str| {
            value["icon"][size]
                .as_str()
                .filter(|_| own)
                .map(str::to_owned)
        };
        Self {
            id: Id::new(value["id"].as_str().unwrap_or_default()),
            name: text(&value["name"]),
            domain: text(&value["domain"]),
            icon: icon("image_132").or_else(|| icon("image_88")),
            no_audio_clips: value["prefs"]["allow_audio_clips"] == false,
            no_video_clips: value["prefs"]["allow_video_clips"] == false,
            gifs: value["prefs"]["allow_native_gif_picker"] == true,
            exports_workflows: value["prefs"]["allow_workflow_export"] == true,
            org_chart: value["prefs"]["atlas_profiles_access"] == "everyone"
                && value["prefs"]["atlas_org_charts_access"] == "everyone_except_guest_external",
            workspace: Id::default(),
        }
    }

    /// Where the user makes something that belongs to one workspace, such as a channel.
    pub fn workspace(&self) -> &Id {
        if self.workspace.is_empty() {
            &self.id
        } else {
            &self.workspace
        }
    }
}

/// Where Slack keeps the pictures of people.
pub(crate) const AVATARS: &str = "https://ca.slack-edge.com/";

impl User {
    /// Whether the person works for another company than `home`.
    pub fn is_from_outside(&self, home: &str) -> bool {
        !home.is_empty() && !self.home.is_empty() && *self.home != *home && !self.is_bot
    }

    /// The name Slack shows: the display name, or the real name where that is empty.
    pub fn name(&self) -> &str {
        [&self.display_name, &self.real_name, &self.handle]
            .into_iter()
            .find(|name| !name.is_empty())
            .map_or("Unknown", String::as_str)
    }

    /// The real name, for a reader who prefers those.
    pub fn full_name(&self) -> &str {
        if self.real_name.is_empty() {
            self.name()
        } else {
            &self.real_name
        }
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        let text = |value: &Value, key: &str| value[key].as_str().unwrap_or_default().to_owned();
        let some = |value: &Value, key: &str| {
            value[key]
                .as_str()
                .filter(|url| !url.is_empty())
                .map(str::to_owned)
        };
        let flag = |key: &str| value[key].as_bool().unwrap_or(false);
        let profile = &value["profile"];
        let or = |first: String, second: String| if first.is_empty() { second } else { first };
        let id = value["id"].as_str().filter(|id| !id.is_empty())?;
        let company = value["enterprise_user"]["enterprise_id"]
            .as_str()
            .or_else(|| value["team_id"].as_str());
        // Slack's directory sends only the hash of a picture, and its client makes the address.
        let own_team = profile["team"]
            .as_str()
            .filter(|_| flag("is_bot") || flag("is_app_user"));
        let picture = |size: &str| {
            let hash = some(profile, "avatar_hash")?;
            let team = own_team.or(company)?;
            Some(format!("{AVATARS}{team}-{id}-{hash}-{size}"))
        };
        Some(Self {
            id: Id::new(id),
            handle: text(value, "name"),
            real_name: body::calm(or(text(profile, "real_name"), text(value, "real_name"))),
            display_name: body::calm(text(profile, "display_name")),
            title: body::calm(text(profile, "title")),
            pronouns: body::calm(text(profile, "pronouns")),
            phone: text(profile, "phone"),
            email: text(profile, "email"),
            status_text: body::calm(body::unescape(&text(profile, "status_text"))),
            status_emoji: text(profile, "status_emoji").trim_matches(':').to_owned(),
            status_until: profile["status_expiration"].as_i64().unwrap_or(0),
            avatar: some(profile, "image_72")
                .or_else(|| some(profile, "image_48"))
                .or_else(|| picture("72")),
            avatar_large: some(profile, "image_512")
                .or_else(|| some(profile, "image_192"))
                .or_else(|| picture("512")),
            tz_label: text(value, "tz_label"),
            tz_offset: value["tz_offset"].as_i64().unwrap_or(0) as i32,
            color: text(value, "color"),
            is_bot: flag("is_bot") || value["id"] == "USLACKBOT",
            api_app_id: some(profile, "api_app_id")
                .or_else(|| some(&value["bot_profile"], "app_id"))
                .unwrap_or_default(),
            is_agent: value["agent_status"] == "consistently_an_agent",
            is_admin: flag("is_admin") || flag("is_owner"),
            is_guest: flag("is_restricted") || flag("is_ultra_restricted"),
            is_outsider: flag("is_restricted") && value["restricted_user_type"] == "external_guest",
            deleted: flag("deleted"),
            updated: value["updated"].as_i64().unwrap_or(0),
            home: Id::new(company.unwrap_or_default()),
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ChannelKind {
    #[default]
    Public,
    Private,
    Im,
    Mpim,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Channel {
    pub id: Id,
    pub kind: ChannelKind,
    /// Empty for a direct message, which takes its name from `user`.
    pub name: String,
    /// Somebody gave this group direct message its name. Slack makes up the others.
    #[serde(default)]
    pub is_named: bool,
    pub user: Option<Id>,
    /// The people in a group direct message, where Slack lists them.
    pub people: Vec<Id>,
    pub topic: String,
    pub purpose: String,
    pub creator: Option<Id>,
    pub created: i64,
    pub members: Option<u32>,
    pub is_member: bool,
    /// What the answer that this comes from does not say.
    #[serde(skip)]
    pub unsaid: Unsaid,
    pub is_archived: bool,
    pub is_shared: bool,
    /// People of other companies are in it.
    #[serde(default)]
    pub is_external: bool,
    /// The other companies in it.
    #[serde(default)]
    pub teams: Vec<Id>,
    /// Whether a direct message shows in the sidebar.
    pub is_open: bool,
    /// Only some members can post.
    pub is_read_only: bool,
    /// Holds the comments of a list or a huddle with outsiders, and is no place to go.
    #[serde(default)]
    pub is_hidden: bool,
    /// Exists only for a huddle that people without an account can join.
    #[serde(default)]
    pub is_huddle: bool,
    pub is_thread_only: bool,
    /// The channel's own canvas.
    #[serde(default)]
    pub canvas: Option<Id>,
    #[serde(default)]
    pub tabs: Vec<ChannelTab>,
    /// The triggers of the workflows that the channel features.
    #[serde(default)]
    pub workflows: Vec<String>,
    /// Only the channel's managers change its tabs.
    #[serde(default)]
    pub managed_tabs: bool,
    /// Everyone is in it, and nobody can leave or close it.
    #[serde(default)]
    pub is_general: bool,
    /// Who may post and who may reply, where Slack limits it.
    #[serde(default)]
    pub posting: Option<Limit>,
    #[serde(default)]
    pub replying: Option<Limit>,
    pub last_read: Ts,
    pub latest: Ts,
    pub has_unreads: bool,
    pub mentions: u32,
}

/// What an answer leaves out about a channel. The store then keeps what it knows, as Slack's client
/// does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Unsaid {
    pub is_member: bool,
    pub is_open: bool,
    kind: bool,
    name: bool,
    topic: bool,
    purpose: bool,
    is_archived: bool,
    /// Whether other organizations or workspaces have the channel too.
    shares: bool,
    is_read_only: bool,
    is_thread_only: bool,
    /// Tabs, workflows, and who may post.
    properties: bool,
}

/// The people a channel's managers let post.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Limit {
    /// `admin`, `org_admin`, `owner` or `regular`.
    pub roles: Vec<String>,
    pub users: Vec<Id>,
}

impl Limit {
    pub fn from_json(value: &Value) -> Option<Self> {
        value.is_object().then(|| {
            let roles = decode_each(value["role"].clone());
            Self {
                roles: if roles.is_empty() {
                    decode_each(value["type"].clone())
                } else {
                    roles
                },
                users: decode_each(value["user"].clone()),
            }
        })
    }
}

/// A tab at the top of a conversation, beside its messages.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelTab {
    pub id: String,
    pub kind: String,
    /// Empty where Slack uses the name of what the tab shows.
    pub label: String,
    pub file: Option<Id>,
}

impl ChannelTab {
    fn from_json(value: &Value) -> Option<Self> {
        let kind = value["type"].as_str()?;
        Some(Self {
            id: value["id"].as_str().unwrap_or(kind).to_owned(),
            kind: kind.to_owned(),
            label: value["label"].as_str().unwrap_or_default().to_owned(),
            file: value["data"]["file_id"].as_str().map(Id::new),
        })
    }
}

impl Channel {
    pub fn is_dm(&self) -> bool {
        matches!(self.kind, ChannelKind::Im | ChannelKind::Mpim)
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        let flag = |key: &str| value[key].as_bool().unwrap_or(false);
        let ts = |value: &Value| value.as_str().and_then(Ts::parse).unwrap_or_default();
        let id = value["id"].as_str().filter(|id| !id.is_empty())?;
        let kind = if flag("is_im") || id.starts_with('D') {
            ChannelKind::Im
        } else if flag("is_mpim") {
            ChannelKind::Mpim
        } else if flag("is_private") || flag("is_group") {
            ChannelKind::Private
        } else {
            ChannelKind::Public
        };
        let dm = matches!(kind, ChannelKind::Im | ChannelKind::Mpim);
        // The results of a search have only the text.
        let topic = |key: &str| {
            let text = value[key]["value"].as_str().or(value[key].as_str());
            body::unescape(text.unwrap_or_default())
        };
        let only_huddle = value["properties"]["huddles"]["is_huddle_channel"] == true;
        let unsaid = |keys: &[&str]| keys.iter().all(|key| value[*key].is_null());
        Some(Self {
            id: Id::new(id),
            kind,
            name: if only_huddle {
                "External huddle".to_owned()
            } else {
                value["name"].as_str().unwrap_or_default().to_owned()
            },
            is_named: value["properties"]["has_custom_mpdm_name"] == true,
            user: value["user"].as_str().map(Id::new),
            people: if kind == ChannelKind::Mpim {
                decode_each(value["members"].clone())
            } else {
                Vec::new()
            },
            topic: topic("topic"),
            purpose: topic("purpose"),
            creator: value["creator"].as_str().map(Id::new),
            created: value["created"].as_i64().unwrap_or(0),
            members: value["num_members"].as_u64().map(|count| count as u32),
            is_member: value["is_member"].as_bool().unwrap_or(dm),
            unsaid: Unsaid {
                is_member: !value["is_member"].is_boolean(),
                is_open: !value["is_open"].is_boolean(),
                kind: unsaid(&["is_channel", "is_group", "is_im", "is_mpim", "is_private"]),
                name: unsaid(&["name"]),
                topic: unsaid(&["topic"]),
                purpose: unsaid(&["purpose"]),
                is_archived: unsaid(&["is_archived"]),
                shares: unsaid(&["is_ext_shared", "is_org_shared", "is_shared"]),
                is_read_only: unsaid(&["is_read_only"]),
                is_thread_only: unsaid(&["is_thread_only"]),
                properties: !value["properties"].is_object(),
            },
            is_archived: flag("is_archived"),
            is_external: flag("is_ext_shared"),
            teams: decode_each(value["connected_team_ids"].clone()),
            is_shared: flag("is_ext_shared") || flag("is_org_shared") || flag("is_shared"),
            is_open: value["is_open"].as_bool().unwrap_or(true),
            is_read_only: flag("is_read_only"),
            is_hidden: flag("is_file") || flag("is_list") || only_huddle,
            is_huddle: only_huddle,
            is_thread_only: flag("is_thread_only"),
            canvas: value["properties"]["canvas"]["file_id"]
                .as_str()
                .map(Id::new),
            // Newer channels have all of their tabs in `tabz`.
            tabs: value["properties"]["tabz"]
                .as_array()
                .or(value["properties"]["tabs"].as_array())
                .into_iter()
                .flatten()
                .filter_map(ChannelTab::from_json)
                .collect(),
            workflows: value["properties"]["channel_workflows"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|one| Some(one["workflow_trigger_id"].as_str()?.to_owned()))
                .collect(),
            managed_tabs: value["properties"]["who_can_manage_tabs"] == "managers",
            is_general: flag("is_general"),
            posting: Limit::from_json(&value["properties"]["posting_restricted_to"]),
            replying: Limit::from_json(&value["properties"]["threads_restricted_to"]),
            last_read: ts(&value["last_read"]),
            latest: ts(&value["latest"]).max(ts(&value["latest"]["ts"])),
            has_unreads: value["unread_count_display"].as_u64().unwrap_or(0) > 0,
            mentions: value["mention_count"].as_u64().unwrap_or(0) as u32,
        })
    }

    /// Fills in from `known` what the answer left out.
    pub(crate) fn complete(&mut self, known: &Self) {
        let unsaid = std::mem::take(&mut self.unsaid);
        macro_rules! keep {
            ($unsaid:expr => $($field:ident),+) => {
                if $unsaid {
                    $(self.$field.clone_from(&known.$field);)+
                }
            };
        }
        keep!(unsaid.is_member => is_member);
        keep!(unsaid.is_open => is_open);
        keep!(unsaid.kind => kind);
        keep!(unsaid.name => name);
        keep!(unsaid.topic => topic);
        keep!(unsaid.purpose => purpose);
        keep!(unsaid.is_archived => is_archived);
        keep!(unsaid.shares => is_external, is_shared, teams);
        keep!(unsaid.is_read_only => is_read_only);
        keep!(unsaid.is_thread_only => is_thread_only);
        keep!(unsaid.properties => canvas, tabs, workflows, managed_tabs, posting, replying, is_huddle, is_named);
        keep!(self.user.is_none() => user);
        keep!(self.people.is_empty() => people);
        keep!(self.creator.is_none() => creator);
        keep!(self.created == 0 => created);
        keep!(self.members.is_none() => members);
        self.is_general |= known.is_general;
        self.is_hidden |= known.is_hidden;
    }
}

/// One conversation's read state from `client.counts`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Count {
    pub id: Id,
    pub last_read: Ts,
    pub latest: Ts,
    #[serde(deserialize_with = "lenient")]
    pub mention_count: u32,
    #[serde(deserialize_with = "lenient")]
    pub has_unreads: bool,
}

/// A group of conversations in the sidebar.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Section {
    pub id: String,
    /// Slack's type: `standard`, `channels`, `direct_messages`, `stars`, `slack_connect`…
    pub kind: String,
    pub name: String,
    pub emoji: String,
    pub channels: Vec<Id>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reaction {
    pub name: String,
    pub count: u32,
    /// Slack may send fewer users than `count`.
    #[serde(default)]
    pub users: Vec<Id>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct File {
    pub id: Id,
    #[serde(deserialize_with = "lenient")]
    pub name: String,
    #[serde(deserialize_with = "lenient")]
    pub title: String,
    /// What the picture shows, for people who cannot see it.
    #[serde(deserialize_with = "lenient", rename = "alt_txt")]
    pub description: String,
    #[serde(deserialize_with = "lenient")]
    pub mimetype: String,
    #[serde(deserialize_with = "lenient")]
    pub filetype: String,
    #[serde(deserialize_with = "lenient")]
    pub pretty_type: String,
    #[serde(deserialize_with = "lenient")]
    pub size: u64,
    #[serde(deserialize_with = "lenient")]
    pub mode: String,
    /// Who shared it first.
    #[serde(deserialize_with = "lenient")]
    pub user: Id,
    /// Why the user cannot see it, in Slack's words.
    #[serde(deserialize_with = "lenient")]
    pub file_access: String,
    #[serde(deserialize_with = "lenient")]
    pub url_private: String,
    #[serde(deserialize_with = "lenient")]
    pub permalink: String,
    #[serde(deserialize_with = "lenient")]
    pub thumb_720: String,
    #[serde(deserialize_with = "lenient")]
    pub thumb_480: String,
    #[serde(deserialize_with = "lenient")]
    pub thumb_360: String,
    #[serde(deserialize_with = "lenient")]
    pub original_w: u32,
    #[serde(deserialize_with = "lenient")]
    pub original_h: u32,
    /// The first page of a document.
    #[serde(deserialize_with = "lenient")]
    pub thumb_pdf: String,
    #[serde(deserialize_with = "lenient")]
    pub thumb_pdf_w: u32,
    #[serde(deserialize_with = "lenient")]
    pub thumb_pdf_h: u32,
    /// A frame of a video.
    #[serde(deserialize_with = "lenient")]
    pub thumb_video: String,
    #[serde(deserialize_with = "lenient")]
    pub thumb_video_w: u32,
    #[serde(deserialize_with = "lenient")]
    pub thumb_video_h: u32,
    #[serde(deserialize_with = "lenient")]
    pub duration_ms: u64,
    /// A version of a recording that every player reads.
    #[serde(deserialize_with = "lenient")]
    pub mp4: String,
    #[serde(deserialize_with = "lenient")]
    pub aac: String,
    /// The loudness of a voice clip over time, up to 100.
    #[serde(deserialize_with = "lenient")]
    pub audio_wave_samples: Vec<f32>,
    /// `slack_audio` and `slack_video` are clips recorded in Slack.
    #[serde(deserialize_with = "lenient")]
    pub subtype: String,
    #[serde(deserialize_with = "lenient")]
    pub transcription: Transcription,
    /// The address of the words with their times.
    #[serde(deserialize_with = "lenient")]
    pub vtt: String,
    /// The first lines of a text snippet.
    #[serde(deserialize_with = "lenient")]
    pub preview: String,
    #[serde(deserialize_with = "lenient")]
    pub lines: u32,
    /// How many lines `preview` leaves out.
    #[serde(deserialize_with = "lenient")]
    pub lines_more: u32,
    /// An email leaves out the end of `preview`, which is HTML.
    #[serde(deserialize_with = "lenient")]
    pub has_more: bool,
    #[serde(deserialize_with = "lenient")]
    pub preview_plain_text: String,
    /// When it was sent, in Unix seconds.
    #[serde(deserialize_with = "lenient")]
    pub timestamp: i64,
    #[serde(deserialize_with = "lenient")]
    pub from: Vec<Address>,
    #[serde(deserialize_with = "lenient")]
    pub to: Vec<Address>,
    #[serde(deserialize_with = "lenient")]
    pub cc: Vec<Address>,
    /// What came with an email.
    #[serde(deserialize_with = "lenient")]
    pub attachments: Vec<Enclosed>,
}

/// Who sent or got an email.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Address {
    #[serde(deserialize_with = "lenient")]
    pub name: String,
    #[serde(deserialize_with = "lenient")]
    pub address: String,
}

/// A file of an email.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Enclosed {
    #[serde(deserialize_with = "lenient")]
    pub filename: String,
    #[serde(deserialize_with = "lenient")]
    pub mimetype: String,
    #[serde(deserialize_with = "lenient")]
    pub size: u64,
    #[serde(deserialize_with = "lenient")]
    pub url: String,
}

/// The words of a voice or video clip.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Transcription {
    pub status: String,
    pub preview: TranscriptPreview,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TranscriptPreview {
    pub content: String,
    pub has_more: bool,
}

impl File {
    pub fn is_image(&self) -> bool {
        self.mimetype.starts_with("image/") && !self.url_private.is_empty()
    }

    pub fn is_video(&self) -> bool {
        self.mimetype.starts_with("video/") && self.subtype != "slack_audio"
    }

    pub fn is_audio(&self) -> bool {
        self.mimetype.starts_with("audio/") || self.subtype == "slack_audio"
    }

    /// The width and the height of a video. Slack leaves out the first pair for some of them.
    pub fn video_size(&self) -> [u32; 2] {
        let sizes = [
            [self.original_w, self.original_h],
            [self.thumb_video_w, self.thumb_video_h],
        ];
        let known = sizes
            .into_iter()
            .find(|[wide, high]| *wide > 0 && *high > 0);
        known.unwrap_or([480, 270])
    }

    /// Text that Slack shows in the message.
    pub fn is_snippet(&self) -> bool {
        self.mode == "snippet"
            || (self.mimetype.starts_with("text/") && !self.preview.is_empty() && !self.is_email())
    }

    /// An email that somebody sent to the address of a channel or forwarded to Slack.
    pub fn is_email(&self) -> bool {
        self.mode == "email"
    }

    pub fn is_deleted(&self) -> bool {
        self.mode == "tombstone"
    }

    /// Why there is nothing to show or to load.
    pub fn trouble(&self) -> Option<&'static str> {
        let is = |what: &str| self.mode == what || self.file_access == what;
        if self.is_deleted() || is("file_deleted") {
            Some("This file was deleted.")
        } else if is("hidden_by_limit") {
            Some("This file is hidden, because the workspace is over its limit.")
        } else if is("access_denied") || is("not_visible") {
            Some("You don’t have access to this file.")
        } else if is("not_found") || is("file_not_found") {
            Some("This file could not be found.")
        } else if self.url_private.is_empty()
            && self.permalink.is_empty()
            && self.label().is_empty()
        {
            Some("This file can’t be displayed.")
        } else {
            None
        }
    }

    /// The smallest picture that still looks sharp in a message.
    pub fn picture_url(&self) -> &str {
        // A thumbnail of a GIF does not move.
        if self.mimetype == "image/gif" {
            return &self.url_private;
        }
        [&self.thumb_720, &self.thumb_480, &self.thumb_360]
            .into_iter()
            .find(|url| !url.is_empty())
            .unwrap_or(&self.url_private)
    }

    /// What a screen reader says for a picture.
    pub fn spoken(&self) -> &str {
        if self.description.is_empty() {
            self.label()
        } else {
            &self.description
        }
    }

    pub fn label(&self) -> &str {
        if self.title.is_empty() {
            &self.name
        } else {
            &self.title
        }
    }
}

/// A small table entry of an app's attachment.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Field {
    pub title: String,
    pub text: Body,
    /// Two of these stand side by side.
    pub is_short: bool,
}

/// One line of a Work Object's fields.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkField {
    pub label: String,
    pub body: Body,
    pub image: Option<body::Picture>,
}

/// The preview of an app's Work Object: a task, file or other entity.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkObject {
    pub title: String,
    pub subtitle: String,
    pub product: String,
    pub icon: Option<body::Picture>,
    pub fields: Vec<WorkField>,
    pub url: Option<String>,
    /// When the entity last changed, in Unix seconds.
    pub updated: Option<i64>,
}

/// A link preview or a legacy bot attachment.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Attachment {
    /// Its number in the message, for removing it.
    pub id: u32,
    pub color: Option<String>,
    pub author: Option<String>,
    pub author_icon: Option<String>,
    pub title: Option<String>,
    pub title_link: Option<String>,
    pub from_url: Option<String>,
    /// The address of a music player that the link offers.
    pub player: Option<String>,
    /// Stands above the attachment.
    pub pretext: Body,
    pub body: Body,
    pub fields: Vec<Field>,
    pub image: Option<body::Picture>,
    /// The size of the picture's file.
    #[serde(default)]
    pub image_bytes: u64,
    pub thumb: Option<String>,
    pub footer: Option<String>,
    pub footer_icon: Option<String>,
    /// When what it tells happened, in Unix seconds.
    pub footer_time: Option<i64>,
    pub author_link: Option<String>,
    /// The address that somebody wrote, where Slack looked at the page itself.
    #[serde(default)]
    pub original_url: Option<String>,
    /// The site, and its picture.
    #[serde(default)]
    pub service: Option<String>,
    #[serde(default)]
    pub service_icon: Option<String>,
    /// Who made the page, and their other name.
    #[serde(default)]
    pub by: Option<String>,
    #[serde(default)]
    pub by_sub: Option<String>,
    /// The page has a video that plays in it.
    #[serde(default)]
    pub is_video: bool,
    /// An app wrote it.
    #[serde(default)]
    pub by_app: bool,
    /// An app made it out of blocks.
    #[serde(default)]
    pub is_built: bool,
    /// The buttons and lists of older apps.
    #[serde(default)]
    pub actions: Vec<body::Control>,
    /// Set where the attachment quotes a Slack message.
    pub quoted_user: Option<Id>,
    pub quoted_channel: Option<Id>,
    pub quoted_ts: Option<Ts>,
    /// The quoted message is a reply, or began a thread.
    #[serde(default)]
    pub is_reply: bool,
    #[serde(default)]
    pub is_root: bool,
    /// Files of the quoted message.
    pub files: Vec<File>,
    /// An app's Work Object preview.
    pub work_object: Option<WorkObject>,
}

impl Attachment {
    /// The fields in lines: two short ones side by side, or one long one.
    pub fn field_rows(&self) -> impl Iterator<Item = &[Field]> {
        let mut pairs = false;
        self.fields.chunk_by(move |a, b| {
            pairs = !pairs && a.is_short && b.is_short;
            pairs
        })
    }

    pub fn from_json(value: &Value) -> Self {
        let some = |key: &str| {
            value[key]
                .as_str()
                .filter(|text| !text.is_empty())
                .map(body::unescape)
        };
        let blocks = match value["message_blocks"].as_array() {
            Some(quoted) => quoted
                .first()
                .map_or(&Value::Null, |first| &first["message"]["blocks"]),
            None => &value["blocks"],
        };
        let mut content = body::parse(blocks, value["text"].as_str().unwrap_or_default());
        let pretext = body::mrkdwn(value["pretext"].as_str().unwrap_or_default());
        // Slack writes this one where an app gave nothing for old clients.
        let fallback = some("fallback").filter(|text| text != "[no preview available]");
        let shows = [
            "title",
            "author_name",
            "service_name",
            "image_url",
            "thumb_url",
            "footer",
        ];
        let lists = ["fields", "actions", "files"];
        let is_empty = content.is_empty()
            && pretext.is_empty()
            && shows.iter().all(|key| some(key).is_none())
            && lists.iter().all(|key| value[*key][0].is_null());
        if let Some(fallback) = fallback.filter(|_| is_empty) {
            content = body::mrkdwn(&fallback);
        }
        let size = |key: &str| body::whole(&value[key]).unwrap_or(0).clamp(0, 20_000) as u32;
        Self {
            id: size("id"),
            color: some("color"),
            author: some("author_name").or_else(|| some("service_name")),
            author_icon: some("author_icon").or_else(|| some("service_icon")),
            title: some("title"),
            title_link: some("title_link"),
            from_url: some("from_url").or_else(|| some("original_url")),
            player: some("audio_html").and_then(|html| {
                let (_, source) = html.split_once("src=\"")?;
                Some(body::unescape(source.split('"').next()?))
            }),
            pretext,
            body: content,
            fields: value["fields"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|field| {
                    let title = field["title"].as_str().unwrap_or_default();
                    let text = match &field["value"] {
                        Value::String(text) => text.clone(),
                        Value::Null => String::new(),
                        other => other.to_string(),
                    };
                    Field {
                        title: body::unescape(title),
                        text: body::mrkdwn(&text),
                        is_short: field["short"] == true,
                    }
                })
                .collect(),
            image: some("image_url").map(|url| body::Picture {
                url,
                alt: some("fallback").unwrap_or_default(),
                width: size("image_width"),
                height: size("image_height"),
            }),
            image_bytes: value["image_bytes"].as_u64().unwrap_or(0),
            thumb: some("thumb_url"),
            footer: some("footer"),
            footer_icon: some("footer_icon"),
            footer_time: body::whole(&value["ts"]).filter(|secs| *secs > 0),
            author_link: some("author_link"),
            original_url: some("original_url"),
            service: some("service_name"),
            service_icon: some("service_icon"),
            by: some("author_name"),
            by_sub: some("author_subname"),
            is_video: some("video_html").is_some(),
            by_app: some("bot_id").is_some(),
            is_built: value["blocks"]
                .as_array()
                .is_some_and(|blocks| !blocks.is_empty()),
            actions: body::Control::of_attachment(value),
            quoted_user: some("author_id")
                .filter(|_| value["is_msg_unfurl"] == true)
                .map(Id::from),
            quoted_channel: some("channel_id").map(Id::from),
            quoted_ts: value["ts"].as_str().and_then(Ts::parse),
            is_reply: value["is_reply_unfurl"] == true,
            is_root: value["is_thread_root_unfurl"] == true,
            files: decode_each(value["files"].clone()),
            work_object: work_object(&value["work_object_entity"]),
        }
    }
}

fn image_of(value: &Value) -> Option<body::Picture> {
    let url = value["image_url"]
        .as_str()
        .or_else(|| value["slack_file"]["url"].as_str())?;
    let dim = |key: &str| body::whole(&value[key]).unwrap_or(0).clamp(0, 20_000) as u32;
    Some(body::Picture {
        url: url.to_owned(),
        alt: value["alt_text"].as_str().unwrap_or_default().to_owned(),
        width: dim("image_width"),
        height: dim("image_height"),
    })
}

fn work_object(value: &Value) -> Option<WorkObject> {
    if !value.is_object() {
        return None;
    }
    let layout = &value["layouts"]["expanded"];
    let words = |key: &str| layout[key]["text"].as_str().unwrap_or_default().to_owned();
    let fields = layout["fields"]["elements"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|field| {
            let rich = &field["rich_text"];
            let text = field["text"].as_str().unwrap_or_default();
            let body = if rich.is_object() {
                body::parse(&Value::Array(vec![rich.clone()]), text)
            } else {
                body::mrkdwn(text)
            };
            WorkField {
                label: field["label"].as_str().unwrap_or_default().to_owned(),
                body,
                image: field["image"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find_map(image_of),
            }
        })
        .collect();
    let icon =
        image_of(&layout["product_icon"]).or_else(|| image_of(&value["app_icons"]["image_36"]));
    Some(WorkObject {
        title: words("title"),
        subtitle: words("subtitle"),
        product: value["product_name"]
            .as_str()
            .or_else(|| value["app_name"].as_str())
            .unwrap_or_default()
            .to_owned(),
        icon,
        fields,
        url: value["external_url"]
            .as_str()
            .filter(|url| !url.is_empty())
            .map(str::to_owned),
        updated: value["layouts"]["expanded"]["updated_at"]
            .as_i64()
            .filter(|secs| *secs > 0),
    })
}

/// Where a message this client sent has got to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Delivery {
    #[default]
    Sent,
    Sending,
    Failed,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Message {
    pub ts: Ts,
    /// The root of the thread this message is in. A root names itself.
    pub thread_ts: Option<Ts>,
    pub user: Option<Id>,
    pub bot_id: Option<Id>,
    pub app_id: Option<String>,
    /// The name of the app that posted, where Slack says.
    pub app_name: Option<String>,
    /// A workflow of Slack's own builder posted it.
    #[serde(default)]
    pub is_workflow: bool,
    /// A name and picture that replace the author's.
    pub username: Option<String>,
    pub icon_url: Option<String>,
    pub icon_emoji: Option<String>,
    pub subtype: Option<String>,
    /// Who brought the author into the conversation, for a message that says so.
    pub inviter: Option<Id>,
    /// The text as Slack sent it, in mrkdwn.
    pub text: String,
    pub body: Body,
    pub files: Vec<File>,
    pub attachments: Vec<Attachment>,
    pub reactions: Vec<Reaction>,
    pub reply_count: u32,
    pub reply_users: Vec<Id>,
    pub latest_reply: Option<Ts>,
    pub subscribed: bool,
    pub last_read: Option<Ts>,
    pub edited: Option<Ts>,
    /// Who pinned it to the conversation.
    pub pinned_by: Option<Id>,
    /// The user keeps it for later.
    pub saved: bool,
    /// When the user wants to do it, in Unix seconds. Only a to-do has this.
    #[serde(default)]
    pub due: Option<i64>,
    /// When the user kept it. A to-do without a time of its own is due then.
    #[serde(default)]
    pub kept_at: Option<i64>,
    /// Moderators stopped the replies to it.
    #[serde(default)]
    pub locked: bool,
    /// Only the reader can see it.
    pub ephemeral: bool,
    pub client_msg_id: Option<String>,
    /// What the app that posted attached for programs, as JSON.
    pub metadata: Option<String>,
    /// The huddle that this message is about.
    #[serde(default)]
    pub huddle: Option<Arc<Huddle>>,
    pub delivery: Delivery,
    /// Grows on every change, so a cache keyed by it never goes stale. Not from Slack.
    #[serde(skip)]
    pub revision: u64,
}

impl Message {
    pub fn is_thread_root(&self) -> bool {
        self.thread_ts == Some(self.ts) || (self.thread_ts.is_none() && self.reply_count > 0)
    }

    /// Whether the text has a part like this, outside of code.
    pub fn has(&self, part: impl Fn(&Inline) -> bool) -> bool {
        self.body.iter().any(|block| match block {
            Block::Text(parts) | Block::Quote(parts) | Block::Heading { items: parts, .. } => {
                parts.iter().any(&part)
            }
            Block::List { items, .. } => items.iter().flatten().any(&part),
            _ => false,
        })
    }

    /// Whether Slack has it. Every message of others has.
    pub fn is_sent(&self) -> bool {
        self.delivery == Delivery::Sent
    }

    pub fn is_reply(&self) -> bool {
        self.thread_ts.is_some_and(|root| root != self.ts)
    }

    /// Whether the message also shows in the channel.
    pub fn is_broadcast(&self) -> bool {
        self.subtype.as_deref() == Some("thread_broadcast")
    }

    /// Joins, topic changes and other lines Slack writes itself.
    pub fn is_system(&self) -> bool {
        self.subtype.as_deref().is_some_and(is_system)
    }

    pub fn is_deleted(&self) -> bool {
        self.subtype.as_deref() == Some("tombstone")
    }

    /// What Slack's client writes for a line of Slack itself. The server writes the author, too,
    /// who already stands above the line.
    fn system_text(value: &Value, subtype: &str) -> Option<String> {
        let part = |key: &str| value[key].as_str().filter(|text| !text.is_empty());
        let set = |what: &str, key: &str| match part(key) {
            Some(new) => format!("set the channel {what}: {new}"),
            None => format!("cleared the channel {what}"),
        };
        Some(match subtype {
            "channel_topic" | "group_topic" if value["topic"].is_string() => set("topic", "topic"),
            "channel_purpose" | "group_purpose" if value["purpose"].is_string() => {
                set("description", "purpose")
            }
            "channel_name" | "group_name" => match (part("old_name"), part("name")) {
                (Some(old), Some(new)) => format!("renamed the channel from “{old}” to “{new}”."),
                (None, Some(new)) => format!("named the conversation “{new}”"),
                (Some(old), None) => format!("removed the conversation name “{old}”"),
                (None, None) => return None,
            },
            "channel_archive" | "group_archive" => "archived this channel. The contents will \
                still be browsable and available in search."
                .to_owned(),
            "channel_unarchive" | "group_unarchive" => "unarchived this channel".to_owned(),
            "canvas_open_by_default" => {
                "changed the default visibility setting for the channel canvas.".to_owned()
            }
            "canvas_editing_permissions_changed" => {
                "changed editing permissions for the channel canvas.".to_owned()
            }
            "retention_threshold" => "Due to the retention policies of an organization in this \
                channel, all their messages and files from before this date have been deleted."
                .to_owned(),
            _ => {
                let after = part("text")?
                    .strip_prefix("<@")?
                    .strip_prefix(part("user")?)?;
                let words = after.split_once('>')?.1.trim_start();
                words.strip_prefix("has ").unwrap_or(words).to_owned()
            }
        })
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        let some = |key: &str| {
            value[key]
                .as_str()
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
        };
        let ts = |key: &str| value[key].as_str().and_then(Ts::parse);
        let has = |key: &str| value[key].as_array().is_some_and(|items| !items.is_empty());
        let text = value["text"].as_str().unwrap_or_default();
        let subtype = value["subtype"]
            .as_str()
            .filter(|subtype| is_system(subtype));
        let own = subtype.and_then(|subtype| Self::system_text(value, subtype));
        let mut content = match own {
            Some(own) if value["blocks"][0].is_null() => body::mrkdwn(&own),
            _ => body::parse(&value["blocks"], text),
        };
        let files: Vec<File> = decode_each(value["files"].clone());
        if some("subtype").as_deref() == Some("me_message") {
            italicize(&mut content);
        }
        Some(Self {
            ts: ts("ts")?,
            thread_ts: ts("thread_ts"),
            user: some("user").map(Id::from),
            bot_id: some("bot_id").map(Id::from),
            app_id: some("app_id"),
            metadata: value["metadata"]
                .is_object()
                .then(|| value["metadata"].to_string()),
            huddle: Huddle::from_json(&value["room"]).map(Arc::new),
            app_name: value["bot_profile"]["name"].as_str().map(str::to_owned),
            is_workflow: value["bot_profile"]["is_workflow_bot"] == true,
            username: some("username"),
            icon_url: ["image_72", "image_64", "image_48", "image_36"]
                .iter()
                .find_map(|size| {
                    value["icons"][*size]
                        .as_str()
                        .or_else(|| value["bot_profile"]["icons"][*size].as_str())
                })
                .map(str::to_owned),
            icon_emoji: value["icons"]["emoji"]
                .as_str()
                .map(|name| name.trim_matches(':').to_owned()),
            subtype: some("subtype"),
            inviter: value["inviter"].as_str().map(Id::new),
            text: text.to_owned(),
            body: content,
            files,
            attachments: value["attachments"]
                .as_array()
                .into_iter()
                .flatten()
                .map(Attachment::from_json)
                .collect(),
            reactions: decode_each(value["reactions"].clone()),
            reply_count: value["reply_count"].as_u64().unwrap_or(0) as u32,
            reply_users: decode_each(value["reply_users"].clone()),
            latest_reply: ts("latest_reply"),
            locked: value["is_locked"] == true,
            subscribed: value["subscribed"].as_bool().unwrap_or(false),
            last_read: ts("last_read"),
            edited: value["edited"]["ts"].as_str().and_then(Ts::parse),
            pinned_by: value["pinned_info"]["pinned_by"]
                .as_str()
                .or_else(|| has("pinned_to").then_some(""))
                .map(Id::new),
            saved: is_saved(&value["saved"]) || value["is_starred"] == true,
            // Slack writes 1 for "no time".
            due: value["saved"]["date_due"]
                .as_i64()
                .filter(|due| *due > 1 && is_saved(&value["saved"])),
            kept_at: value["saved"]["date_created"].as_i64(),
            ephemeral: value["is_ephemeral"].as_bool().unwrap_or(false),
            client_msg_id: some("client_msg_id"),
            delivery: Delivery::Sent,
            revision: 0,
        })
    }

    pub fn list_from_json(value: &Value) -> Vec<Arc<Self>> {
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|message| {
                let decoded = Self::from_json(message).map(Arc::new);
                if decoded.is_none() {
                    report::unread::<Self>();
                }
                decoded
            })
            .collect()
    }
}

fn is_system(subtype: &str) -> bool {
    let of_people = [
        "",
        "bot_message",
        "thread_broadcast",
        "me_message",
        "file_share",
        "file_comment",
        "reminder_add",
        "assistant_app_thread",
        "huddle_thread",
        "tombstone",
        "slackbot_response",
    ];
    !of_people.contains(&subtype)
}

/// Whether an entry of "Later" is still to do.
fn is_saved(saved: &Value) -> bool {
    saved.is_object()
        && saved["is_archived"] != true
        && saved["date_completed"].as_i64().unwrap_or(0) == 0
}

fn italicize(content: &mut Body) {
    for block in content {
        if let Block::Text(items) = block {
            for item in items {
                if let body::Inline::Text(_, style) = item {
                    *style = style.with(body::Style::ITALIC);
                }
            }
        }
    }
}

/// A thread in the Threads view.
#[derive(Clone, Debug)]
pub struct ThreadPreview {
    pub channel: Id,
    pub root: Arc<Message>,
    pub replies: Vec<Arc<Message>>,
    pub unread: u32,
}

#[derive(Clone, Debug)]
pub struct SearchHit {
    pub channel: Id,
    pub channel_name: String,
    pub message: Arc<Message>,
}

/// A group of people that a message can mention, such as `@design`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Usergroup {
    pub id: Id,
    pub handle: String,
    pub name: String,
    #[serde(default)]
    pub about: String,
    pub count: u32,
    /// The channels that its people come into by themselves.
    #[serde(default)]
    pub channels: Vec<Id>,
    /// The people in it, when Slack sends them with it.
    #[serde(default)]
    pub members: Vec<Id>,
}

impl Usergroup {
    pub fn from_json(value: &Value) -> Option<Self> {
        let text = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
        let count = &value["user_count"];
        // Slack sends the count as a string or as a number.
        let count = count.as_u64().or_else(|| count.as_str()?.parse().ok());
        Some(Self {
            id: Id::new(value["id"].as_str()?),
            handle: text("handle"),
            name: text("name"),
            about: text("description"),
            count: count.unwrap_or(0) as u32,
            channels: ["channels", "groups"]
                .iter()
                .filter_map(|kind| value["prefs"][*kind].as_array())
                .flatten()
                .filter_map(|id| Some(Id::new(id.as_str()?)))
                .collect(),
            members: value["users"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|id| id.as_str().map(Id::new))
                .collect(),
        })
        .filter(|group| !group.handle.is_empty() && value["date_delete"].as_u64().unwrap_or(0) == 0)
    }
}

/// A window or a home of an app.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct View {
    pub id: String,
    /// The window that opened first, where several lie over each other.
    pub root: String,
    pub app_id: String,
    pub bot_id: String,
    /// `modal` or `home`.
    pub kind: String,
    pub title: String,
    /// The label of the button that sends it. Without one there is nothing to send.
    pub submit: Option<String>,
    pub close: Option<String>,
    /// The app wants to hear when the user closes it.
    pub tell_close: bool,
    /// Closing it closes the windows under it too.
    pub clears: bool,
    pub body: Body,
}

impl View {
    pub fn from_json(value: &Value) -> Option<Self> {
        let text = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
        let label = |key: &str| {
            let label = body::label(&value[key]);
            (!label.is_empty()).then_some(label)
        };
        Some(Self {
            id: value["id"].as_str()?.to_owned(),
            root: text("root_view_id"),
            app_id: text("app_id"),
            bot_id: text("bot_id"),
            kind: text("type"),
            title: label("title").unwrap_or_default(),
            submit: label("submit"),
            close: label("close"),
            tell_close: value["notify_on_close"] == true,
            clears: value["clear_on_close"] == true,
            body: body::parse(&value["blocks"], ""),
        })
    }
}

/// A shortcut that an app adds, for a message or for anywhere.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AppAction {
    pub id: String,
    pub app_id: String,
    pub app_name: String,
    pub name: String,
    pub description: String,
    /// The address of the app's picture.
    pub icon: String,
    /// It acts on a message.
    pub on_message: bool,
}

/// A slash command.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Command {
    /// With its slash.
    pub name: String,
    pub description: String,
    /// What to write after it.
    pub usage: String,
    /// The app that owns it. Empty for Slack's own.
    pub app: String,
}

/// What a message carries besides its text and the files that are new to Slack.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Extras {
    /// Files that Slack has, such as canvases, and what the readers may do with each one. An
    /// empty name leaves that as it is.
    pub files: Vec<(Id, String)>,
    /// GIFs, in the form that Slack takes and gives.
    pub attachments: Vec<Value>,
}

impl Extras {
    pub fn is_empty(&self) -> bool {
        self.files.is_empty() && self.attachments.is_empty()
    }

    /// Whether they look the same to a reader. Slack may add its own marks to what it gets.
    pub fn is_like(&self, other: &Self) -> bool {
        let gifs = |extras: &Self| -> Vec<Value> {
            let gifs = extras.attachments.iter();
            gifs.map(|gif| gif["blocks"][0]["image_url"].clone())
                .collect()
        };
        self.files == other.files && gifs(self) == gifs(other)
    }

    /// The permissions, in the form that Slack takes.
    pub(crate) fn grants(&self) -> String {
        let given = self.files.iter().filter(|(_, level)| !level.is_empty());
        let given = given.map(|(id, level)| json!({"grant": level, "file_id": id}));
        Value::from_iter(given).to_string()
    }
}

/// A message that is not sent. Slack keeps it for all of the user's devices.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Draft {
    /// Empty until Slack knows it.
    pub id: String,
    /// Empty where the user did not say who gets it.
    pub channel: Id,
    pub thread: Option<Ts>,
    /// Also show the reply in the channel.
    pub broadcast: bool,
    pub body: Body,
    /// When Slack sends it, in Unix seconds. 0 for a plain draft.
    pub at: i64,
    /// It waits beside the message box, as after "Save as draft". Slack shows only one draft of a
    /// conversation in the box, on all devices.
    pub loose: bool,
    pub extras: Extras,
    /// When Slack last took a change, in seconds.
    pub updated: String,
}

impl Draft {
    /// Whether another version of it says the same.
    pub fn says(&self, other: &Self) -> bool {
        self.updated == other.updated
            || self.body == other.body && self.extras.is_like(&other.extras)
    }

    pub fn from_json(value: &Value) -> Option<Self> {
        let to = &value["destinations"][0];
        let gone = value["is_deleted"] == true || value["is_sent"] == true;
        let id = value["id"].as_str().filter(|_| !gone)?;
        Some(Self {
            id: id.to_owned(),
            channel: Id::new(to["channel_id"].as_str().unwrap_or_default()),
            thread: to["thread_ts"].as_str().and_then(Ts::parse),
            broadcast: to["broadcast"] == true,
            body: body::parse(&value["blocks"], ""),
            at: value["date_scheduled"].as_i64().unwrap_or(0),
            loose: value["is_from_composer"] == true,
            extras: Extras {
                files: (value["file_ids"].as_array().into_iter().flatten())
                    .filter_map(Value::as_str)
                    .map(|id| {
                        let mut grants = value["file_permissions"].as_array().into_iter().flatten();
                        let level = grants.rfind(|one| one["file_id"] == id);
                        let level = level.and_then(|one| one["grant"].as_str());
                        (Id::new(id), level.unwrap_or_default().to_owned())
                    })
                    .collect(),
                attachments: value["attachments"].as_array().cloned().unwrap_or_default(),
            },
            updated: value["last_updated_ts"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        })
    }
}

/// The settings that differ from the ones for all conversations, by Slack's names.
pub type ChannelPrefs = FxHashMap<Id, serde_json::Map<String, Value>>;

/// What is unread in all threads together.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ThreadsState {
    pub unread: bool,
    pub mentions: u32,
    /// How many unread threads each conversation has, where Slack tells.
    pub by_channel: Option<FxHashMap<Id, u32>>,
}

impl ThreadsState {
    pub fn from_json(value: &Value) -> Option<Self> {
        Some(Self {
            unread: value["has_unreads"].as_bool()?,
            mentions: value["mention_count"].as_u64().unwrap_or(0) as u32,
            by_channel: value["unread_count_by_channel"].as_object().map(|counts| {
                let counts = counts.iter();
                let counts = counts.map(|(id, count)| (Id::new(id), count.as_u64().unwrap_or(0)));
                counts
                    .filter(|(_, count)| *count > 0)
                    .map(|(id, count)| (id, count as u32))
                    .collect()
            }),
        })
    }
}

/// Everything a session starts with.
#[derive(Clone, Debug, Default)]
pub struct Boot {
    pub me: Id,
    pub team: Team,
    /// The user set themselves to away.
    pub is_away: bool,
    /// The user is an admin of the workspace, which Slack keeps in `team_user` of `users.info`.
    pub workspace_admin: bool,
    pub channels: Vec<Channel>,
    pub users: Vec<User>,
    /// `None` where the answer has none, as when Slack could not read them.
    pub sections: Option<Vec<Section>>,
    pub muted: Vec<Id>,
    /// The user's notification settings for single conversations, by Slack's names.
    pub channel_prefs: ChannelPrefs,
    /// `None` where Slack did not answer.
    pub counts: Option<Vec<Count>>,
    pub threads: Option<ThreadsState>,
    /// 0 for the yellow skin, or Slack's 2 to 6.
    pub skin_tone: u8,
    /// The user's settings in Slack, by Slack's names, with the ones for all notifications.
    pub settings: serde_json::Map<String, Value>,
}

/// The settings of the user's account that decide how messages show. [`Store::pref`] has the rest.
///
/// [`Store::pref`]: crate::store::Store::pref
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Prefs {
    /// Times read `21:41`.
    pub hours_24: bool,
    /// A channel opens at the first new message, and not at the newest one.
    pub start_at_oldest: bool,
    /// A channel counts as read once it is open, also where the reader did not see all of it.
    pub read_at_once: bool,
    /// A message of only emoji shows them large.
    pub jumbo_emoji: bool,
    /// Emoji show as `:name:`.
    pub plain_emoji: bool,
    /// Messages show on one line without photos.
    pub compact: bool,
    /// People go by their full names.
    pub full_names: bool,
    /// A colour such as `#e01e5a` has a sample beside it.
    pub color_samples: bool,
    pub underline_links: bool,
    /// Pictures and files that people sent are open.
    pub show_files: bool,
    /// Pictures and videos from linked websites show.
    pub show_linked_media: bool,
    /// Pictures from linked websites show where they are larger than 20 MB.
    pub show_large_media: bool,
    /// Long addresses show only their start and end.
    pub short_links: bool,
    /// Linked websites have a preview in text.
    pub show_previews: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self {
            hours_24: false,
            start_at_oldest: false,
            read_at_once: false,
            jumbo_emoji: true,
            plain_emoji: false,
            compact: false,
            full_names: false,
            color_samples: true,
            underline_links: false,
            show_files: true,
            show_linked_media: true,
            show_large_media: false,
            short_links: true,
            show_previews: true,
        }
    }
}

impl Prefs {
    /// Takes a setting under Slack's name for it.
    pub fn set(&mut self, name: &str, value: &Value) {
        let text = value.as_str().unwrap_or_default();
        let on = *value == true || *value == 1 || text == "true" || text == "1";
        match name {
            "time24" => self.hours_24 = on,
            "start_scroll_at_oldest" => self.start_at_oldest = on,
            "jumbomoji" => self.jumbo_emoji = on,
            "mark_msgs_read_immediately" => self.read_at_once = on,
            "emoji_mode" => self.plain_emoji = text == "as_text",
            "messages_theme" => self.compact = text == "dense",
            "display_real_names_override" => self.full_names = on,
            "hide_hex_swatch" => self.color_samples = !on,
            "underline_links" => self.underline_links = on,
            "expand_internal_inline_imgs" => self.show_files = on,
            "expand_inline_imgs" => self.show_linked_media = on,
            "obey_inline_img_limit" => self.show_large_media = !on,
            "disable_link_truncation" => self.short_links = !on,
            "expand_non_media_attachments" => self.show_previews = on,
            _ => {}
        }
    }
}

/// Custom emoji: a picture URL, or `alias:other`.
pub type CustomEmoji = FxHashMap<String, String>;

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_message_survives_missing_and_odd_fields() {
        let message = Message::from_json(&json!({
            "ts": "1712345678.123456", "user": "U1", "text": "hi",
            "reactions": [{"name": "wave", "count": 3, "users": ["U2"]}, {"bad": true}],
            "files": [{"id": "F1", "size": null, "name": "a.png", "mimetype": "image/png", "url_private": "u"}],
            "attachments": null, "edited": {"ts": "1712345679.000000"},
        }))
        .unwrap();
        assert_eq!(message.reactions.len(), 1);
        assert_eq!(message.files[0].size, 0);
        assert!(message.files[0].is_image());
        assert_eq!(message.ts.to_string(), "1712345678.123456");
        assert_eq!(message.edited.unwrap().secs(), 1_712_345_679);
    }

    #[test]
    fn a_work_object_attachment_reads_its_layout() {
        let attachment = Attachment::from_json(&json!({
            "id": 1, "title": "Fallback", "is_app_unfurl": true,
            "work_object_entity": {
                "external_url": "https://example.com/tasks/1", "product_name": "Taskbox",
                "app_icons": {"image_36": {"image_url": "https://example.com/icon.png", "image_width": 36, "image_height": 36}},
                "layouts": {"expanded": {
                    "title": {"text": "Ship the preview"}, "subtitle": {"text": "Open task"},
                    "fields": {"type": "fields", "elements": [
                        {"type": "field", "label": "Status", "field_type": "rich_text", "text": "In progress"},
                        {"type": "field", "label": "Cover", "field_type": "image", "image": [{"type": "image", "image_url": "https://example.com/cover.png", "alt_text": "Cover", "image_width": 4, "image_height": 3}]}
                    ]},
                    "updated_at": 1760000000
                }}
            }
        }));
        let work = attachment.work_object.expect("a work object");
        assert_eq!(work.title, "Ship the preview");
        assert_eq!(work.subtitle, "Open task");
        assert_eq!(work.product, "Taskbox");
        assert_eq!(work.url.as_deref(), Some("https://example.com/tasks/1"));
        assert_eq!(work.icon.unwrap().url, "https://example.com/icon.png");
        assert_eq!(work.updated, Some(1_760_000_000));
        assert_eq!(work.fields.len(), 2);
        assert_eq!(work.fields[0].label, "Status");
        assert_eq!(work.fields[0].body, body::mrkdwn("In progress"));
        assert_eq!(
            work.fields[1].image.as_ref().unwrap().url,
            "https://example.com/cover.png"
        );
    }

    #[test]
    fn marks_on_a_name_stay_near_its_line() {
        let wild = format!("Z{}oe\u{301}", "\u{35a}".repeat(200));
        let profile =
            json!({"display_name": wild, "real_name": "Zoé Ngọc", "title": wild, "pronouns": wild});
        let user = User::from_json(&json!({"id": "U1", "profile": profile})).unwrap();
        let calm = "Z\u{35a}\u{35a}\u{35a}oe\u{301}";
        assert_eq!((user.name(), &*user.title), (calm, calm));
        assert_eq!(user.pronouns, calm);
        assert_eq!(user.real_name, "Zoé Ngọc");
        let kept = json!({"id": "U1", "display_name": wild, "pronouns": wild});
        let cached = serde_json::from_value::<User>(kept).unwrap();
        assert_eq!(cached.name(), calm);
        assert_eq!(cached.pronouns, calm);
    }

    #[test]
    fn user_names_prefer_the_display_name() {
        let user = |display: &str| {
            User::from_json(&json!({"id": "U1", "name": "sam", "profile": {"real_name": "Sam R", "display_name": display}}))
                .unwrap()
        };
        assert_eq!(user("sammy").name(), "sammy");
        assert_eq!(user("").name(), "Sam R");
    }
}
