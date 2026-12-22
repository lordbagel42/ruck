//! The page with the workspace's files and the list that picks what it shows.

use rune::{Align, Cursor, Cx, El, PointerPress, Side, TextEdit, Tx, col, el, row, text};
use serde_json::Value;
use taut_slack::Id;
use taut_slack::model::File;

use crate::cards::Load;
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::messages::{self, when};
use crate::overlay;
use crate::state::{Page, State};
use crate::{canvas, lists, sidebar, theme, ui};

struct Entry {
    file: File,
    user: Id,
    created: i64,
}

#[derive(Default)]
pub struct List {
    load: Load,
    entries: Vec<Entry>,
}

#[derive(Default)]
pub struct Ui {
    list: List,
    find: TextEdit,
    kind: Kind,
    by: By,
    sort: Sort,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Kind {
    #[default]
    All,
    Canvases,
    Lists,
    Images,
    Documents,
    Media,
}

impl Kind {
    const ALL: [Self; 6] = [
        Self::All,
        Self::Canvases,
        Self::Lists,
        Self::Images,
        Self::Documents,
        Self::Media,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All files",
            Self::Canvases => "Canvases",
            Self::Lists => "Lists",
            Self::Images => "Images",
            Self::Documents => "Documents",
            Self::Media => "Audio and video",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::All => Icon::Files,
            Self::Canvases => Icon::Canvas,
            Self::Lists => Icon::CheckList,
            Self::Images => Icon::Image,
            Self::Documents => Icon::Document,
            Self::Media => Icon::Play,
        }
    }

    fn holds(self, file: &File) -> bool {
        let media = file.is_audio() || file.is_video();
        match self {
            Self::All => true,
            Self::Canvases => is_canvas(file),
            Self::Lists => is_list(file),
            Self::Images => file.is_image(),
            Self::Documents => !media && !file.is_image() && !is_canvas(file) && !is_list(file),
            Self::Media => media,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum By {
    #[default]
    Anyone,
    Me,
    Others,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Sort {
    #[default]
    Newest,
    Name,
    Size,
}

impl Sort {
    fn label(self) -> &'static str {
        match self {
            Self::Newest => "Newest",
            Self::Name => "A to Z",
            Self::Size => "Largest",
        }
    }
}

fn is_list(file: &File) -> bool {
    file.filetype == "list"
}

fn is_canvas(file: &File) -> bool {
    matches!(&*file.filetype, "quip" | "canvas")
}

impl List {
    pub fn loading() -> Self {
        Self {
            load: Load::Now,
            entries: Vec::new(),
        }
    }

    pub fn land(&mut self, result: Result<Value, String>) {
        let found = match result {
            Ok(found) => found,
            Err(error) => {
                self.load = Load::Failed(error);
                return;
            }
        };
        self.load = Load::Done;
        let files = found["files"].as_array().into_iter().flatten();
        self.entries = files
            .filter_map(|value| {
                Some(Entry {
                    user: Id::new(value["user"].as_str().unwrap_or_default()),
                    created: value["created"].as_i64().unwrap_or(0),
                    file: serde_json::from_value(value.clone()).ok()?,
                })
            })
            .collect();
    }

    /// How many there are, once they are loaded.
    pub fn count(&self) -> Option<usize> {
        (self.load == Load::Done).then_some(self.entries.len())
    }

    pub fn view(&self, s: &State, title: &str, detail: &str) -> El {
        let empty = self.entries.is_empty();
        if let Some(notice) = self.load.view(empty, Icon::Files, title, detail) {
            return notice;
        }
        rows(s, self.entries.iter())
    }
}

pub fn open(s: &mut State, tx: &mut Tx) {
    s.go(Page::Files, tx);
    if s.files_page.list.load != Load::Done {
        s.files_page.list = List::loading();
    }
    let params = vec![("count", "200".to_owned())];
    s.ask("files.list", params, |s, result, _| {
        s.files_page.list.land(result)
    });
}

/// The list in the sidebar.
pub fn sidebar(s: &State) -> El {
    let entries = Kind::ALL.map(|kind| {
        let here = s.page == Page::Files && s.files_page.kind == kind;
        sidebar::entry(s, kind.label(), kind.label(), kind.icon(), here, false).on_press(
            move |s: &mut State, tx: &mut Tx| {
                s.files_page.kind = kind;
                if s.page != Page::Files {
                    open(s, tx);
                }
                s.sidebar.drawer = false;
            },
        )
    });
    col()
        .w_full()
        .child(
            row()
                .h(50.0)
                .px(16.0)
                .center_y()
                .child(sidebar::title(s, "Files")),
        )
        .child(el().h(4.0))
        .children(entries)
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let page = &s.files_page;
    let query = page.find.text.trim().to_lowercase();
    let me = s.store().me.clone();
    let mut found: Vec<&Entry> = page
        .list
        .entries
        .iter()
        .filter(|entry| page.kind.holds(&entry.file))
        .filter(|entry| match page.by {
            By::Anyone => true,
            By::Me => entry.user == me,
            By::Others => entry.user != me,
        })
        .filter(|entry| entry.file.label().to_lowercase().contains(&query))
        .collect();
    match page.sort {
        Sort::Newest => found.sort_by_key(|entry| std::cmp::Reverse(entry.created)),
        Sort::Name => found.sort_by_cached_key(|entry| entry.file.label().to_lowercase()),
        Sort::Size => found.sort_by_key(|entry| std::cmp::Reverse(entry.file.size)),
    }
    let by = |key: &'static str, label: &str, by: By| {
        ui::pill(key, label, page.by == by).on_press(move |s: &mut State| s.files_page.by = by)
    };
    let filters = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(by("files-all", "All", By::Anyone))
        .child(by("files-mine", "Created by you", By::Me))
        .child(by("files-others", "Shared with you", By::Others))
        .child(rune::spacer())
        .child(ui::drop_pill("files-kind", page.kind.label()).on_press(
            |s: &mut State, tx: &mut Tx| {
                let rows = Kind::ALL.map(|kind| {
                    Item::plain(kind.label(), move |s, _| s.files_page.kind = kind)
                        .icon(kind.icon())
                        .checked(s.files_page.kind == kind)
                        .into()
                });
                menus::show(s, rows.into(), [0.0, 0.0], tx);
                menus::beside(s, "files-kind", Side::Bottom, Align::End);
            },
        ))
        .child(ui::drop_pill("files-sort", page.sort.label()).on_press(
            |s: &mut State, tx: &mut Tx| {
                let rows = [Sort::Newest, Sort::Name, Sort::Size].map(|sort| {
                    Item::plain(sort.label(), move |s, _| s.files_page.sort = sort)
                        .checked(s.files_page.sort == sort)
                        .into()
                });
                menus::show(s, rows.into(), [0.0, 0.0], tx);
                menus::beside(s, "files-sort", Side::Bottom, Align::End);
            },
        ));
    let list = match page.list.load.view(
        found.is_empty(),
        Icon::Files,
        "No files found",
        "Try another word, or clear the filters.",
    ) {
        Some(notice) if page.list.load == Load::Done => notice.child(
            ui::button("clear-files", "Clear filters", ui::Look::Plain)
                .mt(12.0)
                .on_press(|s: &mut State| {
                    let list = std::mem::take(&mut s.files_page.list);
                    s.files_page = Ui {
                        list,
                        ..Ui::default()
                    };
                }),
        ),
        Some(notice) => notice,
        None => rows(s, found.into_iter()),
    };
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(ui::page_title(page.kind.label()))
        .child(
            col()
                .w_full()
                .px(20.0)
                .pb(12.0)
                .gap(12.0)
                .child(ui::search_field(
                    &page.find,
                    "find-file",
                    "Search files",
                    |s| &mut s.files_page.find,
                ))
                .child(filters),
        )
        .child(ui::scroller("files").grow(1.0).pb(16.0).child(list))
}

fn rows<'a>(s: &State, entries: impl Iterator<Item = &'a Entry>) -> El {
    col()
        .w_full()
        .px(20.0)
        .children(entries.map(|entry| draw(s, entry)))
}

fn draw(s: &State, entry: &Entry) -> El {
    let file = &entry.file;
    let mark = if file.is_image() {
        messages::files::square(s, file.picture_url(), 36.0, 6.0)
    } else {
        let icon = Kind::ALL[1..].iter().find(|kind| kind.holds(file));
        el().size(36.0, 36.0)
            .center()
            .radius(6.0)
            .fill(theme::surface())
            .child(
                icon.map_or(Icon::File, |kind| kind.icon())
                    .el(20.0, theme::link()),
            )
    };
    let owner = s.user_name(&entry.user);
    let detail = format!("{owner} on {}", when::month_day(entry.created));
    let (opened, menu) = (file.clone(), file.clone());
    row()
        .key(format!("file-{}", file.id))
        .role("link")
        .label(file.label().to_owned())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .h(60.0)
        .px(8.0)
        .gap(12.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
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
                        .color(theme::text())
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
}

/// Opens a file here, or in the program for its kind.
pub fn show(s: &mut State, file: &File, tx: &mut Tx) {
    if is_canvas(file) {
        canvas::open_page(s, &file.id, tx);
    } else if is_list(file) {
        lists::open_page(s, &file.id, tx);
    } else if file.url_private.is_empty() {
        s.open_url(&file.permalink, tx);
    } else if messages::source::fits(file) {
        messages::source::open(s, file, tx);
    } else {
        s.toast(format!("Opening {}…", file.name), tx);
        messages::files::save(s, &file.url_private, &file.name, true);
    }
}

fn actions(file: &File) -> Vec<Row> {
    let (opened, saved, link, gone) = (file.clone(), file.clone(), file.clone(), file.clone());
    vec![
        Item::plain("Open", move |s, tx| show(s, &opened, tx)).into(),
        Item::plain("Download", move |s, _| {
            messages::files::save(s, &saved.url_private, &saved.name, false);
        })
        .into(),
        Item::plain("Copy link", move |s, tx| {
            menus::copy(s, link.permalink.clone(), "the link", tx);
        })
        .into(),
        Row::Line,
        Item::plain("Delete file", move |s, _| {
            let id = gone.id.clone();
            overlay::confirm(
                s,
                overlay::Confirm {
                    title: "Delete this file?".into(),
                    text: format!("{} goes away for everyone.", gone.label()),
                    ok: "Delete".into(),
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
        })
        .danger()
        .into(),
    ]
}
