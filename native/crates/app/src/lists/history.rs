//! The versions of a list, in the side pane. The version that the user picks shows in place of
//! the list, with what a restore would change marked.

use std::rc::Rc;

use rune::{El, Tx, col, el, row, text};
use rustc_hash::FxHashSet;
use serde_json::Value;
use taut_slack::lists::List;
use taut_slack::{Id, Ts};

use super::{Open, load, open_page, refresh};
use crate::documents::history::{self, Entry};
use crate::icons::Icon;
use crate::overlay::{self, Confirm, Overlay};
use crate::state::{Pane, State};
use crate::theme;
use crate::ui::{self, Look};

#[derive(Default)]
pub struct Ui {
    list: Id,
    /// Nothing until the first ones are here.
    versions: Option<Result<Vec<Version>, String>>,
    /// Where the older ones start.
    next: String,
    loading: bool,
    /// The list changed while its versions loaded.
    stale: bool,
    /// The version that the user picked. Without one, it is the newest.
    chosen: Option<Ts>,
    /// Why the picked version did not open.
    failed: Option<String>,
    /// What a restore would do.
    preview: Preview,
}

#[derive(Clone)]
struct Version {
    author: Id,
    /// The last change in it. Slack knows a version by this time.
    at: Ts,
}

#[derive(Default)]
struct Preview {
    token: String,
    /// The changes in words: what happens, and to what.
    lines: Vec<(Icon, &'static str, Vec<String>)>,
    /// Slack counts the changes for the question.
    asking: bool,
    busy: bool,
    error: Option<String>,
}

/// An old version in place of a list.
#[derive(Default)]
pub struct Past {
    /// The list as it is now. While the newest version shows, it is in its usual place.
    live: Option<List>,
    cells: FxHashSet<(String, String)>,
    rows: FxHashSet<String>,
    columns: FxHashSet<String>,
    pub title: bool,
    pub about: bool,
}

impl Past {
    fn new(changes: &Value) -> Self {
        let mut out = Self::default();
        for change in changes.as_array().into_iter().flatten() {
            let id = |name: &str| change[name].as_str().unwrap_or_default().to_owned();
            match change["entity_type"].as_str() {
                Some("cell") => {
                    out.cells.insert((id("row_id"), id("column_id")));
                }
                Some("row") => {
                    out.rows.insert(id("row_id"));
                }
                Some("column") => {
                    out.columns.insert(id("column_id"));
                }
                Some("list") => match change["action_subtype"].as_str() {
                    Some("list_title_updated") => out.title = true,
                    Some("list_description_updated") => out.about = true,
                    _ => {}
                },
                _ => {}
            }
        }
        out
    }

    pub fn has_cell(&self, record: &str, column: &str) -> bool {
        self.rows.contains(record)
            || self
                .cells
                .iter()
                .any(|(row, name)| row == record && name == column)
    }

    pub fn has_row(&self, record: &str) -> bool {
        self.rows.contains(record) || self.cells.iter().any(|(row, _)| row == record)
    }

    pub fn has_column(&self, column: &str) -> bool {
        self.columns.contains(column)
    }
}

impl Open {
    /// The list as it is now, also while an old version shows.
    pub fn live(&mut self) -> &mut List {
        let past = self.past.as_mut().and_then(|past| past.live.as_mut());
        past.unwrap_or(&mut self.list)
    }

    /// Puts the list as it is now back in its place.
    fn come_back(&mut self) {
        if let Some(live) = self.past.as_mut().and_then(|past| past.live.take()) {
            self.list = live;
        }
    }
}

// ---- opening ----

/// Opens the versions next to the list, or closes them where they are open.
pub fn open(s: &mut State, id: &Id, tx: &mut Tx) {
    if s.side_pane() == Some(&Pane::Versions(id.clone())) {
        return ask_to_leave(s, tx);
    }
    if !s.in_split && s.side_pane() == Some(&Pane::List(id.clone())) {
        open_page(s, id, tx);
    }
    begin(s, id);
    s.open_pane(Some(Pane::Versions(id.clone())), tx);
}

fn begin(s: &mut State, id: &Id) {
    super::about::show_archive(s, id, false);
    s.lists.history = Ui {
        list: id.clone(),
        ..Ui::default()
    };
    if let Some(open) = s.lists.lists.get_mut(id) {
        open.search = None;
        open.at = None;
        open.past = Some(Past::default());
    }
    refresh(s, id);
    fetch(s, false);
}

/// Asks for versions: the newest, or the ones after those that are here.
fn fetch(s: &mut State, older: bool) {
    let ui = &mut s.lists.history;
    if ui.loading {
        ui.stale |= !older;
        return;
    }
    ui.loading = true;
    ui.stale = false;
    let id = ui.list.clone();
    let mut params = vec![("list_id", id.to_string()), ("limit", "30".to_owned())];
    if older {
        params.push(("cursor", ui.next.clone()));
    }
    s.ask("lists.history.list", params, move |s, answer, _| {
        let ui = &mut s.lists.history;
        if ui.list != id {
            return;
        }
        ui.loading = false;
        match answer {
            Ok(found) => {
                let versions = found["versions"].as_array().into_iter().flatten();
                let versions = versions.filter_map(|version| {
                    let at = &version["window_end"];
                    let at = at.as_u64().or_else(|| at.as_f64().map(|at| at as u64))?;
                    Some(Version {
                        author: Id::new(version["author"].as_str().unwrap_or_default()),
                        at: Ts(at),
                    })
                });
                let next = &found["response_metadata"]["next_cursor"];
                ui.next = next.as_str().unwrap_or_default().to_owned();
                match &mut ui.versions {
                    Some(Ok(known)) if older => known.extend(versions),
                    known => *known = Some(Ok(versions.collect())),
                }
            }
            // What is here stays.
            Err(error) => {
                ui.next.clear();
                ui.versions.get_or_insert(Err(error));
            }
        }
        if ui.stale {
            fetch(s, false);
        }
    });
}

/// The list changed at Slack, so it has a new version.
pub fn changed(s: &mut State, id: &Id) {
    if s.lists.history.list == *id && shows(s, id) {
        fetch(s, false);
        if let Some(at) = s.lists.history.chosen {
            show(s, id, at);
        }
    }
}

fn shows(s: &State, id: &Id) -> bool {
    let is_here = |pane: &Pane| matches!(pane, Pane::Versions(shown) if shown == id);
    s.pane.as_ref().is_some_and(is_here) || s.split.last().is_some_and(is_here)
}

/// Follows the pane: a list whose versions closed shows as it is now. Returns whether anything
/// changed.
pub fn tick(s: &mut State) -> bool {
    let id = s.lists.history.list.clone();
    if !id.is_empty() && shows(s, &id) {
        return false;
    }
    let came = match s.side_pane() {
        // The way back led to the versions again.
        Some(Pane::Versions(id)) if s.lists.lists.contains_key(id) => Some(id.clone()),
        _ => None,
    };
    if id.is_empty() && came.is_none() {
        return false;
    }
    s.lists.history = Ui::default();
    if let Some(open) = s.lists.lists.get_mut(&id) {
        open.come_back();
        open.past = None;
    }
    refresh(s, &id);
    if let Some(id) = came {
        begin(s, &id);
    }
    true
}

fn choose(s: &mut State, at: Ts, is_current: bool) {
    let id = s.lists.history.list.clone();
    let ui = &mut s.lists.history;
    ui.failed = None;
    ui.chosen = (!is_current).then_some(at);
    if !is_current {
        return show(s, &id, at);
    }
    if let Some(open) = s.lists.lists.get_mut(&id) {
        open.come_back();
        open.past = Some(Past::default());
    }
    refresh(s, &id);
}

/// Loads an old version and puts it in the place of the list.
fn show(s: &mut State, id: &Id, at: Ts) {
    let params = vec![("list_id", id.to_string()), ("timestamp", at.0.to_string())];
    let id = id.clone();
    s.ask("lists.history.load", params, move |s, answer, tx| {
        if s.lists.history.list != id || s.lists.history.chosen != Some(at) {
            return;
        }
        let answer = answer.and_then(|found| {
            let old = List::from_json(&found["list"]);
            Ok((old.ok_or("Slack sent something else")?, found))
        });
        let (mut old, found) = match answer {
            Ok(answer) => answer,
            Err(error) => {
                s.lists.history.failed = Some(error);
                s.toast("Failed to load list history version".to_owned(), tx);
                return;
            }
        };
        s.lists.history.failed = None;
        old.set_records(&found["list"]["list_records"]);
        let changes = &found["edited_entities_vs_current"];
        // A restore would delete these, so they exist only now.
        let gone = |kind: &str, name: &str| -> Vec<String> {
            let changes = changes.as_array().into_iter().flatten();
            let gone =
                changes.filter(|one| one["entity_type"] == kind && one["action"] == "delete");
            gone.filter_map(|one| one[name].as_str().map(str::to_owned))
                .collect()
        };
        let Some(open) = s.lists.lists.get_mut(&id) else {
            return;
        };
        open.come_back();
        old.add_newer(
            &open.list,
            &gone("row", "row_id"),
            &gone("column", "column_id"),
        );
        let live = std::mem::replace(&mut open.list, old);
        open.past = Some(Past {
            live: Some(live),
            ..Past::new(changes)
        });
        refresh(s, &id);
    });
}

// ---- leaving ----

/// Whether Escape would close the versions of a list. It asks first.
pub fn on_escape(s: &mut State, tx: &mut Tx) -> bool {
    let id = s.lists.history.list.clone();
    let is_here = !id.is_empty() && s.side_pane() == Some(&Pane::Versions(id));
    if is_here {
        ask_to_leave(s, tx);
    }
    is_here
}

fn ask_to_leave(s: &mut State, _: &mut Tx) {
    let text = "You’re about to return to the most recent list version. Do you want to proceed?";
    overlay::confirm(
        s,
        Confirm {
            title: "Exit list history".into(),
            text: text.into(),
            ok: "Continue".into(),
            danger: false,
            run: Rc::new(|s, tx| s.open_pane(None, tx)),
        },
    );
}

// ---- restoring ----

/// Asks Slack what a restore would do, then asks the user.
fn ask_to_restore(s: &mut State) {
    let ui = &mut s.lists.history;
    let Some(at) = ui.chosen.filter(|_| !ui.preview.asking) else {
        return;
    };
    ui.preview = Preview {
        asking: true,
        ..Preview::default()
    };
    let id = ui.list.clone();
    let params = vec![
        ("list_id", id.to_string()),
        ("restore_timestamp_micros", at.0.to_string()),
    ];
    s.ask(
        "lists.history.restorePreview",
        params,
        move |s, answer, tx| {
            let ui = &mut s.lists.history;
            ui.preview.asking = false;
            if ui.list != id || ui.chosen != Some(at) {
                return;
            }
            match answer {
                Ok(found) => {
                    ui.preview = Preview {
                        token: found["preview_token"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                        lines: summary(&found),
                        ..Preview::default()
                    };
                    tx.instant();
                    overlay::push(s, Overlay::ListRestore);
                }
                Err(error) => {
                    let error = if error.contains(BLOCKED) {
                        restore_error(&error)
                    } else {
                        "Unable to preview restore. Please try again."
                    };
                    s.toast(error.to_owned(), tx);
                }
            }
        },
    );
}

const BLOCKED: &str = "slack_connect_file_upload_sharing_blocked";

/// What a restore would do, in words.
fn summary(found: &Value) -> Vec<(Icon, &'static str, Vec<String>)> {
    let count = |name: &str| found[name].as_u64().unwrap_or(0) as usize;
    let rows = |name: &str| (count(name) > 0).then(|| ui::count(count(name), "row"));
    let cells = |name: &str| (count(name) > 0).then(|| ui::count(count(name), "cell"));
    let columns = |name: &str, lists: &[&str]| {
        let count = count(name);
        let names = lists.iter().flat_map(|list| found[*list].as_array());
        let names = names.flatten().filter_map(|column| {
            let name = &column["column_name"];
            name.as_str().or(column["name"].as_str())
        });
        let mut names: Vec<String> = names.map(str::to_owned).collect();
        names.dedup();
        names.truncate(4);
        if count > names.len() && !names.is_empty() {
            names.push(format!("+{} more", count - names.len()));
        }
        let start = ui::count(count, "column");
        (count > 0).then(|| match names.is_empty() {
            true => start,
            false => format!("{start}: {}", names.join(", ")),
        })
    };
    let other = [
        "columns_to_rename",
        "columns_to_revert_type",
        "columns_to_revert_options",
    ];
    let lines = [
        (
            Icon::History,
            "Restores",
            vec![
                columns("column_resurrect_count", &["columns_to_resurrect"]),
                rows("row_resurrect_count"),
            ],
        ),
        (
            Icon::Undo,
            "Reverts",
            vec![
                columns("column_revert_count", &other),
                cells("cell_revert_count"),
            ],
        ),
        (
            Icon::Trash,
            "Removes",
            vec![
                columns("column_delete_count", &["columns_to_delete"]),
                rows("row_delete_count"),
                cells("cell_clear_count"),
            ],
        ),
    ];
    let lines = lines.map(|(icon, label, counts)| (icon, label, counts.into_iter().flatten()));
    let lines = lines.map(|(icon, label, counts)| (icon, label, counts.collect::<Vec<_>>()));
    let lines = lines.into_iter().filter(|(.., counts)| !counts.is_empty());
    lines.collect()
}

fn restore_error(error: &str) -> &'static str {
    let texts = [
        (
            "list_modified_since_preview",
            "The list has been modified since the restore was previewed. Please close and try again.",
        ),
        (
            "restore_already_in_progress",
            "Another restore is already running for this list. Please try again shortly.",
        ),
        (
            "invalid_preview",
            "This restore preview is no longer valid. Please close and try again.",
        ),
        (
            "preview_expired",
            "This restore preview is no longer valid. Please close and try again.",
        ),
        (
            "restore_failed",
            "The restore didn’t finish, so some of the list may already be restored. Review the list, then try again.",
        ),
        (
            "version_not_found",
            "This version is no longer available. Please close and pick another version.",
        ),
        (
            "restricted_action",
            "Only the list owner can restore this list to an earlier version.",
        ),
        (
            BLOCKED,
            "This version can’t be restored because it would bring back files, and your admin has turned off file uploads in Slack Connect conversations this list is shared in.",
        ),
        ("list_not_found", "This list is no longer available."),
    ];
    let known = texts.iter().find(|(name, _)| error.contains(name));
    known.map_or(
        "Unable to restore this version. Please try again.",
        |(_, words)| words,
    )
}

fn restore(s: &mut State, _: &mut Tx) {
    let ui = &mut s.lists.history;
    let Some(at) = ui.chosen.filter(|_| !ui.preview.busy) else {
        return;
    };
    (ui.preview.busy, ui.preview.error) = (true, None);
    let id = ui.list.clone();
    let params = vec![
        ("list_id", id.to_string()),
        ("restore_timestamp_micros", at.0.to_string()),
        ("preview_token", ui.preview.token.clone()),
    ];
    s.ask(
        "lists.history.restoreExecute",
        params,
        move |s, answer, tx| {
            s.lists.history.preview.busy = false;
            if let Err(error) = answer {
                s.lists.history.preview.error = Some(restore_error(&error).to_owned());
                return;
            }
            if matches!(s.overlay, Some(Overlay::ListRestore)) {
                overlay::close(s, tx);
            }
            s.toast("List restored".to_owned(), tx);
            if shows(s, &id) {
                s.open_pane(None, tx);
            }
            tick(s);
            load(s, &id);
        },
    );
}

/// The question before a restore.
pub fn restore_view(s: &State) -> El {
    let ui = &s.lists.history;
    let Some((at, version)) = ui.chosen.zip(chosen(ui)) else {
        return el();
    };
    let preview = &ui.preview;
    let words = |words: String| {
        text(words)
            .font(theme::BODY)
            .color(theme::text())
            .shrink()
            .wrap()
    };
    let author = s.store().user(&version.author).cloned();
    let about = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(Icon::History.el(18.0, theme::muted()))
        .child(words(history::moment(s, at)))
        .child(ui::avatar(&s.pictures, author.as_deref(), 20.0).ml(8.0))
        .child(words(s.user_name(&version.author).to_string()));
    let lines = preview.lines.iter().map(|(icon, label, counts)| {
        row()
            .w_full()
            .items_start()
            .gap(8.0)
            .child(icon.el(18.0, theme::muted()).mt(2.0))
            .child(
                text(*label)
                    .font(theme::BODY_BOLD)
                    .color(theme::text())
                    .w(88.0),
            )
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .children(counts.iter().map(|count| words(count.clone()))),
            )
    });
    let is_empty = preview.lines.is_empty();
    let mut body: Vec<El> = preview.error.iter().map(|error| ui::alert(error)).collect();
    body.push(about);
    if is_empty {
        body.push(words(
            "Nothing to restore. This version matches the list.".to_owned(),
        ));
    } else {
        let frame = col().w_full().padding(16.0).gap(12.0).radius(8.0);
        body.push(frame.border(1.0, theme::border()).children(lines));
    }
    let buttons = if is_empty {
        vec![ui::button("list-restore-ok", "Done", Look::Primary).on_press(overlay::close)]
    } else {
        let ok = ui::button("list-restore-ok", "Restore", Look::Primary);
        vec![
            ui::button("list-restore-cancel", "Cancel", Look::Plain).on_press(overlay::close),
            if preview.busy {
                ui::off_button("list-restore-ok", "Restore")
            } else {
                ok.default_button().on_press(restore)
            },
        ]
    };
    ui::modal(
        "list-restore",
        "Restore this version?",
        520.0,
        body,
        buttons,
        overlay::close,
    )
}

// ---- views ----

/// The version that shows, or the one that will.
fn chosen(ui: &Ui) -> Option<&Version> {
    let Some(Ok(versions)) = &ui.versions else {
        return None;
    };
    match ui.chosen {
        Some(at) => versions.iter().find(|version| version.at == at),
        None => versions.first(),
    }
}

pub fn pane(s: &State, id: &Id) -> El {
    let ui = &s.lists.history;
    let frame = |body| history::frame(s, Some(ask_to_leave), body);
    let versions = match &ui.versions {
        None => return frame(Vec::new()).child(ui::loading("Loading history")),
        Some(Err(error)) => {
            let notice = ui::notice(Icon::Clock, "The history did not load", error);
            return frame(Vec::new()).child(notice);
        }
        Some(Ok(versions)) if versions.is_empty() => {
            let hint = "Slack keeps each version from now on.";
            return frame(Vec::new()).child(ui::notice(Icon::Clock, "No older versions", hint));
        }
        Some(Ok(versions)) => versions,
    };
    let entries = versions.iter().enumerate().map(|(place, version)| {
        let (at, is_current) = (version.at, place == 0);
        Entry {
            key: format!("version-{at}"),
            author: version.author.clone(),
            at,
            is_current,
            is_chosen: ui.chosen.map_or(is_current, |chosen| chosen == at),
            press: Rc::new(move |s: &mut State, _: &mut Tx| choose(s, at, is_current)),
        }
    });
    let more = (!ui.next.is_empty()).then(|| {
        let run: overlay::Run = Rc::new(|s: &mut State, _: &mut Tx| fetch(s, true));
        run
    });
    let pane = frame(history::entries_view(s, entries.collect(), more));
    // The list is not beside the pane where the window is narrow.
    let open = s.lists.lists.get(id);
    let bar = open.filter(|_| !s.in_split && s.pane_alone.get());
    let bar = bar.and_then(|open| self::bar(s, open));
    pane.children(bar.map(|bar| bar.mx(16.0).mb(16.0)))
}

/// The box over the list that says which version shows.
pub(super) fn bar_over(s: &State, open: &Open) -> Option<El> {
    let place = row().justify_center().child(bar(s, open)?);
    Some(place.pin(Some(24.0), None, Some(24.0), Some(24.0)))
}

/// Says which version shows, with the button that brings it back.
fn bar(s: &State, open: &Open) -> Option<El> {
    let ui = &s.lists.history;
    let past = open.past.as_ref()?;
    let version = chosen(ui)?;
    Some(if ui.failed.is_some() {
        let words = "Failed to load list history version";
        let again = version.at;
        history::bar(text(words).font(theme::BODY).color(theme::text())).child(
            ui::button("version-again", "Try Again", Look::Plain)
                .on_press(move |s: &mut State, _: &mut Tx| choose(s, again, false)),
        )
    } else {
        let bar = history::bar(history::viewing(s, &version.author, version.at));
        let button = (ui.chosen.is_some() && open.list.editable).then(|| {
            let button = ui::button("version-restore", "Restore This Version", Look::Primary);
            if past.live.is_none() || ui.preview.asking {
                ui::off_button("version-restore", "Restore This Version")
            } else {
                button.on_press(|s: &mut State, _: &mut Tx| ask_to_restore(s))
            }
        });
        bar.children(button)
    })
}

/// Opens the oldest version, and the question before its restore.
pub fn scene(s: &mut State, id: &Id, restore: bool, tx: &mut Tx) {
    open(s, id, tx);
    fn go_on(s: &mut State, restore: bool) {
        s.ask("api.test", Vec::new(), move |s, _, _| {
            let ui = &s.lists.history;
            let Some(Ok(versions)) = &ui.versions else {
                return go_on(s, restore);
            };
            let Some(first) = versions.last().cloned() else {
                return;
            };
            if ui.chosen.is_none() {
                choose(s, first.at, false);
                return go_on(s, restore);
            }
            let open = s.lists.lists.get(&s.lists.history.list);
            let past = open.and_then(|open| open.past.as_ref());
            if past.is_none_or(|past| past.live.is_none()) {
                go_on(s, restore);
            } else if restore {
                ask_to_restore(s);
            }
        });
    }
    go_on(s, restore);
}

#[cfg(test)]
pub fn keys(s: &State) -> Vec<String> {
    let versions = s.lists.history.versions.iter().flatten().flatten();
    versions
        .map(|version| format!("version-{}", version.at))
        .collect()
}
