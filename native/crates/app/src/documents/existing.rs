//! The window that finds a canvas or a list, for the tab of a channel or for a message, and the one
//! that asks who may do what with it.

use std::rc::Rc;

use rune::{Align, Cursor, El, Side, TextEdit, Tx, col, el, row, spacer, text};
use taut_slack::Id;

use super::{Level, about, refresh, share};
use crate::channel_tabs::{self, Tab};
use crate::composer::{self, Spot};
use crate::files::{self, By, Entry, Sort};
use crate::menus::{self, Item};
use crate::messages;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::theme;
use crate::ui::{self, Look};

#[derive(Default)]
pub struct Ui {
    channel: Id,
    /// The message that gets it, or none for a tab of the channel.
    spot: Option<Spot>,
    /// It looks for lists, and not for canvases.
    lists: bool,
    by: By,
    sort: Sort,
    query: TextEdit,
    /// What the list is for.
    asked: String,
    typed: Option<(String, f64)>,
    list: files::List,
    chosen: Option<Id>,
    level: Option<Level>,
}

#[cfg(test)]
impl Ui {
    /// The canvases that show, with their names.
    pub fn shown(&self) -> Vec<(Id, String)> {
        let files = self.list.entries().iter().map(|entry| &entry.file);
        files
            .map(|file| (file.id.clone(), file.label().to_owned()))
            .collect()
    }
}

/// Opens the window for a canvas that becomes a tab of a channel.
pub fn open(s: &mut State, channel: &Id, tx: &mut Tx) {
    let ui = Ui {
        channel: channel.clone(),
        ..Ui::default()
    };
    show(s, ui, tx);
}

/// Opens the window for a canvas or a list that goes with a message.
pub fn attach(s: &mut State, spot: &Spot, lists: bool, tx: &mut Tx) {
    let ui = Ui {
        channel: spot.channel.clone(),
        spot: Some(spot.clone()),
        lists,
        ..Ui::default()
    };
    show(s, ui, tx);
}

fn show(s: &mut State, ui: Ui, tx: &mut Tx) {
    s.documents.existing = Ui {
        list: files::List::loading(),
        ..ui
    };
    find(s);
    tx.instant();
    overlay::push(s, Overlay::CanvasPick);
    tx.focus_when_shown("canvas-pick-search", false);
}

/// Asks Slack for the canvases or lists with the typed words.
fn find(s: &mut State) {
    let me = s.store().me.clone();
    let ui = &mut s.documents.existing;
    let words = ui.query.text.trim().to_owned();
    ui.asked.clone_from(&words);
    ui.typed = None;
    let mine = match ui.by {
        By::Me => format!("from:<@{me}>"),
        By::Anyone | By::Others => String::new(),
    };
    let (kind, place) = if ui.lists {
        ("type:list", "desktop_lists_browser")
    } else {
        ("type:quip", "desktop_canvases_browser")
    };
    let query = [&words, mine.as_str(), kind];
    let query = query.into_iter().filter(|part| !part.is_empty());
    let sort = match ui.sort {
        Sort::Viewed => "last_read",
        Sort::Updated => "timestamp",
    };
    let others = ui.by == By::Others;
    let (by, sorted) = (ui.by, ui.sort);
    let params = vec![
        ("module", "files".to_owned()),
        ("query", query.collect::<Vec<_>>().join(" ")),
        ("count", "50".into()),
        ("sort", sort.into()),
        ("sort_dir", "desc".into()),
        ("search_context", place.into()),
        ("search_only_my_channels", others.to_string()),
        ("shared_with_you", if others { "1" } else { "0" }.into()),
    ];
    s.ask("search.modules.files", params, move |s, result, _| {
        let ui = &mut s.documents.existing;
        if ui.asked != words || ui.by != by || ui.sort != sorted {
            return;
        }
        ui.list.land(result);
        let is_there = |id: &Id| ui.list.entries().iter().any(|entry| entry.file.id == *id);
        ui.chosen = ui.chosen.take().filter(is_there);
    });
}

/// Searches once the user stops typing.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) {
    if !matches!(s.overlay, Some(Overlay::CanvasPick)) {
        return;
    }
    let ui = &mut s.documents.existing;
    let words = ui.query.text.trim();
    if ui.asked == words {
        ui.typed = None;
        return;
    }
    match &ui.typed {
        Some((waiting, at)) if waiting == words => {
            if now >= *at {
                find(s);
            }
        }
        _ => {
            ui.typed = Some((words.to_owned(), now + files::PAUSE));
            tx.wake_at(now + files::PAUSE);
        }
    }
}

fn choose(s: &mut State, id: &Id) {
    s.documents.existing.chosen = Some(id.clone());
    // It says who can open the canvas already.
    refresh(s, id);
}

/// Adds the canvas, or asks first where the channel cannot open it yet.
fn insert(s: &mut State, tx: &mut Tx) {
    let ui = &s.documents.existing;
    let (Some(id), channel) = (ui.chosen.clone(), ui.channel.clone()) else {
        return;
    };
    if let Some(spot) = ui.spot.clone() {
        let entries = ui.list.entries().iter();
        let file = entries.map(|entry| &entry.file).find(|file| file.id == id);
        let file = file.cloned();
        overlay::close(s, tx);
        if let Some(file) = file {
            let level = share::most(about(s, &id));
            composer::extras::add_file(s, &spot, file, level, tx);
        }
        return;
    }
    overlay::close(s, tx);
    let store = s.store();
    let tabs = store.channel(&channel).map(|channel| &channel.tabs);
    let is_tab = tabs.is_some_and(|tabs| tabs.iter().any(|tab| tab.file.as_ref() == Some(&id)));
    drop(store);
    if is_tab {
        return channel_tabs::show(s, Tab::Canvas(id), tx);
    }
    let known = about(s, &id);
    if known.is_some_and(|known| known.channels.iter().any(|(id, _)| *id == channel)) {
        channel_tabs::add_file(s, channel, Tab::Canvas(id), None);
    } else {
        overlay::push(s, Overlay::CanvasShare);
    }
}

fn level(s: &State) -> Level {
    let ui = &s.documents.existing;
    let known = ui.chosen.as_ref().and_then(|id| about(s, id));
    ui.level.unwrap_or(share::most(known))
}

fn share(s: &mut State, tx: &mut Tx) {
    let level = level(s);
    let ui = std::mem::take(&mut s.documents.existing);
    overlay::close(s, tx);
    if let Some(id) = ui.chosen {
        channel_tabs::add_file(s, ui.channel, Tab::Canvas(id), Some(level.name()));
    }
}

pub fn view(s: &State) -> El {
    let ui = &s.documents.existing;
    let (hint, search, title, new) = match (ui.lists, &ui.spot) {
        (true, _) => (
            "Try different keywords, or create a new list.",
            "Search by list name or keyword",
            "Attach a list",
            "Create New List",
        ),
        (false, spot) => (
            "Try different keywords, or create a new canvas.",
            "Search for canvases",
            match spot {
                Some(_) => "Attach a canvas",
                None => "Add a canvas",
            },
            "Create New Canvas",
        ),
    };
    let entries = ui.list.entries();
    let lines = match ui.list.notice("No results", hint) {
        Some(notice) => vec![notice],
        None => entries
            .iter()
            .map(|entry| line(s, entry, ui.chosen.as_ref() == Some(&entry.file.id)))
            .collect(),
    };
    let ok = ui::button("canvas-pick-insert", "Insert", Look::Primary);
    let ok = if ui.chosen.is_some() {
        ok.default_button().on_press(insert)
    } else {
        ui::off_button("canvas-pick-insert", "Insert")
    };
    let new = ui::button("canvas-pick-new", new, Look::Plain);
    let (channel, lists) = (ui.channel.clone(), ui.lists);
    let to_tab = ui.spot.is_none();
    let buttons = vec![
        new.on_press(move |s: &mut State, tx: &mut Tx| {
            overlay::close(s, tx);
            if to_tab {
                channel_tabs::begin_canvas(s, &channel);
            } else if lists {
                files::new_list(s, tx);
            } else {
                files::new_canvas(s);
            }
        }),
        spacer(),
        ui::button("canvas-pick-cancel", "Cancel", Look::Plain).on_press(overlay::close),
        ok,
    ];
    let body = vec![
        ui::search_field(&ui.query, "canvas-pick-search", search, |s| {
            &mut s.documents.existing.query
        }),
        filters(ui),
        // The lines reach the edges of the window.
        ui::scroller("canvas-pick-list")
            .h(360.0)
            .w(650.0)
            .mx(-24.0)
            .children(lines),
    ];
    ui::modal("canvas-pick", title, 650.0, body, buttons, overlay::close)
}

/// Whose canvases show, and in which order.
fn filters(ui: &Ui) -> El {
    let by = |key: &'static str, label: &str, by: By| {
        ui::chip(key, None, label, ui.by == by, false)
            .radius(4.0)
            .on_press(move |s: &mut State| {
                s.documents.existing.by = by;
                find(s);
            })
    };
    let all = if ui.lists {
        "All lists"
    } else {
        "All canvases"
    };
    let sort = ui::chip("canvas-pick-sort", None, ui.sort.label(), false, true)
        .radius(4.0)
        .on_press(|s: &mut State, tx: &mut Tx| {
            let rows = [Sort::Viewed, Sort::Updated].map(|sort| {
                let set = move |s: &mut State, _: &mut Tx| {
                    s.documents.existing.sort = sort;
                    find(s);
                };
                let now = s.documents.existing.sort == sort;
                Item::plain(sort.label(), set).checked(now).into()
            });
            menus::show(s, rows.into(), [0.0; 2], tx);
            menus::beside(s, "canvas-pick-sort", Side::Bottom, Align::Start);
        });
    row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(by("canvas-pick-all", all, By::Anyone))
        .child(by("canvas-pick-others", "Shared with you", By::Others))
        .child(by("canvas-pick-mine", "Created by you", By::Me))
        .child(spacer())
        .child(sort)
}

fn line(s: &State, entry: &Entry, chosen: bool) -> El {
    let id = entry.file.id.clone();
    let color = |normal| if chosen { theme::on_color() } else { normal };
    let words = |words: String, font, ink| text(words).font(font).color(ink).shrink().truncate();
    let title = entry.file.label().to_owned();
    let line = row()
        .key(format!("canvas-pick-{id}"))
        .role("option")
        .label(title.clone())
        .a11y_selected(chosen)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .h(60.0)
        .px(24.0)
        .gap(12.0)
        .center_y()
        .child(messages::files::tile(&entry.file))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(words(title, theme::BODY_BOLD, color(theme::body())))
                .child(words(
                    entry.seen(s, s.documents.existing.sort),
                    theme::LABEL,
                    color(theme::muted()),
                )),
        )
        .on_press(move |s: &mut State| choose(s, &id));
    if chosen {
        line.fill(theme::accent())
    } else {
        line.hover_fill(theme::hover())
    }
}

/// Says who will see the canvas, and asks for what they may do.
pub fn share_view(s: &State) -> El {
    let ui = &s.documents.existing;
    let known = ui.chosen.as_ref().and_then(|id| about(s, id));
    let (most, now) = (share::most(known), level(s));
    let pick = ui::select("canvas-tab-level", now.label())
        .label("Access Level")
        .w(150.0)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let row = |next: Level| {
                let run = move |s: &mut State, _: &mut Tx| s.documents.existing.level = Some(next);
                Item::plain(next.label(), run).checked(next == now).into()
            };
            share::levels(s, "canvas-tab-level".into(), most, row, tx);
        });
    let place = ui::place_name(s, &ui.channel);
    let body = format!("When you share a canvas here, anyone in {place} can access it.");
    ui::modal(
        "canvas-tab-share",
        "Share this canvas?",
        520.0,
        vec![
            el().w_full().child(
                text(body)
                    .font(theme::BODY)
                    .color(theme::text())
                    .shrink()
                    .wrap(),
            ),
        ],
        vec![
            pick,
            spacer(),
            ui::button("canvas-tab-cancel", "Cancel", Look::Plain).on_press(overlay::close),
            ui::button("canvas-tab-ok", "Share", Look::Primary)
                .default_button()
                .on_press(share),
        ],
        overlay::close,
    )
}

/// The window, and the question after it, for snapshots.
pub fn scene(s: &mut State, tx: &mut Tx) {
    channel_tabs::add_existing(s, tx);
    pick_first(s, Rc::new(|_, _| {}));
}

pub fn share_scene(s: &mut State, tx: &mut Tx) {
    channel_tabs::add_existing(s, tx);
    pick_first(s, Rc::new(insert));
}

fn pick_first(s: &mut State, then: overlay::Run) {
    s.ask("api.test", Vec::new(), move |s, _, tx| {
        let entries = s.documents.existing.list.entries();
        match entries.get(1).map(|entry| entry.file.id.clone()) {
            Some(id) => {
                choose(s, &id);
                then(s, tx);
            }
            None => pick_first(s, then),
        }
    });
}
