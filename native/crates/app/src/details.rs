//! The window with a conversation's facts, members and settings.

use rune::{Cursor, Cx, El, TextEdit, Tx, col, el, row, text};
use taut_slack::Id;
use taut_slack::engine::Cmd;
use taut_slack::model::{Channel, ChannelKind};

use crate::icons::Icon;
use crate::overlay::Overlay;
use crate::state::State;
use crate::ui::Look;
use crate::{sidebar, theme, ui};

#[derive(Default)]
pub struct Ui {
    channel: Id,
    tab: Tab,
    find: TextEdit,
    edit: TextEdit,
    editing: Option<Field>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Tab {
    #[default]
    About,
    Members,
    Settings,
}

/// A text of the channel that the user can change.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Field {
    Topic,
    Purpose,
    Name,
}

impl Field {
    fn label(self) -> &'static str {
        match self {
            Self::Topic => "Topic",
            Self::Purpose => "Description",
            Self::Name => "Channel name",
        }
    }

    fn of(self, channel: &Channel) -> &str {
        match self {
            Self::Topic => &channel.topic,
            Self::Purpose => &channel.purpose,
            Self::Name => &channel.name,
        }
    }
}

pub fn open(s: &mut State, channel: &Id, tab: Tab, _: &mut Tx) {
    s.details = Ui {
        channel: channel.clone(),
        tab,
        ..Ui::default()
    };
    s.send(Cmd::ChannelInfo(channel.clone()));
    s.send(Cmd::Members(channel.clone()));
    s.overlay = Some(Overlay::Details);
}

fn save(s: &mut State, _: &mut Tx) {
    let Some(field) = s.details.editing.take() else {
        return;
    };
    let value = s.details.edit.text.trim().to_owned();
    let (what, method, name) = match field {
        Field::Topic => ("change the topic", "conversations.setTopic", "topic"),
        Field::Purpose => (
            "change the description",
            "conversations.setPurpose",
            "purpose",
        ),
        Field::Name => ("rename the channel", "conversations.rename", "name"),
    };
    let channel = s.details.channel.clone();
    s.send(Cmd::Act {
        what,
        method,
        params: vec![("channel", channel.to_string()), (name, value)],
        refresh: Some(channel),
    });
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let ui = &s.details;
    let Some(channel) = s.store().channel(&ui.channel).cloned() else {
        return el().key("details");
    };
    let id = channel.id.clone();
    let muted = s.store().is_muted(&id);
    let starred = s.store().is_starred(&id);
    let title = row()
        .w_full()
        .pl(28.0)
        .pr(16.0)
        .pt(18.0)
        .gap(8.0)
        .center_y()
        .child(sidebar::channel_mark(s, &channel, theme::text()))
        .child(
            text(s.channel_name(&id).to_string())
                .role("heading")
                .font(theme::HEADING)
                .color(theme::text())
                .grow(1.0)
                .shrink()
                .truncate(),
        )
        .child(
            ui::icon_button("close-dialog", "Close", Icon::Close)
                .size(36.0, 36.0)
                .on_press(|s: &mut State| s.overlay = None),
        );
    let (star_id, mute_id) = (id.clone(), id.clone());
    let actions = row()
        .w_full()
        .px(28.0)
        .py(14.0)
        .gap(8.0)
        .children((!channel.is_dm()).then(|| {
            let icon = if starred { Icon::Starred } else { Icon::Star };
            small(
                "details-star",
                if starred { "Starred" } else { "Star" },
                icon,
            )
            .on_press(move |s: &mut State| {
                let cmd = s.store_mut().set_starred(&star_id, !starred);
                s.send(cmd);
            })
        }))
        .child(
            small(
                "details-mute",
                if muted { "Muted" } else { "Mute" },
                if muted { Icon::BellOff } else { Icon::Bell },
            )
            .on_press(move |s: &mut State| {
                let cmd = s.store_mut().set_muted(&mute_id, !muted);
                s.send(cmd);
            }),
        );
    let count = channel
        .members
        .map_or_else(|| "Members".to_owned(), |count| format!("Members {count}"));
    let tab = |key: &'static str, label: &str, tab: Tab| {
        ui::tab(key, label, ui.tab == tab).on_press(move |s: &mut State| {
            s.details.tab = tab;
            s.details.editing = None;
        })
    };
    let mut tabs = vec![
        tab("tab-about", "About", Tab::About),
        tab("tab-members", &count, Tab::Members),
    ];
    if !channel.is_dm() {
        tabs.push(tab("tab-settings", "Settings", Tab::Settings));
    }
    let body = match ui.tab {
        Tab::About => about(s, &channel),
        Tab::Members => members(s, &channel),
        Tab::Settings => settings(s, &channel),
    };
    ui::dialog(
        "details-dialog",
        "Channel details",
        576.0,
        [
            title,
            actions,
            ui::tabs(tabs).px(20.0),
            col()
                .w_full()
                .h(440.0)
                .min_h(0.0)
                .shrink()
                .fill(theme::canvas())
                .child(body),
        ],
    )
}

fn small(key: &'static str, label: &str, icon: Icon) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .h(28.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(8.0)
        .border(1.0, theme::edge())
        .hover_fill(theme::hover())
        .child(icon.el(16.0, theme::text()))
        .child(text(label).font(theme::LABEL_BOLD).color(theme::text()))
}

fn card(rows: Vec<El>) -> El {
    let last = rows.len().saturating_sub(1);
    col()
        .w_full()
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .children(rows.into_iter().enumerate().map(|(at, row)| {
            if at == last {
                row
            } else {
                row.border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
            }
        }))
}

fn fact(label: &str, value: &str) -> El {
    col()
        .w_full()
        .px(20.0)
        .py(14.0)
        .gap(4.0)
        .child(text(label).font(theme::BODY_BOLD).color(theme::text()))
        .child(text(value).font(theme::BODY).color(theme::muted()).wrap())
}

/// A text with an Edit link, or its field while the user edits it.
fn editable(s: &State, channel: &Channel, field: Field) -> El {
    let label = field.label();
    let value = field.of(channel);
    if s.details.editing == Some(field) {
        return col()
            .w_full()
            .px(20.0)
            .py(14.0)
            .gap(10.0)
            .child(text(label).font(theme::BODY_BOLD).color(theme::text()))
            .child(
                ui::field(&s.details.edit, "details-field", label, "")
                    .autofocus()
                    .on_edit(|s: &mut State| &mut s.details.edit)
                    .on_submit(save),
            )
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .justify_end()
                    .child(
                        ui::button("cancel", "Cancel", Look::Plain)
                            .on_press(|s: &mut State| s.details.editing = None),
                    )
                    .child(ui::button("save", "Save", Look::Primary).on_press(save)),
            );
    }
    let text_now = value.to_owned();
    row()
        .key(format!("edit-{label}"))
        .role("button")
        .label(format!("Edit {label}"))
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .px(20.0)
        .py(14.0)
        .gap(12.0)
        .items_start()
        .hover_fill(theme::raised())
        .on_press(move |s: &mut State, tx: &mut Tx| {
            s.details.edit = TextEdit::default();
            s.details.edit.insert(&text_now);
            s.details.editing = Some(field);
            tx.focus_when_shown("details-field", false);
        })
        .child(
            col()
                .grow(1.0)
                .shrink()
                .gap(4.0)
                .child(text(label).font(theme::BODY_BOLD).color(theme::text()))
                .child(
                    text(if value.is_empty() {
                        format!("Add a {}", label.to_lowercase())
                    } else {
                        value.to_owned()
                    })
                    .font(theme::BODY)
                    .color(theme::muted())
                    .wrap(),
                ),
        )
        .child(text("Edit").font(theme::LABEL_BOLD).color(theme::link()))
}

fn about(s: &State, channel: &Channel) -> El {
    let mut facts = Vec::new();
    if !channel.is_dm() {
        facts.push(editable(s, channel, Field::Topic));
        facts.push(editable(s, channel, Field::Purpose));
        if let Some(creator) = &channel.creator {
            let day = rune::LocalTime::at(channel.created * 1000);
            let months = [
                "January",
                "February",
                "March",
                "April",
                "May",
                "June",
                "July",
                "August",
                "September",
                "October",
                "November",
                "December",
            ];
            let month = months[(day.month as usize - 1).min(11)];
            facts.push(fact(
                "Created by",
                &format!(
                    "{} on {month} {}, {}",
                    s.user_name(creator),
                    day.day,
                    day.year
                ),
            ));
        }
    }
    let id = channel.id.clone();
    let leave = (!channel.is_dm() && channel.is_member).then(|| {
        card(vec![
            row()
                .key("leave")
                .role("button")
                .label("Leave channel")
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .w_full()
                .px(20.0)
                .py(14.0)
                .hover_fill(theme::raised())
                .on_press(move |s: &mut State| {
                    s.overlay = None;
                    s.send(Cmd::Leave(id.clone()));
                })
                .child(
                    text("Leave channel")
                        .font(theme::BODY_BOLD)
                        .color(theme::danger()),
                ),
        ])
    });
    let copy = channel.id.to_string();
    ui::scroller("about")
        .h_full()
        .px(20.0)
        .py(20.0)
        .gap(16.0)
        .children((!facts.is_empty()).then(|| card(facts)))
        .children(leave)
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(
                    text(format!("Channel ID: {}", channel.id))
                        .font(theme::LABEL)
                        .color(theme::muted()),
                )
                .child(
                    ui::icon_button("copy-id", "Copy the channel ID", Icon::Copy)
                        .size(24.0, 24.0)
                        .on_press(move |_: &mut State, tx: &mut Tx| tx.copy(copy.clone())),
                ),
        )
}

fn members(s: &State, channel: &Channel) -> El {
    let query = s.details.find.text.trim().to_lowercase();
    let list = {
        let store = s.store();
        let known = store
            .members(&channel.id)
            .filter(|members| !members.is_empty())
            .unwrap_or(&channel.people);
        let mut list: Vec<(Id, String)> = known
            .iter()
            .map(|id| {
                let user = store.user(id);
                (
                    id.clone(),
                    user.map_or_else(String::new, |user| user.name().to_lowercase()),
                )
            })
            .filter(|(_, name)| name.contains(&query))
            .collect();
        list.sort_by(|a, b| a.1.cmp(&b.1));
        list
    };
    let loading = list.is_empty() && query.is_empty();
    let content = if loading {
        ui::loading("Loading members")
    } else if list.is_empty() {
        ui::notice(
            Icon::People,
            "Nobody matches",
            "Check the spelling of the name.",
        )
    } else {
        ui::scroller("member-list")
            .grow(1.0)
            .pb(12.0)
            .children(list.into_iter().map(|(id, _)| person(s, id)))
    };
    col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(
            el().w_full().px(20.0).py(20.0).pb(12.0).child(
                ui::field(
                    &s.details.find,
                    "find-members",
                    "Find members",
                    "Find members",
                )
                .on_edit(|s: &mut State| &mut s.details.find),
            ),
        )
        .child(content)
}

fn person(s: &State, id: Id) -> El {
    let user = s.store().user(&id).cloned();
    let title = user
        .as_ref()
        .map(|user| {
            if user.title.is_empty() {
                user.real_name.clone()
            } else {
                user.title.clone()
            }
        })
        .unwrap_or_default();
    let you = if s.store().me == id { " (you)" } else { "" };
    let name = format!("{}{you}", s.user_name(&id));
    row()
        .key(format!("member-{id}"))
        .role("button")
        .label(name.clone())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .h(52.0)
        .px(20.0)
        .gap(12.0)
        .center_y()
        .hover_fill(theme::hover())
        .child(ui::avatar_with_presence(s, &id, 36.0))
        .child(
            col()
                .shrink()
                .child(
                    text(name)
                        .font(theme::BODY_BOLD)
                        .color(theme::text())
                        .truncate(),
                )
                .children((!title.is_empty()).then(|| {
                    text(title)
                        .font(theme::LABEL)
                        .color(theme::muted())
                        .truncate()
                })),
        )
        .on_press(move |s: &mut State, tx: &mut Tx| {
            s.overlay = None;
            s.open_profile(&id, tx);
        })
}

fn settings(s: &State, channel: &Channel) -> El {
    let id = channel.id.clone();
    let privacy = if channel.kind == ChannelKind::Private {
        "Private: only invited people can find and read it."
    } else {
        "Public: anyone in the workspace can find and join it."
    };
    ui::scroller("channel-settings")
        .h_full()
        .px(20.0)
        .py(20.0)
        .gap(16.0)
        .child(card(vec![
            editable(s, channel, Field::Name),
            fact("Visibility", privacy),
        ]))
        .child(card(vec![
            row()
                .key("archive")
                .role("button")
                .label("Archive channel for everyone")
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .w_full()
                .px(20.0)
                .py(14.0)
                .gap(8.0)
                .center_y()
                .hover_fill(theme::raised())
                .on_press(move |s: &mut State| {
                    s.overlay = None;
                    s.send(Cmd::Act {
                        what: "archive the channel",
                        method: "conversations.archive",
                        params: vec![("channel", id.to_string())],
                        refresh: None,
                    });
                })
                .child(Icon::Archive.el(18.0, theme::danger()))
                .child(
                    text("Archive channel for everyone")
                        .font(theme::BODY_BOLD)
                        .color(theme::danger()),
                ),
        ]))
}
