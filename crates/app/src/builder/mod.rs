//! The workflow builder: makes a workflow, changes its steps and gives it to other people.
//!
//! [`flow`] knows what a workflow is. The page is in [`page`], and each window has its own file.

mod branch;
mod button;
mod fetch;
mod flow;
mod form;
mod icon;
mod library;
mod page;
mod pick;
mod publish;
mod question;
mod repeat;
pub mod runs;
mod schedule;
mod start;
#[cfg(test)]
mod tests;
pub mod transfer;

use std::hash::{BuildHasher, Hasher, RandomState};
use std::rc::Rc;

use rune::{Color, El, ScrollSpec, Tx, col, el, row, text};
use rustc_hash::FxHashMap;
use serde_json::{Value, json};

use crate::cards::Load;
use crate::icons::Icon;
use crate::overlay::{self, Overlay, Run};
use crate::state::{Page, State};
use crate::ui::{self, Look};
use crate::{composer, messages, theme};
use flow::{Flow, Function, Step, Trigger, Var};

pub use page::{sidebar, view};
pub use runs::view as runs_view;

/// How many workflows the sidebar keeps.
const RECENT: usize = 5;

/// A window of the builder. Each one takes the place of the one before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Window {
    /// Chooses an event or a step.
    Library,
    /// The settings of a step.
    Step,
    Question,
    /// The form as people see it.
    Preview,
    Button,
    Branch,
    /// What a loop goes over.
    Repeat,
    /// The items of a collection.
    Gather,
    /// The settings of how the workflow starts.
    Start,
    /// The list of a field, over its window.
    Pick,
    Finish,
    Published,
    Permissions,
    Details,
    /// Names a copy of the workflow.
    Copy,
    /// Which runs the activity log shows.
    Filter,
    /// The picture of the workflow, from a file.
    Icon,
    /// Where a workflow from a file starts.
    Channels,
    /// A workflow from a file is here.
    Imported,
}

#[derive(Default)]
pub struct Ui {
    /// The workflow that is loaded or on its way.
    id: String,
    load: Load,
    flow: Option<Rc<Flow>>,
    trigger: Option<Rc<Trigger>>,
    /// What a step can do, and how a workflow can start.
    functions: Vec<Rc<Function>>,
    starts: Vec<Value>,
    /// The lists and canvases of the workspace by ID: which of the two it is, and its title.
    names: FxHashMap<String, (&'static str, String)>,
    /// The workflows that Slack found for the list of a button.
    workflows: Vec<button::Workflow>,
    library: library::Ui,
    step: form::Ui,
    question: question::Ui,
    button: button::Ui,
    fetch: fetch::Ui,
    /// The field with a limit that the user writes in. Only this one says how much is left.
    counted: Option<String>,
    branch: branch::Ui,
    repeat: repeat::Ui,
    start: start::Ui,
    pick: Option<pick::Pick>,
    finish: publish::Ui,
    icon: icon::Ui,
    transfer: transfer::Ui,
    runs: runs::Ui,
    /// The card that the pointer is on, and the place where a dragged step would go.
    over: Option<String>,
    drop: Option<String>,
    /// The last workflows that the user changed, with their names.
    recent: Vec<(String, String)>,
    busy: bool,
    /// What went wrong with the open window.
    error: Option<String>,
    /// What the open window held at first, to know whether the user changed something.
    first: Value,
    /// What to do once the user agrees to lose the changes.
    leaving: Option<Run>,
}

/// A new ID in the form that Slack's client makes.
fn fresh_id() -> String {
    let part = || RandomState::new().build_hasher().finish();
    let (a, b) = (part(), part());
    format!(
        "{:08x}-{:04x}-4{:03x}-{:04x}-{:012x}",
        a >> 32,
        (a >> 16) & 0xffff,
        a & 0xfff,
        0x8000 | ((b >> 48) & 0x3fff),
        b & 0xffff_ffff_ffff
    )
}

// ---- loading ----

/// Opens the builder with a workflow.
pub fn open(s: &mut State, id: &str, tx: &mut Tx) {
    s.tab = crate::state::Tab::Tools;
    s.go(Page::Workflow(id.to_owned()), tx);
}

/// Makes an empty workflow and opens it.
pub fn create(s: &mut State, _: &mut Tx) {
    if s.builder.busy {
        return;
    }
    s.builder.busy = true;
    s.overlay = None;
    let team = s.store().team.workspace().to_string();
    let params = vec![
        ("title", "Untitled Workflow".to_owned()),
        ("description", "A brand new workflow".to_owned()),
        ("team_id", team),
    ];
    s.ask("functions.workflows.create", params, |s, result, tx| {
        s.builder.busy = false;
        let made = result.map(|found| found["workflow"]["id"].as_str().map(str::to_owned));
        match made {
            Ok(Some(id)) => open(s, &id, tx),
            Ok(None) => s.toast("Slack did not make the workflow".into(), tx),
            Err(error) => s.toast(format!("Slack did not make the workflow: {error}"), tx),
        }
    });
}

/// Loads the workflow of the page.
pub fn tick(s: &mut State) {
    let (Page::Workflow(id) | Page::Runs(id)) = &s.page else {
        return;
    };
    if s.builder.id != *id {
        let id = id.clone();
        load(s, id);
    }
    runs::tick(s);
}

fn load(s: &mut State, id: String) {
    let ui = std::mem::take(&mut s.builder);
    s.builder = Ui {
        id: id.clone(),
        load: Load::Now,
        functions: ui.functions,
        starts: ui.starts,
        names: ui.names,
        recent: ui.recent,
        ..Ui::default()
    };
    if s.builder.starts.is_empty() {
        load_parts(s);
    }
    let params = vec![("workflow_id", id.clone())];
    s.ask(
        "functions.workflows.getLatest",
        params,
        move |s, result, _| {
            if s.builder.id != id {
                return;
            }
            match result {
                Ok(found) => {
                    if take(s, &found) {
                        load_trigger(s);
                    } else {
                        s.builder.load = Load::Failed("Slack sent no workflow".into());
                    }
                }
                Err(error) => s.builder.load = Load::Failed(error),
            }
        },
    );
}

/// How the workflow starts. The page waits for it, because the steps use what it knows.
fn load_trigger(s: &mut State) {
    let Some(flow) = s.builder.flow.clone() else {
        return;
    };
    let params = vec![("app_ids", flow.app.clone())];
    s.ask("workflows.triggers.list", params, move |s, result, _| {
        if s.builder.id != flow.id {
            return;
        }
        match result {
            Ok(found) => {
                let list = found["triggers"].as_array().into_iter().flatten();
                s.builder.trigger = list.filter_map(Trigger::read).next().map(Rc::new);
                s.builder.load = Load::Done;
            }
            Err(error) => s.builder.load = Load::Failed(error),
        }
    });
}

/// Everything that a workflow can be made of.
fn load_parts(s: &mut State) {
    s.ask(
        "workflows.triggers.types.list",
        Vec::new(),
        |s, result, _| {
            let Ok(found) = result else { return };
            let list = found["trigger_types"].as_array().into_iter().flatten();
            let list = list.filter(|one| one["is_available_to_user"] != false);
            s.builder.starts = list
                .map(|one| match one["trigger_type"].is_object() {
                    true => one["trigger_type"].clone(),
                    false => one.clone(),
                })
                .collect();
        },
    );
    for kind in ["builtins", "utilities", "installed_apps"] {
        let params = vec![("function_type", kind.to_owned())];
        s.ask("functions.list", params, |s, result, _| {
            let Ok(found) = result else { return };
            let list = found["functions"].as_array().into_iter().flatten();
            for one in list.filter_map(Function::read) {
                let known = &mut s.builder.functions;
                if known.iter().all(|known| known.id != one.id) {
                    known.push(Rc::new(one));
                }
            }
        });
    }
}

/// The names of lists or canvases, for the fields that hold one.
fn load_files(s: &mut State, kind: &'static str) {
    let params = vec![("types", kind.to_owned()), ("count", "200".to_owned())];
    s.ask("files.list", params, move |s, result, _| {
        let Ok(found) = result else { return };
        for file in found["files"].as_array().into_iter().flatten() {
            let Some(id) = file["id"].as_str() else {
                continue;
            };
            let title = [&file["title"], &file["name"]];
            let mut title = title.into_iter().filter_map(Value::as_str);
            let title = title.find(|title| !title.is_empty()).unwrap_or("Untitled");
            let known = (kind, title.to_owned());
            s.builder.names.insert(id.to_owned(), known);
        }
    });
}

/// Keeps the workflow of an answer. Returns whether there was one.
fn take(s: &mut State, answer: &Value) -> bool {
    let sent = &answer["decorated_workflow"];
    let sent = if sent.is_object() {
        sent
    } else {
        &answer["workflow"]
    };
    let Some(flow) = Flow::read(sent) else {
        return false;
    };
    let recent = &mut s.builder.recent;
    let known = recent.iter_mut().find(|(id, _)| *id == flow.id);
    match known {
        Some((_, name)) => name.clone_from(&flow.title),
        None => {
            recent.insert(0, (flow.id.clone(), flow.title.clone()));
            recent.truncate(RECENT);
        }
    }
    s.builder.flow = Some(Rc::new(flow));
    true
}

// ---- changing ----

type Then = Box<dyn FnOnce(&mut State, &mut Tx)>;

/// Changes the open workflow in Slack. `then` runs after it, and `wrong` says what failed.
fn change(
    s: &mut State,
    method: &str,
    mut params: Vec<(&str, String)>,
    wrong: &'static str,
    then: impl FnOnce(&mut State, &mut Tx) + 'static,
) {
    let id = s.builder.id.clone();
    params.push(("workflow_id", id.clone()));
    s.builder.busy = true;
    s.builder.error = None;
    let then: Then = Box::new(then);
    s.ask(method, params, move |s, result, tx| {
        if s.builder.id != id {
            return;
        }
        s.builder.busy = false;
        match result {
            Ok(answer) => {
                take(s, &answer);
                then(s, tx);
            }
            Err(error) => failed(s, wrong, &error, tx),
        }
    });
}

/// Says what went wrong, in the open window where there is one.
fn failed(s: &mut State, wrong: &str, error: &str, tx: &mut Tx) {
    s.builder.busy = false;
    let words = format!("{wrong} ({error})");
    if matches!(s.overlay, Some(Overlay::Builder(_))) {
        s.builder.error = Some(words);
    } else {
        s.toast(words, tx);
    }
}

/// What a workflow with these steps takes from its trigger, in the form of the trigger and in the
/// form of the workflow.
fn taken(s: &State, more: &Value) -> (Value, Value) {
    let (Some(flow), Some(trigger)) = (&s.builder.flow, &s.builder.trigger) else {
        return (json!({}), json!({}));
    };
    let steps: Value = flow.steps.iter().map(|step| step.write(false)).collect();
    let used = format!("{steps}{more}");
    let keep = |mut all: Value| {
        if let Some(all) = all.as_object_mut() {
            all.retain(|name, _| used.contains(&format!("{{{{inputs.{name}}}}}")));
        }
        all
    };
    let (inputs, params) = trigger.hands_over();
    (keep(inputs), keep(params))
}

/// Adds a step or changes one.
fn save_step(
    s: &mut State,
    step: &Step,
    after: Option<&str>,
    then: impl FnOnce(&mut State, &mut Tx) + 'static,
) {
    let json = step.write(false);
    let (_, takes) = taken(s, &json);
    let mut params = vec![
        ("step", json.to_string()),
        ("input_parameters", takes.to_string()),
    ];
    let method = match after {
        Some(after) => {
            if !after.is_empty() {
                params.push(("after_step_id", after.to_owned()));
            }
            "functions.workflows.steps.add"
        }
        None => "functions.workflows.steps.update",
    };
    let wrong = "There was a problem updating this step. Give it another try.";
    change(s, method, params, wrong, then);
}

fn copy_step(s: &mut State, id: &str) {
    let step = s
        .builder
        .flow
        .as_ref()
        .and_then(|flow| flow.step(id))
        .cloned();
    let Some(step) = step else { return };
    let copy = step.write(true);
    let (_, takes) = taken(s, &copy);
    let params = vec![
        ("step", copy.to_string()),
        ("input_parameters", takes.to_string()),
        ("after_step_id", id.to_owned()),
    ];
    let wrong = "There was an error duplicating this step.";
    change(
        s,
        "functions.workflows.steps.add",
        params,
        wrong,
        |s, tx| {
            s.toast("Step duplicated".into(), tx);
        },
    );
}

fn move_step(s: &mut State, id: &str, after: &str) {
    if id == after {
        return;
    }
    let params = vec![
        ("step_id", id.to_owned()),
        ("after_step_id", after.to_owned()),
    ];
    let wrong = "There was a problem updating this step. Give it another try.";
    change(
        s,
        "functions.workflows.steps.move",
        params,
        wrong,
        |s, tx| {
            s.toast("Step order updated".into(), tx);
        },
    );
}

fn delete_step(s: &mut State, id: &str) {
    let id = id.to_owned();
    let run = Rc::new(move |s: &mut State, _: &mut Tx| {
        let params = vec![("step_id", id.clone())];
        let wrong = "There was an error deleting your step.";
        change(
            s,
            "functions.workflows.steps.delete",
            params,
            wrong,
            |_, _| {},
        );
    });
    let confirm = overlay::Confirm {
        title: "Delete this step?".into(),
        text: "Changes you’ve made to this step will be lost, and other steps might stop working if they’re using information from the step you delete.".into(),
        ok: "Delete It".into(),
        danger: true,
        run,
    };
    overlay::push(s, Overlay::Ask(confirm, "Keep It".into()));
}

// ---- names ----

/// What people read in place of a reference.
pub fn label(s: &State, id: &str) -> String {
    match &s.builder.flow {
        Some(flow) => flow.label(s.builder.trigger.as_deref(), id),
        None => "Variable".to_owned(),
    }
}

/// What the open step can use.
fn vars(s: &State, step: &str, itself: bool) -> Vec<Var> {
    let flow = s.builder.flow.as_ref();
    let vars = flow.map(|flow| flow.vars(s.builder.trigger.as_deref(), step, itself));
    vars.unwrap_or_default()
}

// ---- windows ----

/// Shows a window in place of the last one of the builder.
fn show(s: &mut State, window: Window, tx: &mut Tx) {
    tx.instant();
    s.builder.error = None;
    s.builder.leaving = None;
    if matches!(s.overlay, Some(Overlay::Builder(_))) {
        s.overlay = Some(Overlay::Builder(window));
    } else {
        overlay::push(s, Overlay::Builder(window));
    }
}

fn close(s: &mut State, tx: &mut Tx) {
    s.builder.leaving = None;
    s.builder.error = None;
    composer::take_note(s);
    overlay::close(s, tx);
}

/// Goes away from the open window, after a question where the user would lose changes.
fn leave(s: &mut State, then: Run, tx: &mut Tx) {
    let changed = match s.overlay {
        Some(Overlay::Builder(Window::Step)) => fetch::now(s) != s.builder.first,
        Some(Overlay::Builder(Window::Question)) => question::now(s) != s.builder.question.first,
        Some(Overlay::Builder(Window::Button)) => button::now(s) != s.builder.button.first,
        Some(Overlay::Builder(Window::Branch)) => branch::now(s) != s.builder.first,
        Some(Overlay::Builder(Window::Repeat | Window::Gather)) => {
            repeat::now(s) != s.builder.first
        }
        Some(Overlay::Builder(Window::Start)) => start::now(s) != s.builder.first,
        _ => false,
    };
    if changed && s.builder.leaving.is_none() {
        s.builder.leaving = Some(then);
        tx.focus_when_shown("keep-editing", false);
        return;
    }
    s.builder.leaving = None;
    then(s, tx);
}

fn shut(s: &mut State, tx: &mut Tx) {
    leave(s, Rc::new(close), tx);
}

pub fn window(s: &State, window: Window, cx: &mut rune::Cx<State>) -> El {
    match window {
        Window::Library => library::view(s),
        Window::Step => form::view(s, cx),
        Window::Question => question::view(s),
        Window::Preview => question::preview(s),
        Window::Button => button::view(s),
        Window::Branch => branch::view(s),
        Window::Repeat => repeat::view(s),
        Window::Gather => repeat::gather_view(s),
        Window::Start => start::view(s),
        Window::Pick => pick::view(s),
        Window::Finish => publish::finish_view(s),
        Window::Published => publish::done_view(s),
        Window::Permissions => publish::permissions_view(s),
        Window::Details => publish::details_view(s),
        Window::Copy => publish::copy_view(s),
        Window::Filter => runs::filter_view(s),
        Window::Icon => icon::view(s),
        Window::Channels => transfer::channels_view(s),
        Window::Imported => transfer::done_view(s),
    }
}

/// What a window of the builder shows.
struct Frame<'a> {
    title: &'a str,
    /// Small words under the title.
    about: Option<&'a str>,
    /// A part under the title that is as wide as the window and does not scroll.
    top: Option<El>,
    /// What the arrow before the title does.
    back: Option<Run>,
    /// Whether it is a part of the window before it, so that it only goes back.
    inner: bool,
    body: Vec<El>,
    foot: Vec<El>,
}

/// The frame of the builder's windows. It stands at the top of the page, not in its middle.
fn frame(s: &State, frame: Frame) -> El {
    let away: Run = match &frame.back {
        Some(back) if frame.inner => back.clone(),
        _ => Rc::new(close),
    };
    let shut = move |s: &mut State, tx: &mut Tx| leave(s, away.clone(), tx);
    let cross = (!frame.inner)
        .then(|| ui::icon_button("dialog-close", "Close", Icon::Close).on_press(shut.clone()));
    let back = frame.back.map(|back| {
        ui::icon_button("builder-back", "Back", Icon::Left).on_press(
            move |s: &mut State, tx: &mut Tx| {
                let back = back.clone();
                leave(s, back, tx);
            },
        )
    });
    let head = row()
        .w_full()
        .pl(if back.is_some() { 24.0 } else { 28.0 })
        .pr(20.0)
        .pt(17.0)
        .pb(12.0)
        .gap(26.0)
        .center_y()
        .children(back)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(
                    text(frame.title.to_owned())
                        .role("heading")
                        .font(theme::HEADING)
                        .color(theme::body())
                        .w_full()
                        .wrap(),
                )
                .children(frame.about.map(|about| quiet(about, theme::text()))),
        )
        .children(cross);
    let error = s
        .builder
        .error
        .as_deref()
        .map(|error| ui::alert(error).mt(4.0));
    let leaving = s.builder.leaving.is_some();
    let gap = if frame.top.is_some() { 20.0 } else { 3.0 };
    let body = col()
        .key("builder-body")
        .w_full()
        .shrink()
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            col()
                .w_full()
                .px(28.0)
                .pt(gap)
                .pb(24.0)
                .gap(20.0)
                .children(frame.body)
                .children(error),
        );
    let foot = if leaving {
        discard()
    } else {
        row()
            .w_full()
            .px(28.0)
            .py(20.0)
            .gap(12.0)
            .center_y()
            .justify_end()
            .children(frame.foot)
    };
    let window = ui::surface(col())
        .key("builder-window")
        .role("dialog")
        .label(frame.title.to_owned())
        .modal_tx(true, shut)
        .w(520.0)
        .shrink()
        .min_h(0.0)
        .radius(12.0)
        .fill(theme::bg())
        .shadow(18.0, 48.0, Color::BLACK.alpha(0.35))
        .child(if leaving {
            head.opacity(0.4).inert()
        } else {
            head
        })
        .children(frame.top.map(|top| {
            if leaving {
                top.opacity(0.4).inert()
            } else {
                top
            }
        }))
        .child(if leaving {
            body.opacity(0.4).inert()
        } else {
            body
        })
        .child(foot);
    shade(window)
}

/// The dark layer under a window that stands at the top. The window takes at most 80 % of the
/// height.
fn shade(window: El) -> El {
    let edge = || el().h_frac(0.1);
    col()
        .key("builder-backdrop")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .items_center()
        .fill(theme::scrim())
        .child(edge())
        .child(window)
        .child(edge())
}

/// Takes the place of the foot, before the user loses something.
fn discard() -> El {
    col()
        .w_full()
        .px(24.0)
        .py(20.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
        .child(
            text("Discard changes?")
                .font(theme::TITLE)
                .color(theme::body()),
        )
        .child(
            text("Your work will not be saved.")
                .font(theme::BODY)
                .color(theme::body()),
        )
        .child(
            row()
                .w_full()
                .mt(20.0)
                .gap(12.0)
                .justify_end()
                .child(
                    ui::button("keep-editing", "Keep Editing", Look::Plain)
                        .on_press(|s: &mut State| s.builder.leaving = None),
                )
                .child(
                    ui::button("discard", "Close & Discard", Look::Danger).on_press(
                        |s: &mut State, tx: &mut Tx| {
                            if let Some(then) = s.builder.leaving.take() {
                                then(s, tx);
                            }
                        },
                    ),
                ),
        )
}

fn cancel() -> El {
    ui::button("builder-cancel", "Cancel", Look::Plain).on_press(shut)
}

/// The green button of a window. It is grey while Slack answers or something is missing.
fn main_button(s: &State, label: &str, ready: bool, run: fn(&mut State, &mut Tx)) -> El {
    let button = ui::button("builder-ok", label, Look::Primary);
    if ready && !s.builder.busy {
        button.default_button().on_press(run)
    } else {
        ui::off_button("builder-ok", label)
    }
}

// ---- parts ----

/// Empties a field without taking the keyboard from it.
fn clear(edit: &mut rune::TextEdit) {
    edit.set_selection(0, edit.text.len());
    edit.insert("");
}

fn quiet(words: &str, color: Color) -> El {
    text(words.to_owned())
        .font(theme::LABEL)
        .color(color)
        .w_full()
        .wrap()
}

fn heading(label: &str, optional: bool) -> El {
    row()
        .gap(4.0)
        .child(
            text(label.to_owned())
                .font(theme::BODY_BOLD)
                .color(theme::body())
                .shrink()
                .wrap(),
        )
        .children(optional.then(|| text("(optional)").font(theme::BODY).color(theme::faint())))
}

/// A field with its label, and what is wrong with it.
fn titled(label: &str, optional: bool, wrong: Option<&str>, field: El) -> El {
    col()
        .w_full()
        .gap(6.0)
        .child(heading(label, optional))
        .child(field)
        .children(wrong.map(missing))
}

fn missing(wrong: &str) -> El {
    row()
        .role("alert")
        .gap(4.0)
        .center_y()
        .child(Icon::Warning.el(13.0, theme::danger()))
        .child(quiet(wrong, theme::danger()))
}

const REQUIRED: &str = "This field is required.";

/// A blue box with something to know.
fn note(content: El) -> El {
    row()
        .w_full()
        .padding(16.0)
        .gap(12.0)
        .items_start()
        .radius(8.0)
        .fill(theme::link_wash())
        .child(Icon::Info.el(20.0, theme::link()))
        .child(content.grow(1.0).shrink())
}

/// A sentence with bold words between asterisks.
fn said(s: &State, words: &str) -> El {
    let content = taut_slack::body::mrkdwn(words);
    let lines = messages::body::draw(s, &content, messages::body::Paint::default());
    col().children(lines)
}

/// A checkbox with its label.
fn check(key: &str, label: &str, on: bool, turn: impl Fn(&mut State, &mut Tx) + 'static) -> El {
    crate::settings::option(key.to_owned(), label, "", on, false).on_press(turn)
}

/// A reference in a frame.
fn token(label: &str) -> El {
    plate(label, Some(Icon::Braces))
}

/// A word in the same frame.
fn plate(label: &str, icon: Option<Icon>) -> El {
    row()
        .h(24.0)
        .px(4.0)
        .gap(4.0)
        .center_y()
        .radius(4.0)
        .shrink()
        .fill(theme::link_wash())
        .border(1.0, theme::alpha(theme::link(), 0.35))
        .children(icon.map(|icon| icon.el(14.0, theme::body())))
        .child(
            text(label.to_owned())
                .font(theme::BODY_BOLD)
                .color(theme::body())
                .shrink()
                .truncate(),
        )
}

fn spacer_line() -> El {
    el().w_full().h(1.0).fill(theme::border())
}
