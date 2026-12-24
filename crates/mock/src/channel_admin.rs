//! Who may do what in a channel: its managers, who posts, its tabs and its email address.

use std::collections::{BTreeMap, HashMap};

use serde_json::{Value, json};

use crate::seed::ME;
use crate::world::World;

type Params = HashMap<String, String>;

#[derive(Default)]
pub struct Admin {
    managers: BTreeMap<String, Vec<String>>,
    /// The settings of `channels.prefs.set`, by channel and name.
    prefs: BTreeMap<(String, String), Value>,
    emails: BTreeMap<String, String>,
}

/// Reads `type:admin,user:U1`.
fn people(value: &str) -> Value {
    let mut out = json!({"type": [], "user": []});
    for part in value.split(',') {
        if let Some((kind @ ("type" | "user"), id)) = part.split_once(':') {
            crate::lists::items(&mut out[kind]).push(json!(id));
        }
    }
    out
}

impl World {
    pub fn seed_admin(&mut self) {
        let managers = vec!["UADA".to_owned(), "UESME".to_owned()];
        self.admin.managers.insert("C0003SHIP".into(), managers);
        self.admin
            .managers
            .insert("C0004CODE".into(), vec![ME.into()]);
    }

    pub fn admin_call(&mut self, method: &str, params: &Params) -> Result<Value, &'static str> {
        let need = |key: &str| {
            let value = params.get(key).filter(|value| !value.is_empty());
            value.cloned().ok_or("invalid_arguments")
        };
        match method {
            "admin.roles.entity.listAssignments" => {
                let users = self.admin.managers.get(&need("entity_id")?);
                let role = users.map(|users| json!({"role_id": "Rl0A", "users": users}));
                Ok(json!({"role_assignments": Vec::from_iter(role)}))
            }
            "admin.roles.addMembers" | "admin.roles.removeMembers" => {
                let (channel, users) = (need("role_scopes")?, need("user_ids")?);
                let members = &self
                    .channels
                    .get(&channel)
                    .ok_or("no_valid_scopes")?
                    .members;
                let users: Vec<_> = users.split(',').map(str::to_owned).collect();
                if !users.iter().all(|user| members.contains(user)) {
                    return Err("no_valid_users");
                }
                let known = self.admin.managers.entry(channel).or_default();
                known.retain(|user| !users.contains(user));
                if method.ends_with("addMembers") {
                    known.extend(users);
                }
                Ok(json!({}))
            }
            "channels.prefs.get" => {
                let key = (need("channel_id")?, need("pref_name")?);
                let known = self.admin.prefs.get(&key).cloned();
                let value = known.unwrap_or_else(|| {
                    if key.1.starts_with("enable") {
                        json!({"enabled": true})
                    } else {
                        json!({"type": ["ra"], "user": []})
                    }
                });
                Ok(json!({"pref_value": value}))
            }
            "channels.prefs.set" => {
                let channel = need("channel_id")?;
                let prefs: Value =
                    serde_json::from_str(&need("prefs")?).map_err(|_| "invalid_arguments")?;
                for (name, value) in prefs.as_object().into_iter().flatten() {
                    let value = value.as_str().ok_or("invalid_arguments")?;
                    let value = match value {
                        "true" | "false" => json!({"enabled": value == "true"}),
                        value => people(value),
                    };
                    if name == "who_can_post" {
                        let state = self.channels.get_mut(&channel).ok_or("channel_not_found")?;
                        let open = value["type"][0] != "admin";
                        let named = value["user"]
                            .as_array()
                            .is_some_and(|all| all.contains(&json!(ME)));
                        state.info["is_read_only"] = json!(!open && !named);
                        state.info["properties"]["posting_restricted_to"] =
                            if open { Value::Null } else { value.clone() };
                    }
                    self.admin
                        .prefs
                        .insert((channel.clone(), name.clone()), value);
                }
                Ok(json!({"prefs": prefs}))
            }
            "conversations.setProperties" => {
                let channel = need("channel_id")?;
                let props: Value =
                    serde_json::from_str(&need("props")?).map_err(|_| "invalid_arguments")?;
                if props["who_can_manage_tabs"] == "managers"
                    && self.admin.managers.get(&channel).is_none_or(Vec::is_empty)
                {
                    return Err("no_channel_manager");
                }
                let state = self.channels.get_mut(&channel).ok_or("channel_not_found")?;
                for (name, value) in props.as_object().into_iter().flatten() {
                    state.info["properties"][name] = value.clone();
                }
                self.tabs_changed(&channel);
                Ok(json!({}))
            }
            "conversations.moveTab" => {
                let (channel, id) = (need("channel_id")?, need("id")?);
                let state = self.channels.get_mut(&channel).ok_or("channel_not_found")?;
                let key = if state.info["properties"]["tabz"].is_null() {
                    "tabs"
                } else {
                    "tabz"
                };
                let tabs = crate::lists::items(&mut state.info["properties"][key]);
                let at = tabs.iter().position(|tab| tab["id"] == id.as_str());
                let tab = tabs.remove(at.ok_or("invalid_arguments")?);
                let after = params.get("after");
                let to =
                    after.and_then(|after| tabs.iter().position(|tab| tab["id"] == after.as_str()));
                tabs.insert(to.map_or(0, |to| to + 1), tab);
                let tabs = tabs.clone();
                self.tabs_changed(&channel);
                Ok(json!({"tabz": tabs}))
            }
            "conversations.emailaddresses.info" => {
                let known = self.admin.emails.get(&need("conversation_id")?);
                let known = known.map(|address| json!({"address": address, "name": "email"}));
                Ok(json!({"conversation_email_addresses": Vec::from_iter(known)}))
            }
            "conversations.emailaddresses.create" => {
                let channel = need("conversation_id")?;
                let name =
                    self.channels.get(&channel).ok_or("channel_not_found")?.info["name"].clone();
                let address = format!(
                    "{}-aaaaq4xk2@taut-mock.slack.example",
                    name.as_str().unwrap_or("channel")
                );
                self.admin.emails.insert(channel, address.clone());
                Ok(json!({"conversation_email_address": {"address": address, "name": "email"}}))
            }
            _ => Err("unknown_method"),
        }
    }
}
