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
use crate::state::State;
use crate::ui::Look;
use crate::{
    channel_admin, channel_tabs, header, huddle, invite, settings as prefs, sidebar, theme, ui,
    workflows,
};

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
pub enum Field {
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
    let direct = s.store().channel(channel).is_none_or(Channel::is_dm);
    if !direct {
        channel_admin::load(s, channel);
    }
    s.overlay = Some(Overlay::Details);
    if tab == Tab::Members {
        tx.focus_when_shown("find-members", false);
    }
}

/// Opens the window of the conversation that the page shows.
pub fn open_here(s: &mut State, tab: Tab, tx: &mut Tx) {
    if let Some(channel) = s.here() {
        open(s, &channel, tab, tx);
    }
}

/// Opens the field for a text of the channel that the window shows.
pub fn edit(s: &mut State, field: Field, tx: &mut Tx) {
    let now = {
        let store = s.store();
        let channel = store.channel(&s.details.channel);
        channel.map(|channel| field.of(channel).to_owned())
    };
    s.details.edit = TextEdit::default();
    s.details.edit.insert(&now.unwrap_or_default());
    s.details.editing = Some(field);
    tx.focus_when_shown("details-field", false);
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
            ui::plain_button("close-dialog", "Close")
                .size(36.0, 36.0)
                .hover_fill(theme::hover())
                .child(Icon::Close.el(24.0, theme::text()))
                .on_press(overlay::close),
        );
    let (star_id, bell_id, call_id) = (id.clone(), id.clone(), id.clone());
    let starred = s.store().is_starred(&id);
    let emoji = s.store().section_emoji(&id).map(str::to_owned);
    let star = if let Some(emoji) = emoji {
        body::emoji(s, &emoji, 16.0)
    } else if starred {
        Icon::Starred.el(16.0, theme::star())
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
                    overlay::close(s, tx);
                    huddle::enter(s, &call_id, tx);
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
        .py(17.0)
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

    let (shown, color) = if value.is_empty() {
        (format!("Add a {}", label.to_lowercase()), theme::muted())
    } else {
        (value.to_owned(), theme::text())
    };
    row()
        .key(format!("edit-{label}"))
        .role("button")
        .label(format!("Edit {label}"))
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .px(20.0)
        .py(17.0)
        .gap(12.0)
        .items_start()
        .hover_fill(theme::hover())
        .on_press(move |s: &mut State, tx: &mut Tx| {
            edit(s, field, tx);
        })
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(text(label).font(theme::BODY_BOLD).color(theme::text()))
                .child(
                    row()
                        .w_full()
                        .children(
                            (field == Field::Name)
                                .then(|| sidebar::channel_mark(s, channel, theme::text())),
                        )
                        .child(text(shown).font(theme::BODY).color(color).shrink().wrap()),
                ),
        )
        .child(text("Edit").font(theme::LABEL_BOLD).color(theme::link()))
}

fn about(s: &State, channel: &Channel) -> El {
    let mut facts = Vec::new();
    if !channel.is_dm() {
        facts.push(editable(s, channel, Field::Topic));
        facts.push(editable(s, channel, Field::Purpose));
        facts.push(channel_admin::managers(s));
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
        if channel.is_member && !channel.is_general {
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
        .children((!channel.is_dm()).then(|| card(vec![editable(s, channel, Field::Name)])))
        .children((!facts.is_empty()).then(|| card(facts)))
        .children((!channel.is_dm()).then(|| card(vec![channel_admin::email_card()])))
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
    words(key, label, theme::danger())
}

/// A line that does something.
fn act(key: &'static str, label: &str) -> El {
    words(key, label, theme::text())
}

fn words(key: &'static str, label: &str, color: rune::Color) -> El {
    row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .px(20.0)
        .py(17.0)
        .hover_fill(theme::hover())
        .child(text(label).font(theme::BODY_BOLD).color(color))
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

/// Asks first, and archives the channel.
pub fn archive(s: &mut State, channel: &Id) {
    let title = format!("Archive {}?", ui::place_name(s, channel));
    confirm_act(
        s,
        title,
        "Nobody can send messages there after this. The messages stay in search.",
        "Archive channel",
        ("archive the channel", "conversations.archive"),
        channel,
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
                    move |s: &State, at| {
                        let id = &people[at];
                        person(s, id)
                            .hover_group()
                            .children(channel_admin::member_button(s, &s.details.channel, id))
                    },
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
    let mut lines = vec![
        text("Reorder, add, remove, and hide the tabs that everyone sees in this channel.")
            .font(theme::BODY)
            .color(theme::text())
            .wrap()
            .mb(6.0),
    ];
    lines.extend(channel_tabs::list(s, channel));
    if s.shows_channel(&channel.id) {
        let add = ui::icon_text_button("details-add-tab", Icon::Plus, "New Tab").on_press(
            |s: &mut State, tx: &mut Tx| {
                channel_tabs::add_menu(s, tx);
                menus::beside(s, "details-add-tab", Side::Bottom, Align::Start);
            },
        );
        lines.push(row().mt(8.0).child(add));
    }
    page("details-tabs")
        .child(card(vec![channel_admin::tabs(channel)]))
        .child(card(vec![channel_admin::section(
            "all-tabs",
            "Manage tabs",
            None,
            lines,
        )]))
}

/// A card with words on its left and a drawing on its right.
fn poster(title: &str, words: &str, buttons: Vec<El>, art: El) -> El {
    row()
        .w_full()
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_h(142.0)
                .px(20.0)
                .py(16.0)
                .gap(4.0)
                .child(text(title).font(theme::BODY_BOLD).color(theme::text()))
                .child(text(words).font(theme::BODY).color(theme::text()).wrap())
                .child(row().pt(8.0).gap(12.0).children(buttons)),
        )
        .child(art)
}

/// Tiles with icons on a coloured field.
fn art(fill: u32, tiles: [Icon; 4], first: u32) -> El {
    let ink = theme::hex(0x1d1c1d);
    let mut tiles = tiles.into_iter().enumerate().map(|(at, icon)| {
        let (back, ink) = if at == 0 {
            (theme::hex(first), theme::hex(0xffffff))
        } else {
            (theme::hex(0xffffff), ink)
        };
        el().size(42.0, 42.0)
            .radius(5.0)
            .center()
            .fill(back)
            .shadow(3.0, 0.0, theme::alpha(theme::hex(0), 0.2))
            .child(icon.el(24.0, ink))
    });
    let mut pair = || row().gap(24.0).children(tiles.by_ref().take(2));
    let (above, below) = (pair(), pair());
    col()
        .w(148.0)
        .h_full()
        .center()
        .gap(24.0)
        .fill(theme::hex(fill))
        .child(above)
        .child(below)
}

/// The workflows and the apps of the channel.
fn integrations(s: &State, channel: &Channel) -> El {
    let apps: Vec<Id> = {
        let store = s.store();
        let members = store.members(&channel.id).unwrap_or_default();
        let is_app = |id: &&Id| store.user(id).is_some_and(|user| user.is_bot);
        members.iter().filter(is_app).cloned().collect()
    };
    let link = format!("https://{}.slack.com/apps", s.store().team.domain);
    let small = |key: &'static str, label: &str| ui::small_button(key, label, Look::Plain);
    page("details-apps")
        .child(poster(
            "Supercharge your channel",
            "There\u{2019}s a few automations that will make your life easier. Set them up in a flash.",
            vec![
                small("add-automation", "Add Automation").on_press(workflows::add),
                small("automation-help", "Learn More").on_press(
                    |s: &mut State, tx: &mut Tx| {
                        s.open_url("https://slack.com/help/articles/360035692513", tx);
                    },
                ),
            ],
            art(
                0xffd57e,
                [Icon::Bolt, Icon::Text, Icon::CheckCircle, Icon::Hash],
                0x1264a3,
            ),
        ))
        .child(poster(
            "Apps",
            "Bring the tools you need into this channel to pull reports, start calls, file tickets and more.",
            vec![
                small("add-apps", "Add an App")
                    .on_press(move |s: &mut State, tx: &mut Tx| s.open_url(&link, tx)),
            ],
            art(
                0x2d8ab8,
                [Icon::Plus, Icon::Apps, Icon::Plug, Icon::Puzzle],
                0x4a154b,
            ),
        ))
        .children((!apps.is_empty()).then(|| {
            card(apps.iter().map(|id| person(s, id).px(20.0)).collect())
        }))
}

/// Everybody of a channel, for the clipboard. `None` where Slack does not copy so many.
fn copies(s: &State, channel: &Channel) -> Option<(String, String)> {
    const MOST: usize = 1000;
    let store = s.store();
    let members = store.members(&channel.id)?;
    let people = members.iter().filter_map(|id| store.user(id));
    let people: Vec<_> = people.filter(|user| !user.is_bot).collect();
    if channel.members.unwrap_or(0) as usize > MOST || people.is_empty() {
        return None;
    }
    let join = |parts: Vec<&str>| parts.join(", ");
    let emails = people.iter().map(|user| user.email.as_str());
    Some((
        join(people.iter().map(|user| user.name()).collect()),
        join(emails.filter(|email| !email.is_empty()).collect()),
    ))
}

fn settings(s: &State, channel: &Channel) -> El {
    let private = channel.kind == ChannelKind::Private;
    let mut name = vec![editable(s, channel, Field::Name)];
    if private {
        name.push(fact(
            "Private channel",
            "Only people who are invited can find it and read it.",
        ));
    }
    let (call, link) = (channel.id.clone(), channel.id.clone());
    let start = if s.store().huddle(&channel.id).is_some() {
        "Join Huddle"
    } else {
        "Start Huddle"
    };
    let huddles = channel_admin::section(
        "huddles",
        "Huddles",
        None,
        vec![
            text("Members can start and join huddles in this channel.")
                .font(theme::BODY)
                .color(theme::text())
                .wrap(),
            row()
                .pt(16.0)
                .gap(12.0)
                .child(
                    ui::icon_text_button("settings-huddle", Icon::Headphones, start).on_press(
                        move |s: &mut State, tx: &mut Tx| {
                            overlay::close(s, tx);
                            huddle::enter(s, &call, tx);
                        },
                    ),
                )
                .child(
                    ui::icon_text_button("settings-huddle-link", Icon::Link, "Copy Huddle Link")
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            let link = huddle::link(s, &link);
                            menus::copy(s, link, "the link", tx);
                        }),
                ),
        ],
    );
    let quiet = s.store().pref(QUIET).clone();
    let on = quiet[&*channel.id] != true;
    let id = channel.id.clone();
    let suggest = channel_admin::section(
        "suggestions",
        "Channel member suggestions",
        None,
        vec![
            prefs::option(
                "suggest-members",
                "Get suggestions to add people who aren\u{2019}t in the channel when you @mention them.",
                "",
                on,
                false,
            )
            .on_press(move |s: &mut State| {
                let mut all = quiet.as_object().cloned().unwrap_or_default();
                if on {
                    all.insert(id.to_string(), true.into());
                } else {
                    all.remove(&*id);
                }
                let cmd = s.store_mut().set_pref(QUIET, all);
                s.send(cmd);
            }),
        ],
    );
    let mut page = page("channel-settings")
        .child(card(name))
        .child(card(vec![channel_admin::posting(s), huddles]))
        .child(card(vec![suggest]));
    if let Some((names, emails)) = copies(s, channel) {
        let mut rows = vec![act("copy-names", "Copy member names").on_press(
            move |s: &mut State, tx: &mut Tx| {
                menus::copy(s, names.clone(), "the names", tx);
            },
        )];
        rows.push(if emails.is_empty() {
            fact(
                "Copy member email addresses",
                "You don\u{2019}t have permission to see everyone\u{2019}s email addresses, so this is disabled.",
            )
            .opacity(0.6)
        } else {
            act("copy-emails", "Copy member email addresses").on_press(
                move |s: &mut State, tx: &mut Tx| {
                    menus::copy(s, emails.clone(), "the email addresses", tx);
                },
            )
        });
        page = page.child(card(rows));
    }
    if channel.is_general {
        return page;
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
                    "Only the members can find and read a private channel. You cannot undo this in Ruck.",
                    "Change to private",
                    ("make the channel private", "conversations.convertToPrivate"),
                    &hide,
                );
            },
        ));
    }
    ends.push(
        danger("archive", "Archive channel for everyone")
            .on_press(move |s: &mut State| self::archive(s, &archive)),
    );
    page.child(card(ends))
}

/// The channels where the user wants no suggestions to add people.
const QUIET: &str = "non_member_mention_invite_opt_out";
