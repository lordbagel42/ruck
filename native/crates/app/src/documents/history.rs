//! The old versions of a canvas, in the side pane.

use std::rc::Rc;

use rune::{Cursor, El, Tx, col, row, spacer, text};
use rustc_hash::FxHashMap;
use taut_slack::{Id, Ts};

use crate::icons::Icon;
use crate::overlay::{self, Confirm};
use crate::state::{Pane, State};
use crate::ui::{self, Look};
use crate::{canvas, theme, times};

#[derive(Default)]
pub struct Ui {
    versions: FxHashMap<Id, Result<Vec<Version>, String>>,
    /// The version that the user looks at.
    chosen: usize,
}

#[derive(Clone, Debug, PartialEq)]
struct Version {
    id: String,
    sequence: String,
    /// When it was made last.
    at: Ts,
    author: Id,
}

/// Opens the versions, or closes them where they are open.
pub fn open(s: &mut State, id: &Id, tx: &mut Tx) {
    let pane = Pane::Versions(id.clone());
    if s.pane == Some(pane.clone()) {
        return s.open_pane(None, tx);
    }
    if s.pane == Some(Pane::Canvas(id.clone())) {
        canvas::open_page(s, id, tx);
    }
    s.documents.history.chosen = 0;
    load(s, id);
    s.open_pane(Some(pane), tx);
}

#[cfg(test)]
pub fn count(s: &State, id: &Id) -> usize {
    let versions = s.documents.history.versions.get(id);
    versions.map_or(0, |versions| versions.as_ref().map_or(0, Vec::len))
}

pub fn choose(s: &mut State, at: usize) {
    s.documents.history.chosen = at;
}

fn load(s: &mut State, id: &Id) {
    let params = vec![("file_id", id.to_string()), ("limit", "100".to_owned())];
    let id = id.clone();
    s.ask("quip.history.getVersions", params, move |s, answer, _| {
        let versions = answer.map(|answer| {
            let versions = answer["versions"].as_array().into_iter().flatten();
            let versions = versions.filter_map(|version| {
                let sequence = &version["sequence"];
                Some(Version {
                    id: version["version_id"].as_str()?.to_owned(),
                    sequence: match sequence.as_str() {
                        Some(text) => text.to_owned(),
                        None => sequence.to_string(),
                    },
                    at: Ts(version["created_ms"].as_u64()? * 1000),
                    author: Id::new(version["author"].as_str().unwrap_or_default()),
                })
            });
            versions.collect()
        });
        s.documents.history.versions.insert(id, versions);
    });
}

fn restore(s: &mut State, id: &Id, version: &Version) {
    let (file, chosen) = (id.clone(), version.clone());
    let text = format!(
        "This canvas will be updated to match the version last edited by {} {}.",
        s.user_name(&version.author),
        times::past(s, version.at.secs())
    );
    overlay::confirm(
        s,
        Confirm {
            title: "Restore this version?".into(),
            text,
            ok: "Restore".into(),
            danger: false,
            run: Rc::new(move |s: &mut State, _: &mut Tx| {
                let params = vec![
                    ("file_id", file.to_string()),
                    ("version_id", chosen.id.clone()),
                    ("sequence", chosen.sequence.clone()),
                ];
                let id = file.clone();
                s.ask(
                    "quip.history.restoreVersion",
                    params,
                    move |s, answer, tx| match answer {
                        Ok(_) => {
                            canvas::load(s, &id);
                            load(s, &id);
                            s.documents.history.chosen = 0;
                            s.toast("Restored the version".to_owned(), tx);
                        }
                        Err(error) => {
                            s.toast(format!("Could not restore the version. {error}"), tx);
                        }
                    },
                );
            }),
        },
    );
}

pub fn pane(s: &State, id: &Id) -> El {
    let head = row()
        .w_full()
        .h(50.0)
        .pl(20.0)
        .pr(12.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(
            text("Version history")
                .role("heading")
                .font(theme::TITLE)
                .color(theme::text()),
        )
        .child(spacer())
        .child(
            ui::icon_button("versions-close", "Close", Icon::Close)
                .on_press(|s: &mut State, tx: &mut Tx| s.open_pane(None, tx)),
        );
    let ui = &s.documents.history;
    let list = match ui.versions.get(id) {
        None => ui::loading("Loading the versions"),
        Some(Err(error)) => ui::notice(Icon::Clock, "The versions did not load", error),
        Some(Ok(versions)) if versions.is_empty() => ui::notice(
            Icon::Clock,
            "No older versions",
            "Slack keeps each version from now on.",
        ),
        Some(Ok(versions)) => {
            let rows = versions.iter().enumerate();
            let rows = rows.map(|(at, version)| line(s, id, at, version, at == ui.chosen));
            ui::scroller("versions-list").py(8.0).children(rows)
        }
    };
    col()
        .key("canvas-versions")
        .role("complementary")
        .label("Version history")
        .h_full()
        .min_h(0.0)
        .child(head)
        .child(list)
}

fn line(s: &State, id: &Id, at: usize, version: &Version, chosen: bool) -> El {
    let author = s.store().user(&version.author).cloned();
    let name = s.user_name(&version.author).to_string();
    let restores = (chosen && at > 0).then(|| {
        let (id, version) = (id.clone(), version.clone());
        ui::button("version-restore", "Restore", Look::Plain)
            .h(28.0)
            .on_press(move |s: &mut State, _: &mut Tx| restore(s, &id, &version))
    });
    let line = row()
        .key(format!("version-{}", version.id))
        .role("button")
        .label(format!("{} by {name}", ui::when(version.at)))
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .min_h(56.0)
        .px(20.0)
        .py(8.0)
        .gap(10.0)
        .center_y()
        .child(ui::avatar(&s.pictures, author.as_deref(), 28.0))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(
                    text(times::past(s, version.at.secs()))
                        .font(theme::BODY_BOLD)
                        .color(theme::text())
                        .truncate(),
                )
                .child(
                    text(if at == 0 {
                        format!("Current version • {name}")
                    } else {
                        name
                    })
                    .font(theme::LABEL)
                    .color(theme::muted())
                    .truncate(),
                ),
        )
        .children(restores)
        .on_press(move |s: &mut State, _: &mut Tx| choose(s, at));
    if chosen {
        line.fill(theme::surface())
    } else {
        line.hover_fill(theme::hover())
    }
}
