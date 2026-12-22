//! Workflows that the user made, while they run: what each step does, and the activity log.
//!
//! What a step writes in the log is a guess, because no real answer was seen.

use std::collections::{BTreeMap, HashMap, VecDeque};

use serde_json::{Value, json};

use crate::builder::{FORM, LOOP, SWITCH};
use crate::canvas::Canvas;
use crate::server::usergroups;
use crate::world::{Audience, World, micros, now, ts};

type Answer = Result<Value, &'static str>;

/// Who writes and reacts for a workflow.
const BOT: &str = "UDEPLOY";

/// The runs since the start, and the ones that wait.
#[derive(Default)]
pub struct Runs {
    /// What `workflows.activity.get` answers for each run.
    log: Vec<Value>,
    /// Runs that wait for a form or a button, by the name of that form or button.
    waiting: BTreeMap<String, Run>,
}

impl Runs {
    /// The runs of a workflow that a filter takes, newest first.
    pub fn list(&self, workflow: &str, filters: &Value) -> Vec<&Value> {
        let fits = |run: &&Value| {
            let same =
                |own: &str, wanted: &str| filters[wanted].is_null() || run[own] == filters[wanted];
            let at = run["last_updated"].as_i64().unwrap_or(0);
            run["workflow_id"] == workflow
                && same("workflow_instance_status", "workflow_instance_status")
                && same("actor_id", "user_id")
                && filters["from_timestamp"]
                    .as_i64()
                    .is_none_or(|from| at >= from)
                && filters["to_timestamp"].as_i64().is_none_or(|to| at <= to)
        };
        self.log.iter().rev().filter(fits).collect()
    }

    /// What happened with "Say good morning" before the start.
    pub fn seed(&mut self, me: &str) {
        let past = [
            (3 * 86_400, "UADA", "EXPIRED", "", (0, 0)),
            (26 * 3_600, me, "SUCCESS", "", (3, 1)),
            (5 * 3_600, "ULEO", "ERROR", "channel_not_found", (0, 0)),
            (2 * 3_600, me, "SUCCESS", "", (0, 0)),
        ];
        for (ago, who, status, last, (clicks, wrong)) in past {
            let (log, at) = (self.log.len(), now() / 1_000_000 - ago);
            let channel = [("channel", "CHANNEL", "C0001GENERAL")];
            let start = said(
                "Started by {user} from a link in {channel}",
                &[("user", "USER", who), channel[0]],
            );
            let (step, outcome) = match status {
                "SUCCESS" => ("SUCCESS", said("Message sent to {channel}", &channel)),
                "ERROR" => ("ERROR", said("The message was not sent", &[])),
                _ => ("PENDING", said("Nobody answered in time", &[])),
            };
            self.log.push(json!({"workflow_id": "Wf0GOODMORNING", "workflow_run_id": format!("Wr{log:07}"), "workflow_execution_id": format!("Wx{log:07}"),
                "trace_id": format!("Tr{log:07}"), "workflow_instance_status": status, "workflow_status": status, "actor_id": who, "started": at - 60,
                "last_updated": at, "last_activity": last, "trigger_message": start,
                "step_events": [{"step_execution_id": format!("Sx{log:07}"), "function_id": "Fn0102", "step_status": step, "last_updated": at * 1_000, "outcome_message": outcome}],
                "child_execution_details": {"total_count": clicks, "error_count": wrong}}));
        }
    }

    pub fn event(&self, workflow: &str, run: &str) -> Option<&Value> {
        let mut runs = self.list(workflow, &Value::Null).into_iter();
        runs.find(|one| one["workflow_execution_id"] == run)
    }
}

/// A workflow that runs.
struct Run {
    workflow: String,
    me: String,
    /// Where the user started it.
    channel: String,
    /// What each variable holds.
    values: BTreeMap<String, Value>,
    /// The steps to come.
    steps: VecDeque<Value>,
    /// Its place in the activity log.
    log: usize,
    /// The step that it waits for.
    at: Value,
    /// The name of the form or the button of the step that runs now.
    key: String,
    /// The token of what the user did last. The client opens a window only for its own token.
    token: String,
}

/// A question of a form as a block of its window.
fn question(one: &Value) -> Value {
    let plain = |words: &str| json!({"type": "plain_text", "text": words, "emoji": true});
    // The dropdown keeps the words of a choice as rich text, and a list keeps only words.
    let lists = [
        &one["choices"],
        &one["items"]["choices"],
        &one["items"]["enum"],
    ];
    let list = lists.into_iter().find_map(Value::as_array);
    let options: Vec<Value> = list
        .into_iter()
        .flatten()
        .map(|choice| {
            let label = choice["title"]
                .as_str()
                .map_or_else(|| words(choice), str::to_owned);
            // A question for another step has the words of its app for each choice.
            let value = choice["value"].as_str().unwrap_or(&label);
            json!({"text": plain(&label), "value": value})
        })
        .collect();
    let kind = one["type"].as_str().unwrap_or_default();
    let inner = one["items"]["type"].as_str().unwrap_or_default();
    let look = one["display_type"].as_str().unwrap_or_default();
    let mut element = match (kind.rsplit('/').next(), look) {
        (_, "checkboxes") => json!({"type": "checkboxes", "options": options}),
        (Some("array"), _) if inner.ends_with("file_id") => {
            let only = one["items"]["allowed_filetypes_group"] == "IMAGES_ONLY";
            let mut files =
                json!({"type": "file_input", "max_files": one["maxItems"].as_u64().unwrap_or(10)});
            if only {
                files["filetypes"] = json!(["jpg", "jpeg", "png", "gif", "svg"]);
            }
            files
        }
        (_, "radio_buttons") => json!({"type": "radio_buttons", "options": options}),
        (Some("array"), _) if inner.ends_with("user_id") => json!({"type": "multi_users_select"}),
        (Some("array"), _) if inner.ends_with("channel_id") => {
            json!({"type": "multi_channels_select"})
        }
        (Some("array"), _) => json!({"type": "multi_static_select", "options": options}),
        (Some("user_id"), _) => json!({"type": "users_select"}),
        (Some("channel_id"), _) => json!({"type": "channels_select"}),
        (Some("rich_text"), _) => json!({"type": "rich_text_input"}),
        (Some("date"), _) => json!({"type": "datepicker"}),
        (Some("timestamp"), _) => json!({"type": "datetimepicker"}),
        (Some("number"), _) => json!({"type": "number_input", "is_decimal_allowed": true}),
        _ if !options.is_empty() => json!({"type": "static_select", "options": options}),
        _ => json!({"type": "plain_text_input", "multiline": one["long"] == true}),
    };
    element["action_id"] = json!("value");
    let first = &one["default"];
    if first.is_string() {
        let key = match element["type"].as_str().unwrap_or_default() {
            "users_select" => "initial_user",
            "channels_select" => "initial_channel",
            "datepicker" => "initial_date",
            "static_select" => "initial_option",
            _ => "initial_value",
        };
        element[key] = if key == "initial_option" {
            let options = element["options"].as_array().into_iter().flatten();
            let mut options = options.filter(|one| one["value"] == *first);
            options.next().cloned().unwrap_or_default()
        } else {
            first.clone()
        };
    }
    let mut block = json!({"type": "input", "block_id": one["name"], "optional": one["is_required"] != true,
        "label": plain(one["title"].as_str().unwrap_or_default()), "element": element});
    if let Some(hint) = one["description"].as_str().filter(|hint| !hint.is_empty()) {
        block["hint"] = plain(hint);
    }
    block
}

/// The answer that a control holds, as words or IDs.
fn given(value: &Value) -> Value {
    if let Some(one) = value["selected_option"].as_object() {
        return one["value"].clone();
    }
    if let Some(all) = value["selected_options"].as_array() {
        return all.iter().map(|one| one["value"].clone()).collect();
    }
    if value["rich_text_value"].is_object() {
        return value["rich_text_value"].clone();
    }
    let keys = [
        "value",
        "selected_user",
        "selected_channel",
        "selected_date",
        "selected_date_time",
        "selected_users",
        "selected_channels",
    ];
    let found = keys.iter().map(|key| &value[key]);
    found
        .into_iter()
        .find(|one| !one.is_null())
        .cloned()
        .unwrap_or_default()
}

pub fn words(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        Value::Array(all) => all.iter().map(words).collect::<Vec<_>>().join(", "),
        Value::Object(_) => match value["elements"].as_array() {
            Some(parts) => parts.iter().map(words).collect(),
            None => value["text"].as_str().unwrap_or_default().to_owned(),
        },
        other => other.to_string(),
    }
}

/// Rich text as the markdown of a canvas.
fn markdown(value: &Value) -> String {
    let part = |key: &str| value[key].as_str().unwrap_or_default();
    let inner = || -> String {
        value["elements"]
            .as_array()
            .into_iter()
            .flatten()
            .map(markdown)
            .collect()
    };
    match part("type") {
        "user" => format!("![](@{})", part("user_id")),
        "channel" => format!("![](#{})", part("channel_id")),
        "emoji" => format!(":{}:", part("name")),
        "link" => {
            let label = if part("text").is_empty() {
                part("url")
            } else {
                part("text")
            };
            format!("[{label}]({})", part("url"))
        }
        "rich_text_section" => inner() + "\n",
        "rich_text_list" => {
            let items = value["elements"].as_array().into_iter().flatten();
            items.map(|item| format!("- {}", markdown(item))).collect()
        }
        _ => match value {
            Value::Array(all) => all.iter().map(markdown).collect(),
            _ if value["elements"].is_array() => inner(),
            _ => words(value),
        },
    }
}

/// The names in a setting that takes one value or more.
fn names(value: &Value) -> Vec<String> {
    let all = value
        .as_array()
        .map_or(std::slice::from_ref(value), Vec::as_slice);
    all.iter().map(words).filter(|id| !id.is_empty()).collect()
}

/// The items of a collection, with the people of a user group in place of the group.
fn members(items: &[String]) -> Vec<Value> {
    let groups = usergroups();
    let mut out = Vec::new();
    for item in items {
        match groups.iter().find(|group| group["id"] == item.as_str()) {
            Some(group) => out.extend(group["users"].as_array().into_iter().flatten().cloned()),
            None => out.push(json!(item)),
        }
    }
    out
}

/// A line of the activity log, with the values that Slack's client draws in it.
fn said(template: &str, values: &[(&str, &str, &str)]) -> Value {
    let values = values
        .iter()
        .map(|(name, kind, value)| ((*name).to_owned(), json!({"type": kind, "value": value})));
    json!({"template": template, "variables": values.collect::<serde_json::Map<_, _>>()})
}

/// What happens after a step.
enum Next {
    /// The line of the log for it.
    Done(Value),
    /// It is no step for the log.
    Quiet,
    /// The run waits for a person.
    Wait,
}

/// The channel and the time of a message that a variable holds.
fn place_of(context: &Value) -> Result<(String, u64), &'static str> {
    let at = context["message_ts"].as_str().and_then(micros);
    Ok((
        words(&context["channel_id"]),
        at.ok_or("message_not_found")?,
    ))
}

impl Run {
    /// A setting of a step, with what its variables hold.
    fn value(&self, value: &Value) -> Value {
        match value {
            Value::String(text) => {
                if let Some(known) = self.values.get(text) {
                    return known.clone();
                }
                let mut text = text.clone();
                for (name, held) in &self.values {
                    if text.contains(name.as_str()) {
                        text = text.replace(name.as_str(), &words(held));
                    }
                }
                text.into()
            }
            Value::Array(all) => all.iter().map(|one| self.value(one)).collect(),
            Value::Object(token) if value["type"] == "workflowtoken" => {
                let id = token["id"].as_str().unwrap_or_default();
                let held = self.values.get(id).cloned().unwrap_or_default();
                let kind = token.get("data_type").and_then(Value::as_str);
                match kind.unwrap_or_default().rsplit('/').next() {
                    Some("user_id" | "user_context") => {
                        json!({"type": "user", "user_id": words(&held)})
                    }
                    Some("channel_id") => json!({"type": "channel", "channel_id": words(&held)}),
                    _ => {
                        let text = words(&held);
                        let text = if text.is_empty() { "—".into() } else { text };
                        json!({"type": "text", "text": text})
                    }
                }
            }
            Value::Object(all) => {
                let all = all.iter().map(|(key, one)| (key.clone(), self.value(one)));
                Value::Object(all.collect())
            }
            other => other.clone(),
        }
    }

    /// Whether the rule of a branch holds. A branch without a rule always runs.
    fn holds(&self, case: &Value) -> bool {
        let rule = &case["expression"]["root"]["statement"];
        if rule.is_null() {
            return true;
        }
        let (left, right) = (self.value(&rule["target"]), self.value(&rule["value"]));
        let operator = rule["operator"].as_str().unwrap_or_default();
        // An answer with more than one choice. No answer is an empty list.
        if operator.contains("_OF") || operator == "CONTAINS_ONLY" {
            let all = |value: &Value| value.as_array().cloned().unwrap_or_default();
            let (left, right) = (all(&left), all(&right));
            let any = right.iter().any(|one| left.contains(one));
            return match operator {
                "CONTAINS_ANY_OF" => any,
                "DOES_NOT_CONTAIN_ANY_OF" => !any,
                "CONTAINS_ALL_OF" => right.iter().all(|one| left.contains(one)),
                _ => !left.is_empty() && left.iter().all(|one| right.contains(one)),
            };
        }
        let (left, right) = (words(&left).to_lowercase(), words(&right).to_lowercase());
        let numbers = (left.parse::<f64>().ok(), right.parse::<f64>().ok());
        let order = match numbers {
            (Some(left), Some(right)) => left.partial_cmp(&right),
            _ => Some(left.cmp(&right)),
        };
        match operator.trim_start_matches("RICH_TEXT_") {
            "EQUALS" => order.is_some_and(|order| order.is_eq()),
            "NOT_EQUALS" => order.is_some_and(|order| order.is_ne()),
            "CONTAINS" => left.contains(&right),
            "DOES_NOT_CONTAIN" => !left.contains(&right),
            "IS_EMPTY_OR_NULL" => left.is_empty(),
            "IS_NOT_EMPTY_OR_NULL" => !left.is_empty(),
            "GREATER_THAN" => order.is_some_and(|order| order.is_gt()),
            "LESS_THAN" => order.is_some_and(|order| order.is_lt()),
            "GREATER_THAN_OR_EQUAL" => order.is_some_and(|order| order.is_ge()),
            "LESS_THAN_OR_EQUAL" => order.is_some_and(|order| order.is_le()),
            _ => false,
        }
    }
}

impl World {
    /// Starts a workflow that the user made.
    pub fn start_made(&mut self, me: &str, id: &str, channel: &str, token: &str) -> Answer {
        let trigger = self.made_trigger(id).ok_or("trigger_not_found")?;
        let workflow = &trigger["workflow_details"];
        if workflow["is_published"] != true {
            return Err("trigger_not_found");
        }
        let seconds = (now() / 1_000_000).to_string();
        let mut values = BTreeMap::new();
        let inputs = trigger["inputs"].as_object().into_iter().flatten();
        for (name, value) in inputs {
            let held = match value["value"].as_str().unwrap_or_default() {
                "{{data.user_id}}" => me,
                "{{data.channel_id}}" => channel,
                "{{event_timestamp}}" => &seconds,
                _ => continue,
            };
            values.insert(format!("{{{{inputs.{name}}}}}"), json!(held));
        }
        let steps = workflow["steps"].as_array().cloned().unwrap_or_default();
        let runs = &mut self.workflows.builder.runs;
        let log = runs.log.len();
        let start = said(
            "Started by {user} from a link in {channel}",
            &[("user", "USER", me), ("channel", "CHANNEL", channel)],
        );
        runs.log.push(json!({"workflow_id": workflow["id"], "workflow_run_id": format!("Wr{log:07}"), "workflow_execution_id": format!("Wx{log:07}"),
            "trace_id": format!("Tr{log:07}"), "workflow_instance_status": "PENDING", "workflow_status": "PENDING", "actor_id": me, "started": now() / 1_000_000,
            "last_updated": now() / 1_000_000, "last_activity": "", "trigger_message": start, "step_events": [], "child_execution_details": {"total_count": 0, "error_count": 0}}));
        self.go_on(Run {
            workflow: workflow["id"].as_str().unwrap_or_default().to_owned(),
            me: me.to_owned(),
            channel: channel.to_owned(),
            values,
            steps: steps.into(),
            log,
            at: Value::Null,
            key: String::new(),
            token: token.to_owned(),
        });
        Ok(json!({}))
    }

    /// Runs steps until one waits for a person or fails.
    fn go_on(&mut self, mut run: Run) {
        while let Some(step) = run.steps.pop_front() {
            let runs = &mut self.workflows.builder;
            runs.next_run += 1;
            run.key = format!("run:{}", runs.next_run);
            let id = step["function_id"].as_str().unwrap_or_default();
            match self.act(&mut run, &step) {
                Ok(Next::Wait) => {
                    self.log(&run, "PENDING_USER_ACTION", "");
                    run.at = step;
                    let waiting = &mut self.workflows.builder.runs.waiting;
                    waiting.insert(run.key.clone(), run);
                    return;
                }
                Ok(Next::Done(outcome)) => self.log_step(&run, id, "SUCCESS", outcome),
                Ok(Next::Quiet) => {}
                Err(error) => {
                    let title = step["function"]["title"].as_str().unwrap_or("The step");
                    let outcome = said(
                        "{step} failed: {error}",
                        &[("step", "TEXT", title), ("error", "TEXT", error)],
                    );
                    self.log_step(&run, id, "ERROR", outcome);
                    return self.log(&run, "ERROR", error);
                }
            }
        }
        self.log(&run, "SUCCESS", "");
    }

    /// Does what one step says.
    fn act(&mut self, run: &mut Run, step: &Value) -> Result<Next, &'static str> {
        let id = step["id"].as_str().unwrap_or_default().to_owned();
        let input = |name: &str| run.value(&step["inputs"][name]["value"]);
        let text = |name: &str| words(&input(name));
        let me = run.me.clone();
        let done =
            |template: &str, values: &[(&str, &str, &str)]| Ok(Next::Done(said(template, values)));
        let mut gives: Vec<(&str, Value)> = Vec::new();
        let outcome = match step["function_id"].as_str().unwrap_or_default() {
            SWITCH => {
                let mut cases = step["steps"].as_array().into_iter().flatten();
                let chosen = cases.find(|case| run.holds(case)).cloned();
                let inner = chosen.and_then(|case| case["steps"].as_array().cloned());
                for one in inner.unwrap_or_default().into_iter().rev() {
                    run.steps.push_front(one);
                }
                return Ok(Next::Quiet);
            }
            LOOP => {
                let items = members(&names(&run.value(&step["loop_config"]["collection"][0])));
                let inner = step["steps"].as_array().cloned().unwrap_or_default();
                for item in items.iter().rev() {
                    for one in inner.iter().rev() {
                        run.steps.push_front(one.clone());
                    }
                    let name = format!("{{{{steps.{id}.item}}}}");
                    run.steps.push_front(json!({"set": name, "value": item}));
                }
                done(
                    "Repeated for {count} items",
                    &[("count", "TEXT", &items.len().to_string())],
                )
            }
            "" => {
                let name = step["set"].as_str().unwrap_or_default().to_owned();
                run.values.insert(name, step["value"].clone());
                return Ok(Next::Quiet);
            }
            FORM => {
                let fields = step["inputs"]["fields"]["value"]["elements"].as_array();
                let blocks: Vec<Value> = fields
                    .into_iter()
                    .flatten()
                    .map(|one| {
                        let mut one = one.clone();
                        one["default"] = run.value(&one["default"]);
                        question(&one)
                    })
                    .collect();
                let plain = |words: &str| json!({"type": "plain_text", "text": words});
                let form = json!({"type": "modal", "app_id": "AWORKFLOW", "bot_id": "BWORKFLOW", "callback_id": run.key,
                    "title": plain(step["inputs"]["title"]["value"].as_str().unwrap_or("Form")), "submit": plain("Submit"), "close": plain("Cancel"),
                    "notify_on_close": true, "blocks": blocks});
                self.open_view(&me, &run.token, form);
                return Ok(Next::Wait);
            }
            known @ ("Fn0102" | "Fn010M" | "Fn010P" | "Fn010F") => {
                let person = text("user_id");
                let place = match known {
                    "Fn010M" => self.direct_message(&[person.clone(), me].into())?,
                    "Fn010P" => words(&input("message_context")["channel_id"]),
                    _ => text("channel_id"),
                };
                let mut blocks = input("message").as_array().cloned().unwrap_or_default();
                let buttons = input("interactive_blocks").as_array().cloned();
                let mut buttons = buttons.unwrap_or_default();
                let stops = buttons.iter().any(|block| {
                    let mut all = block["elements"].as_array().into_iter().flatten();
                    all.any(|one| one["type"] == "button" && one["url"].is_null())
                });
                for block in &mut buttons {
                    block["block_id"] = json!(run.key);
                }
                blocks.extend(buttons);
                let mut message = self.workflow_message(run);
                message["blocks"] = blocks.into();
                let thread = input("message_context")["message_ts"].clone();
                if thread.is_string() {
                    message["thread_ts"] = thread;
                }
                if known == "Fn010F" {
                    // Only this person has it, and nobody after they start again.
                    message["type"] = "message".into();
                    message["channel"] = place.as_str().into();
                    message["is_ephemeral"] = true.into();
                    message["ts"] = ts(self.next_ts()).into();
                    self.emit(Audience::User(person.clone()), message);
                    return done("Message sent to {user}", &[("user", "USER", &person)]);
                }
                let sent = self.post(&place, message)?;
                let link = self.link_to(&place, &sent["ts"]);
                let context = json!({"channel_id": place, "message_ts": sent["ts"]});
                run.values
                    .insert(format!("{{{{steps.{id}.message_context}}}}"), context);
                run.values
                    .insert(format!("{{{{steps.{id}.message_link}}}}"), link.into());
                let outcome = if known == "Fn010M" {
                    said("Message sent to {user}", &[("user", "USER", &person)])
                } else {
                    said(
                        "Message sent to {channel}",
                        &[("channel", "CHANNEL", &place)],
                    )
                };
                if stops {
                    self.log_step(run, known, "SUCCESS", outcome);
                    return Ok(Next::Wait);
                }
                return Ok(Next::Done(outcome));
            }
            "Fn010S" => {
                let (channel, at) = place_of(&input("message_context"))?;
                let name = text("emoji");
                self.react(&channel, at, BOT, name.trim_matches(':'), true)?;
                done(
                    "Reacted with {emoji} in {channel}",
                    &[("emoji", "EMOJI", &name), ("channel", "CHANNEL", &channel)],
                )
            }
            "Fn010E" => {
                let (channel, at) = place_of(&input("message_context"))?;
                self.pin(&channel, at, BOT, true)?;
                done(
                    "Pinned a message to {channel}",
                    &[("channel", "CHANNEL", &channel)],
                )
            }
            "Fn0106" => {
                let name = text("channel_name").to_lowercase().replace(' ', "-");
                let private = (input("is_private") == true).to_string();
                let made = self.call_as(
                    &me,
                    "conversations.create",
                    &[("name", &name), ("is_private", &private)],
                )?;
                let info = made["channel"].clone();
                let channel = words(&info["id"]);
                self.emit(
                    Audience::User(me),
                    json!({"type": "channel_joined", "channel": info}),
                );
                gives.push(("channel_id", channel.as_str().into()));
                done("Created {channel}", &[("channel", "CHANNEL", &channel)])
            }
            "Fn0107" => {
                let (channel, people) = (text("channel_id"), names(&input("user_ids")).join(","));
                self.call_as(
                    &me,
                    "conversations.invite",
                    &[("channel", &channel), ("users", &people)],
                )?;
                done(
                    "Added people to {channel}",
                    &[("channel", "CHANNEL", &channel)],
                )
            }
            "Fn0105" => {
                let (channel, topic) = (text("channel_id"), text("topic"));
                self.call_as(
                    &me,
                    "conversations.setTopic",
                    &[("channel", &channel), ("topic", &topic)],
                )?;
                gives.push(("topic", topic.into()));
                done(
                    "Changed the topic of {channel}",
                    &[("channel", "CHANNEL", &channel)],
                )
            }
            "Fn0109" => {
                let channel = text("channel_id");
                self.call_as(&me, "conversations.archive", &[("channel", &channel)])?;
                done("Archived {channel}", &[("channel", "CHANNEL", &channel)])
            }
            "Fn0116" => {
                let (channel, person) = (text("channel_id"), text("user_ids"));
                self.call_as(
                    &me,
                    "admin.roles.addMembers",
                    &[("role_scopes", &channel), ("user_ids", &person)],
                )?;
                done(
                    "{user} manages {channel} now",
                    &[("user", "USER", &person), ("channel", "CHANNEL", &channel)],
                )
            }
            "Fn010W" => {
                let (channel, title, link) = (text("channel_id"), text("name"), text("link"));
                self.call_as(
                    &me,
                    "bookmarks.add",
                    &[
                        ("channel", &channel),
                        ("title", &title),
                        ("link", &link),
                        ("type", "link"),
                    ],
                )?;
                self.tabs_changed(&channel);
                done(
                    "Added a bookmark to {channel}",
                    &[("channel", "CHANNEL", &channel)],
                )
            }
            "Fn011G" => {
                let owner = Some(text("owner_id"))
                    .filter(|id| !id.is_empty())
                    .unwrap_or(me);
                let canvas = Canvas::new(&text("title"), &markdown(&input("content")));
                let canvas = self.add_canvas(&owner, None, canvas);
                gives.push(("canvas_id", canvas.as_str().into()));
                done("Created {canvas}", &[("canvas", "CANVAS", &canvas)])
            }
            "Fn011X" => {
                let canvas = text("canvas_id");
                let info = self.file_info.get(&canvas).ok_or("canvas_not_found")?;
                let link = format!("<{}|{}>", words(&info["permalink"]), words(&info["title"]));
                let mut places = names(&input("channel_ids"));
                for person in names(&input("user_ids")) {
                    places.push(self.direct_message(&[person, me.clone()].into())?);
                }
                for place in &places {
                    let mut message = self.workflow_message(run);
                    message["text"] = format!("{}{link}", markdown(&input("message"))).into();
                    self.post(place, message)?;
                }
                done("Shared {canvas}", &[("canvas", "CANVAS", &canvas)])
            }
            "Fn0127" => {
                let canvas = text("canvas_id");
                let place = if text("action") == "prepend" {
                    "insert_at_start"
                } else {
                    "insert_at_end"
                };
                let content = json!({"type": "markdown", "markdown": markdown(&input("content"))});
                self.edit_canvas(
                    &canvas,
                    &json!({"operation": place, "document_content": content}),
                )?;
                self.keep_version(&canvas, BOT, now());
                gives.push(("canvas_id", canvas.as_str().into()));
                done("Updated {canvas}", &[("canvas", "CANVAS", &canvas)])
            }
            "Fn0133" => {
                let list = text("list_id");
                let cells = self.list_cells(&list, &input("columns"))?;
                let record = self.add_record(&me, &list, "zz", "", &cells)?;
                let link = words(&self.file_info[&list]["permalink"]);
                gives.push((
                    "item_link",
                    format!("{link}?record_id={}", words(&record["id"])).into(),
                ));
                done("Added an item to {list}", &[("list", "LIST", &list)])
            }
            "Fn013E" => {
                let (list, record) = (text("list_id"), text("record_id"));
                let record = record.rsplit("record_id=").next().unwrap_or_default();
                let mut cells = self.list_cells(&list, &input("columns"))?;
                for cell in &mut cells {
                    cell["row_id"] = record.into();
                }
                self.set_cells(&me, &list, &cells.into())?;
                done("Updated an item in {list}", &[("list", "LIST", &list)])
            }
            "Fn012N" => {
                let items = members(&names(&input("collection_order")));
                let count = items.len().to_string();
                gives.push(("collection", items.into()));
                done(
                    "Made a collection with {count} items",
                    &[("count", "TEXT", &count)],
                )
            }
            "Fn0DEPLOY1" => {
                let (service, place) = (text("service"), text("environment"));
                let line = format!("<@{me}> deploys `{service}` to *{place}*");
                let message =
                    json!({"user": BOT, "bot_id": "BDEPLOY", "app_id": "ADEPLOY", "text": line});
                self.post(&run.channel, message)?;
                gives.push((
                    "deploy_url",
                    format!("https://example.com/deploys/{service}").into(),
                ));
                gives.push(("status", "started".into()));
                done(
                    "Started a deployment of {service}",
                    &[("service", "TEXT", &service)],
                )
            }
            // The others leave a mark in the log only.
            _ => {
                let title = step["function"]["title"].as_str().unwrap_or("Step");
                done("{step}: done", &[("step", "TEXT", title)])
            }
        };
        for (name, value) in gives {
            run.values
                .insert(format!("{{{{steps.{id}.{name}}}}}"), value);
        }
        outcome
    }

    /// Calls a method of Slack for a person.
    fn call_as(&mut self, me: &str, method: &str, params: &[(&str, &str)]) -> Answer {
        let params = params
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()));
        self.page(me, method, &params.collect::<HashMap<_, _>>())
    }

    /// A message of a workflow, without its words.
    fn workflow_message(&self, run: &Run) -> Value {
        let workflow = &self.workflows.builder.made[&run.workflow];
        let icon = &workflow["app"]["icons"]["image_72"];
        let title = &workflow["title"];
        json!({"subtype": "bot_message", "username": title, "bot_id": "BWORKFLOW", "app_id": workflow["app_id"], "text": "",
            "bot_profile": {"id": "BWORKFLOW", "name": title, "app_id": workflow["app_id"], "icons": {"image_72": icon}, "is_workflow_bot": true}})
    }

    fn link_to(&self, channel: &str, at: &Value) -> String {
        let at = at.as_str().unwrap_or_default().replace('.', "");
        format!("{}/archives/{channel}/p{at}", self.base())
    }

    fn log(&mut self, run: &Run, status: &str, last: &str) {
        let log = &mut self.workflows.builder.runs.log[run.log];
        log["workflow_instance_status"] = json!(status);
        log["workflow_status"] = json!(status);
        log["last_activity"] = json!(last);
        log["last_updated"] = json!(now() / 1_000_000);
    }

    fn log_step(&mut self, run: &Run, function: &str, status: &str, outcome: Value) {
        let log = &mut self.workflows.builder.runs.log[run.log];
        if let Some(events) = log["step_events"].as_array_mut() {
            let id = format!("Sx{:07}{:03}", run.log, events.len());
            events.push(json!({"step_execution_id": id, "function_id": function, "step_status": status, "last_updated": now() / 1_000, "outcome_message": outcome}));
        }
    }

    /// Whether this button of a waiting run leads to its next step. A link and another workflow
    /// open by themselves. Some buttons are only for some people, or only for some time.
    pub fn leads_on(&self, me: &str, key: &str, action: &str) -> Result<bool, &'static str> {
        let Some(run) = self.workflows.builder.runs.waiting.get(key) else {
            return Ok(false);
        };
        let inputs = &run.at["inputs"];
        let buttons = inputs["interactive_blocks"]["value"][0]["elements"].as_array();
        let mut buttons = buttons.into_iter().flatten();
        let button = buttons.find(|one| one["action_id"] == action);
        if button.is_none_or(|one| one["type"] != "button" || !one["url"].is_null()) {
            return Ok(false);
        }
        let limits = &inputs["interactivity_configuration"]["value"]["actions"][action];
        let people = run.value(&limits["allowed_entities"]["member_ids"]);
        if people
            .as_array()
            .is_some_and(|all| !all.contains(&json!(me)))
        {
            return Err("restricted_action");
        }
        let time = |value: &Value| words(value).parse::<u64>().unwrap_or(u64::MAX);
        let expiry = &limits["expiry"];
        let days = expiry["after_days"].as_u64().unwrap_or(0);
        let until = time(&run.value(&expiry["timestamp"])).saturating_add(days * 86_400);
        if expiry.is_object() && until < now() / 1_000_000 {
            return Err("button_expired");
        }
        Ok(true)
    }

    /// The user sent the form of a run, or pressed a button that it waits for.
    pub fn resume(&mut self, me: &str, key: &str, values: &Value, token: &str) -> Option<Answer> {
        let mut run = self.workflows.builder.runs.waiting.remove(key)?;
        token.clone_into(&mut run.token);
        let id = run.at["id"].as_str().unwrap_or_default().to_owned();
        let is_form = run.at["function_id"] == FORM;
        for (name, value) in values.as_object().into_iter().flatten() {
            let mut answer = given(&value["value"]);
            if let Some(files) = value["value"]["files"].as_array() {
                // The steps after it write files as links.
                let link = |file: &Value| {
                    Some(self.file_info.get(file["id"].as_str()?)?["permalink"].clone())
                };
                answer = files.iter().filter_map(link).collect();
            }
            for start in [format!("steps.{id}"), "$this.form".to_owned()] {
                run.values
                    .insert(format!("{{{{{start}.fields.{name}}}}}"), answer.clone());
            }
        }
        let who = if is_form {
            "submit_user"
        } else {
            "interactivity"
        };
        run.values
            .insert(format!("{{{{steps.{id}.{who}}}}}"), json!(me));
        run.values.insert(
            format!("{{{{steps.{id}.action}}}}"),
            values["action"].clone(),
        );
        if is_form {
            self.log_step(
                &run,
                FORM,
                "SUCCESS",
                said("{user} filled out the form", &[("user", "USER", me)]),
            );
            // The step whose fields the form asked for runs right after it.
            let next = &run.at["inputs"]["on_submit_function_config"]["value"];
            if next.is_object() {
                let next = next.clone();
                run.steps.push_front(next);
            }
        }
        self.go_on(run);
        Some(Ok(json!({})))
    }

    /// The cells of a new item from the settings of a step.
    fn list_cells(&self, list: &str, given: &Value) -> Result<Vec<Value>, &'static str> {
        let info = self.file_info.get(list).ok_or("list_not_found")?;
        let columns = info["list_metadata"]["schema"].as_array();
        let columns = columns.into_iter().flatten().filter_map(|column| {
            let id = column["id"].as_str()?;
            let value = words(&given[id]);
            if value.is_empty() {
                return None;
            }
            let mut cell = json!({"column_id": id});
            let (key, value) = match column["type"].as_str()? {
                "text" | "rich_text" => ("rich_text", json!([{"type": "rich_text", "elements": [{"type": "rich_text_section", "elements": [{"type": "text", "text": value}]}]}])),
                "date" | "todo_due_date" => ("date", json!([value])),
                "number" => ("number", json!([value.parse::<f64>().ok()?])),
                "checkbox" | "todo_completed" => ("checkbox", json!(value == "true")),
                "user" | "people" | "todo_assignee" => ("user", json!([value])),
                "channel" => ("channel", json!([value])),
                "select" => ("select", json!([value])),
                _ => return None,
            };
            cell[key] = value;
            Some(cell)
        });
        Ok(columns.collect())
    }
}
