//! One item of a list in the side pane, its menu and its comments.

use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use rune::{Align, Cursor, Cx, El, Side, Tx, col, el, row, spacer, text};
use serde_json::{Value, json};
use taut_slack::engine::Event;
use taut_slack::lists::{self as model, Kind, List, Record};
use taut_slack::model::{Channel, Message};
use taut_slack::{Id, Ts};

use super::cells::{self, Place, Spot};
use super::{
    Open, What, about, add, delete, edits, fields, files, finish, put, set_cell, start_edit, table,
    views,
};
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::messages::body;
use crate::overlay::{self, Confirm};
use crate::state::{Pane, State};
use crate::{cards, composer, search, theme, ui};

/// What people said about an item.
#[derive(Clone, Debug, Default)]
pub struct Talk {
    count: usize,
    people: Vec<Id>,
    /// Whether the user hears of new comments.
    follows: bool,
}

/// Counts the comments on every item, or on one.
pub fn load_talks(s: &mut State, id: &Id, only: Option<Ts>) {
    let Some(open) = s.lists.lists.get(id) else {
        return;
    };
    let channel = open.list.comments();
    let roots = open.list.records.iter().filter_map(|record| record.thread);
    let roots: Vec<String> = roots
        .filter(|root| only.is_none_or(|only| only == *root))
        .map(|root| root.to_string())
        .collect();
    for roots in roots.chunks(100) {
        let wanted = json!([{"channel": channel, "timestamps": roots}]);
        let params = vec![("message_ids", wanted.to_string())];
        let (id, channel) = (id.clone(), channel.clone());
        s.ask("messages.list", params, move |s, result, _| {
            // The numbers only help, so a failure stays quiet.
            let Ok(found) = result else { return };
            let Some(open) = s.lists.lists.get_mut(&id) else {
                return;
            };
            let here = cards::listed(&found).filter(|(id, _)| *id == channel.as_str());
            for message in here.flat_map(|(_, messages)| messages) {
                let Some(root) = message["ts"].as_str().and_then(Ts::parse) else {
                    continue;
                };
                let people = message["reply_users"].as_array().into_iter().flatten();
                let talk = Talk {
                    count: message["reply_count"].as_u64().unwrap_or(0) as usize,
                    people: people.filter_map(Value::as_str).map(Id::new).collect(),
                    follows: message["subscribed"] == true,
                };
                open.talks.insert(root, talk);
            }
            open.version += 1;
        });
    }
}

/// How many comments an item has.
pub fn replies(open: &Open, record: &Record) -> usize {
    let talk = record.thread.and_then(|root| open.talks.get(&root));
    talk.map_or(0, |talk| talk.count)
}

/// Makes the channel for comments on a list or canvas known. Slack does not name it anywhere else,
/// and the message box needs it.
pub fn know_comments(s: &mut State, channel: &Id, title: &str) {
    let known = json!({"id": channel, "name": title, "is_channel": true, "is_private": true,
        "is_member": true, "is_file": true});
    if let Some(known) = Channel::from_json(&known) {
        let news = Event::Channel(Box::new(known));
        s.store_mut().apply(news, Instant::now());
    }
}

/// Opens the comments on an item, ready to write.
pub fn talk(s: &mut State, id: &Id, record: &str, tx: &mut Tx) {
    finish(s, tx);
    let Some(open) = s.lists.lists.get(id) else {
        return;
    };
    let Some(root) = open.list.record(record).and_then(|record| record.thread) else {
        s.toast("Slack has no comments for this item yet".to_owned(), tx);
        return;
    };
    let channel = open.list.comments();
    let title = open.list.title.clone();
    know_comments(s, &channel, &title);
    s.open_thread(&channel, root, tx);
    let spot = composer::Spot::new(s, &channel, Some(root));
    tx.focus_when_shown(composer::key(&spot), false);
}

/// The words in the first column.
pub fn name(s: &State, list: &List, record: &str) -> String {
    let cell = list
        .primary()
        .and_then(|column| Some((column, list.record(record)?.cell(column)?)));
    cell.map(|(column, cell)| cells::plain(s, column, &cell))
        .unwrap_or_default()
}

/// The messages that link to an item, with where they are.
#[derive(Default)]
pub struct Related {
    record: String,
    /// Nothing while they load.
    pub messages: Option<Vec<(Id, Arc<Message>)>>,
}

/// Asks where people shared an item.
fn load_related(s: &mut State, list: &Id, record: &str) {
    s.lists.related = Related {
        record: record.to_owned(),
        messages: None,
    };
    let params = vec![
        ("entity_url", link(s, list, Some(record))),
        ("exclude_unjoined_channels", "true".to_owned()),
        ("exclude_bots", "true".to_owned()),
    ];
    let record = record.to_owned();
    s.ask("entities.refs.list", params, move |s, answer, _| {
        // Without an answer, the part stays away.
        let answer = answer.unwrap_or_default();
        let refs = answer["refs"].as_array().into_iter().flatten();
        let places = refs.filter_map(|one| {
            let channel = Id::new(one["channel_id"].as_str()?);
            Some((channel, Ts::parse(one["timestamp"].as_str()?)?))
        });
        let places: Vec<(Id, Ts)> = places.collect();
        cards::fetch(s, &places.clone(), move |s, found, _| {
            let messages = places.into_iter().filter_map(|place| {
                let message = found.get(&place)?.clone();
                Some((place.0, message))
            });
            if s.lists.related.record == record {
                s.lists.related.messages = Some(messages.collect());
            }
        });
    });
}

/// The conversations in which people shared the item.
fn related(s: &State, record: &Record) -> Option<El> {
    let known = &s.lists.related;
    let messages = known.messages.as_ref();
    let messages = messages.filter(|_| known.record == record.id)?;
    let body = if messages.is_empty() {
        vec![
            text("No related threads")
                .font(theme::BODY_BOLD)
                .color(theme::text()),
            text(
                "If this item gets shared in other conversations in Slack, they will show up here.",
            )
            .font(theme::LABEL)
            .color(theme::muted())
            .wrap(),
        ]
    } else {
        let cards = messages.iter();
        cards
            .map(|(channel, message)| search::card(s, channel, "", message))
            .collect()
    };
    let head = text("Related threads")
        .font(theme::BODY)
        .color(theme::muted());
    Some(col().w_full().gap(8.0).child(head).children(body))
}

pub fn open(s: &mut State, list: &Id, record: &str, tx: &mut Tx) {
    load_related(s, list, record);
    s.open_pane(
        Some(Pane::Item {
            list: list.clone(),
            record: record.to_owned(),
        }),
        tx,
    );
}

/// The menu of an item. A column adds what works on its value.
pub fn actions(s: &State, id: &Id, record: &str, column: Option<&str>) -> Vec<Row> {
    let Some(open) = s.lists.lists.get(id) else {
        return Vec::new();
    };
    let Some(known) = open.list.record(record) else {
        return Vec::new();
    };
    let here = || (id.clone(), record.to_owned());
    let is_part = known.parent.is_some();
    let of = |item: &str, part: &str| if is_part { part } else { item }.to_owned();
    let mut rows: Vec<Row> = Vec::new();
    let (list, row) = here();
    rows.push(
        Item::new(of("Open item", "Open subtask"), Icon::Pane, move |s, tx| {
            self::open(s, &list, &row, tx);
        })
        .into(),
    );
    if !is_part && !open.list.parts(record).is_empty() {
        let (list, row) = here();
        rows.push(
            Item::new("Open subtasks", Icon::Subtasks, move |s, _| {
                if let Some(open) = s.lists.lists.get_mut(&list) {
                    open.wide.insert(row.clone());
                }
                super::refresh(s, &list);
            })
            .into(),
        );
    }
    let (list, row) = here();
    rows.push(
        Item::new("View comments", Icon::Thread, move |s, tx| {
            talk(s, &list, &row, tx);
        })
        .into(),
    );
    let (list, row) = here();
    let label = of("Copy link to item", "Copy link to subtask");
    rows.push(
        Item::new(label, Icon::Link, move |s, tx| {
            let link = link(s, &list, Some(&row));
            menus::copy(s, link, "the link", tx);
        })
        .into(),
    );
    let (list, row) = here();
    rows.push(
        Item::new(
            of("Share item", "Share subtask"),
            Icon::Forward,
            move |s, tx| {
                let link = link(s, &list, Some(&row));
                let known = s.lists.lists.get(&list);
                let name = known.map_or(String::new(), |open| name(s, &open.list, &row));
                let name = if name.is_empty() {
                    "Untitled item"
                } else {
                    &name
                };
                composer::forward::open_link(s, name, link, tx);
            },
        )
        .into(),
    );
    if open.archive.is_none() {
        rows.push(Row::Line);
        if open.can_edit() {
            let (list, row) = here();
            rows.push(
                Item::new("Duplicate item", Icon::Copy, move |s, _| {
                    duplicate(s, &list, &row);
                })
                .into(),
            );
        }
        let (list, row) = here();
        rows.push(
            Item::new("View history", Icon::Clock, move |s, tx| {
                edits::open(s, &list, &row, tx);
            })
            .into(),
        );
        if open.can_edit() && !is_part {
            let (list, row) = here();
            rows.push(
                Item::new("Add subtask", Icon::Plus, move |s, tx| {
                    if let Some(open) = s.lists.lists.get_mut(&list) {
                        open.wide.insert(row.clone());
                    }
                    self::open(s, &list, &row, tx);
                    add(s, &list, None, Some(&row), tx);
                })
                .into(),
            );
        }
        rows.push(Row::Line);
        rows.push(news(open, known));
    }
    let column = column.and_then(|column| open.list.column(column));
    if let Some(column) = column {
        rows.push(Row::Line);
        let changes = open.can_edit() && !column.kind.is_fixed();
        let cell = known.cell(column);
        if cell.is_some() {
            let ((list, row), name) = (here(), column.id.clone());
            rows.push(
                Item::new("Copy", Icon::Copy, move |s, tx| {
                    copy_cell(s, &list, &row, &name, tx);
                })
                .into(),
            );
        }
        let fits = s.lists.copied.as_ref();
        if changes && fits.is_some_and(|(kind, _)| *kind == column.kind) {
            let ((list, row), name) = (here(), column.id.clone());
            rows.push(
                Item::new("Paste", Icon::Paste, move |s, _| {
                    paste_cell(s, &list, &row, &name);
                })
                .into(),
            );
        }
        if changes && cell.is_some() {
            let ((list, row), name) = (here(), column.id.clone());
            rows.push(
                Item::new("Clear", Icon::Close, move |s, _| {
                    set_cell(s, &list, &row, &name, None);
                })
                .into(),
            );
        }
        if matches!(rows.last(), Some(Row::Line)) {
            rows.pop();
        }
    }
    if open.archive.is_some() {
        if open.list.editable {
            rows.push(Row::Line);
            let (list, row) = here();
            rows.push(
                Item::new("Unarchive item", Icon::Unarchive, move |s, tx| {
                    about::archive(s, &list, vec![row.clone()], true, tx);
                })
                .into(),
            );
            rows.push(gone(id, open, known));
        }
        return rows;
    }
    if !open.can_edit() {
        return rows;
    }
    rows.push(Row::Line);
    let shown: Vec<&str> = open.shown().collect();
    let at = shown.iter().position(|id| *id == record);
    if let Some(at) = at.filter(|_| !is_part && shown.len() > 1) {
        // An item goes over the one above it, or below the one after it.
        let above = at.checked_sub(1).map(|at| shown[at].to_owned());
        let below = shown
            .get(at + 1)
            .map(|_| shown.get(at + 2).map(|id| (*id).to_owned()));
        let (list, row) = here();
        let steps = move |_: &State| -> Vec<Row> {
            let mut rows: Vec<Row> = Vec::new();
            if let Some(above) = above.clone() {
                let (list, row) = (list.clone(), row.clone());
                rows.push(
                    Item::new("Above", Icon::ArrowUp, move |s, _| {
                        put(s, &list, &row, Some(&above), None);
                    })
                    .into(),
                );
            }
            if let Some(below) = below.clone() {
                let (list, row) = (list.clone(), row.clone());
                rows.push(
                    Item::new("Below", Icon::ArrowDown, move |s, _| {
                        move_below(s, &list, &row, below.as_deref());
                    })
                    .into(),
                );
            }
            rows
        };
        rows.push(Item::more("Move item", steps).icon(Icon::Move).into());
    }
    if let Some(column) = column {
        let (list, name) = (id.clone(), column.id.clone());
        let anchor = cells::key(record, &column.id, false);
        let options = move |s: &State| views::column_rows(s, &list, &name, &anchor);
        rows.push(
            Item::more("Field options", options)
                .icon(Icon::ChoiceBox)
                .into(),
        );
    }
    rows.push(Row::Line);
    let (list, row) = here();
    rows.push(
        Item::new("Archive item", Icon::Archive, move |s, tx| {
            about::archive(s, &list, vec![row.clone()], false, tx);
        })
        .into(),
    );
    rows.push(gone(id, open, known));
    rows
}

/// Deletes an item after a question.
fn gone(id: &Id, open: &Open, record: &Record) -> Row {
    let (list, row) = (id.clone(), record.id.clone());
    let is_part = record.parent.is_some();
    let parts = open.list.parts(&record.id).len();
    let label = if is_part {
        "Delete subtask"
    } else {
        "Delete item"
    };
    let (title, text) = match (is_part, parts) {
        (true, _) => (
            "Delete subtask".to_owned(),
            "Are you sure you want to delete this subtask permanently?",
        ),
        (false, 0) => (
            "Delete item".to_owned(),
            "Are you sure you want to delete this item permanently?",
        ),
        (false, parts) => (
            format!("Delete this item and {}?", ui::count(parts, "subtask")),
            "Deleting this item will also delete its associated subtasks.",
        ),
    };
    Item::new(label, Icon::Trash, move |s, _| {
        let (list, row) = (list.clone(), row.clone());
        overlay::confirm(
            s,
            Confirm {
                title: title.clone(),
                text: text.into(),
                ok: "Delete".into(),
                danger: true,
                run: Rc::new(move |s, tx| delete(s, &list, &row, tx)),
            },
        );
    })
    .danger()
    .into()
}

/// Which news about an item the user gets.
fn news(open: &Open, record: &Record) -> Row {
    let talk = record.thread.and_then(|root| open.talks.get(&root));
    let now = [record.follows, talk.is_some_and(|talk| talk.follows)];
    let choices = [
        ("All activity", [true, true]),
        ("Comments only", [false, true]),
        ("Field updates only", [true, false]),
        ("None", [false, false]),
    ];
    let (list, row) = (open.list.id.clone(), record.id.clone());
    let here = choices.iter().find(|(_, choice)| *choice == now);
    Item::more("Get notifications", move |_| {
        choices
            .map(|(label, choice)| {
                let (list, row) = (list.clone(), row.clone());
                Item::plain(label, move |s, _| follow(s, &list, &row, choice))
                    .checked(choice == now)
                    .into()
            })
            .into()
    })
    .icon(Icon::Bell)
    .detail(here.map_or("None", |(label, _)| label))
    .into()
}

pub fn follow(s: &mut State, id: &Id, record: &str, [fields, comments]: [bool; 2]) {
    let Some(open) = s.lists.lists.get_mut(id) else {
        return;
    };
    let channel = open.list.comments();
    let Some(known) = open.list.record_mut(record) else {
        return;
    };
    let method = (known.follows != fields).then_some(if fields {
        "lists.records.subscriptions.add"
    } else {
        "lists.records.subscriptions.remove"
    });
    known.follows = fields;
    let talk = known
        .thread
        .map(|root| (root, open.talks.entry(root).or_default()));
    let talk = talk.filter(|(_, talk)| talk.follows != comments);
    let root = talk.map(|(root, talk)| {
        talk.follows = comments;
        root
    });
    if let Some(method) = method {
        let params = vec![("list_id", id.to_string()), ("id", record.to_owned())];
        super::send(s, id, method, params, "change the notifications");
    }
    if let Some(root) = root {
        let cmd = s.store_mut().follow(&channel, root, comments);
        s.send(cmd);
    }
}

/// Copies a value as text, and keeps it for another field of its kind.
pub fn copy_cell(s: &mut State, id: &Id, record: &str, column: &str, tx: &mut Tx) {
    let Some(open) = s.lists.lists.get(id) else {
        return;
    };
    let (Some(column), Some(known)) = (open.list.column(column), open.list.record(record)) else {
        return;
    };
    let Some(cell) = known.cell(column) else {
        return;
    };
    let (words, kind) = (cells::plain(s, column, &cell), column.kind);
    tx.copy(words);
    s.lists.copied = Some((kind, cell));
}

/// Puts the copied value into a field of the same kind. Returns whether it fits.
pub fn paste_cell(s: &mut State, id: &Id, record: &str, column: &str) -> bool {
    let kind = s.lists.column(id, column).map(|column| column.kind);
    let Some((from, cell)) = s.lists.copied.clone() else {
        return false;
    };
    if Some(from) != kind {
        return false;
    }
    set_cell(s, id, record, column, Some(cell));
    true
}

/// Moves an item below the next one, before `then` or to the end of the group.
fn move_below(s: &mut State, id: &Id, record: &str, then: Option<&str>) {
    let Some(open) = s.lists.lists.get(id) else {
        return;
    };
    let section = open.sections.iter().find(|section| {
        let mut ids = section.records.iter().map(|at| &open.list.records[*at].id);
        ids.any(|id| id == record)
    });
    let Some(section) = section else { return };
    let holds = then.is_some_and(|then| {
        let mut ids = section.records.iter().map(|at| &open.list.records[*at].id);
        ids.any(|id| id == then)
    });
    let end = (super::section_key(section), section.value.clone());
    let then = then.filter(|_| holds);
    put(s, id, record, then, Some(end));
}

/// The address of a list or an item, which Slack's own clients open.
pub fn link(s: &State, list: &Id, record: Option<&str>) -> String {
    let base = s.engine.as_ref().map_or(String::new(), |engine| {
        engine.client().session().base_url.clone()
    });
    let team = s.store().team.workspace().clone();
    let mut link = format!("{base}/lists/{team}/{list}");
    if let Some(record) = record {
        link.push_str(&format!("?record_id={record}"));
    }
    link
}

fn duplicate(s: &mut State, id: &Id, record: &str) {
    let Some(open) = s.lists.lists.get(id) else {
        return;
    };
    let (Some(view), Some(known)) = (open.view(), open.list.record(record)) else {
        return;
    };
    let fields: Value = open
        .list
        .columns
        .iter()
        .filter(|column| !column.kind.is_fixed() && column.kind != Kind::Vote)
        .filter_map(|column| {
            let cell = known.cells.get(&column.id)?;
            Some(model::cell_json(column, Some(cell)))
        })
        .collect();
    let next = open.shown().skip_while(|id| *id != record).nth(1);
    let params = vec![
        ("list_id", id.to_string()),
        ("position", open.list.between(&view.id, Some(record), next)),
        ("initial_fields", fields.to_string()),
        ("duplicated_record_id", record.to_owned()),
    ];
    super::send(s, id, "lists.records.create", params, "copy the item");
}

// ---- pane ----

/// The pane of an item.
pub fn pane(s: &State, id: &Id, record: &str, _: &mut Cx<State>) -> El {
    let (list, row_id) = (id.clone(), record.to_owned());
    let header = row()
        .w_full()
        .h(50.0)
        .pl(16.0)
        .pr(8.0)
        .gap(6.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .children(ui::back(s))
        .child(
            text("Item")
                .role("heading")
                .font(theme::TITLE)
                .color(theme::text())
                .grow(1.0),
        )
        .child(
            ui::icon_button("item-more", "More actions", Icon::More).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    let rows = actions(s, &list, &row_id, None);
                    menus::show(s, rows, [0.0; 2], tx);
                    menus::beside(s, "item-more", Side::Bottom, Align::End);
                },
            ),
        )
        .children(ui::pane_close(s, "item-close"));
    let pane = col()
        .key("item-pane")
        .role("complementary")
        .label("Item")
        .h_full()
        .min_h(0.0)
        .child(header);
    let Some(open) = s.lists.lists.get(id) else {
        s.lists.wanted.borrow_mut().push(id.clone());
        return pane.child(ui::loading("Loading the item"));
    };
    let Some(known) = open.list.record(record) else {
        let gone = ui::notice(Icon::CheckList, "This item is gone", "Somebody deleted it.");
        return pane.child(gone);
    };
    pane.child(
        ui::scroller(format!("item-{record}"))
            .grow(1.0)
            .child(head(s, open, known))
            .child(
                col()
                    .w_full()
                    .px(16.0)
                    .pt(24.0)
                    .pb(24.0)
                    .gap(20.0)
                    .children(fields(s, open, known))
                    .children(parts(s, open, known))
                    .children(related(s, known)),
            ),
    )
    .child(footer(open, known))
}

fn head(s: &State, open: &Open, record: &Record) -> El {
    let list = &open.list;
    let title = list.primary().map(|column| {
        let what = What::Cell {
            record: record.id.clone(),
            column: column.id.clone(),
        };
        let mut font = theme::BODY_BOLD;
        font.size = 18.0;
        font.line_height = 27.0;
        if let Some(edit) = s.lists.is_editing(&list.id, &what, true) {
            return super::field(s, edit, column.kind == Kind::Text)
                .label("Name")
                .font(font)
                .w_full();
        }
        let name = name(s, list, &record.id);
        let empty = name.is_empty();
        let (id, what) = (list.id.clone(), what.clone());
        text(if empty { "Untitled".into() } else { name })
            .key("item-name")
            .role("button")
            .font(font)
            .color(if empty { theme::faint() } else { theme::body() })
            .cursor(Cursor::Text)
            .w_full()
            .wrap()
            .on_press(move |s: &mut State, tx: &mut Tx| {
                start_edit(s, &id, what.clone(), true, tx);
            })
    });
    let talked = record.thread.and_then(|root| open.talks.get(&root));
    let talked = talked.cloned().unwrap_or_default();
    let faces = talked.people.iter().take(3).map(|user| {
        let store = s.store();
        ui::avatar(&s.pictures, store.user(user).map(|user| &**user), 20.0)
    });
    let faces: Vec<El> = faces.collect();
    let (id, row_id) = (list.id.clone(), record.id.clone());
    let label = if talked.count == 0 {
        "Add a comment".to_owned()
    } else {
        ui::count(talked.count, "Comment")
    };
    let comments = row()
        .key("item-comments")
        .role("button")
        .label(label.clone())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .h(36.0)
        .center()
        .gap(8.0)
        .radius(8.0)
        .border(1.0, theme::edge())
        .hover_fill(theme::raised())
        .child(row().gap(4.0).children(faces))
        .child(text(label).font(theme::BODY_BOLD).color(theme::text()))
        .on_press(move |s: &mut State, tx: &mut Tx| talk(s, &id, &row_id, tx));
    col()
        .w_full()
        .px(16.0)
        .pt(8.0)
        .pb(24.0)
        .gap(28.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(
            row()
                .w_full()
                .gap(8.0)
                .items_start()
                .children(table::done(list, record).map(|on| table::mark(list, record, on)))
                .children(title.map(|title| title.shrink())),
        )
        .child(comments)
}

fn fields(s: &State, open: &Open, record: &Record) -> Vec<El> {
    let list = &open.list;
    let done = list.done_column().map(|column| column.id.as_str());
    let shown = list
        .columns
        .iter()
        .filter(|column| !column.is_primary && Some(column.id.as_str()) != done);
    let mut out: Vec<El> = shown
        .map(|column| {
            let key = format!("item-label-{}", column.id);
            let (id, name, anchor) = (list.id.clone(), column.id.clone(), key.clone());
            let label = row()
                .key(key)
                .role("button")
                .label(column.name.clone())
                .cursor(Cursor::Pointer)
                .hover_group()
                .h(24.0)
                .gap(4.0)
                .center_y()
                .child(
                    text(column.name.clone())
                        .font(theme::BODY)
                        .color(theme::muted()),
                )
                .child(Icon::Down.el(16.0, theme::muted()).group_opacity(0.0, 1.0))
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    finish(s, tx);
                    views::column_menu(s, &id, &name, &anchor, tx);
                });
            col()
                .w_full()
                .gap(6.0)
                .child(label)
                .child(field(s, open, record, column))
        })
        .collect();
    if open.can_edit() {
        let id = list.id.clone();
        out.push(
            ui::plain_button("item-add-field", "Add a field")
                .size(28.0, 28.0)
                .hover_fill(theme::hover())
                .child(Icon::Plus.el(18.0, theme::muted()))
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    fields::add(s, &id, fields::Place::End, "item-add-field", tx);
                }),
        );
    }
    out
}

fn field(s: &State, open: &Open, record: &Record, column: &model::Column) -> El {
    let list = &open.list;
    let what = What::Cell {
        record: record.id.clone(),
        column: column.id.clone(),
    };
    let place = row()
        .key(cells::key(&record.id, &column.id, true))
        .role("group")
        .label(column.name.clone())
        .w_full()
        .min_h(32.0)
        .center_y()
        .radius(6.0);
    if let Some(edit) = s.lists.is_editing(&list.id, &what, true) {
        return place.px(8.0).py(5.0).border(2.0, theme::link()).child(
            super::field(s, edit, column.kind == Kind::Text)
                .label(column.name.clone())
                .w_full(),
        );
    }
    let spot = Spot {
        list: &list.id,
        record: &record.id,
        column,
        place: Place::Pane,
        wrap: true,
    };
    let place = place.child(cells::value(s, &spot, record.cell(column).as_ref()));
    if !open.can_edit() || column.kind.is_fixed() {
        return place;
    }
    let place = if column.kind == Kind::File {
        files::drop_zone(place, &spot)
    } else {
        place
    };
    let (id, row_id, name) = (list.id.clone(), record.id.clone(), column.id.clone());
    place
        .cursor(Cursor::Pointer)
        .hover_fill(theme::hover())
        .on_press(move |s: &mut State, tx: &mut Tx| {
            cells::change(s, &id, &row_id, &name, true, tx);
        })
}

/// The parts of a task.
fn parts(s: &State, open: &Open, record: &Record) -> Option<El> {
    let list = &open.list;
    let parts = list.parts(&record.id);
    if parts.is_empty() || record.parent.is_some() {
        return None;
    }
    let done = parts
        .iter()
        .filter(|part| table::done(list, part) == Some(true));
    let done = done.count();
    let head = row()
        .gap(8.0)
        .center_y()
        .child(text("Subtasks").font(theme::BODY).color(theme::muted()))
        .child(
            text(format!("{done} of {}", parts.len()))
                .font(theme::LABEL)
                .color(theme::faint()),
        );
    let primary = list.primary().map(|column| column.id.clone());
    let rows = parts.iter().map(|part| {
        let what = What::Cell {
            record: part.id.clone(),
            column: primary.clone().unwrap_or_default(),
        };
        let line = row()
            .key(format!("item-part-{}", part.id))
            .w_full()
            .min_h(36.0)
            .px(8.0)
            .py(6.0)
            .gap(8.0)
            .center_y()
            .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
            .children(table::done(list, part).map(|on| table::mark(list, part, on)));
        if let Some(edit) = s.lists.is_editing(&list.id, &what, true) {
            return line.child(super::field(s, edit, true).label("Name").grow(1.0).shrink());
        }
        let (id, part_id) = (list.id.clone(), part.id.clone());
        line.role("button")
            .cursor(Cursor::Pointer)
            .hover_fill(theme::hover())
            .child(
                text(name(s, list, &part.id))
                    .font(theme::BODY)
                    .color(theme::text())
                    .shrink()
                    .truncate(),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| self::open(s, &id, &part_id, tx))
    });
    let rows: Vec<El> = rows.collect();
    let (id, row_id) = (list.id.clone(), record.id.clone());
    let new = open.can_edit().then(|| {
        ui::menu_item("item-add-part", Some(Icon::Plus), "Add subtask")
            .px(8.0)
            .h(36.0)
            .hover_fill(theme::hover())
            .on_press(move |s: &mut State, tx: &mut Tx| {
                add(s, &id, None, Some(&row_id), tx);
            })
    });
    Some(
        col()
            .w_full()
            .gap(6.0)
            .child(head)
            .child(col().w_full().children(rows).children(new)),
    )
}

/// The place in the view, with the buttons that go to the next item.
fn footer(open: &Open, record: &Record) -> El {
    let ids: Vec<&str> = open.shown().collect();
    let at = ids.iter().position(|id| *id == record.id);
    let step = |label: &str, icon: Icon, to: Option<usize>| {
        let to = to.and_then(|to| ids.get(to)).map(|to| (*to).to_owned());
        let button =
            ui::icon_button(format!("item-{label}"), label, icon).border(1.0, theme::edge());
        let list = open.list.id.clone();
        match to {
            Some(to) => button.on_press(move |s: &mut State, tx: &mut Tx| {
                finish(s, tx);
                self::open(s, &list, &to, tx);
            }),
            None => button.disabled(true).opacity(0.4),
        }
    };
    row()
        .w_full()
        .h(45.0)
        .px(16.0)
        .gap(8.0)
        .center_y()
        .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
        .children(at.map(|at| {
            text(format!("{} of {}", at + 1, ids.len()))
                .font(theme::BODY_BOLD)
                .color(theme::body())
        }))
        .child(spacer())
        .child(step(
            "Previous item",
            Icon::ArrowUp,
            at.and_then(|at| at.checked_sub(1)),
        ))
        .child(step("Next item", Icon::ArrowDown, at.map(|at| at + 1)))
}

/// What the thread pane shows above the comments, in place of their empty first message.
pub fn talk_head(s: &State, channel: &Id, root: Ts) -> Option<El> {
    let mut lists = s.lists.lists.values();
    let open = lists.find(|open| open.list.comments() == *channel)?;
    let mut records = open.list.records.iter();
    let record = records.find(|record| record.thread == Some(root))?;
    let (id, row_id) = (open.list.id.clone(), record.id.clone());
    let icon = if open.list.icon.is_empty() {
        Icon::CheckList.el(20.0, theme::muted())
    } else {
        body::emoji(s, &open.list.icon, 20.0)
    };
    Some(
        row()
            .key("talk-item")
            .role("button")
            .label("Open item")
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .mx(16.0)
            .my(12.0)
            .padding(12.0)
            .gap(10.0)
            .center_y()
            .radius(8.0)
            .border(1.0, theme::border())
            .hover_fill(theme::hover())
            .child(icon)
            .child(
                col()
                    .shrink()
                    .child(
                        text(name(s, &open.list, &record.id))
                            .font(theme::BODY_BOLD)
                            .color(theme::text())
                            .truncate(),
                    )
                    .child(
                        text(open.list.title.clone())
                            .font(theme::LABEL)
                            .color(theme::muted())
                            .truncate(),
                    ),
            )
            .child(el().grow(1.0))
            .on_press(move |s: &mut State, tx: &mut Tx| self::open(s, &id, &row_id, tx)),
    )
}
