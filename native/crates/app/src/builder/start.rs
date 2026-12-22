//! How a workflow starts: the window for each way, and the words on its card.

use std::rc::Rc;

use rune::{Align, Cursor, El, Key, KeyEvent, TextEdit, Tx, col, el, row, text, text_input};
use serde_json::{Value, json};

use super::flow::{Trigger, detail_key, short};
use super::schedule::{self, Ends, Often, Schedule, Unit};
use super::{
    Frame, REQUIRED, Window, cancel, clear, close, failed, form, frame, fresh_id, library,
    main_button, missing, note, pick, plate, quiet, said, show, spacer_line, taken, titled,
};
use crate::icons::Icon;
use crate::menus;
use crate::overlay::Run;
use crate::state::State;
use crate::ui::{self, Look};
use crate::{emoji_picker, messages, settings, theme, times};

/// The most channels that a workflow can watch.
const CHANNELS: usize = 20;
/// The parts of a message that Slack looks in for a word.
const PARTS: [&str; 4] = ["text", "attachments_text", "blocks_text", "files_text"];
/// The types that a web request can bring.
const TYPES: [(&str, &str); 4] = [
    ("string", "Text"),
    ("slack#/types/user_id", "Slack user ID"),
    ("slack#/types/channel_id", "Slack channel ID"),
    ("slack#/types/user_email", "Slack user email"),
];

/// Words that the user puts in one by one.
#[derive(Clone, Default)]
struct Tags {
    words: Vec<String>,
    edit: TextEdit,
}

#[derive(Clone, Default)]
struct Group {
    all: Tags,
    /// The words that a message must not have.
    none: Option<Tags>,
}

/// Messages that Slack's advanced filters know: their name, the test, and whether the test fails
/// for them.
const MARKS: [(&str, &str, bool); 3] = [
    ("Messages in threads", "{{data.thread_ts}} == null", true),
    (
        "Messages from apps & workflows",
        "{{data.app_id}} == null",
        true,
    ),
    (
        "Messages from Agentforce agents",
        "{{data.from_agent}} == true",
        false,
    ),
];

/// Which messages start the workflow, besides the ones with the keywords.
#[derive(Clone, Default, Debug, PartialEq)]
struct Sieve {
    only: [bool; 3],
    never: [bool; 3],
    /// Whose messages do not start it.
    people: Option<Vec<String>>,
}

#[derive(Default)]
pub struct Ui {
    /// The way that it starts, as Slack describes it.
    kind: Value,
    /// The trigger that the window changes.
    id: Option<String>,
    channels: Vec<String>,
    emoji: Vec<String>,
    list: String,
    groups: Vec<Group>,
    sieve: Sieve,
    /// Whether the advanced filters show.
    more: bool,
    schedule: Schedule,
    every: TextEdit,
    count: TextEdit,
    vars: Vec<(TextEdit, usize)>,
    tried: bool,
}

fn event(kind: &Value) -> &str {
    let event = kind["subtype"]
        .as_str()
        .or(kind["event"]["event_type"].as_str());
    event
        .unwrap_or_default()
        .trim_start_matches("slack#/events/")
}

/// The icon of a way to start, or of a trigger.
pub fn icon(kind: &Value) -> Icon {
    match (kind["type"].as_str().unwrap_or_default(), event(kind)) {
        ("shortcut", _) => Icon::Link,
        ("scheduled", _) => Icon::Clock,
        ("webhook", _) => Icon::Webhook,
        (_, "message_posted") => Icon::Bubble,
        (_, "user_joined_channel") => Icon::AddPerson,
        (_, "reaction_added") => Icon::AddReaction,
        (_, "list_record_created" | "list_record_updated") => Icon::CheckList,
        _ => Icon::Bolt,
    }
}

// ---- filters ----

fn statement(part: &str, word: &str) -> Value {
    let word = if word.contains('\'') {
        format!("\"{word}\"")
    } else {
        format!("'{word}'")
    };
    json!({"statement": format!("{{{{data.{part}}}}} CONTAINS {word}")})
}

/// The rule for messages with keywords, as Slack's client writes it. Each group is its words and
/// the words that must not be there.
fn write_words(groups: &[(Vec<String>, Vec<String>)], sieve: &Sieve) -> Value {
    let mut any = Vec::new();
    for (all, none) in groups {
        for part in PARTS {
            let words = all.iter().map(|word| statement(part, word));
            let not = none
                .iter()
                .map(|word| json!({"operator": "NOT", "inputs": [statement(part, word)]}));
            let inputs: Vec<Value> = words.chain(not).collect();
            any.push(json!({"operator": "AND", "inputs": inputs}));
        }
    }
    let mut all = Vec::new();
    if !any.is_empty() {
        all.push(json!({"operator": "OR", "inputs": any}));
    }
    let node = |operator: &str, words: String| json!({"operator": operator, "inputs": [{"statement": words}]});
    for (at, (_, test, fails)) in MARKS.iter().enumerate() {
        if sieve.only[at] {
            let operator = if *fails { "NOT" } else { "AND" };
            all.push(node(operator, (*test).to_owned()));
        }
        if sieve.never[at] {
            all.push(node("AND", test.replace("== true", "== false")));
        }
    }
    let people = sieve.people.iter().flatten();
    all.extend(people.map(|id| node("AND", format!("{{{{data.user_id}}}} != '{id}'"))));
    json!({"version": 1, "root": {"operator": "AND", "inputs": all}})
}

fn read_sieve(filter: &Value) -> Sieve {
    let mut out = Sieve::default();
    for node in filter["root"]["inputs"].as_array().into_iter().flatten() {
        let test = node["inputs"][0]["statement"].as_str().unwrap_or_default();
        for (at, (_, known, fails)) in MARKS.iter().enumerate() {
            if test == *known {
                let only = *fails == (node["operator"] == "NOT");
                let marks = if only { &mut out.only } else { &mut out.never };
                marks[at] = true;
            } else if test == known.replace("== true", "== false") {
                out.never[at] = true;
            }
        }
        if let Some(id) = test.strip_prefix("{{data.user_id}} != ") {
            let id = id.trim_matches(['\'', '"']).to_owned();
            out.people.get_or_insert_default().push(id);
        }
    }
    out
}

fn read_words(filter: &Value) -> Vec<(Vec<String>, Vec<String>)> {
    let word = |value: &Value| {
        let words = value["statement"].as_str()?;
        let words = words.strip_prefix("{{data.text}} CONTAINS")?;
        // An older workflow can have the longer operator.
        let words = words
            .strip_prefix("_WORD_OR_PHRASE_OR_NUMBER")
            .unwrap_or(words);
        let words = words.trim_start();
        let words = words.get(1..words.len().checked_sub(1)?)?;
        Some(words.to_owned())
    };
    let mut nodes = filter["root"]["inputs"].as_array().into_iter().flatten();
    let any = nodes.find(|node| node["operator"] == "OR");
    let any = any.and_then(|node| node["inputs"].as_array());
    let groups = any.into_iter().flatten().filter_map(|group| {
        let inputs = group["inputs"].as_array()?;
        let all: Vec<String> = inputs.iter().filter_map(word).collect();
        let none = inputs.iter().filter(|one| one["operator"] == "NOT");
        let none = none.filter_map(|one| word(&one["inputs"][0])).collect();
        (!all.is_empty()).then_some((all, none))
    });
    groups.collect()
}

fn write_emoji(names: &[String]) -> Value {
    let any: Vec<Value> = names
        .iter()
        .map(|name| json!({"statement": format!("{{{{data.reaction}}}} == {name}")}))
        .collect();
    json!({"version": 1, "root": {"operator": "OR", "inputs": any}})
}

fn read_emoji(filter: &Value) -> Vec<String> {
    // One emoji can also stand alone, without the list around it.
    let root = &filter["root"];
    let alone = std::slice::from_ref(root);
    let all = root["inputs"].as_array().map_or(alone, Vec::as_slice);
    let names = all.iter().filter_map(|one| {
        let words = one["statement"].as_str()?;
        let name = words.split("==").nth(1)?;
        Some(name.trim().trim_matches(['\'', '"', ':']).to_owned())
    });
    names.collect()
}

/// Slack names a list by its channel in the events about it.
fn channel_of(list: &str) -> String {
    format!("C{}", list.get(1..).unwrap_or_default())
}

fn list_of(channel: &str) -> String {
    format!("F{}", channel.get(1..).unwrap_or_default())
}

fn strings(value: &Value) -> Vec<String> {
    let all = value.as_array().into_iter().flatten();
    all.filter_map(Value::as_str).map(str::to_owned).collect()
}

// ---- opening ----

/// Opens the window for a way that the user chose.
pub fn begin(s: &mut State, kind: &Value, tx: &mut Tx) {
    // Another way to start takes the place of the one that is there.
    let id = s.builder.trigger.as_ref().map(|trigger| trigger.id.clone());
    enter(s, kind.clone(), id, &Value::Null, tx);
}

/// Opens the window of the way that the workflow starts now.
pub fn edit(s: &mut State, trigger: &Trigger, tx: &mut Tx) {
    let same = |one: &&Value| {
        one["type"] == *trigger.kind
            && (trigger.kind != "event" || event(one) == event(&trigger.json))
    };
    let kind = s.builder.starts.iter().find(same).cloned();
    let kind = kind.unwrap_or_else(|| {
        json!({"type": trigger.kind, "subtype": trigger.event, "label": "Change how this workflow starts"})
    });
    enter(s, kind, Some(trigger.id.clone()), trigger.detail(), tx);
}

fn enter(s: &mut State, kind: Value, id: Option<String>, detail: &Value, tx: &mut Tx) {
    let own = s.store().pref_text("tz").to_owned();
    let own = Some(own).filter(|own| !own.is_empty());
    let own = own.or_else(|| iana_time_zone::get_timezone().ok());
    let schedule = if detail["start_time"].is_string() {
        Schedule::read(detail)
    } else {
        Schedule::tomorrow(times::day_of(times::now()), &own.unwrap_or_default())
    };
    let is_list = event(&kind).starts_with("list_");
    let channels = strings(&detail["channel_ids"]);
    let groups = read_words(&detail["filter"])
        .into_iter()
        .map(|(all, none)| Group {
            all: Tags {
                words: all,
                ..Tags::default()
            },
            none: (!none.is_empty()).then(|| Tags {
                words: none,
                ..Tags::default()
            }),
        });
    let mut groups: Vec<Group> = groups.collect();
    if groups.is_empty() {
        groups.push(Group::default());
    }
    let schema = detail["schema"].as_object().into_iter().flatten();
    let vars = schema.map(|(name, about)| {
        let kind = TYPES.iter().position(|(kind, _)| about["type"] == *kind);
        (TextEdit::new(name), kind.unwrap_or(0))
    });
    if is_list {
        super::load_files(s, "lists");
    }
    let sieve = read_sieve(&detail["filter"]);
    s.builder.start = Ui {
        more: sieve != Sieve::default(),
        sieve,
        id,
        list: match channels.first() {
            Some(channel) if is_list => list_of(channel),
            _ => String::new(),
        },
        channels: if is_list { Vec::new() } else { channels },
        emoji: read_emoji(&detail["filter"]),
        groups,
        every: TextEdit::new(schedule.every.to_string()),
        count: TextEdit::new(&match schedule.ends {
            Ends::After(count) => count.to_string(),
            _ => "10".to_owned(),
        }),
        schedule,
        vars: if kind["type"] == "webhook" {
            vars.collect()
        } else {
            Vec::new()
        },
        kind,
        tried: false,
    };
    show(s, Window::Start, tx);
    s.builder.first = now(s);
}

// ---- saving ----

/// The words of a field with the ones that still stand in its input.
fn all_words(tags: &Tags) -> Vec<String> {
    let mut words = tags.words.clone();
    let last = tags.edit.text.trim();
    if !last.is_empty() && !words.iter().any(|word| word == last) {
        words.push(last.to_owned());
    }
    words
}

fn plan(ui: &Ui) -> Schedule {
    let mut plan = ui.schedule.clone();
    plan.every = ui.every.text.trim().parse().unwrap_or(0);
    if let Ends::After(count) = &mut plan.ends {
        *count = ui.count.text.trim().parse().unwrap_or(0);
    }
    plan
}

/// The part of the trigger that says when it starts.
pub fn now(s: &State) -> Value {
    let ui = &s.builder.start;
    match ui.kind["type"].as_str().unwrap_or_default() {
        "scheduled" => plan(ui).write(),
        "webhook" => {
            let vars = ui
                .vars
                .iter()
                .filter(|(edit, _)| !edit.text.trim().is_empty());
            let vars = vars.map(|(edit, kind)| {
                let name = edit.text.trim();
                let about = json!({"type": TYPES[*kind].0, "name": name, "title": name, "is_required": true, "is_hidden": false});
                (name.to_owned(), about)
            });
            json!({"schema": Value::Object(vars.collect())})
        }
        "event" => {
            let mut out = json!({"event_type": ui.kind["subtype"], "channel_ids": ui.channels});
            match event(&ui.kind) {
                "message_posted" => {
                    let groups = ui.groups.iter().map(|group| {
                        let none = group.none.as_ref().map(all_words).unwrap_or_default();
                        (all_words(&group.all), none)
                    });
                    let groups: Vec<_> = groups.filter(|(all, _)| !all.is_empty()).collect();
                    out["filter"] = write_words(&groups, &ui.sieve);
                }
                "reaction_added" if !ui.emoji.is_empty() => {
                    out["filter"] = write_emoji(&ui.emoji);
                }
                "list_record_created" | "list_record_updated" => {
                    out["channel_ids"] = json!([channel_of(&ui.list)]);
                }
                _ => {}
            }
            out
        }
        _ => json!({"schema": {}}),
    }
}

/// What is missing, by the part of the window.
fn wrong(ui: &Ui, part: &str) -> Option<&'static str> {
    match part {
        "channels" if ui.channels.is_empty() => Some(REQUIRED),
        "channels" if ui.channels.len() > CHANNELS => Some("Select up to 20 channels."),
        "emoji" if ui.emoji.is_empty() => Some(REQUIRED),
        "list" if ui.list.is_empty() => Some(REQUIRED),
        // Other filters can stand alone.
        "words"
            if ui.sieve != Sieve::default()
                && ui
                    .groups
                    .iter()
                    .all(|group| all_words(&group.all).is_empty()) =>
        {
            None
        }
        "words"
            if ui
                .groups
                .iter()
                .any(|group| all_words(&group.all).is_empty()) =>
        {
            Some(REQUIRED)
        }
        "people" if ui.sieve.people.as_ref().is_some_and(Vec::is_empty) => Some(REQUIRED),
        "schedule" => plan(ui).wrong(times::now()),
        "vars" => {
            let names = ui.vars.iter().map(|(edit, _)| edit.text.trim());
            let names: Vec<&str> = names.collect();
            let plain = |name: &&str| name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if names.iter().any(|name| name.is_empty()) {
                Some("Variable name is required")
            } else if !names.iter().all(plain) {
                Some("Variable name can only contain letters, numbers, and underscores")
            } else if (1..names.len()).any(|at| names[..at].contains(&names[at])) {
                Some("A variable with this name already exists")
            } else {
                None
            }
        }
        _ => None,
    }
}

fn parts(kind: &Value) -> &'static [&'static str] {
    match (kind["type"].as_str().unwrap_or_default(), event(kind)) {
        ("scheduled", _) => &["schedule"],
        ("webhook", _) => &["vars"],
        (_, "message_posted") => &["channels", "words", "people"],
        (_, "reaction_added") => &["emoji", "channels"],
        (_, "user_joined_channel") => &["channels"],
        (_, "list_record_created" | "list_record_updated") => &["list"],
        _ => &[],
    }
}

fn is_ready(ui: &Ui) -> bool {
    parts(&ui.kind).iter().all(|part| wrong(ui, part).is_none())
}

/// What Slack needs to make or change a trigger. `inputs` is what it gives to the workflow.
pub fn params(
    s: &State,
    id: &str,
    kind: &str,
    detail: &Value,
    inputs: &Value,
) -> Vec<(&'static str, String)> {
    let Some(flow) = &s.builder.flow else {
        return Vec::new();
    };
    let key = match detail_key(kind) {
        "schedule" => "schedule",
        "event" => "event",
        "webhook" => "webhook",
        _ => "shortcut",
    };
    vec![
        ("type", kind.to_owned()),
        ("trigger_id", id.to_owned()),
        ("inputs", inputs.to_string()),
        ("workflow", flow.id.clone()),
        ("name", flow.title.clone()),
        ("description", flow.about.clone()),
        ("workflow_app_id", flow.app.clone()),
        (key, detail.to_string()),
    ]
}

/// Keeps the trigger that Slack sent back.
pub fn land(s: &mut State, answer: &Value) {
    let mut sent = answer["trigger"].clone();
    if !sent["available_data"].is_object() {
        // The list of ways to start says the same.
        let same = |one: &&Value| one["type"] == sent["type"] && event(one) == event(&sent);
        if let Some(kind) = s.builder.starts.iter().find(same) {
            sent["available_data"] = kind["available_data"].clone();
        }
    }
    if let Some(trigger) = Trigger::read(&sent) {
        s.builder.trigger = Some(Rc::new(trigger));
    }
}

fn save(s: &mut State, _: &mut Tx) {
    s.builder.start.tried = true;
    if !is_ready(&s.builder.start) {
        return;
    }
    let kind = s.builder.start.kind["type"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let known = s.builder.start.id.clone();
    let same = s
        .builder
        .trigger
        .as_ref()
        .is_some_and(|trigger| trigger.kind == kind);
    let inputs = if same {
        taken(s, &Value::Null).0
    } else {
        json!({})
    };
    let id = known.clone().unwrap_or_else(fresh_id);
    let params = params(s, &id, &kind, &now(s), &inputs);
    let method = if known.is_some() {
        "workflows.triggers.update"
    } else {
        "workflows.triggers.create"
    };
    s.builder.busy = true;
    s.builder.error = None;
    let flow = s.builder.id.clone();
    s.ask(method, params, move |s, result, tx| {
        if s.builder.id != flow {
            return;
        }
        s.builder.busy = false;
        match result {
            Ok(answer) => {
                land(s, &answer);
                close(s, tx);
                if known.is_some() {
                    s.toast("Workflow start has been updated".into(), tx);
                }
            }
            Err(error) => failed(s, "Slack did not save how the workflow starts.", &error, tx),
        }
    });
}

// ---- drawing ----

fn channels(s: &State, about: Option<&str>, hint: &'static str) -> El {
    let ui = &s.builder.start;
    let wrong = wrong(ui, "channels").filter(|_| ui.tried);
    let set = |s: &mut State, values: Vec<String>, _: &mut Tx| s.builder.start.channels = values;
    let now = ui.channels.clone();
    let field = pick::many(
        s,
        ("start-channels", hint),
        "channel_id",
        &now,
        wrong.is_some(),
        set,
    )
    .on_press(move |s: &mut State, tx: &mut Tx| {
        let want = pick::Want {
            kind: "channel_id".to_owned(),
            chosen: now.clone(),
            ..pick::Want::default()
        };
        pick::open_many(s, "start-channels", want, set, tx);
    });
    let field = match about {
        Some(about) => col()
            .w_full()
            .gap(6.0)
            .child(quiet(about, theme::muted()).font(theme::BODY))
            .child(field),
        None => field,
    };
    titled("Channels", false, wrong, field)
}

fn emoji(s: &State) -> El {
    let ui = &s.builder.start;
    let pills = ui.emoji.iter().enumerate().map(|(at, name)| {
        row()
            .key(format!("start-emoji-{at}"))
            .role("button")
            .label(format!("Remove :{name}:"))
            .help("Remove")
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .h(28.0)
            .px(8.0)
            .gap(6.0)
            .center_y()
            .radius(14.0)
            .fill(theme::link_wash())
            .on_press(move |s: &mut State| {
                s.builder.start.emoji.remove(at);
            })
            .child(messages::body::emoji(s, name, 16.0))
            .child(Icon::Close.el(12.0, theme::muted()))
    });
    let add = ui::small_button("start-emoji", "", Look::Plain)
        .label("Add Emoji")
        .radius(4.0)
        .gap(4.0)
        .child(Icon::AddReaction.el(16.0, theme::text()))
        .child(
            text("Add Emoji")
                .font(theme::LABEL_BOLD)
                .color(theme::text()),
        )
        .on_press(|s: &mut State, tx: &mut Tx| {
            let then = |s: &mut State, name: String, _: &mut Tx| {
                let known = &mut s.builder.start.emoji;
                if !known.contains(&name) {
                    known.push(name);
                }
            };
            let target = emoji_picker::Target::Ask(emoji_picker::Then(Rc::new(then)));
            emoji_picker::open(s, target, "start-emoji", tx);
        });
    let wrong = wrong(ui, "emoji").filter(|_| ui.tried);
    let line = row()
        .w_full()
        .gap(6.0)
        .center_y()
        .flex_wrap()
        .children(pills)
        .child(add);
    titled("Emoji reactions", false, wrong, line)
}

fn list(s: &State) -> El {
    let ui = &s.builder.start;
    let wrong = wrong(ui, "list").filter(|_| ui.tried);
    let field = pick::field(
        s,
        "start-list",
        "list_id",
        &ui.list,
        "Choose an option…",
        wrong.is_some(),
    );
    let field = field.on_press(|s: &mut State, tx: &mut Tx| {
        let want = pick::Want {
            kind: "list_id".into(),
            vars: Vec::new(),
            chosen: vec![s.builder.start.list.clone()],
            many: false,
            ..pick::Want::default()
        };
        let then = |s: &mut State, id: String, _: &mut Tx| s.builder.start.list = id;
        pick::open(s, "start-list", want, Rc::new(then), tx);
    });
    titled("Select a List", false, wrong, field)
}

fn tags_of(s: &mut State, group: usize, excluded: bool) -> Option<&mut Tags> {
    let group = s.builder.start.groups.get_mut(group)?;
    if excluded {
        group.none.as_mut()
    } else {
        Some(&mut group.all)
    }
}

/// A field that takes words one by one.
fn tags(tags: &Tags, group: usize, excluded: bool, wrong: bool) -> El {
    let key = format!("start-words-{group}-{excluded}");
    let pills = tags.words.iter().enumerate().map(|(at, word)| {
        row()
            .key(format!("{key}-pill-{word}"))
            .h(26.0)
            .pl(8.0)
            .pr(2.0)
            .gap(4.0)
            .center_y()
            .radius(4.0)
            .fill(theme::link_wash())
            .child(crate::workflows::words(
                word,
                theme::BODY_BOLD,
                theme::body(),
            ))
            .child(
                ui::plain_button(format!("{key}-drop-{at}"), "Remove")
                    .size(20.0, 20.0)
                    .hover_fill(theme::hover())
                    .on_press(move |s: &mut State| {
                        if let Some(tags) = tags_of(s, group, excluded) {
                            tags.words.remove(at);
                        }
                    })
                    .child(Icon::Close.el(14.0, theme::body())),
            )
    });
    let hint = if tags.words.is_empty() {
        "Add words or phrases"
    } else {
        ""
    };
    let field = text_input(&tags.edit, theme::BODY)
        .key(key.clone())
        .label("Add words or phrases")
        .single_line()
        .no_focus_ring()
        .color(theme::text())
        .placeholder(hint, theme::faint())
        .grow(1.0)
        .min_w(120.0)
        .h(26.0)
        .align_y(Align::Center)
        .on_edit_opt(move |s: &mut State| Some(&mut tags_of(s, group, excluded)?.edit))
        .on_input_change(move |s: &mut State, _: &mut Tx| {
            // A comma ends a word.
            let Some(tags) = tags_of(s, group, excluded) else {
                return;
            };
            if tags.edit.text.contains(',') {
                let typed = tags.edit.text.clone();
                for word in typed.split(',').map(str::trim) {
                    if !word.is_empty() && !tags.words.iter().any(|known| known == word) {
                        tags.words.push(word.to_owned());
                    }
                }
                clear(&mut tags.edit);
            }
        });
    row()
        .w_full()
        .min_h(36.0)
        .px(12.0)
        .py(4.0)
        .gap(6.0)
        .center_y()
        .flex_wrap()
        .radius(8.0)
        .fill(theme::bg())
        .border(
            1.0,
            if wrong {
                theme::danger()
            } else {
                theme::input_edge()
            },
        )
        .focus_within_ring(1.0, -1.0, theme::link())
        .child(ui::glow(key.clone()))
        .on_key_preview(move |s: &mut State, event: &KeyEvent, _: &mut Tx| {
            let Some(tags) = tags_of(s, group, excluded) else {
                return false;
            };
            let empty = tags.edit.text.trim().is_empty();
            match event.key {
                Key::Backspace if tags.edit.text.is_empty() => tags.words.pop().is_some(),
                Key::Enter | Key::Tab if !empty => {
                    tags.words = all_words(tags);
                    clear(&mut tags.edit);
                    true
                }
                _ => false,
            }
        })
        .children(pills)
        .child(field)
}

/// The word between two groups.
fn or() -> El {
    let line = || spacer_line().w(0.0).grow(1.0);
    row()
        .w_full()
        .gap(20.0)
        .center_y()
        .child(line())
        .child(text("or").font(theme::BODY_BOLD).color(theme::body()))
        .child(line())
}

fn keywords(s: &State) -> Vec<El> {
    let ui = &s.builder.start;
    let count = ui.groups.len();
    let mut out = vec![
        col()
            .w_full()
            .child(super::heading("Keyword groups", false))
            .child(
                quiet(
                    "The message must match all keywords in a group. Matching any group triggers the workflow.",
                    theme::muted(),
                )
                .font(theme::BODY),
            ),
    ];
    for (at, group) in ui.groups.iter().enumerate() {
        if at > 0 {
            out.push(or());
        }
        let wrong = ui.tried && all_words(&group.all).is_empty();
        let title = format!("Keyword group {}", at + 1);
        let head = row()
            .w_full()
            .gap(12.0)
            .center_y()
            .child(Icon::Filter.el(18.0, theme::body()))
            .child(
                text(title)
                    .font(theme::BODY_BOLD)
                    .color(theme::body())
                    .grow(1.0),
            )
            .children((count > 1).then(|| {
                ui::icon_button(format!("start-group-drop-{at}"), "Delete", Icon::Trash).on_press(
                    move |s: &mut State| {
                        s.builder.start.groups.remove(at);
                    },
                )
            }));
        let include = col()
            .w_full()
            .gap(4.0)
            .child(super::heading("Include ALL of these keywords", false))
            .child(
                quiet(
                    "Message must contain every word to trigger the workflow.",
                    theme::muted(),
                )
                .font(theme::BODY),
            )
            .child(tags(&group.all, at, false, wrong))
            .children(wrong.then(|| missing(REQUIRED)))
            .child(quiet(
                "Enter, tab or comma to separate keywords.",
                theme::muted(),
            ));
        let exclude = match &group.none {
            Some(none) => col()
                .w_full()
                .gap(4.0)
                .child(
                    row()
                        .w_full()
                        .center_y()
                        .child(super::heading("Exclude ANY of these keywords", false).grow(1.0))
                        .child(
                            ui::link(format!("start-exclude-drop-{at}"), "Delete").on_press(
                                move |s: &mut State| s.builder.start.groups[at].none = None,
                            ),
                        ),
                )
                .child(tags(none, at, true, false)),
            None => row()
                .key(format!("start-exclude-{at}"))
                .role("button")
                .label("Add excluded keywords")
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .gap(4.0)
                .center_y()
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.builder.start.groups[at].none = Some(Tags::default());
                    tx.focus_when_shown(format!("start-words-{at}-true"), false);
                })
                .child(
                    text("Add excluded keywords")
                        .font(theme::BODY)
                        .color(theme::link()),
                )
                .child(Icon::Right.el(14.0, theme::link())),
        };
        out.push(
            col()
                .w_full()
                .padding(16.0)
                .gap(12.0)
                .items_start()
                .radius(4.0)
                .fill(theme::raised())
                .border(1.0, theme::border())
                .child(head)
                .child(include)
                .child(exclude),
        );
    }
    let more = ui::small_button("start-group", "", Look::Plain)
        .label("Add Keyword Group")
        .radius(4.0)
        .gap(4.0)
        .child(Icon::Plus.el(14.0, theme::text()))
        .child(
            text("Add Keyword Group")
                .font(theme::LABEL_BOLD)
                .color(theme::text()),
        );
    let empty = |group: &Group| all_words(&group.all).is_empty();
    out.push(or());
    out.push(row().child(if ui.groups.iter().any(empty) {
        ui::off(more).border(0.0, theme::CLEAR)
    } else {
        more.on_press(|s: &mut State| s.builder.start.groups.push(Group::default()))
    }));
    out.push(sieves(s));
    out
}

/// The advanced filters, below a link that shows them.
fn sieves(s: &State) -> El {
    let ui = &s.builder.start;
    let sieve = &ui.sieve;
    let (label, icon) = if ui.more {
        ("Hide Advanced Filters", Icon::Down)
    } else {
        ("Show Advanced Filters", Icon::Right)
    };
    let link = row()
        .key("start-more")
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .gap(4.0)
        .center_y()
        .on_press(|s: &mut State| s.builder.start.more = !s.builder.start.more)
        .child(text(label).font(theme::BODY).color(theme::link()))
        .child(icon.el(14.0, theme::link()));
    let out = col().w_full().items_start().gap(16.0).child(link);
    if !ui.more {
        return out;
    }
    let boxes = |never: bool| {
        let marks = if never { sieve.never } else { sieve.only };
        MARKS.iter().enumerate().map(move |(at, (name, ..))| {
            super::check(
                &format!("start-mark-{never}-{at}"),
                name,
                marks[at],
                move |s, _| {
                    let sieve = &mut s.builder.start.sieve;
                    let (this, other) = if never {
                        (&mut sieve.never, &mut sieve.only)
                    } else {
                        (&mut sieve.only, &mut sieve.never)
                    };
                    this[at] = !this[at];
                    // A message cannot be both.
                    other[at] &= !this[at];
                },
            )
        })
    };
    let group = |label: &str| col().w_full().gap(6.0).child(super::heading(label, true));
    let some = sieve.people.is_some();
    let person = super::check(
        "start-mark-people",
        "Messages from specific users",
        some,
        move |s, _| s.builder.start.sieve.people = (!some).then(Vec::new),
    );
    let people = sieve.people.clone().map(|people| {
        let set = |s: &mut State, people: Vec<String>, _: &mut Tx| {
            s.builder.start.sieve.people = Some(people);
        };
        let wrong = wrong(ui, "people").filter(|_| ui.tried);
        let key = ("start-people", "Select users");
        let field = pick::many(s, key, "user_id", &people, wrong.is_some(), set);
        let field = field.on_press(move |s: &mut State, tx: &mut Tx| {
            let want = pick::Want {
                kind: "user_id".into(),
                chosen: people.clone(),
                ..pick::Want::default()
            };
            pick::open_many(s, "start-people", want, set, tx);
        });
        col()
            .w_full()
            .gap(4.0)
            .child(field)
            .children(wrong.map(missing))
    });
    out.child(group("Run workflow only for").children(boxes(false)))
        .child(
            group("Do not run workflow for")
                .children(boxes(true))
                .child(person)
                .children(people),
        )
}

fn unit_field(ui: &Ui) -> El {
    let many = ui.every.text.trim() != "1";
    let units = Unit::ALL.iter().map(|unit| {
        let name = unit.name().to_owned();
        let label = if many {
            format!("{name}s")
        } else {
            name.clone()
        };
        (name, label)
    });
    let now = ui.schedule.unit.name();
    form::choices(
        "start-unit".into(),
        now,
        units.collect(),
        false,
        |s, name, _| {
            let found = Unit::ALL.iter().find(|unit| unit.name() == name);
            s.builder.start.schedule.unit = found.copied().unwrap_or_default();
        },
    )
}

fn radio(key: &'static str, label: &str, on: bool, turn: fn(&mut State)) -> El {
    settings::option(key, label, "", on, true).on_press(move |s: &mut State| turn(s))
}

fn day_field(key: &'static str, day: i64, set: fn(&mut State, i64)) -> El {
    ui::picker(key, Icon::Calendar, &times::day_name(day)).on_press(
        move |s: &mut State, tx: &mut Tx| {
            let then = move |s: &mut State, day: i64, _: &mut Tx| set(s, day);
            times::calendar(s, key, day, Rc::new(then), tx);
        },
    )
}

fn number(key: &'static str, edit: &TextEdit, of: fn(&mut State) -> &mut TextEdit) -> El {
    ui::labeled_field(key, "", "1", edit, move |s| Some(of(s)))
}

fn schedule_parts(s: &State) -> Vec<El> {
    let ui = &s.builder.start;
    let plan = &ui.schedule;
    let minute = plan.minute;
    let half = |field: El| el().grow(1.0).w(0.0).child(field);
    let clock = ui::picker("start-clock", Icon::Clock, &times::clock(s, minute)).on_press(
        move |s: &mut State, tx: &mut Tx| {
            let then =
                |s: &mut State, minute: i64, _: &mut Tx| s.builder.start.schedule.minute = minute;
            times::clocks(s, "start-clock", minute, Rc::new(then), tx);
        },
    );
    let wrong = wrong(ui, "schedule").filter(|_| ui.tried);
    let starts = row()
        .w_full()
        .gap(16.0)
        .child(half(day_field("start-day", plan.day, |s, day| {
            s.builder.start.schedule.day = day;
        })))
        .child(half(clock));
    let zone = settings::zone_select(s, 464.0, Some(&plan.zone), |s, zone| {
        s.builder.start.schedule.zone = zone.to_owned();
    });
    let often = Often::ALL
        .iter()
        .map(|often| (often.key().to_owned(), plan.label(*often)));
    let often = form::choices(
        "start-often".into(),
        plan.often.key(),
        often.collect(),
        false,
        |s, key, _| {
            let found = Often::ALL.iter().find(|often| often.key() == key);
            s.builder.start.schedule.often = found.copied().unwrap_or_default();
        },
    );
    let about = "This workflow will start on a set date and time. Also, you can set this workflow to repeat automatically";
    let mut out = vec![
        quiet(about, theme::muted()).font(theme::BODY),
        titled("Starts on", false, wrong, starts),
        titled("Time zone", false, None, zone),
        titled("Frequency", false, None, often),
    ];
    if plan.often != Often::Custom {
        return out;
    }
    let every = row()
        .w_full()
        .gap(8.0)
        .child(el().w(80.0).child(number("start-every", &ui.every, |s| {
            &mut s.builder.start.every
        })))
        .child(half(unit_field(ui)));
    out.push(titled("Repeat every", false, None, every));
    if plan.unit == Unit::Week {
        let days = schedule::WEEK.iter().enumerate().map(|(at, name)| {
            let on = plan.days.contains(&at);
            ui::plain_button(format!("start-weekday-{at}"), name)
                .checked(on)
                .size(36.0, 36.0)
                .radius(18.0)
                .border(1.0, if on { theme::CLEAR } else { theme::edge() })
                .fill(if on { theme::accent() } else { theme::bg() })
                .on_press(move |s: &mut State| {
                    let days = &mut s.builder.start.schedule.days;
                    match days.iter().position(|day| *day == at) {
                        Some(there) if days.len() > 1 => {
                            days.remove(there);
                        }
                        Some(_) => {}
                        None => days.push(at),
                    }
                    days.sort_unstable();
                })
                .child(text(&name[..1]).font(theme::BODY_BOLD).color(if on {
                    theme::on_color()
                } else {
                    theme::text()
                }))
        });
        out.push(titled(
            "Repeat on",
            false,
            None,
            row().gap(8.0).children(days),
        ));
    }
    let after = matches!(plan.ends, Ends::After(_));
    let until = match plan.ends {
        Ends::On(day) => Some(day),
        _ => None,
    };
    let ends = col()
        .w_full()
        .gap(4.0)
        .child(radio(
            "start-never",
            "Never",
            plan.ends == Ends::Never,
            |s| {
                s.builder.start.schedule.ends = Ends::Never;
            },
        ))
        .child(radio(
            "start-until",
            "After a specific date",
            until.is_some(),
            |s| {
                let plan = &mut s.builder.start.schedule;
                plan.ends = Ends::On(plan.day + 30);
            },
        ))
        .children(until.map(|day| {
            el().w(240.0)
                .pl(25.0)
                .child(day_field("start-until-day", day, |s, day| {
                    s.builder.start.schedule.ends = Ends::On(day);
                }))
        }))
        .child(radio(
            "start-after",
            "After a set number of occurrences",
            after,
            |s| {
                s.builder.start.schedule.ends = Ends::After(10);
            },
        ))
        .children(after.then(|| {
            el().w(120.0)
                .pl(25.0)
                .child(number("start-count", &ui.count, |s| {
                    &mut s.builder.start.count
                }))
        }));
    out.push(titled("Ends", false, None, ends));
    out
}

/// A link that nobody can change, with a button that copies it.
pub fn link(key: &'static str, url: &str) -> El {
    let copied = url.to_owned();
    row()
        .w_full()
        .gap(8.0)
        .child(
            row()
                .grow(1.0)
                .w(0.0)
                .h(36.0)
                .px(12.0)
                .center_y()
                .radius(8.0)
                .border(1.0, theme::input_edge())
                .child(crate::workflows::words(url, theme::BODY, theme::text())),
        )
        .child(ui::button(key, "Copy Link", Look::Plain).on_press(
            move |s: &mut State, tx: &mut Tx| menus::copy(s, copied.clone(), "the link", tx),
        ))
}

fn webhook(s: &State) -> Vec<El> {
    let ui = &s.builder.start;
    let wrong = wrong(ui, "vars").filter(|_| ui.tried);
    let rows = ui.vars.iter().enumerate().map(|(at, (edit, kind))| {
        let name = ui::labeled_field(
            &format!("start-var-{at}"),
            "",
            "Enter a variable name",
            edit,
            move |s| Some(&mut s.builder.start.vars.get_mut(at)?.0),
        );
        let kinds = TYPES
            .iter()
            .map(|(kind, name)| ((*kind).to_owned(), (*name).to_owned()));
        let kind = form::choices(
            format!("start-var-kind-{at}"),
            TYPES[*kind].0,
            kinds.collect(),
            false,
            move |s, kind, _| {
                let found = TYPES.iter().position(|(known, _)| *known == kind);
                s.builder.start.vars[at].1 = found.unwrap_or(0);
            },
        );
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(el().grow(1.0).w(0.0).child(name))
            .child(el().w(170.0).child(kind))
            .child(
                ui::icon_button(format!("start-var-drop-{at}"), "Delete", Icon::Close).on_press(
                    move |s: &mut State| {
                        s.builder.start.vars.remove(at);
                    },
                ),
            )
    });
    let label = if ui.vars.is_empty() {
        "Set Up Variables"
    } else {
        "Add Variable"
    };
    let add = ui::small_button("start-var", label, Look::Plain)
        .radius(4.0)
        .on_press(|s: &mut State, tx: &mut Tx| {
            let at = s.builder.start.vars.len();
            s.builder.start.vars.push((TextEdit::default(), 0));
            tx.focus_when_shown(format!("start-var-{at}"), false);
        });
    let vars = col()
        .w_full()
        .gap(8.0)
        .items_start()
        .child(
            quiet(
                "Use data that comes in with your web request in other steps of this workflow.",
                theme::body(),
            )
            .font(theme::BODY),
        )
        .children(rows)
        .child(add);
    let safe = said(
        s,
        "*Be sure to keep your request URL secure*, as anyone with the link will have the ability to trigger your workflow.",
    );
    let url = s
        .builder
        .trigger
        .as_ref()
        .map(|trigger| trigger.url.clone());
    let url = url.filter(|url| ui.id.is_some() && url.contains("/triggers/"));
    let address = match url {
        Some(url) => link("start-copy", &url),
        None => quiet(
            "The URL will be created after you save this information.",
            theme::body(),
        )
        .font(theme::BODY),
    };
    vec![
        quiet(
            "This workflow will start when a third-party app or service sends a web request to a URL.",
            theme::body(),
        ),
        titled("Data Variables", false, wrong, vars),
        note(safe),
        titled("Web request URL", false, None, address),
    ]
}

fn shortcut(s: &State) -> Vec<El> {
    let flow = s.builder.flow.as_ref();
    let url = s
        .builder
        .trigger
        .as_ref()
        .map(|trigger| trigger.url.clone());
    let live = flow.is_some_and(|flow| flow.published);
    let first = match url.filter(|url| live && !url.is_empty()) {
        Some(url) => titled("Workflow link", false, None, link("start-copy", &url)),
        None => {
            let example = row()
                .w_full()
                .h(36.0)
                .px(12.0)
                .center_y()
                .radius(8.0)
                .border(1.0, theme::input_edge())
                .child(crate::workflows::words(
                    "https://slack.com/example-workflow-link",
                    theme::BODY,
                    theme::body(),
                ));
            col()
                .w_full()
                .gap(6.0)
                .child(titled("Example workflow link", false, None, example))
                .child(quiet(
                    "We will generate a real link here once you publish the workflow.",
                    theme::muted(),
                ))
        }
    };
    vec![
        first,
        col()
            .w_full()
            .child(super::heading(
                "Use this link in any message, canvas or channel",
                false,
            ))
            .child(
                quiet(
                    "People can also find your workflow link in Search or using a /Slash command.",
                    theme::body(),
                )
                .font(theme::BODY),
            ),
    ]
}

pub fn view(s: &State) -> El {
    let ui = &s.builder.start;
    let body = match (
        ui.kind["type"].as_str().unwrap_or_default(),
        event(&ui.kind),
    ) {
        ("scheduled", _) => schedule_parts(s),
        ("webhook", _) => webhook(s),
        ("shortcut", _) => shortcut(s),
        (_, "message_posted") => {
            let team = s.store().team.name.clone();
            let about = format!("Select up to {CHANNELS} public channels in {team}.");
            let mut body = vec![
                quiet(
                    "The workflow starts when a message in the selected channels meets your keywords and filter conditions.",
                    theme::body(),
                )
                .font(theme::BODY),
                channels(s, Some(&about), "Select channels to monitor"),
            ];
            body.extend(keywords(s));
            body
        }
        (_, "reaction_added") => vec![emoji(s), channels(s, None, "Select channels")],
        (_, "user_joined_channel") => vec![channels(s, None, "Select channels")],
        (_, "list_record_created" | "list_record_updated") => vec![list(s)],
        _ => vec![quiet(
            "Taut Native cannot change the settings of this event yet. You can change them in Slack.",
            theme::body(),
        )],
    };
    let flow = s.builder.flow.as_ref();
    // People have it already, so only its settings can change.
    let fixed = flow.is_some_and(|flow| flow.published || flow.published_at > 0);
    let back: Run = Rc::new(|s: &mut State, tx: &mut Tx| library::events(s, tx));
    let ready = !ui.tried || is_ready(ui);
    frame(
        s,
        Frame {
            title: ui.kind["label"].as_str().unwrap_or("Start the workflow"),
            about: None,
            top: None,
            back: (!fixed).then_some(back),
            inner: false,
            body,
            foot: vec![
                cancel(),
                main_button(
                    s,
                    if ui.id.is_some() { "Save" } else { "Continue" },
                    ready,
                    save,
                ),
            ],
        },
    )
}

// ---- the card ----

fn joined(parts: Vec<El>) -> Vec<El> {
    let count = parts.len();
    let mut out = Vec::new();
    for (at, part) in parts.into_iter().enumerate() {
        out.push(part);
        if at + 1 < count {
            out.push(bold("or"));
        }
    }
    out
}

fn bold(words: &str) -> El {
    crate::workflows::words(words, theme::BODY_BOLD, theme::body())
}

/// How the workflow starts, in words.
pub fn summary(s: &State, trigger: &Trigger) -> El {
    let detail = trigger.detail();
    let line = row().gap(5.0).center_y().shrink();
    let channels = || {
        let all = strings(&detail["channel_ids"]).into_iter();
        joined(
            all.map(|id| plate(&pick::words(s, "channel_id", &id), None))
                .collect(),
        )
    };
    match (&*trigger.kind, event(&trigger.json)) {
        ("shortcut", _) => line.child(bold("Starts from a link in Slack")),
        ("webhook", _) => line.child(bold("Starts with a webhook")),
        ("scheduled", _) => line.child(bold(&Schedule::read(detail).words(s))),
        (_, "user_joined_channel") => line
            .child(bold("Starts when a person joins"))
            .children(channels()),
        (_, "reaction_added") => {
            let emoji = read_emoji(&detail["filter"]).into_iter();
            let emoji = emoji
                .map(|name| messages::body::emoji(s, &name, 20.0))
                .collect();
            line.child(bold("Starts when someone reacts with"))
                .children(joined(emoji))
                .child(bold("in"))
                .children(channels())
        }
        (_, "list_record_created") => {
            let list = strings(&detail["channel_ids"]);
            let list = list
                .first()
                .map(|channel| list_of(channel))
                .unwrap_or_default();
            line.child(bold("Starts when an item is created in"))
                .child(plate(&pick::words(s, "list_id", &list), None))
        }
        (_, "message_posted") => line.child(bold("Starts when a message is posted with keywords")),
        (_, other) => line.child(bold(&format!(
            "Starts with {}",
            short(other).replace('_', " ")
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keywords_read_back() {
        let groups = vec![
            (
                vec!["help".to_owned(), "it's down".to_owned()],
                vec!["test".to_owned()],
            ),
            (vec!["fire".to_owned()], vec![]),
        ];
        let sieve = Sieve {
            only: [true, false, false],
            never: [false, true, true],
            people: Some(vec!["U1".into(), "U2".into()]),
        };
        let filter = write_words(&groups, &sieve);
        assert_eq!(read_sieve(&filter), sieve);
        // As Slack's client writes them.
        let node = |operator: &str, words: &str| json!({"operator": operator, "inputs": [{"statement": words}]});
        assert_eq!(
            filter["root"]["inputs"].as_array().unwrap()[1..],
            [
                node("NOT", "{{data.thread_ts}} == null"),
                node("AND", "{{data.app_id}} == null"),
                node("AND", "{{data.from_agent}} == false"),
                node("AND", "{{data.user_id}} != 'U1'"),
                node("AND", "{{data.user_id}} != 'U2'"),
            ]
        );
        assert_eq!(read_words(&filter), groups);
        let any = filter["root"]["inputs"][0]["inputs"].as_array().unwrap();
        assert_eq!(any.len(), 8, "each group looks in four parts of a message");
        assert_eq!(
            any[1]["inputs"][1]["statement"],
            "{{data.attachments_text}} CONTAINS \"it's down\""
        );
        assert_eq!(any[0]["inputs"][2]["operator"], "NOT");
    }

    #[test]
    fn emoji_read_back() {
        let names = vec!["tada".to_owned(), "+1".to_owned()];
        assert_eq!(read_emoji(&write_emoji(&names)), names);
        let alone = json!({"version": 1, "root": {"statement": "{{data.reaction}} == eyes"}});
        assert_eq!(read_emoji(&alone), ["eyes"]);
        assert_eq!(read_emoji(&Value::Null), [""; 0]);
    }

    #[test]
    fn a_list_has_its_own_channel() {
        assert_eq!(channel_of("F0ABC"), "C0ABC");
        assert_eq!(list_of("C0ABC"), "F0ABC");
    }
}
