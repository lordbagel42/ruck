//! What the user can do with the sections of the sidebar.

use std::rc::Rc;

use rune::{Align, El, Side, TextEdit, Tx};
use rustc_hash::FxHashSet;
use taut_slack::Id;
use taut_slack::engine::Cmd;
use taut_slack::store::SidebarSection;

use crate::checklist::Checklist;
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::overlay::{self, Overlay};
use crate::sidebar::People;
use crate::state::State;
use crate::ui::{self, Look};
use crate::{
    create, directory, emoji_picker, file_sections, header, section_share, settings, sweep, theme,
};

#[derive(Default)]
pub struct Ui {
    /// The section that changes. `None` makes a new one.
    id: Option<String>,
    name: TextEdit,
    pub emoji: String,
    /// The window shows the conversations, not the name.
    choosing: bool,
    /// Every conversation that can go into the section.
    all: Rc<[Id]>,
    picked: FxHashSet<Id>,
    filter: TextEdit,
    kind: Kind,
    /// Shows the picked ones alone.
    only: bool,
    /// The channel that the user joined just now.
    joined: Option<Id>,
    /// The window is for a section of files, and a new one takes these.
    files: Option<Rc<[Id]>>,
}

/// Which conversations the window lists.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Kind {
    #[default]
    All,
    Channels,
    Direct,
}

const LIST: Checklist = Checklist {
    key: "section-list",
    get: |s| &s.sections.picked,
    of: |s| &mut s.sections.picked,
    note: |s, id| {
        // Where it is now, if the user put it in another section.
        let store = s.store();
        let now = store.section_id(id).map(str::to_owned);
        let now = now.filter(|now| s.sections.id.as_ref() != Some(now));
        let sections = now.map(|now| (now, store.sidebar()));
        sections
            .and_then(|(now, all)| all.into_iter().find(|one| one.id == now))
            .map(|one| one.name)
            .unwrap_or_default()
    },
};

/// The menu of the sidebar's gear.
pub fn open_settings(s: &mut State, tx: &mut Tx) {
    sweep::load(s);
    let fresh = sweep::is_empty(s);
    let leave = Item::plain("Leave inactive channels", sweep::open).off(fresh);
    let leave = if fresh {
        leave.detail("Looking fresh! No new recommendations.")
    } else {
        leave
    };
    let filter = |_: &State| {
        let activity = Item::more("Activity", |s| {
            let shows = [
                ("All", ""),
                ("Unreads only", "hide_read_channels"),
                ("Mentions only", "show_mentions_only"),
            ];
            let now = s.store().pref_text("sidebar_behavior").to_owned();
            let rows = shows.map(|(label, show)| {
                Item::plain(label, move |s, _| {
                    settings::set(s, "sidebar_behavior", show)
                })
                .checked(now == show)
                .into()
            });
            rows.into()
        });
        let people = Item::more("People", |s| {
            let now = s.sidebar.people;
            let rows = People::ALL.map(|(who, label)| {
                Item::plain(label, move |s, _| s.sidebar.people = who)
                    .checked(who == now)
                    .into()
            });
            rows.into()
        });
        vec![activity.into(), people.into()]
    };
    let rows = vec![
        Item::more("Filter sidebar", filter).into(),
        leave.into(),
        Item::plain("Edit sidebar", |s, _| {
            s.sidebar.picked = Some(FxHashSet::default());
        })
        .into(),
        Row::Line,
        Item::plain("Create sidebar section", |s, tx| {
            edit(s, None, Vec::new(), tx);
        })
        .into(),
    ];
    menus::show(s, rows, [0.0, 0.0], tx);
    menus::beside(s, "sidebar-settings", Side::Bottom, Align::Start);
}

/// The sections that the conversations picked in the sidebar can move to.
pub fn open_move(s: &mut State, tx: &mut Tx) {
    let picked = s.sidebar.picked.iter().flatten().cloned();
    let picked: Rc<[Id]> = picked.collect();
    let move_to = |label: String, icon: Icon, to: Option<String>| {
        let picked = picked.clone();
        Item::new(label, icon, move |s, _| {
            for id in &*picked {
                place(s, id, to.as_deref());
            }
            s.sidebar.picked = Some(FxHashSet::default());
        })
    };
    let mut rows = vec![Row::Heading("Move to…".into())];
    let stars = picked.clone();
    rows.push(
        Item::new("Starred", Icon::Star, move |s, _| {
            for id in &*stars {
                header::set_star(s, id, true);
            }
            s.sidebar.picked = Some(FxHashSet::default());
        })
        .into(),
    );
    let (own, placed) = {
        let store = s.store();
        let own = store.sidebar().into_iter();
        let own: Vec<_> = own.filter(|one| one.kind == "standard").collect();
        (own, picked.iter().any(|id| store.section_id(id).is_some()))
    };
    for section in own {
        rows.push(move_to(section.name, Icon::Folder, Some(section.id)).into());
    }
    rows.push(Row::Line);
    if placed {
        rows.push(move_to("Remove from section".into(), Icon::Close, None).into());
    }
    let new = picked.clone();
    rows.push(
        Item::new("New section…", Icon::Plus, move |s, tx| {
            s.sidebar.picked = None;
            edit(s, None, new.to_vec(), tx);
        })
        .into(),
    );
    menus::show(s, rows, [0.0, 0.0], tx);
    menus::beside(s, "sidebar-move", Side::Top, Align::Start);
}

/// The menu that adds channels, beside the button with this key.
pub fn open_add(s: &mut State, button: &str, tx: &mut Tx) {
    let rows = vec![
        Item::plain("Create a new channel", create::open).into(),
        Item::plain("Browse channels", directory::open).into(),
    ];
    menus::show(s, rows, [0.0, 0.0], tx);
    menus::beside(s, button, Side::Bottom, Align::Start);
}

/// The menu of a section.
pub fn open_menu(s: &mut State, id: &str, at: [f32; 2], tx: &mut Tx) {
    let sections = s.store().sidebar();
    let Some(section) = sections.into_iter().find(|section| section.id == id) else {
        return;
    };
    let own = section.kind == "standard";
    let has_apps = section.kind == "recent_apps";
    let mut rows = vec![Row::Heading(section.name.clone())];
    if !has_apps {
        let channels = section.channels.clone();
        let read = move |s: &mut State, _: &mut Tx| {
            for channel in &channels {
                let cmd = s.store_mut().mark_channel_read(channel);
                s.send(cmd);
            }
        };
        rows.push(Item::new("Mark all as read", Icon::CheckBox, read).into());
    }
    let create = || Item::new("Create a channel", Icon::Hash, create::open);
    match section.kind.as_str() {
        "channels" => {
            rows.push(create().into());
            rows.push(Item::new("Browse channels", Icon::Search, directory::open).into());
        }
        "direct_messages" => {
            let start = crate::compose::open;
            rows.push(Item::new("Start direct message", Icon::Compose, start).into());
        }
        "recent_apps" => {
            let browse = crate::workflows::open_apps;
            rows.push(Item::new("Browse apps", Icon::Apps, browse).into());
        }
        "standard" => {
            rows.push(create().into());
            let shared = section.clone();
            let share = move |_: &State| {
                let (direct, link) = (shared.clone(), shared.clone());
                vec![
                    Item::new("Share directly", Icon::Forward, move |s, tx| {
                        section_share::open(s, &direct, tx);
                    })
                    .detail("Invite to public or private channels")
                    .into(),
                    Item::new("Copy section link", Icon::Link, move |s, _| {
                        section_share::copy_link(s, &link);
                    })
                    .detail(
                        "Private channels won’t be visible to people who aren’t already in them",
                    )
                    .into(),
                ]
            };
            rows.push(Item::more("Share", share).icon(Icon::Forward).into());
        }
        _ => {}
    }
    rows.push(Item::more("Manage section", move |s| manage_rows(s, &section, own)).into());
    menus::show(s, rows, at, tx);
}

fn manage_rows(s: &State, section: &SidebarSection, own: bool) -> Vec<Row> {
    let id = &section.id;
    let mut rows = Vec::new();
    if own {
        let id = id.clone();
        rows.push(
            Item::plain("Rename", move |s, tx| {
                edit(s, Some(&id), Vec::new(), tx);
            })
            .into(),
        );
    }
    rows.push(
        Item::plain("Create sidebar section", |s, tx| {
            edit(s, None, Vec::new(), tx);
        })
        .into(),
    );
    if own || section.kind == "stars" {
        let id = id.clone();
        rows.push(Item::plain("Manage conversations", move |s, tx| manage(s, &id, tx)).into());
    }
    let (up, down) = (id.clone(), id.clone());
    rows.push(Item::plain("Move up", move |s, _| shift(s, &up, true)).into());
    rows.push(Item::plain("Move down", move |s, _| shift(s, &down, false)).into());
    rows.push(Row::Line);
    rows.push(Row::Heading("Section settings".into()));
    rows.extend(view_rows(s, section));
    if own && !(section.channels.is_empty() && section.muted.is_empty()) {
        let all: Vec<Id> = section
            .channels
            .iter()
            .chain(&section.muted)
            .cloned()
            .collect();
        let quiet = {
            let store = s.store();
            all.iter().all(|id| store.is_muted(id))
        };
        let label = if quiet {
            "Unmute all conversations"
        } else {
            "Mute all conversations"
        };
        rows.push(Row::Line);
        rows.push(Row::Heading("Notifications".into()));
        rows.push(
            Item::plain(label, move |s, _| {
                for id in &all {
                    if s.store().is_muted(id) == quiet {
                        let cmd = s.store_mut().set_muted(id, !quiet);
                        s.send(cmd);
                    }
                }
            })
            .into(),
        );
    }
    if own {
        let id = id.clone();
        rows.push(Row::Line);
        rows.push(
            Item::plain("Delete section", move |s, _| confirm_delete(s, &id))
                .danger()
                .into(),
        );
    }
    rows
}

/// A setting of one section, as a menu with its choices.
fn choices(
    section: &str,
    label: &str,
    name: &'static str,
    now: &str,
    all: &'static [(&'static str, &'static str)],
) -> Row {
    let (section, now) = (section.to_owned(), now.to_owned());
    let chosen = all.iter().find(|(value, _)| *value == now);
    let chosen = chosen.map_or("", |(_, label)| label);
    let rows = move |_: &State| {
        let rows = all.iter().map(|(value, label)| {
            let section = section.clone();
            let pick = move |s: &mut State, _: &mut Tx| {
                let all = s.store_mut().set_section_pref(&section, name, value);
                for cmd in all {
                    s.send(cmd);
                }
            };
            Item::plain(*label, pick).checked(*value == now).into()
        });
        rows.collect()
    };
    Item::more(label, rows).keys(chosen).into()
}

/// What a section shows and its order, and the muted conversations that it hides.
fn view_rows(s: &State, section: &SidebarSection) -> Vec<Row> {
    const SHOWS: &[(&str, &str)] = &[
        ("active", "Active only"),
        ("hid", "Unreads"),
        ("all", "All"),
        ("mentions", "Mentions"),
    ];
    const SORTS: &[(&str, &str)] = &[
        ("default", "A–Z"),
        ("recent", "By most recent"),
        ("priority", "Priority"),
    ];
    let (shows, sort) = {
        let store = s.store();
        let sort = store.section_sort(&section.id, &section.kind);
        (store.section_shows(section).to_owned(), sort.to_owned())
    };
    // Each direct message mentions the user.
    let filters = &SHOWS[..SHOWS.len() - usize::from(section.direct)];
    let mut rows = vec![
        choices(&section.id, "Filter", "sidebar", &shows, filters),
        choices(&section.id, "Sort", "sort", &sort, SORTS),
    ];
    if !section.muted.is_empty() {
        let muted = section.muted.clone();
        let list = move |s: &State| {
            let open = |id: &Id| {
                let to = id.clone();
                let open = move |s: &mut State, tx: &mut Tx| s.open_channel(&to, tx);
                Row::from(Item::new(&*s.channel_name(id), Icon::BellOff, open))
            };
            muted.iter().map(open).collect()
        };
        rows.push(Item::more("Muted conversations", list).into());
    }
    rows
}

/// The sections that a conversation can move to, for its menu.
pub fn targets(s: &State, channel: &Id) -> Vec<Row> {
    let store = s.store();
    let now = store.section_id(channel).map(str::to_owned);
    let mut rows: Vec<Row> = Vec::new();
    for section in store.sidebar() {
        if section.kind != "standard" {
            continue;
        }
        let (id, channel) = (section.id.clone(), channel.clone());
        rows.push(
            Item::plain(section.name, move |s, _| place(s, &channel, Some(&id)))
                .checked(now.as_ref() == Some(&section.id))
                .into(),
        );
    }
    let starred = store.is_starred(channel);
    let (star, back, new) = (channel.clone(), channel.clone(), channel.clone());
    let label = if starred {
        "Remove from Starred"
    } else {
        "Move to Starred"
    };
    rows.insert(
        0,
        Item::plain(label, move |s, _| header::set_star(s, &star, !starred)).into(),
    );
    if now.is_some() && !starred {
        rows.push(Item::plain("Remove from section", move |s, _| place(s, &back, None)).into());
    }
    rows.push(Row::Line);
    rows.push(
        Item::plain("Move to new section…", move |s, tx| {
            edit(s, None, vec![new.clone()], tx);
        })
        .into(),
    );
    rows
}

pub fn join(s: &mut State, channel: &Id) {
    s.send(Cmd::Join(channel.clone()));
    s.sections.joined = Some(channel.clone());
}

/// Offers a section for the channel that the user joined, over its message box.
pub fn offer(s: &State, channel: &Id) -> Option<El> {
    let shows = {
        let store = s.store();
        s.sections.joined.as_ref() == Some(channel)
            && store.pref_on("channel_join_experience_enabled", true)
            && store.channel(channel).is_some_and(|one| one.is_member)
            && store.section_id(channel).is_none()
    };
    let owner = channel.clone();
    let text = format!(
        "Keep your sidebar organized. Where should #{} go?",
        s.channel_name(channel)
    );
    shows.then(|| {
        rune::row()
            .key("section-offer")
            .w_full()
            .px(12.0)
            .py(8.0)
            .gap(8.0)
            .center_y()
            .radius(8.0)
            .fill(crate::theme::blue_wash())
            .child(Icon::Folder.el(20.0, crate::theme::link()))
            .child(
                rune::text(text)
                    .font(crate::theme::BODY)
                    .color(crate::theme::text())
                    .grow(1.0)
                    .shrink()
                    .wrap(),
            )
            .child(
                ui::small_button("section-choose", "Choose a Section", Look::Plain).on_press(
                    move |s: &mut State, tx: &mut Tx| {
                        let rows = targets(s, &owner);
                        menus::show(s, rows, [0.0, 0.0], tx);
                        menus::beside(s, "section-choose", Side::Top, Align::End);
                    },
                ),
            )
            .child(
                ui::icon_button("section-later", "Not now", Icon::Close)
                    .on_press(|s: &mut State| s.sections.joined = None),
            )
    })
}

pub fn place(s: &mut State, channel: &Id, section: Option<&str>) {
    let cmd = s
        .store_mut()
        .set_section(channel, section.map(str::to_owned));
    s.send(cmd);
}

fn act(s: &mut State, what: &'static str, method: &'static str, params: Vec<(&str, String)>) {
    s.ask(method, params, move |s, result, tx| {
        if let Err(error) = result {
            s.toast(format!("Could not {what}. {error}"), tx);
        }
        s.send(Cmd::Sections);
    });
}

fn confirm_delete(s: &mut State, id: &str) {
    let id = id.to_owned();
    overlay::confirm(
        s,
        overlay::Confirm {
            title: "Remove this section?".into(),
            text: "Conversations in this section will move back to the Channels section of your Home sidebar.".into(),
            ok: "Remove".into(),
            danger: true,
            run: std::rc::Rc::new(move |s, _| {
                let params = vec![("channel_section_id", id.clone())];
                let method = "users.channelSections.delete";
                act(s, "delete the section", method, params);
            }),
        },
    );
}

/// Moves a section over its neighbour.
fn shift(s: &mut State, id: &str, up: bool) {
    let ids: Vec<String> = s.store().sidebar().into_iter().map(|one| one.id).collect();
    let Some(at) = ids.iter().position(|one| one == id) else {
        return;
    };
    let next = if up {
        match at.checked_sub(1) {
            Some(before) => ids.get(before),
            None => return,
        }
    } else if at + 1 < ids.len() {
        ids.get(at + 2)
    } else {
        return;
    };
    let params = vec![
        ("channel_section_id", id.to_owned()),
        ("next_channel_section_id", next.cloned().unwrap_or_default()),
    ];
    act(s, "move the section", "users.channelSections.set", params);
}

/// Opens the window that makes a section with these conversations, or changes a section's name.
pub fn edit(s: &mut State, id: Option<&str>, picked: Vec<Id>, tx: &mut Tx) {
    start(s, id);
    s.sections.picked = picked.into_iter().collect();
    overlay::push(s, Overlay::Section);
    tx.focus_when_shown("section-name", false);
}

/// Opens the same window for a section of files. A new one takes these files.
pub fn edit_files(
    s: &mut State,
    id: Option<String>,
    name: &str,
    emoji: String,
    files: Rc<[Id]>,
    tx: &mut Tx,
) {
    s.sections = Ui {
        id,
        name: TextEdit::new(name),
        emoji,
        joined: s.sections.joined.take(),
        files: Some(files),
        ..Ui::default()
    };
    overlay::push(s, Overlay::Section);
    tx.focus_when_shown("section-name", false);
}

/// Opens the window with the conversations of a section.
pub fn manage(s: &mut State, id: &str, tx: &mut Tx) {
    start(s, Some(id));
    s.sections.choosing = true;
    s.sections.picked = inside(s, id);
    overlay::push(s, Overlay::Section);
    tx.focus_when_shown("section-filter", false);
}

/// The conversations that are in a section now.
fn inside(s: &State, id: &str) -> FxHashSet<Id> {
    let sections = s.store().sidebar();
    let section = sections.into_iter().find(|one| one.id == id);
    let section = section.into_iter();
    let ids = section.flat_map(|one| one.channels.into_iter().chain(one.muted));
    ids.collect()
}

fn start(s: &mut State, id: Option<&str>) {
    let sections = s.store().sidebar();
    let mut all: Vec<_> = sections
        .iter()
        .flat_map(|one| one.channels.iter().chain(&one.muted))
        .map(|id| (s.channel_name(id).to_lowercase(), id.clone()))
        .collect();
    all.sort();
    let known = sections.into_iter().find(|one| id == Some(&*one.id));
    s.sections = Ui {
        id: known.as_ref().map(|section| section.id.clone()),
        name: TextEdit::new(known.as_ref().map_or("", |section| &section.name)),
        emoji: known.map(|section| section.emoji).unwrap_or_default(),
        all: all.into_iter().map(|(_, id)| id).collect(),
        joined: s.sections.joined.take(),
        ..Ui::default()
    };
}

/// Puts the conversations in the section, and takes out the ones that the user cleared.
fn arrange(s: &mut State, id: &str, picked: &FxHashSet<Id>) {
    let before = inside(s, id);
    let stars = {
        let sections = s.store().sidebar();
        sections
            .iter()
            .any(|one| one.id == id && one.kind == "stars")
    };
    let mut change = |channel: &Id, on: bool| {
        if stars {
            header::set_star(s, channel, on);
        } else {
            place(s, channel, on.then_some(id));
        }
    };
    before.difference(picked).for_each(|id| change(id, false));
    picked.difference(&before).for_each(|id| change(id, true));
}

fn save(s: &mut State, tx: &mut Tx) {
    let name = s.sections.name.text.trim().to_owned();
    let (known, choosing) = (s.sections.id.clone(), s.sections.choosing);
    if name.is_empty() && !choosing {
        return;
    }
    if let Some(files) = s.sections.files.take() {
        overlay::close(s, tx);
        let emoji = std::mem::take(&mut s.sections.emoji);
        file_sections::save(s, known, name, emoji, files);
        return;
    }
    match known {
        Some(id) if !choosing => {
            overlay::close(s, tx);
            let params = vec![
                ("name", name),
                ("emoji", std::mem::take(&mut s.sections.emoji)),
                ("channel_section_id", id),
            ];
            act(s, "change the section", "users.channelSections.set", params);
        }
        None if !choosing => {
            s.sections.choosing = true;
            tx.focus_when_shown("section-filter", false);
        }
        _ => {
            let now = s.sections.id.as_deref().map(|id| inside(s, id));
            let now = now.unwrap_or_default();
            let elsewhere = {
                let store = s.store();
                let picked = &s.sections.picked;
                let mut new = picked.difference(&now);
                new.any(|id| store.section_id(id).is_some())
            };
            if !elsewhere {
                finish(s, tx);
                return;
            }
            let ask = overlay::Confirm {
                title: "Move conversations?".into(),
                text: "Some conversations you selected are already organized in other sections. Are you sure you want to move them here?".into(),
                ok: "Move Conversations".into(),
                danger: false,
                run: Rc::new(finish),
            };
            overlay::push(s, Overlay::Ask(ask, "Edit Selections".into()));
        }
    }
}

/// Makes the section, or changes what is in it.
fn finish(s: &mut State, tx: &mut Tx) {
    overlay::close(s, tx);
    let picked = std::mem::take(&mut s.sections.picked);
    if let Some(id) = s.sections.id.take() {
        arrange(s, &id, &picked);
        return;
    }
    let name = s.sections.name.text.trim().to_owned();
    let emoji = std::mem::take(&mut s.sections.emoji);
    make(s, name, emoji, picked.into_iter().collect());
}

fn make(s: &mut State, name: String, emoji: String, channels: Vec<Id>) {
    let params = vec![("name", name), ("emoji", emoji)];
    let method = "users.channelSections.create";
    s.ask(method, params, move |s, result, tx| match result {
        Ok(made) => {
            let id = made["channel_section_id"].as_str().map(str::to_owned);
            for channel in channels {
                let from = s.store().section_id(&channel).map(str::to_owned);
                s.send(Cmd::Move {
                    channel,
                    from,
                    to: id.clone(),
                });
            }
            s.send(Cmd::Sections);
        }
        Err(error) => s.toast(format!("Could not make the section. {error}"), tx),
    });
}

/// Joins the channels of a section that somebody shared, and makes the same section.
pub fn adopt(s: &mut State, name: &str, emoji: &str, channels: &[Id]) {
    for id in channels {
        let known = s.store().channel(id).is_some_and(|one| one.is_member);
        if !known {
            s.send(Cmd::Join(id.clone()));
        }
    }
    make(s, name.to_owned(), emoji.to_owned(), channels.to_vec());
}

pub fn edit_view(s: &State) -> El {
    if s.sections.choosing {
        return conversations_view(s);
    }
    let new = s.sections.id.is_none();
    let of_files = s.sections.files.is_some();
    let steps = new && !of_files;
    let emoji = &s.sections.emoji;
    let mark = if emoji.is_empty() {
        Icon::Smile.el(20.0, theme::muted())
    } else {
        crate::messages::body::emoji(s, emoji, 20.0)
    };
    let field = rune::row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            ui::plain_button("section-emoji", "Choose an emoji")
                .size(36.0, 36.0)
                .radius(8.0)
                .border(1.0, theme::input_edge())
                .hover_fill(theme::hover())
                .on_press(|s: &mut State, tx: &mut Tx| {
                    emoji_picker::open(s, emoji_picker::Target::Section, "section-emoji", tx);
                })
                .child(mark),
        )
        .child(
            ui::labeled_field(
                "section-name",
                "",
                if of_files {
                    "Enter a section name"
                } else {
                    "Ex: Project Beta"
                },
                &s.sections.name,
                |s| Some(&mut s.sections.name),
            )
            .grow(1.0)
            .shrink(),
        );
    let ok = ui::button(
        "section-save",
        if steps { "Next" } else { "Save" },
        Look::Primary,
    );
    let ok = if s.sections.name.text.trim().is_empty() {
        ui::off_button("section-save", if steps { "Next" } else { "Save" })
    } else {
        ok.default_button().on_press(save)
    };
    let label = rune::text(if of_files {
        "Name your section"
    } else {
        "Section name"
    })
    .font(theme::BODY_BOLD)
    .color(theme::text());
    ui::modal(
        "section",
        match (of_files, new) {
            (false, true) => "Create a section",
            (false, false) => "Rename section",
            (true, true) => "Create a sidebar section",
            (true, false) => "Rename this section",
        },
        480.0,
        vec![label, field],
        vec![
            ui::step(steps.then_some("Step 1 of 2")),
            ui::button(
                "section-cancel",
                if of_files { "Close" } else { "Cancel" },
                Look::Plain,
            )
            .on_press(overlay::close),
            ok,
        ],
        overlay::close,
    )
}

/// The conversations that fit the words and the tab.
fn listed(s: &State) -> Rc<[Id]> {
    let ui = &s.sections;
    let words = ui.filter.text.trim().trim_start_matches(['#', '@']);
    let words = words.to_lowercase();
    if words.is_empty() && ui.kind == Kind::All && !ui.only {
        return ui.all.clone();
    }
    let fits = |id: &&Id| {
        let direct = s.store().channel(id).is_some_and(|one| one.is_dm());
        let kind = match ui.kind {
            Kind::All => true,
            Kind::Channels => !direct,
            Kind::Direct => direct,
        };
        kind && (!ui.only || ui.picked.contains(*id))
            && (words.is_empty() || s.channel_name(id).to_lowercase().contains(&words))
    };
    ui.all.iter().filter(fits).cloned().collect()
}

fn conversations_view(s: &State) -> El {
    let ui = &s.sections;
    let new = ui.id.is_none();
    let ids = listed(s);
    let kinds = [
        (Kind::All, "All"),
        (Kind::Channels, "Channels"),
        (Kind::Direct, "Direct Messages"),
    ];
    let tabs = kinds.map(|(kind, label)| {
        ui::pill(format!("section-kind-{kind:?}"), label, ui.kind == kind)
            .on_press(move |s: &mut State| s.sections.kind = kind)
    });
    let only = ui::pill("section-only", "Selected Only", ui.only)
        .on_press(|s: &mut State| s.sections.only = !s.sections.only);
    let mut body = vec![
        ui::labeled_field("section-filter", "", "Filter by name…", &ui.filter, |s| {
            Some(&mut s.sections.filter)
        }),
        rune::row()
            .w_full()
            .gap(8.0)
            .children(tabs)
            .child(rune::spacer())
            .child(only),
    ];
    if ids.is_empty() {
        body.push(
            rune::text("If you can’t find a conversation, try searching for it by name.")
                .font(theme::BODY)
                .color(theme::muted())
                .w_full()
                .py(24.0)
                .wrap(),
        );
    } else {
        body.push(LIST.all(s, &ids, "Select all"));
        body.push(LIST.view(&ids, 300.0));
    }
    let ok = match (new, ui.picked.is_empty()) {
        (true, true) => "Skip",
        (true, false) => "Add Conversations",
        (false, _) => "Update Section",
    };
    let count = format!("{} selected", ui.picked.len());
    let note = if new { "Step 2 of 2" } else { &count };
    let back = if new {
        ui::button("section-back", "Back", Look::Plain)
            .on_press(|s: &mut State| s.sections.choosing = false)
    } else {
        ui::button("section-cancel", "Cancel", Look::Plain).on_press(overlay::close)
    };
    ui::modal(
        "section",
        if new {
            "Add conversations"
        } else {
            "Manage conversations"
        },
        560.0,
        body,
        vec![
            ui::step(Some(note)),
            back,
            ui::button("section-save", ok, Look::Primary)
                .default_button()
                .on_press(save),
        ],
        overlay::close,
    )
}

/// The second step of a new section, for a picture of it.
pub fn scene(s: &mut State) {
    s.sections.name = TextEdit::new("Project Beta");
    s.sections.choosing = true;
}
