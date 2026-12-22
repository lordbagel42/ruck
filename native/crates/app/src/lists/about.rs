//! What a person does with a whole list: its menu, its details, its archive, copies and files.

use std::rc::Rc;

use rune::{Align, El, Side, Tx, col, el, row, spacer, text};
use serde_json::json;
use taut_slack::Id;
use taut_slack::engine::Cmd;
use taut_slack::lists::List;

use super::{Open, What, cells, finish, item, open_page, refresh, send, start_edit};
use crate::channel_tabs::{self, Tab};
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::messages::body;
use crate::overlay::{self, Confirm, Overlay};
use crate::state::{Page, Pane, State};
use crate::{documents, theme, ui};

/// The menu at the top right of a list.
pub fn menu(s: &mut State, id: &Id, tx: &mut Tx) {
    finish(s, tx);
    let Some(open) = s.lists.lists.get(id) else {
        return;
    };
    let editable = open.can_edit();
    let archive = open.archive.is_some();
    let done = open
        .list
        .done_column()
        .and_then(|_| Some((open.view()?.show_done, open.view()?.id.clone())));
    let in_pane = s.pane == Some(Pane::List(id.clone()));
    let here = || id.clone();
    let mut rows: Vec<Row> = Vec::new();
    let list = here();
    rows.push(
        Item::new("Share list", Icon::Forward, move |s, tx| {
            documents::share::open(s, &list, tx);
        })
        .into(),
    );
    rows.push(Row::Line);
    let list = here();
    rows.push(Item::plain("Details", move |s, tx| details(s, &list, tx)).into());
    let list = here();
    rows.push(
        Item::plain("Copy link to list", move |s, tx| {
            let link = item::link(s, &list, None);
            menus::copy(s, link, "the link", tx);
        })
        .into(),
    );
    let list = here();
    rows.push(Item::plain("Make a copy", move |s, _| copy(s, &list)).into());
    let list = here();
    rows.push(
        Item::more("Download CSV", move |_| {
            [
                ("Download without archived items", false),
                ("Download with archived items", true),
            ]
            .map(|(label, archived)| {
                let list = list.clone();
                Item::plain(label, move |s, _| download(s, &list, archived)).into()
            })
            .into()
        })
        .into(),
    );
    let list = here();
    let label = if archive {
        "Hide archived items"
    } else {
        "View archived items"
    };
    rows.push(Item::plain(label, move |s, _| show_archive(s, &list, !archive)).into());
    if let Some((on, view)) = done.filter(|_| editable) {
        let list = here();
        let label = if on {
            "Hide completed items"
        } else {
            "Show completed items"
        };
        rows.push(
            Item::plain(label, move |s, _| {
                super::views::show_done(s, &list, &view, !on);
            })
            .into(),
        );
    }
    if !in_pane {
        rows.push(Row::Line);
        let list = here();
        rows.push(
            Item::new("Open in split view", Icon::Pane, move |s, tx| {
                split(s, &list, tx);
            })
            .into(),
        );
    }
    if editable && documents::is_owner(s, id) {
        rows.push(Row::Line);
        let list = here();
        rows.push(
            Item::plain("Delete list", move |s, _| delete(s, &list))
                .danger()
                .into(),
        );
    }
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, "list-more", Side::Bottom, Align::End);
    menus::width(s, 248.0);
}

/// Shows the list beside a conversation.
fn split(s: &mut State, id: &Id, tx: &mut Tx) {
    // The same list on both sides would have every key twice.
    match s.page.clone() {
        Page::List(shown) if shown == *id => s.travel(false, tx),
        Page::Channel(channel) if channel_tabs::here(s, &channel) == Tab::List(id.clone()) => {
            channel_tabs::show(s, Tab::Messages, tx);
        }
        _ => {}
    }
    if s.page != Page::List(id.clone()) {
        s.open_pane(Some(Pane::List(id.clone())), tx);
    }
}

/// The list in the side pane.
pub fn pane(s: &State, id: &Id, cx: &mut rune::Cx<State>) -> El {
    let opened = id.clone();
    let title = s.lists.title(id).unwrap_or("List").to_owned();
    let header = row()
        .w_full()
        .h(50.0)
        .pl(16.0)
        .pr(8.0)
        .gap(6.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(
            text(title)
                .role("heading")
                .font(theme::TITLE)
                .color(theme::text())
                .grow(1.0)
                .shrink()
                .truncate(),
        )
        .child(
            ui::icon_button("list-pane-full", "Open as a page", Icon::Expand).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    s.open_pane(None, tx);
                    open_page(s, &opened, tx);
                },
            ),
        )
        .child(
            ui::icon_button("list-pane-close", "Close", Icon::Close).on_press(
                |s: &mut State, tx: &mut Tx| {
                    finish(s, tx);
                    s.open_pane(None, tx);
                },
            ),
        );
    col()
        .key("list-pane")
        .role("complementary")
        .label("List")
        .h_full()
        .min_h(0.0)
        .child(header)
        .child(super::view(s, id, cx))
}

/// Deletes the list for everyone, after a question.
fn delete(s: &mut State, id: &Id) {
    let (gone, title) = (id.clone(), s.lists.title(id).unwrap_or("this list"));
    let text = format!("Nobody can open “{title}” after this. You cannot take it back.");
    overlay::confirm(
        s,
        Confirm {
            title: "Delete list?".into(),
            text,
            ok: "Delete".into(),
            danger: true,
            run: Rc::new(move |s: &mut State, tx: &mut Tx| {
                s.send(Cmd::DeleteFile(gone.clone()));
                if s.page == Page::List(gone.clone()) {
                    s.travel(false, tx);
                }
            }),
        },
    );
}

/// Makes another list with the same fields, views and items, and opens it.
pub fn copy(s: &mut State, id: &Id) {
    let title = s.lists.title(id).unwrap_or_default();
    let name = if title.is_empty() {
        "Copy of Untitled".to_owned()
    } else {
        format!("Copy of {title}")
    };
    let params = vec![
        ("name", name),
        ("copy_from_list_id", id.to_string()),
        ("include_copied_list_records", "true".to_owned()),
    ];
    s.ask("lists.create", params, |s, answer, tx| match answer {
        Ok(made) => {
            let made = Id::new(made["list"]["id"].as_str().unwrap_or_default());
            open_page(s, &made, tx);
        }
        Err(error) => s.toast(format!("Could not copy the list. {error}"), tx),
    });
}

// ---- files ----

fn quote(words: String) -> String {
    if words.contains([',', '"', '\n']) {
        format!("\"{}\"", words.replace('"', "\"\""))
    } else {
        words
    }
}

/// All fields and items of a list, for a spreadsheet.
fn csv(s: &State, list: &List) -> String {
    let names = list.columns.iter().map(|column| quote(column.name.clone()));
    let mut out = names.collect::<Vec<_>>().join(",");
    let mut records: Vec<_> = list.records.iter().collect();
    records.sort_by(|a, b| (a.archived, &a.position).cmp(&(b.archived, &b.position)));
    for record in records {
        let cells = list.columns.iter().map(|column| {
            let cell = record.cell(column);
            quote(cell.map_or(String::new(), |cell| cells::plain(s, column, &cell)))
        });
        out.push('\n');
        out.push_str(&cells.collect::<Vec<_>>().join(","));
    }
    out.push('\n');
    out
}

fn download(s: &mut State, id: &Id, archived: bool) {
    let Some(open) = s.lists.lists.get(id) else {
        return;
    };
    let mut list = open.list.clone();
    list.records.retain(|record| !record.archived);
    if !archived {
        return write(s, &list);
    }
    s.ask(
        "lists.records.list",
        archived_of(id),
        move |s, answer, tx| match answer {
            Ok(found) => {
                let mut old = List {
                    columns: list.columns.clone(),
                    ..List::default()
                };
                old.set_records(&found["records"]);
                list.records.append(&mut old.records);
                write(s, &list);
            }
            Err(error) => s.toast(format!("CSV download failed. {error}"), tx),
        },
    );
}

fn write(s: &mut State, list: &List) {
    let name = if list.title.is_empty() {
        "Untitled list"
    } else {
        &list.title
    };
    let cmd = Cmd::Write {
        name: format!("{name}.csv"),
        text: csv(s, list),
    };
    s.send(cmd);
}

fn archived_of(id: &Id) -> Vec<(&'static str, String)> {
    vec![
        ("list_id", id.to_string()),
        ("include_subtasks", "true".into()),
        ("archived", "true".into()),
        ("limit", "1000".into()),
    ]
}

// ---- the archive ----

/// Shows the items in the archive in place of the others, or goes back.
pub fn show_archive(s: &mut State, id: &Id, on: bool) {
    let Some(open) = s.lists.lists.get_mut(id) else {
        return;
    };
    open.at = None;
    open.search = None;
    if on {
        open.archive.get_or_insert(false);
        load_archive(s, id);
    } else {
        open.archive = None;
    }
    refresh(s, id);
}

/// Asks for the items in the archive.
pub fn load_archive(s: &mut State, id: &Id) {
    let list = id.clone();
    s.ask(
        "lists.records.list",
        archived_of(id),
        move |s, answer, tx| {
            let Some(open) = s.lists.lists.get_mut(&list) else {
                return;
            };
            match answer {
                Ok(found) => {
                    let mut old = List {
                        columns: open.list.columns.clone(),
                        ..List::default()
                    };
                    old.set_records(&found["records"]);
                    for record in &mut old.records {
                        record.archived = true;
                    }
                    open.list.records.retain(|record| !record.archived);
                    open.list.records.append(&mut old.records);
                    if let Some(loaded) = &mut open.archive {
                        *loaded = true;
                    }
                    refresh(s, &list);
                }
                Err(error) => s.toast(format!("Could not load the archive. {error}"), tx),
            }
        },
    );
}

/// Moves items to the archive or back. The toast takes it back.
pub fn archive(s: &mut State, id: &Id, records: Vec<String>, restore: bool, tx: &mut Tx) {
    set_archived(s, id, &records, restore);
    let is_open =
        |pane: &Pane| matches!(pane, Pane::Item { record, .. } if records.contains(record));
    if s.pane.as_ref().is_some_and(is_open) {
        s.open_pane(None, tx);
    }
    let have = if records.len() == 1 { "has" } else { "have" };
    let what = if restore {
        "been unarchived."
    } else {
        "been moved to archive."
    };
    let news = format!("{} {have} {what}", ui::count(records.len(), "item"));
    let id = id.clone();
    let back = move |s: &mut State, _: &mut Tx| set_archived(s, &id, &records, !restore);
    overlay::toast_with(s, news, Some(("Undo", Rc::new(back))), tx);
}

fn set_archived(s: &mut State, id: &Id, records: &[String], restore: bool) {
    if let Some(open) = s.lists.lists.get_mut(id) {
        let event = json!({"ids": records, "restore": restore});
        open.list.apply("list_records_archived", &event);
        refresh(s, id);
    }
    for records in records.chunks(100) {
        let params = vec![
            ("list_id", id.to_string()),
            ("ids", records.join(",")),
            ("restore", restore.to_string()),
        ];
        send(s, id, "lists.records.archive", params, "archive the items");
    }
}

/// Asks before all items of a view go to the archive.
pub fn archive_view(s: &mut State, id: &Id, view: &str) {
    let Some(open) = s.lists.lists.get(id) else {
        return;
    };
    let Some(known) = open.list.view(view) else {
        return;
    };
    let records = super::views::records_of(s, open, known);
    if records.is_empty() {
        return;
    }
    let count = records.len();
    let title = open.list.title.clone();
    let text = format!(
        "The items from the {} view will be archived and no longer show up in this or any other view. They will be saved in the {title} archive. Items can be unarchived.",
        known.name
    );
    let id = id.clone();
    overlay::confirm(
        s,
        Confirm {
            title: format!("Archive {} in {title}?", ui::count(count, "item")),
            text,
            ok: "Archive".into(),
            danger: false,
            run: Rc::new(move |s, tx| archive(s, &id, records.clone(), false, tx)),
        },
    );
}

/// What the archive shows where it is empty.
pub fn empty_archive(s: &State, open: &Open) -> El {
    let id = open.list.id.clone();
    if open.archive == Some(false) {
        return ui::loading("Loading the archive");
    }
    col()
        .w_full()
        .pt(150.0)
        .gap(16.0)
        .items_center()
        .child(body::emoji(s, "fallen_leaf", 24.0))
        .child(
            text("You have no archived items at this time.")
                .font(theme::BODY)
                .color(theme::text()),
        )
        .child(
            ui::button("list-archive-back", "Go Back to the List", ui::Look::Plain)
                .on_press(move |s: &mut State| show_archive(s, &id, false)),
        )
}

/// The bar that says that these are the items in the archive.
pub fn archive_bar(id: &Id) -> El {
    let id = id.clone();
    row()
        .key("list-archive-bar")
        .h(72.0)
        .center()
        .gap(4.0)
        .radius(8.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .pin(Some(48.0), None, Some(24.0), Some(24.0))
        .child(
            text("You’re viewing archived items.")
                .font(theme::BODY_BOLD)
                .color(theme::text()),
        )
        .child(
            ui::link("list-archive-leave", "Go back to the list")
                .on_press(move |s: &mut State| show_archive(s, &id, false)),
        )
}

// ---- details ----

pub fn details(s: &mut State, id: &Id, tx: &mut Tx) {
    s.lists.details = id.clone();
    tx.instant();
    overlay::push(s, Overlay::ListDetails);
}

pub fn details_view(s: &State) -> El {
    let id = &s.lists.details;
    let Some(open) = s.lists.lists.get(id) else {
        return el();
    };
    let part = |label: &'static str, value: &str, hint: &str, what: What| {
        let id = id.clone();
        let edit = open.can_edit().then(|| {
            ui::link(format!("list-about-{label}"), "Edit").on_press(
                move |s: &mut State, tx: &mut Tx| {
                    overlay::close(s, tx);
                    start_edit(s, &id, what.clone(), false, tx);
                },
            )
        });
        col()
            .w_full()
            .px(20.0)
            .py(16.0)
            .gap(2.0)
            .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
            .child(
                row()
                    .w_full()
                    .child(text(label).font(theme::BODY_BOLD).color(theme::text()))
                    .child(spacer())
                    .children(edit),
            )
            .child(
                text(if value.is_empty() { hint } else { value }.to_owned())
                    .font(theme::BODY)
                    .color(theme::text())
                    .wrap(),
            )
    };
    let owner = documents::owner(s, id).map(|user| {
        col()
            .w_full()
            .px(20.0)
            .py(16.0)
            .gap(4.0)
            .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
            .child(
                text("Created by")
                    .font(theme::BODY_BOLD)
                    .color(theme::text()),
            )
            .child(row().child(cells::person(s, &user, true)))
    });
    let (linked, saved) = (id.clone(), id.clone());
    ui::modal(
        "list-details",
        if open.list.title.is_empty() {
            "Untitled list"
        } else {
            &open.list.title
        },
        545.0,
        vec![
            row().child(
                ui::small_button("list-about-link", "Copy Link", ui::Look::Plain).on_press(
                    move |s: &mut State, tx: &mut Tx| {
                        let link = item::link(s, &linked, None);
                        menus::copy(s, link, "the link", tx);
                    },
                ),
            ),
            text("About").font(theme::BODY_BOLD).color(theme::text()),
            col()
                .w_full()
                .radius(12.0)
                .border(1.0, theme::border())
                .child(part(
                    "List name",
                    &open.list.title,
                    "Untitled list",
                    What::Title,
                ))
                .child(part(
                    "Description",
                    &open.list.description,
                    "Add a description",
                    What::About,
                ))
                .children(owner)
                .child(
                    ui::plain_button("list-about-csv", "Download CSV")
                        .w_full()
                        .px(20.0)
                        .py(16.0)
                        .hover_fill(theme::hover())
                        .child(
                            text("Download CSV")
                                .font(theme::BODY_BOLD)
                                .color(theme::text()),
                        )
                        .on_press(move |s: &mut State| download(s, &saved, false)),
                ),
        ],
        Vec::new(),
        overlay::close,
    )
}
