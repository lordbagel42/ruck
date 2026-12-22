//! The sections of the Files sidebar, into which each person sorts files, and the star on a file.
//! Slack calls them collections. A file is in one section at most.

use std::cmp::Reverse;
use std::rc::Rc;

use rune::{Align, Cursor, El, PayloadHoverPhase, PointerPress, Side, Tx, col, el, text};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Value, json};
use taut_slack::Id;
use taut_slack::model::File;

use crate::cards::Load;
use crate::files::{self, Entry};
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::messages::{self, body};
use crate::overlay;
use crate::state::{Page, State, Tab};
use crate::{canvas, documents, lists, sections, sidebar, theme, ui};

#[derive(Clone)]
struct Section {
    id: String,
    name: String,
    emoji: String,
    /// The section "Starred", which nobody can rename or delete.
    starred: bool,
    sort: String,
    closed: bool,
    /// The file that came last is first.
    files: Vec<Id>,
}

#[derive(Default)]
pub struct Ui {
    load: Load,
    all: Vec<Section>,
    /// What is known about the files in the sections.
    known: FxHashMap<Id, Entry>,
    asked: FxHashSet<Id>,
    /// The files that the user picked while the sidebar changes. `None` is the normal sidebar.
    picked: Option<FxHashSet<Id>>,
    /// The section under the thing that the user drags.
    over: Option<String>,
}

/// How a section can sort its files, as Slack names it.
const SORTS: [(&str, &str); 4] = [
    ("Last viewed", "recently_viewed"),
    ("Last updated", "last_updated"),
    ("A-Z", "alpha"),
    ("Date added", "date_added"),
];

/// A file and a section that the user drags.
struct MovedFile(Id);
struct MovedSection(String);

fn ui(s: &State) -> &Ui {
    &s.files_page.sections
}

fn ui_mut(s: &mut State) -> &mut Ui {
    &mut s.files_page.sections
}

impl Section {
    fn new(value: &Value) -> Option<Self> {
        let text = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
        let files = value["files"].as_array().into_iter().flatten();
        let mut files: Vec<_> = files
            .filter_map(|file| {
                let at = file["position"].as_str().unwrap_or_default();
                Some((at.to_owned(), Id::new(file["id"].as_str()?)))
            })
            .collect();
        files.sort_by(|a, b| b.0.cmp(&a.0));
        Some(Self {
            id: value["id"].as_str()?.to_owned(),
            name: text("name"),
            emoji: text("emoji"),
            starred: value["type"] == "starred",
            sort: text("sort"),
            closed: value["is_collapsed"] == true,
            files: files.into_iter().map(|(_, id)| id).collect(),
        })
    }

    fn mark(&self, s: &State, color: rune::Color) -> El {
        if self.emoji.is_empty() {
            self.icon().el(16.0, color)
        } else {
            body::emoji(s, &self.emoji, 16.0)
        }
    }

    fn icon(&self) -> Icon {
        if self.starred {
            Icon::Star
        } else {
            Icon::Section
        }
    }
}

/// The ID of the section with this name.
#[cfg(test)]
pub fn id(s: &State, name: &str) -> String {
    let section = ui(s).all.iter().find(|section| section.name == name);
    section.expect("a section").id.clone()
}

/// Loads the sections for the menu of a file, if they are not here yet.
pub fn ready(s: &mut State) {
    if matches!(ui(s).load, Load::Never | Load::Failed(_)) {
        load(s);
    }
}

/// Loads the sections, and what they hold.
pub fn load(s: &mut State) {
    if ui(s).load != Load::Done {
        ui_mut(s).load = Load::Now;
    }
    let params = vec![("include_recently_viewed", "true".to_owned())];
    s.ask("files.collections.list", params, |s, result, _| {
        let ui = ui_mut(s);
        match result {
            Ok(found) => {
                let all = found["collections"].as_array().into_iter().flatten();
                ui.all = all
                    .filter(|value| value["type"] != "recently_viewed")
                    .filter_map(Section::new)
                    .collect();
                ui.load = Load::Done;
                learn(s);
            }
            // What is here stays.
            Err(error) if ui.load != Load::Done => ui.load = Load::Failed(error),
            Err(_) => {}
        }
    });
}

/// Asks for the files in open sections about which nothing is known.
fn learn(s: &mut State) {
    let open = ui(s).all.iter().filter(|section| !section.closed);
    let files: Vec<Id> = open.flat_map(|section| section.files.clone()).collect();
    for id in files {
        if ui(s).known.contains_key(&id) {
            continue;
        }
        if let Some(entry) = s.files_page.entry(&id).cloned() {
            ui_mut(s).known.insert(id, entry);
            continue;
        }
        if !ui_mut(s).asked.insert(id.clone()) {
            continue;
        }
        let params = vec![("file", id.to_string())];
        s.ask("files.info", params, move |s, result, _| {
            let entry = result.ok().and_then(|found| Entry::new(&found["file"]));
            // A file that is gone has no line.
            if let Some(entry) = entry {
                ui_mut(s).known.insert(id, entry);
            }
        });
    }
}

/// The section of a file.
fn section_of<'a>(s: &'a State, file: &Id) -> Option<&'a Section> {
    let mut all = ui(s).all.iter();
    all.find(|section| section.files.contains(file))
}

fn section<'a>(s: &'a State, id: &str) -> Option<&'a Section> {
    ui(s).all.iter().find(|section| section.id == id)
}

/// Asks Slack for a change that the sidebar shows already.
fn change(s: &mut State, what: &'static str, method: &'static str, params: Vec<(&str, String)>) {
    s.ask(method, params, move |s, result, tx| {
        if let Err(error) = result {
            s.toast(format!("Could not {what}. {error}"), tx);
            load(s);
        }
    });
}

fn put(s: &mut State, file: &Id, to: &str) {
    for section in &mut ui_mut(s).all {
        section.files.retain(|one| one != file);
        if section.id == to {
            section.files.insert(0, file.clone());
        }
    }
    learn(s);
    let params = vec![
        ("file_id", file.to_string()),
        ("collection_id", to.to_owned()),
    ];
    change(s, "move the file", "files.favorites.add", params);
}

fn take(s: &mut State, file: &Id, from: &str) {
    for section in &mut ui_mut(s).all {
        if section.id == from {
            section.files.retain(|one| one != file);
        }
    }
    let params = vec![
        ("file_id", file.to_string()),
        ("collection_id", from.to_owned()),
    ];
    change(
        s,
        "take the file out of its section",
        "files.favorites.remove",
        params,
    );
}

/// Puts each file back to where it was.
fn back(s: &mut State, before: &[(Id, Option<String>)]) {
    for (file, old) in before {
        let now = section_of(s, file).map(|section| section.id.clone());
        match (old, now) {
            (Some(old), _) => put(s, file, old),
            (None, Some(now)) => take(s, file, &now),
            (None, None) => {}
        }
    }
}

fn places(s: &State, files: &[Id]) -> Vec<(Id, Option<String>)> {
    let place = |file: &Id| {
        let section = section_of(s, file);
        (file.clone(), section.map(|section| section.id.clone()))
    };
    files.iter().map(place).collect()
}

fn move_to(s: &mut State, files: &[Id], to: &str, tx: &mut Tx) {
    let before = places(s, files);
    for file in files {
        put(s, file, to);
    }
    let news = if ui(s).picked.is_some() {
        ui_mut(s).picked = Some(FxHashSet::default());
        format!("Moved {}.", ui::count(files.len(), "file"))
    } else {
        let name = section(s, to).map_or("", |section| &section.name);
        let file = files.first().and_then(|file| {
            let known = ui(s).known.get(file).map(|entry| entry.file.label());
            known.or_else(|| documents::title(s, file))
        });
        let file = file.unwrap_or("the file");
        format!("Added {file} to {name}.")
    };
    let button: (_, overlay::Run) = if s.tab == Tab::Files {
        ("Undo", Rc::new(move |s, _| back(s, &before)))
    } else {
        ("View", Rc::new(|s, tx| s.open_tab(Tab::Files, tx)))
    };
    overlay::toast_with(s, news, Some(button), tx);
}

/// Takes the picked files out of their sections.
fn clear_out(s: &mut State, files: &[Id], tx: &mut Tx) {
    let before = places(s, files);
    for (file, from) in &before {
        if let Some(from) = from {
            take(s, file, from);
        }
    }
    ui_mut(s).picked = None;
    let count = ui::count(files.len(), "file");
    overlay::toast_with(
        s,
        format!("Removed {count} from their sections."),
        Some(("Undo", Rc::new(move |s, _| back(s, &before)))),
        tx,
    );
}

/// The sections that these files can move to.
fn move_rows(s: &State, files: Vec<Id>, picked: bool) -> Vec<Row> {
    // The files that the user picked can come from many places.
    let now = files.first().filter(|_| !picked);
    let now = now.and_then(|file| section_of(s, file)).cloned();
    let files: Rc<[Id]> = files.into();
    let here = |section: &Section| now.as_ref().is_some_and(|now| now.id == section.id);
    let mut rows = vec![Row::Heading("Move to…".into())];
    for section in &ui(s).all {
        let (files, id, on) = (files.clone(), section.id.clone(), here(section));
        let run = move |s: &mut State, tx: &mut Tx| {
            if on {
                take(s, &files[0], &id);
            } else {
                move_to(s, &files, &id, tx);
            }
        };
        let item = Item::new(section.name.clone(), section.icon(), run);
        rows.push(item.emoji(&section.emoji).checked(on).into());
    }
    rows.push(Row::Line);
    let new = files.clone();
    let create = move |s: &mut State, tx: &mut Tx| edit(s, None, new.to_vec(), tx);
    rows.push(Item::new("Create section", Icon::Plus, create).into());
    if let Some(now) = now {
        let label = format!("Remove from {}", now.name);
        let run = move |s: &mut State, _: &mut Tx| take(s, &files[0], &now.id);
        rows.push(Item::plain(label, run).into());
    }
    rows
}

/// Opens the window with the name of a section. A new section takes these files.
fn edit(s: &mut State, id: Option<&str>, files: Vec<Id>, tx: &mut Tx) {
    let known = id.and_then(|id| section(s, id));
    let (name, emoji) = known.map_or_else(Default::default, |section| {
        (section.name.clone(), section.emoji.clone())
    });
    sections::edit_files(s, id.map(str::to_owned), &name, emoji, files.into(), tx);
}

/// Makes a section for the files, or changes the name of one.
pub fn save(s: &mut State, id: Option<String>, name: String, emoji: String, files: Rc<[Id]>) {
    let mut params = vec![("name", name.clone())];
    if !emoji.is_empty() || id.is_some() {
        params.push(("emoji", emoji.clone()));
    }
    if let Some(id) = id {
        let mut all = ui_mut(s).all.iter_mut();
        if let Some(section) = all.find(|section| section.id == id) {
            (section.name, section.emoji) = (name, emoji);
        }
        params.push(("collection", id));
        change(s, "change the section", "files.collections.update", params);
        return;
    }
    s.ask("files.collections.create", params, move |s, result, tx| {
        let made = match result {
            Ok(found) => Section::new(&found["collections"][0]),
            Err(error) => {
                s.toast(format!("Could not make the section. {error}"), tx);
                return;
            }
        };
        let Some(made) = made else { return load(s) };
        let id = made.id.clone();
        ui_mut(s).all.push(made);
        if !files.is_empty() {
            move_to(s, &files, &id, tx);
        }
    });
}

fn delete(s: &mut State, id: &str) {
    let Some(name) = section(s, id).map(|section| section.name.clone()) else {
        return;
    };
    let id = id.to_owned();
    let ask = overlay::Confirm {
        title: "Delete sidebar section?".into(),
        text: format!("Are you sure you want to delete {name}?"),
        ok: "Confirm".into(),
        danger: false,
        run: Rc::new(move |s, _| {
            ui_mut(s).all.retain(|section| section.id != id);
            let params = vec![("collection", id.clone())];
            change(s, "delete the section", "files.collections.delete", params);
        }),
    };
    overlay::confirm(s, ask);
}

pub fn toggle(s: &mut State, id: &str) {
    let mut all = ui_mut(s).all.iter_mut();
    let Some(section) = all.find(|section| section.id == id) else {
        return;
    };
    section.closed = !section.closed;
    let params = vec![
        ("collection", id.to_owned()),
        ("is_collapsed", section.closed.to_string()),
    ];
    change(s, "change the section", "files.collections.update", params);
    learn(s);
}

/// Moves a section to the place of another one.
fn shift(s: &mut State, id: &str, to: &str) {
    let all = &mut ui_mut(s).all;
    let at = |id: &str| all.iter().position(|section| section.id == id);
    let (Some(from), Some(to)) = (at(id), at(to)) else {
        return;
    };
    if from == to {
        return;
    }
    let moved = all.remove(from);
    all.insert(to, moved);
    let beside = |at: Option<usize>| {
        let section = at.and_then(|at| all.get(at));
        section
            .map(|section| section.id.clone())
            .unwrap_or_default()
    };
    let params = vec![
        ("target_collection", id.to_owned()),
        // For Slack, the left one is below and the right one is above.
        ("left_collection", beside(Some(to + 1))),
        ("right_collection", beside(to.checked_sub(1))),
    ];
    change(s, "move the section", "files.collections.reorder", params);
}

/// Makes a canvas or a list in a section, and opens it.
fn new_file(s: &mut State, section: String, list: bool) {
    let (method, params, open): (_, _, fn(&mut State, &Id, &mut Tx)) = if list {
        let params = vec![("name", "Untitled list".to_owned())];
        ("lists.create", params, lists::open_page)
    } else {
        let content = json!({"type": "markdown", "markdown": ""});
        let params = vec![
            ("title", String::new()),
            ("document_content", content.to_string()),
        ];
        ("canvases.create", params, canvas::open_page)
    };
    s.ask(method, params, move |s, result, tx| match result {
        Ok(made) => {
            let id = made["canvas_id"].as_str().or(made["list"]["id"].as_str());
            let id = Id::new(id.unwrap_or_default());
            put(s, &id, &section);
            open(s, &id, tx);
        }
        Err(error) => s.toast(format!("Could not make the file. {error}"), tx),
    });
}

fn section_rows(s: &State, id: &str) -> Vec<Row> {
    let Some(section) = section(s, id) else {
        return Vec::new();
    };
    let now = match section.sort.as_str() {
        "" => "date_added",
        sort => sort,
    };
    let sorts: Vec<_> = SORTS.map(|(label, sort)| (label, sort, sort == now)).into();
    let sorted = id.to_owned();
    let sorts = move |_: &State| {
        let sorts = sorts.iter().map(|(label, sort, on)| {
            let (id, sort) = (sorted.clone(), *sort);
            let run = move |s: &mut State, _: &mut Tx| {
                let mut all = ui_mut(s).all.iter_mut();
                if let Some(section) = all.find(|section| section.id == id) {
                    sort.clone_into(&mut section.sort);
                }
                let params = vec![("collection", id.clone()), ("sort", sort.to_owned())];
                change(s, "sort the section", "files.collections.update", params);
            };
            Item::plain(*label, run).checked(*on).into()
        });
        sorts.collect()
    };
    let sorts = Row::from(Item::more("Sort by", sorts));
    if section.starred {
        return vec![sorts];
    }
    let [canvas, list, renamed, gone] = [(); 4].map(|()| id.to_owned());
    vec![
        Row::Heading("Create…".into()),
        Item::new("New canvas", Icon::AddCanvas, move |s, _| {
            new_file(s, canvas.clone(), false);
        })
        .into(),
        Item::new("New list", Icon::CheckList, move |s, _| {
            new_file(s, list.clone(), true);
        })
        .into(),
        new_section().into(),
        Row::Line,
        Item::new("Rename section", Icon::Edit, move |s, tx| {
            edit(s, Some(&renamed), Vec::new(), tx);
        })
        .into(),
        sorts,
        Row::Line,
        Item::new("Delete section", Icon::Trash, move |s, _| delete(s, &gone))
            .danger()
            .into(),
    ]
}

/// The item that makes an empty section.
pub fn new_section() -> Item {
    let create = |s: &mut State, tx: &mut Tx| edit(s, None, Vec::new(), tx);
    Item::new("Sidebar section", Icon::Section, create)
}

/// The star of a file, which picks its section.
pub fn star(s: &State, file: &File) -> El {
    let key = format!("file-star-{}", file.id);
    let (id, anchor) = (file.id.clone(), key.clone());
    let button = ui::plain_button(key, "Move file")
        .size(28.0, 28.0)
        .hover_fill(theme::hover())
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let rows = move_rows(s, vec![id.clone()], false);
            menus::show(s, rows, [0.0; 2], tx);
            menus::width(s, 300.0);
            menus::beside(s, anchor.clone(), Side::Bottom, Align::End);
        });
    match section_of(s, &file.id) {
        Some(section) if section.starred => button
            .fill(theme::yellow_wash())
            .child(Icon::Starred.el(18.0, theme::yellow())),
        Some(section) => button.child(section.mark(s, theme::muted())),
        None => button.child(Icon::Star.el(18.0, theme::muted())),
    }
}

/// The files of a section in the order that the user chose.
fn sorted(s: &State, section: &Section) -> Vec<Id> {
    let known = &ui(s).known;
    let mut files = section.files.clone();
    files.retain(|file| known.contains_key(file));
    match section.sort.as_str() {
        "recently_viewed" => files.sort_by_key(|file| Reverse(known[file].viewed)),
        "last_updated" => files.sort_by_key(|file| Reverse(known[file].updated)),
        "alpha" => files.sort_by_key(|file| known[file].file.label().to_lowercase()),
        _ => {}
    }
    files
}

/// The sections, under the pages of the Files sidebar.
pub fn view(s: &State) -> Option<El> {
    let ui = ui(s);
    let chrome = s.prefs.chrome();
    let line = || {
        el().w_full()
            .px(12.0)
            .py(12.0)
            .child(el().w_full().h(1.0).fill(chrome.edge()))
    };
    if let Load::Failed(error) = &ui.load {
        let again = sidebar::entry(s, "sections-again", "Try again", Icon::Retry, false, false)
            .on_press(load);
        let text = text(format!("Your sections did not load. {error}"))
            .font(theme::LABEL)
            .color(chrome.text)
            .wrap()
            .px(16.0)
            .pb(6.0);
        return Some(col().w_full().child(line()).child(text).child(again));
    }
    let sections = ui.all.iter().enumerate().map(|(at, section)| {
        let files = if section.closed {
            Vec::new()
        } else {
            sorted(s, section)
        };
        col()
            .key(format!("files-{}", section.id))
            .w_full()
            .mt(if at == 0 { 0.0 } else { 10.0 })
            .child(head(s, section))
            .children(files.iter().map(|file| line_of(s, &ui.known[file].file)))
    });
    (!ui.all.is_empty()).then(|| col().w_full().pb(16.0).child(line()).children(sections))
}

fn head(s: &State, section: &Section) -> El {
    let chrome = s.prefs.chrome();
    let [id, menu, more, over, target] = [(); 5].map(|()| section.id.clone());
    let button = format!("files-more-{id}");
    let tools = sidebar::tool(s, "files-section-more", "More actions", Icon::More)
        .key(button.clone())
        .size(24.0, 24.0)
        .group_opacity(0.0, 1.0)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let rows = section_rows(s, &more);
            menus::show(s, rows, [0.0; 2], tx);
            menus::beside(s, button.clone(), Side::Bottom, Align::Start);
        });
    let mark = section.mark(s, chrome.text);
    let head = sidebar::section_head(s, &section.name, mark, section.closed)
        .on_press(move |s: &mut State| toggle(s, &id))
        .on_secondary_press(move |s: &mut State, at: PointerPress, tx: &mut Tx| {
            let rows = section_rows(s, &menu);
            menus::show(s, rows, [at.x, at.y], tx);
        })
        .drag_payload(MovedSection(section.id.clone()))
        .drag_preview_label(section.name.clone())
        .accepts_payload(|_: &State, payload: &rune::DragPayload| {
            payload.is::<MovedFile>() || payload.is::<MovedSection>()
        })
        .on_payload_hover(
            move |s: &mut State, hover: &rune::PayloadHover, _: &mut Tx| {
                let on = hover.phase() != PayloadHoverPhase::Leave;
                ui_mut(s).over = on.then(|| over.clone());
            },
        )
        .on_payload_drop(
            move |s: &mut State, payload: &rune::DragPayload, _, tx: &mut Tx| {
                ui_mut(s).over = None;
                if let Some(MovedFile(file)) = payload.downcast_ref() {
                    let here = section_of(s, file).is_some_and(|section| section.id == target);
                    if !here {
                        move_to(s, std::slice::from_ref(file), &target, tx);
                    }
                } else if let Some(MovedSection(id)) = payload.downcast_ref() {
                    shift(s, id, &target);
                }
            },
        )
        .child(rune::spacer())
        .child(tools);
    if ui(s).over.as_deref() == Some(&*section.id) {
        head.fill(chrome.edge())
    } else {
        head
    }
}

/// A file in a section.
fn line_of(s: &State, file: &File) -> El {
    let picked = ui(s)
        .picked
        .as_ref()
        .map(|picked| picked.contains(&file.id));
    let open = match &s.page {
        Page::Canvas(id) | Page::List(id) => *id == file.id,
        _ => false,
    };
    let selected = picked.unwrap_or(open);
    let (font, color) = sidebar::ink(s, selected, false);
    let mark = if files::is_canvas(file) {
        Icon::Canvas.el(16.0, color)
    } else if files::is_list(file) {
        Icon::CheckList.el(16.0, color)
    } else if file.is_image() {
        messages::files::square(s, file.picture_url(), 20.0, 4.0)
    } else {
        messages::files::small_tile(file)
    };
    let line = sidebar::shell(s, selected);
    let line = match picked {
        Some(on) => line
            .pl(20.0)
            .role("checkbox")
            .checked(on)
            .child(sidebar::pick_box(s, on).mr(4.0)),
        None => line.pl(22.0).role("link"),
    };
    let (shown, menu) = (file.clone(), file.clone());
    line.key(format!("section-file-{}", file.id))
        .label(file.label().to_owned())
        .cursor(Cursor::Pointer)
        .on_press(
            move |s: &mut State, tx: &mut Tx| match &mut ui_mut(s).picked {
                Some(picked) => {
                    if !picked.remove(&shown.id) {
                        picked.insert(shown.id.clone());
                    }
                }
                None => {
                    files::show(s, &shown, tx);
                    s.sidebar.drawer = false;
                }
            },
        )
        .on_secondary_press(move |s: &mut State, at: PointerPress, tx: &mut Tx| {
            let rows = files::actions(&menu);
            menus::show(s, rows, [at.x, at.y], tx);
        })
        .drag_payload(MovedFile(file.id.clone()))
        .drag_preview_label(file.label().to_owned())
        .child(el().size(20.0, 20.0).center().child(mark))
        .child(
            text(file.label().to_owned())
                .font(font)
                .color(color)
                .grow(1.0)
                .shrink()
                .truncate(),
        )
}

/// The item with the sections for a file, for its menu.
pub fn move_item(file: &Id) -> Item {
    let file = file.clone();
    Item::more("Move to section", move |s| {
        move_rows(s, vec![file.clone()], false)
    })
}

/// The gear of the Files sidebar.
pub fn open_settings(s: &mut State, tx: &mut Tx) {
    let bulk = Item::plain("Bulk manage files", |s, _| {
        ui_mut(s).picked = Some(FxHashSet::default());
    });
    menus::show(s, vec![bulk.into()], [0.0; 2], tx);
    menus::beside(s, "files-settings", Side::Bottom, Align::Start);
}

/// What happens to the files that the user picked.
pub fn bar(s: &State) -> Option<El> {
    let picked = ui(s).picked.as_ref()?;
    let count = picked.len();
    let mut files: Vec<Id> = picked.iter().cloned().collect();
    files.sort_unstable();
    let done = |s: &mut State| ui_mut(s).picked = None;
    let clear = |s: &mut State| ui_mut(s).picked = Some(FxHashSet::default());
    let button = |key: &'static str, icon: Icon, label: &str| {
        ui::icon_text_button(key, icon, label).help(label).w_full()
    };
    let buttons = if count == 0 {
        vec![
            button("files-create", Icon::Plus, "Create New Section")
                .on_press(|s: &mut State, tx: &mut Tx| edit(s, None, Vec::new(), tx)),
        ]
    } else {
        let mut from = ui(s).all.iter().filter(|section| {
            let mut files = section.files.iter();
            files.any(|file| picked.contains(file))
        });
        let label = match (from.next(), from.next()) {
            (Some(only), None) => format!("Remove from {}", only.name),
            _ => "Remove from All Sections".to_owned(),
        };
        let moved = files.clone();
        vec![
            button("files-move", Icon::ArrowRight, "Move to…").on_press(
                move |s: &mut State, tx: &mut Tx| {
                    let rows = move_rows(s, moved.clone(), true);
                    menus::show(s, rows, [0.0; 2], tx);
                    menus::beside(s, "files-move", Side::Top, Align::Center);
                },
            ),
            button("files-remove", Icon::Trash, &label)
                .on_press(move |s: &mut State, tx: &mut Tx| clear_out(s, &files, tx)),
        ]
    };
    Some(
        sidebar::pick_bar(s, "files-edit", count, clear)
            .child(
                ui::icon_button("files-done", "Done", Icon::Close)
                    .pin(None, Some(10.0), Some(12.0), None)
                    .on_press(done),
            )
            .children(buttons),
    )
}

/// The bulk mode with two files picked, for a picture of it.
pub fn scene(s: &mut State, tx: &mut Tx) {
    s.open_tab(Tab::Files, tx);
    let files = ["F00000265", "F00000282LIST"].map(Id::from);
    ui_mut(s).picked = Some(files.into_iter().collect());
    s.sidebar.drawer = true;
}

#[cfg(test)]
mod tests {
    use rune::Key;

    use super::*;
    use crate::testing::Window;

    const PHOTO: &str = "F00000265";
    const LIST: &str = "F00000282LIST";

    /// The names of the sections that hold the files, as Slack knows them.
    fn as_slack(window: &mut Window) -> [String; 2] {
        window.run(|s, _| {
            *ui_mut(s) = Ui::default();
            load(s);
        });
        window.until("the sections", |s| ui(s).load == Load::Done);
        [PHOTO, LIST].map(|file| {
            let section = section_of(&window.rt.state, &file.into());
            section.map_or_else(String::new, |section| section.name.clone())
        })
    }

    /// Asks Slack until the photo and the list are in these sections.
    fn wait_for(window: &mut Window, sections: [&str; 2]) {
        for _ in 0..50 {
            if as_slack(window) == sections {
                return;
            }
        }
        panic!("{:?} and not {sections:?}", as_slack(window));
    }

    fn pick_both(window: &mut Window) {
        window.run(scene);
        window.until("the sections", |s| ui(s).load == Load::Done);
        window.frame();
    }

    #[test]
    fn picked_files_move_together_and_go_back() {
        let mut window = Window::new();
        window.run(|s, _| take(s, &PHOTO.into(), "Fs00"));
        wait_for(&mut window, ["", "Demo night"]);
        pick_both(&mut window);
        window.click("files-move");
        window.press(Key::Down);
        window.press(Key::Enter);
        // The mode goes on, and nothing is picked.
        assert!(ui(&window.rt.state).picked.as_ref().unwrap().is_empty());
        wait_for(&mut window, ["Starred", "Starred"]);
        window.click("toast-button");
        wait_for(&mut window, ["", "Demo night"]);
    }

    #[test]
    fn a_removal_can_be_undone() {
        let mut window = Window::new();
        pick_both(&mut window);
        window.click("files-remove");
        assert!(ui(&window.rt.state).picked.is_none());
        wait_for(&mut window, ["", ""]);
        window.click("toast-button");
        wait_for(&mut window, ["Starred", "Demo night"]);
    }

    #[test]
    fn a_new_section_takes_the_file() {
        let mut window = Window::new();
        window.run(|s, tx| s.open_tab(Tab::Files, tx));
        window.until("the sections", |s| ui(s).load == Load::Done);
        window.run(|s, tx| edit(s, None, vec![PHOTO.into()], tx));
        window.write("Print");
        window.press(Key::Enter);
        window.until("the section", |s| section_of(s, &PHOTO.into()).is_some());
        wait_for(&mut window, ["Print", "Demo night"]);
    }
}
