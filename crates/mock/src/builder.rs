//! The workflow builder: changes workflows, and runs the ones that the user made.
//!
//! The calls and the shape of a step come from Slack's own client. The list of steps, the place
//! where a new step goes and how a branch runs are guesses, because no real answer was seen.

use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

use serde_json::{Map, Value, json};

use crate::runs::Runs;
use crate::seed::ME;
use crate::world::{World, now};

type Params = HashMap<String, String>;
type Answer = Result<Value, &'static str>;

pub const FORM: &str = "Fn010N";
pub const SWITCH: &str = "Fn0201";
pub const LOOP: &str = "Fn0203";

/// What the user made with the builder.
#[derive(Default)]
pub struct Builder {
    /// Workflows by ID, as `functions.workflows.getLatest` answers them.
    pub made: BTreeMap<String, Value>,
    /// Their triggers by ID.
    pub triggers: BTreeMap<String, Value>,
    /// Who can use a trigger and copy a workflow, by ID.
    allowed: BTreeMap<String, Value>,
    /// The version that people run, as the workflow was when the user published it.
    out: BTreeMap<String, Value>,
    pub runs: Runs,
    /// How many steps ran.
    pub next_run: u32,
    next: u32,
}

fn known() -> &'static Value {
    static KNOWN: OnceLock<Value> = OnceLock::new();
    KNOWN.get_or_init(|| {
        serde_json::from_str(include_str!("workflow_steps.json")).expect("the list of steps")
    })
}

pub fn function(id: &str) -> Result<Value, &'static str> {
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

/// Puts a step after another one. Without one it comes first, and after a branch or a loop it is
/// the first step in it.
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
            Some("case" | "loop") if !is_case => {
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
        if step["type"] == "loop" {
            let item = json!({"name": "item", "title": "Current item", "type": step["loop_config"]["item_type"], "source": "steps", "source_id": id});
            out.insert(format!("{{{{steps.{id}.item}}}}"), item);
        }
        let both = [&step["function"], &step["wrapped_function"]];
        let outputs = both.map(|one| one["output_parameters"].as_array());
        for one in outputs.into_iter().flatten().flatten() {
            let name = one["name"].as_str().unwrap_or_default();
            if name == "fields" {
                continue;
            }
            let mut output = one.clone();
            if name == "collection" {
                let kind = &step["inputs"]["slack_type"]["value"];
                output["items"] = json!({"type": kind});
            }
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
        let out = builder.out.get(workflow["id"].as_str()?);
        let workflow = out
            .filter(|_| workflow["is_published"] == true)
            .unwrap_or(workflow);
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
        // A form can ask for the settings of another step, which then runs with the answers.
        let next = &sent["inputs"]["on_submit_function_config"]["value"]["function_id"];
        if let Some(next) = next.as_str() {
            step["wrapped_function"] = function(next)?;
        }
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
                if params.contains_key("icon_url") {
                    for size in ["image_36", "image_72", "image_192"] {
                        workflow["app"]["icons"][size] = json!(text("icon_url"));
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
                let version = workflow["last_published_version_id"].as_str();
                let version = version.and_then(|id| id.parse::<u32>().ok()).unwrap_or(0) + 1;
                workflow["is_published"] = json!(true);
                workflow["last_published_version_id"] = json!(version.to_string());
                workflow["last_published_date"] = json!(seconds);
                workflow["unpublished_change_count"] = json!(0);
                let workflow = workflow.clone();
                let out = &mut self.workflows.builder.out;
                out.insert(text("workflow_id").to_owned(), workflow.clone());
                Ok(answer(&workflow))
            }
            "functions.workflows.restoreFromVersion" => {
                let kept = self.workflows.builder.out.get(text("workflow_id"));
                let kept =
                    kept.filter(|kept| kept["last_published_version_id"] == text("version_id"));
                let mut kept = kept.cloned().ok_or("version_not_found")?;
                let workflow = self.made(params)?;
                for key in [
                    "title",
                    "description",
                    "app",
                    "collaborators",
                    "is_published",
                ] {
                    kept[key] = workflow[key].take();
                }
                *workflow = kept;
                Ok(answer(workflow))
            }
            "functions.workflows.export" => {
                let workflow = self.made(params)?.clone();
                let triggers = self.workflows.builder.triggers.values();
                let mine = |one: &&Value| one["workflow_app_id"] == workflow["app_id"];
                let mut triggers: Vec<Value> = triggers.filter(mine).cloned().collect();
                for trigger in &mut triggers {
                    // The channels of an event do not go along.
                    if trigger["event"]["channel_ids"].is_array() {
                        trigger["event"]["channel_ids"] = json!([]);
                    }
                }
                Ok(json!({"workflow": workflow, "triggers": triggers}))
            }
            "functions.workflows.import" => self.import(me, params),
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
                builder.out.remove(text("workflow_id"));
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
                    "installed_apps" => "app",
                    _ => "",
                };
                let all = known()["functions"].as_array().into_iter().flatten();
                let mut all: Vec<Value> = all.filter(|one| one["type"] == kind).cloned().collect();
                for one in all.iter_mut().filter(|one| one["app"].is_object()) {
                    let id = one["app_id"].as_str().unwrap_or_default();
                    one["app"]["icons"]["image_72"] =
                        json!(format!("{}/public/avatar/{id}.png", self.base()));
                }
                Ok(json!({"functions": all, "response_metadata": {"next_cursor": ""}}))
            }
            // The server keeps the picture, and does not cut it.
            "avatars.upload" => {
                let picture = params.get("image").ok_or("no_image")?;
                Ok(json!({"id": picture, "url": picture}))
            }
            "avatars.crop" => {
                let sides: Vec<_> = text("cropbox").split(',').collect();
                if sides.len() != 3 || sides.iter().any(|side| side.parse::<u32>().is_err()) {
                    return Err("bad_image");
                }
                Ok(json!({"url": params.get("avatar").ok_or("invalid_arguments")?}))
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
                let filters = parsed(params, "filters");
                let runs = &self.workflows.builder.runs;
                let events = runs.list(text("workflow_id"), &filters);
                Ok(json!({"workflow_events": events, "response_metadata": {"next_cursor": ""}}))
            }
            "workflows.activity.get" => {
                let runs = &self.workflows.builder.runs;
                let event = runs.event(text("workflow_id"), text("workflow_execution_id"));
                Ok(json!({"workflow_event": event.ok_or("workflow_execution_not_found")?}))
            }
            "workflows.activity.export" => Ok(json!({})),
            _ => Err("unknown_method"),
        }
    }

    /// Makes a workflow from a file that `functions.workflows.export` gave.
    fn import(&mut self, me: &str, params: &Params) -> Answer {
        let (sent, triggers) = (parsed(params, "workflow"), parsed(params, "triggers"));
        let steps = sent["steps"].as_array().ok_or("invalid_file")?;
        let title = sent["title"].as_str().ok_or("invalid_file")?;
        fn is_known(step: &Value) -> bool {
            let mut inner = step["steps"].as_array().into_iter().flatten();
            function(step["function_id"].as_str().unwrap_or_default())
                .is_ok_and(|known| known["type"] != "app")
                && inner.all(is_known)
        }
        if !steps.iter().all(is_known) {
            return Err("unsupported_step_type");
        }
        let about = sent["description"].as_str().unwrap_or_default();
        let made = HashMap::from([
            ("title".to_owned(), title.to_owned()),
            ("description".to_owned(), about.to_owned()),
        ]);
        let made = self.builder_call(me, "functions.workflows.create", &made)?;
        let id = made["workflow"]["id"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let (mut steps, mut inputs) = (
            sent["steps"].to_string(),
            sent["input_parameters"].to_string(),
        );
        for trigger in triggers.as_array().into_iter().flatten() {
            let old = trigger["id"].as_str().ok_or("invalid_trigger_config")?;
            let new = format!("Ft0MADE{:03}", self.workflows.builder.next + 1);
            let kind = trigger["type"].as_str().ok_or("invalid_trigger_config")?;
            let detail = if kind == "scheduled" {
                "schedule"
            } else {
                kind
            };
            let trigger = HashMap::from([
                ("type".to_owned(), kind.to_owned()),
                (detail.to_owned(), trigger[detail].to_string()),
                (
                    "inputs".to_owned(),
                    trigger["inputs"].to_string().replace(old, &new),
                ),
                (
                    "workflow_app_id".to_owned(),
                    made["workflow"]["app_id"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                ),
            ]);
            self.save_trigger(true, &trigger)?;
            steps = steps.replace(old, &new);
            inputs = inputs.replace(old, &new);
        }
        let read = |text: &str| serde_json::from_str::<Value>(text).unwrap_or_default();
        let steps = read(&steps);
        let steps = steps.as_array().into_iter().flatten();
        let steps: Vec<Value> = steps
            .map(|step| self.step(step))
            .collect::<Result<_, _>>()?;
        let builder = &mut self.workflows.builder;
        let workflow = builder.made.get_mut(&id).ok_or("internal_error")?;
        workflow["steps"] = steps.into();
        workflow["input_parameters"] = read(&inputs);
        let is_ready = |step: &Value| {
            let all = step["function"]["input_parameters"].as_array();
            let mut all = all.into_iter().flatten();
            all.all(|one| {
                let name = one["name"].as_str().unwrap_or_default();
                one["is_required"] != true
                    || one["is_hidden"] == true
                    || !step["inputs"][name]["value"].is_null()
            })
        };
        let valid = workflow["steps"]
            .as_array()
            .is_some_and(|steps| steps.iter().all(is_ready));
        let mut out = answer(workflow);
        out["is_valid"] = valid.into();
        Ok(out)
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
        builder
            .out
            .insert("Wf0GOODMORNING".into(), workflow.clone());
        builder.runs.seed(ME);
        builder.made.insert("Wf0GOODMORNING".into(), workflow);
        let about = &known()["trigger_types"][0]["available_data"];
        let url = crate::workflows::url("Ft0GOODMORNING");
        let trigger = json!({"id": "Ft0GOODMORNING", "type": "shortcut", "shortcut": {"schema": {}}, "shortcut_url": url, "share_url": url,
            "workflow_app_id": "A0GOODMORNING", "available_data": about, "date_created": 1_760_000_000, "date_updated": 1_766_000_000,
            "inputs": {"Ft0GOODMORNING__user_id": {"value": "{{data.user_id}}"}, "Ft0GOODMORNING__channel_id": {"value": "{{data.channel_id}}"}}});
        builder.triggers.insert("Ft0GOODMORNING".into(), trigger);
    }
}
