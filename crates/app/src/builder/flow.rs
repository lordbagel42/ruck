//! A workflow as the builder knows it: how it starts, its steps, and what they give to each other.

use std::rc::Rc;

use serde_json::{Map, Value, json};
use taut_slack::Id;
use taut_slack::body::{self, Body, Inline};

/// Slack's names for the types of values start with this.
pub const TYPES: &str = "slack#/types/";
pub const FORM: &str = "open_form";
pub const SWITCH: &str = "Fn0201";
pub const CASE: &str = "Fn0202";
/// Slack's names for the step that repeats others, and for the one that makes a collection.
pub const REPEAT: &str = "loop_step";
pub const GATHER: &str = "lookup_entities";
/// Slack lets a workflow split into at most this many branches with a rule.
pub const BRANCHES: usize = 15;

fn word(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_owned()
}

fn list(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

/// The short name of a type, such as `user_id`.
pub fn short(kind: &str) -> &str {
    kind.strip_prefix(TYPES).unwrap_or(kind)
}

/// A setting of a step.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Param {
    pub name: String,
    pub title: String,
    /// The short name of its type.
    pub kind: String,
    /// The type of what is in it, where it is a list.
    pub item: String,
    pub required: bool,
    /// The values to choose from, with their labels.
    pub choices: Vec<(String, String)>,
    /// The function that says which fields it has, and the settings that it needs.
    pub asks: Option<(String, Vec<(String, String)>)>,
}

impl Param {
    pub fn read(value: &Value) -> Option<Self> {
        if value["is_hidden"] == true {
            return None;
        }
        let name = value["name"].as_str().or(value["key"].as_str())?.to_owned();
        let title = ["title", "label"]
            .iter()
            .find_map(|key| value[key].as_str());
        let of = |choice: &Value| {
            let id = word(choice, "value");
            let title = choice["title"].as_str().or(choice["label"].as_str());
            (id.clone(), title.map_or(id, str::to_owned))
        };
        let mut choices: Vec<_> = list(&value["choices"])
            .chain(list(&value["available_options"]))
            .map(of)
            .collect();
        if choices.is_empty() {
            let plain = list(&value["enum"]).filter_map(Value::as_str);
            choices = plain.map(|one| (one.to_owned(), one.to_owned())).collect();
        }
        let asks = &value["dynamic_options"];
        let asks = asks["function"].as_str().map(|function| {
            // `{{input_parameters.list_id}}` stands for another setting of the step.
            let needs = asks["inputs"].as_object().into_iter().flatten();
            let needs = needs.filter_map(|(name, value)| {
                let from = value["value"].as_str()?;
                let from = from.split("input_parameters.").nth(1)?;
                let from = from.trim_end_matches([' ', '}']);
                Some((name.clone(), from.to_owned()))
            });
            (function.to_owned(), needs.collect())
        });
        Some(Self {
            title: title.unwrap_or(&name).to_owned(),
            kind: short(value["type"].as_str().unwrap_or("string")).to_owned(),
            item: short(value["items"]["type"].as_str().unwrap_or_default()).to_owned(),
            required: value["is_required"] == true,
            choices,
            asks,
            name,
        })
    }
}

/// Something that a step gives to the ones after it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Output {
    pub name: String,
    pub title: String,
    pub kind: String,
    /// The type of what is in it, where it is a list.
    pub item: String,
}

/// Something that a step can do.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Function {
    pub id: String,
    pub name: String,
    pub title: String,
    pub about: String,
    pub category: String,
    /// The name and the picture of the app that it belongs to. Slack's own have none.
    pub app: Option<(String, Option<String>)>,
    /// Whether a form can ask for its settings.
    pub asks: bool,
    pub inputs: Vec<Param>,
    pub outputs: Vec<Output>,
}

impl Function {
    pub fn read(value: &Value) -> Option<Self> {
        let outputs = list(&value["output_parameters"]).filter(|one| one["is_hidden"] != true);
        let outputs = outputs.filter(|one| one["name"] != "fields" && one["type"] != "object");
        let app = (value["type"] == "app").then(|| {
            let icons = &value["app"]["icons"];
            let sizes = ["image_72", "image_64", "image_48", "image_32"];
            let picture = sizes.iter().find_map(|size| icons[size].as_str());
            (word(&value["app"], "name"), picture.map(str::to_owned))
        });
        Some(Self {
            id: value["id"].as_str()?.to_owned(),
            name: word(value, "callback_id"),
            title: word(value, "title"),
            about: word(value, "description"),
            category: match &app {
                Some((name, _)) => name.clone(),
                None => word(value, "category_label"),
            },
            asks: value["form_enabled"] == true,
            app,
            inputs: list(&value["input_parameters"])
                .filter_map(Param::read)
                .collect(),
            outputs: outputs
                .map(|one| Output {
                    name: word(one, "name"),
                    title: word(one, "title"),
                    kind: word(one, "type"),
                    item: word(&one["items"], "type"),
                })
                .collect(),
        })
    }

    /// Whether it writes a message, which can have buttons.
    pub fn writes(&self) -> bool {
        self.inputs.iter().any(|one| one.kind == "blocks")
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    #[default]
    Step,
    /// Holds the branches.
    Switch,
    /// One branch, with its own steps.
    Case,
    /// Runs the steps in it for each item of a collection.
    Loop,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Step => "function",
            Self::Switch => "switch",
            Self::Case => "case",
            Self::Loop => "loop",
        }
    }
}

/// When a branch runs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rule {
    pub target: String,
    pub operator: String,
    pub value: Value,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Step {
    pub id: String,
    pub kind: Kind,
    pub function: Rc<Function>,
    /// Slack's settings: `{name: {value}}`.
    pub inputs: Value,
    /// The name and the colour of a branch.
    pub name: String,
    pub color: String,
    /// `None` in a branch is the one for everything else.
    pub rule: Option<Rule>,
    /// What a loop goes over, and the type of one item.
    pub over: String,
    pub item: String,
    pub steps: Vec<Step>,
    /// What runs after a form with its answers, where the form asks for the settings of a step.
    pub wraps: Option<Rc<Function>>,
}

impl Step {
    fn read(value: &Value) -> Option<Self> {
        let kind = value["type"].as_str().or(value["step_type"].as_str());
        let kind = match kind.unwrap_or_default() {
            "switch" => Kind::Switch,
            "case" => Kind::Case,
            "loop" => Kind::Loop,
            _ => Kind::Step,
        };
        let mut function = Function::read(&value["function"]).unwrap_or_default();
        if function.id.is_empty() {
            function.id = word(value, "function_id");
        }
        let rule = &value["expression"]["root"]["statement"];
        Some(Self {
            id: value["id"].as_str()?.to_owned(),
            kind,
            function: Rc::new(function),
            inputs: value["inputs"].clone(),
            name: word(value, "name"),
            color: word(&value["display_config"], "color"),
            rule: rule.is_object().then(|| Rule {
                target: word(rule, "target"),
                operator: word(rule, "operator"),
                value: rule["value"].clone(),
            }),
            over: value["loop_config"]["collection"][0]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            item: word(&value["loop_config"], "item_type"),
            steps: list(&value["steps"]).filter_map(Self::read).collect(),
            wraps: Function::read(&value["wrapped_function"]).map(Rc::new),
        })
    }

    /// The step as Slack wants it. A copy has no ID yet.
    pub fn write(&self, copy: bool) -> Value {
        let mut out = json!({"function_id": self.function.id, "type": self.kind.name(), "inputs": self.inputs});
        if !copy && !self.id.is_empty() {
            out["id"] = json!(self.id);
        }
        if self.inputs.is_null() {
            out["inputs"] = json!({});
        }
        if self.kind == Kind::Case {
            out["name"] = json!(self.name);
            out["display_config"] =
                json!({"color": if self.color.is_empty() { "gray" } else { &self.color }});
            if let Some(rule) = &self.rule {
                let mut statement = json!({"target": rule.target, "operator": rule.operator});
                if !rule.value.is_null() {
                    statement["value"] = rule.value.clone();
                }
                out["expression"] = json!({"version": 1, "root": {"statement": statement}});
            }
        }
        if self.kind == Kind::Loop {
            out["loop_config"] = json!({"parallel_execution": true, "collection": [self.over], "item_type": self.item});
        }
        if self.kind != Kind::Step && !(self.kind == Kind::Loop && self.steps.is_empty()) {
            out["steps"] = self.steps.iter().map(|step| step.write(copy)).collect();
        }
        out
    }

    /// Whether no step can come after it.
    pub fn ends(&self) -> bool {
        matches!(self.kind, Kind::Switch | Kind::Loop)
    }

    pub fn input(&self, name: &str) -> &Value {
        &self.inputs[name]["value"]
    }

    /// The questions of a form.
    pub fn questions(&self) -> impl Iterator<Item = &Value> {
        list(&self.input("fields")["elements"])
    }

    /// The buttons under a message.
    pub fn buttons(&self) -> impl Iterator<Item = &Value> {
        list(&self.input("interactive_blocks")[0]["elements"])
    }
}

/// Something that a step can use: where it stands, its title, and its short type.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Var {
    /// Slack's reference, such as `{{steps.1.message_link}}`.
    pub id: String,
    pub title: String,
    pub kind: String,
    /// The type in a list.
    pub item: String,
    /// The step that gives it. Empty is what starts the workflow.
    pub from: String,
    /// What it can be, for an answer out of a list.
    pub choices: Vec<String>,
}

impl Var {
    /// Whether it fits where this type goes.
    pub fn fits(&self, kind: &str) -> bool {
        let own = match &*self.kind {
            // A person who did something comes with more than the ID.
            "user_context" => "user_id",
            "array" => &self.item,
            other => other,
        };
        match kind {
            // Text takes everything.
            "" | "string" | "rich_text" | "expanded_rich_text" => true,
            "number" | "integer" => matches!(own, "number" | "integer"),
            "collection" => self.kind == "array",
            "member" => own == "user_id",
            _ => own == kind,
        }
    }
}

/// How a workflow starts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Trigger {
    pub id: String,
    pub kind: String,
    /// The event, such as `slack#/events/reaction_added`.
    pub event: String,
    pub url: String,
    pub json: Value,
}

impl Trigger {
    pub fn read(value: &Value) -> Option<Self> {
        let event = value["subtype"].as_str();
        let event = event.or(value["event"]["event_type"].as_str());
        let url = ["shortcut_url", "webhook_url", "share_url"];
        let mut url = url.iter().filter_map(|key| value[key].as_str());
        Some(Self {
            id: value["id"].as_str()?.to_owned(),
            kind: word(value, "type"),
            event: event.unwrap_or_default().to_owned(),
            url: url.next().unwrap_or_default().to_owned(),
            json: value.clone(),
        })
    }

    /// The part that says when, by Slack's name for it.
    pub fn detail(&self) -> &Value {
        &self.json[detail_key(&self.kind)]
    }

    /// What it knows when it starts: the reference inside the trigger, the name, title and type.
    fn data(&self) -> impl Iterator<Item = (&String, &Value)> {
        let data = self.json["available_data"].as_object();
        data.into_iter().flatten()
    }

    fn key(&self, name: &str) -> String {
        format!("{}__{name}", self.id)
    }

    /// The settings that hand this over to the workflow, and what the workflow calls them.
    pub fn hands_over(&self) -> (Value, Value) {
        let (mut inputs, mut params) = (Map::new(), Map::new());
        for (reference, about) in self.data() {
            let key = self.key(about["name"].as_str().unwrap_or_default());
            inputs.insert(key.clone(), json!({"value": reference}));
            let about =
                json!({"name": about["name"], "type": about["type"], "title": about["title"]});
            params.insert(key, about);
        }
        (inputs.into(), params.into())
    }
}

/// The name of the field that says more about a trigger of this type.
pub fn detail_key(kind: &str) -> &str {
    if kind == "scheduled" {
        "schedule"
    } else {
        kind
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Flow {
    pub id: String,
    pub app: String,
    pub title: String,
    pub about: String,
    pub icon: Option<String>,
    pub managers: Vec<Id>,
    pub published: bool,
    /// Slack's name for the version that people have.
    pub version: String,
    /// When people got the last version, in Unix seconds.
    pub published_at: i64,
    /// How often the user changed it since then.
    pub changes: u64,
    pub steps: Vec<Step>,
}

impl Flow {
    pub fn read(value: &Value) -> Option<Self> {
        let icons = &value["app"]["icons"];
        let sizes = ["image_72", "image_96", "image_192", "image_48", "image_36"];
        let changes = &value["unpublished_change_count"];
        Some(Self {
            id: value["id"].as_str()?.to_owned(),
            app: word(value, "app_id"),
            title: word(value, "title"),
            about: word(value, "description"),
            icon: sizes
                .iter()
                .find_map(|size| icons[size].as_str())
                .map(str::to_owned),
            managers: list(&value["collaborators"])
                .filter_map(Value::as_str)
                .map(Id::new)
                .collect(),
            published: value["is_published"] == true,
            version: word(value, "last_published_version_id"),
            published_at: value["last_published_date"].as_i64().unwrap_or(0),
            changes: changes.as_u64().unwrap_or(0),
            steps: list(&value["steps"]).filter_map(Step::read).collect(),
        })
    }

    pub fn step(&self, id: &str) -> Option<&Step> {
        fn find<'a>(steps: &'a [Step], id: &str) -> Option<&'a Step> {
            steps.iter().find_map(|step| {
                if step.id == id {
                    Some(step)
                } else {
                    find(&step.steps, id)
                }
            })
        }
        find(&self.steps, id)
    }

    /// The number that a step shows. Branches have letters, so they do not count.
    pub fn number(&self, id: &str) -> Option<usize> {
        fn count(steps: &[Step], id: &str, at: &mut usize) -> bool {
            steps.iter().any(|step| {
                if step.kind == Kind::Step {
                    *at += 1;
                }
                step.id == id || count(&step.steps, id, at)
            })
        }
        let mut at = 0;
        count(&self.steps, id, &mut at).then_some(at)
    }

    /// The list that holds a step, and the branch that the list is in.
    fn list_of(&self, id: &str) -> Option<(&[Step], &str)> {
        fn find<'a>(steps: &'a [Step], parent: &'a str, id: &str) -> Option<(&'a [Step], &'a str)> {
            if steps.iter().any(|step| step.id == id) {
                return Some((steps, parent));
            }
            steps
                .iter()
                .find_map(|step| find(&step.steps, &step.id, id))
        }
        find(&self.steps, "", id)
    }

    /// A step and the ones beside it, such as all branches of a switch.
    pub fn beside(&self, id: &str) -> Option<&[Step]> {
        Some(self.list_of(id)?.0)
    }

    /// How to move a step up or down among the steps beside it: the step to move, and the one that
    /// it then stands after.
    pub fn moved(&self, id: &str, up: bool) -> Option<(String, String)> {
        let (steps, parent) = self.list_of(id)?;
        let at = steps.iter().position(|step| step.id == id)?;
        let name = |at: usize| steps[at].id.clone();
        if !up {
            // Nothing goes under branches or a loop, which end the workflow.
            let next = steps.get(at + 1).filter(|next| !next.ends())?;
            return Some((name(at), next.id.clone()));
        }
        match at {
            0 => None,
            // The first branch goes under the second one, because no step stands before it.
            1 if steps[0].kind == Kind::Case => Some((name(0), name(1))),
            1 => Some((name(1), parent.to_owned())),
            _ => Some((name(at), name(at - 2))),
        }
    }

    /// The step or the branch that this one stands after. It is empty for the first one.
    fn ahead(&self, id: &str) -> Option<String> {
        let (steps, parent) = self.list_of(id)?;
        let at = steps.iter().position(|step| step.id == id)?;
        let ahead = at.checked_sub(1).map_or(parent, |at| &steps[at].id);
        Some(ahead.to_owned())
    }

    /// What a step stands after when it takes the place of the step `on`, which moves out of its
    /// way: up where the step comes from above, else down.
    pub fn in_place_of(&self, id: &str, on: &str) -> Option<String> {
        let (steps, _) = self.list_of(on)?;
        let at = |id: &str| steps.iter().position(|step| step.id == id);
        if steps[at(on)?].kind == Kind::Case || at(id).is_some_and(|from| Some(from) < at(on)) {
            return Some(on.to_owned());
        }
        self.ahead(on)
    }

    /// Whether a step moves when it goes after this one.
    pub fn moves(&self, id: &str, after: &str) -> bool {
        id != after && self.ahead(id).is_some_and(|ahead| ahead != after)
    }

    /// Whether a step is inside one of this kind, and how deep.
    fn depth(&self, id: &str, kind: Kind) -> usize {
        let mut depth = 0;
        let mut at = id;
        while let Some((_, parent)) = self.list_of(at).filter(|(_, parent)| !parent.is_empty()) {
            depth += usize::from(self.step(parent).is_some_and(|step| step.kind == kind));
            at = parent;
        }
        depth
    }

    /// Why a new step cannot come after this one, or first in this branch or loop. The rules are
    /// the ones of Slack's client.
    pub fn refuses(&self, name: &str, after: &str) -> Option<&'static str> {
        if !["case_step", REPEAT].contains(&name) {
            return None;
        }
        let holder = self
            .step(after)
            .filter(|step| !step.steps.is_empty() || step.kind != Kind::Step);
        let beside = match holder {
            Some(holder) => &holder.steps[..],
            None if after.is_empty() => &self.steps[..],
            None => self.beside(after).unwrap_or_default(),
        };
        let last = if holder.is_some() || after.is_empty() {
            beside.is_empty()
        } else {
            beside.last().is_some_and(|last| last.id == after)
        };
        let inside = |kind| {
            let here = holder.is_some_and(|holder| holder.kind == kind);
            self.depth(after, kind) + usize::from(here)
        };
        if name == "case_step" {
            let nested = inside(Kind::Case) > 1;
            return (!last || nested).then_some("You can’t add a branch here");
        }
        if inside(Kind::Loop) > 0 || beside.iter().any(|step| step.kind == Kind::Loop) {
            return Some("You can’t add more than one repeat step to a workflow");
        }
        (!last)
            .then_some("A repeat step can only be added as the last step in a workflow or branch.")
    }

    /// The steps that ran before this one, or before one that comes after it.
    pub fn before(&self, id: &str, itself: bool) -> Vec<&Step> {
        fn walk<'a>(steps: &'a [Step], id: &str, itself: bool, out: &mut Vec<&'a Step>) -> bool {
            for step in steps {
                if step.id == id {
                    if itself {
                        out.push(step);
                    }
                    return true;
                }
                let kept = out.len();
                out.push(step);
                if walk(&step.steps, id, itself, out) {
                    return true;
                }
                // What happened in a branch is not known outside of it.
                out.truncate(kept + 1);
            }
            false
        }
        let mut out = Vec::new();
        walk(&self.steps, id, itself, &mut out);
        out
    }

    /// What a step can use. `itself` is for a new step after this one.
    pub fn vars(&self, trigger: Option<&Trigger>, id: &str, itself: bool) -> Vec<Var> {
        let mut out = Vec::new();
        if let Some(trigger) = trigger {
            out.extend(trigger_vars(trigger));
        }
        for step in self.before(id, itself) {
            out.extend(step_vars(step));
        }
        out
    }

    /// Everything that any step gives, for its name.
    fn all(&self, trigger: Option<&Trigger>) -> Vec<Var> {
        fn walk(steps: &[Step], out: &mut Vec<Var>) {
            for step in steps {
                out.extend(step_vars(step));
                walk(&step.steps, out);
            }
        }
        let mut out: Vec<Var> = trigger.into_iter().flat_map(trigger_vars).collect();
        walk(&self.steps, &mut out);
        out
    }

    /// What people read in place of a reference.
    pub fn label(&self, trigger: Option<&Trigger>, id: &str) -> String {
        let known = self.all(trigger).into_iter().find(|var| var.id == id);
        match known {
            Some(var) => match self.number(&var.from) {
                Some(number) => format!("{number}. {}", var.title),
                None => var.title,
            },
            None => "Missing variable".to_owned(),
        }
    }

    pub fn var(&self, trigger: Option<&Trigger>, id: &str) -> Option<Var> {
        self.all(trigger).into_iter().find(|var| var.id == id)
    }
}

fn trigger_vars(trigger: &Trigger) -> impl Iterator<Item = Var> + '_ {
    let data = trigger.data().filter(|(_, about)| {
        let kind = about["type"].as_str().unwrap_or_default();
        short(kind) != "interactivity" && about["is_hidden"] != true
    });
    data.map(|(_, about)| Var {
        id: format!(
            "{{{{inputs.{}}}}}",
            trigger.key(about["name"].as_str().unwrap_or_default())
        ),
        title: word(about, "title"),
        kind: short(about["type"].as_str().unwrap_or_default()).to_owned(),
        item: String::new(),
        from: String::new(),
        choices: Vec::new(),
    })
}

fn step_vars(step: &Step) -> Vec<Var> {
    let mut out: Vec<Var> = step
        .questions()
        .map(|question| {
            let choices = list(&question["choices"]).chain(list(&question["items"]["choices"]));
            Var {
                id: format!(
                    "{{{{steps.{}.fields.{}}}}}",
                    step.id,
                    question["name"].as_str().unwrap_or_default()
                ),
                title: format!("Answer to: {}", word(question, "title")),
                kind: short(question["type"].as_str().unwrap_or_default()).to_owned(),
                item: short(question["items"]["type"].as_str().unwrap_or_default()).to_owned(),
                from: step.id.clone(),
                choices: choices.map(|one| word(one, "value")).collect(),
            }
        })
        .collect();
    let after = step.wraps.iter().flat_map(|function| &function.outputs);
    out.extend(step.function.outputs.iter().chain(after).map(|one| {
        // The step that makes a collection says itself what is in it.
        let item = match step.input("slack_type").as_str() {
            Some(item) if step.function.name == GATHER => item,
            _ => &one.item,
        };
        Var {
            id: format!("{{{{steps.{}.{}}}}}", step.id, one.name),
            title: one.title.clone(),
            kind: short(&one.kind).to_owned(),
            item: short(item).to_owned(),
            from: step.id.clone(),
            choices: Vec::new(),
        }
    }));
    if step.kind == Kind::Loop {
        out.push(Var {
            id: format!("{{{{steps.{}.item}}}}", step.id),
            title: "Current item".to_owned(),
            kind: short(&step.item).to_owned(),
            from: step.id.clone(),
            ..Var::default()
        });
    }
    out
}

/// Whether a setting is one reference and nothing else.
pub fn is_token(value: &str) -> bool {
    value.starts_with("{{") && value.find("}}") == Some(value.len().saturating_sub(2))
}

/// Text with references as text and tokens.
pub fn read_words(words: &str) -> Vec<Inline> {
    let mut out = Vec::new();
    let mut rest = words;
    let plain = |out: &mut Vec<Inline>, text: &str| {
        if !text.is_empty() {
            out.push(Inline::Text(text.to_owned(), body::Style::default()));
        }
    };
    while let Some(start) = rest.find("{{") {
        let Some(end) = rest[start..].find("}}") else {
            break;
        };
        plain(&mut out, &rest[..start]);
        out.push(Inline::Token {
            id: rest[start..start + end + 2].to_owned(),
            kind: String::new(),
        });
        rest = &rest[start + end + 2..];
    }
    plain(&mut out, rest);
    out
}

/// Text and tokens as Slack keeps them in a setting that holds text.
pub fn write_words(items: &[Inline]) -> String {
    let words = items.iter().map(|item| match item {
        Inline::Text(text, _) => text.clone(),
        Inline::Token { id, .. } => id.clone(),
        Inline::Emoji(name) => {
            taut_slack::emoji::unicode(name).unwrap_or_else(|| format!(":{name}:"))
        }
        Inline::Link { url, label, .. } => label.clone().unwrap_or_else(|| url.clone()),
        _ => String::new(),
    });
    words.collect::<String>().trim().to_owned()
}

/// What a workflow writes, out of a setting.
pub fn read_message(value: &Value) -> Body {
    if value.is_array() {
        return body::parse(value, "");
    }
    if value.is_object() {
        return body::parse(&json!([value]), "");
    }
    Body::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn step(id: &str, kind: &str, steps: &Value) -> Value {
        json!({"id": id, "type": kind, "function_id": "Fn0102", "steps": steps, "inputs": {},
            "function": {"id": "Fn0102", "callback_id": "send_message", "title": "Send", "output_parameters": [{"name": "message_link", "title": "Link", "type": "string"}]}})
    }

    fn flow() -> Flow {
        let yes = step("yes", "case", &json!([step("b", "function", &json!([]))]));
        let no = step("no", "case", &json!([step("c", "function", &json!([]))]));
        let steps = json!([
            step("a", "function", &json!([])),
            step("switch", "switch", &json!([yes, no]))
        ]);
        Flow::read(&json!({"id": "Wf1", "title": "T", "steps": steps})).unwrap()
    }

    #[test]
    fn a_step_uses_only_what_ran_before_it() {
        let flow = flow();
        let from = |id: &str, itself| -> Vec<String> {
            let vars = flow.vars(None, id, itself).into_iter();
            vars.map(|var| var.from)
                .filter(|from| from.len() == 1)
                .collect()
        };
        assert_eq!(from("a", false), [""; 0]);
        assert_eq!(from("a", true), ["a"]);
        assert_eq!(from("c", false), ["a"], "the other branch did not run");
        assert_eq!(from("c", true), ["a", "c"]);
    }

    #[test]
    fn steps_have_numbers_and_branches_do_not() {
        let flow = flow();
        assert_eq!(flow.number("a"), Some(1));
        assert_eq!(flow.number("b"), Some(2));
        assert_eq!(flow.number("c"), Some(3));
        assert_eq!(flow.label(None, "{{steps.c.message_link}}"), "3. Link");
        assert_eq!(flow.label(None, "{{steps.gone.x}}"), "Missing variable");
    }

    #[test]
    fn a_step_moves_among_its_neighbours() {
        let step = |id: &str| step(id, "function", &json!([]));
        let flow = json!({"id": "Wf1", "steps": [step("a"), step("b"), step("c")]});
        let flow = Flow::read(&flow).unwrap();
        let moved = |id, up| {
            flow.moved(id, up)
                .map(|(id, after)| format!("{id}>{after}"))
        };
        assert_eq!(moved("a", true), None);
        assert_eq!(moved("b", true).unwrap(), "b>");
        assert_eq!(moved("c", true).unwrap(), "c>a");
        assert_eq!(moved("a", false).unwrap(), "a>b");
        assert_eq!(moved("c", false), None);
        let flow = self::flow();
        assert_eq!(flow.moved("no", true).unwrap(), ("yes".into(), "no".into()));
        assert_eq!(flow.moved("a", false), None);
    }

    #[test]
    fn a_step_takes_the_place_of_the_one_under_the_pointer() {
        let step = |id: &str| step(id, "function", &json!([]));
        let flow = json!({"id": "Wf1", "steps": [step("a"), step("b"), step("c")]});
        let flow = Flow::read(&flow).unwrap();
        let goes = |id: &str, on: &str| flow.in_place_of(id, on).unwrap();
        assert_eq!(goes("c", "a"), "");
        assert_eq!(goes("c", "b"), "a");
        assert_eq!(goes("a", "b"), "b");
        assert_eq!(goes("a", "c"), "c");
        assert!(flow.moves("c", "") && flow.moves("a", "b"));
        assert!(!flow.moves("a", "") && !flow.moves("b", "a") && !flow.moves("b", "b"));
        // On the card of a branch it becomes the first step of it.
        assert_eq!(self::flow().in_place_of("a", "yes").unwrap(), "yes");
    }

    #[test]
    fn text_keeps_its_references() {
        for text in [
            "Hi {{inputs.a__b}}, {{steps.1.x}}!",
            "{{steps.1.x}}",
            "no {{end",
            "",
        ] {
            assert_eq!(write_words(&read_words(text)), text);
        }
        assert!(is_token("{{steps.1.x}}"));
        assert!(!is_token("{{a}} {{b}}"));
        assert!(!is_token(""));
    }

    #[test]
    fn a_step_reads_back() {
        let value = json!({"id": "s", "type": "case", "function_id": "Fn0202", "name": "Many", "inputs": {}, "steps": [],
            "display_config": {"color": "jade"},
            "expression": {"version": 1, "root": {"statement": {"target": "{{steps.a.x}}", "operator": "EQUALS", "value": "5"}}}});
        let step = Step::read(&value).unwrap();
        assert_eq!(step.write(false), value);
        assert!(step.write(true)["id"].is_null());
    }

    #[test]
    fn a_loop_and_a_branch_go_only_where_slack_takes_them() {
        let mut repeat = step("loop", "loop", &json!([step("in", "function", &json!([]))]));
        repeat["loop_config"] = json!({"parallel_execution": true, "collection": ["{{steps.a.x}}"], "item_type": "slack#/types/user_id"});
        let inner = step("deep", "case", &json!([]));
        let inner = step("switch2", "switch", &json!([inner]));
        let yes = step(
            "yes",
            "case",
            &json!([step("b", "function", &json!([])), inner]),
        );
        let no = step("no", "case", &json!([repeat.clone()]));
        let steps = json!([
            step("a", "function", &json!([])),
            step("switch", "switch", &json!([yes, no]))
        ]);
        let flow = Flow::read(&json!({"id": "Wf1", "steps": steps})).unwrap();
        let branch = |after| flow.refuses("case_step", after).is_none();
        let repeats = |after| flow.refuses(REPEAT, after).is_none();
        assert!(!branch("a") && !repeats("a"), "the branches come after it");
        assert!(!branch("") && !repeats("b"));
        assert!(repeats("deep") && !branch("deep"), "branches nest once");
        assert!(!repeats("in") && branch("in"));
        assert!(flow.refuses("send_message", "a").is_none());
        // Its item has the type of the collection, and only inside of it.
        let item = |id| {
            flow.vars(None, id, false)
                .into_iter()
                .find(|var| var.title == "Current item")
        };
        assert_eq!(item("in").unwrap().kind, "user_id");
        assert!(item("b").is_none());
        let known = Step::read(&repeat).unwrap().write(false);
        assert_eq!(known["loop_config"], repeat["loop_config"]);
    }

    #[test]
    fn a_setting_says_what_its_fields_need() {
        let param = Param::read(
            &json!({"name": "columns", "type": "object", "dynamic_options": {
            "function": "f", "inputs": {"list_id": {"value": "{{ input_parameters.list }}"}}}}),
        );
        let needs = vec![("list_id".to_owned(), "list".to_owned())];
        assert_eq!(param.unwrap().asks, Some(("f".to_owned(), needs)));
    }
}
