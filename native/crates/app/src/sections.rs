//! What the user can do with the sections of the sidebar.

use rune::{Align, El, Side, TextEdit, Tx};
use taut_slack::Id;
use taut_slack::engine::Cmd;
use taut_slack::store::SidebarSection;

use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::ui::{self, Look};
use crate::{create, directory, emoji_picker, header, settings};

#[derive(Default)]
pub struct Ui {
    /// The section that changes. `None` makes a new one.
    id: Option<String>,
    name: TextEdit,
    pub emoji: String,
    /// The conversation that goes into the new section.
    channel: Option<Id>,
    /// The channel that the user joined just now.
    joined: Option<Id>,
}

/// The menu of the sidebar's gear.
pub fn open_settings(s: &mut State, tx: &mut Tx) {
    let rows = vec![
        Item::more("Filter sidebar", |s| {
            let shows = [
                ("All conversations", ""),
                ("Unreads only", "hide_read_channels"),
                ("Mentions only", "show_mentions_only"),
            ];
            let now = s.store().pref_text("sidebar_behavior").to_owned();
            let mut rows = vec![Row::Heading("Show".into())];
            rows.extend(shows.map(|(label, show)| {
                Item::plain(label, move |s, _| {
                    settings::set(s, "sidebar_behavior", show)
                })
                .checked(now == show)
                .into()
            }));
            rows.push(Row::Line);
            let switches = [
                ("Photos beside direct messages", "show_sidebar_avatars"),
                ("All unreads", "enable_unread_view"),
            ];
            rows.extend(switches.map(|(label, name)| {
                let on = s.store().pref_on(name, false);
                let flip = if on { "false" } else { "true" };
                Item::plain(label, move |s, _| settings::set(s, name, flip))
                    .checked(on)
                    .into()
            }));
            rows
        })
        .into(),
        Item::plain("Collapse all sections", |s, _| {
            let ids = s.store().sidebar().into_iter().map(|section| section.id);
            let ids: Vec<_> = ids.collect();
            s.prefs.collapsed.extend(ids);
        })
        .into(),
        Item::plain("Expand all sections", |s, _| s.prefs.collapsed.clear()).into(),
        Row::Line,
        Item::plain("Create sidebar section", |s, tx| edit(s, None, None, tx)).into(),
        Item::plain("Preferences", |s, _| settings::open(s, "Home")).into(),
    ];
    menus::show(s, rows, [0.0, 0.0], tx);
    menus::beside(s, "sidebar-settings", Side::Bottom, Align::Start);
}

/// The menu of the plus beside the channels.
pub fn open_add(s: &mut State, tx: &mut Tx) {
    let rows = vec![
        Item::plain("Create a channel", create::open).into(),
        Item::plain("Browse channels", directory::open).into(),
    ];
    menus::show(s, rows, [0.0, 0.0], tx);
    menus::beside(s, "section-add", Side::Bottom, Align::Start);
}

/// The menu of a section.
pub fn open_menu(s: &mut State, id: &str, at: [f32; 2], tx: &mut Tx) {
    let sections = s.store().sidebar();
    let Some(section) = sections.into_iter().find(|section| section.id == id) else {
        return;
    };
    let own = section.kind == "standard";
    let channels = section.channels.clone();
    let mut rows = vec![
        Row::Heading(section.name.clone()),
        Item::new("Mark all as read", Icon::CheckBox, move |s, _| {
            for channel in &channels {
                let cmd = s.store_mut().mark_channel_read(channel);
                s.send(cmd);
            }
        })
        .into(),
    ];
    match section.kind.as_str() {
        "channels" => {
            rows.push(Item::new("Create a channel", Icon::Plus, create::open).into());
            rows.push(
                Item::new("Browse channels", Icon::Search, |s, tx| {
                    directory::open(s, tx);
                })
                .into(),
            );
        }
        "direct_messages" => {
            rows.push(Item::new("New message", Icon::Compose, crate::compose::open).into());
        }
        _ => {}
    }
    rows.extend(view_rows(s, &section));
    let id = section.id.clone();
    rows.push(
        Item::more("Manage section", move |_| {
            let mut rows = Vec::new();
            if own {
                let (edited, gone) = (id.clone(), id.clone());
                rows.push(
                    Item::plain("Rename section", move |s, tx| {
                        edit(s, Some(&edited), None, tx);
                    })
                    .into(),
                );
                rows.push(
                    Item::plain("Delete section", move |s, _| confirm_delete(s, &gone))
                        .danger()
                        .into(),
                );
                rows.push(Row::Line);
            }
            let (up, down) = (id.clone(), id.clone());
            rows.push(Item::plain("Move up", move |s, _| shift(s, &up, true)).into());
            rows.push(Item::plain("Move down", move |s, _| shift(s, &down, false)).into());
            rows.push(Row::Line);
            rows.push(Item::plain("Create new section", |s, tx| edit(s, None, None, tx)).into());
            rows
        })
        .into(),
    );
    menus::show(s, rows, at, tx);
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
        ("default", "Alphabetically"),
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
        Row::Line,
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
    rows.push(Row::Line);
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
            edit(s, None, Some(new.clone()), tx);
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
            title: "Delete this section?".into(),
            text: "Its conversations go back to Channels and Direct messages.".into(),
            ok: "Delete".into(),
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

/// Opens the window that makes a section or changes one.
pub fn edit(s: &mut State, id: Option<&str>, channel: Option<Id>, tx: &mut Tx) {
    let known = id.and_then(|id| {
        let sections = s.store().sidebar();
        sections.into_iter().find(|section| section.id == id)
    });
    s.sections = Ui {
        id: known.as_ref().map(|section| section.id.clone()),
        name: TextEdit::new(known.as_ref().map_or("", |section| &section.name)),
        emoji: known.map(|section| section.emoji).unwrap_or_default(),
        channel,
        joined: s.sections.joined.take(),
    };
    overlay::push(s, Overlay::Section);
    tx.focus_when_shown("section-name", false);
}

fn save(s: &mut State, tx: &mut Tx) {
    let name = s.sections.name.text.trim().to_owned();
    if name.is_empty() {
        return;
    }
    overlay::close(s, tx);
    let ui = std::mem::take(&mut s.sections);
    let mut params = vec![("name", name), ("emoji", ui.emoji)];
    if let Some(id) = ui.id {
        params.push(("channel_section_id", id));
        act(s, "change the section", "users.channelSections.set", params);
        return;
    }
    let method = "users.channelSections.create";
    s.ask(method, params, move |s, result, tx| match result {
        Ok(made) => {
            let id = made["channel_section_id"].as_str().map(str::to_owned);
            if let (Some(channel), Some(id)) = (ui.channel, id) {
                let from = s.store().section_id(&channel).map(str::to_owned);
                s.send(Cmd::Move {
                    channel,
                    from,
                    to: Some(id),
                });
            }
            s.send(Cmd::Sections);
        }
        Err(error) => s.toast(format!("Could not make the section. {error}"), tx),
    });
}

pub fn edit_view(s: &State) -> El {
    let new = s.sections.id.is_none();
    let emoji = &s.sections.emoji;
    let mark = if emoji.is_empty() {
        Icon::Smile.el(20.0, crate::theme::muted())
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
                .border(1.0, crate::theme::input_edge())
                .hover_fill(crate::theme::hover())
                .on_press(|s: &mut State, tx: &mut Tx| {
                    emoji_picker::open(s, emoji_picker::Target::Section, "section-emoji", tx);
                })
                .child(mark),
        )
        .child(
            ui::labeled_field("section-name", "", "Section name", &s.sections.name, |s| {
                Some(&mut s.sections.name)
            })
            .grow(1.0)
            .shrink(),
        );
    let ok = if new { "Create" } else { "Save" };
    ui::modal(
        "section",
        if new {
            "Create a section"
        } else {
            "Rename section"
        },
        480.0,
        vec![field],
        vec![
            ui::button("section-cancel", "Cancel", Look::Plain).on_press(overlay::close),
            ui::button("section-save", ok, Look::Primary)
                .default_button()
                .on_press(save),
        ],
        overlay::close,
    )
}
