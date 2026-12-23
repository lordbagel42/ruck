//! The field for files in a window of an app, such as the form of a workflow.

use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use rune::{ClipboardContent, El, FileDialogOptions, Tx, col, el, row, text};
use serde_json::{Value, json};
use taut_slack::Id;
use taut_slack::body::Control;
use taut_slack::engine::Source;

use super::{Owner, PREVIEW};
use crate::composer::upload::{self, Attached};
use crate::icons::Icon;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::ui::{self, Look};
use crate::{theme, workflows};

const MOST: u64 = 10;
const PRIVACY: &str =
    "The people who can edit this automation will also have access to any files shared here";

/// A file in a field. It has no ID until Slack has it.
pub struct Held {
    file: Attached,
    id: Option<Id>,
}

/// The window that takes files for a field.
pub struct Ask {
    key: String,
    control: Control,
    over: bool,
    wrong: Option<String>,
}

fn most(control: &Control) -> usize {
    control.json["max_files"].as_u64().unwrap_or(MOST) as usize
}

/// The answer as Slack writes it.
pub fn value(s: &State, key: &str) -> Value {
    let held = s.blocks.files.get(key).into_iter().flatten();
    let files = held.filter_map(|held| Some(json!({"id": held.id.as_ref()?})));
    json!({"type": "file_input", "files": files.collect::<Vec<_>>()})
}

/// Whether a file of this window is on its way.
pub fn is_busy(s: &State, view: &str) -> bool {
    let start = format!("app/{view}/");
    let mut fields = s.blocks.files.iter();
    fields.any(|(key, held)| key.starts_with(&start) && held.iter().any(|held| held.id.is_none()))
}

/// Why a field does not take these files.
fn refuse(control: &Control, held: usize, names: &[String]) -> Option<String> {
    let kinds = control.json["filetypes"].as_array();
    let fits = |name: &String| {
        let end = name.rsplit('.').next().unwrap_or_default().to_lowercase();
        kinds.is_none_or(|kinds| kinds.is_empty() || kinds.iter().any(|kind| *kind == *end))
    };
    let most = most(control);
    if !names.iter().any(fits) {
        Some("The file type you attempted to upload is not supported".to_owned())
    } else if names.iter().filter(|name| fits(name)).count() + held > most {
        Some(format!(
            "You have selected too many files. The limit is {most}."
        ))
    } else {
        None
    }
}

/// Starts to upload files, and closes the window that asked for them.
fn take(s: &mut State, sources: Vec<(String, Source)>, tx: &mut Tx) {
    let Some(ask) = &mut s.blocks.ask else { return };
    ask.over = false;
    let names: Vec<String> = sources.iter().map(|(name, _)| name.clone()).collect();
    let held = s.blocks.files.get(&ask.key).map_or(0, Vec::len);
    ask.wrong = refuse(&ask.control, held, &names);
    if ask.wrong.is_some() || sources.is_empty() {
        return;
    }
    let (key, control) = (ask.key.clone(), ask.control.clone());
    s.blocks.ask = None;
    overlay::close(s, tx);
    s.blocks.file_errors.remove(&key);
    for (name, source) in sources {
        // One of these can be of a kind that the field does not take.
        if refuse(&control, 0, std::slice::from_ref(&name)).is_some() {
            continue;
        }
        let file = upload::made(s, name.clone(), source.clone());
        let number = file.id;
        let held = s.blocks.files.entry(key.clone()).or_default();
        held.push(Held { file, id: None });
        let key = key.clone();
        upload::alone(s, vec![(name.clone(), source)], move |s, end, _| {
            let Some(held) = s.blocks.files.get_mut(&key) else {
                return;
            };
            match end.ok().and_then(|ids| ids.into_iter().next()) {
                Some(id) => {
                    if let Some(held) = held.iter_mut().find(|held| held.file.id == number) {
                        held.id = Some(id);
                    }
                }
                None => {
                    held.retain(|held| held.file.id != number);
                    let words = format!(
                        "There was a problem uploading the file {name}. Please try again in a few minutes."
                    );
                    s.blocks.file_errors.insert(key, words);
                }
            }
            s.blocks.version += 1;
        });
    }
    s.blocks.version += 1;
}

pub fn take_paths<P: AsRef<Path>>(s: &mut State, paths: &[P], tx: &mut Tx) {
    let sources = paths.iter().map(|path| upload::of_path(path.as_ref()));
    take(s, sources.collect(), tx);
}

/// The files of the field, and the button that asks for more.
pub(super) fn field(s: &State, owner: &Rc<Owner>, control: &Control) -> El {
    let key = owner.key(control);
    let held = s.blocks.files.get(&key).into_iter().flatten();
    let lines = held.map(|held| {
        let (key, number) = (key.clone(), held.file.id);
        let busy = held.id.is_none();
        let name = held.file.name.clone();
        let cross = ui::icon_button(format!("file-drop-{number}"), "Remove", Icon::Close);
        row()
            .key(format!("held-{number}"))
            .w_full()
            .h(56.0)
            .pl(12.0)
            .pr(8.0)
            .gap(12.0)
            .center_y()
            .radius(8.0)
            .border(1.0, theme::border())
            .child(upload::tile(s, &held.file, 36.0))
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .child(workflows::words(&name, theme::BODY_BOLD, theme::text()))
                    .child(workflows::words(
                        &if busy {
                            "Uploading…".to_owned()
                        } else {
                            upload::kind(&held.file.extension())
                        },
                        theme::LABEL,
                        theme::muted(),
                    )),
            )
            .children(busy.then(|| ui::spinner(18.0, theme::link())))
            .child(cross.on_press(move |s: &mut State| {
                if let Some(held) = s.blocks.files.get_mut(&key) {
                    held.retain(|held| held.file.id != number);
                }
                s.blocks.file_errors.remove(&key);
                s.blocks.version += 1;
            }))
    });
    let lines: Vec<El> = lines.collect();
    let error = s.blocks.file_errors.get(&key).map(|error| {
        text(error.clone())
            .role("alert")
            .font(theme::LABEL)
            .color(theme::danger())
            .w_full()
            .wrap()
    });
    let button = upload_button(key.clone()).help(PRIVACY).help_above();
    // The preview of a form has no owner that could take a file.
    let is_preview = matches!(&**owner, Owner::View { id, .. } if id.starts_with(PREVIEW));
    let button = if is_preview {
        button
    } else {
        let control = control.clone();
        button.on_press(move |s: &mut State, tx: &mut Tx| {
            s.blocks.ask = Some(Ask {
                key: key.clone(),
                control: control.clone(),
                over: false,
                wrong: None,
            });
            tx.instant();
            overlay::push(s, Overlay::AppFiles);
        })
    };
    col()
        .w_full()
        .gap(8.0)
        .items_start()
        .children(lines)
        .children(error)
        .child(button)
}

fn upload_button(key: String) -> El {
    ui::button(key, "", Look::Plain)
        .label("Upload File")
        .gap(6.0)
        .child(Icon::Upload.el(18.0, theme::text()))
        .child(
            text("Upload File")
                .font(theme::BODY_BOLD)
                .color(theme::text()),
        )
}

fn choose(s: &mut State, tx: &mut Tx) {
    let Some(ask) = &s.blocks.ask else { return };
    let kinds = ask.control.json["filetypes"].as_array();
    let kinds = kinds.into_iter().flatten().filter_map(Value::as_str);
    let kinds: Vec<String> = kinds.map(str::to_owned).collect();
    let options = FileDialogOptions {
        title: "Upload File".into(),
        filters: if kinds.is_empty() {
            Vec::new()
        } else {
            vec![("Files".into(), kinds)]
        },
        ..FileDialogOptions::default()
    };
    tx.open_files(options, |s: &mut State, answer, tx| match answer {
        Ok(Some(paths)) => take_paths(s, &paths, tx),
        Ok(None) => {}
        Err(error) => s.toast(format!("The file picker did not open: {error}"), tx),
    });
}

fn paste(s: &mut State, content: &ClipboardContent, tx: &mut Tx) {
    if !content.files().is_empty() {
        take_paths(s, content.files(), tx);
    } else if let Some(picture) = content.image() {
        let source = Source::Bytes(Arc::from(picture.png()));
        take(s, vec![("image.png".to_owned(), source)], tx);
    }
}

/// The window that takes files, by a drop, from the clipboard or from the disk.
pub fn view(s: &State) -> El {
    let Some(ask) = &s.blocks.ask else {
        return el();
    };
    let close = |s: &mut State, tx: &mut Tx| {
        s.blocks.ask = None;
        overlay::close(s, tx);
    };
    let words = |words: &str| {
        text(words.to_owned())
            .font(theme::BODY)
            .color(theme::body())
            .align(rune::Align::Center)
            .max_w(420.0)
            .wrap()
    };
    let content = match &ask.wrong {
        _ if ask.over => vec![words("Drop to upload").font(theme::BODY_BOLD)],
        Some(wrong) => vec![
            words(wrong),
            ui::button("file-again", "Try Another File", Look::Plain).on_press(|s: &mut State| {
                if let Some(ask) = &mut s.blocks.ask {
                    ask.wrong = None;
                }
            }),
        ],
        None => vec![
            words("Paste or drag a file here, or"),
            upload_button("file-choose".into()).on_press(choose),
        ],
    };
    let disc = el()
        .size(188.0, 188.0)
        .radius(94.0)
        .center()
        .fill(if ask.over {
            theme::link_wash()
        } else {
            theme::surface()
        })
        .child(Icon::CloudUp.el(80.0, theme::link()));
    let zone = col()
        .key("file-zone")
        .w_full()
        .h(356.0)
        .center()
        .gap(16.0)
        .radius(12.0)
        .border(
            1.0,
            if ask.over {
                theme::link()
            } else {
                theme::edge()
            },
        )
        .border_dash(4.0, 3.0)
        .child(disc)
        .children(content)
        .on_drop_hover_within(|s: &mut State, on, _: &mut Tx| {
            if let Some(ask) = &mut s.blocks.ask {
                ask.over = on;
            }
        })
        .on_drop_files(|s: &mut State, paths: &[std::path::PathBuf], tx: &mut Tx| {
            take_paths(s, paths, tx);
        });
    ui::modal(
        "file-window",
        "Add file",
        720.0,
        vec![zone],
        Vec::new(),
        close,
    )
    .on_paste_content(paste)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_field_takes_its_kinds_and_not_too_many() {
        let control = |json: Value| Control {
            block: "b".into(),
            json,
            quiet: true,
        };
        let names = |names: &[&str]| {
            names
                .iter()
                .map(|name| (*name).to_owned())
                .collect::<Vec<_>>()
        };
        let pictures = control(json!({"type": "file_input", "max_files": 2, "filetypes": ["png"]}));
        assert!(refuse(&pictures, 0, &names(&["a.PNG", "b.png"])).is_none());
        assert!(refuse(&pictures, 1, &names(&["a.png", "b.png"])).is_some());
        assert!(refuse(&pictures, 0, &names(&["a.pdf"])).is_some());
        // A file that does not fit does not count.
        assert!(refuse(&pictures, 1, &names(&["a.png", "b.pdf"])).is_none());
        let any = control(json!({"type": "file_input"}));
        assert!(refuse(&any, 0, &names(&["Makefile"])).is_none());
    }
}
