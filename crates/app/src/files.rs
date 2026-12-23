//! The page with the workspace's files and the list that picks what it shows. Slack finds them,
//! because a workspace has more of them than the app can hold.

use rune::{Align, Cursor, Cx, El, PointerPress, Side, TextEdit, Tx, col, el, row, text};
use serde_json::Value;
use taut_slack::model::File;
use taut_slack::{Id, Ts};

use crate::cards::Load;
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::messages::{self, when};
use crate::overlay;
use crate::state::{Page, Pane, State};
use crate::{
    canvas, channel_tabs, documents, downloads, file_sections, lists, search, sidebar, theme, ui,
};

/// How long the user must stop typing before Slack is asked.
pub const PAUSE: f64 = 0.25;

#[derive(Clone)]
pub struct Entry {
    pub file: File,
    user: Id,
    created: i64,
    pub updated: i64,
    pub viewed: i64,
}

impl Entry {
    pub fn new(value: &Value) -> Option<Self> {
        let created = value["created"].as_i64().unwrap_or(0);
        let time = |name: &str| value[name].as_i64().filter(|at| *at > 0);
        Some(Self {
            user: Id::new(value["user"].as_str().unwrap_or_default()),
            created,
            updated: time("updated").unwrap_or(created),
            viewed: time("last_read").unwrap_or(created),
            file: serde_json::from_value(value.clone()).ok()?,
        })
    }

    /// Whose it is, and the time that the list goes by.
    pub fn seen(&self, s: &State, sort: Sort) -> String {
        match sort {
            Sort::Updated => self.updated(s),
            Sort::Viewed => {
                let owner = s.user_name(&self.user);
                format!("{owner} · Last viewed {}", when::near(self.viewed))
            }
        }
    }

    /// Whose it is, and when it changed.
    pub fn updated(&self, s: &State) -> String {
        let owner = s.user_name(&self.user);
        format!("{owner} · Updated {}", when::near(self.updated))
    }
}

#[derive(Default)]
pub struct List {
    load: Load,
    entries: Vec<Entry>,
    /// How many there are on every page.
    total: usize,
}

pub struct Ui {
    list: List,
    find: TextEdit,
    /// What the list is for.
    asked: String,
    typed: Option<(String, f64)>,
    pages: usize,
    view: View,
    /// Which of [`KINDS`] the page of all files shows. None of them means every file.
    kinds: Vec<usize>,
    by: By,
    sort: Sort,
    /// Words such as `from:@ada` and `in:#general`.
    filters: String,
    pub sections: file_sections::Ui,
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            list: List::default(),
            find: TextEdit::default(),
            asked: String::new(),
            typed: None,
            pages: 0,
            view: View::All,
            kinds: USUAL.into(),
            by: By::Anyone,
            sort: Sort::Viewed,
            filters: String::new(),
            sections: file_sections::Ui::default(),
        }
    }
}

impl Ui {
    pub fn filters(&self) -> &str {
        &self.filters
    }

    /// A file of the list.
    pub fn entry(&self, id: &Id) -> Option<&Entry> {
        self.list.entries.iter().find(|entry| entry.file.id == *id)
    }

    /// Who shared the files in the list.
    pub fn owners(&self) -> impl Iterator<Item = &Id> {
        self.list.entries.iter().map(|entry| &entry.user)
    }
}

/// The pages that the sidebar offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum View {
    All,
    Canvases,
    Lists,
}

impl View {
    const ALL: [Self; 3] = [Self::All, Self::Canvases, Self::Lists];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All files",
            Self::Canvases => "Canvases",
            Self::Lists => "Lists",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::All => Icon::Files,
            Self::Canvases => Icon::Canvas,
            Self::Lists => Icon::CheckList,
        }
    }
}

/// The kinds of files that the user can choose, and how a search names them.
const KINDS: [(&str, Icon, &str); 10] = [
    ("Lists", Icon::CheckList, "type:lists"),
    (
        "Canvases and Documents",
        Icon::Document,
        "type:quip type:documents",
    ),
    ("Spreadsheets", Icon::Table, "type:spreadsheets"),
    ("Presentations", Icon::Image, "type:presentations"),
    ("PDFs", Icon::Document, "type:pdfs"),
    ("Audio", Icon::Audio, "type:audio"),
    ("Videos", Icon::Video, "type:videos"),
    ("Images", Icon::Image, "type:images"),
    ("Snippets", Icon::Snippet, "type:snippets"),
    ("Emails", Icon::Mail, "type:emails"),
];
const USUAL: [usize; 5] = [0, 1, 2, 3, 4];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum By {
    #[default]
    Anyone,
    Me,
    Others,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Viewed,
    Updated,
}

impl Sort {
    pub fn label(self) -> &'static str {
        match self {
            Self::Viewed => "Recently viewed",
            Self::Updated => "Last updated",
        }
    }
}

pub fn is_list(file: &File) -> bool {
    file.filetype == "list"
}

pub fn is_canvas(file: &File) -> bool {
    matches!(&*file.filetype, "quip" | "canvas")
}

impl List {
    pub fn loading() -> Self {
        Self {
            load: Load::Now,
            ..Self::default()
        }
    }

    pub fn land(&mut self, result: Result<Value, String>) {
        match result {
            Ok(found) => {
                self.entries.clear();
                self.add(&found);
            }
            Err(error) => self.load = Load::Failed(error),
        }
    }

    fn add(&mut self, found: &Value) {
        // A search calls them items.
        let files = found["files"].as_array().or(found["items"].as_array());
        let files = files.into_iter().flatten().filter_map(Entry::new);
        self.entries.extend(files);
        let total = found["pagination"]["total_count"].as_u64();
        self.total = total.map_or(self.entries.len(), |total| total as usize);
        self.load = Load::Done;
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// What shows where there are no files.
    pub fn notice(&self, title: &str, detail: &str) -> Option<El> {
        let empty = self.entries.is_empty();
        self.load.view(empty, Icon::Files, title, detail)
    }

    /// How many there are, once they are loaded.
    pub fn count(&self) -> Option<usize> {
        (self.load == Load::Done).then_some(self.total)
    }

    pub fn view(&self, s: &State, title: &str, detail: &str) -> El {
        if let Some(notice) = self.notice(title, detail) {
            return notice;
        }
        col()
            .w_full()
            .px(20.0)
            .child(framed(s, &self.entries, None))
    }

    /// Each file on its own card, for the results of a search.
    pub fn cards(&self, s: &State, title: &str, detail: &str) -> El {
        if let Some(notice) = self.notice(title, detail) {
            return notice;
        }
        col()
            .w_full()
            .gap(8.0)
            .children(self.entries.iter().map(|entry| {
                let owner = s.user_name(&entry.user);
                let detail = format!("Shared by {owner} {}", when::near(entry.created));
                draw(s, entry, detail)
                    .radius(8.0)
                    .border(1.0, theme::border())
            }))
    }
}

pub fn open(s: &mut State, tx: &mut Tx) {
    s.go(Page::Files, tx);
    if s.files_page.list.load != Load::Done {
        s.files_page.list = List::loading();
    }
    ask(s, 1);
    file_sections::load(s);
}

/// What the page asks Slack for.
fn query(s: &State) -> String {
    let ui = &s.files_page;
    let kinds = match ui.view {
        View::All => ui.kinds.iter().map(|kind| KINDS[*kind].2).collect(),
        View::Canvases => vec!["type:quip"],
        View::Lists => vec!["type:lists"],
    };
    let mine = match ui.by {
        By::Me => format!("creator:<@{}>", s.store().me),
        By::Anyone | By::Others => String::new(),
    };
    let parts = [ui.find.text.trim(), &kinds.join(" "), &mine, &ui.filters];
    let parts = parts.into_iter().filter(|part| !part.is_empty());
    parts.collect::<Vec<_>>().join(" ")
}

fn ask(s: &mut State, page: usize) {
    let query = query(s);
    let others = s.files_page.by == By::Others;
    let mut params = vec![
        ("module", "files".to_owned()),
        ("query", query.clone()),
        ("page", page.to_string()),
        ("count", "50".into()),
        ("extra_message_data", "1".into()),
        ("no_user_profile", "1".into()),
        ("include_files_shares", "1".into()),
        ("search_context", "desktop_files_browser".into()),
        ("shared_with_you", if others { "1" } else { "0" }.into()),
    ];
    match s.files_page.sort {
        Sort::Viewed => params.push(("sort", "last_engaged".into())),
        Sort::Updated => {
            params.extend([("sort", "timestamp".into()), ("sort_dir", "desc".into())]);
        }
    }
    let asked = format!("{query} {others} {:?}", s.files_page.sort);
    s.files_page.asked.clone_from(&asked);
    s.files_page.typed = None;
    s.ask("search.modules.files", params, move |s, result, tx| {
        let ui = &mut s.files_page;
        if ui.asked != asked {
            return;
        }
        match result {
            Ok(found) if page > 1 => {
                ui.pages = page;
                ui.list.add(&found);
            }
            // What is here stays.
            Err(error) if page > 1 => s.toast(format!("Could not load more files. {error}"), tx),
            result => {
                ui.pages = 1;
                ui.list.land(result);
            }
        }
    });
}

/// Changes something and loads the list for it.
fn change(s: &mut State, change: impl FnOnce(&mut Ui)) {
    change(&mut s.files_page);
    ask(s, 1);
}

/// Puts other filters in place of the ones that are there.
pub fn filter(s: &mut State, filters: &str) {
    change(s, |ui| ui.filters = filters.to_owned());
}

/// Asks Slack for the typed name once the user stops typing.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) {
    if s.page != Page::Files || s.files_page.list.load == Load::Never {
        return;
    }
    let text = s.files_page.find.text.trim();
    if s.files_page.asked.starts_with(&query(s)) {
        s.files_page.typed = None;
        return;
    }
    match &s.files_page.typed {
        Some((waiting, at)) if waiting == text => {
            if now >= *at {
                ask(s, 1);
            }
        }
        _ => {
            s.files_page.typed = Some((text.to_owned(), now + PAUSE));
            tx.wake_at(now + PAUSE);
        }
    }
}

/// The list in the sidebar.
pub fn sidebar(s: &State) -> El {
    let entries = View::ALL.map(|view| {
        let here = s.page == Page::Files && s.files_page.view == view;
        sidebar::entry(s, view.label(), view.label(), view.icon(), here, false).on_press(
            move |s: &mut State, tx: &mut Tx| {
                s.files_page.view = view;
                s.files_page.by = By::Anyone;
                s.files_page.list = List::loading();
                open(s, tx);
                s.sidebar.drawer = false;
            },
        )
    });
    let add = sidebar::tool(s, "files-add", "New canvas or list", Icon::Plus).on_press(
        |s: &mut State, tx: &mut Tx| {
            let rows = vec![
                Item::new("Canvas", Icon::Canvas, |s, _| new_canvas(s))
                    .detail("Create and share content")
                    .into(),
                Item::new("List", Icon::CheckList, new_list)
                    .detail("Track and manage projects")
                    .into(),
                file_sections::new_section()
                    .detail("Group and organize your files")
                    .into(),
            ];
            menus::show(s, rows, [0.0; 2], tx);
            menus::beside(s, "files-add", Side::Bottom, Align::Start);
        },
    );
    let settings = sidebar::tool(s, "files-settings", "More options", Icon::Gear)
        .on_press(file_sections::open_settings);
    let list = ui::scroller("file-sections")
        .grow(1.0)
        .min_h(0.0)
        .children(entries)
        .children(file_sections::view(s));
    let bar = s.prefs.chrome().draw(|| file_sections::bar(s));
    col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(
            row()
                .w_full()
                .h(50.0)
                .pl(16.0)
                .pr(6.0)
                .center_y()
                .child(sidebar::title(s, "Files"))
                .child(rune::spacer())
                .child(settings)
                .child(add),
        )
        .child(el().h(4.0))
        .child(list)
        .children(bar)
}

pub fn new_canvas(s: &mut State) {
    channel_tabs::make_canvas(s, |s, id, tx| canvas::open(s, &id, tx));
}

pub fn new_list(s: &mut State, tx: &mut Tx) {
    lists::templates::open(s, None, tx);
}

fn open_new(s: &mut State, tx: &mut Tx) {
    let rows = vec![
        Item::plain("New canvas", |s, _| new_canvas(s)).into(),
        Item::plain("New list", new_list).into(),
        Row::Line,
        Row::Heading("Templates".into()),
        Item::plain("Canvas templates", |s, tx| {
            documents::templates::open(s, documents::templates::To::Me, tx);
        })
        .into(),
        Item::plain("List templates", new_list).into(),
        Row::Line,
        Item::plain("Import CSV as a list", |s, tx| {
            lists::import::open(s, None, tx)
        })
        .into(),
    ];
    menus::show(s, rows, [0.0; 2], tx);
    menus::width(s, 250.0);
    menus::beside(s, "files-new", Side::Bottom, Align::End);
}

fn kind_rows(s: &State) -> Vec<Row> {
    let kinds = &s.files_page.kinds;
    let mut rows: Vec<Row> = KINDS
        .iter()
        .enumerate()
        .map(|(at, (label, icon, _))| {
            let flip = move |s: &mut State, _: &mut Tx| {
                change(s, |ui| {
                    if ui.kinds.contains(&at) {
                        ui.kinds.retain(|kind| *kind != at);
                    } else {
                        ui.kinds.push(at);
                        ui.kinds.sort_unstable();
                    }
                });
            };
            let item = Item::plain(*label, flip).icon(*icon);
            item.tick(kinds.contains(&at)).into()
        })
        .collect();
    let set = |label: &str, to: Vec<usize>| {
        let off = *kinds == to;
        let set = move |s: &mut State, _: &mut Tx| change(s, |ui| ui.kinds.clone_from(&to));
        Row::from(Item::plain(label, set).off(off))
    };
    rows.push(Row::Line);
    rows.push(set("Select all", (0..KINDS.len()).collect()));
    rows.push(set("Clear all", Vec::new()));
    rows.push(set("Reset Filters", USUAL.into()));
    rows
}

/// The menu with whose files, from where and from when.
fn filter_rows(s: &State) -> Vec<Row> {
    let of = search::Of::Files;
    vec![
        Row::Heading("Filter by".into()),
        Item::more("From", move |s| search::people_rows(s, of, "from:"))
            .icon(Icon::Person)
            .into(),
        Item::more("In", move |s| search::in_rows(s, of))
            .icon(Icon::Hash)
            .into(),
        Item::more("Date", move |s| search::date_rows(s, of))
            .icon(Icon::Calendar)
            .into(),
        Row::Line,
        Item::plain("Clear Filters", |s, _| filter(s, ""))
            .off(s.files_page.filters.is_empty())
            .into(),
    ]
}

fn chips(s: &State) -> El {
    let page = &s.files_page;
    let by = |key: &'static str, label: &str, by: By| {
        ui::chip(key, None, label, page.by == by, false)
            .radius(4.0)
            .on_press(move |s: &mut State| change(s, |ui| ui.by = by))
    };
    let all = match page.view {
        View::All => "All".to_owned(),
        view => format!("All {}", view.label()),
    };
    let kinds = (page.view == View::All).then(|| {
        let label = match page.kinds.as_slice() {
            [] => "All Types".to_owned(),
            [one] => KINDS[*one].0.to_owned(),
            some if some.len() == KINDS.len() => "All Types".to_owned(),
            some => format!("{} Types", some.len()),
        };
        ui::chip("files-kinds", Some(Icon::Filter), &label, true, true)
            .radius(4.0)
            .on_press(|s: &mut State, tx: &mut Tx| {
                menus::show_ticks(s, kind_rows, "files-kinds", Align::End, tx);
            })
    });
    let sort = ui::chip("files-sort", None, page.sort.label(), true, true)
        .radius(4.0)
        .on_press(|s: &mut State, tx: &mut Tx| {
            let rows = [Sort::Viewed, Sort::Updated].map(|sort| {
                Item::plain(sort.label(), move |s, _| change(s, |ui| ui.sort = sort))
                    .checked(s.files_page.sort == sort)
                    .into()
            });
            menus::show(s, rows.into(), [0.0; 2], tx);
            menus::beside(s, "files-sort", Side::Bottom, Align::End);
        });
    let on = !page.filters.is_empty();
    let more = ui::plain_button("files-filter", "Filter by")
        .size(42.0, 28.0)
        .radius(4.0)
        .border(1.0, theme::edge())
        .child(Icon::Sliders.el(18.0, if on { theme::link() } else { theme::text() }))
        .on_press(|s: &mut State, tx: &mut Tx| {
            menus::show_ticks(s, filter_rows, "files-filter", Align::End, tx);
        });
    row()
        .w_full()
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(by("files-all", &all, By::Anyone))
        .child(by("files-mine", "Created by you", By::Me))
        .child(by("files-others", "Shared with you", By::Others))
        .child(rune::spacer())
        .children(kinds)
        .child(sort)
        .child(more)
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let page = &s.files_page;
    let entries = &page.list.entries;
    let list = match page.list.load.view(
        entries.is_empty(),
        Icon::Files,
        "No files found",
        "It may be that you don’t have any files yet, or that there aren’t any that fit your current filters.",
    ) {
        Some(notice) if page.list.load == Load::Done => notice.child(
            ui::button("clear-files", "Clear Filters", ui::Look::Plain)
                .mt(12.0)
                .on_press(|s: &mut State| {
                    change(s, |ui| {
                        *ui = Ui {
                            list: std::mem::take(&mut ui.list),
                            view: ui.view,
                            sections: std::mem::take(&mut ui.sections),
                            // Every kind, because the usual ones can be why nothing shows.
                            kinds: Vec::new(),
                            ..Ui::default()
                        };
                    });
                }),
        ),
        Some(notice) if matches!(page.list.load, Load::Failed(_)) => notice.child(
            ui::button("retry", "Try again", ui::Look::Plain)
                .mt(12.0)
                .on_press(|s: &mut State| {
                    s.files_page.list = List::loading();
                    ask(s, 1);
                }),
        ),
        Some(notice) => notice,
        None => framed(s, entries, Some(page.sort)),
    };
    let more = (entries.len() < page.list.total && page.pages > 0).then(|| {
        ui::button("more-files", "Show more files", ui::Look::Plain)
            .mt(12.0)
            .on_press(|s: &mut State| {
                let next = s.files_page.pages + 1;
                ask(s, next);
            })
    });
    let place = match page.view {
        View::All => "Search files",
        View::Canvases => "Search canvases",
        View::Lists => "Search lists",
    };
    let new = ui::small_button("files-new", "+ New", ui::Look::Primary).on_press(open_new);
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(
            row()
                .w_full()
                .pr(20.0)
                .center_y()
                .child(ui::page_title(page.view.label()).shrink())
                .child(new),
        )
        .child(
            col()
                .w_full()
                .px(16.0)
                .pt(4.0)
                .pb(8.0)
                .gap(16.0)
                .child(ui::search_field(&page.find, "find-file", place, |s| {
                    &mut s.files_page.find
                }))
                .child(chips(s)),
        )
        .child(
            ui::scroller("files")
                .grow(1.0)
                .px(16.0)
                .pb(16.0)
                .child(list)
                .children(more),
        )
}

/// Files in one frame, with a line between them.
fn framed(s: &State, entries: &[Entry], sort: Option<Sort>) -> El {
    let last = entries.len().saturating_sub(1);
    let rows = entries.iter().enumerate().map(|(at, entry)| {
        let detail = match sort {
            Some(sort) => entry.seen(s, sort),
            None => {
                let owner = s.user_name(&entry.user);
                format!("Shared by {owner} {}", when::near(entry.created))
            }
        };
        let line = if at == last { 0.0 } else { 1.0 };
        draw(s, entry, detail).border_sides([0.0, 0.0, line, 0.0], theme::border())
    });
    col()
        .w_full()
        .radius(8.0)
        .clip_rounded(8.0)
        .border(1.0, theme::border())
        .children(rows)
}

fn draw(s: &State, entry: &Entry, detail: String) -> El {
    let file = &entry.file;
    let mark = if file.is_image() {
        messages::files::square(s, file.picture_url(), 36.0, 8.0)
    } else {
        messages::files::tile(file)
    };
    let id = &file.id;
    let (opened, menu, more) = (file.clone(), file.clone(), file.clone());
    let quiet = |key: String, label: &str, icon: Icon| ui::icon_button(key, label, icon);
    let local = is_canvas(file) || is_list(file) || file.url_private.is_empty();
    let load = (!local).then(|| {
        let (url, name) = (file.url_private.clone(), file.name.clone());
        quiet(format!("file-save-{id}"), "Download", Icon::Download).on_press(
            move |s: &mut State, tx: &mut Tx| {
                downloads::save(s, &url, &name, false, tx);
            },
        )
    });
    let button = format!("file-more-{id}");
    row()
        .key(format!("file-{id}"))
        .role("link")
        .label(file.label().to_owned())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .h(65.0)
        .px(12.0)
        .gap(12.0)
        .center_y()
        .hover_fill(theme::hover())
        .on_press(move |s: &mut State, tx: &mut Tx| show(s, &opened, tx))
        .on_secondary_press(move |s: &mut State, at: PointerPress, tx: &mut Tx| {
            let rows = actions(&menu);
            menus::show(s, rows, [at.x, at.y], tx);
        })
        .child(mark)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(
                    text(file.label().to_owned())
                        .font(theme::BODY_BOLD)
                        .color(theme::body())
                        .shrink()
                        .truncate(),
                )
                .child(
                    text(detail)
                        .font(theme::LABEL)
                        .color(theme::muted())
                        .shrink()
                        .truncate(),
                ),
        )
        .children((is_canvas(file) || is_list(file)).then(|| file_sections::star(s, file)))
        .children(load)
        .child(quiet(button.clone(), "More actions", Icon::More).on_press(
            move |s: &mut State, tx: &mut Tx| {
                menus::show(s, actions(&more), [0.0; 2], tx);
                menus::beside(s, button.clone(), Side::Bottom, Align::End);
            },
        ))
}

/// Opens a file here, or in the program for its kind.
pub fn show(s: &mut State, file: &File, tx: &mut Tx) {
    if is_canvas(file) {
        canvas::open_page(s, &file.id, tx);
    } else if is_list(file) {
        lists::open_page(s, &file.id, tx);
    } else if file.url_private.is_empty() {
        s.browse(&file.permalink, tx);
    } else if messages::source::fits(file) {
        messages::source::open(s, file, tx);
    } else {
        downloads::save(s, &file.url_private, &file.name, true, tx);
    }
}

pub fn actions(file: &File) -> Vec<Row> {
    let (opened, saved, link) = (file.clone(), file.clone(), file.clone());
    let split = match file {
        file if is_canvas(file) => Some(Pane::Canvas(file.id.clone())),
        file if is_list(file) => Some(Pane::List(file.id.clone())),
        _ => None,
    };
    let mut rows = vec![
        Item::plain("Open", move |s, tx| show(s, &opened, tx)).into(),
        Item::plain("Download", move |s, tx| {
            downloads::save(s, &saved.url_private, &saved.name, false, tx);
        })
        .into(),
        Item::plain("Copy link", move |s, tx| {
            menus::copy(s, link.permalink.clone(), "the link", tx);
        })
        .into(),
        Row::Line,
        delete_item(file).into(),
    ];
    if let Some(split) = split {
        let open = [
            menus::split_row(split.clone(), false),
            menus::window_row(split, None),
        ];
        rows.splice(1..1, open);
    }
    rows.insert(0, file_sections::move_item(&file.id).into());
    rows
}

pub fn delete_item(file: &File) -> Item {
    let gone = file.clone();
    Item::plain("Delete file", move |s, _| confirm_delete(s, &gone)).danger()
}

/// Asks before the file goes.
pub fn confirm_delete(s: &mut State, file: &File) {
    let id = file.id.clone();
    overlay::confirm(
        s,
        overlay::Confirm {
            title: "Delete file".into(),
            text: "Are you sure you want to delete this file permanently?".into(),
            ok: "Yes, Delete This File".into(),
            danger: true,
            run: std::rc::Rc::new(move |s, _| {
                let gone = id.clone();
                let params = vec![("file", id.to_string())];
                s.ask("files.delete", params, move |s, result, tx| match result {
                    Ok(_) => s
                        .files_page
                        .list
                        .entries
                        .retain(|entry| entry.file.id != gone),
                    Err(error) => {
                        s.toast(format!("Could not delete the file. {error}"), tx);
                    }
                });
            }),
        },
    );
}

/// Asks before the file leaves a message. The file itself stays.
pub fn confirm_remove(s: &mut State, channel: &Id, ts: Ts, file: &File) {
    let (channel, file) = (channel.clone(), file.clone());
    let what = match &file {
        file if is_canvas(file) => "canvas",
        file if is_list(file) => "list",
        _ => "file",
    };
    overlay::confirm(
        s,
        overlay::Confirm {
            title: format!("Remove {what}?"),
            text: "It will be removed from the message, but it won’t be deleted.".into(),
            ok: "Remove".into(),
            danger: true,
            run: std::rc::Rc::new(move |s, _| {
                let (channel, id) = (channel.clone(), file.id.clone());
                let params = vec![
                    ("channel", channel.to_string()),
                    ("ts", ts.to_string()),
                    ("file", id.to_string()),
                ];
                s.ask(
                    "chat.removeFile",
                    params,
                    move |s, result, tx| match result {
                        Ok(_) => s.store_mut().remove_file(&channel, ts, &id),
                        Err(_) => {
                            s.toast("Can’t remove that from the message. Try again.".into(), tx)
                        }
                    },
                );
            }),
        },
    );
}

/// The page with the menu of kinds open, for a picture of it.
pub fn scene(s: &mut State, tx: &mut Tx) {
    s.open_tab(crate::state::Tab::Files, tx);
    menus::show_ticks(s, kind_rows, "files-kinds", Align::End, tx);
}
