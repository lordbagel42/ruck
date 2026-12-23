//! Files that wait to be sent with a message, and files that are on their way.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use rune::{Cursor, El, FileDialogOptions, SurfaceFit, TextEdit, Tx, col, el, row, text};
use rustc_hash::FxHashMap;
use taut_slack::body::{self, Body};
use taut_slack::engine::{Cmd, Outgoing, Progress, Source};
use taut_slack::model::Extras;
use taut_slack::{Id, Ts, store};

use super::{Draft, Spot};
use crate::icons::Icon;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::{theme, ui};

/// Slack takes this many files in one message.
const MAX_FILES: usize = 10;

/// A file in the message box.
#[derive(Clone, Debug)]
pub struct Attached {
    pub id: u64,
    pub name: String,
    /// What a picture shows, for people who cannot see it.
    pub description: String,
    pub source: Source,
    /// What a voice message sounds like.
    pub clip: Option<super::clip::Info>,
    /// A picture of a video clip.
    pub still: Option<super::film::Still>,
}

impl Attached {
    /// The name, description and content.
    pub fn parts(&self) -> (String, String, Source) {
        let (name, description) = (self.name.clone(), self.description.clone());
        (name, description, self.source.clone())
    }

    pub fn extension(&self) -> String {
        let name = self.name.rsplit_once('.');
        name.map_or_else(String::new, |(_, extension)| extension.to_lowercase())
    }

    pub fn is_picture(&self) -> bool {
        matches!(
            self.extension().as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp"
        )
    }
}

/// A message with files that is being sent.
pub struct Upload {
    id: u64,
    spot: Spot,
    files: Vec<Attached>,
    extras: Extras,
    comment: Body,
    /// Also show the reply in the channel.
    broadcast: bool,
    /// The part that is sent, from 0 to 1.
    sent: f32,
    error: Option<String>,
}

/// What runs once files are uploaded, with their IDs.
type Then = Box<dyn FnOnce(&mut State, Result<Vec<Id>, String>, &mut Tx)>;

#[derive(Default)]
pub struct Ui {
    uploads: Vec<Upload>,
    /// Uploads that go somewhere else than into a message.
    alone: FxHashMap<u64, Then>,
    count: u64,
    /// The message box that files are over now.
    over: Option<Spot>,
    /// The file whose details the user changes.
    rename: Option<(Spot, u64)>,
    pub rename_text: TextEdit,
    description: TextEdit,
}

impl Ui {
    pub fn next(&mut self) -> u64 {
        self.count += 1;
        self.count
    }

    pub fn is_sending(&self) -> bool {
        !self.uploads.is_empty() || !self.alone.is_empty()
    }
}

/// Adds files to the message box.
pub fn attach(s: &mut State, spot: &Spot, sources: Vec<(String, Source)>, tx: &mut Tx) {
    let mut left_out = false;
    for (name, source) in sources {
        let name = s.plugins.upload_name(&name);
        let id = s.composer.upload.next();
        let files = &mut s.composer.draft_mut(spot).files;
        if files.len() >= MAX_FILES {
            left_out = true;
            break;
        }
        files.push(Attached {
            id,
            name,
            description: String::new(),
            source,
            clip: None,
            still: None,
        });
    }
    if left_out {
        s.toast(format!("You can send up to {MAX_FILES} files at once"), tx);
    }
    s.composer.upload.over = None;
    tx.focus(super::key(spot), false);
}

pub fn attach_paths(s: &mut State, spot: &Spot, paths: &[PathBuf], tx: &mut Tx) {
    let sources = paths.iter().map(|path| of_path(path));
    attach(s, spot, sources.collect(), tx);
}

/// A file on the disk with its name.
pub fn of_path(path: &Path) -> (String, Source) {
    let name = path.file_name().unwrap_or(path.as_os_str());
    (
        name.to_string_lossy().into_owned(),
        Source::Path(path.to_owned()),
    )
}

/// Uploads files without a message. Only the user sees them until something names them. Returns
/// the number of the upload.
pub fn alone(
    s: &mut State,
    files: Vec<(String, Source)>,
    then: impl FnOnce(&mut State, Result<Vec<Id>, String>, &mut Tx) + 'static,
) -> u64 {
    let files = files.into_iter().map(|(name, source)| {
        let name = s.plugins.upload_name(&name);
        (name, String::new(), source)
    });
    let files = files.collect();
    store_files(s, files, then)
}

/// The same for files that have their names already, each with a description.
pub fn store_files(
    s: &mut State,
    files: Vec<(String, String, Source)>,
    then: impl FnOnce(&mut State, Result<Vec<Id>, String>, &mut Tx) + 'static,
) -> u64 {
    let id = s.composer.upload.next();
    s.composer.upload.alone.insert(id, Box::new(then));
    let cmd = Cmd::Upload {
        id,
        channel: Id::default(),
        thread: None,
        broadcast: false,
        comment: Body::new(),
        files,
        extras: Extras::default(),
    };
    s.send(cmd);
    id
}

/// Adds a picture from the clipboard.
pub fn attach_picture(s: &mut State, spot: &Spot, png: &[u8], tx: &mut Tx) {
    let source = Source::Bytes(Arc::from(png));
    attach(s, spot, vec![("image.png".to_owned(), source)], tx);
}

/// A file that the app itself wrote.
pub fn made(s: &mut State, name: String, source: Source) -> Attached {
    let id = s.composer.upload.next();
    Attached {
        id,
        name,
        description: String::new(),
        source,
        clip: None,
        still: None,
    }
}

pub fn pick(spot: Spot, tx: &mut Tx) {
    let options = FileDialogOptions {
        title: "Upload files".into(),
        ..FileDialogOptions::default()
    };
    tx.open_files(options, move |s: &mut State, answer, tx| match answer {
        Ok(Some(paths)) => attach_paths(s, &spot, &paths, tx),
        Ok(None) => tx.focus(super::key(&spot), false),
        Err(error) => s.toast(format!("The file picker did not open: {error}"), tx),
    });
}

/// Sends files, with the text as their comment.
pub fn send(s: &mut State, spot: &Spot, draft: Draft, comment: Body) {
    let id = s.composer.upload.next();
    s.composer.upload.uploads.push(Upload {
        id,
        spot: spot.clone(),
        files: draft.files,
        extras: draft.extras,
        comment,
        broadcast: draft.broadcast,
        sent: 0.0,
        error: None,
    });
    start(s, id);
}

fn start(s: &mut State, id: u64) {
    let uploads = &mut s.composer.upload.uploads;
    let Some(upload) = uploads.iter_mut().find(|upload| upload.id == id) else {
        return;
    };
    upload.sent = 0.0;
    upload.error = None;
    let cmd = Cmd::Upload {
        id,
        channel: upload.spot.channel.clone(),
        thread: upload.spot.thread,
        comment: upload.comment.clone(),
        broadcast: upload.broadcast,
        files: upload.files.iter().map(Attached::parts).collect(),
        extras: upload.extras.clone(),
    };
    s.send(cmd);
}

pub fn progressed(s: &mut State, id: u64, progress: &Progress, tx: &mut Tx) {
    let end = match progress {
        Progress::Sent(_) => None,
        Progress::Done(files) => Some(Ok(files.clone())),
        Progress::Failed(error) => Some(Err(error.to_string())),
    };
    if let Some(end) = end
        && let Some(then) = s.composer.upload.alone.remove(&id)
    {
        return then(s, end, tx);
    }
    let uploads = &mut s.composer.upload.uploads;
    match progress {
        Progress::Done(_) => uploads.retain(|upload| upload.id != id),
        Progress::Sent(sent) => {
            if let Some(upload) = uploads.iter_mut().find(|upload| upload.id == id) {
                upload.sent = *sent;
            }
        }
        Progress::Failed(error) => {
            if let Some(upload) = uploads.iter_mut().find(|upload| upload.id == id) {
                upload.error = Some(error.to_string());
            }
        }
    }
}

/// Sends text as a message, with the files that wait in the box where there are any.
pub fn send_message(s: &mut State, spot: &Spot, text: String, content: Option<Body>, draft: Draft) {
    if draft.has_files() {
        let comment = content.unwrap_or_else(|| body::mrkdwn(&text));
        return send(s, spot, draft, comment);
    }
    let cmd = s.store_mut().send(Outgoing {
        channel: spot.channel.clone(),
        thread: spot.thread,
        text,
        body: content,
        broadcast: draft.broadcast,
        client_msg_id: store::client_msg_id(),
        without_preview: draft.without_preview,
        attachments: draft.extras.attachments,
    });
    s.send(cmd);
    crate::sounds::message(s, true);
}

/// The cards of files that are on their way, above the message box.
pub fn progress_view(s: &State, spot: &Spot) -> Vec<El> {
    let uploads = s.composer.upload.uploads.iter();
    uploads
        .filter(|upload| upload.spot == *spot)
        // Files that Slack has need no time.
        .filter(|upload| !upload.files.is_empty() || upload.error.is_some())
        .map(|upload| {
            let id = upload.id;
            let count = upload.files.len() + upload.extras.files.len();
            let name = match &upload.files[..] {
                [file] if count == 1 => file.name.clone(),
                _ => ui::count(count, "file"),
            };
            let failed = upload.error.is_some();
            let line = upload.error.clone().unwrap_or_else(|| {
                if upload.sent >= 0.99 {
                    "Finishing…".to_owned()
                } else {
                    format!("Uploading… {:.0}%", upload.sent * 100.0)
                }
            });
            let mut card = row()
                .key(format!("upload-{id}"))
                .role("status")
                .w_full()
                .h(56.0)
                .px(12.0)
                .gap(12.0)
                .center_y()
                .radius(12.0)
                .fill(theme::bg())
                .border(1.0, theme::border())
                .children(upload.files.first().map(|file| tile(s, file, 36.0)))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .gap(2.0)
                        .child(
                            text(name)
                                .font(theme::BODY_BOLD)
                                .color(theme::text())
                                .truncate(),
                        )
                        .child(
                            text(line)
                                .font(theme::LABEL)
                                .color(if failed {
                                    theme::danger()
                                } else {
                                    theme::muted()
                                })
                                .truncate(),
                        ),
                );
            if failed {
                card = card
                    .child(
                        ui::icon_button("upload-retry", "Try again", Icon::Retry)
                            .on_press(move |s: &mut State, _: &mut Tx| start(s, id)),
                    )
                    .child(
                        ui::icon_button("upload-discard", "Discard", Icon::Close).on_press(
                            move |s: &mut State, _: &mut Tx| {
                                s.composer.upload.uploads.retain(|upload| upload.id != id);
                            },
                        ),
                    );
            } else {
                card = card.child(
                    el().w(120.0)
                        .h(4.0)
                        .radius(2.0)
                        .fill(theme::surface())
                        .child(
                            el().w((120.0 * upload.sent).max(4.0))
                                .h(4.0)
                                .radius(2.0)
                                .fill(theme::link()),
                        ),
                );
            }
            card
        })
        .collect()
}

/// Puts a cross on something in the message box.
pub fn frame(
    key: String,
    name: &str,
    card: El,
    remove: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let cross = el()
        .key("remove")
        .role("button")
        .label(format!("Remove {name}"))
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .pin(None, Some(-6.0), Some(-6.0), None)
        .size(22.0, 22.0)
        .center()
        .radius(11.0)
        .fill(theme::bg())
        .border(1.0, theme::edge())
        .group_opacity(0.0, 1.0)
        .child(Icon::Close.el(12.0, theme::text()))
        .on_press(remove);
    el().key(key)
        .label(name.to_owned())
        .hover_group()
        .child(card)
        .child(cross)
}

/// What goes with the text of the message box, with a cross on each.
pub fn files_view(s: &State, spot: &Spot, draft: &Draft) -> El {
    row()
        .key("files")
        .w_full()
        .px(8.0)
        .pt(8.0)
        .pb(4.0)
        .gap(12.0)
        .flex_wrap()
        .children(draft.files.iter().map(|file| {
            let id = file.id;
            let (remove, rename) = (spot.clone(), spot.clone());
            let card = if file.is_picture() || file.still.is_some() {
                tile(s, file, 62.0)
            } else if let Some(clip) = &file.clip {
                row()
                    .h(62.0)
                    .px(12.0)
                    .center_y()
                    .radius(12.0)
                    .fill(theme::bg())
                    .border(1.0, theme::border())
                    .child(super::clip::card(clip))
            } else {
                row()
                    .h(62.0)
                    .w(260.0)
                    .px(12.0)
                    .gap(12.0)
                    .center_y()
                    .radius(12.0)
                    .fill(theme::bg())
                    .border(1.0, theme::border())
                    .child(tile(s, file, 36.0))
                    .child(
                        col()
                            .shrink()
                            .child(
                                text(file.name.clone())
                                    .font(theme::BODY_BOLD)
                                    .color(theme::text())
                                    .truncate(),
                            )
                            .child(
                                text(kind(&file.extension()))
                                    .font(theme::LABEL)
                                    .color(theme::muted())
                                    .truncate(),
                            ),
                    )
            };
            let name = file.name.clone();
            let gone = move |s: &mut State, _: &mut Tx| {
                let draft = s.composer.draft_mut(&remove);
                draft.files.retain(|file| file.id != id);
            };
            frame(format!("file-{id}"), &name, card, gone)
                .role("button")
                .label(format!("Edit details of {name}"))
                .help(name)
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State, _: &mut Tx| open_rename(s, &rename, id))
        }))
        .children(super::extras::view(s, spot, &draft.extras))
}

pub fn kind(extension: &str) -> String {
    match extension {
        "" => "File".into(),
        "zip" | "gz" | "tar" | "7z" => "Archive".into(),
        "txt" | "log" => "Plain text".into(),
        "md" => "Markdown".into(),
        "mp4" | "mov" | "webm" | "mkv" => "Video".into(),
        "mp3" | "wav" | "ogg" | "m4a" | "flac" => "Audio".into(),
        other => other.to_uppercase(),
    }
}

pub fn tile(s: &State, file: &Attached, size: f32) -> El {
    let square = el()
        .size(size, size)
        .radius(if size > 40.0 { 12.0 } else { 4.0 })
        .center()
        .border(1.0, theme::border());
    if let Some(still) = &file.still {
        let sign = el()
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .center()
            .child(Icon::Play.el(size * 0.35, theme::WHITE));
        return square
            .clip_rounded(12.0)
            .child(still.el(size, 1.0))
            .child(sign);
    }
    let picture = file
        .is_picture()
        .then(|| s.pictures.local(file.id, &file.source))
        .flatten();
    match picture {
        Some(image) => square.pixels_fit(image.pixels(), SurfaceFit::Fill),
        None => square
            .fill(theme::accent())
            .child(Icon::File.el(size * 0.55, theme::text())),
    }
}

// ---- file name ----

fn open_rename(s: &mut State, spot: &Spot, id: u64) {
    let files = &s.composer.draft_mut(spot).files;
    let Some(file) = files.iter().find(|file| file.id == id) else {
        return;
    };
    let mut edit = TextEdit::new(file.name.clone());
    // The extension stays when the user types.
    let stem = file.name.rfind('.').unwrap_or(file.name.len());
    edit.set_selection(0, stem);
    s.composer.upload.description = TextEdit::new(file.description.clone());
    s.composer.upload.rename_text = edit;
    s.composer.upload.rename = Some((spot.clone(), id));
    overlay::push(s, Overlay::FileName);
}

pub fn rename_view(s: &State) -> El {
    let ui = &s.composer.upload;
    let spot = ui.rename.as_ref().map(|(spot, _)| spot);
    let id = ui.rename.as_ref().map(|(_, id)| *id);
    let draft = spot.and_then(|spot| s.composer.drafts.get(spot));
    let file = draft.and_then(|draft| draft.files.iter().find(|file| Some(file.id) == id));
    let preview = file.filter(|file| file.is_picture()).and_then(|file| {
        let image = s.pictures.local(file.id, &file.source)?;
        Some(
            el().w_full()
                .h(260.0)
                .radius(8.0)
                .fill(theme::raised())
                .pixels_fit(image.pixels(), SurfaceFit::Fit),
        )
    });
    let save = |s: &mut State, tx: &mut Tx| {
        overlay::close(s, tx);
        let name = s.composer.upload.rename_text.text.trim().to_owned();
        let description = s.composer.upload.description.text.trim().to_owned();
        if let Some((spot, id)) = s.composer.upload.rename.take() {
            let files = &mut s.composer.draft_mut(&spot).files;
            if let Some(file) = files.iter_mut().find(|file| file.id == id) {
                if !name.is_empty() {
                    file.name = name;
                }
                file.description = description;
            }
            tx.focus(super::key(&spot), false);
        }
    };
    let field = ui::labeled_field(
        "file-name",
        "File name",
        "",
        &ui.rename_text,
        |s: &mut State| Some(&mut s.composer.upload.rename_text),
    );
    let describe = file.is_some_and(Attached::is_picture).then(|| {
        ui::labeled_field(
            "file-description",
            "Description (alt text)",
            "Say what the picture shows",
            &ui.description,
            |s: &mut State| Some(&mut s.composer.upload.description),
        )
    });
    ui::modal(
        "file-name-dialog",
        "Edit file details",
        520.0,
        preview.into_iter().chain([field]).chain(describe).collect(),
        vec![
            ui::button("file-cancel", "Cancel", ui::Look::Plain).on_press(overlay::close),
            ui::button("file-save", "Save", ui::Look::Primary)
                .default_button()
                .on_press(save),
        ],
        overlay::close,
    )
}

/// Lets the user drop files on a conversation or thread, and says so while files are over it.
pub fn drop_zone(s: &State, area: El, channel: &Id, thread: Option<Ts>) -> El {
    let spot = Spot::new(s, channel, thread);
    let over = s.composer.upload.over.as_ref() == Some(&spot);
    let (entered, dropped) = (spot.clone(), spot);
    let area = area
        .on_drop_hover_within(move |s: &mut State, on, _: &mut Tx| {
            let ui = &mut s.composer.upload;
            if on {
                ui.over = Some(entered.clone());
            } else if ui.over.as_ref() == Some(&entered) {
                ui.over = None;
            }
        })
        .on_drop_files(move |s: &mut State, paths: &[PathBuf], tx: &mut Tx| {
            attach_paths(s, &dropped, paths, tx);
        });
    if !over {
        return area;
    }
    let name = s.channel_name(channel);
    let to = match s.store().channel(channel) {
        _ if thread.is_some() => "this thread".to_owned(),
        Some(channel) if channel.is_dm() => name.to_string(),
        _ => format!("#{name}"),
    };
    area.child(
        col()
            .key("drop")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .center()
            .gap(12.0)
            .fill(theme::bg().alpha(0.92))
            .inert()
            .child(Icon::Paperclip.el(40.0, theme::link()))
            .child(
                text(format!("Upload to {to}"))
                    .font(theme::HEADING)
                    .color(theme::text()),
            ),
    )
}
