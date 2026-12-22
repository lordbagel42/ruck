//! Comments on the sections of a canvas. Slack keeps them as threads in a channel of the canvas's
//! own, whose ID is the canvas's with another first letter.

use rune::{Align, Cursor, El, Side, Tx, col, el, row, spacer, text};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Value, json};
use taut_slack::canvas;
use taut_slack::model::Message;
use taut_slack::{Id, Ts, body};

use super::doc::Doc;
use super::{Spot, open_page};
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::state::{Page, Pane, State};
use crate::{channel_tabs, composer, lists, theme, ui};

#[derive(Default)]
pub struct Ui {
    talks: FxHashMap<Id, Vec<Talk>>,
    asked: FxHashSet<Id>,
    /// Whether the pane shows the threads that are closed.
    archived: bool,
}

/// The thread of one section.
#[derive(Clone, Debug, PartialEq)]
pub struct Talk {
    pub root: Ts,
    section: String,
    /// The words that the comments are about.
    words: String,
    pub replies: u32,
    people: Vec<Id>,
    latest: Option<Ts>,
    pub archived: bool,
}

pub fn channel(canvas: &str) -> Id {
    Id::new(&format!("C{}", canvas.get(1..).unwrap_or_default()))
}

/// Slack writes the start of a section's ID in two ways.
fn plain(section: &str) -> &str {
    let rest = section.strip_prefix("temp:");
    rest.or_else(|| section.strip_prefix("t:"))
        .unwrap_or(section)
}

impl Talk {
    fn from_json(value: &Value) -> Option<Self> {
        let about = &value["document_comment"];
        let message = Message::from_json(value)?;
        let words = body::plain_text(&message.body, |_| String::new());
        let people = value["reply_users"].as_array().into_iter().flatten();
        Some(Self {
            root: message.ts,
            section: about["thread_id"].as_str()?.to_owned(),
            words,
            replies: message.reply_count,
            people: people.filter_map(Value::as_str).map(Id::new).collect(),
            latest: value["latest_reply"].as_str().and_then(Ts::parse),
            archived: about["is_archived"] == true,
        })
    }
}

/// Asks for the comments of a canvas once.
pub fn want(s: &mut State, canvas: &Id) {
    if s.canvas.comments.asked.insert(canvas.clone()) {
        load(s, canvas);
    }
}

pub fn load(s: &mut State, canvas: &Id) {
    let id = canvas.clone();
    let params = vec![
        ("channel", channel(canvas).to_string()),
        ("document_stream", "latest_reply".to_owned()),
        ("limit", "200".to_owned()),
    ];
    // A canvas without comments has no channel yet, which is no news.
    s.ask("conversations.history", params, move |s, answer, _| {
        let Ok(answer) = answer else { return };
        let messages = answer["messages"].as_array().into_iter().flatten();
        let mut talks: Vec<Talk> = messages.filter_map(Talk::from_json).collect();
        talks.sort_by_key(|talk| std::cmp::Reverse(talk.latest.unwrap_or(talk.root)));
        s.canvas.comments.talks.insert(id, talks);
    });
}

/// A message came to a channel, which can be that of a canvas.
pub fn landed(s: &mut State, place: &Id) {
    let mut canvases = s.canvas.comments.asked.iter();
    let canvas = canvases.find(|canvas| channel(canvas) == *place).cloned();
    if let Some(canvas) = canvas {
        load(s, &canvas);
    }
}

fn of<'a>(s: &'a State, canvas: &Id, section: &str) -> Option<&'a Talk> {
    let talks = s.canvas.comments.talks.get(canvas)?;
    let section = plain(section);
    talks
        .iter()
        .find(|talk| !section.is_empty() && plain(&talk.section) == section)
}

/// Opens the thread of a section, which Slack starts when it is not there yet.
pub fn open(s: &mut State, spot: &Spot, tx: &mut Tx) {
    let id = spot.canvas.clone();
    let Some(doc) = s.canvas.docs.get(&id) else {
        return;
    };
    let Some(part) = doc.at(spot.part).map(|at| &doc.parts[at]) else {
        return;
    };
    let section = part.name().to_owned();
    if section.is_empty() {
        return s.toast("This section is not saved yet".to_owned(), tx);
    }
    if let Some(talk) = of(s, &id, &section) {
        let root = talk.root;
        return show(s, &id, root, tx);
    }
    let words = taut_slack::canvas::markdown(&part.text());
    let short: String = words.chars().take(300).collect();
    let params = vec![
        ("channel", channel(&id).to_string()),
        ("ts", format!("Qpc:t:{}", plain(&section))),
        ("content_snippet", json!({"mrkdwn": short}).to_string()),
        ("limit", "28".to_owned()),
    ];
    s.ask("conversations.replies", params, move |s, answer, tx| {
        let talk = answer.map(|answer| Talk::from_json(&answer["messages"][0]));
        match talk {
            Ok(Some(talk)) => {
                let root = talk.root;
                let talks = s.canvas.comments.talks.entry(id.clone()).or_default();
                talks.push(talk);
                show(s, &id, root, tx);
            }
            Ok(None) => s.toast("Slack did not open the comments".to_owned(), tx),
            Err(error) => s.toast(format!("Could not open the comments. {error}"), tx),
        }
    });
}

/// Opens or closes the pane with all threads.
pub fn show_all(s: &mut State, canvas: &Id, tx: &mut Tx) {
    let pane = Pane::Comments(canvas.clone());
    if s.side_pane() == Some(&pane) {
        return s.open_pane(None, tx);
    }
    if !s.in_split && s.side_pane() == Some(&Pane::Canvas(canvas.clone())) {
        open_page(s, canvas, tx);
    }
    s.open_pane(Some(pane), tx);
}

fn show(s: &mut State, canvas: &Id, root: Ts, tx: &mut Tx) {
    let place = channel(canvas);
    let title = s.canvas.title(canvas).unwrap_or("Canvas").to_owned();
    lists::know_comments(s, &place, &title);
    // The pane can only show one thing.
    if !s.in_split && s.side_pane() == Some(&Pane::Canvas(canvas.clone())) {
        open_page(s, canvas, tx);
    }
    s.open_thread(&place, root, tx);
    let spot = composer::Spot::new(s, &place, Some(root));
    tx.focus_when_shown(composer::key(&spot), false);
}

/// The button at the right of a section, with the number of comments.
pub fn mark(s: &State, spot: &Spot, doc: &Doc, at: usize) -> Option<El> {
    let section = doc.parts[at].name();
    if section.is_empty() {
        return None;
    }
    let talk = of(s, &spot.canvas, section).filter(|talk| talk.replies > 0 && !talk.archived);
    let to = spot.clone();
    let shown = |s: &State| {
        let Some(Pane::Thread {
            channel: place,
            root,
        }) = s.side_pane()
        else {
            return false;
        };
        *place == channel(&spot.canvas) && talk.is_some_and(|talk| talk.root == *root)
    };
    let label = match talk.map(|talk| talk.replies) {
        None => "Add comment".to_owned(),
        Some(1) => "1 comment".to_owned(),
        Some(count) => format!("{count} comments"),
    };
    // A table has the bar that adds a column at its right.
    let room = if doc.parts[at].has_text() { 0.0 } else { 14.0 };
    let width = if talk.is_some() { 44.0 } else { 30.0 };
    let right = match doc.parts[at].frame {
        Some(frame) if frame.side == canvas::Side::Callout => -width - 14.0,
        Some(frame) if doc.goes_on_right(frame) => 0.0,
        _ => -width - room,
    };
    let ink = if shown(s) {
        theme::on_color()
    } else {
        theme::link()
    };
    let button = ui::plain_button(format!("{}-comment", spot.key()), &label)
        .pin(None, Some(0.0), Some(right), None)
        .h(24.0)
        .px(4.0)
        .gap(3.0)
        .center_y()
        .radius(6.0)
        .hover_fill(theme::hover());
    let button = match talk {
        Some(talk) => button
            .fill(if shown(s) {
                theme::selected()
            } else {
                theme::surface()
            })
            .child(Icon::Message.el(14.0, ink))
            .child(
                text(talk.replies.to_string())
                    .font(theme::SMALL_BOLD)
                    .color(ink),
            ),
        None => button
            .group_opacity(0.0, 1.0)
            .child(Icon::AddComment.el(16.0, theme::muted())),
    };
    Some(button.on_press(move |s: &mut State, tx: &mut Tx| open(s, &to, tx)))
}

/// How many open threads a canvas has.
pub fn count(s: &State, canvas: &Id) -> usize {
    let talks = s.canvas.comments.talks.get(canvas).into_iter().flatten();
    talks
        .filter(|talk| talk.replies > 0 && !talk.archived)
        .count()
}

fn section_of(s: &State, place: &Id, root: Ts) -> Option<(Id, Talk)> {
    let mut all = s.canvas.comments.talks.iter();
    let (canvas, talks) = all.find(|(canvas, _)| channel(canvas) == *place)?;
    let talk = talks.iter().find(|talk| talk.root == root)?;
    Some((canvas.clone(), talk.clone()))
}

/// Goes to the section that a thread is about.
fn go_to(s: &mut State, canvas: &Id, section: &str, tx: &mut Tx) {
    let in_tab = s.canvas.docs.contains_key(canvas) && channel_tabs::shows(s, canvas);
    if s.page != Page::Canvas(canvas.clone()) && !in_tab {
        open_page(s, canvas, tx);
    }
    look_at(s, canvas, section, tx);
}

/// Scrolls to a section, where the canvas is here.
pub fn look_at(s: &mut State, canvas: &Id, section: &str, tx: &mut Tx) {
    let doc = s.canvas.docs.get(canvas);
    let part = doc.and_then(|doc| {
        let mut parts = doc.parts.iter();
        parts.find(|part| !section.is_empty() && plain(part.name()) == plain(section))
    });
    if let Some(part) = part {
        tx.scroll_center(format!("canvas-block-{canvas}-{}", part.key));
    }
}

/// The words that a thread is about, in place of its first message.
pub fn head(s: &State, place: &Id, root: Ts) -> Option<El> {
    let (canvas, talk) = section_of(s, place, root)?;
    let title = s.canvas.title(&canvas).unwrap_or("Canvas").to_owned();
    let section = talk.section.clone();
    let id = canvas.clone();
    Some(
        col()
            .w_full()
            .px(16.0)
            .py(12.0)
            .gap(8.0)
            .child(quote(&talk.words, 6))
            .child(
                row()
                    .w_full()
                    .gap(6.0)
                    .center_y()
                    .child(Icon::Canvas.el(16.0, theme::link()))
                    .child(ui::link("talk-canvas", &title).shrink().on_press(
                        move |s: &mut State, tx: &mut Tx| {
                            go_to(s, &id, &section, tx);
                        },
                    ))
                    .child(spacer())
                    .child(archive_button(&canvas, &talk)),
            ),
    )
}

fn quote(words: &str, lines: usize) -> El {
    let blank = words.trim().is_empty();
    row()
        .w_full()
        .gap(10.0)
        .child(el().w(4.0).self_stretch().radius(3.0).fill(theme::yellow()))
        .child(
            text(if blank { "An empty section" } else { words }.to_owned())
                .font(theme::BODY)
                .color(theme::muted())
                .wrap()
                .max_lines(lines)
                .grow(1.0)
                .shrink(),
        )
}

fn archive_button(canvas: &Id, talk: &Talk) -> El {
    let (id, root, archived) = (canvas.clone(), talk.root, talk.archived);
    let label = if archived {
        "Reopen thread"
    } else {
        "Archive thread"
    };
    let icon = if archived { Icon::Retry } else { Icon::Check };
    ui::icon_button(format!("talk-archive-{root}"), label, icon)
        .on_press(move |s: &mut State, tx: &mut Tx| archive(s, &id, root, !archived, tx))
}

fn archive(s: &mut State, canvas: &Id, root: Ts, away: bool, _: &mut Tx) {
    let method = if away {
        "quip.thread.archive"
    } else {
        "quip.thread.unarchive"
    };
    let params = vec![
        ("channel", channel(canvas).to_string()),
        ("thread_ts", root.to_string()),
    ];
    let id = canvas.clone();
    s.ask(method, params, move |s, answer, tx| match answer {
        Ok(_) => {
            let talks = s.canvas.comments.talks.get_mut(&id);
            let talk = talks.and_then(|talks| talks.iter_mut().find(|talk| talk.root == root));
            if let Some(talk) = talk {
                talk.archived = away;
            }
        }
        Err(error) => s.toast(format!("Could not change the thread. {error}"), tx),
    });
}

/// All threads of a canvas, in the side pane.
pub fn pane(s: &State, canvas: &Id) -> El {
    let archived = s.canvas.comments.archived;
    let which = if archived { "Archived" } else { "All" };
    let talks = s.canvas.comments.talks.get(canvas).into_iter().flatten();
    let shown: Vec<&Talk> = talks
        .filter(|talk| talk.replies > 0 && talk.archived == archived)
        .collect();
    let head = row()
        .w_full()
        .h(50.0)
        .pl(if ui::has_back(s) { 16.0 } else { 20.0 })
        .pr(12.0)
        .gap(8.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .children(ui::back(s))
        .child(
            text("Comments")
                .role("heading")
                .font(theme::TITLE)
                .color(theme::text()),
        )
        .child(spacer())
        .child(
            ui::select("canvas-comments-filter", which)
                .w(120.0)
                .h(32.0)
                .on_press(|s: &mut State, tx: &mut Tx| {
                    let row = |label: &str, archived: bool, here: bool| -> Row {
                        Item::plain(label, move |s, _| s.canvas.comments.archived = archived)
                            .checked(here)
                            .into()
                    };
                    let now = s.canvas.comments.archived;
                    let rows = vec![row("All", false, !now), row("Archived", true, now)];
                    menus::show(s, rows, [0.0, 0.0], tx);
                    menus::beside(s, "canvas-comments-filter", Side::Bottom, Align::End);
                }),
        )
        .children(ui::pane_close(s, "canvas-comments-close"));
    let list = if shown.is_empty() {
        let (title, words) = if archived {
            ("No archived threads", "Threads that you archive show here.")
        } else {
            (
                "Every section has a thread",
                "Add comments to collaborate with your coworkers. Comments stay with the section no matter where it is shared.",
            )
        };
        el().w_full()
            .grow(1.0)
            .center()
            .px(24.0)
            .child(ui::notice(Icon::AddComment, title, words))
    } else {
        ui::scroller("canvas-comments-list").children(shown.into_iter().map(|talk| {
            let (id, root) = (canvas.clone(), talk.root);
            let count = match talk.replies {
                1 => "1 comment".to_owned(),
                count => format!("{count} comments"),
            };
            let when = talk.latest.map(ui::when);
            col()
                .key(format!("canvas-talk-{root}"))
                .role("button")
                .label(talk.words.clone())
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .w_full()
                .px(20.0)
                .py(14.0)
                .gap(10.0)
                .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
                .hover_fill(theme::hover())
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .items_start()
                        .child(quote(&talk.words, 3).grow(1.0).shrink())
                        .child(archive_button(canvas, talk)),
                )
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(ui::faces(s, &talk.people, 20.0))
                        .child(text(count).font(theme::LABEL_BOLD).color(theme::link()))
                        .children(
                            when.map(|when| text(when).font(theme::LABEL).color(theme::muted())),
                        ),
                )
                .on_press(move |s: &mut State, tx: &mut Tx| show(s, &id, root, tx))
        }))
    };
    col()
        .key("canvas-comments")
        .role("complementary")
        .label("Comments")
        .h_full()
        .min_h(0.0)
        .child(head)
        .child(list)
}
