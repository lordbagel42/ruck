//! "Add to list…" of a message: the window that asks for the list.

use rune::{Cursor, El, TextEdit, Tx, el, row, spacer, text};
use serde_json::Value;
use taut_slack::lists::Kind;
use taut_slack::model::File;
use taut_slack::{Id, Ts};

use super::{item, load};
use crate::icons::Icon;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::theme;
use crate::ui::{self, Look};

/// The setting in which Slack keeps the list that got the last message.
const LAST: &str = "lists_add_to_list_default_list";

#[derive(Default)]
pub struct Ui {
    message: Option<(Id, Ts)>,
    query: TextEdit,
    lists: Option<Result<Vec<File>, String>>,
    chosen: Option<Id>,
}

impl Ui {
    /// Whether a person can pick this list.
    #[cfg(test)]
    pub fn has(&self, id: &Id) -> bool {
        let lists = self.lists.iter().flatten().flatten();
        lists.into_iter().any(|file| file.id == *id)
    }
}

/// Opens the window for a message.
pub fn open(s: &mut State, channel: &Id, ts: Ts, tx: &mut Tx) {
    let last = s.store().pref_text(LAST).to_owned();
    s.lists.keep = Ui {
        message: Some((channel.clone(), ts)),
        chosen: (!last.is_empty()).then(|| Id::new(&last)),
        ..Ui::default()
    };
    let params = vec![("types", "lists".to_owned()), ("count", "100".to_owned())];
    s.ask("files.list", params, |s, answer, _| {
        let lists = answer.map(|mut answer| {
            let files = match answer["files"].take() {
                Value::Array(files) => files,
                _ => Vec::new(),
            };
            let files = files.into_iter();
            files
                .filter_map(|file| serde_json::from_value::<File>(file).ok())
                .collect::<Vec<_>>()
        });
        let ui = &mut s.lists.keep;
        let is_there = |id: &Id| {
            let lists = lists.iter().flatten();
            lists.into_iter().any(|file| file.id == *id)
        };
        ui.chosen = ui.chosen.take().filter(is_there);
        ui.lists = Some(lists);
        if let Some(chosen) = ui.chosen.clone() {
            // Its fields say whether there is room for a message.
            load(s, &chosen);
        }
    });
    tx.instant();
    overlay::push(s, Overlay::ListKeep);
    tx.focus_when_shown("list-keep-search", false);
}

fn add(s: &mut State, tx: &mut Tx) {
    let ui = std::mem::take(&mut s.lists.keep);
    overlay::close(s, tx);
    if let (Some(place), Some(list)) = (ui.message, ui.chosen) {
        send(s, list, place, false);
    }
}

/// Makes a list with the message in it.
fn add_to_new(s: &mut State, tx: &mut Tx) {
    let ui = std::mem::take(&mut s.lists.keep);
    overlay::close(s, tx);
    let Some(place) = ui.message else { return };
    let params = vec![
        ("name", "Untitled list".to_owned()),
        ("template_id", "add_to_new_list".to_owned()),
    ];
    s.ask("lists.create", params, move |s, answer, tx| match answer {
        Ok(made) => {
            let list = Id::new(made["list"]["id"].as_str().unwrap_or_default());
            send(s, list, place, true);
        }
        Err(error) => s.toast(format!("Could not make a list. {error}"), tx),
    });
}

fn send(s: &mut State, list: Id, (channel, ts): (Id, Ts), is_new: bool) {
    let params = vec![
        ("list_id", list.to_string()),
        ("channel_id", channel.to_string()),
        ("message_ts", ts.to_string()),
    ];
    s.ask("lists.addToList", params, move |s, answer, tx| {
        let made = match answer {
            Ok(made) => made,
            Err(error) => {
                return s.toast(format!("Could not add the message. {error}"), tx);
            }
        };
        let cmd = s.store_mut().set_pref(LAST, list.as_str());
        s.send(cmd);
        super::open_page(s, &list, tx);
        if let Some(record) = made["record"]["id"].as_str().filter(|_| !is_new) {
            item::open(s, &list, record, tx);
        }
    });
}

pub fn view(s: &State) -> El {
    let ui = &s.lists.keep;
    let query = ui.query.text.trim().to_lowercase();
    let lines = match &ui.lists {
        None => vec![ui::loading("Loading your lists")],
        Some(Err(error)) => vec![ui::notice(Icon::CheckList, "The lists did not load", error)],
        Some(Ok(lists)) => {
            let fits = |file: &&File| file.label().to_lowercase().contains(&query);
            let found: Vec<El> = lists
                .iter()
                .filter(fits)
                .map(|file| line(file, ui.chosen.as_ref() == Some(&file.id)))
                .collect();
            if found.is_empty() {
                let hint = "Try different keywords, or create a new list.";
                vec![ui::notice(Icon::Search, "No results", hint)]
            } else {
                found
            }
        }
    };
    let chosen = ui.chosen.as_ref();
    let known = chosen.and_then(|id| s.lists.lists.get(id));
    let needs_field = known.is_some_and(|open| {
        let mut columns = open.list.columns.iter();
        !columns.any(|column| column.kind == Kind::Message)
    });
    let hint = needs_field.then(|| {
        el().w_full()
            .px(16.0)
            .py(12.0)
            .radius(8.0)
            .border(1.0, theme::border())
            .child(
                text("This list doesn’t have a message field. Continuing will automatically create one.")
                    .font(theme::BODY)
                    .color(theme::text())
                    .wrap(),
            )
    });
    let ok = ui::button("list-keep-add", "Add", Look::Primary);
    let ok = if chosen.is_some() {
        ok.default_button().on_press(add)
    } else {
        ui::off_button("list-keep-add", "Add")
    };
    let mut body = vec![
        ui::search_field(
            &ui.query,
            "list-keep-search",
            "Search by list name or keyword",
            |s| &mut s.lists.keep.query,
        ),
        ui::scroller("list-keep-lists").h(320.0).children(lines),
    ];
    body.extend(hint);
    let buttons = vec![
        ui::button("list-keep-new", "Create New List", Look::Plain).on_press(add_to_new),
        spacer(),
        ui::button("list-keep-cancel", "Cancel", Look::Plain).on_press(overlay::close),
        ok,
    ];
    ui::modal(
        "list-keep",
        "Add to list",
        520.0,
        body,
        buttons,
        overlay::close,
    )
}

fn line(file: &File, chosen: bool) -> El {
    let id = file.id.clone();
    let color = |normal| if chosen { theme::on_color() } else { normal };
    let line = row()
        .key(format!("list-keep-{id}"))
        .role("option")
        .label(file.label().to_owned())
        .a11y_selected(chosen)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .h(40.0)
        .px(12.0)
        .gap(10.0)
        .center_y()
        .radius(6.0)
        .child(Icon::CheckList.el(20.0, color(theme::link())))
        .child(
            text(file.label().to_owned())
                .font(theme::BODY)
                .color(color(theme::text()))
                .shrink()
                .truncate(),
        )
        .on_press(move |s: &mut State| {
            s.lists.keep.chosen = Some(id.clone());
            load(s, &id);
        });
    if chosen {
        line.fill(theme::selected())
    } else {
        line.hover_fill(theme::hover())
    }
}
