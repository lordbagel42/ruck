//! The window that finds a file for the tab of a channel, or a canvas or list for a message, and the
//! one that asks who may do what with it.

use std::rc::Rc;

use rune::{Align, Cursor, El, Side, TextEdit, Tx, col, el, row, spacer, text};
use taut_slack::Id;
use taut_slack::model::File;

use super::{Level, about, refresh, share};
use crate::channel_tabs::{self, Tab};
use crate::composer::{self, Spot};
use crate::files::{self, By, Entry, Sort};
use crate::icons::Icon;
use crate::lists;
use crate::menus::{self, Item};
use crate::messages;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::theme;
use crate::ui::{self, Look};

/// The kinds of files, as Slack's client names them and asks for them.
const KINDS: [(&str, &str); 8] = [
    (
        "All Files",
        "type:canvases type:lists type:pdfs type:documents type:spreadsheets type:presentations type:images -type:skill",
    ),
    ("Canvases", "type:quip -type:canvas_template"),
    ("Lists", "type:list -type:list_template"),
    ("PDFs", "type:pdfs"),
    ("Documents", "type:documents"),
    ("Spreadsheets", "type:spreadsheets"),
    ("Presentations", "type:presentations"),
    ("Images", "type:images"),
];
const CANVASES: usize = 1;
const LISTS: usize = 2;

#[derive(Default)]
pub struct Ui {
    channel: Id,
    /// The message that gets it, or none for a tab of the channel.
    spot: Option<Spot>,
    /// Which of [`KINDS`] shows.
    kind: usize,
    /// How many files of each kind fit the words.
    counts: [Option<usize>; KINDS.len()],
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
    /// The files that show, with their names.
    pub fn shown(&self) -> Vec<(Id, String)> {
        let files = self.list.entries().iter().map(|entry| &entry.file);
        files
            .map(|file| (file.id.clone(), file.label().to_owned()))
            .collect()
    }
}

/// Opens the window for a file that becomes a tab of a channel.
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
        kind: if lists { LISTS } else { CANVASES },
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
    count(s);
    tx.instant();
    overlay::push(s, Overlay::CanvasPick);
    tx.focus_when_shown("canvas-pick-search", false);
}

/// Asks Slack how many files of each kind have the typed words. Only the window for a tab shows it.
fn count(s: &mut State) {
    if s.documents.existing.spot.is_some() {
        return;
    }
    let words = s.documents.existing.query.text.trim().to_owned();
    for (at, (_, kind)) in KINDS.iter().enumerate().skip(1) {
        let query = format!("{words} {kind}");
        let params = vec![
            ("module", "files".to_owned()),
            ("query", query.trim().to_owned()),
            ("count", "1".into()),
        ];
        let words = words.clone();
        s.ask("search.modules.files", params, move |s, result, _| {
            let ui = &mut s.documents.existing;
            if ui.asked == words {
                let total = result.ok().and_then(|found| {
                    let total = found["pagination"]["total_count"].as_u64()?;
                    usize::try_from(total).ok()
                });
                ui.counts[at] = total;
            }
        });
    }
}

/// Asks Slack for the files with the typed words.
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
    let (shown, kind) = (ui.kind, KINDS[ui.kind].1);
    let (place, viewed) = match ui.kind {
        CANVASES => ("desktop_canvases_browser", "last_read"),
        LISTS => ("desktop_lists_browser", "last_read"),
        _ => ("desktop_files_browser", "last_engaged"),
    };
    let query = [&words, mine.as_str(), kind];
    let query = query.into_iter().filter(|part| !part.is_empty());
    let sort = match ui.sort {
        Sort::Viewed => viewed,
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
        if ui.asked != words || ui.by != by || ui.sort != sorted || ui.kind != shown {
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
                count(s);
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
    if !matches!(chosen_tab(s), Some(Tab::File(_))) {
        // It says who can open the canvas already.
        refresh(s, id);
    }
}

fn chosen(s: &State) -> Option<&File> {
    let ui = &s.documents.existing;
    let id = ui.chosen.as_ref()?;
    let files = ui.list.entries().iter().map(|entry| &entry.file);
    files.into_iter().find(|file| file.id == *id)
}

/// The tab that shows the chosen file.
fn chosen_tab(s: &State) -> Option<Tab> {
    let file = chosen(s)?;
    let id = file.id.clone();
    Some(if files::is_canvas(file) {
        Tab::Canvas(id)
    } else if files::is_list(file) {
        Tab::List(id)
    } else {
        Tab::File(id)
    })
}

/// Adds the file, or asks first where the channel cannot open it yet.
fn insert(s: &mut State, tx: &mut Tx) {
    let ui = &s.documents.existing;
    let (Some(id), channel) = (ui.chosen.clone(), ui.channel.clone()) else {
        return;
    };
    if let Some(spot) = ui.spot.clone() {
        let file = chosen(s).cloned();
        overlay::close(s, tx);
        if let Some(file) = file {
            let level = share::most(about(s, &id));
            composer::extras::add_file(s, &spot, file, level, tx);
        }
        return;
    }
    let Some(tab) = chosen_tab(s) else { return };
    overlay::close(s, tx);
    let store = s.store();
    let tabs = store.channel(&channel).map(|channel| &channel.tabs);
    let is_tab = tabs.is_some_and(|tabs| tabs.iter().any(|tab| tab.file.as_ref() == Some(&id)));
    drop(store);
    if is_tab {
        return channel_tabs::show(s, tab, tx);
    }
    let known = about(s, &id);
    let is_shared = |known: &super::About| known.channels.iter().any(|(id, _)| *id == channel);
    if matches!(tab, Tab::File(_)) || known.is_some_and(is_shared) {
        channel_tabs::add_file(s, channel, tab, None);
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
    let (level, tab) = (level(s), chosen_tab(s));
    let ui = std::mem::take(&mut s.documents.existing);
    overlay::close(s, tx);
    if let Some(tab) = tab {
        channel_tabs::add_file(s, ui.channel, tab, Some(level.name()));
    }
}

pub fn view(s: &State) -> El {
    let ui = &s.documents.existing;
    if ui.spot.is_none() {
        return tab_view(s);
    }
    let (hint, search, title, new) = if ui.kind == LISTS {
        (
            "Try different keywords, or create a new list.",
            "Search by list name or keyword",
            "Attach a list",
            "Create New List",
        )
    } else {
        (
            "Try different keywords, or create a new canvas.",
            "Search for canvases",
            "Attach a canvas",
            "Create New Canvas",
        )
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
    let lists = ui.kind == LISTS;
    let buttons = vec![
        new.on_press(move |s: &mut State, tx: &mut Tx| {
            overlay::close(s, tx);
            if lists {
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

/// The window for a tab: the kinds of files at the left, and the files beside them.
fn tab_view(s: &State) -> El {
    let ui = &s.documents.existing;
    let hint = "You may want to try adjusting your filters.";
    let last = ui.list.entries().len().saturating_sub(1);
    let lines = match ui.list.notice("No results", hint) {
        Some(notice) => vec![notice],
        None => {
            let lines = ui.list.entries().iter().enumerate().map(|(at, entry)| {
                let chosen = ui.chosen.as_ref() == Some(&entry.file.id);
                let line = line(s, entry, chosen).px(12.0);
                let under = if at == last { 0.0 } else { 1.0 };
                line.border_sides([0.0, 0.0, under, 0.0], theme::border())
            });
            let edge = col().w_full().radius(12.0).clip_rounded(12.0);
            vec![edge.border(1.0, theme::border()).children(lines)]
        }
    };
    let add = "canvas-pick-insert";
    let ok = if ui.chosen.is_some() {
        let ok = ui::button(add, "Add Tab", Look::Primary);
        ok.default_button().on_press(insert)
    } else {
        ui::off_button(add, "Add Tab")
    };
    let new = ui::button("canvas-pick-new", "+ Create New", Look::Plain).on_press(new_menu);
    let buttons = vec![
        new,
        spacer(),
        ui::button("canvas-pick-cancel", "Cancel", Look::Plain).on_press(overlay::close),
        ok,
    ];
    let search = match ui.kind {
        0 => "Search files".to_owned(),
        3 => "Search PDFs".to_owned(),
        kind => format!("Search {}", KINDS[kind].0.to_lowercase()),
    };
    let sides = row()
        .w_full()
        .gap(22.0)
        .items_start()
        .child(kinds(ui))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(8.0)
                .child(filters(ui).pr(8.0))
                .child(
                    ui::scroller("canvas-pick-list")
                        .h(400.0)
                        .w_full()
                        .pr(8.0)
                        .children(lines),
                ),
        );
    let body = vec![
        ui::search_field(&ui.query, "canvas-pick-search", &search, |s| {
            &mut s.documents.existing.query
        }),
        sides,
    ];
    ui::modal(
        "canvas-pick",
        "Add a tab",
        950.0,
        body,
        buttons,
        overlay::close,
    )
}

fn new_menu(s: &mut State, tx: &mut Tx) {
    let channel = s.documents.existing.channel.clone();
    let [blank, list, template] = [(); 3].map(|()| channel.clone());
    let rows = vec![
        Item::new("Canvas", Icon::Canvas, move |s, tx| {
            overlay::close(s, tx);
            channel_tabs::begin_canvas(s, &blank);
        })
        .into(),
        Item::new("List", Icon::CheckList, move |s, tx| {
            overlay::close(s, tx);
            lists::templates::open(s, Some(list.clone()), tx);
        })
        .into(),
        Item::new("Canvas from a template", Icon::Group, move |s, tx| {
            overlay::close(s, tx);
            let to = super::templates::To::Channel(template.clone());
            super::templates::open(s, to, tx);
        })
        .into(),
    ];
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, "canvas-pick-new", Side::Bottom, Align::Start);
}

fn kinds(ui: &Ui) -> El {
    let line = |at: usize| {
        let on = ui.kind == at;
        let (name, _) = KINDS[at];
        let ink = |normal| if on { theme::on_color() } else { normal };
        let font = if on { theme::LABEL_BOLD } else { theme::LABEL };
        let words = |words: String, color| text(words).font(font).color(color);
        let mark = match at {
            0 => el().child(Icon::Slack.el(16.0, ink(theme::muted()))),
            _ if on => el(),
            // The line that joins the kinds.
            _ => el().child(el().w(2.0).h(32.0).fill(theme::border())),
        };
        let count = ui.counts[at].map(|count| words(short(count), ink(theme::muted())));
        let line = row()
            .key(format!("canvas-pick-kind-{at}"))
            .role("button")
            .label(format!("Search all {name} in Slack"))
            .a11y_selected(on)
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .w_full()
            .h(32.0)
            .pl(8.0)
            .pr(16.0)
            .gap(8.0)
            .center_y()
            .radius(4.0)
            .child(mark.w(20.0).center())
            .child(words(name.to_owned(), ink(theme::text())))
            .child(spacer())
            .children(count)
            .on_press(move |s: &mut State| {
                let ui = &mut s.documents.existing;
                ui.kind = at;
                ui.chosen = None;
                ui.list = files::List::loading();
                find(s);
            });
        if on {
            line.fill(theme::accent())
        } else {
            line.hover_fill(theme::hover())
        }
    };
    let lines = (0..KINDS.len()).map(line);
    col().w(284.0).ml(-20.0).children(lines)
}

/// A number as Slack writes it beside a kind of files, such as `1k`.
fn short(count: usize) -> String {
    match count {
        0..1000 => count.to_string(),
        _ => format!("{}k", count / 1000),
    }
}

/// Whose files show, and in which order.
fn filters(ui: &Ui) -> El {
    let by = |key: &'static str, label: &str, by: By| {
        ui::chip(key, None, label, ui.by == by, false)
            .radius(4.0)
            .on_press(move |s: &mut State| {
                s.documents.existing.by = by;
                find(s);
            })
    };
    let all = match (&ui.spot, ui.kind) {
        (None, _) => "All",
        (_, LISTS) => "All lists",
        _ => "All canvases",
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
        .child(if entry.file.is_image() {
            messages::files::square(s, entry.file.picture_url(), 36.0, 8.0)
        } else {
            messages::files::tile(&entry.file)
        })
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
    let noun = match chosen_tab(s) {
        Some(Tab::List(_)) => "list",
        _ => "canvas",
    };
    let title = format!("Share this {noun}?");
    let body = format!("When you share a {noun} here, anyone in {place} can access it.");
    ui::modal(
        "canvas-tab-share",
        &title,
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
