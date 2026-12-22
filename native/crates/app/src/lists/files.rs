//! Files in the fields of a list.

use rune::{Align, Cursor, El, FileDialogOptions, Side, Tx, el, row, text};
use taut_slack::Id;
use taut_slack::engine::Source;
use taut_slack::lists::Cell;
use taut_slack::model::File;

use super::cells::{Place, Spot};
use super::set_cell;
use crate::composer::upload;
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::state::State;
use crate::{theme, ui};

/// How many files Slack keeps in one field.
const MOST: usize = 10;

/// Files on their way into a field.
#[derive(Clone, PartialEq)]
pub struct Upload {
    list: Id,
    record: String,
    column: String,
    name: String,
}

/// Asks for the files that a view wanted to draw and did not know.
pub fn load(s: &mut State) {
    for id in s.lists.wanted_files.take() {
        if s.lists.asked.insert(id.clone()) {
            learn(s, &id);
        }
    }
}

fn learn(s: &mut State, id: &Id) {
    let params = vec![("file", id.to_string())];
    let id = id.clone();
    s.ask("files.info", params, move |s, answer, _| {
        // A file that Slack does not show keeps its general icon.
        let known = answer.ok().map(|mut answer| answer["file"].take());
        if let Some(file) = known.and_then(|file| serde_json::from_value::<File>(file).ok()) {
            s.lists.files.insert(id, file);
            for open in s.lists.lists.values_mut() {
                open.version += 1;
            }
        }
    });
}

fn is_here(upload: &Upload, spot: &Spot<'_>) -> bool {
    upload.list == *spot.list && upload.record == spot.record && upload.column == spot.column.id
}

/// Whether a field has files on their way.
pub fn waits(s: &State, spot: &Spot<'_>) -> bool {
    s.lists.uploads.iter().any(|upload| is_here(upload, spot))
}

/// The files of a field. A table shows them small, and one alone with its name.
pub fn view(s: &State, spot: &Spot<'_>, cell: Option<&Cell>) -> El {
    let files: &[Id] = match cell {
        Some(Cell::Files(files)) => files,
        _ => &[],
    };
    let waiting = s.lists.uploads.iter();
    let waiting = waiting.filter(|upload| is_here(upload, spot));
    let named = files.len() == 1 || spot.place != Place::Table;
    let name = |words: String, color| {
        text(words)
            .font(theme::LABEL)
            .color(color)
            .shrink()
            .truncate()
    };
    let chip = || row().h(26.0).gap(6.0).center_y().radius(4.0).max_w_full();
    let shown = files.iter().map(|id| {
        let Some(file) = s.lists.files.get(id) else {
            s.lists.wanted_files.borrow_mut().push(id.clone());
            return chip().child(Icon::File.el(20.0, theme::muted()));
        };
        let picture = if file.thumb_360.is_empty() {
            Icon::File.el(20.0, theme::link())
        } else {
            ui::picture(&s.pictures, &file.thumb_360, 24.0).radius(4.0)
        };
        let opened = file.clone();
        chip()
            .key(format!("list-file-{}-{id}", spot.record))
            .role("link")
            .label(file.label().to_owned())
            .help(file.label().to_owned())
            .cursor(Cursor::Pointer)
            .child(picture)
            .children(named.then(|| name(file.label().to_owned(), theme::link())))
            .on_press(move |s: &mut State, tx: &mut Tx| crate::files::show(s, &opened, tx))
    });
    let waiting = waiting.map(|upload| {
        chip()
            .role("status")
            .child(Icon::File.el(20.0, theme::faint()))
            .child(name(format!("Uploading {}…", upload.name), theme::muted()))
    });
    row()
        .shrink()
        .flex_wrap()
        .gap(6.0)
        .center_y()
        .children(shown)
        .children(waiting)
        .children((files.is_empty() && !waits(s, spot)).then(el))
}

fn known(s: &State, list: &Id, record: &str, column: &str) -> Vec<Id> {
    let open = s.lists.lists.get(list);
    let cell = open.and_then(|open| open.list.record(record)?.cells.get(column).cloned());
    match cell {
        Some(Cell::Files(files)) => files,
        _ => Vec::new(),
    }
}

/// Puts files that Slack has into a field, after the ones that are there.
fn put(s: &mut State, list: &Id, record: &str, column: &str, new: Vec<Id>, tx: &mut Tx) {
    let mut files = known(s, list, record, column);
    let new: Vec<Id> = new.into_iter().filter(|id| !files.contains(id)).collect();
    if files.len() + new.len() > MOST {
        return s.toast(format!("You cannot upload more than {MOST} files."), tx);
    }
    files.extend(new);
    set_cell(s, list, record, column, Some(Cell::Files(files)));
}

/// Uploads files into a field.
pub fn add(
    s: &mut State,
    list: &Id,
    record: &str,
    column: &str,
    files: Vec<(String, Source)>,
    tx: &mut Tx,
) {
    if files.is_empty() {
        return;
    }
    if known(s, list, record, column).len() + files.len() > MOST {
        return s.toast(format!("You cannot upload more than {MOST} files."), tx);
    }
    let names: Vec<&str> = files.iter().map(|(name, _)| name.as_str()).collect();
    let upload = Upload {
        list: list.clone(),
        record: record.to_owned(),
        column: column.to_owned(),
        name: names.join(", "),
    };
    s.lists.uploads.push(upload.clone());
    changed(s, list);
    let (list, record, column) = (list.clone(), record.to_owned(), column.to_owned());
    upload::alone(s, files, move |s, end, tx| {
        if let Some(at) = s.lists.uploads.iter().position(|known| *known == upload) {
            s.lists.uploads.remove(at);
        }
        changed(s, &list);
        match end {
            Ok(files) => put(s, &list, &record, &column, files, tx),
            Err(error) => s.toast(format!("Could not add the file. {error}"), tx),
        }
    });
}

fn changed(s: &mut State, list: &Id) {
    if let Some(open) = s.lists.lists.get_mut(list) {
        open.version += 1;
    }
}

fn browse(s: &mut State, list: &Id, record: &str, column: &str, tx: &mut Tx) {
    let options = FileDialogOptions {
        title: "Attach file".into(),
        ..FileDialogOptions::default()
    };
    let _ = s;
    let (list, record, column) = (list.clone(), record.to_owned(), column.to_owned());
    tx.open_files(options, move |s: &mut State, answer, tx| match answer {
        Ok(Some(paths)) => {
            let files = paths.iter().map(|path| upload::of_path(path)).collect();
            add(s, &list, &record, &column, files, tx);
        }
        Ok(None) => {}
        Err(error) => s.toast(format!("The file picker did not open: {error}"), tx),
    });
}

/// The menu of a field: the files that it has, and where to get more.
pub fn menu(s: &mut State, list: &Id, record: &str, column: &str, anchor: &str, tx: &mut Tx) {
    let here = || (list.clone(), record.to_owned(), column.to_owned());
    let mut rows: Vec<Row> = Vec::new();
    for id in known(s, list, record, column) {
        let file = s.lists.files.get(&id).cloned();
        let label = file.as_ref().map_or("File", |file| file.label()).to_owned();
        let (list, record, column) = here();
        let more = move |_: &State| -> Vec<Row> {
            let opened = file.clone();
            let ((list, record, column), gone) =
                ((list.clone(), record.clone(), column.clone()), id.clone());
            vec![
                Item::plain("Open", move |s, tx| {
                    if let Some(file) = &opened {
                        crate::files::show(s, file, tx);
                    }
                })
                .into(),
                Item::plain("Remove file", move |s, tx| {
                    let mut files = known(s, &list, &record, &column);
                    files.retain(|file| *file != gone);
                    set_cell(s, &list, &record, &column, Some(Cell::Files(files)));
                    s.toast("File removed from field".to_owned(), tx);
                })
                .danger()
                .into(),
            ]
        };
        rows.push(Item::more(label, more).icon(Icon::File).into());
    }
    if !rows.is_empty() {
        rows.push(Row::Line);
    }
    rows.push(Row::Heading("Attach".into()));
    let ((list_id, row_id, name), near) = (here(), anchor.to_owned());
    rows.push(
        Item::new("Recent file", Icon::Clock, move |s, _| {
            recent(s, &list_id, &row_id, &name, &near);
        })
        .into(),
    );
    let (list_id, row_id, name) = here();
    rows.push(
        Item::new("Upload from your computer", Icon::Upload, move |s, tx| {
            browse(s, &list_id, &row_id, &name, tx);
        })
        .into(),
    );
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, anchor, Side::Bottom, Align::Start);
    menus::width(s, 280.0);
}

/// Shows the newest files of the user, to put one of them into the field.
fn recent(s: &mut State, list: &Id, record: &str, column: &str, anchor: &str) {
    let params = vec![
        ("user", s.store().me.to_string()),
        ("count", "12".to_owned()),
    ];
    let (list, record, column) = (list.clone(), record.to_owned(), column.to_owned());
    let anchor = anchor.to_owned();
    s.ask("files.list", params, move |s, answer, tx| {
        let found = match answer {
            Ok(mut found) => found["files"].take(),
            Err(error) => return s.toast(format!("Could not load your files. {error}"), tx),
        };
        let files = found.as_array().cloned().unwrap_or_default();
        let files = files
            .into_iter()
            .filter_map(|file| serde_json::from_value::<File>(file).ok());
        let mut rows: Vec<Row> = Vec::new();
        for file in files.filter(|file| file.mode != "list") {
            let id = file.id.clone();
            let (list, record, column) = (list.clone(), record.clone(), column.clone());
            let label = file.label().to_owned();
            s.lists.files.insert(id.clone(), file);
            let run = move |s: &mut State, tx: &mut Tx| {
                put(s, &list, &record, &column, vec![id.clone()], tx);
            };
            rows.push(Item::new(label, Icon::File, run).into());
        }
        if rows.is_empty() {
            return s.toast("You have no files yet".to_owned(), tx);
        }
        menus::show(s, rows, [0.0; 2], tx);
        menus::beside(s, anchor, Side::Bottom, Align::Start);
        menus::width(s, 280.0);
    });
}

/// Lets a field take files that the user drops on it.
pub fn drop_zone(place: El, spot: &Spot<'_>) -> El {
    let (list, record, column) = (
        spot.list.clone(),
        spot.record.to_owned(),
        spot.column.id.clone(),
    );
    place.on_drop_files(
        move |s: &mut State, paths: &[std::path::PathBuf], tx: &mut Tx| {
            let files = paths.iter().map(|path| upload::of_path(path)).collect();
            add(s, &list, &record, &column, files, tx);
        },
    )
}
