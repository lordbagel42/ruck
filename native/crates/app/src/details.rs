//! The window with a conversation's facts, members, tabs, apps and settings.

use std::rc::Rc;

use rune::{Align, Cursor, Cx, El, Side, TextEdit, Tx, col, el, row, text};
use taut_slack::Id;
use taut_slack::engine::Cmd;
use taut_slack::model::{Channel, ChannelKind};
use taut_slack::store::Level;

use crate::directory::Who;
use crate::icons::Icon;
use crate::menus::{self, Item};
use crate::messages::{body, when};
use crate::overlay::{self, Confirm, Overlay};
use crate::state::{Page, State};
use crate::ui::Look;
use crate::{channel_tabs, header, invite, sidebar, theme, ui};

#[derive(Default)]
pub struct Ui {
    channel: Id,
    tab: Tab,
    find: TextEdit,
    who: Who,
    edit: TextEdit,
    editing: Option<Field>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Tab {
    #[default]
    About,
    Members,
    Tabs,
    Integrations,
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

pub fn open(s: &mut State, channel: &Id, tab: Tab, tx: &mut Tx) {
    s.details = Ui {
        channel: channel.clone(),
        tab,
        ..Ui::default()
    };
    s.send(Cmd::ChannelInfo(channel.clone()));
    s.send(Cmd::Members(channel.clone()));
    s.overlay = Some(Overlay::Details);
    if tab == Tab::Members {
        tx.focus_when_shown("find-members", false);
    }
}

/// Opens the window of the conversation that the page shows.
pub fn open_here(s: &mut State, tab: Tab, tx: &mut Tx) {
    if let Page::Channel(channel) = &s.page {
        open(s, &channel.clone(), tab, tx);
    }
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
    let direct = channel.is_dm();
    let title = row()
        .w_full()
        .pl(28.0)
        .pr(20.0)
        .pt(16.0)
        .gap(2.0)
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
                .on_press(overlay::close),
        );
    let (star_id, bell_id, call_id) = (id.clone(), id.clone(), id.clone());
    let starred = s.store().is_starred(&id);
    let star = if starred {
        Icon::Starred.el(16.0, theme::yellow())
    } else {
        Icon::Star.el(16.0, theme::text())
    };
    let (bell, level) = match s.store().level(&id) {
        Level::All => (Icon::BellRing, "All new posts"),
        Level::Mentions => (Icon::Bell, "Just mentions"),
        Level::Muted => (Icon::BellOff, "Muted"),
    };
    let down = || Icon::Down.el(14.0, theme::text());
    let word = |label: &str| text(label).font(theme::LABEL_BOLD).color(theme::text());
    let actions = row()
        .w_full()
        .px(28.0)
        .pt(6.0)
        .pb(6.0)
        .gap(8.0)
        .children((!direct).then(|| {
            small("details-star", "Move to a section")
                .child(star)
                .child(down())
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    let rows = crate::sections::targets(s, &star_id);
                    menus::show(s, rows, [0.0; 2], tx);
                    menus::beside(s, "details-star", Side::Bottom, Align::Start);
                })
        }))
        .child(
            small("details-bell", "Edit notifications")
                .child(bell.el(16.0, theme::text()))
                .child(word(level))
                .child(down())
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    header::notify_menu(s, &bell_id, tx);
                    menus::beside(s, "details-bell", Side::Bottom, Align::Start);
                }),
        )
        .child(
            small("details-huddle", "Huddle")
                .child(Icon::Headphones.el(16.0, theme::text()))
                .child(word("Huddle"))
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    header::huddle_menu(s, &call_id, tx);
                    menus::beside(s, "details-huddle", Side::Bottom, Align::Start);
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
    if !direct {
        tabs.push(tab("tab-tabs", "Tabs", Tab::Tabs));
        tabs.push(tab("tab-integrations", "Integrations", Tab::Integrations));
        tabs.push(tab("tab-settings", "Settings", Tab::Settings));
    }
    let (body, fill) = match ui.tab {
        Tab::About => (about(s, &channel), theme::raised()),
        Tab::Members => (members(s, &channel), theme::bg()),
        Tab::Tabs => (tabs_page(s, &channel), theme::raised()),
        Tab::Integrations => (integrations(s, &channel), theme::raised()),
        Tab::Settings => (settings(s, &channel), theme::raised()),
    };
    ui::dialog(
        "details-dialog",
        "Channel details",
        580.0,
        [
            title,
            actions,
            ui::tabs(tabs).px(20.0).gap(12.0),
            col()
                .w_full()
                .h(552.0)
                .min_h(0.0)
                .shrink()
                .fill(fill)
                .child(body),
        ],
    )
}

fn small(key: &'static str, label: &str) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .h(28.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .radius(4.0)
        .border(1.0, theme::edge())
        .hover_fill(theme::hover())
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
        .py(16.0)
        .child(text(label).font(theme::BODY_BOLD).color(theme::text()))
        .child(text(value).font(theme::BODY).color(theme::text()).wrap())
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
    let (shown, color) = if value.is_empty() {
        (format!("Add a {}", label.to_lowercase()), theme::muted())
    } else {
        (value.to_owned(), theme::text())
    };
    row()
        .key(format!("edit-{label}"))
        .role("button")
        .label(format!("Edit {label}"))
        .hover_group()
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .px(20.0)
        .py(16.0)
        .gap(12.0)
        .items_start()
        .hover_fill(theme::hover())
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
                .child(text(label).font(theme::BODY_BOLD).color(theme::text()))
                .child(text(shown).font(theme::BODY).color(color).wrap()),
        )
        .child(
            text("Edit")
                .font(theme::LABEL_BOLD)
                .color(theme::link())
                .group_opacity(0.0, 1.0),
        )
}

fn about(s: &State, channel: &Channel) -> El {
    let mut facts = Vec::new();
    if !channel.is_dm() {
        facts.push(editable(s, channel, Field::Topic));
        facts.push(editable(s, channel, Field::Purpose));
        if let Some(creator) = &channel.creator {
            facts.push(fact(
                "Created by",
                &format!(
                    "{} on {}",
                    s.user_name(creator),
                    when::long_day(channel.created)
                ),
            ));
        }
        if channel.is_member {
            let (id, private) = (channel.id.clone(), channel.kind == ChannelKind::Private);
            facts.push(
                danger("leave", "Leave channel").on_press(move |s: &mut State| {
                    if private {
                        confirm_leave(s, &id);
                    } else {
                        s.overlay = None;
                        s.send(Cmd::Leave(id.clone()));
                    }
                }),
            );
        }
    }
    let copy = channel.id.to_string();
    ui::scroller("about")
        .h_full()
        .px(28.0)
        .pt(16.0)
        .pb(20.0)
        .gap(16.0)
        .children((!facts.is_empty()).then(|| card(facts)))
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

/// A red line that ends something.
fn danger(key: &'static str, label: &str) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .px(20.0)
        .py(16.0)
        .hover_fill(theme::hover())
        .child(text(label).font(theme::BODY_BOLD).color(theme::danger()))
}

fn confirm_leave(s: &mut State, id: &Id) {
    let id = id.clone();
    overlay::confirm(
        s,
        Confirm {
            title: format!("Leave {}?", ui::place_name(s, &id)),
            text: "The channel is private, so you can come back only when a member adds you."
                .into(),
            ok: "Leave channel".into(),
            danger: true,
            run: Rc::new(move |s, _| {
                s.overlay = None;
                s.send(Cmd::Leave(id.clone()));
            }),
        },
    );
}

fn confirm_act(
    s: &mut State,
    title: String,
    text: &str,
    ok: &str,
    (what, method): (&'static str, &'static str),
    channel: &Id,
) {
    let channel = channel.clone();
    overlay::confirm(
        s,
        Confirm {
            title,
            text: text.into(),
            ok: ok.into(),
            danger: true,
            run: Rc::new(move |s, _| {
                s.overlay = None;
                s.send(Cmd::Act {
                    what,
                    method,
                    params: vec![("channel", channel.to_string())],
                    refresh: Some(channel.clone()),
                });
            }),
        },
    );
}

fn members(s: &State, channel: &Channel) -> El {
    let query = s.details.find.text.trim().to_lowercase();
    let who = s.details.who;
    let (list, known) = {
        let store = s.store();
        let known = store
            .members(&channel.id)
            .filter(|members| !members.is_empty())
            .unwrap_or(&channel.people);
        let mut list: Vec<(bool, String, Id)> = known
            .iter()
            .filter_map(|id| {
                let Some(user) = store.user(id) else {
                    // Its name comes later. It goes to the end until then.
                    let any = query.is_empty() && who == Who::Everyone;
                    return any.then(|| (true, "\u{10ffff}".to_owned(), id.clone()));
                };
                let names = [user.name(), &user.real_name, &user.handle, &user.email];
                let fits = names
                    .iter()
                    .any(|name| name.to_lowercase().contains(&query));
                (fits && who.holds(user))
                    .then(|| (*id != store.me, user.name().to_lowercase(), id.clone()))
            })
            .collect();
        list.sort();
        (list, !known.is_empty())
    };
    let find = row()
        .w_full()
        .px(28.0)
        .pt(16.0)
        .pb(16.0)
        .gap(8.0)
        .child(
            ui::search_field(&s.details.find, "find-members", "Find members", |s| {
                &mut s.details.find
            })
            .grow(1.0)
            .shrink(),
        )
        .child(
            row()
                .w(200.0)
                .child(ui::select("members-who", who.label()).on_press(
                    |s: &mut State, tx: &mut Tx| {
                        let rows = Who::ALL.map(|who| {
                            Item::plain(who.label(), move |s, _| s.details.who = who)
                                .checked(s.details.who == who)
                                .into()
                        });
                        menus::show(s, rows.into(), [0.0; 2], tx);
                        menus::beside(s, "members-who", Side::Bottom, Align::End);
                    },
                )),
        );
    let id = channel.id.clone();
    let add = (channel.user.is_none() && channel.is_member && query.is_empty()).then(|| {
        line("add-people", "Add people")
            .on_press(move |s: &mut State, tx: &mut Tx| invite::open_people(s, &id, tx))
            .child(
                el().size(36.0, 36.0)
                    .radius(6.0)
                    .center()
                    .fill(theme::link_wash())
                    .child(Icon::AddPerson.el(20.0, theme::link())),
            )
            .child(
                text("Add people")
                    .font(theme::BODY_BOLD)
                    .color(theme::text()),
            )
    });
    let content = if !known {
        ui::loading("Loading members")
    } else if list.is_empty() {
        ui::notice(
            Icon::People,
            "Nobody matches",
            "Check the spelling of the name, or look at everyone.",
        )
    } else {
        let people: Rc<[Id]> = list.into_iter().map(|(_, _, id)| id).collect();
        let keys = people.clone();
        // Channels can have thousands of members.
        let list = ui::scroller("member-list").grow(1.0).pb(12.0).children(add);
        list.child(
            col()
                .key("member-rows")
                .role("list")
                .w_full()
                .growth(Default::default())
                .virtual_rows(
                    people.len(),
                    PERSON,
                    move |_: &State, at| keys[at].to_string().into(),
                    move |s: &State, at| person(s, &people[at]),
                )
                .virtual_row_heights(|_: &State, _| PERSON),
        )
    };
    col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(find)
        .child(content)
}

const PERSON: f32 = 60.0;

fn line(key: impl Into<String>, label: &str) -> El {
    row()
        .key(key.into())
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .h(PERSON)
        .px(28.0)
        .gap(12.0)
        .center_y()
        .hover_fill(theme::hover())
}

/// A line with someone's picture, names and title.
pub fn person(s: &State, id: &Id) -> El {
    let user = s.store().user(id).cloned();
    let you = if s.store().me == *id { " (you)" } else { "" };
    let name = format!("{}{you}", s.user_name(id));
    let quiet = |label: &str| {
        text(label)
            .font(theme::BODY)
            .color(theme::text())
            .shrink()
            .truncate()
    };
    let (bot, guest, real, title, emoji) = user.map_or_else(Default::default, |user| {
        (
            user.is_bot,
            user.is_guest,
            user.real_name.clone(),
            user.title.clone(),
            user.status_emoji.clone(),
        )
    });
    let open = id.clone();
    line(format!("member-{id}"), &name)
        .child(ui::avatar(
            &s.pictures,
            s.store().user(id).map(|user| &**user),
            36.0,
        ))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .child(
                            text(name)
                                .font(theme::BODY_BOLD)
                                .color(theme::text())
                                .shrink()
                                .truncate(),
                        )
                        .children(bot.then(|| ui::label_tag("APP")))
                        .children(guest.then(|| ui::label_tag("GUEST")))
                        .child(ui::presence_dot(s.store().is_active(id), 9.0).mx(2.0))
                        .child(quiet(&real))
                        .children((!emoji.is_empty()).then(|| body::emoji(s, &emoji, 16.0))),
                )
                .children((!title.is_empty()).then(|| quiet(&title))),
        )
        .on_press(move |s: &mut State, tx: &mut Tx| {
            s.overlay = None;
            s.open_profile(&open, tx);
        })
}

/// A page of cards.
fn page(key: &'static str) -> El {
    ui::scroller(key)
        .h_full()
        .px(28.0)
        .pt(16.0)
        .pb(20.0)
        .gap(16.0)
}

fn tabs_page(s: &State, channel: &Channel) -> El {
    page("details-tabs")
        .child(card(channel_tabs::list(s, channel)))
        .children((s.page == Page::Channel(channel.id.clone())).then(|| {
            row().child(
                ui::button("details-add-link", "Add a link", Look::Plain)
                    .on_press(channel_tabs::add_link),
            )
        }))
}

/// The apps that are members of the channel.
fn integrations(s: &State, channel: &Channel) -> El {
    let apps: Vec<Id> = {
        let store = s.store();
        let members = store.members(&channel.id).unwrap_or_default();
        let is_app = |id: &&Id| store.user(id).is_some_and(|user| user.is_bot);
        members.iter().filter(is_app).cloned().collect()
    };
    let rows = if apps.is_empty() {
        vec![fact("Apps", "This channel has no apps.")]
    } else {
        apps.iter().map(|id| person(s, id).px(20.0)).collect()
    };
    let link = format!("https://{}.slack.com/apps", s.store().team.domain);
    page("details-apps").child(card(rows)).child(
        row().child(
            ui::button("add-apps", "Find apps in Slack", Look::Plain)
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_url(&link, tx)),
        ),
    )
}

fn settings(s: &State, channel: &Channel) -> El {
    let private = channel.kind == ChannelKind::Private;
    let mut rows = vec![editable(s, channel, Field::Name)];
    if private {
        rows.push(fact(
            "Private channel",
            "Only people who are invited can find it and read it.",
        ));
    }
    let (hide, archive) = (channel.id.clone(), channel.id.clone());
    let mut ends = Vec::new();
    if !private {
        ends.push(danger("make-private", "Change to a private channel").on_press(
            move |s: &mut State| {
                let title = format!("Make {} private?", ui::place_name(s, &hide));
                confirm_act(
                    s,
                    title,
                    "Only the members can find and read a private channel. You cannot undo this in Taut.",
                    "Change to private",
                    ("make the channel private", "conversations.convertToPrivate"),
                    &hide,
                );
            },
        ));
    }
    ends.push(
        danger("archive", "Archive channel for everyone").on_press(move |s: &mut State| {
            let title = format!("Archive {}?", ui::place_name(s, &archive));
            confirm_act(
                s,
                title,
                "Nobody can send messages there after this. The messages stay in search.",
                "Archive channel",
                ("archive the channel", "conversations.archive"),
                &archive,
            );
        }),
    );
    page("channel-settings").child(card(rows)).child(card(ends))
}
