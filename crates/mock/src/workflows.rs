//! Workflows that run: two with a form, one that asks first, and the ones that the user made.

use std::collections::{BTreeMap, HashMap};

use serde_json::{Value, json};

use crate::builder::Builder;
use crate::world::{World, now};

type Params = HashMap<String, String>;
type Answer = Result<Value, &'static str>;

#[derive(Default)]
pub struct Workflows {
    /// The ones that the user ran, and when.
    ran: BTreeMap<String, u64>,
    pub builder: Builder,
}

struct Workflow {
    trigger: &'static str,
    id: &'static str,
    app: &'static str,
    title: &'static str,
    about: &'static str,
    owner: &'static str,
}

const ALL: [Workflow; 3] = [
    Workflow {
        trigger: "Ft0BUGREPORT",
        id: "Wf0BUGREPORT",
        app: "A0BUGREPORT",
        title: "Report a bug",
        about: "Tell the people who can fix it",
        owner: "UADA",
    },
    Workflow {
        trigger: "Ft0TIMEOFF00",
        id: "Wf0TIMEOFF00",
        app: "A0TIMEOFF00",
        title: "Request time off",
        about: "Pick the days, and Esmé answers within a day",
        owner: "UESME",
    },
    Workflow {
        trigger: "Ft0SUMMARY00",
        id: "Wf0SUMMARY00",
        app: "A0SUMMARY00",
        title: "Sum up the week",
        about: "Reads the channel and writes a summary",
        owner: "UQUINN",
    },
];

fn plain(text: &str) -> Value {
    json!({"type": "plain_text", "text": text, "emoji": true})
}

pub fn url(trigger: &str) -> String {
    format!("https://slack.com/shortcuts/{trigger}/0123456789abcdef")
}

impl Workflow {
    fn by_trigger(trigger: &str) -> Option<&'static Self> {
        ALL.iter().find(|one| one.trigger == trigger)
    }

    fn app(&self, base: &str) -> Value {
        let icon = format!("{base}/public/avatar/{}.png", self.app);
        json!({"id": self.app, "name": self.title, "is_workflow_app": true, "icons": {"image_36": icon, "image_72": icon, "image_192": icon}})
    }

    fn details(&self) -> Value {
        json!({"id": self.id, "title": self.title, "description": self.about, "app_id": self.app, "is_published": true,
            "collaborators": [self.owner], "bot_user_id": "UDEPLOY", "date_updated": 1_766_000_000, "steps": []})
    }

    fn trigger(&self, base: &str, team: &Value) -> Value {
        json!({"id": self.trigger, "type": "shortcut", "name": self.title, "description": self.about,
            "shortcut_url": url(self.trigger), "share_url": url(self.trigger), "owning_team_id": team, "date_created": 1_760_000_000, "date_updated": 1_766_000_000, "inputs": {},
            "workflow": {"id": format!("Fn{}", self.id), "workflow_id": self.id, "callback_id": "workflow", "title": self.title, "description": self.about, "type": "workflow",
                "app_id": self.app, "app": self.app(base), "input_parameters": [], "output_parameters": []},
            "workflow_details": self.details()})
    }

    /// The window that the first step opens.
    fn form(&self, channel: &str) -> Option<Value> {
        let input = |id: &str, label: &str, optional: bool, element: Value| json!({"type": "input", "block_id": id, "label": plain(label), "optional": optional, "element": element});
        let places = ["The app", "The site", "The door"];
        let places: Vec<_> = places
            .iter()
            .map(|place| json!({"text": plain(place), "value": place}))
            .collect();
        let blocks = match self.trigger {
            "Ft0BUGREPORT" => json!([
                {"type": "section", "block_id": "intro", "text": {"type": "mrkdwn", "text": "Thank you for the report. *One* bug in each, please."}},
                input("title", "What is wrong?", false, json!({"type": "plain_text_input", "action_id": "value", "placeholder": plain("The save button does nothing")})),
                input("place", "Where did you see it?", false, json!({"type": "static_select", "action_id": "value", "placeholder": plain("Choose a place"), "options": places})),
                input("steps", "How can we see it too?", true, json!({"type": "rich_text_input", "action_id": "value"})),
            ]),
            "Ft0TIMEOFF00" => json!([
                input(
                    "from",
                    "First day",
                    false,
                    json!({"type": "datepicker", "action_id": "value", "placeholder": plain("Select a date")})
                ),
                input(
                    "to",
                    "Last day",
                    false,
                    json!({"type": "datepicker", "action_id": "value", "placeholder": plain("Select a date")})
                ),
                input(
                    "who",
                    "Who takes over?",
                    true,
                    json!({"type": "users_select", "action_id": "value", "placeholder": plain("Choose a person")})
                ),
            ]),
            _ => return None,
        };
        Some(
            json!({"type": "modal", "app_id": self.app, "bot_id": "BWORKFLOW", "callback_id": self.trigger, "private_metadata": channel,
            "title": plain(self.title), "submit": plain("Submit"), "close": plain("Cancel"), "notify_on_close": true, "blocks": blocks}),
        )
    }
}

impl World {
    pub fn base(&self) -> String {
        self.team["url"].as_str().unwrap_or_default().to_owned()
    }

    fn triggers<'a>(&self, all: impl IntoIterator<Item = &'a Workflow>) -> Vec<Value> {
        let (base, team) = (self.base(), &self.team["id"]);
        let all = all.into_iter();
        all.map(|one| one.trigger(&base, team)).collect()
    }

    /// The triggers with these IDs, also of what the user made.
    fn named<'a>(&self, ids: impl IntoIterator<Item = &'a str>) -> Vec<Value> {
        let (base, team) = (self.base(), &self.team["id"]);
        let of = |id| {
            let known = Workflow::by_trigger(id).map(|one| one.trigger(&base, team));
            known.or_else(|| self.made_trigger(id))
        };
        ids.into_iter().filter_map(of).collect()
    }

    /// The links of what the user made, by their IDs.
    fn made_links(&self) -> Vec<Value> {
        let ids = self.workflows.builder.triggers.keys();
        let made = self.named(ids.map(String::as_str));
        let shown = |one: &Value| {
            one["type"] == "shortcut" && one["workflow_details"]["is_published"] == true
        };
        made.into_iter().filter(shown).collect()
    }

    /// A workflow writes a message.
    fn workflow_says(&mut self, one: &Workflow, channel: &str, text: &str) -> Answer {
        let icon = format!("{}/public/avatar/{}.png", self.base(), one.app);
        let message = json!({"subtype": "bot_message", "username": one.title, "bot_id": "BWORKFLOW", "app_id": one.app, "text": text,
            "bot_profile": {"id": "BWORKFLOW", "name": one.title, "app_id": one.app, "icons": {"image_72": icon}, "is_workflow_bot": true}});
        self.post(channel, message)
    }

    pub fn workflow_call(&mut self, me: &str, method: &str, params: &Params) -> Answer {
        let text = |key: &str| params.get(key).map_or("", String::as_str);
        match method {
            "workflows.triggers.trip" => {
                let id = text("url").split('/').find(|part| part.starts_with("Ft"));
                let id = id.ok_or("trigger_not_found")?;
                let one = Workflow::by_trigger(id);
                let context: Value =
                    serde_json::from_str(text("context")).map_err(|_| "invalid_context")?;
                if context["location"].as_str().is_none() {
                    return Err("invalid_context");
                }
                if id == "Ft0SUMMARY00" && text("run_precheck") != "false" {
                    return Ok(
                        json!({"ok": false, "error": "pretrip_ack_required", "pre_trip_info": {
                        "contains_ai_steps": true, "third_party_auths": {"is_satisfied": true, "auths": []},
                        "missing_context_parameters": {"is_shown": false}, "scopes_acknowledgements": {"is_shown": false}}}),
                    );
                }
                let from = if context["location"] == "speedbump" {
                    &context["wrapped_context"]
                } else {
                    &context
                };
                let channel = from["channel_id"].as_str().filter(|id| !id.is_empty());
                let channel = channel.unwrap_or("C0001GENERAL").to_owned();
                match one.map(|one| (one, one.form(&channel))) {
                    Some((_, Some(form))) => {
                        self.open_view(me, text("client_token"), form);
                    }
                    Some((one, None)) => {
                        let line = "This week: three releases, one flood in the lab and a new cat.";
                        self.workflow_says(one, &channel, line)?;
                    }
                    None => {
                        self.start_made(me, id, &channel, text("client_token"))?;
                    }
                }
                self.workflows.ran.insert(id.into(), now() / 1_000_000);
                Ok(
                    json!({"trigger_execution_id": "Fx0MOCK", "function_execution_id": "Fx0MOCK", "is_slow_workflow": id == "Ft0SUMMARY00"}),
                )
            }
            "workflows.triggers.info" => {
                let found = self.named([text("trigger_id")]).pop();
                Ok(json!({"trigger": found.ok_or("trigger_not_found")?}))
            }
            "workflows.triggers.preview" => {
                Ok(json!({"triggers": self.named(text("trigger_ids").split(','))}))
            }
            "workflows.triggers.list" => {
                let mut apps: Vec<&str> = text("app_ids").split(',').collect();
                apps.push(text("app_id"));
                let all = ALL.iter().filter(|one| apps.contains(&one.app));
                let mut all = self.triggers(all);
                let made = &self.workflows.builder.triggers;
                let of = |one: &&Value| {
                    one["workflow_app_id"]
                        .as_str()
                        .is_some_and(|app| apps.contains(&app))
                };
                let made = made
                    .values()
                    .filter(of)
                    .filter_map(|one| one["id"].as_str());
                all.extend(self.named(made));
                Ok(json!({"triggers": all}))
            }
            "workflows.triggers.listRecentlyRunForUser" => {
                let mut ran: Vec<_> = self.workflows.ran.clone().into_iter().collect();
                ran.sort_by_key(|(_, at)| std::cmp::Reverse(*at));
                let all = self.named(ran.iter().map(|(id, _)| id.as_str()));
                let times = ran.iter().zip(&all);
                let times: Vec<_> = times
                    .map(|((_, at), trigger)| json!({"timestamp": at, "trigger": trigger}))
                    .collect();
                Ok(
                    json!({"recently_run_triggers": all, "recently_run_triggers_with_timestamps": times}),
                )
            }
            "search.modules.triggers" | "search.autocomplete.triggers" => {
                let query = text("query").to_lowercase();
                let found = ALL.iter().filter(|one| {
                    let name = one.title.to_lowercase();
                    name.contains(&query) || one.about.to_lowercase().contains(&query)
                });
                let mut found = self.triggers(found);
                let mut made = self.made_links();
                made.retain(|one| {
                    one["name"]
                        .as_str()
                        .is_some_and(|name| name.to_lowercase().contains(&query))
                });
                found.extend(made);
                Ok(if method == "search.autocomplete.triggers" {
                    json!({"triggers": found})
                } else {
                    json!({"num_found": found.len(), "items": found, "next_cursor_mark": null})
                })
            }
            "functions.workflows.list" => {
                let options: Value =
                    serde_json::from_str(text("filter_options")).unwrap_or_default();
                let query = options["name"].as_str().unwrap_or_default().to_lowercase();
                let mine = ALL.iter().filter(|one| one.owner == me);
                let mine = mine.filter(|one| one.title.to_lowercase().contains(&query));
                let mut mine: Vec<_> = mine.map(Workflow::details).collect();
                let made = self.workflows.builder.made.values();
                let made = made.filter(|one| {
                    one["collaborators"]
                        .as_array()
                        .is_some_and(|all| all.iter().any(|id| id == me))
                });
                mine.extend(
                    made.filter(|one| {
                        one["title"]
                            .as_str()
                            .is_some_and(|title| title.to_lowercase().contains(&query))
                    })
                    .cloned(),
                );
                mine.sort_by_key(|one| std::cmp::Reverse(one["date_updated"].as_i64()));
                Ok(json!({"workflows": mine, "response_metadata": {"next_cursor": ""}}))
            }
            "workflows.featured.add" | "workflows.featured.remove" => {
                let channel = text("channel_id").to_owned();
                let ids: Vec<&str> = text("trigger_ids").split(',').collect();
                let state = self.channels.get_mut(&channel).ok_or("channel_not_found")?;
                let known = &mut state.info["properties"]["channel_workflows"];
                let mut list = known.as_array().cloned().unwrap_or_default();
                list.retain(|one| {
                    ids.iter()
                        .all(|id| one["workflow_trigger_id"].as_str() != Some(id))
                });
                if method == "workflows.featured.add" {
                    for id in ids {
                        if !self.workflows.builder.triggers.contains_key(id) {
                            Workflow::by_trigger(id).ok_or("trigger_not_found")?;
                        }
                        list.push(json!({"workflow_trigger_id": id}));
                    }
                }
                *known = list.into();
                self.tabs_changed(&channel);
                Ok(json!({}))
            }
            _ => self.builder_call(me, method, params),
        }
    }

    /// The user sent a form.
    pub fn workflow_submit(
        &mut self,
        me: &str,
        view: &Value,
        values: &Value,
        token: &str,
    ) -> Option<Answer> {
        let name = view["callback_id"].as_str()?;
        if name.starts_with("run:") {
            let answer = self.resume(me, name, values, token)?;
            return Some(answer.map(|_| json!({"response_action": "clear"})));
        }
        let one = Workflow::by_trigger(name)?;
        let given = |id: &str| &values[id]["value"];
        let line = if one.trigger == "Ft0BUGREPORT" {
            let title = given("title")["value"].as_str().unwrap_or_default();
            if title.chars().count() < 4 {
                let errors = json!({"title": "Please say a little more."});
                return Some(Ok(json!({"response_action": "errors", "errors": errors})));
            }
            let place = given("place")["selected_option"]["value"].as_str();
            let place = place.unwrap_or("nowhere");
            format!("*New bug* from <@{me}>\n{title}\nSeen in: {place}")
        } else {
            let day = |id: &str| {
                given(id)["selected_date"]
                    .as_str()
                    .unwrap_or("?")
                    .to_owned()
            };
            if day("to") < day("from") {
                let errors = json!({"to": "The last day comes before the first one."});
                return Some(Ok(json!({"response_action": "errors", "errors": errors})));
            }
            format!(
                "<@{me}> asks for time off from {} to {}.",
                day("from"),
                day("to")
            )
        };
        let channel = view["private_metadata"].as_str().unwrap_or_default();
        Some(
            self.workflow_says(one, channel, &line)
                .map(|_| json!({"response_action": "clear"})),
        )
    }

    /// Workflows in `#ship`, and in `#help` a link and a button that start one.
    pub fn seed_workflows(&mut self, at: impl Fn(u64) -> String) {
        self.seed_builder();
        let ship = self
            .channels
            .get_mut("C0003SHIP")
            .expect("a seeded channel");
        ship.info["properties"]["channel_workflows"] = json!([{"workflow_trigger_id": "Ft0BUGREPORT"}, {"workflow_trigger_id": "Ft0GOODMORNING"}]);
        if let Some(tabs) = ship.info["properties"]["tabz"].as_array_mut() {
            tabs.push(json!({"id": "Ct_workflows", "type": "workflows", "label": "Workflows"}));
        }
        let link = json!({"id": "Bk00006", "channel_id": "C0003SHIP", "title": "Request time off", "link": url("Ft0TIMEOFF00"), "type": "shortcut", "shortcut_id": "Ft0TIMEOFF00"});
        let links = self.pages.bookmarks.entry("C0003SHIP".into()).or_default();
        links.push(link);
        let bug = url("Ft0BUGREPORT");
        let button = json!({"type": "message", "user": "UISSUES", "bot_id": "BISSUES", "ts": at(12), "text": "Something is broken?", "blocks": [
            {"type": "section", "block_id": "ask", "text": {"type": "mrkdwn", "text": "*Something is broken?* The people who can fix it read every report."}},
            {"type": "actions", "block_id": "start", "elements": [{"type": "workflow_button", "action_id": "report", "text": plain("Report a bug"), "style": "primary",
                "workflow": {"trigger": {"url": bug, "customizable_input_parameters": []}}}]}]});
        let link = json!({"type": "message", "user": "UADA", "ts": at(8), "text": format!("or use the link: <{bug}|Report a bug>")});
        for message in [button, link] {
            self.insert("C0017HELP", message).expect("a seeded channel");
        }
    }
}
