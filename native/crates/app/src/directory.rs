//! The list of every channel, to join or leave.

use std::cell::RefCell;
use std::rc::Rc;

use rune::{Cursor, Cx, El, ScrollSpec, TextEdit, Tx, col, el, row, text};
use taut_slack::Id;
use taut_slack::engine::{Cmd, Event};
use taut_slack::model::ChannelKind;
use taut_slack::store::{Load, natural};

use crate::icons::Icon;
use crate::state::{Page, State};
use crate::ui::Look;
use crate::{theme, ui};

const ROW: f32 = 72.0;

#[derive(Default)]
pub struct Ui {
    edit: TextEdit,
    show: Show,
    sort: Sort,
    load: Load,
    cache: RefCell<Cache>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Show {
    #[default]
    All,
    Mine,
    Others,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Sort {
    #[default]
    Name,
    Members,
    Newest,
}

#[derive(Default)]
struct Cache {
    key: Option<(u64, String, Show, Sort)>,
    list: Rc<[Id]>,
    version: u64,
}

pub fn open(s: &mut State, tx: &mut Tx) {
    if s.directory.load != Load::Ready {
        s.directory.load = Load::Loading;
    }
    s.send(Cmd::AllChannels);
    s.go(Page::Browse, tx);
    tx.focus_when_shown("directory-field", false);
}

pub fn landed(s: &mut State, event: &Event) {
    if let Event::AllChannels(result) = event {
        s.directory.load = match result {
            Ok(()) => Load::Ready,
            Err(error) => Load::Failed(error.clone()),
        };
    }
}

fn list(s: &State) -> (Rc<[Id]>, u64) {
    let ui = &s.directory;
    let store = s.store();
    let query = ui.edit.text.trim().trim_start_matches('#').to_lowercase();
    let key = Some((store.order_version, query.clone(), ui.show, ui.sort));
    let mut cache = ui.cache.borrow_mut();
    if cache.key != key {
        let mut found: Vec<_> = store
            .channels()
            .filter(|channel| !channel.is_dm() && !channel.is_archived)
            .filter(|channel| channel.is_member || channel.kind == ChannelKind::Public)
            .filter(|channel| match ui.show {
                Show::All => true,
                Show::Mine => channel.is_member,
                Show::Others => !channel.is_member,
            })
            .filter(|channel| {
                query.is_empty()
                    || channel.name.contains(&query)
                    || channel.purpose.to_lowercase().contains(&query)
            })
            .collect();
        found.sort_by(|a, b| {
            let starts = |name: &str| !query.is_empty() && !name.starts_with(&query);
            let by = match ui.sort {
                Sort::Name => starts(&a.name).cmp(&starts(&b.name)),
                Sort::Members => b.members.cmp(&a.members),
                Sort::Newest => b.created.cmp(&a.created),
            };
            by.then_with(|| natural(&a.name, &b.name))
        });
        cache.list = found
            .into_iter()
            .map(|channel| channel.id.clone())
            .collect();
        cache.key = key;
        cache.version += 1;
    }
    (cache.list.clone(), cache.version)
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let ui = &s.directory;
    let (list, version) = list(s);
    let header = row().w_full().h(49.0).px(20.0).center_y().child(
        text("Channels")
            .role("heading")
            .font(theme::TITLE)
            .color(theme::text()),
    );
    let pick = |key: &'static str, label: &str, show: Show| {
        ui::pill(key, label, ui.show == show).on_press(move |s: &mut State| s.directory.show = show)
    };
    let (sort, next) = match ui.sort {
        Sort::Name => ("A to Z", Sort::Members),
        Sort::Members => ("Most members", Sort::Newest),
        Sort::Newest => ("Newest channel", Sort::Name),
    };
    let tools = row()
        .w_full()
        .pt(12.0)
        .pb(12.0)
        .gap(8.0)
        .center_y()
        .child(pick("all-channels", "All channels", Show::All))
        .child(pick("my-channels", "My channels", Show::Mine))
        .child(pick("other-channels", "Other channels", Show::Others))
        .child(rune::spacer())
        .child(
            ui::pill("sort", &format!("Sort: {sort}"), false)
                .on_press(move |s: &mut State| s.directory.sort = next),
        );
    let field = ui::field(
        &ui.edit,
        "directory-field",
        "Search for channels",
        "Search for channels",
    )
    .on_edit(|s: &mut State| &mut s.directory.edit);
    let page = col()
        .key("directory")
        .w_full()
        .h_full()
        .min_h(0.0)
        .items_center()
        .child(header.border_sides([0.0, 0.0, 1.0, 0.0], theme::border()));
    let body = col()
        .w_full()
        .max_w(1000.0)
        .grow(1.0)
        .min_h(0.0)
        .px(20.0)
        .pt(16.0)
        .child(field)
        .child(tools);
    let body = if let (Load::Failed(error), true) = (&ui.load, list.is_empty()) {
        body.child(
            ui::notice(
                Icon::Offline,
                "The channels did not load",
                &error.to_string(),
            )
            .child(
                ui::button("retry", "Try again", Look::Plain)
                    .mt(12.0)
                    .on_press(open),
            ),
        )
    } else if list.is_empty() && ui.load == Load::Loading {
        body.child(ui::loading("Loading channels"))
    } else if list.is_empty() {
        body.child(ui::notice(
            Icon::Hash,
            "No channels match",
            "Check the spelling, or look at all channels.",
        ))
    } else {
        let count = list.len();
        let (keys, rows) = (list.clone(), list);
        body.child(
            col()
                .key("directory-list")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    col()
                        .key("directory-rows")
                        .role("list")
                        .w_full()
                        .growth(Default::default())
                        .virtual_rows(
                            count,
                            ROW,
                            move |_: &State, at| keys[at].to_string().into(),
                            move |s: &State, at| draw(s, &rows[at]),
                        )
                        .virtual_row_heights(|_: &State, _| ROW)
                        .virtual_rows_version(version)
                        .virtual_row_heights_version(version),
                ),
        )
    };
    page.child(body)
}

fn draw(s: &State, id: &Id) -> El {
    let Some(channel) = s.store().channel(id).cloned() else {
        return el().h(ROW);
    };
    let name = s.channel_name(id).to_string();
    let mut facts = Vec::new();
    if let Some(count) = channel.members {
        facts.push(ui::count(count as usize, "member"));
    }
    if !channel.purpose.is_empty() {
        facts.push(channel.purpose.replace('\n', " "));
    } else if !channel.topic.is_empty() {
        facts.push(channel.topic.replace('\n', " "));
    }
    let (open, act) = (id.clone(), id.clone());
    let mark = if channel.kind == ChannelKind::Private {
        Icon::Lock
    } else {
        Icon::Hash
    };
    let action = if channel.is_member {
        ui::button("act", "Leave", Look::Plain)
            .on_press(move |s: &mut State| s.send(Cmd::Leave(act.clone())))
    } else {
        ui::button("act", "Join", Look::Primary)
            .on_press(move |s: &mut State| s.send(Cmd::Join(act.clone())))
    };
    row()
        .role("listitem")
        .label(name.clone())
        .hover_group()
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .h(ROW)
        .px(16.0)
        .gap(12.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .hover_fill(theme::raised())
        .on_press(move |s: &mut State, tx: &mut Tx| s.open_channel(&open, tx))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .gap(4.0)
                .child(
                    row()
                        .gap(4.0)
                        .center_y()
                        .child(mark.el(16.0, theme::text()))
                        .child(
                            text(name)
                                .font(theme::BODY_BOLD)
                                .color(theme::text())
                                .shrink()
                                .truncate(),
                        ),
                )
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .children(channel.is_member.then(|| {
                            row()
                                .gap(3.0)
                                .center_y()
                                .child(Icon::Check.el(14.0, theme::active()))
                                .child(text("Joined ·").font(theme::LABEL).color(theme::active()))
                        }))
                        .child(
                            text(facts.join(" · "))
                                .font(theme::LABEL)
                                .color(theme::muted())
                                .shrink()
                                .truncate(),
                        ),
                ),
        )
        .child(action.group_opacity(0.0, 1.0))
}
