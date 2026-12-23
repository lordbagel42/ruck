//! Two apps that answer: Deploy Bot, with a window, a home and shortcuts, and Simple Poll.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde_json::{Map, Value, json};

use crate::world::{Audience, World, micros};

type Params = HashMap<String, String>;
type Answer = Result<Value, &'static str>;

#[derive(Default)]
pub struct Apps {
    /// The windows and homes that are open, by ID.
    views: BTreeMap<String, Value>,
    /// Who voted for what: the message, the answer and the voter.
    votes: BTreeSet<(String, usize, String)>,
    /// What people sent to the apps, for tests.
    pub heard: Vec<Value>,
    /// The user's accounts at other services that they removed.
    removed: BTreeSet<String>,
    next: u32,
}

fn plain(text: &str) -> Value {
    json!({"type": "plain_text", "text": text, "emoji": true})
}

fn choice(text: &str) -> Value {
    json!({"text": plain(text), "value": text.to_lowercase().replace(' ', "-")})
}

fn choices(texts: &[&str]) -> Value {
    texts.iter().map(|text| choice(text)).collect()
}

/// A message with every kind of control.
pub fn controls() -> Value {
    json!({"user": "UDEPLOY", "bot_id": "BDEPLOY", "app_id": "ADEPLOY", "bot_profile": {"id": "BDEPLOY", "name": "Deploy Bot", "app_id": "ADEPLOY"}, "text": "The weekly release is ready", "blocks": [
        {"type": "header", "block_id": "title", "text": plain("The weekly release is ready")},
        {"type": "section", "block_id": "where", "text": {"type": "mrkdwn", "text": "Where should it go first? *Staging* is free now."},
         "accessory": {"type": "static_select", "action_id": "place", "placeholder": plain("Choose a place"), "options": choices(&["Staging", "Production", "Preview"])}},
        {"type": "section", "block_id": "day", "text": {"type": "mrkdwn", "text": "Pick a day for the release."},
         "accessory": {"type": "datepicker", "action_id": "date", "initial_date": "2026-12-24", "placeholder": plain("Select a date")}},
        {"type": "section", "block_id": "menu", "text": {"type": "mrkdwn", "text": "Build 1042 took 6 minutes."},
         "accessory": {"type": "overflow", "action_id": "overflow", "options": choices(&["Show the log", "Build again", "Remove"])}},
        {"type": "section", "block_id": "checks", "text": {"type": "mrkdwn", "text": "*Before you start*"},
         "accessory": {"type": "checkboxes", "action_id": "done", "initial_options": [choice("Tests pass")], "options": [choice("Tests pass"),
            {"text": {"type": "mrkdwn", "text": "Notes are *written*"}, "description": {"type": "mrkdwn", "text": "In the `CHANGELOG`"}, "value": "notes"}]}},
        {"type": "section", "block_id": "speed", "text": {"type": "mrkdwn", "text": "*How fast*"},
         "accessory": {"type": "radio_buttons", "action_id": "speed", "initial_option": choice("Slowly"), "options": choices(&["Slowly", "At once"])}},
        {"type": "actions", "block_id": "do", "elements": [
            {"type": "button", "action_id": "deploy", "style": "primary", "text": plain("Deploy"), "value": "1042"},
            {"type": "button", "action_id": "form", "text": plain("Change the plan"), "value": "1042"},
            {"type": "button", "action_id": "stop", "style": "danger", "text": plain("Stop"), "value": "1042",
             "confirm": {"title": plain("Stop the release?"), "text": {"type": "mrkdwn", "text": "Nobody gets *build 1042* this week."}, "confirm": plain("Stop it"), "deny": plain("Keep it"), "style": "danger"}},
            {"type": "users_select", "action_id": "reviewer", "placeholder": plain("Choose a reviewer")},
            {"type": "timepicker", "action_id": "time", "initial_time": "09:30", "placeholder": plain("Select a time")}]},
        {"type": "context", "block_id": "last", "elements": [{"type": "mrkdwn", "text": "Nobody answered yet"}]}]})
}

/// A message with the controls that apps used before there were blocks.
pub fn old_controls() -> Value {
    let option = |text: &str| json!({"text": text, "value": text.to_lowercase()});
    json!({"user": "UDEPLOY", "bot_id": "BDEPLOY", "app_id": "ADEPLOY", "bot_profile": {"id": "BDEPLOY", "name": "Deploy Bot", "app_id": "ADEPLOY"}, "text": "Someone needs your answer", "attachments": [
        {"id": 1, "color": "3AA3E3", "callback_id": "quota", "title": "More disk for the build machine", "text": "Bram asks for *200 GB*.", "mrkdwn_in": ["text"], "fallback": "More disk", "fields": [{"title": "Now", "value": "500 GB", "short": true}, {"title": "Then", "value": "700 GB", "short": true}], "actions": [
            {"id": "1", "name": "answer", "text": "Approve", "type": "button", "value": "approve", "style": "primary"},
            {"id": "2", "name": "answer", "text": "Reject", "type": "button", "value": "reject", "style": "danger", "confirm": {"title": "Reject it?", "text": "Bram hears about it.", "ok_text": "Reject", "dismiss_text": "Go back"}},
            {"id": "3", "name": "later", "text": "Ask me later…", "type": "select", "data_source": "static", "options": [option("Tomorrow"), option("Friday")]}]}]})
}

fn form(text: &str) -> Value {
    let input = |id: &str, label: &str, hint: &str, optional: bool, element: Value| {
        let mut out = json!({"type": "input", "block_id": id, "label": plain(label), "optional": optional, "element": element});
        if !hint.is_empty() {
            out["hint"] = plain(hint);
        }
        out
    };
    json!({"type": "modal", "app_id": "ADEPLOY", "bot_id": "BDEPLOY", "callback_id": "deploy", "title": plain("Plan a release"), "submit": plain("Deploy"), "close": plain("Cancel"), "notify_on_close": false, "blocks": [
        {"type": "section", "block_id": "intro", "text": {"type": "mrkdwn", "text": "This changes what everybody sees on <https://example.com|the site>."}},
        input("service", "Service", "The name in the build list.", false, json!({"type": "plain_text_input", "action_id": "value", "initial_value": text, "placeholder": plain("web")})),
        input("place", "Place", "", false, json!({"type": "static_select", "action_id": "value", "placeholder": plain("Choose a place"), "option_groups": [
            {"label": plain("Safe"), "options": choices(&["Staging", "Preview"])}, {"label": plain("Live"), "options": choices(&["Production", "Canary"])}]})),
        input("people", "Tell these people", "", true, json!({"type": "multi_users_select", "action_id": "value", "initial_users": ["UADA"], "placeholder": plain("Choose people")})),
        input("channel", "Post the result in", "", true, json!({"type": "conversations_select", "action_id": "value", "placeholder": plain("Choose a conversation")})),
        input("day", "Day", "", true, json!({"type": "datepicker", "action_id": "value", "placeholder": plain("Select a date")})),
        input("parts", "Parts", "", true, json!({"type": "checkboxes", "action_id": "value", "options": choices(&["Pages", "Pictures", "Database"])})),
        input("speed", "Speed", "", true, json!({"type": "radio_buttons", "action_id": "value", "initial_option": choice("Slowly"), "options": choices(&["Slowly", "At once"])})),
        input("notes", "Notes", "", true, json!({"type": "plain_text_input", "action_id": "value", "multiline": true, "placeholder": plain("What changed?")}))]})
}

/// The app that speaks for people who do not want to be named.
const OWL: &str = "A0C5L27PB9P";

fn owl(action: &str, on: &Value) -> Value {
    let input = |id: &str, label: &str| {
        json!({"type": "input", "block_id": id, "label": plain(label),
            "element": {"type": "plain_text_input", "action_id": id, "multiline": id == "text"}})
    };
    json!({"type": "modal", "app_id": OWL, "bot_id": "BOWL", "callback_id": action, "private_metadata": on.to_string(),
        "title": plain("Owl"), "submit": plain("Send"), "close": plain("Cancel"),
        "blocks": [input("key", "Your key"), input("text", "What to say")]})
}

fn home() -> Value {
    json!({"type": "home", "app_id": "ADEPLOY", "bot_id": "BDEPLOY", "callback_id": "home", "blocks": [
        {"type": "header", "block_id": "title", "text": plain("Your services")},
        {"type": "section", "block_id": "web", "text": {"type": "mrkdwn", "text": "*web*\nBuild 1042 is on staging since this morning."},
         "accessory": {"type": "button", "action_id": "form", "text": plain("Deploy"), "style": "primary", "value": "web"}},
        {"type": "divider", "block_id": "line"},
        {"type": "section", "block_id": "api", "text": {"type": "mrkdwn", "text": "*api*\nBuild 881 is on production."},
         "accessory": {"type": "button", "action_id": "form", "text": plain("Deploy"), "value": "api"}},
        {"type": "actions", "block_id": "filter", "elements": [
            {"type": "static_select", "action_id": "place", "initial_option": choice("Staging"), "options": choices(&["Staging", "Production"])},
            {"type": "button", "action_id": "refresh", "text": plain("Refresh"), "value": "home"}]},
        {"type": "context", "block_id": "last", "elements": [{"type": "mrkdwn", "text": "Deploy Bot looks for new builds every minute."}]}]})
}

/// The blocks of a poll: the question and each answer with its voters.
fn poll(question: &str, answers: &[String], votes: &[Vec<String>]) -> Value {
    let mut blocks = vec![
        json!({"type": "section", "block_id": "question", "text": {"type": "mrkdwn", "text": format!("*{question}*")}}),
    ];
    for (at, answer) in answers.iter().enumerate() {
        let people = &votes[at];
        let who: Vec<String> = people.iter().map(|id| format!("<@{id}>")).collect();
        let count = if people.is_empty() {
            String::new()
        } else {
            format!("  `{}`\n{}", people.len(), who.join(" "))
        };
        blocks.push(json!({"type": "section", "block_id": format!("answer{at}"), "text": {"type": "mrkdwn", "text": format!("{}. {answer}{count}", at + 1)},
            "accessory": {"type": "button", "action_id": format!("vote{at}"), "text": plain(&format!("{}", at + 1)), "value": answer}}));
    }
    blocks.push(json!({"type": "actions", "block_id": "end", "elements": [{"type": "button", "action_id": "delete_poll", "style": "danger", "text": plain("Delete poll"),
        "confirm": {"title": plain("Delete poll?"), "text": plain("The votes are lost."), "confirm": plain("Delete"), "deny": plain("Cancel")}}]}));
    blocks.into()
}

impl World {
    /// What Slack adds to the facts of a conversation with an app.
    pub fn app_home(&mut self, me: &str) -> Value {
        let mut known = self.apps.views.iter();
        let known = known.find(|(_, view)| view["type"] == "home");
        let known = known.map(|(id, _)| id.clone());
        let id = known.unwrap_or_else(|| self.open_view(me, "", home()));
        json!({"app_id": "ADEPLOY", "home_tab_enabled": true, "messages_tab_enabled": true, "home_view_id": id})
    }

    pub fn open_view(&mut self, me: &str, token: &str, mut view: Value) -> String {
        self.apps.next += 1;
        let id = format!("V{:06}", self.apps.next);
        view["id"] = id.as_str().into();
        view["root_view_id"] = id.as_str().into();
        view["hash"] = "1".into();
        view["team_id"] = self.team["id"].clone();
        view["state"] = json!({"values": {}});
        let event = json!({"type": "view_opened", "view": view, "view_id": id, "view_type": view["type"], "previous_view_id": null, "client_token": token,
            "timeout_range": 10_000, "title": view["title"]["text"], "submit": view["submit"]["text"], "close": view["close"]["text"], "app_id": view["app_id"], "channel_id": null});
        self.apps.views.insert(id.clone(), view);
        self.emit(Audience::User(me.into()), event);
        id
    }

    /// Runs `/deploy` and `/poll`.
    pub fn app_command(&mut self, me: &str, params: &Params) -> Answer {
        let text = |key: &str| params.get(key).map_or("", String::as_str);
        if text("command") == "/deploy" {
            self.open_view(me, text("client_token"), form(text("text")));
            return Ok(json!({}));
        }
        let mut parts = text("text").split(['"', '“', '”']);
        let mut parts: Vec<String> = parts
            .by_ref()
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .map(str::to_owned)
            .collect();
        if parts.len() < 2 {
            return Ok(json!({"response": "Write a question and answers in quotes."}));
        }
        let question = parts.remove(0);
        let votes = vec![Vec::new(); parts.len()];
        let mut message = json!({"username": "Simple Poll", "bot_id": "BPOLL", "app_id": "APOLL", "subtype": "bot_message",
            "bot_profile": {"id": "BPOLL", "name": "Simple Poll", "app_id": "APOLL"}, "text": question,
            "blocks": poll(&question, &parts, &votes)});
        if !text("thread_ts").is_empty() {
            message["thread_ts"] = text("thread_ts").into();
        }
        self.post(text("channel"), message)?;
        Ok(json!({}))
    }

    pub fn app_call(&mut self, me: &str, method: &str, params: &Params) -> Answer {
        let text = |key: &str| params.get(key).map_or("", String::as_str);
        let parsed = |key: &str| serde_json::from_str::<Value>(text(key)).unwrap_or_default();
        self.apps
            .heard
            .push(json!({"method": method, "params": params}));
        match method {
            "client.appCommands" => Ok(json!({
                "cache_ts": "1",
                "commands": [
                    {"name": "/away", "desc": "Toggle your away status", "usage": "", "type": "core"},
                    {"name": "/invite", "desc": "Invite someone to this channel", "usage": "@user", "type": "core"},
                    {"name": "/me", "desc": "Say what you do", "usage": "your message", "type": "core"},
                    {"name": "/remind", "desc": "Set a reminder", "usage": "[@someone or #channel] [what] [when]", "type": "core"},
                    {"name": "/shrug", "desc": "Add \u{af}\\_(\u{30c4})_/\u{af} to your message", "usage": "your message", "type": "core"},
                    {"name": "/topic", "desc": "Set the channel topic", "usage": "new topic", "type": "core"},
                    {"name": "/deploy", "desc": "Ship a service", "usage": "[service] [environment]", "type": "app", "app": "ADEPLOY", "app_name": "Deploy Bot"},
                    {"name": "/poll", "desc": "Ask the channel", "usage": "\"question\" \"answer\" \"answer\"", "type": "app", "app": "APOLL", "app_name": "Simple Poll"},
                ],
                "app_actions": [
                    {"app_id": "ADEPLOY", "app_name": "Deploy Bot", "teams": [self.team["id"]], "actions": [
                        {"action_id": "Aa0DEPLOY", "name": "Plan a release", "description": "Choose a service and a day", "type": "global_action", "callback_id": "plan"},
                        {"action_id": "Aa0FIX", "name": "Make a task", "description": "Keep this message as a task", "type": "message_action", "callback_id": "task"}]},
                    {"app_id": OWL, "app_name": "Owl", "icons": {"image_72": format!("{}/public/avatar/{OWL}.png", self.base())}, "teams": [], "actions": [
                        {"action_id": "owl-reply", "name": "Reply anonymously", "description": "", "type": "message_action"},
                        {"action_id": "owl-react", "name": "React anonymously", "description": "", "type": "message_action"}]},
                ],
            })),
            "apps.actions.v2.execute" => {
                let context = parsed("context");
                let mut said = String::new();
                if text("app_id") == OWL {
                    self.open_view(me, text("client_token"), owl(text("action_id"), &context));
                    return Ok(json!({}));
                }
                if text("action_id") == "Aa0FIX" {
                    let channel = context["channel_id"].as_str().unwrap_or_default();
                    let at = context["message_ts"].as_str().and_then(micros);
                    let message = self.channels.get(channel).ok_or("channel_not_found")?;
                    let message = at.and_then(|at| message.messages.get(&at));
                    let message = message.ok_or("message_not_found")?;
                    message["text"]
                        .as_str()
                        .unwrap_or_default()
                        .clone_into(&mut said);
                }
                self.open_view(me, text("client_token"), form(&said));
                Ok(json!({}))
            }
            "apps.auth.external.userAuths.get" => {
                let account = |token: &str, user: &str| json!({"external_token_id": token, "external_user_id": user, "auth_model": "user_oauth"});
                let own = |tokens: Vec<Value>| {
                    let left = tokens.into_iter().filter(|token| {
                        let id = token["external_token_id"].as_str().unwrap_or_default();
                        !self.apps.removed.contains(id)
                    });
                    left.collect::<Vec<_>>()
                };
                let mut managed = account("Et0STAFF", "you@staff.example.com");
                managed["auth_model"] = "dwa_user".into();
                let apps = [
                    (
                        "ASHEETS",
                        "Spreadsheets",
                        "sheets",
                        own(vec![
                            account("Et0HOME", "you@example.com"),
                            account("Et0WORK", "you@work.example.com"),
                            managed,
                        ]),
                    ),
                    (
                        "ATICKETS",
                        "Tickets",
                        "tickets",
                        own(vec![account("Et0TICKET", "you")]),
                    ),
                ];
                let apps = apps.into_iter().filter(|(.., tokens)| !tokens.is_empty());
                let apps: Map<String, Value> = apps
                    .map(|(id, name, key, tokens)| {
                        let providers =
                            json!({key: {"provider_name": name, "valid_tokens": tokens}});
                        (
                            id.to_owned(),
                            json!({"app_name": name, "app_icon_url": "", "providers": providers}),
                        )
                    })
                    .collect();
                Ok(json!({"apps": apps}))
            }
            "apps.auth.external.delete" => {
                let token = text("external_token_id");
                if token.is_empty() {
                    return Err("invalid_arguments");
                }
                self.apps.removed.insert(token.to_owned());
                Ok(json!({}))
            }
            "apps.home.open" => Ok(self.app_home(me)),
            "apps.home.dispatchOpenEvent" => Ok(json!({})),
            "views.get" => {
                let view = self.apps.views.get(text("view_id"));
                Ok(json!({"view": view.ok_or("not_found")?}))
            }
            "views.close" => {
                self.apps.views.remove(text("view_id"));
                Ok(json!({}))
            }
            "views.submit" => self.app_submit(
                me,
                text("client_token"),
                text("view_id"),
                &parsed("state")["values"],
            ),
            "blocks.suggestions" => Ok(json!({"options": choices(&["One", "Two"])})),
            "blocks.actions" => {
                let (container, actions) = (parsed("container"), parsed("actions"));
                let action = &actions[0];
                if action["action_id"].as_str().is_none() || action["block_id"].as_str().is_none() {
                    return Err("invalid_arguments");
                }
                self.app_action(me, text("client_token"), &container, action)
            }
            "chat.attachmentAction" => {
                let payload = parsed("payload");
                if text("service_id") != "BDEPLOY" || payload["callback_id"] != "quota" {
                    return Err("invalid_arguments");
                }
                let part = |name: &str| payload[name].as_str().ok_or("invalid_arguments");
                let (channel, at) = (part("channel_id")?, part("message_ts")?);
                let at = micros(at).ok_or("invalid_arguments")?;
                let action = &payload["actions"][0];
                let chosen = action["selected_options"][0]["value"].as_str();
                let chosen = chosen.or_else(|| action["value"].as_str());
                let line = format!("<@{me}> chose {}", chosen.ok_or("invalid_arguments")?);
                let message = self.change(channel, at, |message| {
                    let attachment = &mut message["attachments"][0];
                    attachment["actions"] = json!([]);
                    attachment["fields"] = json!([]);
                    attachment["text"] = line.into();
                    Ok(())
                })?;
                self.emit(
                    Audience::Channel(channel.into()),
                    json!({"type": "message", "subtype": "message_changed", "hidden": true, "channel": channel, "message": message}),
                );
                Ok(json!({}))
            }
            _ => Err("unknown_method"),
        }
    }

    fn app_submit(&mut self, me: &str, token: &str, id: &str, values: &Value) -> Answer {
        let view = self.apps.views.get(id).ok_or("not_found")?;
        if view["app_id"] == OWL {
            return self.owl_submit(&view.clone(), values);
        }
        let view = view.clone();
        if let Some(answer) = self.workflow_submit(me, &view, values, token) {
            return answer;
        }
        if view["callback_id"] != "deploy" {
            return Ok(json!({}));
        }
        let service = values["service"]["value"]["value"]
            .as_str()
            .unwrap_or_default();
        let place = values["place"]["value"]["selected_option"]["text"]["text"].as_str();
        if service.contains(' ') {
            return Ok(
                json!({"response_action": "errors", "errors": {"service": "A service has no spaces in its name."}}),
            );
        }
        let to = values["channel"]["value"]["selected_conversation"]
            .as_str()
            .unwrap_or("D0009DIRECT")
            .to_owned();
        let line = format!(
            "<@{me}> deploys `{service}` to *{}*",
            place.unwrap_or("nowhere")
        );
        self.apps.views.remove(id);
        self.post(
            &to,
            json!({"user": "UDEPLOY", "bot_id": "BDEPLOY", "app_id": "ADEPLOY", "text": line}),
        )?;
        Ok(json!({}))
    }

    fn owl_submit(&mut self, view: &Value, values: &Value) -> Answer {
        let key = values["key"]["key"]["value"].as_str();
        if key.is_none_or(str::is_empty) {
            return Err("validation_failed");
        }
        if view["callback_id"] == "owl-reply" {
            let on: Value = serde_json::from_str(view["private_metadata"].as_str().unwrap_or("{}"))
                .unwrap_or_default();
            let said = &values["text"]["text"];
            let blocks = said["rich_text_value"].clone();
            let said = said["value"].as_str().unwrap_or("The author replied");
            let mut message = json!({"user": "UISSUES", "bot_id": "BOWL", "app_id": OWL, "username": "Owl",
                "bot_profile": {"id": "BOWL", "name": "Owl", "app_id": OWL},
                "thread_ts": on["message_ts"], "text": said});
            if !blocks.is_null() {
                message["blocks"] = json!([blocks]);
            }
            let channel = on["channel_id"].as_str().ok_or("channel_not_found")?;
            self.post(channel, message)?;
        }
        Ok(json!({}))
    }

    fn app_action(&mut self, me: &str, token: &str, container: &Value, action: &Value) -> Answer {
        let name = action["action_id"].as_str().unwrap_or_default().to_owned();
        if name == "form" {
            let service = action["value"].as_str().unwrap_or_default();
            self.open_view(me, token, form(service));
            return Ok(json!({}));
        }
        if container["type"] == "view" {
            return Ok(json!({}));
        }
        let channel = container["channel_id"]
            .as_str()
            .ok_or("invalid_arguments")?;
        let id = container["message_ts"]
            .as_str()
            .ok_or("invalid_arguments")?;
        let at = micros(id).ok_or("invalid_arguments")?;
        if name == "delete_poll" {
            self.delete(channel, at, None)?;
            return Ok(json!({}));
        }
        let run = action["block_id"].as_str().unwrap_or_default();
        if run.starts_with("run:") {
            if !self.leads_on(me, run, &name)? {
                return Ok(json!({}));
            }
            // A button of a workflow works once.
            let label = action["text"]["text"].as_str().unwrap_or_default();
            let line = format!("<@{me}> chose *{label}*");
            let message = self.change(channel, at, |message| {
                if let Some(blocks) = message["blocks"].as_array_mut() {
                    blocks.retain(|block| block["block_id"] != run);
                    blocks.push(
                        json!({"type": "context", "elements": [{"type": "mrkdwn", "text": line}]}),
                    );
                }
                Ok(())
            })?;
            self.emit(
                Audience::Channel(channel.into()),
                json!({"type": "message", "subtype": "message_changed", "hidden": true, "channel": channel, "message": message}),
            );
            let chosen = json!({"action": action["action_id"]});
            return self
                .resume(me, run, &chosen, token)
                .unwrap_or(Err("expired"));
        }
        let message = self.channels.get(channel).ok_or("channel_not_found")?;
        let message = message.messages.get(&at).ok_or("message_not_found")?;
        let mut blocks = message["blocks"].clone();
        if let Some(answer) = name
            .strip_prefix("vote")
            .and_then(|at| at.parse::<usize>().ok())
        {
            let vote = (id.to_owned(), answer, me.to_owned());
            if !self.apps.votes.remove(&vote) {
                self.apps.votes.insert(vote);
            }
            let rows = blocks.as_array().cloned().unwrap_or_default();
            let answers: Vec<String> = rows
                .iter()
                .filter_map(|block| block["accessory"]["value"].as_str().map(str::to_owned))
                .collect();
            let votes: Vec<Vec<String>> = (0..answers.len())
                .map(|answer| {
                    let votes = self.apps.votes.iter();
                    let votes = votes.filter(|vote| vote.0 == id && vote.1 == answer);
                    votes.map(|vote| vote.2.clone()).collect()
                })
                .collect();
            let question = message["text"].as_str().unwrap_or_default();
            blocks = poll(question, &answers, &votes);
        } else if let Some(last) = blocks.as_array_mut().and_then(|blocks| blocks.last_mut()) {
            let chosen = [
                &action["selected_option"]["text"]["text"],
                &action["selected_date"],
                &action["selected_time"],
                &action["selected_user"],
                &action["text"]["text"],
            ];
            let chosen = chosen.into_iter().find_map(Value::as_str);
            let chosen = chosen.map_or_else(
                || {
                    let all = action["selected_options"].as_array();
                    let all = all.map_or(0, Vec::len);
                    format!("{all} done")
                },
                str::to_owned,
            );
            last["elements"][0]["text"] = format!("<@{me}> chose {chosen}").into();
        }
        let message = self.change(channel, at, |message| {
            message["blocks"] = blocks;
            Ok(())
        })?;
        self.emit(
            Audience::Channel(channel.into()),
            json!({"type": "message", "subtype": "message_changed", "hidden": true, "channel": channel, "message": message}),
        );
        Ok(json!({}))
    }
}
