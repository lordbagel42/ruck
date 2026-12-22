//! A workflow as a file: writes one out, and makes a workflow from one.

use std::path::Path;
use std::rc::Rc;

use rune::{El, FileDialogOptions, Tx, text};
use serde_json::{Value, json};
use taut_slack::engine::Cmd;

use super::{Frame, Window, cancel, close, frame, open, pick, show, titled};
use crate::state::State;
use crate::theme;
use crate::ui::{self, Look};

/// Starts at a message or a person in a channel, which a file does not name.
const NEEDS_CHANNEL: [&str; 2] = [
    "slack#/events/reaction_added",
    "slack#/events/user_joined_channel",
];
const BAD_FILE: &str = "invalid_file";

#[derive(Default)]
pub struct Ui {
    workflow: Value,
    triggers: Value,
    channels: Vec<String>,
}

/// What Slack's client says about an error of the import.
fn wrong(error: &str) -> &'static str {
    match error {
        BAD_FILE | "invalid_trigger_config" => {
            "Please make sure your file is in the expected JSON format and try again."
        }
        "unsupported_step_type" => "Currently, non built-in steps can not be imported.",
        "trigger_channel_not_allowed" => {
            "This workflow uses a private channel in its trigger. Ask an admin to allow private channels for this trigger type before importing."
        }
        "unknown_function_id" => {
            "This workflow includes steps that can’t be imported. Remove or replace those steps in the original workflow, then export it again."
        }
        _ => "Oops, there was an error importing that workflow.",
    }
}

pub fn export(s: &mut State, _: &mut Tx) {
    let Some(flow) = s.builder.flow.clone() else {
        return;
    };
    let params = vec![("workflow_id", flow.id.clone())];
    s.ask(
        "functions.workflows.export",
        params,
        move |s, result, tx| match result {
            Ok(found) => {
                let file = json!({"workflow": found["workflow"], "triggers": found["triggers"]});
                s.send(Cmd::Write {
                    name: format!("{}.json", flow.title),
                    text: serde_json::to_string_pretty(&file).unwrap_or_default(),
                });
            }
            Err(error) => s.toast(format!("Slack did not export the workflow: {error}"), tx),
        },
    );
}

/// Asks for a file, and makes a workflow from it.
pub fn choose(_: &mut State, tx: &mut Tx) {
    let options = FileDialogOptions {
        title: "Import workflow".into(),
        filters: vec![("Workflows".into(), vec!["json".into()])],
        ..FileDialogOptions::default()
    };
    tx.open_files(options, |s: &mut State, answer, tx| match answer {
        Ok(paths) => {
            if let Some(path) = paths.and_then(|paths| paths.into_iter().next()) {
                read(s, &path, tx);
            }
        }
        Err(error) => s.toast(format!("The file picker did not open: {error}"), tx),
    });
}

fn parse(text: &str) -> Option<Ui> {
    let mut file: serde_json::Map<String, Value> = serde_json::from_str(text).ok()?;
    let (workflow, triggers) = (file.remove("workflow")?, file.remove("triggers")?);
    (workflow.is_object() && triggers.is_array()).then(|| Ui {
        workflow,
        triggers,
        channels: Vec::new(),
    })
}

pub fn read(s: &mut State, path: &Path, tx: &mut Tx) {
    let file = std::fs::read_to_string(path).ok();
    let Some(file) = file.as_deref().and_then(parse) else {
        return s.toast(wrong(BAD_FILE).into(), tx);
    };
    let event = &file.triggers[0]["event"];
    let event = event["event_type"]
        .as_str()
        .or(file.triggers[0]["subtype"].as_str());
    let asks = event.is_some_and(|event| NEEDS_CHANNEL.contains(&event));
    s.builder.transfer = file;
    if asks {
        show(s, Window::Channels, tx);
    } else {
        send(s, tx);
    }
}

fn send(s: &mut State, _: &mut Tx) {
    let file = &mut s.builder.transfer;
    if !file.channels.is_empty() {
        file.triggers[0]["event"]["channel_ids"] = json!(file.channels);
    }
    let params = vec![
        ("workflow", file.workflow.to_string()),
        ("triggers", file.triggers.to_string()),
    ];
    s.builder.busy = true;
    s.ask("functions.workflows.import", params, |s, result, tx| {
        s.builder.busy = false;
        let asked = matches!(
            s.overlay,
            Some(crate::overlay::Overlay::Builder(Window::Channels))
        );
        if asked {
            close(s, tx);
        }
        let made = match result {
            Ok(answer) => answer,
            Err(error) => return s.toast(wrong(&error).into(), tx),
        };
        let id = ["decorated_workflow", "workflow"]
            .into_iter()
            .find_map(|key| made[key]["id"].as_str());
        let Some(id) = id else {
            return s.toast(wrong("").into(), tx);
        };
        open(s, id, tx);
        if made["is_valid"] == false {
            show(s, Window::Imported, tx);
        }
    });
}

pub fn channels_view(s: &State) -> El {
    let chosen = s.builder.transfer.channels.clone();
    let set = |s: &mut State, values: Vec<String>, _: &mut Tx| s.builder.transfer.channels = values;
    let field = pick::many(
        s,
        ("import-channels", "Channels"),
        "channel_id",
        &chosen,
        false,
        set,
    )
    .on_press(move |s: &mut State, tx: &mut Tx| {
        let want = pick::Want {
            kind: "channel_id".into(),
            chosen: s.builder.transfer.channels.clone(),
            ..pick::Want::default()
        };
        pick::open_many(s, "import-channels", want, set, tx);
    });
    let ready = !chosen.is_empty();
    frame(
        s,
        Frame {
            title: "Select where your workflow starts",
            about: None,
            back: None,
            inner: false,
            body: vec![
                words(
                    "Channels where the workflow starts are not imported. To continue importing, select at least one channel where the workflow will start.",
                ),
                titled("Select channels", false, None, field),
            ],
            foot: vec![
                cancel(),
                super::main_button(s, "Import Workflow", ready, send),
            ],
        },
    )
}

fn words(line: &str) -> El {
    text(line.to_owned())
        .font(theme::BODY)
        .color(theme::body())
        .w_full()
        .wrap()
}

pub fn done_view(s: &State) -> El {
    let ok = ui::button("builder-ok", "Got It", Look::Primary)
        .default_button()
        .autofocus()
        .on_press(close);
    frame(
        s,
        Frame {
            title: "You’ve imported a workflow",
            about: None,
            back: None,
            inner: false,
            body: vec![words(
                "You now have all the steps from a previously made workflow. Some steps need your attention and have to be updated before you publish.",
            )],
            foot: vec![ok],
        },
    )
}

/// Takes back all changes since the last time that the user published the workflow.
pub fn undo(s: &mut State, count: u64, _: &mut Tx) {
    let run = Rc::new(|s: &mut State, _: &mut Tx| {
        let version = s.builder.flow.as_ref().map(|flow| flow.version.clone());
        super::change(
            s,
            "functions.workflows.restoreFromVersion",
            vec![("version_id", version.unwrap_or_default())],
            "Slack did not undo the changes.",
            |s, tx| s.toast("Your changes are undone.".into(), tx),
        );
    });
    crate::overlay::confirm(s, crate::overlay::Confirm {
        title: "Are you sure you want to undo your changes?".into(),
        text: "This will revert the workflow to the last published version. Any new changes since last publish will be lost.".into(),
        ok: format!("Undo {}", ui::count(count as usize, "Unpublished Change")),
        danger: true,
        run,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_needs_a_workflow_and_triggers() {
        assert!(parse(r#"{"workflow": {"title": "A"}, "triggers": []}"#).is_some());
        for bad in [
            "",
            "[]",
            "{}",
            r#"{"workflow": {}}"#,
            r#"{"workflow": 1, "triggers": []}"#,
        ] {
            assert!(parse(bad).is_none(), "{bad}");
        }
    }
}
