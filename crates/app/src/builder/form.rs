//! The window with the settings of a step.

use std::rc::Rc;

use rune::{Align, Cursor, Cx, El, Side, TextEdit, Tx, col, el, row, spacer, text};
use rustc_hash::FxHashMap;
use serde_json::{Map, Value, json};
use taut_slack::body::{self, Body, Inline};

use super::flow::{self, FORM, Function, GATHER, Param, Step, Var, read_words, write_words};
use super::{
    Frame, REQUIRED, Window, button, cancel, check, close, fetch, frame, fresh_id, heading,
    main_button, missing, note, pick, question, quiet, repeat, save_step, show, titled, vars,
};
use crate::cards::Load;
use crate::composer::{self, draft};
use crate::icons::Icon;
use crate::menus::{self, Item};
use crate::overlay::Run;
use crate::state::State;
use crate::ui::{self, Look};
use crate::{emoji_picker, messages, theme, times};

const CHOOSE: &str = "Choose an option…";
/// The longest title of a form.
pub const TITLE: usize = 24;
const DELAY: &str = "minutes_to_delay";
/// The units of a delay, with their minutes.
const UNITS: [(&str, i64); 3] = [("Minutes", 1), ("Hours", 60), ("Days", 1440)];
const NO_FORM: &str = "To use this step, you’ll need to add a message step with a button or your workflow needs to start from a link in Slack.";

#[derive(Default)]
pub struct Ui {
    pub step: Step,
    /// The step that the new one comes after. `None` changes a step that is there.
    pub after: Option<String>,
    back: Option<Run>,
    /// The fields that hold text, by the path of their setting.
    pub edits: FxHashMap<String, TextEdit>,
    /// The setting that the message box holds.
    note: Option<String>,
    /// The settings that depend on another one, such as the fields of a list.
    pub fields: Vec<Param>,
    pub asked: Option<String>,
    pub load: Load,
    unit: usize,
    /// The user tried to save, so the window marks what is missing.
    pub tried: bool,
}

impl Ui {
    pub fn of(step: Step, after: Option<String>) -> Self {
        Self {
            step,
            after,
            ..Self::default()
        }
    }
}

/// A plain value as text.
pub fn as_words(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(words) => words.clone(),
        Value::Array(all) => all.iter().map(as_words).collect::<Vec<_>>().join(", "),
        Value::Object(_) => String::new(),
        other => other.to_string(),
    }
}

/// Minutes in the largest unit that they fill.
pub fn delay(minutes: i64) -> (i64, &'static str) {
    let units = UNITS.iter().rev();
    let mut units = units.filter(|(_, size)| minutes >= *size && minutes % size == 0);
    units
        .next()
        .map_or((minutes, UNITS[0].0), |(name, size)| (minutes / size, name))
}

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(words) => words.trim().is_empty(),
        Value::Array(all) => all.is_empty(),
        Value::Object(all) => all.is_empty(),
        _ => false,
    }
}

fn is_message(param: &Param) -> bool {
    matches!(&*param.kind, "rich_text" | "expanded_rich_text")
}

/// Whether the user types it.
fn is_text(param: &Param) -> bool {
    let known = [
        "boolean",
        "array",
        "object",
        "blocks",
        "form_input_object",
        "interactivity",
        "user_id",
        "channel_id",
        "usergroup_id",
        "list_id",
        "canvas_id",
        "message_context",
        "reaction",
        "date",
        "timestamp",
    ];
    param.choices.is_empty() && !is_message(param) && !known.contains(&&*param.kind)
}

/// The value at a path such as `topic` or `columns.Col1`.
pub fn at<'a>(inputs: &'a Value, path: &str) -> &'a Value {
    match path.split_once('.') {
        Some((name, field)) => &inputs[name]["value"][field],
        None => &inputs[path]["value"],
    }
}

pub fn put(inputs: &mut Value, path: &str, value: Value) {
    if !inputs.is_object() {
        *inputs = json!({});
    }
    let (name, field) = match path.split_once('.') {
        Some((name, field)) => (name, Some(field)),
        None => (path, None),
    };
    match field {
        Some(field) => {
            let known = &mut inputs[name]["value"];
            if !known.is_object() {
                *known = json!({});
            }
            if is_empty(&value) {
                known.as_object_mut().and_then(|known| known.remove(field));
            } else {
                known[field] = value;
            }
            if is_empty(&inputs[name]["value"]) {
                inputs.as_object_mut().and_then(|all| all.remove(name));
            }
        }
        None if is_empty(&value) => {
            inputs.as_object_mut().and_then(|all| all.remove(name));
        }
        None => inputs[name] = json!({ "value": value }),
    }
}

/// The settings of the step, with the ones that depend on others.
pub fn params(ui: &Ui) -> Vec<(String, Param)> {
    let mut out = Vec::new();
    for param in &ui.step.function.inputs {
        if ui.step.function.name == FORM && !["title", "fields"].contains(&&*param.name) {
            continue;
        }
        if param.asks.is_some() {
            let fields = ui.fields.iter().cloned();
            out.extend(fields.map(|field| (format!("{}.{}", param.name, field.name), field)));
        } else {
            out.push((param.name.clone(), param.clone()));
        }
    }
    out
}

// ---- opening ----

/// Opens the window for a new step.
pub fn begin(s: &mut State, function: &Rc<Function>, after: &str, back: Option<Run>, tx: &mut Tx) {
    let step = Step {
        id: fresh_id(),
        function: function.clone(),
        inputs: json!({}),
        ..Step::default()
    };
    enter(s, step, Some(after.to_owned()), back, tx);
}

/// Opens the window for a step of the workflow.
pub fn edit(s: &mut State, step: &Step, tx: &mut Tx) {
    if step.function.name == GATHER {
        return repeat::edit_gather(s, step, tx);
    }
    // The newer list says more about the settings than the step does.
    let mut step = step.clone();
    let known = s
        .builder
        .functions
        .iter()
        .find(|one| one.id == step.function.id);
    if let Some(known) = known {
        step.function = known.clone();
    }
    enter(s, step, None, None, tx);
}

fn enter(s: &mut State, step: Step, after: Option<String>, back: Option<Run>, tx: &mut Tx) {
    let known = step.clone();
    s.builder.fetch = fetch::Ui::default();
    s.builder.step = Ui {
        back,
        ..Ui::of(step, after)
    };
    let message = params(&s.builder.step)
        .into_iter()
        .find(|(_, param)| is_message(param));
    if let Some((path, _)) = message {
        let words = flow::read_message(at(&s.builder.step.step.inputs, &path));
        composer::start_words(s, "Ex: Hello!", &words);
        s.builder.step.note = Some(path);
    }
    prepare(s);
    fetch::edit(s, &known);
    show(s, Window::Step, tx);
    if let Some((path, _)) = params(&s.builder.step).first() {
        tx.focus_when_shown(field_key(path), false);
    }
    s.builder.first = fetch::now(s);
}

/// Makes what the open step needs to show its settings.
pub fn prepare(s: &mut State) {
    write_edits(s);
    ask_fields(s);
}

/// Makes the text fields for settings that have none yet.
fn write_edits(s: &mut State) {
    for (path, param) in params(&s.builder.step) {
        if !is_text(&param) || s.builder.step.edits.contains_key(&path) {
            continue;
        }
        let mut words = as_words(at(&s.builder.step.step.inputs, &path));
        if param.name == DELAY {
            let (count, unit) = delay(words.parse().unwrap_or(1));
            words = count.to_string();
            let at = UNITS.iter().position(|(name, _)| *name == unit);
            s.builder.step.unit = at.unwrap_or(0);
        }
        let edit = draft::paragraph(s, &read_words(&words));
        s.builder.step.edits.insert(path, edit);
    }
}

/// Asks for the settings that depend on another one, such as the fields of the chosen list.
fn ask_fields(s: &mut State) {
    let ui = &s.builder.step;
    let asks = ui.step.function.inputs.iter();
    let Some((name, function, needs)) = asks
        .filter_map(|param| {
            let (function, needs) = param.asks.clone()?;
            Some((param.name.clone(), function, needs))
        })
        .next()
    else {
        return;
    };
    let mut inputs = Map::new();
    for (key, from) in needs {
        let value = at(&ui.step.inputs, &from).clone();
        // Only a list that is already known has fields.
        if is_empty(&value) || value.as_str().is_some_and(flow::is_token) {
            s.builder.step.fields.clear();
            s.builder.step.asked = None;
            return;
        }
        inputs.insert(key, value);
    }
    let inputs = Value::from(inputs).to_string();
    if ui.asked.as_ref() == Some(&inputs) {
        return;
    }
    let params = vec![
        ("function", function),
        ("step_function_id", ui.step.function.id.clone()),
        ("workflow_step_id", ui.step.id.clone()),
        ("workflow_id", s.builder.id.clone()),
        ("hierarchical_parameter_name", json!([name]).to_string()),
        ("inputs", inputs.clone()),
    ];
    let ui = &mut s.builder.step;
    ui.asked = Some(inputs.clone());
    ui.fields.clear();
    ui.load = Load::Now;
    let method = "functions.workflows.steps.inputs.dynamicOptions.get";
    s.ask(method, params, move |s, result, _| {
        let was = fetch::now(s) == s.builder.first;
        // The form can be open by now, and then the step waits behind it.
        let ui = &mut s.builder;
        let ui = if ui.step.asked.as_ref() == Some(&inputs) {
            &mut ui.step
        } else if ui.fetch.other.asked.as_ref() == Some(&inputs) {
            &mut ui.fetch.other
        } else {
            return;
        };
        let found = match result {
            Ok(found) => found,
            Err(error) => {
                ui.load = Load::Failed(error);
                return;
            }
        };
        let list = [&found["options"], &found["dynamic_options"]];
        let list = list.into_iter().find_map(Value::as_array);
        let list = list.into_iter().flatten().filter_map(Param::read);
        ui.fields = list.collect();
        ui.load = Load::Done;
        write_edits(s);
        if was {
            s.builder.first = fetch::now(s);
        }
    });
}

// ---- values ----

/// The settings as the window shows them.
pub fn now(s: &State) -> Value {
    of(s, &s.builder.step)
}

/// The settings of this step with what the user wrote in its fields.
pub fn of(s: &State, ui: &Ui) -> Value {
    let mut inputs = ui.step.inputs.clone();
    for (path, param) in params(ui) {
        let Some(edit) = ui.edits.get(&path) else {
            continue;
        };
        let words = write_words(&draft::inlines(edit, 0..edit.text.len()));
        let value = match &*param.kind {
            _ if param.name == DELAY => {
                let count: i64 = words.parse().unwrap_or(0);
                json!(count * UNITS[ui.unit].1)
            }
            "number" | "integer" => match words.parse::<serde_json::Number>() {
                Ok(number) => Value::Number(number),
                Err(_) => words.into(),
            },
            _ => words.into(),
        };
        put(&mut inputs, &path, value);
    }
    if let Some(path) = &ui.note {
        let written: Body = composer::note(s);
        let empty = messages::body::plain(s, &written).trim().is_empty() && !has_tokens(&written);
        let value = if empty {
            Value::Null
        } else {
            body::to_blocks(&written)
        };
        put(&mut inputs, path, value);
    }
    inputs
}

fn has_tokens(content: &Body) -> bool {
    content.iter().any(|block| match block {
        body::Block::Text(items) => items
            .iter()
            .any(|item| matches!(item, Inline::Token { .. })),
        _ => true,
    })
}

/// What is wrong with the settings, by path.
pub fn wrongs(ui: &Ui, inputs: &Value) -> Vec<(String, &'static str)> {
    let mut out = Vec::new();
    for (path, param) in params(ui) {
        let value = at(inputs, &path);
        if param.name == DELAY {
            let minutes = value.as_i64().unwrap_or(0);
            if minutes < 1 {
                out.push((path, "Delay must be at least 1 minute."));
            } else if minutes >= 7 * 1440 {
                out.push((path, "Delay must be shorter than 7 days."));
            }
        } else if param.required && is_empty(value) {
            out.push((path, REQUIRED));
        } else if param.kind == "form_input_object" && is_empty(&value["elements"]) {
            out.push((path, "Add at least one question."));
        } else if ui.step.function.name == FORM && path == "title" && !fits(value) {
            out.push((path, "This title is too long."));
        } else if matches!(&*param.kind, "number" | "integer")
            && value.as_str().is_some_and(|words| !words.contains("{{"))
        {
            out.push((path, "This must be a number."));
        }
    }
    out
}

fn fits(title: &Value) -> bool {
    as_words(title).chars().count() <= TITLE
}

/// Whether a step of the workflow still needs settings.
pub fn is_unready(step: &Step) -> bool {
    let ui = Ui {
        step: step.clone(),
        ..Ui::default()
    };
    !wrongs(&ui, &step.inputs).is_empty()
}

pub fn set(s: &mut State, path: &str, value: Value) {
    put(&mut s.builder.step.step.inputs, path, value);
    ask_fields(s);
}

/// What the step can use: everything before it.
pub fn known(s: &State) -> Vec<Var> {
    match &s.builder.step.after {
        Some(after) => vars(s, after, true),
        None => vars(s, &s.builder.step.step.id, false),
    }
}

/// The press that lets the form open: a button or a form before it, or the link that starts the
/// workflow.
fn interactivity(s: &State) -> Option<String> {
    let ui = &s.builder.step;
    let flow = s.builder.flow.as_ref()?;
    let before = match &ui.after {
        Some(after) => flow.before(after, true),
        None => flow.before(&ui.step.id, false),
    };
    let presses = |step: &&&Step| step.function.name == FORM || step.buttons().any(button::goes_on);
    if let Some(step) = before.iter().rev().find(presses) {
        return Some(format!("{{{{steps.{}.interactivity}}}}", step.id));
    }
    let trigger = s.builder.trigger.as_ref()?;
    let id = &trigger.id;
    (trigger.kind == "shortcut").then(|| format!("{{{{inputs.{id}__interactivity}}}}"))
}

fn save(s: &mut State, _: &mut Tx) {
    s.builder.step.tried = true;
    let inputs = now(s);
    if !wrongs(&s.builder.step, &inputs).is_empty() {
        return;
    }
    let title = s.builder.step.step.function.title.clone();
    keep(s, inputs, title);
}

/// Sends the step that is open, or the form that belongs to it, with these settings.
pub fn keep(s: &mut State, mut inputs: Value, title: String) {
    let ui = &mut s.builder;
    if ui.fetch.pane.is_some() && ui.step.step.function.name != FORM {
        std::mem::swap(&mut ui.step, &mut ui.fetch.other);
        ui.fetch.pane = Some(fetch::Pane::Form);
    }
    if s.builder.step.step.function.name == FORM {
        let Some(press) = interactivity(s) else {
            s.builder.error = Some(NO_FORM.to_owned());
            return;
        };
        put(&mut inputs, "interactivity", press.into());
    }
    let mut step = s.builder.step.step.clone();
    step.inputs = inputs;
    let after = s.builder.step.after.clone();
    let new = after.is_some();
    save_step(s, &step, after.as_deref(), move |s, tx| {
        close(s, tx);
        if new {
            s.toast(format!("\"{title}\" step added"), tx);
        }
    });
}

// ---- drawing ----

/// Opens the list for one value of a setting.
fn choose_one(s: &mut State, path: &str, kind: &str, tx: &mut Tx) {
    let value = as_words(at(&s.builder.step.step.inputs, path));
    let want = pick::Want {
        kind: kind.to_owned(),
        vars: known(s),
        chosen: vec![value],
        many: false,
        ..pick::Want::default()
    };
    let to = path.to_owned();
    let then = move |s: &mut State, id: String, _: &mut Tx| set(s, &to, id.into());
    pick::open(s, field_key(path), want, Rc::new(then), tx);
}

fn field_key(path: &str) -> String {
    format!("step-{path}")
}

/// The button that puts a variable into a field with text.
pub fn insert_button(key: &str, run: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    ui::plain_button(format!("{key}-variable"), "Insert a variable")
        .size(28.0, 28.0)
        .hover_fill(theme::hover())
        .on_press(run)
        .child(Icon::Braces.el(20.0, theme::link()))
}

/// Offers what fits, and puts the choice as a pill into a text field.
pub fn insert_into(
    s: &mut State,
    key: &str,
    (kind, vars): (&str, Vec<Var>),
    of: impl Fn(&mut State) -> Option<&mut TextEdit> + 'static,
    tx: &mut Tx,
) {
    let want = pick::Want {
        kind: kind.to_owned(),
        vars,
        chosen: Vec::new(),
        many: false,
        ..pick::Want::default()
    };
    let focus = key.to_owned();
    let then = move |s: &mut State, id: String, tx: &mut Tx| {
        let token = Inline::Token {
            id,
            kind: String::new(),
        };
        let pill = draft::pill(s, &token);
        if let (Some((id, label)), Some(edit)) = (pill, of(s)) {
            edit.insert_pill(id, &label);
        }
        tx.focus(focus.clone(), false);
    };
    pick::open(s, key, want, Rc::new(then), tx);
}

/// A line of text that can hold variables.
pub fn line(
    s: &State,
    key: &str,
    label: &str,
    hint: &str,
    edit: &TextEdit,
    wrong: bool,
    of: impl for<'a> Fn(&'a mut State) -> Option<&'a mut TextEdit> + Clone + 'static,
) -> El {
    let input = composer::rich_input(s, edit)
        .single_line()
        .key(key.to_owned())
        .label(label.to_owned())
        .placeholder(hint, theme::faint())
        .w_full()
        .h(36.0)
        .px(12.0)
        .align_y(Align::Center)
        .radius(8.0)
        .border(
            1.0,
            if wrong {
                theme::danger()
            } else {
                theme::input_edge()
            },
        )
        .focus_ring(2.0, -1.0, theme::link())
        .focus_ring_always();
    crate::spelling::field(s, input, edit, of)
}

fn text_field(s: &State, path: &str, param: &Param, hint: &str, wrong: bool) -> El {
    let ui = &s.builder.step;
    let Some(edit) = ui.edits.get(path) else {
        return el();
    };
    let (key, of) = (field_key(path), path.to_owned());
    if ui.step.function.name == FORM {
        return question::counted(s, key, (&param.title, hint), edit, TITLE, wrong, move |s| {
            s.builder.step.edits.get_mut(&of)
        });
    }
    let field = line(s, &key, &param.title, hint, edit, wrong, move |s| {
        s.builder.step.edits.get_mut(&of)
    });
    let (own, kind) = (path.to_owned(), param.kind.clone());
    row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(el().grow(1.0).w(0.0).child(field))
        .child(insert_button(&key.clone(), move |s, tx| {
            let vars = known(s);
            let of = own.clone();
            insert_into(
                s,
                &key,
                (&kind, vars),
                move |s| s.builder.step.edits.get_mut(&of),
                tx,
            );
        }))
}

/// A field with a menu of given choices.
pub fn choices(
    key: String,
    now: &str,
    list: Vec<(String, String)>,
    wrong: bool,
    set: impl Fn(&mut State, String, &mut Tx) + Clone + 'static,
) -> El {
    choices_or(key, now, CHOOSE, list, wrong, set)
}

/// The same with other words in the empty field.
pub fn choices_or(
    key: String,
    now: &str,
    hint: &str,
    list: Vec<(String, String)>,
    wrong: bool,
    set: impl Fn(&mut State, String, &mut Tx) + Clone + 'static,
) -> El {
    let label = list.iter().find(|(value, _)| value == now);

    let (anchor, now) = (key.clone(), now.to_owned());
    let field = match label {
        Some((_, label)) => ui::select(&key, label),
        None => ui::select_empty(&key, hint),
    };
    let field = if wrong {
        field.border(1.0, theme::danger())
    } else {
        field
    };
    field.on_press(move |s: &mut State, tx: &mut Tx| {
        let rows = list.iter().map(|(value, label)| {
            let (set, to) = (set.clone(), value.clone());
            Item::plain(label.clone(), move |s, tx| set(s, to.clone(), tx))
                .checked(*value == now)
                .into()
        });
        let rows = rows.collect();
        menus::show(s, rows, [0.0; 2], tx);
        menus::beside(s, anchor.clone(), Side::Bottom, Align::Start);
        menus::width(s, 464.0);
    })
}

fn delay_field(s: &State, path: &str, param: &Param) -> El {
    let ui = &s.builder.step;
    let Some(edit) = ui.edits.get(path) else {
        return el();
    };
    let of = path.to_owned();
    let field = line(
        s,
        &field_key(path),
        &param.title,
        "",
        edit,
        false,
        move |s| s.builder.step.edits.get_mut(&of),
    );
    let units = UNITS
        .iter()
        .map(|(name, _)| ((*name).to_owned(), (*name).to_owned()));
    let unit = choices(
        "step-unit".into(),
        UNITS[ui.unit].0,
        units.collect(),
        false,
        |s, name, _| {
            let at = UNITS.iter().position(|(unit, _)| *unit == name);
            s.builder.step.unit = at.unwrap_or(0);
        },
    );
    row()
        .w_full()
        .gap(8.0)
        .child(el().w(192.0).child(field))
        .child(el().grow(1.0).w(0.0).child(unit))
}

/// The button that picks an emoji, or the emoji that the user picked.
fn emoji_field(s: &State, path: &str, name: &str) -> El {
    let to = path.to_owned();
    let key = field_key(path);
    let button = ui::small_button(key.clone(), "", Look::Plain)
        .label("Add Emoji")
        .gap(4.0)
        .radius(4.0);
    let button = if name.is_empty() {
        button
            .child(Icon::AddReaction.el(16.0, theme::text()))
            .child(
                text("Add Emoji")
                    .font(theme::LABEL_BOLD)
                    .color(theme::text()),
            )
    } else if flow::is_token(name) {
        button.child(super::token(&super::label(s, name)))
    } else {
        button.child(messages::body::emoji(s, name, 18.0))
    };
    let clear = path.to_owned();
    row()
        .gap(4.0)
        .center_y()
        .child(button.on_press(move |s: &mut State, tx: &mut Tx| {
            let to = to.clone();
            let then = Rc::new(move |s: &mut State, name: String, _: &mut Tx| {
                set(s, &to, name.into());
            });
            emoji_picker::open(
                s,
                emoji_picker::Target::Ask(emoji_picker::Then(then)),
                key.clone(),
                tx,
            );
        }))
        .children((!name.is_empty()).then(|| {
            ui::icon_button("step-emoji-clear", "Remove", Icon::Close)
                .on_press(move |s: &mut State| set(s, &clear, Value::Null))
        }))
}

/// The message box with the button for variables.
fn message_field(s: &State, wrong: bool) -> El {
    let mut foot = row().w_full().center_y();
    foot = if wrong {
        foot.child(missing(REQUIRED).grow(1.0))
    } else {
        foot.child(spacer())
    };
    let insert = row()
        .key("insert-variable")
        .role("button")
        .label("Insert a variable")
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .gap(4.0)
        .center_y()
        .on_press(|s: &mut State, tx: &mut Tx| {
            let want = pick::Want {
                kind: String::new(),
                vars: known(s),
                chosen: Vec::new(),
                many: false,
                ..pick::Want::default()
            };
            let then = |s: &mut State, id: String, tx: &mut Tx| {
                let kind = known(s).into_iter().find(|var| var.id == id);
                let kind = kind.map(|var| var.kind).unwrap_or_default();
                composer::insert_pill(s, &Inline::Token { id, kind }, tx);
            };
            pick::open(s, "insert-variable", want, Rc::new(then), tx);
        })
        .child(Icon::Braces.el(16.0, theme::link()))
        .child(
            text("Insert a variable")
                .font(theme::BODY_BOLD)
                .color(theme::link()),
        );
    col()
        .w_full()
        .gap(5.0)
        .child(composer::note_view(s))
        .child(foot.child(insert))
}

fn button_rows(s: &State) -> El {
    let step = &s.builder.step.step;
    let count = step.buttons().count();
    let rows = step.buttons().enumerate().map(|(at, one)| {
        let label = one["text"]["text"].as_str().unwrap_or_default();
        let detail = button::about(one);
        row()
            .key(format!("button-row-{at}"))
            .role("button")
            .label(format!("Edit {label} button"))
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .w_full()
            .h(48.0)
            .pl(12.0)
            .pr(6.0)
            .gap(12.0)
            .center_y()
            .radius(8.0)
            .border(1.0, theme::border())
            .hover_fill(theme::hover())
            .on_press(move |s: &mut State, tx: &mut Tx| button::open(s, Some(at), tx))
            .child(button::face(one))
            .child(
                text(detail)
                    .font(theme::LABEL)
                    .color(theme::muted())
                    .grow(1.0)
                    .shrink()
                    .truncate(),
            )
            .child(
                ui::icon_button(format!("button-more-{at}"), "More actions", Icon::Dots).on_press(
                    move |s: &mut State, tx: &mut Tx| {
                        list_menu(s, "interactive_blocks", at, format!("button-more-{at}"), tx);
                    },
                ),
            )
    });
    col()
        .w_full()
        .items_start()
        .gap(8.0)
        .child(
            col()
                .w_full()
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .child(heading("Interactive buttons", false))
                        .child(fetch::new_mark()),
                )
                .child(
                    text("Create dynamic workflows. Buttons let users continue the flow, branch to specific steps, or open links.")
                        .font(theme::BODY)
                        .color(theme::body())
                        .w_full()
                        .wrap(),
                ),
        )
        .children(rows)
        .children((count < button::MOST).then(|| {
            ui::small_button("add-button", "Add Interactive Button", Look::Plain)
                .radius(4.0)
                .on_press(|s: &mut State, tx: &mut Tx| button::open(s, None, tx))
        }))
}

/// The buttons or questions of the step, which are lists inside a setting.
pub fn items(step: &mut Step, name: &str) -> Vec<Value> {
    let value = step.input(name);
    let list = if name == "fields" {
        &value["elements"]
    } else {
        &value[0]["elements"]
    };
    list.as_array().cloned().unwrap_or_default()
}

pub fn set_items(s: &mut State, name: &str, items: Vec<Value>) {
    let value = if name == "fields" {
        let required: Vec<&Value> = items
            .iter()
            .filter(|one| one["is_required"] == true)
            .map(|one| &one["name"])
            .collect();
        json!({"elements": items, "required": required})
    } else if items.is_empty() {
        Value::Null
    } else {
        json!([{"type": "actions", "elements": items}])
    };
    set(s, name, value);
}

/// The menu of a button or a question: change it, move it or take it away.
fn list_menu(s: &mut State, name: &'static str, at: usize, anchor: String, tx: &mut Tx) {
    let count = items(&mut s.builder.step.step, name).len();
    let turn = move |change: fn(&mut Vec<Value>, usize)| {
        move |s: &mut State, _: &mut Tx| {
            let mut list = items(&mut s.builder.step.step, name);
            change(&mut list, at);
            set_items(s, name, list);
        }
    };
    let rows = vec![
        Item::plain("Edit", move |s, tx| {
            if name == "fields" {
                question::open(s, Some(at), tx);
            } else {
                button::open(s, Some(at), tx);
            }
        })
        .into(),
        Item::plain("Move up", turn(|list, at| list.swap(at - 1, at)))
            .off(at == 0)
            .into(),
        Item::plain("Move down", turn(|list, at| list.swap(at, at + 1)))
            .off(at + 1 >= count)
            .into(),
        menus::Row::Line,
        Item::plain(
            "Delete",
            turn(|list, at| {
                list.remove(at);
            }),
        )
        .danger()
        .into(),
    ];
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, anchor, Side::Bottom, Align::End);
    menus::width(s, 200.0);
}

/// A question that the user drags to another place, by its number.
#[derive(Clone)]
struct Moved(usize);

/// What the user can do with a question, over its row while the pointer is on it.
fn question_tools(at: usize) -> El {
    let anchor = format!("question-more-{at}");
    let more = anchor.clone();
    ui::surface(row())
        .key(format!("question-tools-{at}"))
        .pin(None, Some(-18.0), Some(2.0), None)
        .padding(3.0)
        .gap(2.0)
        .radius(10.0)
        .group_opacity(0.0, 1.0)
        .child(
            ui::icon_button(format!("question-edit-{at}"), "Edit", Icon::Edit)
                .on_press(move |s: &mut State, tx: &mut Tx| question::open(s, Some(at), tx)),
        )
        .child(
            ui::icon_button(format!("question-drop-{at}"), "Delete", Icon::Trash).on_press(
                move |s: &mut State| {
                    let mut list = items(&mut s.builder.step.step, "fields");
                    list.remove(at);
                    set_items(s, "fields", list);
                },
            ),
        )
        .child(ui::icon_button(more, "More actions", Icon::Dots).on_press(
            move |s: &mut State, tx: &mut Tx| {
                list_menu(s, "fields", at, anchor.clone(), tx);
            },
        ))
}

fn question_rows(s: &State) -> El {
    let fetches = s.builder.fetch.pane.is_some();
    let more = !fetches || !fetch::free(s, "").is_empty();
    let rows =
        s.builder
            .step
            .step
            .questions()
            .enumerate()
            .map(|(at, one)| {
                let title = one["title"].as_str().unwrap_or_default();
                // A question for another step says which of its settings it fills.
                let name = one["name"].as_str().unwrap_or_default();
                let (sign, kind) = match fetches.then(|| fetch::field(s, name)).flatten() {
                    Some(param) => (fetch::sign(s, 13.0), param.title),
                    None => (
                        question::icon(one).el(13.0, theme::muted()),
                        question::kind_name(one).to_owned(),
                    ),
                };
                row()
                    .key(format!("question-row-{at}"))
                    .role("button")
                    .label(format!("Edit {title}"))
                    .focusable(true)
                    .press_on_return()
                    .cursor(Cursor::Pointer)
                    .w_full()
                    .min_h(48.0)
                    .px(4.0)
                    .gap(8.0)
                    .center_y()
                    .radius(8.0)
                    .hover_group()
                    .hover_fill(theme::hover())
                    .on_press(move |s: &mut State, tx: &mut Tx| question::open(s, Some(at), tx))
                    .accepts_payload(|_: &State, payload| payload.downcast_ref::<Moved>().is_some())
                    .on_payload_hover(move |s: &mut State, hover, _: &mut Tx| {
                        let moved = hover.downcast_ref::<Moved>().filter(|_| hover.over());
                        let moved = moved.filter(|moved| moved.0 != at);
                        s.builder.drop = moved.map(|_| format!("question-{at}"));
                    })
                    .on_payload_drop_as(move |s: &mut State, moved: &Moved, _, _: &mut Tx| {
                        s.builder.drop = None;
                        let mut list = items(&mut s.builder.step.step, "fields");
                        let one = list.remove(moved.0);
                        list.insert(at, one);
                        set_items(s, "fields", list);
                    })
                    .child(
                        col()
                            .grow(1.0)
                            .shrink()
                            .child(
                                row()
                                    .gap(4.0)
                                    .child(crate::workflows::words(
                                        title,
                                        theme::BODY,
                                        theme::body(),
                                    ))
                                    .children((one["is_required"] != true).then(|| {
                                        text("(optional)").font(theme::BODY).color(theme::faint())
                                    })),
                            )
                            .child(row().gap(4.0).center_y().child(sign).child(
                                crate::workflows::words(&kind, theme::LABEL, theme::muted()),
                            )),
                    )
                    .child(question_tools(at))
                    .child(
                        el().key(format!("question-grip-{at}"))
                            .pin(Some(-20.0), Some(14.0), None, None)
                            .size(20.0, 20.0)
                            .center()
                            .label("Move the question")
                            .cursor(Cursor::Grab)
                            .drag_payload(Moved(at))
                            .drag_preview_label(title.to_owned())
                            .on_payload_drag_end(|s: &mut State, _, _: &mut Tx| {
                                s.builder.drop = None
                            })
                            .group_opacity(0.0, 1.0)
                            .child(Icon::Grip.el(16.0, theme::muted())),
                    )
                    .children((s.builder.drop == Some(format!("question-{at}"))).then(|| {
                        el().w_full()
                            .h(2.0)
                            .pin(Some(0.0), Some(-5.0), Some(0.0), None)
                            .fill(theme::link())
                    }))
            });
    let add = more.then(|| {
        ui::small_button("add-question", "", Look::Plain)
            .label("Add Question")
            .radius(4.0)
            .gap(4.0)
            .child(Icon::Plus.el(16.0, theme::text()))
            .child(
                text("Add Question")
                    .font(theme::LABEL_BOLD)
                    .color(theme::text()),
            )
            .on_press(|s: &mut State, tx: &mut Tx| question::open(s, None, tx))
    });
    col()
        .w_full()
        .items_start()
        .gap(8.0)
        .children(rows)
        .children(add)
}

/// The field for a day or a time, as its value and its type say.
pub fn day_field(
    s: &State,
    key: &str,
    (value, kind): (&str, &str),
    wrong: bool,
    set: impl Fn(&mut State, Value) + Clone + 'static,
    insert: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let shown = if kind == "date" {
        crate::blocks::read_day(value).map(times::day_name)
    } else {
        value.parse().ok().map(|secs| times::name(s, secs))
    };
    let field = match shown {
        Some(shown) => ui::picker(key, Icon::Calendar, &shown),
        None => pick::field(s, key, kind, value, "Choose a day…", wrong),
    };
    let (is_day, anchor) = (kind == "date", key.to_owned());
    let field = field.on_press(move |s: &mut State, tx: &mut Tx| {
        let set = set.clone();
        if is_day {
            let today = times::day_of(times::now());
            let then = move |s: &mut State, day: i64, _: &mut Tx| {
                let (year, month, day) = times::date(day);
                set(s, format!("{year}-{month:02}-{day:02}").into());
            };
            times::calendar(s, &anchor, today, Rc::new(then), tx);
        } else {
            let then = move |s: &mut State, at: i64, _: &mut Tx| set(s, at.into());
            times::ask(s, "Choose a time", "Done", Rc::new(then), tx);
        }
    });
    row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(el().grow(1.0).w(0.0).child(field))
        .child(insert_button(key, insert))
}

pub fn control(s: &State, path: &str, param: &Param, inputs: &Value, wrong: Option<&str>) -> El {
    let value = at(inputs, path);
    let bad = wrong.is_some();
    let title = &param.title;
    let optional = !param.required;
    let own = path.to_owned();
    let field = match &*param.kind {
        "boolean" => {
            let on = *value == true || value == "true";
            return check(&field_key(path), title, on, move |s, _| {
                set(s, &own, if on { Value::Null } else { true.into() });
            });
        }
        "blocks" => return button_rows(s),
        "form_input_object" => question_rows(s),
        "rich_text" | "expanded_rich_text" => {
            // The box says itself what is wrong, beside its button.
            return titled(title, optional, None, message_field(s, bad));
        }
        _ if !param.choices.is_empty() => choices(
            field_key(path),
            &as_words(value),
            param.choices.clone(),
            bad,
            move |s, value, _| set(s, &own, value.into()),
        ),
        "array" => {
            let values: Vec<String> = value
                .as_array()
                .into_iter()
                .flatten()
                .map(as_words)
                .collect();
            let kind = param.item.clone();
            let (key, all) = (field_key(path), values.clone());
            let change = move |s: &mut State, values: Vec<String>, _: &mut Tx| {
                set(s, &own, values.into());
            };
            let hint = match &*param.item {
                "user_id" => "Select users",
                "channel_id" => "Select channels",
                _ => CHOOSE,
            };
            let opened = change.clone();
            pick::many(s, (&key, hint), &param.item, &values, bad, change).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    let want = pick::Want {
                        kind: kind.clone(),
                        vars: known(s),
                        chosen: all.clone(),
                        ..pick::Want::default()
                    };
                    pick::open_many(s, &key, want, opened.clone(), tx);
                },
            )
        }
        "reaction" => emoji_field(s, path, &as_words(value)),
        kind @ ("date" | "timestamp") => {
            let (from, of) = (own.clone(), kind.to_owned());
            day_field(
                s,
                &field_key(path),
                (&as_words(value), kind),
                bad,
                move |s, value| set(s, &own, value),
                move |s, tx| choose_one(s, &from, &of, tx),
            )
        }
        kind if !is_text(param) => {
            let of = kind.to_owned();
            pick::field(s, &field_key(path), kind, &as_words(value), CHOOSE, bad)
                .on_press(move |s: &mut State, tx: &mut Tx| choose_one(s, &own, &of, tx))
        }
        _ if param.name == DELAY => delay_field(s, path, param),
        _ => {
            let hint = if s.builder.step.step.function.name == FORM {
                "Ex: Request Form"
            } else {
                ""
            };
            text_field(s, path, param, hint, bad)
        }
    };
    titled(title, optional, wrong, field)
}

fn advice_box(words: &str) -> El {
    note(
        text(words.to_owned())
            .font(theme::BODY)
            .color(theme::body())
            .wrap(),
    )
}

/// What to know before the user makes a step of this kind.
fn advice(name: &str) -> Option<&'static str> {
    Some(match name {
        "remove_reaction" => "You can remove reactions only added by this workflow.",
        "add_user_to_usergroup" => {
            "To add people to this user group, the person who publishes the workflow needs permission to edit user groups."
        }
        "remove_user_from_usergroup" => {
            "To remove people from this user group, the person who publishes the workflow needs permission to edit user groups."
        }
        "add_pin" => {
            "Choose a message from this workflow’s trigger, or from an earlier step that sends a message."
        }
        "update_message" => "This step can only update messages sent by this workflow.",
        _ => return None,
    })
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    if let Some(pane) = s.builder.fetch.pane {
        return fetch::view(s, pane);
    }
    let ui = &s.builder.step;
    let is_form = ui.step.function.name == FORM;
    let top = (is_form && ui.after.is_some()).then(|| fetch::tabs(s));
    if s.builder.fetch.tab {
        let (body, foot) = fetch::choose_view(s);
        return frame(
            s,
            Frame {
                title: &ui.step.function.title,
                about: None,
                top,
                back: ui.back.clone(),
                inner: false,
                body,
                foot,
            },
        );
    }
    let inputs = now(s);
    let wrongs = if ui.tried {
        wrongs(ui, &inputs)
    } else {
        Vec::new()
    };
    let params = params(ui);
    let mut body: Vec<El> = params
        .iter()
        .map(|(path, param)| {
            let wrong = wrongs.iter().find(|(wrong, _)| wrong == path);
            control(s, path, param, &inputs, wrong.map(|(_, words)| *words))
        })
        .collect();
    if ui.asked.is_some() && ui.fields.is_empty() {
        let words = match &ui.load {
            Load::Failed(error) => format!("The fields did not load ({error})"),
            _ => "Loading the fields…".to_owned(),
        };
        body.push(quiet(&words, theme::muted()));
    }
    if let Some(words) = advice(&ui.step.function.name) {
        body.insert(0, advice_box(words));
    }
    let mut foot = Vec::new();
    if is_form {
        let some = ui.step.questions().next().is_some();
        let link = ui::link("preview-form", "Preview form");
        foot.push(if some {
            link.on_press(|s: &mut State, tx: &mut Tx| show(s, Window::Preview, tx))
        } else {
            link.color(theme::muted()).disabled(true)
        });
        foot.push(spacer());
    }
    foot.push(cancel());
    foot.push(main_button(s, "Save", wrongs.is_empty(), save));
    frame(
        s,
        Frame {
            title: &ui.step.function.title,
            about: None,
            top,
            back: ui.back.clone(),
            inner: false,
            body,
            foot,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_can_be_inside_another() {
        let mut inputs = json!({});
        put(&mut inputs, "columns.Col1", "x".into());
        put(&mut inputs, "columns.Col2", "y".into());
        put(&mut inputs, "list_id", "F1".into());
        assert_eq!(at(&inputs, "columns.Col2"), "y");
        put(&mut inputs, "columns.Col1", "".into());
        assert_eq!(
            inputs,
            json!({"columns": {"value": {"Col2": "y"}}, "list_id": {"value": "F1"}})
        );
        put(&mut inputs, "columns.Col2", Value::Null);
        put(&mut inputs, "list_id", Value::Null);
        assert_eq!(inputs, json!({}));
    }

    #[test]
    fn a_delay_uses_the_largest_unit() {
        assert_eq!(delay(90), (90, "Minutes"));
        assert_eq!(delay(120), (2, "Hours"));
        assert_eq!(delay(2880), (2, "Days"));
        assert_eq!(delay(0), (0, "Minutes"));
    }
}
