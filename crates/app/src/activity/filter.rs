//! What a tab of the Activity page holds: the filters, and the views that the user made of them.

use serde_json::{Value, json};
use taut_slack::Id;

use super::item::Item;
use crate::icons::Icon;
use crate::state::State;

/// What can happen to the user, as the filters name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Direct,
    You,
    Everyone,
    Group,
    Keyword,
    Threads,
    Posts,
    Reactions,
    Invitations,
    Apps,
    Reminders,
}

/// A line of the filters, and what it stands for.
pub struct Choice {
    pub label: &'static str,
    pub icon: Icon,
    pub kinds: &'static [Kind],
    /// The choices under it.
    pub parts: &'static [(&'static str, Kind)],
}

const fn choice(label: &'static str, icon: Icon, kinds: &'static [Kind]) -> Choice {
    Choice {
        label,
        icon,
        kinds,
        parts: &[],
    }
}

pub const CHOICES: [Choice; 8] = [
    choice("DMs", Icon::Dms, &[Kind::Direct]),
    Choice {
        parts: &[
            ("@you", Kind::You),
            ("@channel", Kind::Everyone),
            ("@user-group", Kind::Group),
            ("keyword", Kind::Keyword),
        ],
        ..choice(
            "Mentions",
            Icon::Mention,
            &[Kind::You, Kind::Everyone, Kind::Group, Kind::Keyword],
        )
    },
    choice("Threads", Icon::Thread, &[Kind::Threads]),
    choice(
        "Channels set to \"all new posts\"",
        Icon::Hash,
        &[Kind::Posts],
    ),
    choice("Reactions", Icon::Smile, &[Kind::Reactions]),
    choice("Invitations", Icon::Send, &[Kind::Invitations]),
    choice("Apps", Icon::Apps, &[Kind::Apps]),
    choice("Reminders", Icon::Reminder, &[Kind::Reminders]),
];

/// Everything, in the words of Slack's client. It names some of them twice.
const ALL: &str = "at_user,at_user_group,at_channel,at_everyone,keyword,list_record_assigned,\
     list_user_mentioned,list_todo_notification,list_approval_request,list_approval_reviewed,\
     unjoined_channel_mention,code_review_requested,at_user,unjoined_channel_mention,\
     code_review_requested,at_channel,at_everyone,at_user_group,keyword,thread_v2,\
     message_reaction,bot_dm_bundle,dm,prejoin_dm_welcome_party_alert,internal_channel_invite,\
     external_channel_invite,external_dm_invite,quietly_added_to_channel,channel,saved_reminder,\
     list_record_edited";

/// News about lists and approvals. They come with all mentions together, and with no part of them.
const LISTS: [&str; 5] = [
    "list_record_assigned",
    "list_user_mentioned",
    "list_todo_notification",
    "list_approval_request",
    "list_approval_reviewed",
];

impl Kind {
    /// Slack's names for it.
    fn types(self) -> &'static [&'static str] {
        match self {
            Self::Direct => &["dm", "prejoin_dm_welcome_party_alert"],
            Self::You => &[
                "at_user",
                "unjoined_channel_mention",
                "code_review_requested",
            ],
            Self::Everyone => &["at_channel", "at_everyone"],
            Self::Group => &["at_user_group"],
            Self::Keyword => &["keyword"],
            Self::Threads => &["thread_v2"],
            Self::Posts => &["channel"],
            Self::Reactions => &["message_reaction"],
            Self::Invitations => &[
                "internal_channel_invite",
                "external_channel_invite",
                "external_dm_invite",
                "quietly_added_to_channel",
            ],
            Self::Apps => &["bot_dm_bundle"],
            Self::Reminders => &["saved_reminder"],
        }
    }

    fn of(name: &str) -> Option<Self> {
        let all = CHOICES.iter().flat_map(|choice| choice.kinds);
        let mut all = all.copied();
        // Older names for the same.
        let name = match name {
            "mpdm" => "dm",
            "thread_reply" => "thread_v2",
            name => name,
        };
        all.find(|kind| kind.types().contains(&name))
    }
}

/// Who made it happen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum From {
    #[default]
    Everyone,
    People,
    Apps,
}

impl From {
    pub const ALL: [Self; 3] = [Self::Everyone, Self::People, Self::Apps];

    pub fn label(self) -> &'static str {
        match self {
            Self::Everyone => "People, apps, and agents",
            Self::People => "People only",
            Self::Apps => "Apps and agents only",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    /// Nothing here means everything.
    pub kinds: Vec<Kind>,
    pub unread: bool,
    pub vip: bool,
    pub cleared: bool,
    pub from: From,
    pub channels: Vec<Id>,
    /// Sections of the sidebar.
    pub sections: Vec<String>,
}

impl Filter {
    pub fn from_json(value: &Value) -> Self {
        let on = |key: &str| value[key] == true;
        let list = |key: &str| {
            let list = value[key].as_array().into_iter().flatten();
            list.filter_map(Value::as_str).map(str::to_owned)
        };
        let mut kinds = Vec::new();
        for kind in list("entry_types").filter_map(|name| Kind::of(&name)) {
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
        Self {
            kinds,
            unread: on("unread_only"),
            vip: on("priority_only"),
            cleared: on("archive_only"),
            from: match (on("exclude_automations"), on("automations_only")) {
                (true, _) => From::People,
                (_, true) => From::Apps,
                _ => From::Everyone,
            },
            channels: list("channel_ids").map(|id| Id::new(&id)).collect(),
            sections: list("channel_section_ids").collect(),
        }
    }

    pub fn has(&self, kinds: &[Kind]) -> bool {
        kinds.iter().all(|kind| self.kinds.contains(kind))
    }

    /// Turns all of these on, or off where all of them are on.
    pub fn turn(&mut self, kinds: &[Kind]) {
        let on = self.has(kinds);
        self.kinds.retain(|kind| !kinds.contains(kind));
        if !on {
            self.kinds.extend(kinds);
        }
    }

    fn types(&self) -> Vec<&'static str> {
        let mentions = CHOICES[1].kinds;
        let mut out = Vec::new();
        for choice in &CHOICES {
            for kind in choice.kinds.iter().filter(|kind| self.kinds.contains(kind)) {
                out.extend(kind.types());
            }
            if choice.kinds == mentions && self.has(mentions) {
                out.extend(LISTS);
            }
        }
        out
    }

    /// How many filters are on, for the number on the button. The button for unread items is
    /// beside it.
    pub fn count(&self) -> usize {
        let whole = |choice: &&Choice| choice.kinds.iter().any(|kind| self.kinds.contains(kind));
        CHOICES.iter().filter(whole).count()
            + usize::from(self.vip)
            + usize::from(self.cleared)
            + usize::from(self.from != From::Everyone)
            + usize::from(!self.channels.is_empty() || !self.sections.is_empty())
    }

    /// The parameters that ask Slack for a page of it.
    pub fn params(&self, cursor: Option<&str>, hidden: &[&str]) -> Vec<(&'static str, String)> {
        let on = |on: bool| on.to_string();
        let types = if self.kinds.is_empty() {
            let mut all: Vec<&str> = ALL.split(',').collect();
            all.retain(|kind| !hidden.contains(kind));
            all.join(",")
        } else {
            self.types().join(",")
        };
        let mut out = vec![
            ("limit", "20".into()),
            ("types", types),
            ("mode", "chrono_v1".into()),
        ];
        out.extend(cursor.map(|cursor| ("cursor", cursor.to_owned())));
        out.extend([
            ("archive_only", on(self.cleared)),
            ("unread_only", on(self.unread)),
            ("priority_only", on(self.vip)),
            ("only_salesforce_channels", on(false)),
            ("exclude_automations", on(self.from == From::People)),
            ("automations_only", on(self.from == From::Apps)),
            ("is_activity_inbox", on(true)),
        ]);
        if !self.channels.is_empty() {
            let ids: Vec<&str> = self.channels.iter().map(|id| &**id).collect();
            out.push(("channel_ids", ids.join(",")));
        }
        if !self.sections.is_empty() {
            out.push(("channel_section_ids", self.sections.join(",")));
        }
        out
    }

    /// Whether something that just happened belongs in the list, as Slack decides it.
    pub fn fits(&self, s: &State, item: &Item) -> bool {
        let store = s.store();
        let wanted = self.kinds.is_empty()
            || self.types().contains(&item.kind.as_str())
            || Kind::of(&item.kind).is_some_and(|kind| self.kinds.contains(&kind));
        let user = item
            .message
            .as_ref()
            .and_then(|message| message.user.clone());
        let section = |id: &str| self.sections.iter().any(|one| one == id);
        let anywhere = self.channels.is_empty() && self.sections.is_empty();
        wanted
            && self.cleared == item.cleared
            && (!self.unread || item.unread)
            && (!self.vip || user.is_some_and(|user| crate::profile::is_vip(s, &user)))
            && (self.from != From::People || !item.by_app)
            && (self.from != From::Apps || item.by_app)
            && (anywhere
                || self.channels.contains(&item.channel)
                || store.section_id(&item.channel).is_some_and(section))
    }

    /// What a view of the user keeps of it.
    pub fn json(&self) -> Value {
        let mut out = json!({});
        if !self.kinds.is_empty() {
            out["entry_types"] = json!(self.types());
        }
        if !self.channels.is_empty() {
            let ids: Vec<&str> = self.channels.iter().map(|id| &**id).collect();
            out["channel_ids"] = json!(ids);
        }
        if !self.sections.is_empty() {
            out["channel_section_ids"] = json!(self.sections);
        }
        let marks = [
            ("archive_only", self.cleared),
            ("unread_only", self.unread),
            ("priority_only", self.vip),
            ("exclude_automations", self.from == From::People),
            ("automations_only", self.from == From::Apps),
        ];
        for (key, _) in marks.into_iter().filter(|(_, on)| *on) {
            out[key] = json!(true);
        }
        out
    }
}

/// A tab of the page.
#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub id: String,
    pub name: String,
    pub emoji: String,
    /// Slack's name for one that everybody has, or `custom`.
    pub kind: String,
    /// What Slack keeps, and what the user changed since.
    pub saved: Filter,
    pub now: Filter,
}

impl View {
    pub fn from_json(value: &Value) -> Option<Self> {
        let text = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
        let saved = Filter::from_json(&value["filters"]);
        Some(Self {
            id: value["id"].as_str()?.to_owned(),
            name: text("name"),
            emoji: text("emoji").trim_matches(':').to_owned(),
            kind: text("view_type"),
            now: saved.clone(),
            saved,
        })
    }

    /// The one that is here before Slack answers.
    pub fn all() -> Self {
        Self {
            id: "all".into(),
            name: "All".into(),
            emoji: String::new(),
            kind: "all".into(),
            saved: Filter::default(),
            now: Filter::default(),
        }
    }

    pub fn is_custom(&self) -> bool {
        self.kind == "custom"
    }

    pub fn icon(&self) -> Option<Icon> {
        match self.kind.as_str() {
            "all" => return None,
            "dms" => return Some(Icon::Dms),
            "mentions" => return Some(Icon::Mention),
            "threads" => return Some(Icon::Thread),
            _ => {}
        }
        let whole = CHOICES.iter().find(|choice| {
            choice.kinds.len() == self.saved.kinds.len() && self.saved.has(choice.kinds)
        });
        Some(match whole {
            Some(choice) => choice.icon,
            None if self.saved.kinds.is_empty() && self.saved.unread => Icon::Unread,
            None if !self.saved.sections.is_empty() => Icon::Section,
            None => Icon::Filter,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_view_goes_to_slack_and_back() {
        let mut filter = Filter {
            unread: true,
            from: From::Apps,
            channels: vec!["C1".into()],
            sections: vec!["L1".into()],
            ..Filter::default()
        };
        filter.turn(CHOICES[1].kinds);
        filter.turn(&[Kind::Reactions]);
        assert!(filter.has(CHOICES[1].kinds));
        let json = filter.json();
        assert_eq!(json["automations_only"], true);
        assert!(json.get("priority_only").is_none());
        let types = json["entry_types"].as_array().expect("the types");
        assert!(types.contains(&json!("list_user_mentioned")));
        let mut back = Filter::from_json(&json);
        back.kinds.sort_by_key(|kind| *kind as u8);
        filter.kinds.sort_by_key(|kind| *kind as u8);
        assert_eq!(back, filter);
    }

    #[test]
    fn a_part_of_the_mentions_leaves_lists_out() {
        let mut filter = Filter::default();
        filter.turn(CHOICES[1].kinds);
        filter.turn(&[Kind::Keyword]);
        let types = filter.types();
        assert!(types.contains(&"at_user") && !types.contains(&"keyword"));
        assert!(!types.contains(&"list_user_mentioned"));
        assert_eq!(filter.count(), 1);
        // All of it again, and then none.
        filter.turn(CHOICES[1].kinds);
        assert!(filter.has(CHOICES[1].kinds));
        filter.turn(CHOICES[1].kinds);
        assert!(filter.kinds.is_empty());
    }
}
