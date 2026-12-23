//! Pictures and files that the user puts into a canvas.

use std::path::PathBuf;
use std::sync::Arc;

use rune::{ClipboardContent, El, FileDialogOptions, Tx, col, el, row, text};
use taut_slack::Id;
use taut_slack::canvas::Kind;
use taut_slack::engine::Source;
use taut_slack::model::File;

use super::doc::Part;
use super::{Spot, changed, keys, touched};
use crate::composer::upload;
use crate::icons::Icon;
use crate::state::State;
use crate::{theme, ui};

/// Opens the system's window for files.
pub fn pick(spot: &Spot, tx: &mut Tx) {
    let options = FileDialogOptions {
        title: "Add to the canvas".into(),
        ..FileDialogOptions::default()
    };
    let spot = spot.clone();
    tx.open_files(options, move |s: &mut State, answer, tx| match answer {
        Ok(Some(paths)) => insert(s, &spot, of_paths(&paths), tx),
        Ok(None) => tx.focus(spot.key(), false),
        Err(error) => s.toast(format!("The file picker did not open: {error}"), tx),
    });
}

fn of_paths(paths: &[PathBuf]) -> Vec<(String, Source)> {
    paths.iter().map(|path| upload::of_path(path)).collect()
}

/// Takes files and pictures from the clipboard.
pub fn paste(s: &mut State, spot: &Spot, content: &ClipboardContent, tx: &mut Tx) -> bool {
    let files = match content.image() {
        _ if !content.files().is_empty() => of_paths(content.files()),
        Some(image) if content.text().trim().is_empty() => {
            let source = Source::Bytes(Arc::from(image.png()));
            vec![("image.png".to_owned(), source)]
        }
        _ => return false,
    };
    insert(s, spot, files, tx);
    true
}

/// Lets the user drop files on the canvas. They go below the part with the caret, or to the end.
pub fn drop_zone(s: &State, area: El, id: &Id) -> El {
    let (entered, dropped) = (id.clone(), id.clone());
    let over = s.canvas.over.as_ref() == Some(id);
    let area = area
        .on_drop_hover_within(move |s: &mut State, on, _: &mut Tx| {
            if on {
                s.canvas.over = Some(entered.clone());
            } else if s.canvas.over.as_ref() == Some(&entered) {
                s.canvas.over = None;
            }
        })
        .on_drop_files(move |s: &mut State, paths: &[PathBuf], tx: &mut Tx| {
            s.canvas.over = None;
            let last = s.canvas.last.clone().filter(|spot| spot.canvas == dropped);
            let end = || {
                let part = s.canvas.docs.get(&dropped)?.parts.last()?;
                Some(Spot::new(&dropped, part.key))
            };
            if let Some(spot) = last.or_else(end) {
                insert(s, &spot, of_paths(paths), tx);
            }
        });
    if !over {
        return area;
    }
    area.child(
        col()
            .key("canvas-drop")
            .pin(Some(8.0), Some(8.0), Some(8.0), Some(8.0))
            .center()
            .gap(12.0)
            .radius(12.0)
            .border(2.0, theme::link())
            .fill(theme::bg().alpha(0.92))
            .inert()
            .child(Icon::Files.el(40.0, theme::link()))
            .child(
                text("Add to the canvas")
                    .font(theme::TITLE)
                    .color(theme::text()),
            ),
    )
}

/// Uploads files and puts them below a part.
pub fn insert(s: &mut State, spot: &Spot, files: Vec<(String, Source)>, tx: &mut Tx) {
    if files.is_empty() {
        return;
    }
    let id = spot.canvas.clone();
    if let Some(doc) = s.canvas.docs.get_mut(&id) {
        doc.remember();
    }
    let mut below = spot.part;
    for (name, source) in files {
        let made = keys::with(s, &id, |s, doc| {
            let at = doc.at(below)?;
            let blank = doc.parts[at].is_blank();
            let key = doc.insert(s, at + 1, Kind::File(Id::default()), Vec::new());
            doc.parts[at + 1].uploads = Some(name.clone());
            if blank {
                doc.remove(at);
            }
            Some(key)
        });
        let Some(part) = made.flatten() else { return };
        below = part;
        let place = Spot::new(&id, part);
        upload::alone(s, vec![(name, source)], move |s, end, tx| {
            match end.map(|files| files.into_iter().next()) {
                Ok(Some(file)) => learn(s, place, file),
                Ok(None) => gone(s, &place, "Slack gave no file", tx),
                Err(error) => gone(s, &place, &error, tx),
            }
        });
    }
    // The text goes on below them.
    let next = keys::with(s, &id, |s, doc| {
        let at = doc.at(below)?;
        match doc.parts.get(at + 1).filter(|part| part.has_text()) {
            Some(part) => Some(part.key),
            None => Some(doc.insert(s, at + 1, Kind::Text, Vec::new())),
        }
    });
    if let Some(next) = next.flatten() {
        keys::go(s, &Spot::new(&id, next), 0, tx);
    }
}

/// Asks what Slack knows about a new file. The canvas names it by its address.
fn learn(s: &mut State, place: Spot, file: Id) {
    let params = vec![("file", file.to_string())];
    s.ask("files.info", params, move |s, answer, tx| {
        let about = answer.and_then(|answer| {
            serde_json::from_value::<File>(answer["file"].clone())
                .map_err(|error| error.to_string())
        });
        let about = match about {
            Ok(about) => about,
            Err(error) => return gone(s, &place, &error, tx),
        };
        let Some(doc) = s.canvas.docs.get_mut(&place.canvas) else {
            return;
        };
        doc.files.push(about);
        if let Some(part) = doc.part_mut(place.part) {
            part.kind = Kind::File(file);
            part.uploads = None;
            touched(s, &place.canvas, tx);
        }
    });
}

fn gone(s: &mut State, place: &Spot, error: &str, tx: &mut Tx) {
    let doc = s.canvas.docs.get_mut(&place.canvas);
    if let Some(doc) = doc
        && let Some(at) = doc.at(place.part)
    {
        doc.remove(at);
        changed(s, place, tx);
    }
    s.toast(format!("Could not add the file. {error}"), tx);
}

/// What shows in place of a file that is not here.
pub fn waiting(part: &Part) -> El {
    let Some(name) = &part.uploads else {
        return ui::notice(Icon::File, "This file did not load", "");
    };
    row()
        .role("status")
        .w_full()
        .h(56.0)
        .px(12.0)
        .gap(12.0)
        .center_y()
        .radius(12.0)
        .border(1.0, theme::border())
        .child(Icon::File.el(24.0, theme::muted()))
        .child(
            text(format!("Uploading {name}…"))
                .font(theme::BODY)
                .color(theme::muted())
                .shrink()
                .truncate(),
        )
        .child(el().grow(1.0))
}
