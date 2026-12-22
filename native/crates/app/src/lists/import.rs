//! The window that makes a list of a CSV file, in Slack's 4 steps.

use rune::{Align, El, FileDialogOptions, Side, TextEdit, Tx, col, el, row, spacer, text};
use serde_json::{Value, json};
use taut_slack::Id;
use taut_slack::engine::Source;

use super::{cells, fields, make};
use crate::composer::upload;
use crate::icons::Icon;
use crate::menus::{self, Item};
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::theme;
use crate::ui::{self, Look};

const KINDS: [(&str, &str); 3] = [("text", "Text"), ("number", "Number"), ("select", "Select")];

#[derive(Default)]
pub struct Import {
    channel: Option<Id>,
    file: Option<(String, Source)>,
    busy: bool,
    error: Option<String>,
    columns: Vec<Column>,
    /// The column with the names of the items.
    primary: usize,
    /// From 0 to 3.
    step: usize,
    name: TextEdit,
    about: TextEdit,
}

struct Column {
    name: String,
    values: Vec<String>,
    kind: String,
    many: bool,
}

/// Opens the window.
pub fn open(s: &mut State, channel: Option<Id>, tx: &mut Tx) {
    s.lists.import = Import {
        channel,
        ..Import::default()
    };
    tx.instant();
    overlay::push(s, Overlay::ListImport);
}

/// Sends the file to Slack, which reads its columns.
pub fn read(s: &mut State, file: (String, Source)) {
    let ui = &mut s.lists.import;
    if ui.busy {
        return;
    }
    let name = file.0.clone();
    ui.busy = true;
    ui.error = None;
    ui.file = Some(file.clone());
    let sent = ("file", file.0, file.1);
    s.ask_with_file("lists.import", Vec::new(), sent, move |s, answer, _| {
        let ui = &mut s.lists.import;
        ui.busy = false;
        match answer {
            Ok(answer) => {
                let columns = answer["columns"].as_array().into_iter().flatten();
                ui.columns = columns.filter_map(Column::from_json).collect();
                let title = name.rsplit_once('.').map_or(&*name, |(title, _)| title);
                ui.name = TextEdit::new(title.to_owned());
                ui.primary = 0;
                if ui.columns.is_empty() {
                    ui.error = Some("Something went wrong".into());
                }
            }
            Err(error) if error.contains("over_row_maximum") => {
                let words = "Imported files can’t have more than 1000 rows.";
                ui.error = Some(words.into());
            }
            Err(_) => ui.error = Some("Something went wrong".into()),
        }
    });
}

impl Column {
    fn from_json(value: &Value) -> Option<Self> {
        let rows = value["rows"].as_array()?.iter();
        let mut rows = rows.map(|row| match row {
            Value::String(words) => words.clone(),
            Value::Null => String::new(),
            other => other.to_string(),
        });
        let kind = value["type"].as_str().unwrap_or("text");
        let kind = KINDS.iter().find(|(known, _)| *known == kind);
        Some(Self {
            name: rows.next()?,
            values: rows.collect(),
            kind: kind.map_or("text", |(kind, _)| kind).to_owned(),
            many: false,
        })
    }

    /// The field as Slack's own client describes it.
    fn schema(&self, is_primary: bool) -> Value {
        let key = if is_primary {
            "name".to_owned()
        } else {
            fields::fresh_column()
        };
        let mut out = json!({"name": self.name, "type": self.kind, "key": key});
        if self.kind == "select" {
            let mut labels: Vec<&str> = Vec::new();
            for value in &self.values {
                let parts = value.split(if self.many { ',' } else { '\n' });
                for label in parts.map(str::trim).filter(|label| !label.is_empty()) {
                    if !labels.contains(&label) {
                        labels.push(label);
                    }
                }
            }
            let colors = cells::PALETTE[1..].iter().cycle();
            let choices = labels.into_iter().zip(colors).map(|(label, (color, _))| {
                json!({"value": fields::fresh_choice(), "label": label, "color": color})
            });
            out["options"] = json!({"choices": choices.collect::<Vec<_>>()});
            if self.many {
                out["options"]["format"] = "multi_select".into();
            }
        }
        out
    }
}

/// Goes to the next step. The last one makes the list.
pub fn next(s: &mut State, tx: &mut Tx) {
    let ui = &mut s.lists.import;
    if ui.columns.is_empty() || ui.busy {
        return;
    }
    if ui.step < 3 {
        ui.step += 1;
        if ui.step == 3 {
            tx.focus_when_shown("list-import-name", true);
        }
        return;
    }
    let ui = std::mem::take(ui);
    overlay::close(s, tx);
    let columns = ui.columns.iter().enumerate();
    let schema: Value = columns
        .map(|(at, column)| column.schema(at == ui.primary))
        .collect();
    let name = ui.name.text.trim();
    let name = if name.is_empty() {
        "Untitled list"
    } else {
        name
    };
    let mut params = vec![("name", name.to_owned()), ("schema", schema.to_string())];
    let about = ui.about.text.trim();
    if !about.is_empty() {
        params.push(("description", about.to_owned()));
    }
    make(s, ui.channel, params, ui.file);
}

/// The step that shows, from 0.
pub fn step(s: &State) -> usize {
    s.lists.import.step
}

fn back(s: &mut State, tx: &mut Tx) {
    let step = s.lists.import.step;
    match step {
        0 => overlay::close(s, tx),
        1 => {
            let channel = s.lists.import.channel.take();
            s.lists.import = Import {
                channel,
                ..Import::default()
            };
        }
        _ => s.lists.import.step -= 1,
    }
}

fn browse(_: &mut State, tx: &mut Tx) {
    let options = FileDialogOptions {
        title: "Import a list".into(),
        ..FileDialogOptions::default()
    };
    tx.open_files(options, |s: &mut State, answer, tx| match answer {
        Ok(paths) => {
            if let Some(path) = paths.iter().flatten().next() {
                read(s, upload::of_path(path));
            }
        }
        Err(error) => s.toast(format!("The file picker did not open: {error}"), tx),
    });
}

fn quiet(words: impl Into<String>) -> El {
    text(words.into())
        .font(theme::LABEL)
        .color(theme::muted())
        .wrap()
}

fn strong(words: impl Into<String>) -> El {
    text(words.into())
        .font(theme::BODY_BOLD)
        .color(theme::text())
}

fn drop_place(ui: &Import) -> El {
    let name = ui.file.as_ref().map_or("", |(name, _)| name);
    let place = col()
        .key("list-import-file")
        .role("button")
        .label("Browse files")
        .cursor(rune::Cursor::Pointer)
        .w_full()
        .h(220.0)
        .center()
        .gap(6.0)
        .px(24.0)
        .radius(12.0)
        .border(1.0, theme::edge())
        .hover_fill(theme::hover())
        .on_press(browse)
        .on_drop_files(|s: &mut State, paths: &[std::path::PathBuf], _: &mut Tx| {
            if let Some(path) = paths.first() {
                read(s, upload::of_path(path));
            }
        });
    if ui.busy {
        return place.child(strong("Uploading…")).child(quiet(name));
    }
    if let Some(error) = &ui.error {
        return place
            .child(Icon::Info.el(32.0, theme::danger()))
            .child(strong(format!("Couldn’t import {name}")))
            .child(quiet(error.clone()))
            .child(
                text("Upload another file")
                    .font(theme::LABEL)
                    .color(theme::link()),
            );
    }
    if ui.file.is_some() {
        return place
            .child(Icon::Check.el(32.0, theme::green()))
            .child(strong("Your file has been uploaded successfully"))
            .child(quiet(name));
    }
    place
        .child(Icon::Upload.el(32.0, theme::muted()))
        .child(
            row()
                .gap(4.0)
                .child(strong("Drag file here or"))
                .child(strong("browse files").color(theme::link())),
        )
        .child(quiet("Only .csv files are currently supported."))
        .child(quiet(
            "The first row of your .csv file should be the name of each column.",
        ))
}

fn titles(ui: &Import) -> Vec<El> {
    let names: Vec<String> = ui.columns.iter().map(|one| one.name.clone()).collect();
    let chosen = &ui.columns[ui.primary];
    let select = ui::select("list-import-primary", &chosen.name).on_press(
        move |s: &mut State, tx: &mut Tx| {
            let now = s.lists.import.primary;
            let rows = names.iter().enumerate().map(|(at, name)| {
                Item::plain(name.clone(), move |s, _| s.lists.import.primary = at)
                    .checked(at == now)
                    .into()
            });
            menus::show(s, rows.collect(), [0.0; 2], tx);
            menus::beside(s, "list-import-primary", Side::Bottom, Align::Start);
        },
    );
    let line = |words: &str| {
        el().w_full()
            .px(12.0)
            .py(8.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
            .child(
                text(words.to_owned())
                    .font(theme::BODY)
                    .color(theme::text())
                    .truncate(),
            )
    };
    vec![
        quiet("You won’t be able to change this later."),
        select,
        strong("Preview of item titles").mt(8.0),
        col()
            .w_full()
            .radius(8.0)
            .border(1.0, theme::border())
            .clip_rounded(8.0)
            .child(
                el().w_full()
                    .px(12.0)
                    .py(8.0)
                    .fill(cells::frame())
                    .child(quiet(chosen.name.clone())),
            )
            .children(chosen.values.iter().take(5).map(|value| line(value))),
    ]
}

fn kinds(s: &State, ui: &Import) -> Vec<El> {
    let others = ui.columns.iter().enumerate();
    let others = others.filter(|(at, _)| *at != ui.primary);
    let lines = others.map(|(at, column)| {
        let key = format!("list-import-kind-{at}");
        let shown = KINDS.iter().find(|(kind, _)| *kind == column.kind);
        let anchor = key.clone();
        let select = ui::select(&key, shown.map_or("Text", |(_, label)| label)).on_press(
            move |s: &mut State, tx: &mut Tx| {
                let rows = KINDS.map(|(kind, label)| {
                    let on = s.lists.import.columns[at].kind == kind;
                    Item::plain(label, move |s, _| {
                        s.lists.import.columns[at].kind = kind.to_owned();
                    })
                    .checked(on)
                    .into()
                });
                menus::show(s, rows.into(), [0.0; 2], tx);
                menus::beside(s, &anchor, Side::Bottom, Align::Start);
            },
        );
        let sample: Vec<&str> = column.values.iter().take(3).map(String::as_str).collect();
        let many = (column.kind == "select").then(|| {
            let key = format!("list-import-many-{at}");
            ui::switch(s, key, "Allow multiple selections", column.many).on_press(
                move |s: &mut State| {
                    let many = &mut s.lists.import.columns[at].many;
                    *many = !*many;
                },
            )
        });
        col()
            .w_full()
            .gap(4.0)
            .pb(12.0)
            .child(strong(column.name.clone()))
            .child(quiet(format!("Values: {}", sample.join(", "))).truncate())
            .child(select)
            .children(many)
    });
    let lines = col().w_full().children(lines);
    vec![
        quiet(
            "Field types let you to use dynamic filters or group like items together. Changing field types later on could clear your data.",
        ),
        quiet("• Number fields should only contain numbers. Other characters will be removed."),
        quiet(
            "• Choose Select for fields with values that repeat across items, like groups, regions or project statuses.",
        ),
        lines.mt(8.0),
    ]
}

fn names(ui: &Import) -> Vec<El> {
    vec![
        ui::labeled_field("list-import-name", "Name", "Untitled list", &ui.name, |s| {
            Some(&mut s.lists.import.name)
        }),
        ui::labeled_field(
            "list-import-about",
            "Description (optional)",
            "Describe how your team plans to use this list",
            &ui.about,
            |s| Some(&mut s.lists.import.about),
        ),
    ]
}

pub fn view(s: &State) -> El {
    let ui = &s.lists.import;
    let is_read = !ui.columns.is_empty();
    let step = if is_read { ui.step } else { 0 };
    let (title, body) = match step {
        0 => ("Import a list", vec![drop_place(ui)]),
        1 => ("Choose a column to use for item titles", titles(ui)),
        2 => ("Choose field types for your columns", kinds(s, ui)),
        _ => ("Name your new list", names(ui)),
    };
    let word = if step == 3 { "Create List" } else { "Next" };
    let ok = ui::button("list-import-next", word, Look::Primary);
    let ok = if is_read && !ui.busy {
        ok.default_button().on_press(next)
    } else {
        ui::off_button("list-import-next", word)
    };
    let buttons = vec![
        row()
            .h(36.0)
            .center_y()
            .child(quiet(format!("Step {} of 4", step + 1))),
        spacer(),
        ui::button(
            "list-import-back",
            if step == 0 { "Cancel" } else { "Back" },
            Look::Plain,
        )
        .on_press(back),
        ok,
    ];
    ui::modal("list-import", title, 520.0, body, buttons, overlay::close)
}
