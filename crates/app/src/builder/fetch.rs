//! A form that asks for the settings of another step. That step then runs with the answers.
//!
//! The window goes through up to three panes: where the step gets its fields (such as which list),
//! the form, and the settings that are not in the form. The form and the step share `form::Ui`:
//! one of them is open, and the other one waits here.

use std::rc::Rc;

use rune::{Align, Cursor, El, Side, Tx, col, row, spacer, text};
use serde_json::{Map, Value, json};

use super::flow::{self, FORM, Function, Param, Step};
use super::form::{self, at, put};
use super::{
    Frame, Window, cancel, frame, heading, main_button, page, pick, question, quiet, show, titled,
    token,
};
use crate::cards::Load;
use crate::icons::Icon;
use crate::state::State;
use crate::ui::{self, Look};
use crate::{menus, theme};

/// Where a form keeps the step that runs after it.
const NEXT: &str = "on_submit_function_config";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pane {
    /// The settings that say which fields there are.
    From,
    Form,
    /// The settings that the form does not ask for.
    Rest,
}

#[derive(Default)]
pub struct Ui {
    /// The user looks at the tab where they choose a step.
    pub tab: bool,
    chosen: Option<Rc<Function>>,
    pub pane: Option<Pane>,
    /// The form while the step is open, and the step while the form is open.
    pub other: form::Ui,
}

fn is_form(ui: &form::Ui) -> bool {
    ui.step.function.name == FORM
}

/// The step whose settings the form asks for.
fn inner(s: &State) -> &form::Ui {
    if is_form(&s.builder.step) {
        &s.builder.fetch.other
    } else {
        &s.builder.step
    }
}

/// The form and the step, whichever is open.
fn both(s: &mut State) -> (&mut form::Ui, &mut form::Ui) {
    let ui = &mut s.builder;
    if is_form(&ui.step) {
        (&mut ui.step, &mut ui.fetch.other)
    } else {
        (&mut ui.fetch.other, &mut ui.step)
    }
}

/// The app or the kind of step, as the windows call it.
pub fn service(s: &State) -> String {
    inner(s).step.function.category.clone()
}

/// The reference to an answer, for the step that belongs to the form.
fn answer(name: &str) -> String {
    format!("{{{{$this.form.fields.{name}}}}}")
}

/// The settings that say which other settings there are.
fn parents(function: &Function) -> Vec<&str> {
    let asks = function.inputs.iter().filter_map(|one| one.asks.as_ref());
    asks.flat_map(|(_, needs)| needs.iter().map(|(_, from)| from.as_str()))
        .collect()
}

/// The settings that a form can ask for, by their path.
fn fields(ui: &form::Ui) -> Vec<(String, Param)> {
    let parents = parents(&ui.step.function);
    let all = form::params(ui).into_iter();
    all.filter(|(path, param)| !parents.contains(&&**path) && question::asks(param).is_some())
        .collect()
}

/// The settings that the form does not ask for yet. `own` is the one of the open question.
pub fn free(s: &State, own: &str) -> Vec<Param> {
    let ui = &s.builder.step;
    let asked = |name: &str| ui.step.questions().any(|one| one["name"] == name);
    let all = fields(inner(s)).into_iter().map(|(_, param)| param);
    all.filter(|param| param.name == own || !asked(&param.name))
        .collect()
}

pub fn field(s: &State, name: &str) -> Option<Param> {
    let mut all = fields(inner(s)).into_iter();
    all.find(|(_, param)| param.name == name)
        .map(|(_, param)| param)
}

/// The picture of the step's app.
pub fn sign(s: &State, size: f32) -> El {
    page::sign(s, &inner(s).step.function, size, theme::muted())
}

// ---- opening ----

/// The user chose a step, so its window opens.
fn set_up(s: &mut State, tx: &mut Tx) {
    let Some(function) = s.builder.fetch.chosen.clone() else {
        return;
    };
    let ui = &mut s.builder;
    let mut form = std::mem::take(&mut ui.step);
    form.edits.clear();
    form.step.inputs = json!({"title": {"value": clip(&function.title)}});
    let step = Step {
        id: form.step.id.clone(),
        function: function.clone(),
        inputs: json!({}),
        ..Step::default()
    };
    ui.step = form::Ui::of(step, form.after.clone());
    ui.fetch.other = form;
    form::prepare(s);
    if parents(&function).is_empty() {
        all_questions(s);
        turn(s, Pane::Form, tx);
    } else {
        turn(s, Pane::From, tx);
    }
}

/// Slack takes short titles for a form.
fn clip(title: &str) -> String {
    title.chars().take(form::TITLE).collect()
}

/// At first the form asks for every setting.
fn all_questions(s: &mut State) {
    let all = fields(inner(s));
    let all: Vec<Value> = all
        .iter()
        .map(|(_, param)| {
            let words = (&*param.title, "");
            question::of_setting(param, words, param.required, &Value::Null)
        })
        .collect();
    let required: Vec<&Value> = all
        .iter()
        .filter(|one| one["is_required"] == true)
        .map(|one| &one["name"])
        .collect();
    let value = json!({"elements": all, "required": required});
    put(&mut both(s).0.step.inputs, "fields", value);
}

/// Opens a form that asks for the settings of another step.
pub fn edit(s: &mut State, step: &Step) {
    let next = step.input(NEXT);
    let id = next["function_id"].as_str().unwrap_or_default();
    let mut known = s.builder.functions.iter();
    let function = known.find(|one| one.id == id).cloned();
    let Some(function) = function.or_else(|| step.wraps.clone()) else {
        return;
    };
    let step = Step {
        id: step.id.clone(),
        function,
        inputs: next["inputs"].clone(),
        ..Step::default()
    };
    let form = std::mem::replace(&mut s.builder.step, form::Ui::of(step, None));
    form::prepare(s);
    s.builder.fetch.other = std::mem::replace(&mut s.builder.step, form);
    s.builder.fetch.pane = Some(Pane::Form);
}

// ---- the panes ----

fn turn(s: &mut State, pane: Pane, tx: &mut Tx) {
    if is_form(&s.builder.step) != (pane == Pane::Form) {
        let ui = &mut s.builder;
        std::mem::swap(&mut ui.step, &mut ui.fetch.other);
    }
    s.builder.fetch.pane = Some(pane);
    join(s);
    form::prepare(s);
    show(s, Window::Step, tx);
    if pane == Pane::Form {
        tx.focus_when_shown("step-title", false);
    }
}

/// Gives the answers of the form to the step, and takes back the ones that are gone.
fn join(s: &mut State) {
    let all = fields(inner(s));
    let (form, step) = both(s);
    for (path, param) in all {
        let asked = form.step.questions().any(|one| one["name"] == *param.name);
        let reference = answer(&param.name);
        if asked {
            step.edits.remove(&path);
            put(&mut step.step.inputs, &path, reference.into());
        } else if *at(&step.step.inputs, &path) == *reference {
            step.edits.remove(&path);
            put(&mut step.step.inputs, &path, Value::Null);
        }
    }
}

fn next(s: &mut State, tx: &mut Tx) {
    s.builder.step.tried = true;
    if !wrongs(s).is_empty() {
        return;
    }
    match s.builder.fetch.pane {
        Some(Pane::From) => {
            // Another list has other fields.
            let all = fields(inner(s));
            let known = |one: &Value| all.iter().any(|(_, param)| one["name"] == *param.name);
            let form = &s.builder.fetch.other.step;
            if form.questions().next().is_none() || !form.questions().all(known) {
                all_questions(s);
            }
            turn(s, Pane::Form, tx);
        }
        _ => turn(s, Pane::Rest, tx),
    }
}

fn before(s: &mut State, tx: &mut Tx) {
    let pane = match s.builder.fetch.pane {
        Some(Pane::Rest) => Pane::Form,
        _ => Pane::From,
    };
    turn(s, pane, tx);
}

/// What is wrong in the open pane.
fn wrongs(s: &State) -> Vec<(String, &'static str)> {
    let ui = &s.builder.step;
    let all = form::wrongs(ui, &form::now(s));
    let parents = parents(&ui.step.function);
    let here = |path: &str| s.builder.fetch.pane != Some(Pane::From) || parents.contains(&path);
    all.into_iter().filter(|(path, _)| here(path)).collect()
}

/// The form with the step that runs after it.
fn joined(s: &State) -> (Value, Value) {
    let (open, waits) = (form::now(s), form::of(s, &s.builder.fetch.other));
    if is_form(&s.builder.step) {
        (open, waits)
    } else {
        (waits, open)
    }
}

/// Both of them, to see whether the user changed something.
pub fn now(s: &State) -> Value {
    if s.builder.fetch.pane.is_none() {
        let chosen = s.builder.fetch.chosen.as_ref().map(|one| &one.id);
        return json!([form::now(s), chosen]);
    }
    let (form, step) = joined(s);
    json!([form, step])
}

fn save(s: &mut State, _: &mut Tx) {
    s.builder.step.tried = true;
    if !wrongs(s).is_empty() {
        return;
    }
    let (mut form, mut settings) = joined(s);
    let step = &inner(s).step;
    for (name, setting) in settings.as_object_mut().into_iter().flatten() {
        // Slack's client says for each one that the form can change it, and what a choice is called.
        let param = step.function.inputs.iter().find(|one| one.name == *name);
        let choices = param.map(|param| param.choices.iter()).into_iter();
        let names = choices
            .flatten()
            .map(|(id, title)| (id.clone(), title.as_str().into()));
        setting["label"] = names.collect::<Map<_, _>>().into();
        setting["locked"] = false.into();
        setting["hidden"] = false.into();
    }
    let config = json!({"id": step.id, "function_id": step.function.id, "inputs": settings});
    form[NEXT] = json!({ "value": config });
    let title = step.function.title.clone();
    form::keep(s, form, title);
}

// ---- drawing ----

/// The mark on something that Slack calls new.
pub fn new_mark() -> El {
    row()
        .h(18.0)
        .px(4.0)
        .center_y()
        .radius(3.0)
        .fill(theme::link_wash_hover())
        .child(text("New").font(theme::SMALL_BOLD).color(theme::text()))
}

/// The two ways to make a form, under the title of a new one.
pub fn tabs(s: &State) -> El {
    let tab = |key: &'static str, label: &str, fetches: bool| {
        let on = s.builder.fetch.tab == fetches;
        let ink = if on { theme::text() } else { theme::muted() };
        let mark = fetches.then(new_mark);
        row()
            .key(key)
            .role("tab")
            .label(label.to_owned())
            .a11y_selected(on)
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .h(40.0)
            .gap(4.0)
            .center_y()
            .border_sides(
                [0.0, 0.0, 2.0, 0.0],
                if on { theme::text() } else { theme::CLEAR },
            )
            .on_press(move |s: &mut State| {
                s.builder.fetch.tab = fetches;
                s.builder.error = None;
            })
            .child(text(label.to_owned()).font(theme::LABEL_BOLD).color(ink))
            .children(mark)
    };
    row()
        .role("tablist")
        .w_full()
        .px(28.0)
        .gap(28.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(tab("form-own", "Build your own", false))
        .child(tab("form-fetch", "Get fields from another step", true))
}

/// The tab where the user chooses the step.
pub fn choose_view(s: &State) -> (Vec<El>, Vec<El>) {
    let chosen = s.builder.fetch.chosen.as_ref();
    let about = col()
        .w_full()
        .padding(16.0)
        .radius(12.0)
        .fill(theme::link_wash())
        .child(crate::workflows::words(
            "You set the step, we’ll fetch the fields 🐶",
            theme::BODY_BOLD,
            theme::text(),
        ))
        .child(
            text("Choose a step to add with the form, and we’ll use its info to create fields.")
                .font(theme::BODY)
                .color(theme::text())
                .w_full()
                .wrap(),
        );
    let value = chosen.map_or("", |one| &*one.id);
    let select = pick::field(s, "fetch-step", "step", value, "Search for a step…", false).on_press(
        |s: &mut State, tx: &mut Tx| {
            let chosen = s.builder.fetch.chosen.as_ref();
            let want = pick::Want {
                kind: "step".into(),
                chosen: chosen.map(|one| one.id.clone()).into_iter().collect(),
                ..pick::Want::default()
            };
            let then = |s: &mut State, id: String, _: &mut Tx| {
                let mut known = s.builder.functions.iter();
                s.builder.fetch.chosen = known.find(|one| one.id == id).cloned();
            };
            pick::open(s, "fetch-step", want, Rc::new(then), tx);
        },
    );
    let select = titled("Step to use for form fields", false, None, select).child(quiet(
        "Try with Slack lists, or search for a step from an external app.",
        theme::muted(),
    ));
    let foot = vec![
        cancel(),
        spacer(),
        main_button(s, "Set Up", chosen.is_some(), set_up),
    ];
    (vec![about, select], foot)
}

/// Words that say what a pane is for.
fn intro(title: &str, about: &str) -> El {
    col()
        .w_full()
        .child(
            text(title.to_owned())
                .font(theme::PREFS_TITLE)
                .color(theme::body()),
        )
        .child(
            text(about.to_owned())
                .font(theme::BODY)
                .color(theme::body())
                .w_full()
                .wrap(),
        )
}

/// A setting that the form asks for.
fn included(param: &Param, title: &str) -> El {
    let label = row()
        .gap(8.0)
        .center_y()
        .child(heading(&param.title, !param.required))
        .child(
            row()
                .gap(4.0)
                .center_y()
                .child(Icon::Repeat.el(13.0, theme::muted()))
                .child(
                    text("Included in form")
                        .font(theme::LABEL)
                        .color(theme::muted()),
                ),
        );
    let field = row()
        .w_full()
        .h(36.0)
        .px(8.0)
        .center_y()
        .radius(8.0)
        .border(1.0, theme::input_edge())
        .child(token(&format!("Answer to: {title}")));
    col().w_full().gap(6.0).child(label).child(field)
}

pub fn view(s: &State, pane: Pane) -> El {
    let ui = &s.builder.step;
    let service = service(s);
    let inputs = form::now(s);
    let mut wrong = if ui.tried { wrongs(s) } else { Vec::new() };
    let mut control = |path: &str, param: &Param| {
        let at = wrong.iter().position(|(wrong, _)| wrong == path);
        let words = at.map(|at| wrong.remove(at).1);
        form::control(s, path, param, &inputs, words)
    };
    let all = form::params(ui);
    let function = &inner(s).step.function;
    let parents = parents(function);
    let mut body = Vec::new();
    let mut top = None;
    match pane {
        Pane::From => {
            let about = format!("Choose where we get info from {service} to create form fields.");
            body.push(intro(&format!("{service} connection"), &about));
            let mine = all.iter().filter(|(path, _)| parents.contains(&&**path));
            body.extend(mine.map(|(path, param)| control(path, param)));
        }
        Pane::Form => {
            let about = format!("Set up the fields people will use to update info in {service}.");
            body.push(intro("Form", &about));
            body.extend(all.iter().map(|(path, param)| control(path, param)));
        }
        Pane::Rest => {
            let form = &s.builder.fetch.other.step;
            let count = form.questions().count();
            let words = if count == 1 { "field" } else { "fields" };
            let line = row()
                .w_full()
                .px(28.0)
                .pb(12.0)
                .center_y()
                .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
                .child(
                    text("Form")
                        .font(theme::BODY_BOLD)
                        .color(theme::body())
                        .w(86.0),
                )
                .child(
                    text(format!("{count} {service} {words} included"))
                        .font(theme::BODY)
                        .color(theme::body())
                        .grow(1.0)
                        .shrink()
                        .truncate(),
                )
                .child(
                    ui::link("form-edit", "Edit")
                        .font(theme::LABEL)
                        .on_press(before),
                );
            top = Some(line);
            let about = format!(
                "Add any other fields you want updated in {service}. These fields won’t be in the form."
            );
            body.push(intro("Additional fields", &about));
            for (path, param) in all.iter().filter(|(path, _)| !parents.contains(&&**path)) {
                let asked = form.questions().find(|one| one["name"] == *param.name);
                body.push(match asked {
                    Some(asked) => included(param, asked["title"].as_str().unwrap_or_default()),
                    None => control(path, param),
                });
            }
        }
    }
    let loads = pane == Pane::From && ui.asked.is_some() && ui.fields.is_empty();
    if loads {
        let words = match &ui.load {
            Load::Failed(error) => format!("The fields did not load ({error})"),
            Load::Done => "This list has no fields for a form.".to_owned(),
            _ => "Loading the fields…".to_owned(),
        };
        body.push(quiet(&words, theme::muted()));
    }
    let ready = !loads && (!ui.tried || wrongs(s).is_empty());
    let mut foot = vec![cancel(), spacer()];
    if pane == Pane::Rest || (pane == Pane::Form && !parents.is_empty()) {
        foot.push(ui::button("fetch-back", "Back", Look::Plain).on_press(before));
    }
    foot.push(if pane == Pane::Rest {
        main_button(s, "Save", ready, save)
    } else {
        main_button(s, "Next", ready, next)
    });
    frame(
        s,
        Frame {
            title: &function.title,
            about: None,
            top,
            back: None,
            inner: false,
            body,
            foot,
        },
    )
}

// ---- a question ----

/// The setting that a question fills, before the words of the question.
pub fn field_view(s: &State) -> El {
    let ui = &s.builder.question;
    let name = ui.setting.as_ref().map_or("", |param| &*param.title);
    let field = row()
        .key("question-field")
        .role("combobox")
        .label(name.to_owned())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .h(36.0)
        .px(12.0)
        .gap(6.0)
        .center_y()
        .radius(8.0)
        .border(1.0, theme::input_edge())
        .on_press(|s: &mut State, tx: &mut Tx| {
            let own = s.builder.question.setting.as_ref();
            let own = own.map_or_else(String::new, |param| param.name.clone());
            let rows = free(s, &own).into_iter().map(|param| {
                let on = param.name == own;
                menus::Item::plain(param.title.clone(), move |s, _| {
                    question::set_setting(s, &param);
                })
                .checked(on)
                .into()
            });
            let rows = rows.collect();
            menus::show(s, rows, [0.0; 2], tx);
            menus::beside(s, "question-field", Side::Bottom, Align::Start);
            menus::width(s, 464.0);
        })
        .child(sign(s, 16.0))
        .child(crate::workflows::words(name, theme::BODY, theme::text()).grow(1.0))
        .child(Icon::Down.el(16.0, theme::text()));
    titled("Field type", false, None, field)
}

/// What the question holds before somebody answers it.
pub fn default_view(s: &State, param: &Param) -> El {
    let ui = &s.builder.question;
    let of = param.clone();
    let insert = move |s: &mut State, tx: &mut Tx| {
        let want = pick::Want {
            vars: form::known(s)
                .into_iter()
                .filter(|var| var.fits(&of.kind))
                .collect(),
            kind: "variable".into(),
            ..pick::Want::default()
        };
        let then = |s: &mut State, id: String, _: &mut Tx| s.builder.question.default = id;
        pick::open(s, "question-default", want, Rc::new(then), tx);
    };
    let value = &ui.default;
    let kind = param.kind.clone();
    let has_token = flow::is_token(value);
    let field = if !param.choices.is_empty() && !has_token {
        form::choices_or(
            "question-default".into(),
            value,
            "Please select an option",
            param.choices.clone(),
            false,
            |s, value, _| s.builder.question.default = value,
        )
    } else if has_token || matches!(&*kind, "user_id" | "channel_id") {
        let to = kind.clone();
        pick::field(
            s,
            "question-default",
            &kind,
            value,
            "Choose an option…",
            false,
        )
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let want = pick::Want {
                vars: form::known(s),
                chosen: vec![s.builder.question.default.clone()],
                kind: to.clone(),
                ..pick::Want::default()
            };
            let then = |s: &mut State, id: String, _: &mut Tx| s.builder.question.default = id;
            pick::open(s, "question-default", want, Rc::new(then), tx);
        })
    } else {
        form::line(
            s,
            "question-default",
            "Default value",
            "",
            &ui.default_words,
            false,
            |s| Some(&mut s.builder.question.default_words),
        )
    };
    col()
        .w_full()
        .gap(6.0)
        .child(heading("Default value", true))
        .child(
            text("The question input will be prefilled with this for users.")
                .font(theme::BODY)
                .color(theme::muted())
                .w_full()
                .wrap(),
        )
        .child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(rune::el().grow(1.0).w(0.0).child(field))
                .child(form::insert_button("question-default", insert)),
        )
}

/// Marks that the question type follows the setting.
pub fn kind_hint() -> El {
    quiet(
        "Question type is set to match the Field type, so people can submit info in the right format.",
        theme::muted(),
    )
}
