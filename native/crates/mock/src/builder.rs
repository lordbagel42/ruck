//! The workflow builder: changes workflows, and runs the ones that the user made.
//!
//! The calls and the shape of a step come from Slack's own client. The list of steps, the place
//! where a new step goes and how a branch runs are guesses, because no real answer was seen.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::OnceLock;

use serde_json::{Map, Value, json};

use crate::seed::ME;
use crate::world::{World, now};

type Params = HashMap<String, String>;
type Answer = Result<Value, &'static str>;

const FORM: &str = "Fn010N";
const SWITCH: &str = "Fn0201";

/// What the user made with the builder.
#[derive(Default)]
pub struct Builder {
    /// Workflows by ID, as `functions.workflows.getLatest` answers them.
    pub made: BTreeMap<String, Value>,
    /// Their triggers by ID.
    pub triggers: BTreeMap<String, Value>,
    /// Who can use a trigger and copy a workflow, by ID.
    allowed: BTreeMap<String, Value>,
    runs: Vec<Value>,
    /// Runs that wait for a form or a button.
    waiting: BTreeMap<String, Run>,
    next: u32,
}

/// A workflow that runs.
struct Run {
    workflow: String,
    me: String,
    /// What each variable holds.
    values: BTreeMap<String, Value>,
    /// The steps to come.
    steps: VecDeque<Value>,
    /// Its place in the activity log.
    log: usize,
    /// The step that it waits for.
    at: Value,
    /// The token of what the user did last. The client opens a window only for its own token.
    token: String,
}

fn known() -> &'static Value {
    static KNOWN: OnceLock<Value> = OnceLock::new();
    KNOWN.get_or_init(|| {
        serde_json::from_str(include_str!("workflow_steps.json")).expect("the list of steps")
    })
}

fn function(id: &str) -> Result<Value, &'static str> {
    if id == SWITCH {
        return Ok(
            json!({"id": SWITCH, "callback_id": "switch_step", "title": "Branch workflow", "type": "utility", "input_parameters": [], "output_parameters": []}),
        );
    }
    let mut all = known()["functions"].as_array().into_iter().flatten();
    let found = all.find(|one| one["id"] == id);
    found.cloned().ok_or("function_not_found")
}

fn children(step: &mut Value) -> Option<&mut Vec<Value>> {
    step["steps"].as_array_mut()
}

fn find<'a>(steps: &'a mut [Value], id: &str) -> Option<&'a mut Value> {
    for step in steps {
        if step["id"] == id {
            return Some(step);
        }
        let inner = step["steps"].as_array_mut();
        if let Some(found) = inner.and_then(|inner| find(inner, id)) {
            return Some(found);
        }
    }
    None
}

/// Takes a step out of the list, and the switch that then has no branches.
fn take(steps: &mut Vec<Value>, id: &str) -> Option<Value> {
    if let Some(at) = steps.iter().position(|step| step["id"] == id) {
        return Some(steps.remove(at));
    }
    let mut taken = None;
    for step in &mut *steps {
        taken = children(step).and_then(|inner| take(inner, id));
        if taken.is_some() {
            break;
        }
    }
    steps.retain(|step| step["type"] != "switch" || step["steps"][0].is_object());
    taken
}

/// Puts a step after another one. Without one it comes first, and after a branch it is the first
/// step of that branch.
fn place(steps: &mut Vec<Value>, step: Value, after: &str) -> Result<(), Value> {
    if after.is_empty() {
        steps.insert(0, step);
        return Ok(());
    }
    let mut step = step;
    if let Some(at) = steps.iter().position(|one| one["id"] == after) {
        let is_case = step["type"] == "case";
        match steps[at]["type"].as_str() {
            Some("switch") if is_case => {
                children(&mut steps[at])
                    .expect("a switch has branches")
                    .push(step);
            }
            // The client names the step before the switch when it adds the first branch.
            Some("function")
                if is_case && steps.get(at + 1).is_some_and(|one| one["type"] == "switch") =>
            {
                children(&mut steps[at + 1])
                    .expect("a switch has branches")
                    .push(step);
            }
            Some("case") if !is_case => {
                children(&mut steps[at])
                    .expect("a branch has steps")
                    .insert(0, step);
            }
            _ => steps.insert(at + 1, step),
        }
        return Ok(());
    }
    for one in steps {
        if let Some(inner) = children(one) {
            match place(inner, step, after) {
                Ok(()) => return Ok(()),
                Err(back) => step = back,
            }
        }
    }
    Err(step)
}

/// What the steps give to the ones after them.
fn variables(steps: &[Value], out: &mut Map<String, Value>) {
    for step in steps {
        let id = step["id"].as_str().unwrap_or_default();
        let questions = step["inputs"]["fields"]["value"]["elements"].as_array();
        for one in questions.into_iter().flatten() {
            let name = one["name"].as_str().unwrap_or_default();
            let mut answer = one.clone();
            answer["title"] = json!(format!(
                "Answer to: {}",
                one["title"].as_str().unwrap_or_default()
            ));
            answer["source"] = json!("steps");
            answer["source_id"] = json!(id);
            out.insert(format!("{{{{steps.{id}.fields.{name}}}}}"), answer);
        }
        let outputs = step["function"]["output_parameters"].as_array();
        for one in outputs.into_iter().flatten() {
            let name = one["name"].as_str().unwrap_or_default();
            if name == "fields" {
                continue;
            }
            let mut output = one.clone();
            output["source"] = json!("steps");
            output["source_id"] = json!(id);
            out.insert(format!("{{{{steps.{id}.{name}}}}}"), output);
        }
        if let Some(inner) = step["steps"].as_array() {
            variables(inner, out);
        }
    }
}

fn answer(workflow: &Value) -> Value {
    let mut known = Map::new();
    let steps = workflow["steps"].as_array();
    variables(steps.map_or(&[][..], Vec::as_slice), &mut known);
    json!({"decorated_workflow": workflow, "workflow": workflow, "available_data": known, "expression_data": {}})
}

fn parsed(params: &Params, key: &str) -> Value {
    let given = params.get(key).map_or("", String::as_str);
    serde_json::from_str(given).unwrap_or(Value::Null)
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
            json!({"text": plain(&label), "value": label})
        })
        .collect();
    let kind = one["type"].as_str().unwrap_or_default();
    let inner = one["items"]["type"].as_str().unwrap_or_default();
    let look = one["display_type"].as_str().unwrap_or_default();
    let mut element = match (kind.rsplit('/').next(), look) {
        (_, "checkboxes") => json!({"type": "checkboxes", "options": options}),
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
        return one["text"]["text"].clone();
    }
    if let Some(all) = value["selected_options"].as_array() {
        return all.iter().map(|one| one["text"]["text"].clone()).collect();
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

fn words(value: &Value) -> String {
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
    fn made(&mut self, params: &Params) -> Result<&mut Value, &'static str> {
        let id = params.get("workflow_id").map_or("", String::as_str);
        let made = &mut self.workflows.builder.made;
        made.get_mut(id).ok_or("workflow_not_found")
    }

    /// A trigger that the user made, with its workflow.
    pub fn made_trigger(&self, id: &str) -> Option<Value> {
        let builder = &self.workflows.builder;
        let mut trigger = builder.triggers.get(id)?.clone();
        let app = trigger["workflow_app_id"].as_str().unwrap_or_default();
        let workflow = builder.made.values().find(|one| one["app_id"] == app)?;
        trigger["name"] = workflow["title"].clone();
        trigger["description"] = workflow["description"].clone();
        let mut inner = json!({"type": "workflow", "callback_id": "workflow", "input_parameters": [], "output_parameters": []});
        for key in ["title", "description", "app_id", "app"] {
            inner[key] = workflow[key].clone();
        }
        inner["workflow_id"] = workflow["id"].clone();
        inner["id"] = json!(format!("Fn{}", workflow["id"].as_str()?));
        trigger["workflow"] = inner;
        trigger["workflow_details"] = workflow.clone();
        Some(trigger)
    }

    /// Changes a workflow, and marks that it differs from what people run.
    fn change_steps(
        &mut self,
        params: &Params,
        change: impl FnOnce(&mut Vec<Value>) -> Result<(), &'static str>,
    ) -> Answer {
        let workflow = self.made(params)?;
        let steps = workflow["steps"].as_array_mut().ok_or("internal_error")?;
        change(steps)?;
        let inputs = parsed(params, "input_parameters");
        if inputs.is_object() {
            workflow["input_parameters"] = inputs;
        }
        let count = workflow["unpublished_change_count"].as_u64().unwrap_or(0);
        workflow["unpublished_change_count"] = json!(count + 1);
        workflow["date_updated"] = json!(now() / 1_000_000);
        Ok(answer(workflow))
    }

    /// Reads a step that the client sent, with the steps in it.
    fn step(&mut self, sent: &Value) -> Answer {
        let id = sent["function_id"]
            .as_str()
            .ok_or("invalid_arguments: step")?;
        let kind = sent["type"].as_str().unwrap_or("function");
        let mut step = sent.clone();
        step["function"] = function(id)?;
        step["type"] = json!(kind);
        step["step_type"] = json!(kind);
        if step["id"].is_null() {
            self.workflows.builder.next += 1;
            step["id"] = json!(format!("Sf{:07}", self.workflows.builder.next));
        }
        if step["inputs"].is_null() {
            step["inputs"] = json!({});
        }
        if kind != "function" {
            let inner = sent["steps"].as_array().cloned().unwrap_or_default();
            let inner: Result<Vec<Value>, _> = inner.iter().map(|one| self.step(one)).collect();
            step["steps"] = inner?.into();
        }
        Ok(step)
    }

    pub fn builder_call(&mut self, me: &str, method: &str, params: &Params) -> Answer {
        let text = |key: &str| params.get(key).map_or("", String::as_str);
        let seconds = now() / 1_000_000;
        match method {
            "functions.workflows.create" => {
                let title = text("title");
                if title.is_empty() {
                    return Err("invalid_arguments");
                }
                self.workflows.builder.next += 1;
                let number = self.workflows.builder.next;
                let (id, app) = (format!("Wf0MADE{number:03}"), format!("A0MADE{number:03}"));
                let icon = format!("{}/public/avatar/{app}.png", self.base());
                let workflow = json!({"id": id, "callback_id": "workflow", "title": title, "description": text("description"),
                    "app_id": app, "app": {"id": app, "name": title, "is_workflow_app": true, "icons": {"image_36": icon, "image_72": icon, "image_192": icon}},
                    "team_id": self.team["id"], "steps": [], "input_parameters": {}, "output_parameters": {}, "is_published": false, "is_billable": false,
                    "collaborators": [me], "creator_id": me, "date_created": seconds, "date_updated": seconds, "unpublished_change_count": 0, "source": "workflow_builder"});
                self.workflows.builder.made.insert(id, workflow.clone());
                Ok(json!({"workflow": workflow}))
            }
            "functions.workflows.get" | "functions.workflows.getLatest" => {
                Ok(answer(self.made(params)?))
            }
            "functions.workflows.getIsRestricted" => Ok(json!({"is_restricted": false})),
            "functions.workflows.update" => {
                let workflow = self.made(params)?;
                for key in ["title", "description"] {
                    if params.contains_key(key) {
                        workflow[key] = json!(text(key));
                    }
                }
                workflow["app"]["name"] = workflow["title"].clone();
                let inputs = parsed(params, "input_parameters");
                if inputs.is_object() {
                    workflow["input_parameters"] = inputs;
                }
                Ok(answer(workflow))
            }
            "functions.workflows.publish" => {
                let app = self.made(params)?["app_id"].clone();
                let mut triggers = self.workflows.builder.triggers.values();
                let trigger = triggers.find(|trigger| trigger["workflow_app_id"] == app);
                let given = trigger.ok_or("no_trigger_found")?["inputs"].clone();
                let workflow = self.made(params)?;
                if !workflow["steps"][0].is_object() {
                    return Err("no_steps_found");
                }
                // A step can only use what the trigger hands over and the workflow takes.
                let steps = workflow["steps"].to_string();
                for part in steps.split("{{inputs.").skip(1) {
                    let name = part.split("}}").next().unwrap_or_default();
                    if workflow["input_parameters"][name].is_null() || given[name].is_null() {
                        return Err("parameter_validation_failed");
                    }
                }
                workflow["is_published"] = json!(true);
                workflow["last_published_version_id"] = json!("1");
                workflow["last_published_date"] = json!(seconds);
                workflow["unpublished_change_count"] = json!(0);
                Ok(answer(workflow))
            }
            "functions.workflows.unpublish" => {
                let workflow = self.made(params)?;
                workflow["is_published"] = json!(false);
                Ok(answer(workflow))
            }
            "functions.shortcuts.copy" => {
                let from = self.made(params)?.clone();
                let mut triggers = self.workflows.builder.triggers.values();
                let trigger = triggers.find(|trigger| trigger["workflow_app_id"] == from["app_id"]);
                let mut trigger = trigger.cloned().ok_or("unknown_trigger_id")?;
                let made = self.builder_call(me, "functions.workflows.create", params)?;
                let mut workflow = made["workflow"].clone();
                let id = workflow["id"].as_str().unwrap_or_default().to_owned();
                self.workflows.builder.next += 1;
                let new = format!("Ft0MADE{:03}", self.workflows.builder.next);
                let old = trigger["id"].as_str().unwrap_or_default().to_owned();
                // What the steps use has the ID of the trigger in its name.
                let renamed = |value: &Value| -> Value {
                    let text = value.to_string().replace(&old, &new);
                    serde_json::from_str(&text).unwrap_or_default()
                };
                workflow["steps"] = renamed(&from["steps"]);
                workflow["input_parameters"] = renamed(&from["input_parameters"]);
                workflow["description"] = from["description"].clone();
                trigger = renamed(&trigger);
                trigger["workflow_app_id"] = workflow["app_id"].clone();
                let builder = &mut self.workflows.builder;
                builder.made.insert(id, workflow.clone());
                builder.triggers.insert(new, trigger.clone());
                Ok(json!({"trigger": trigger, "decorated_workflow": workflow}))
            }
            "functions.workflows.delete" => {
                let app = self.made(params)?["app_id"].clone();
                let builder = &mut self.workflows.builder;
                builder.made.remove(text("workflow_id"));
                builder
                    .triggers
                    .retain(|_, trigger| trigger["workflow_app_id"] != app);
                Ok(json!({}))
            }
            "functions.workflows.collaborators.add"
            | "functions.workflows.collaborators.remove" => {
                let ids: Vec<String> = text("collaborator_ids")
                    .split(',')
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
                    .collect();
                if ids.is_empty() {
                    return Err("invalid_arguments");
                }
                let workflow = self.made(params)?;
                let known = workflow["collaborators"].as_array().cloned();
                let mut known = known.unwrap_or_default();
                known.retain(|one| !ids.iter().any(|id| one == id));
                if method.ends_with("add") {
                    known.extend(ids.into_iter().map(Value::from));
                }
                if known.is_empty() {
                    return Err("cannot_remove_last_collaborator");
                }
                workflow["collaborators"] = known.into();
                Ok(answer(workflow))
            }
            "functions.workflows.permissions.copy.list" | "workflows.triggers.permissions.list" => {
                let allowed = &self.workflows.builder.allowed;
                let id = text(if method.starts_with("workflows") {
                    "trigger_id"
                } else {
                    "workflow_id"
                });
                let known = allowed.get(id).cloned();
                Ok(known.unwrap_or_else(|| json!({"permission_type": "everyone"})))
            }
            "functions.workflows.permissions.copy.set" | "workflows.triggers.permissions.set" => {
                let id = text(if method.starts_with("workflows") {
                    "trigger_id"
                } else {
                    "workflow_id"
                });
                let list = |key: &str| -> Vec<&str> {
                    text(key).split(',').filter(|id| !id.is_empty()).collect()
                };
                let allowed = json!({"permission_type": text("permission_type"), "user_ids": list("user_ids"), "channel_ids": list("channel_ids")});
                let known = &mut self.workflows.builder.allowed;
                known.insert(id.to_owned(), allowed.clone());
                Ok(allowed)
            }
            "functions.list" => {
                let kind = match text("function_type") {
                    "builtins" => "builtin",
                    "utilities" => "utility",
                    _ => "",
                };
                let all = known()["functions"].as_array().into_iter().flatten();
                let all: Vec<&Value> = all.filter(|one| one["type"] == kind).collect();
                Ok(json!({"functions": all, "response_metadata": {"next_cursor": ""}}))
            }
            "functions.workflows.steps.add" => {
                let step = self.step(&parsed(params, "step"))?;
                let after = text("after_step_id").to_owned();
                self.change_steps(params, |steps| {
                    place(steps, step, &after).map_err(|_| "step_not_found")
                })
            }
            "functions.workflows.steps.update" => {
                let step = self.step(&parsed(params, "step"))?;
                self.change_steps(params, |steps| {
                    let id = step["id"].as_str().unwrap_or_default();
                    let known = find(steps, id).ok_or("step_not_found")?;
                    let inner = known["steps"].take();
                    *known = step;
                    if inner.is_array() {
                        known["steps"] = inner;
                    }
                    Ok(())
                })
            }
            "functions.workflows.steps.delete" => self.change_steps(params, |steps| {
                take(steps, text("step_id")).ok_or("step_not_found")?;
                Ok(())
            }),
            "functions.workflows.steps.move" => self.change_steps(params, |steps| {
                let step = take(steps, text("step_id")).ok_or("step_not_found")?;
                place(steps, step, text("after_step_id")).map_err(|_| "step_not_found")
            }),
            "functions.workflows.steps.inputs.dynamicOptions.get" => {
                let list = parsed(params, "inputs")["list_id"].clone();
                let list = list.as_str().ok_or("function_invalid_inputs")?;
                Ok(json!({"options": self.list_columns(list)?}))
            }
            "workflows.triggers.types.list" => {
                let all = known()["trigger_types"].as_array().into_iter().flatten();
                let all: Vec<Value> = all
                    .map(|one| json!({"trigger_type": one, "is_available_to_user": true}))
                    .collect();
                Ok(json!({"trigger_types": all}))
            }
            "workflows.triggers.create" | "workflows.triggers.update" => {
                self.save_trigger(method.ends_with("create"), params)
            }
            "workflows.triggers.delete" => {
                let triggers = &mut self.workflows.builder.triggers;
                triggers
                    .remove(text("trigger_id"))
                    .ok_or("trigger_not_found")?;
                Ok(json!({}))
            }
            "workflows.activity.list" => {
                let id = text("workflow_id");
                let runs = &self.workflows.builder.runs;
                let status = parsed(params, "filters")["workflow_instance_status"].clone();
                let runs = runs.iter().filter(|run| run["workflow_id"] == id);
                let runs = runs.filter(|run| !status.is_string() || run["status"] == status);
                let runs: Vec<&Value> = runs.rev().collect();
                Ok(json!({"workflow_events": runs, "response_metadata": {"next_cursor": ""}}))
            }
            _ => Err("unknown_method"),
        }
    }

    fn save_trigger(&mut self, new: bool, params: &Params) -> Answer {
        let text = |key: &str| params.get(key).map_or("", String::as_str);
        // The client names a new one by a number that only it knows.
        let id = if new {
            self.workflows.builder.next += 1;
            format!("Ft0MADE{:03}", self.workflows.builder.next)
        } else {
            text("trigger_id").to_owned()
        };
        let triggers = &mut self.workflows.builder.triggers;
        let mut trigger = if new {
            json!({"id": id, "date_created": now() / 1_000_000, "is_published": true})
        } else {
            triggers.get(&id).cloned().ok_or("trigger_not_found")?
        };
        let kind = text("type").to_owned();
        if !["shortcut", "scheduled", "event", "webhook"].contains(&&*kind) {
            return Err("invalid_trigger_type");
        }
        let detail = parsed(
            params,
            if kind == "scheduled" {
                "schedule"
            } else {
                &kind
            },
        );
        if !detail.is_object() {
            return Err("invalid_trigger_config");
        }
        for old in ["shortcut", "schedule", "event", "webhook"] {
            trigger[old] = Value::Null;
        }
        trigger[if kind == "scheduled" {
            "schedule"
        } else {
            &kind
        }] = detail.clone();
        let types = known()["trigger_types"].as_array().into_iter().flatten();
        let about = types
            .filter(|one| one["type"] == kind.as_str())
            .find(|one| kind != "event" || one["subtype"] == detail["event_type"])
            .ok_or("invalid_event_type")?;
        trigger["subtype"] = about["subtype"].clone();
        trigger["available_data"] = about["available_data"].clone();
        for (key, about) in detail["schema"].as_object().into_iter().flatten() {
            if about["type"].is_null() || about["name"].is_null() {
                return Err("invalid_trigger_config");
            }
            trigger["available_data"][format!("{{{{data.{key}}}}}")] = about.clone();
        }
        trigger["type"] = json!(kind);
        let inputs = parsed(params, "inputs");
        trigger["inputs"] = if inputs.is_object() {
            inputs
        } else {
            json!({})
        };
        trigger["date_updated"] = json!(now() / 1_000_000);
        if new {
            trigger["workflow_app_id"] = json!(text("workflow_app_id"));
        }
        if kind == "shortcut" {
            trigger["shortcut_url"] = json!(crate::workflows::url(&id));
            trigger["share_url"] = trigger["shortcut_url"].clone();
        }
        if kind == "webhook" {
            trigger["webhook_url"] = json!(format!(
                "https://hooks.slack.com/triggers/T0MOCK0001/{id}/0123456789abcdef"
            ));
        }
        triggers.insert(id.clone(), trigger);
        let trigger = self.made_trigger(&id).ok_or("workflow_not_found")?;
        Ok(json!({"trigger": trigger}))
    }

    // ---- running ----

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
        let builder = &mut self.workflows.builder;
        let log = builder.runs.len();
        builder.runs.push(json!({"workflow_id": workflow["id"], "workflow_execution_id": format!("Wx{log:07}"), "status": "PENDING", "actor_id": me,
            "last_updated": now(), "last_activity": "", "child_execution_details": {"total_count": 0, "error_count": 0}}));
        let run = Run {
            workflow: workflow["id"].as_str().unwrap_or_default().to_owned(),
            me: me.to_owned(),
            values,
            steps: steps.into(),
            log,
            at: Value::Null,
            token: token.to_owned(),
        };
        self.go_on(run)
    }

    /// Runs steps until one waits for a person.
    fn go_on(&mut self, mut run: Run) -> Answer {
        while let Some(step) = run.steps.pop_front() {
            let id = step["id"].as_str().unwrap_or_default().to_owned();
            let input = |name: &str| run.value(&step["inputs"][name]["value"]);
            match step["function_id"].as_str().unwrap_or_default() {
                SWITCH => {
                    let mut cases = step["steps"].as_array().into_iter().flatten();
                    let chosen = cases.find(|case| run.holds(case)).cloned();
                    let inner = chosen.and_then(|case| case["steps"].as_array().cloned());
                    for one in inner.unwrap_or_default().into_iter().rev() {
                        run.steps.push_front(one);
                    }
                }
                FORM => {
                    let fields = step["inputs"]["fields"]["value"]["elements"].as_array();
                    let blocks: Vec<Value> = fields.into_iter().flatten().map(question).collect();
                    let plain = |words: &str| json!({"type": "plain_text", "text": words});
                    let key = self.wait(run, &step);
                    let form = json!({"type": "modal", "app_id": "AWORKFLOW", "bot_id": "BWORKFLOW", "callback_id": key,
                        "title": plain(step["inputs"]["title"]["value"].as_str().unwrap_or("Form")), "submit": plain("Submit"), "close": plain("Cancel"),
                        "notify_on_close": true, "blocks": blocks});
                    let run = &self.workflows.builder.waiting[&key];
                    let (me, token) = (run.me.clone(), run.token.clone());
                    self.open_view(&me, &token, form);
                    return Ok(json!({}));
                }
                known @ ("Fn0102" | "Fn010M" | "Fn010P" | "Fn010F") => {
                    let place = match known {
                        "Fn010M" => {
                            let user = input("user_id");
                            let people = [words(&user), run.me.clone()];
                            self.direct_message(&people.into())?
                        }
                        "Fn010P" => words(&input("message_context")["channel_id"]),
                        _ => words(&input("channel_id")),
                    };
                    let mut blocks = input("message").as_array().cloned().unwrap_or_default();
                    let buttons = input("interactive_blocks").as_array().cloned();
                    let mut buttons = buttons.unwrap_or_default();
                    let stops = buttons.iter().any(|block| {
                        let all = block["elements"].as_array();
                        all.is_some_and(|all| all.iter().any(|one| one["url"].is_null()))
                    });
                    let key = format!("run:{}", self.workflows.builder.next + 1);
                    for block in &mut buttons {
                        block["block_id"] = json!(key);
                    }
                    blocks.extend(buttons);
                    let thread = input("message_context")["message_ts"].clone();
                    let workflow = &self.workflows.builder.made[&run.workflow];
                    let icon = workflow["app"]["icons"]["image_72"].clone();
                    let title = workflow["title"].clone();
                    let mut message = json!({"subtype": "bot_message", "username": title, "bot_id": "BWORKFLOW", "app_id": workflow["app_id"], "text": "", "blocks": blocks,
                        "bot_profile": {"id": "BWORKFLOW", "name": title, "app_id": workflow["app_id"], "icons": {"image_72": icon}, "is_workflow_bot": true}});
                    if thread.is_string() {
                        message["thread_ts"] = thread;
                    }
                    let sent = self.post(&place, message)?;
                    let context = json!({"channel_id": place, "message_ts": sent["ts"]});
                    run.values
                        .insert(format!("{{{{steps.{id}.message_context}}}}"), context);
                    if stops {
                        let waits = self.wait(run, &step);
                        debug_assert_eq!(waits, key);
                        return Ok(json!({}));
                    }
                }
                "Fn0133" => {
                    let list = words(&input("list_id"));
                    let cells = self.list_cells(&list, &input("columns"))?;
                    self.add_record(&run.me.clone(), &list, "zz", "", &cells)?;
                }
                // The others leave a mark in the log only.
                _ => {}
            }
        }
        self.log(&run, "SUCCESS");
        Ok(json!({}))
    }

    fn log(&mut self, run: &Run, status: &str) {
        let log = &mut self.workflows.builder.runs[run.log];
        log["status"] = json!(status);
        log["last_updated"] = json!(now());
    }

    fn wait(&mut self, mut run: Run, step: &Value) -> String {
        self.log(&run, "PENDING_USER_ACTION");
        let builder = &mut self.workflows.builder;
        builder.next += 1;
        let key = format!("run:{}", builder.next);
        run.at = step.clone();
        builder.waiting.insert(key.clone(), run);
        key
    }

    /// The user sent the form of a run, or pressed a button that it waits for.
    pub fn resume(&mut self, me: &str, key: &str, values: &Value, token: &str) -> Option<Answer> {
        let mut run = self.workflows.builder.waiting.remove(key)?;
        token.clone_into(&mut run.token);
        let id = run.at["id"].as_str().unwrap_or_default().to_owned();
        let answers = values.as_object().into_iter().flatten();
        for (name, value) in answers {
            let name = format!("{{{{steps.{id}.fields.{name}}}}}");
            run.values.insert(name, given(&value["value"]));
        }
        let who = if run.at["function_id"] == FORM {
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
        Some(self.go_on(run))
    }

    /// The fields of a list, as the step that adds an item asks for them.
    fn list_columns(&self, list: &str) -> Answer {
        let info = self.file_info.get(list).ok_or("list_not_found")?;
        let columns = info["list_metadata"]["schema"].as_array();
        let columns = columns.into_iter().flatten().filter_map(|column| {
            let kind = match column["type"].as_str()? {
                "text" | "rich_text" | "link" | "email" | "phone" => "string",
                "date" => "slack#/types/date",
                "number" | "currency" | "rating" => "number",
                "checkbox" | "todo_completed" => "boolean",
                "user" | "people" | "todo_assignee" => "slack#/types/user_id",
                "channel" => "slack#/types/channel_id",
                "select" => "string",
                "todo_due_date" => "slack#/types/date",
                _ => return None,
            };
            let choices = column["options"]["choices"].as_array().into_iter().flatten();
            let choices: Vec<Value> = choices.map(|one| json!({"value": one["value"], "label": one["label"]})).collect();
            let mut option = json!({"key": column["id"], "label": column["name"], "type": kind, "is_required": column["is_primary_column"] == true});
            if !choices.is_empty() {
                option["available_options"] = choices.into();
            }
            Some(option)
        });
        Ok(columns.collect())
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

    /// "Say good morning", which the user made before.
    pub fn seed_builder(&mut self) {
        let icon = format!("{}/public/avatar/A0GOODMORNING.png", self.base());
        let token = json!({"type": "workflowtoken", "id": "{{inputs.Ft0GOODMORNING__user_id}}", "data_type": "slack#/types/user_id"});
        let message = json!([{"type": "rich_text", "elements": [{"type": "rich_text_section", "elements": [
            {"type": "text", "text": "Good morning from "}, token, {"type": "text", "text": "! "}, {"type": "emoji", "name": "sunrise"},
            {"type": "text", "text": " What do you work on today?"}]}]}]);
        let step = json!({"id": "Sf0GOODMORNING", "function_id": "Fn0102", "type": "function", "step_type": "function",
            "function": function("Fn0102").expect("a known step"),
            "inputs": {"channel_id": {"value": "{{inputs.Ft0GOODMORNING__channel_id}}"}, "message": {"value": message}}});
        let title = "Say good morning";
        let workflow = json!({"id": "Wf0GOODMORNING", "callback_id": "workflow", "title": title,
            "description": "Greets the channel and asks what everybody does today", "app_id": "A0GOODMORNING",
            "app": {"id": "A0GOODMORNING", "name": title, "is_workflow_app": true, "icons": {"image_36": icon, "image_72": icon, "image_192": icon}},
            "team_id": self.team["id"], "steps": [step], "output_parameters": {}, "is_published": true, "last_published_version_id": "1",
            "input_parameters": {
                "Ft0GOODMORNING__user_id": {"name": "user_id", "title": "Person who used this workflow", "type": "slack#/types/user_id"},
                "Ft0GOODMORNING__channel_id": {"name": "channel_id", "title": "Channel where the workflow was used", "type": "slack#/types/channel_id"}},
            "last_published_date": 1_766_000_000, "date_created": 1_760_000_000, "date_updated": 1_766_000_000, "unpublished_change_count": 0,
            "collaborators": [ME], "creator_id": ME, "bot_user_id": "UDEPLOY", "source": "workflow_builder"});
        let builder = &mut self.workflows.builder;
        builder.made.insert("Wf0GOODMORNING".into(), workflow);
        let about = &known()["trigger_types"][0]["available_data"];
        let url = crate::workflows::url("Ft0GOODMORNING");
        let trigger = json!({"id": "Ft0GOODMORNING", "type": "shortcut", "shortcut": {"schema": {}}, "shortcut_url": url, "share_url": url,
            "workflow_app_id": "A0GOODMORNING", "available_data": about, "date_created": 1_760_000_000, "date_updated": 1_766_000_000,
            "inputs": {"Ft0GOODMORNING__user_id": {"value": "{{data.user_id}}"}, "Ft0GOODMORNING__channel_id": {"value": "{{data.channel_id}}"}}});
        builder.triggers.insert("Ft0GOODMORNING".into(), trigger);
    }
}
