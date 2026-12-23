//! Gives a workflow to people: its name, who can use it, and the windows around that.

use std::rc::Rc;

use rune::{El, TextEdit, Tx, col, el, row, spacer, text};
use serde_json::Value;

use super::flow::{Flow, Trigger};
use super::{
    Frame, REQUIRED, Window, cancel, change, close, failed, frame, icon, main_button, open,
    page::mark, pick, question, quiet, show, start, taken, titled,
};
use crate::icons::Icon;
use crate::overlay::{self, Confirm};
use crate::state::{Page, State};
use crate::ui::{self, Look};
use crate::workflows::words;
use crate::{channel_tabs, composer, theme, workflows};

/// The longest name that Slack takes.
const LONGEST: usize = 80;

/// Who can find and use a workflow.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Access {
    #[default]
    Everyone,
    /// Its managers, and the ones that the user names.
    Some,
    Managers,
}

const ACCESS: [(Access, &str); 3] = [
    (Access::Everyone, "everyone"),
    (Access::Some, "named_entities"),
    (Access::Managers, "app_collaborators"),
];

/// What the windows change, apart from the words.
#[derive(Clone, Debug, Default, PartialEq)]
struct Rights {
    access: Access,
    /// People and channels.
    named: Vec<String>,
    /// Whether only managers can copy it.
    private: bool,
    managers: Vec<String>,
}

#[derive(Default)]
pub struct Ui {
    name: TextEdit,
    about: TextEdit,
    rights: Rights,
    /// What Slack has now.
    known: Rights,
    /// Whether Slack said who can use it and copy it.
    pub loaded: [bool; 2],
    /// Whether all the permissions show.
    more: bool,
    /// The channel that gets the workflow.
    channel: String,
    tried: bool,
}

/// A call to Slack, made only once the one before it worked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Job {
    Words,
    Trigger,
    Access,
    Copy,
    AddManagers,
    DropManagers,
    Publish,
}

type Call = (&'static str, Vec<(&'static str, String)>);

fn call(s: &State, job: Job) -> Option<Call> {
    let ui = &s.builder.finish;
    let flow = s.builder.flow.as_ref()?;
    let trigger = s.builder.trigger.as_deref();
    let id = ("workflow_id", flow.id.clone());
    let missing = |all: &[String], from: &[String]| {
        let all = all.iter().filter(|one| !from.contains(one));
        let all: Vec<&str> = all.map(String::as_str).collect();
        (!all.is_empty()).then(|| ("collaborator_ids", all.join(",")))
    };
    let (now, was) = (&ui.rights, &ui.known);
    Some(match job {
        Job::Words => {
            let (title, about) = (ui.name.text.trim(), ui.about.text.trim());
            if title == flow.title && about == flow.about {
                return None;
            }
            let params = vec![
                id,
                ("title", title.to_owned()),
                ("description", about.to_owned()),
            ];
            ("functions.workflows.update", params)
        }
        Job::Trigger => {
            // The trigger has the name of the workflow, and hands over what the steps use.
            let Trigger { id, kind, .. } = trigger?;
            let detail = trigger?.detail();
            let inputs = taken(s, &Value::Null).0;
            let params = start::params(s, id, kind, detail, &inputs);
            ("workflows.triggers.update", params)
        }
        Job::Access => {
            if (now.access, &now.named) == (was.access, &was.named) {
                return None;
            }
            let kind = ACCESS.iter().find(|(access, _)| *access == now.access)?.1;
            let mut params = vec![
                ("trigger_id", trigger?.id.clone()),
                ("permission_type", kind.to_owned()),
            ];
            if now.access == Access::Some {
                let of = |person: bool| {
                    let all = now.named.iter().filter(|id| is_person(id) == person);
                    all.map(String::as_str).collect::<Vec<_>>().join(",")
                };
                params.push(("user_ids", of(true)));
                params.push(("channel_ids", of(false)));
            }
            ("workflows.triggers.permissions.set", params)
        }
        Job::Copy => {
            if now.private == was.private {
                return None;
            }
            let kind = if now.private {
                "collaborators"
            } else {
                "everyone"
            };
            let params = vec![id, ("permission_type", kind.to_owned())];
            ("functions.workflows.permissions.copy.set", params)
        }
        Job::AddManagers => {
            let ids = missing(&now.managers, &was.managers)?;
            ("functions.workflows.collaborators.add", vec![id, ids])
        }
        Job::DropManagers => {
            let ids = missing(&was.managers, &now.managers)?;
            ("functions.workflows.collaborators.remove", vec![id, ids])
        }
        Job::Publish => ("functions.workflows.publish", vec![id]),
    })
}

fn is_person(id: &str) -> bool {
    id.starts_with(['U', 'W'])
}

/// Does the jobs in order. The first one that fails ends them.
fn work(
    s: &mut State,
    jobs: &'static [Job],
    wrong: &'static str,
    done: impl FnOnce(&mut State, &mut Tx) + 'static,
    tx: &mut Tx,
) {
    let Some((job, rest)) = jobs.split_first() else {
        s.builder.busy = false;
        return done(s, tx);
    };
    let Some((method, params)) = call(s, *job) else {
        return work(s, rest, wrong, done, tx);
    };
    s.builder.busy = true;
    s.builder.error = None;
    let id = s.builder.id.clone();
    s.ask(method, params, move |s, result, tx| {
        if s.builder.id != id {
            return;
        }
        match result {
            Ok(answer) => {
                if answer["trigger"].is_object() {
                    start::land(s, &answer);
                }
                super::take(s, &answer);
                work(s, rest, wrong, done, tx);
            }
            Err(error) => failed(s, wrong, &error, tx),
        }
    });
}

// ---- opening ----

fn enter(s: &mut State, flow: &Flow) {
    let managers: Vec<String> = flow.managers.iter().map(ToString::to_string).collect();
    let rights = Rights {
        managers,
        ..Rights::default()
    };
    s.builder.finish = Ui {
        name: TextEdit::new(&flow.title),
        about: TextEdit::new(&flow.about),
        known: rights.clone(),
        rights,
        ..Ui::default()
    };
}

/// Asks Slack who can use the workflow and copy it.
fn load_rights(s: &mut State) {
    let id = s.builder.id.clone();
    let strings = |value: &Value| {
        let all = value.as_array().into_iter().flatten();
        all.filter_map(Value::as_str)
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    if let Some(trigger) = s.builder.trigger.clone() {
        let (params, of) = (vec![("trigger_id", trigger.id.clone())], id.clone());
        s.ask(
            "workflows.triggers.permissions.list",
            params,
            move |s, result, tx| {
                if s.builder.id != of {
                    return;
                }
                match result {
                    Ok(found) => {
                        let kind = found["permission_type"].as_str().unwrap_or_default();
                        let access = ACCESS.iter().find(|(_, name)| *name == kind);
                        let access = access.map(|(access, _)| *access).unwrap_or_default();
                        let mut named = strings(&found["user_ids"]);
                        named.extend(strings(&found["channel_ids"]));
                        let ui = &mut s.builder.finish;
                        for rights in [&mut ui.rights, &mut ui.known] {
                            rights.access = access;
                            rights.named.clone_from(&named);
                        }
                        ui.loaded[0] = true;
                    }
                    Err(error) => {
                        failed(s, "Slack did not say who can use the workflow.", &error, tx)
                    }
                }
            },
        );
    } else {
        s.builder.finish.loaded[0] = true;
    }
    let params = vec![("workflow_id", id.clone())];
    s.ask(
        "functions.workflows.permissions.copy.list",
        params,
        move |s, result, tx| {
            if s.builder.id != id {
                return;
            }
            match result {
                Ok(found) => {
                    let private = found["permission_type"] == "collaborators";
                    let ui = &mut s.builder.finish;
                    ui.rights.private = private;
                    ui.known.private = private;
                    ui.loaded[1] = true;
                }
                Err(error) => failed(
                    s,
                    "Slack did not say who can copy the workflow.",
                    &error,
                    tx,
                ),
            }
        },
    );
}

/// The green button of the page. The first time it asks for the name and who can use it.
pub fn start(s: &mut State, tx: &mut Tx) {
    let Some(flow) = s.builder.flow.clone() else {
        return;
    };
    enter(s, &flow);
    if flow.published {
        let wrong = "There was an error publishing your workflow.";
        return work(
            s,
            &[Job::Trigger, Job::Publish],
            wrong,
            |s, tx| {
                s.toast("Your workflow is ready to use".into(), tx);
            },
            tx,
        );
    }
    load_rights(s);
    show(s, Window::Finish, tx);
    focus_name(s, tx);
}

/// Selects the name, so that the user can type another one.
fn focus_name(s: &mut State, tx: &mut Tx) {
    let name = &mut s.builder.finish.name;
    (name.anchor, name.focus) = (0, name.text.len());
    tx.focus_when_shown("workflow-name", false);
}

pub fn details(s: &mut State, flow: &Flow, tx: &mut Tx) {
    enter(s, flow);
    show(s, Window::Details, tx);
    focus_name(s, tx);
}

pub fn permissions(s: &mut State, tx: &mut Tx) {
    let Some(flow) = s.builder.flow.clone() else {
        return;
    };
    enter(s, &flow);
    load_rights(s);
    show(s, Window::Permissions, tx);
}

// ---- saving ----

/// What Slack does not take in a name.
fn check_name(name: &str) -> Option<&'static str> {
    let is_emoji = |c: char| matches!(c, '\u{2600}'..='\u{27bf}' | '\u{1f000}'..='\u{1faff}');
    if name.trim().is_empty() {
        Some(REQUIRED)
    } else if name.contains(|c| "`~!@#$%^&*+=\\:\"<>?|[]/,".contains(c)) {
        Some("Workflow names can’t support special characters (i.e. !#$%&).")
    } else if name.contains(is_emoji) {
        Some("Whoops! Workflow names cannot have emojis.")
    } else if name.trim().chars().count() > LONGEST {
        Some("This name is too long.")
    } else {
        None
    }
}

fn name_wrong(ui: &Ui) -> Option<&'static str> {
    check_name(&ui.name.text)
}

fn rights_wrong(ui: &Ui) -> Option<&'static str> {
    if ui.rights.managers.is_empty() {
        return Some("You must provide at least 1 workflow manager");
    }
    if ui.rights.access == Access::Some && ui.rights.named.is_empty() {
        return Some("You must select users or channels");
    }
    None
}

const RIGHTS: &[Job] = &[Job::Access, Job::Copy, Job::AddManagers, Job::DropManagers];

fn publish(s: &mut State, tx: &mut Tx) {
    s.builder.finish.tried = true;
    if name_wrong(&s.builder.finish).is_some() || rights_wrong(&s.builder.finish).is_some() {
        return;
    }
    let all = &[
        Job::Words,
        Job::Trigger,
        Job::Access,
        Job::Copy,
        Job::AddManagers,
        Job::Publish,
        // Last, because it can take the workflow away from the user.
        Job::DropManagers,
    ];
    let wrong = "There was an error publishing your workflow.";
    work(s, all, wrong, |s, tx| show(s, Window::Published, tx), tx);
}

fn save_details(s: &mut State, tx: &mut Tx) {
    s.builder.finish.tried = true;
    if name_wrong(&s.builder.finish).is_some() {
        return;
    }
    let wrong = "Slack did not save the name.";
    work(
        s,
        &[Job::Words, Job::Trigger],
        wrong,
        |s, tx| {
            close(s, tx);
            s.toast("Workflow renamed.".into(), tx);
        },
        tx,
    );
}

fn save_rights(s: &mut State, tx: &mut Tx) {
    s.builder.finish.tried = true;
    let ui = &s.builder.finish;
    if rights_wrong(ui).is_some() {
        return;
    }
    let me = s.store().me.to_string();
    let leaves = ui.known.managers.contains(&me) && !ui.rights.managers.contains(&me);
    let run = move |s: &mut State, tx: &mut Tx| {
        let wrong = "Sorry, there was a problem trying to save the settings";
        work(s, RIGHTS, wrong, close, tx);
    };
    if !leaves {
        return run(s, tx);
    }
    overlay::confirm(s, Confirm {
        title: "Remove yourself as a workflow manager?".into(),
        text: "Removing yourself as a workflow manager means you’ll immediately lose access to edit this workflow. To become a workflow manager of this workflow again, a current manager will need to add you.".into(),
        ok: "Remove".into(),
        danger: true,
        run: Rc::new(run),
    });
}

pub fn unpublish(s: &mut State, _: &mut Tx) {
    let run = Rc::new(|s: &mut State, _: &mut Tx| {
        let wrong = "There was an error unpublishing your workflow.";
        change(
            s,
            "functions.workflows.unpublish",
            Vec::new(),
            wrong,
            |s, tx| {
                s.toast("Your workflow has been unpublished.".into(), tx);
            },
        );
    });
    overlay::confirm(s, Confirm {
        title: "Unpublish this workflow?".into(),
        text: "When you unpublish this workflow, it will stop working for anyone who uses it. If you’ve shared the link with others, it won’t start the workflow unless you publish the workflow again.".into(),
        ok: "Unpublish".into(),
        danger: true,
        run,
    });
}

pub fn delete(s: &mut State, _: &mut Tx) {
    let run = Rc::new(|s: &mut State, _: &mut Tx| {
        let wrong = "Slack did not delete the workflow.";
        change(
            s,
            "functions.workflows.delete",
            Vec::new(),
            wrong,
            |s, tx| {
                let id = std::mem::take(&mut s.builder.id);
                s.builder.recent.retain(|(known, _)| *known != id);
                s.builder.flow = None;
                s.builder.trigger = None;
                if matches!(&s.page, Page::Workflow(page) | Page::Runs(page) if *page == id) {
                    workflows::open(s, tx);
                }
                s.toast("This workflow was deleted.".into(), tx);
            },
        );
    });
    overlay::confirm(s, Confirm {
        title: "Permanently delete this workflow?".into(),
        text: "When you delete this workflow, it’ll stop working for anyone who uses it and you won’t be able to use it again.".into(),
        ok: "Delete Workflow".into(),
        danger: true,
        run,
    });
}

/// Asks for the name of a copy.
pub fn duplicate(s: &mut State, flow: &Flow, tx: &mut Tx) {
    s.builder.finish = Ui {
        name: TextEdit::new(format!("{} Copy", flow.title)),
        ..Ui::default()
    };
    show(s, Window::Copy, tx);
    focus_name(s, tx);
}

fn copy(s: &mut State, _: &mut Tx) {
    s.builder.finish.tried = true;
    let ui = &s.builder.finish;
    let (Some(trigger), None) = (&s.builder.trigger, name_wrong(ui)) else {
        return;
    };
    let id = s.builder.id.clone();
    let params = vec![
        ("workflow_id", id.clone()),
        ("trigger_id", trigger.id.clone()),
        ("title", ui.name.text.trim().to_owned()),
    ];
    s.builder.busy = true;
    s.builder.error = None;
    s.ask("functions.shortcuts.copy", params, move |s, result, tx| {
        if s.builder.id != id {
            return;
        }
        let wrong = "There was an error copying your workflow.";
        s.builder.busy = false;
        match result {
            Ok(answer) => {
                let made = answer["decorated_workflow"]["id"]
                    .as_str()
                    .map(str::to_owned);
                close(s, tx);
                if let Some(made) = made {
                    open(s, &made, tx);
                }
            }
            Err(error) => failed(s, wrong, &error, tx),
        }
    });
}

/// Sends the link to somebody.
pub fn share(s: &mut State, link: &str, tx: &mut Tx) {
    let title = s.builder.flow.as_ref().map(|flow| flow.title.clone());
    composer::forward::open_link(s, &title.unwrap_or_default(), link.to_owned(), tx);
}

/// Closes the news, and adds the workflow to the tab of the channel that the user chose.
fn finish(s: &mut State, tx: &mut Tx) {
    let channel = std::mem::take(&mut s.builder.finish.channel);
    close(s, tx);
    let (Some(trigger), Some(flow)) = (&s.builder.trigger, &s.builder.flow) else {
        return;
    };
    if channel.is_empty() {
        return;
    }
    let title = flow.title.clone();
    let params = vec![
        ("channel", channel.clone()),
        ("title", title.clone()),
        ("type", channel_tabs::SHORTCUT.into()),
        ("link", trigger.url.clone()),
        ("shortcut_id", trigger.id.clone()),
    ];
    s.ask("bookmarks.add", params, move |s, result, tx| {
        let name = pick::words(s, "channel_id", &channel);
        s.toast(
            match result {
                Ok(_) => format!("{title} was added to {name}"),
                Err(error) => format!("The workflow could not be added to {name}. {error}"),
            },
            tx,
        );
    });
}

// ---- drawing ----

fn name_fields(s: &State) -> El {
    let ui = &s.builder.finish;
    let wrong = name_wrong(ui).filter(|_| ui.tried);
    let name = question::counted(
        s,
        "workflow-name".into(),
        ("Name", ""),
        &ui.name,
        LONGEST,
        wrong.is_some(),
        |s| Some(&mut s.builder.finish.name),
    );
    let about = ui::labeled_field("workflow-about", "", "", &ui.about, |s| {
        Some(&mut s.builder.finish.about)
    })
    .label("Description");
    let window = match s.overlay {
        Some(overlay::Overlay::Builder(window)) => window,
        _ => Window::Details,
    };
    let picture = s.builder.flow.as_ref().map(|flow| {
        col()
            .w(72.0)
            .gap(6.0)
            .child(mark(s, flow, 72.0))
            .child(icon::button(window).w_full())
    });
    row()
        .w_full()
        .gap(24.0)
        .items_start()
        .children(picture)
        .child(
            col()
                .grow(1.0)
                .w(0.0)
                .gap(12.0)
                .child(titled("Name", false, wrong, name))
                .child(titled("Description", false, None, about)),
        )
}

/// The card that people see in a message with the link.
fn preview(s: &State) -> El {
    let ui = &s.builder.finish;
    let card = col()
        .w_full()
        .padding(12.0)
        .gap(12.0)
        .items_start()
        .radius(12.0)
        .border(1.0, theme::edge())
        .inert()
        .child(
            row()
                .w_full()
                .gap(12.0)
                .center_y()
                .children(s.builder.flow.as_ref().map(|flow| mark(s, flow, 36.0)))
                .child(words(&ui.name.text, theme::BODY_BOLD, theme::text())),
        )
        .children(
            (!ui.about.text.trim().is_empty())
                .then(|| quiet(&ui.about.text, theme::text()).font(theme::BODY)),
        )
        .child(
            ui::button("preview-start", "", Look::Primary)
                .label("Start Workflow")
                .gap(6.0)
                .child(Icon::Run.el(16.0, theme::on_color()))
                .child(
                    text("Start Workflow")
                        .font(theme::BODY_BOLD)
                        .color(theme::on_color()),
                ),
        );
    let about = "This is how the workflow will appear in Slack messages and canvases";
    col()
        .w_full()
        .gap(6.0)
        .child(super::heading("Preview", false))
        .child(quiet(about, theme::body()).font(theme::BODY).mb(4.0))
        .child(card)
}

fn access_field(s: &State) -> El {
    let ui = &s.builder.finish;
    let team = s.store().team.name.clone();
    let labels = [
        format!("Everyone internal in {team}"),
        "Workflow managers, plus specific people and channels".to_owned(),
        "Workflow managers only".to_owned(),
    ];
    let list = ACCESS.iter().zip(labels);
    let list = list
        .map(|((_, id), label)| ((*id).to_owned(), label))
        .collect();
    let now = ACCESS
        .iter()
        .find(|(access, _)| *access == ui.rights.access);
    let field = super::form::choices(
        "workflow-access".into(),
        now.map_or("", |(_, id)| id),
        list,
        false,
        |s, id, _| {
            let found = ACCESS.iter().find(|(_, name)| *name == id);
            s.builder.finish.rights.access = found.map(|(access, _)| *access).unwrap_or_default();
        },
    );
    let named = (ui.rights.access == Access::Some).then(|| {
        let wrong = ui.tried && ui.rights.named.is_empty();
        many(
            s,
            "workflow-named",
            "Select people and channels",
            "entity",
            &ui.rights.named,
            wrong,
            |s| &mut s.builder.finish.rights.named,
        )
    });
    let field = col().w_full().gap(8.0).child(field).children(named);
    titled("Who can find and use this workflow?", false, None, field)
}

/// A field for people or channels.
fn many(
    s: &State,
    key: &'static str,
    hint: &'static str,
    kind: &'static str,
    values: &[String],
    wrong: bool,
    of: fn(&mut State) -> &mut Vec<String>,
) -> El {
    let set = move |s: &mut State, values: Vec<String>, _: &mut Tx| *of(s) = values;
    let now = values.to_vec();
    pick::many(s, (key, hint), kind, values, wrong, set).on_press(
        move |s: &mut State, tx: &mut Tx| {
            let want = pick::Want {
                kind: kind.to_owned(),
                chosen: now.clone(),
                ..pick::Want::default()
            };
            pick::open_many(s, key, want, set, tx);
        },
    )
}

fn copy_field(s: &State) -> El {
    let ui = &s.builder.finish;
    let team = s.store().team.name.clone();
    let list = vec![
        ("everyone".to_owned(), format!("Everyone in {team}")),
        (
            "collaborators".to_owned(),
            "Workflow managers only".to_owned(),
        ),
    ];
    let now = list[usize::from(ui.rights.private)].0.clone();
    let field = super::form::choices("workflow-copy".into(), &now, list, false, |s, id, _| {
        s.builder.finish.rights.private = id == "collaborators";
    });
    titled("Who can copy this workflow?", false, None, field)
}

fn managers_field(s: &State) -> El {
    let ui = &s.builder.finish;
    let empty = ui.rights.managers.is_empty();
    let field = many(
        s,
        "workflow-managers",
        "Select people",
        "user_id",
        &ui.rights.managers,
        empty,
        |s| &mut s.builder.finish.rights.managers,
    );
    let wrong = empty.then_some("You must provide at least 1 workflow manager");
    let field = titled("Workflow managers", false, wrong, field);
    col().w_full().gap(6.0).child(field).child(quiet(
        "Can edit, publish, and delete this workflow",
        theme::muted(),
    ))
}

fn is_loaded(ui: &Ui) -> bool {
    ui.loaded == [true; 2]
}

pub fn finish_view(s: &State) -> El {
    let ui = &s.builder.finish;
    let heading = text("Permissions")
        .role("heading")
        .font(theme::TITLE)
        .color(theme::body());
    let mut body = vec![name_fields(s), heading, access_field(s)];
    if ui.more {
        body.push(copy_field(s));
        body.push(managers_field(s));
    } else {
        body.push(
            row().child(
                ui::link("more-permissions", "Show more permissions")
                    .on_press(|s: &mut State| s.builder.finish.more = true),
            ),
        );
    }
    body.push(preview(s));
    let good = name_wrong(ui).is_none() && rights_wrong(ui).is_none();
    let ready = is_loaded(ui) && (good || !ui.tried);
    frame(
        s,
        Frame {
            title: "Finish Up",
            about: Some(
                "Make sure the workflow details and permission are correct before publishing",
            ),
            top: None,
            back: None,
            inner: false,
            body,
            foot: vec![cancel(), main_button(s, "Publish", ready, publish)],
        },
    )
}

pub fn details_view(s: &State) -> El {
    let ui = &s.builder.finish;
    let ready = !ui.tried || name_wrong(ui).is_none();
    frame(
        s,
        Frame {
            title: "Workflow Details",
            about: None,
            top: None,
            back: None,
            inner: false,
            body: vec![name_fields(s), preview(s)],
            foot: vec![cancel(), main_button(s, "Save", ready, save_details)],
        },
    )
}

pub fn copy_view(s: &State) -> El {
    let ui = &s.builder.finish;
    let wrong = name_wrong(ui).filter(|_| ui.tried);
    let name = question::counted(
        s,
        "workflow-name".into(),
        ("Workflow title", ""),
        &ui.name,
        LONGEST,
        wrong.is_some(),
        |s| Some(&mut s.builder.finish.name),
    );
    frame(
        s,
        Frame {
            title: "Make a copy",
            about: None,
            top: None,
            back: None,
            inner: false,
            body: vec![titled("Workflow title", false, wrong, name)],
            foot: vec![cancel(), main_button(s, "Copy", wrong.is_none(), copy)],
        },
    )
}

pub fn permissions_view(s: &State) -> El {
    let ui = &s.builder.finish;
    let ready = is_loaded(ui) && rights_wrong(ui).is_none();
    frame(
        s,
        Frame {
            title: "Permissions",
            about: None,
            top: None,
            back: None,
            inner: false,
            body: vec![managers_field(s), access_field(s), copy_field(s)],
            foot: vec![cancel(), main_button(s, "Save", ready, save_rights)],
        },
    )
}

/// The window after a workflow went out for the first time.
pub fn done_view(s: &State) -> El {
    let ui = &s.builder.finish;
    let Some(flow) = &s.builder.flow else {
        return el();
    };
    let trigger = s.builder.trigger.as_deref();
    let url = trigger
        .map(|trigger| trigger.url.clone())
        .unwrap_or_default();
    let mut body = Vec::new();
    if let Some(trigger) = trigger {
        let how = row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(start::icon(&trigger.json).el(18.0, theme::body()))
            .child(start::summary(s, trigger));
        let link = (trigger.kind == "shortcut" && !url.is_empty())
            .then(|| start::link("published-copy", &url));
        body.push(col().w_full().gap(10.0).child(how).children(link));
    }
    let channel = (!url.is_empty()).then(|| {
        let field = pick::field(
            s,
            "published-channel",
            "channel_id",
            &ui.channel,
            "Select channel",
            false,
        )
        .on_press(|s: &mut State, tx: &mut Tx| {
            let want = pick::Want {
                kind: "channel_id".into(),
                chosen: vec![s.builder.finish.channel.clone()],
                ..pick::Want::default()
            };
            let then = |s: &mut State, id: String, _: &mut Tx| s.builder.finish.channel = id;
            pick::open(s, "published-channel", want, Rc::new(then), tx);
        });
        col()
            .w_full()
            .gap(6.0)
            .child(super::heading("Select channel", false))
            .child(
                quiet(
                    "This will add the workflow to the channel’s workflows tab",
                    theme::body(),
                )
                .font(theme::BODY),
            )
            .child(field)
    });
    body.extend(channel);
    body.push(preview(s));
    let title = format!("{} has been published!", flow.title);
    let mut foot = vec![spacer()];
    if !url.is_empty() {
        foot.push(
            ui::icon_text_button("published-share", Icon::Forward, "Share")
                .on_press(move |s: &mut State, tx: &mut Tx| share(s, &url, tx)),
        );
    }
    let ok = if ui.channel.is_empty() {
        "Done"
    } else {
        "Add to Channel"
    };
    foot.push(main_button(s, ok, true, finish));
    frame(
        s,
        Frame {
            title: &title,
            about: None,
            top: None,
            back: None,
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
    fn a_name_has_words() {
        assert!(check_name("Request help").is_none());
        assert!(check_name("Q&A, week 2").is_some());
        assert_eq!(check_name("  "), Some(REQUIRED));
        assert!(check_name("Party 🎉").is_some());
        assert!(check_name("Büro – Anfrage").is_none());
    }
}
