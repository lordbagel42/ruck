//! The old versions of a canvas, in the side pane. The history of a list looks the same.

use std::rc::Rc;

use rune::{Cursor, El, Span, Tx, col, row, spacer, text};
use rustc_hash::FxHashMap;
use taut_slack::{Id, Ts};

use crate::icons::Icon;
use crate::messages::when;
use crate::overlay::{self, Confirm, Run};
use crate::state::{Pane, State};
use crate::ui::{self, Look};
use crate::{canvas, lang, theme};

#[derive(Default)]
pub struct Ui {
    versions: FxHashMap<Id, Result<Vec<Version>, String>>,
    /// The version that the user chose. Without one, it is the newest.
    chosen: Option<String>,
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
    if s.side_pane() == Some(&pane) {
        return s.open_pane(None, tx);
    }
    if !s.in_split && s.side_pane() == Some(&Pane::Canvas(id.clone())) {
        canvas::open_page(s, id, tx);
    }
    s.documents.history.chosen = None;
    load(s, id);
    s.open_pane(Some(pane), tx);
}

/// Opens the versions with an older one chosen, for a snapshot.
pub fn scene(s: &mut State, id: &Id, tx: &mut Tx) {
    fn go_on(s: &mut State, id: Id) {
        s.ask("api.test", Vec::new(), move |s, _, _| {
            let ui = &mut s.documents.history;
            match ui.versions.get(&id) {
                Some(Ok(versions)) => {
                    ui.chosen = versions.get(1).map(|version| version.id.clone());
                }
                Some(Err(_)) => {}
                None => go_on(s, id),
            }
        });
    }
    open(s, id, tx);
    go_on(s, id.clone());
}

/// The keys of the versions in the pane.
#[cfg(test)]
pub fn keys(s: &State, id: &Id) -> Vec<String> {
    let versions = s.documents.history.versions.get(id);
    let versions = versions.iter().flat_map(|versions| versions.iter());
    let versions = versions.flatten();
    versions.map(|version| key(&version.id)).collect()
}

fn key(id: &str) -> String {
    format!("version-{id}")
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
        moment(s, version.at)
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
                            s.documents.history.chosen = None;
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
    let ui = &s.documents.history;
    let versions = match ui.versions.get(id) {
        None => return frame(s, None, Vec::new()).child(ui::loading("Loading history")),
        Some(Err(error)) => {
            let notice = ui::notice(Icon::Clock, "The history did not load", error);
            return frame(s, None, Vec::new()).child(notice);
        }
        Some(Ok(versions)) if versions.is_empty() => {
            let hint = "Slack keeps each version from now on.";
            let notice = ui::notice(Icon::Clock, "No older versions", hint);
            return frame(s, None, Vec::new()).child(notice);
        }
        Some(Ok(versions)) => versions,
    };
    let chosen = versions.iter().position(|version| {
        let chosen = ui.chosen.as_ref();
        chosen.is_some_and(|chosen| *chosen == version.id)
    });
    let chosen = chosen.unwrap_or(0);
    let entries = versions.iter().enumerate().map(|(at, version)| {
        let id = version.id.clone();
        Entry {
            key: key(&version.id),
            author: version.author.clone(),
            at: version.at,
            is_current: at == 0,
            is_chosen: at == chosen,
            press: Rc::new(move |s: &mut State, _: &mut Tx| {
                s.documents.history.chosen = Some(id.clone());
            }),
        }
    });
    // Slack sends the text of an old version only in the format of its own editor.
    let foot = (chosen > 0).then(|| {
        let (id, version) = (id.clone(), versions[chosen].clone());
        let words = format!(
            "Taut Native cannot show this version from {} before you restore it.",
            moment(s, version.at)
        );
        let button = ui::button("version-restore", "Restore This Version", Look::Primary)
            .on_press(move |s: &mut State, _: &mut Tx| restore(s, &id, &version));
        bar(text(words).font(theme::BODY).color(theme::text()).wrap()).child(button)
    });
    frame(s, None, entries_view(s, entries.collect(), None))
        .children(foot.map(|bar| bar.mx(16.0).mb(16.0)))
}

/// A version in the pane.
pub struct Entry {
    pub key: String,
    pub author: Id,
    pub at: Ts,
    pub is_current: bool,
    pub is_chosen: bool,
    pub press: Run,
}

/// `Dec 21, 2026 at 9:41 AM`.
pub fn moment(s: &State, at: Ts) -> String {
    let time = when::local(at.secs());
    let lang = lang::open();
    let date = lang.date(time.month, time.day, Some(time.year), true, false);
    let clock = when::clock(at.secs(), s.store().prefs.hours_24);
    format!("{date}{}{clock}", lang.at)
}

/// The pane with its header. `close` is for a pane that asks before it goes away.
pub fn frame(s: &State, close: Option<fn(&mut State, &mut Tx)>, body: Vec<El>) -> El {
    let shut = match close {
        Some(close) => {
            Some(ui::icon_button("versions-close", "Close", Icon::Close).on_press(close))
        }
        None => ui::pane_close(s, "versions-close"),
    };
    let head = row()
        .w_full()
        .h(50.0)
        .pl(if ui::has_back(s) { 16.0 } else { 20.0 })
        .pr(12.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .children(ui::back(s))
        .child(
            text("History")
                .role("heading")
                .font(theme::TITLE)
                .color(theme::text()),
        )
        .child(spacer())
        .children(shut);
    let list = (!body.is_empty()).then(|| {
        ui::scroller("versions-list")
            .px(16.0)
            .pb(16.0)
            .children(body)
    });
    col()
        .key("versions")
        .role("complementary")
        .label("History")
        .h_full()
        .min_h(0.0)
        .child(head)
        .children(list)
}

/// The versions under their days and hours. `more` asks for older ones when their end shows.
pub fn entries_view(s: &State, entries: Vec<Entry>, more: Option<Run>) -> Vec<El> {
    let hours_24 = s.store().prefs.hours_24;
    let hour = |entry: &Entry| entry.at.secs().div_euclid(3600);
    let day = |entry: &Entry| when::day(entry.at.secs());
    let today = when::today();
    let mut out = Vec::new();
    for entries in entries.chunk_by(|a, b| day(a) == day(b)) {
        let date = when::divider(entries[0].at.secs(), today);
        out.push(
            text(date)
                .role("heading")
                .font(theme::BODY_BOLD)
                .color(theme::text())
                .px(12.0)
                .py(8.0),
        );
        let mut frame = col()
            .w_full()
            .radius(12.0)
            .border(1.0, theme::border())
            .fill(theme::bg());
        for (at, entries) in entries.chunk_by(|a, b| hour(a) == hour(b)).enumerate() {
            let hour = text(when::clock(entries[0].at.secs(), hours_24))
                .font(theme::BODY)
                .color(theme::muted());
            let part = col()
                .w_full()
                .px(8.0)
                .pt(12.0)
                .pb(8.0)
                .child(el_line(hour))
                .children(entries.iter().map(|entry| line(s, entry, hours_24)));
            frame = frame.child(if at > 0 {
                part.border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
            } else {
                part
            });
        }
        out.push(frame);
    }
    out.extend(more.map(|more| {
        ui::loading("Loading history")
            .key("versions-more")
            .h(64.0)
            .on_visible(move |s: &mut State, on, tx: &mut Tx| {
                if on {
                    more(s, tx);
                }
            })
    }));
    out
}

fn el_line(hour: El) -> El {
    row().w_full().px(12.0).pb(8.0).child(hour)
}

fn line(s: &State, entry: &Entry, hours_24: bool) -> El {
    let author = s.store().user(&entry.author).cloned();
    let name = s.user_name(&entry.author).to_string();
    let clock = when::clock(entry.at.secs(), hours_24);
    let current = if entry.is_current {
        ", current version"
    } else {
        ""
    };
    let color = |normal| {
        if entry.is_chosen {
            theme::on_color()
        } else {
            normal
        }
    };
    let badge = entry.is_current.then(|| {
        text("Current version")
            .font(theme::TINY_BOLD)
            .color(color(theme::text()))
            .px(6.0)
            .py(2.0)
            .radius(8.0)
            .fill(if entry.is_chosen {
                theme::white(0.2)
            } else {
                theme::surface()
            })
    });
    let press = entry.press.clone();
    let line = row()
        .key(entry.key.clone())
        .role("button")
        .label(format!(
            "Version by {name} {}{current}",
            moment(s, entry.at)
        ))
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .min_h(32.0)
        .px(12.0)
        .py(4.0)
        .gap(8.0)
        .center_y()
        .radius(4.0)
        .child(ui::avatar(&s.pictures, author.as_deref(), 20.0))
        .child(
            text(name)
                .font(theme::BODY_BOLD)
                .color(color(theme::text()))
                .shrink()
                .truncate(),
        )
        .child(spacer())
        .children(badge)
        .child(text(clock).font(theme::LABEL).color(color(theme::muted())))
        .on_press(move |s: &mut State, tx: &mut Tx| press(s, tx));
    if entry.is_chosen {
        line.fill(theme::accent())
    } else {
        line.hover_fill(theme::hover())
    }
}

/// The box that says which version shows.
pub fn bar(words: El) -> El {
    col()
        .key("version-bar")
        .role("status")
        .px(30.0)
        .py(24.0)
        .gap(16.0)
        .items_center()
        .radius(8.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .shadow(2.0, 8.0, theme::shadow())
        .child(words)
}

/// `Viewing version by **Ada, Dec 21, 2026 at 9:41 AM**`.
pub fn viewing(s: &State, author: &Id, at: Ts) -> El {
    let start = "Viewing version by ";
    let words = format!("{start}{}, {}", s.user_name(author), moment(s, at));
    let end = words.len();
    text(words)
        .font(theme::BODY)
        .color(theme::text())
        .wrap()
        .spans([Span::new(start.len(), end).weight(700.0)])
}
