//! Makes the workspace a part of an Enterprise organization.
//!
//! The world stays as it is. This changes what goes in and out of the server: some people have an
//! ID that starts with `W`, everything names the organization, and there are two tokens, one for
//! the workspace and one for the organization. A method can refuse one of them.
//!
//! Slack's own client starts on this and does the acts of `scripts/slack-client/acts.mjs`. It
//! gives 116 methods and every lookup the token of the organization, and none is refused here.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value, json};

use crate::world::World;

pub const ORG: &str = "E0MOCK0001";
const NAME: &str = "Test Organization";

/// People report that these refuse the token of an organization: gammons/slk#563,
/// wee-slack#910 and slackdump#273.
const REPORTED: [&str; 3] = [
    "conversations.list",
    "conversations.members",
    "users.getPresence",
];

/// A guess: Slack's own client never names these methods, so nothing shows that they work with its
/// token in an organization.
const GUESSED: [&str; 17] = [
    "emoji.list",
    "reactions.get",
    "search.messages",
    "users.setPresence",
    "usergroups.list",
    "usergroups.users.list",
    "users.list",
    "users.conversations",
    "canvases.create",
    "canvases.edit",
    "canvases.access.set",
    "canvases.access.delete",
    "conversations.canvases.create",
    "slackLists.access.set",
    "slackLists.access.delete",
    "workflows.activity.list",
    "team.info",
];

/// Every method that can refuse the token of an organization.
pub fn refused() -> impl Iterator<Item = &'static str> {
    REPORTED.into_iter().chain(GUESSED)
}

/// People report that these refuse the token of a workspace in an organization (gammons/slk#563).
const NOT_FOR_WORKSPACES: [(&str, &str); 2] = [
    ("users.channelSections.list", "team_is_restricted"),
    ("client.userBoot", "not_an_enterprise"),
];

/// Channels that several workspaces of the organization share.
const SHARED: [&str; 3] = ["general", "random", "ship"];

pub struct Org {
    workspace: Value,
    /// The people whose ID starts with `W` for clients, by their ID in the world.
    moved: HashSet<String>,
}

impl Org {
    pub fn new(world: &World) -> Self {
        // New people in an organization still get an ID with `U`, so both kinds are here.
        let people = world.users.iter().filter(|(id, user)| {
            let early = id.as_bytes().get(1).is_some_and(|c| *c < b'N');
            user["is_bot"] != true && *id != "USLACKBOT" && early
        });
        Self {
            workspace: world.team["id"].clone(),
            moved: people.map(|(id, _)| id.clone()).collect(),
        }
    }

    /// Why a method does not take a token.
    pub fn refuses(
        &self,
        method: &str,
        whole: bool,
        params: &HashMap<String, String>,
    ) -> Option<&'static str> {
        if !whole {
            let mut all = NOT_FOR_WORKSPACES.iter();
            return all.find(|(name, _)| *name == method).map(|(_, code)| *code);
        }
        let has = |key: &str| params.contains_key(key);
        // Slack's client calls these three, but only with this parameter.
        let odd = match method {
            "conversations.info" => !has("return_app_home"),
            "dnd.info" => !has("user"),
            "team.info" => !has("teams") && !has("team"),
            _ => REPORTED.contains(&method) || GUESSED.contains(&method),
        };
        odd.then_some("enterprise_is_restricted")
    }

    /// The data of the page that Slack's client starts from.
    pub fn page(&self, user: &str) -> Value {
        json!({
            "team_id": self.workspace, "enterprise_id": ORG,
            "enterprise_api_token": format!("xoxc-mock-org-{user}"),
        })
    }

    /// Changes what a client sends into what the world knows.
    pub fn read(&self, text: &str) -> String {
        self.swap(text, 'W', 'U')
    }

    /// Changes what the world says into what a client gets.
    pub fn show(&self, value: &mut Value) {
        match value {
            Value::String(text) => *text = self.swap(text, 'U', 'W'),
            Value::Array(items) => items.iter_mut().for_each(|item| self.show(item)),
            Value::Object(fields) => {
                self.name_org(fields);
                let old = std::mem::take(fields);
                fields.extend(old.into_iter().map(|(name, mut value)| {
                    self.show(&mut value);
                    (self.swap(&name, 'U', 'W'), value)
                }));
            }
            _ => {}
        }
    }

    /// What the methods that tell a client where it is say to the token of the organization.
    pub fn whole(&self, method: &str, value: &mut Value) {
        match method {
            "client.init" => {
                let mut workspace = value["team"].take();
                workspace["enterprise_id"] = ORG.into();
                let mut org = workspace.clone();
                org["id"] = ORG.into();
                org["name"] = NAME.into();
                org["domain"] = "test-organization".into();
                value["team"] = org;
                value["workspaces"] = json!([workspace]);
                value["slack_route"] = format!("{ORG}:{ORG}").into();
            }
            "auth.test" => {
                value["team_id"] = ORG.into();
                value["team"] = NAME.into();
            }
            _ => {}
        }
        if method == "auth.test" {
            value["enterprise_id"] = ORG.into();
        }
    }

    fn name_org(&self, fields: &mut Map<String, Value>) {
        let id = fields.get("id").and_then(Value::as_str);
        let id = id.unwrap_or_default().to_owned();
        // The people of other companies are in no organization.
        let ours = fields.get("team_id") == Some(&self.workspace);
        if ours && fields.contains_key("profile") {
            let new = self.swap(&id, 'U', 'W');
            fields.insert(
                "enterprise_user".into(),
                json!({"id": new, "enterprise_id": ORG, "enterprise_name": NAME, "teams": [self.workspace]}),
            );
        } else if id.starts_with(['C', 'G']) && fields.contains_key("is_private") {
            let name = fields.get("name").and_then(Value::as_str);
            let shared = name.is_some_and(|name| SHARED.contains(&name));
            fields.insert("context_team_id".into(), self.workspace.clone());
            fields.insert("shared_team_ids".into(), json!([self.workspace]));
            if shared {
                fields.insert("is_shared".into(), true.into());
                fields.insert("is_org_shared".into(), true.into());
            }
        }
    }

    /// Changes the first letter of the IDs in a text, where the ID is a person's.
    fn swap(&self, text: &str, from: char, to: char) -> String {
        if !text.contains(from) {
            return text.to_owned();
        }
        let part = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit();
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while !rest.is_empty() {
            let end = rest.find(|c| !part(c)).unwrap_or(rest.len());
            let (word, more) = rest.split_at(end);
            match word.strip_prefix(from) {
                Some(tail) if self.moved.contains(&format!("U{tail}")) => {
                    out.push(to);
                    out.push_str(tail);
                }
                _ => out.push_str(word),
            }
            let gap = more.find(part).unwrap_or(more.len());
            out.push_str(&more[..gap]);
            rest = &more[gap..];
        }
        out
    }
}
