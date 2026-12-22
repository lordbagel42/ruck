//! The bar over a conversation.

use rune::{Align, Cursor, Cx, El, Side, Tx, col, el, row, text};
use taut_plugins::Hook;
use taut_slack::Id;
use taut_slack::model::Channel;
use taut_slack::store::Level;

use crate::details;
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::messages::body;
use crate::state::State;
use crate::{keys, search, sidebar, switcher, theme, ui};

pub fn view(s: &State, id: &Id, cx: &mut Cx<State>) -> El {
    let head = col()
        .key("header")
        .w_full()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border());
    let bar = row().w_full().h(50.0).pl(17.0).pr(10.0).center_y();
    let Some(channel) = s.store().channel(id).cloned() else {
        return head.child(bar);
    };
    let direct = channel.is_dm();
    let roomy = cx.window_width() > 900.0 || s.pane.is_none();
    let extra = if s.plugins.draws(Hook::ChannelHeader) {
        s.plugins.channel_header::<State>(&channel)
    } else {
        Vec::new()
    };
    let (bell, call) = (id.clone(), id.clone());
    let muted = s.store().is_muted(id);
    let bar =
        bar.children((!direct && channel.is_member).then(|| star(s, id)))
            .child(title(s, &channel))
            .child(about(s, &channel).grow(1.0).shrink())
            .child(row().gap(8.0).pr(8.0).center_y().children(extra))
            .children(roomy.then(|| members(s, &channel)).flatten())
            .child(
                ui::plain_button("huddle", "Huddle")
                    .h(28.0)
                    .px(7.0)
                    .hover_fill(theme::hover())
                    .on_press(move |s: &mut State, tx: &mut Tx| huddle_menu(s, &call, tx))
                    .child(
                        row()
                            .gap(4.0)
                            .center_y()
                            .child(Icon::Headphones.el(16.0, theme::muted()))
                            .children(roomy.then(|| {
                                text("Huddle").font(theme::LABEL_BOLD).color(theme::muted())
                            }))
                            .child(el().w(2.0))
                            .child(Icon::Down.el(14.0, theme::muted())),
                    ),
            )
            .children(channel.is_member.then(|| {
                tool(
                    "notifications",
                    "Edit notifications",
                    if muted { Icon::BellOff } else { Icon::Bell },
                )
                .on_press(move |s: &mut State, tx: &mut Tx| notify_menu(s, &bell, tx))
            }))
            .child(
                tool("search-here", "Search in this conversation", Icon::Search)
                    .help_keys([keys::name("F")])
                    .on_press({
                        let id = id.clone();
                        move |s: &mut State, tx: &mut Tx| {
                            let query = search::scope(s, &id);
                            switcher::open_search(s, &query, tx);
                        }
                    }),
            )
            .child(tool("details", "More actions", Icon::More).on_press({
                let id = id.clone();
                move |s: &mut State, tx: &mut Tx| {
                    menus::open(s, menus::Target::Channel(id.clone()), [0.0, 0.0], tx);
                    menus::beside(s, "details", Side::Bottom, Align::End);
                }
            }));
    head.child(bar)
        .child(crate::channel_tabs::view(s, &channel))
}

fn tool(key: &'static str, label: &str, icon: Icon) -> El {
    ui::plain_button(key, label)
        .size(34.0, 28.0)
        .hover_fill(theme::hover())
        .press_fill(theme::press())
        .child(icon.el(17.0, theme::muted()))
}

fn star(s: &State, id: &Id) -> El {
    let on = s.store().is_starred(id);
    let id = id.clone();
    let (label, icon, color) = if on {
        ("Remove from Starred", Icon::Starred, theme::yellow())
    } else {
        ("Move to Starred", Icon::Star, theme::muted())
    };
    let button = ui::plain_button("star", label)
        .size(28.0, 28.0)
        .mr(4.0)
        .hover_fill(theme::hover())
        .child(icon.el(18.0, color))
        .on_press(move |s: &mut State| set_star(s, &id, !on));
    if on {
        button.fill(theme::yellow_wash())
    } else {
        button
    }
}

pub fn set_star(s: &mut State, id: &Id, on: bool) {
    let cmd = s.store_mut().set_starred(id, on);
    s.send(cmd);
}

pub fn notify_menu(s: &mut State, id: &Id, tx: &mut Tx) {
    let mut rows = vec![Row::Heading("Notify you about…".into())];
    rows.extend(notify_rows(s, id));
    menus::show(s, rows, [0.0, 0.0], tx);
    menus::beside(s, "notifications", Side::Bottom, Align::End);
}

/// What a conversation tells the user about.
pub fn notify_rows(s: &State, id: &Id) -> Vec<Row> {
    let now = s.store().level(id);
    let rows = [
        (
            Level::All,
            Icon::BellRing,
            "All new posts",
            "Messages and threads you follow",
        ),
        (
            Level::Mentions,
            Icon::Bell,
            "Just mentions",
            "@you, @channel, @here",
        ),
        (
            Level::Muted,
            Icon::BellOff,
            "Mute channel",
            "Only get notified if someone @mentions you personally",
        ),
    ];
    let mut rows: Vec<Row> = rows
        .into_iter()
        .map(|(level, icon, label, detail)| {
            let id = id.clone();
            Item::new(label, icon, move |s, _| {
                let cmds = s.store_mut().set_level(&id, level);
                for cmd in cmds {
                    s.send(cmd);
                }
            })
            .detail(detail)
            .checked(now == level)
            .into()
        })
        .collect();
    rows.push(Row::Line);
    rows.push(
        Item::plain("Edit default preferences", |s, _| {
            crate::settings::open(s, "Notifications");
        })
        .into(),
    );
    rows
}

/// Huddles run in Slack's own client, which opens from their address.
pub fn huddle_menu(s: &mut State, id: &Id, tx: &mut Tx) {
    let team = s.store().team.id.clone();
    let link = format!("https://app.slack.com/huddle/{team}/{id}");
    let copied = link.clone();
    let rows = vec![
        Item::new("Start huddle in Slack", Icon::Headphones, move |s, tx| {
            s.open_url(&link, tx);
        })
        .into(),
        Item::new("Copy huddle link", Icon::Link, move |s, tx| {
            menus::copy(s, copied.clone(), "the link", tx);
        })
        .into(),
    ];
    menus::show(s, rows, [0.0, 0.0], tx);
    menus::beside(s, "huddle", Side::Bottom, Align::End);
}

fn title(s: &State, channel: &Channel) -> El {
    let name = s.channel_name(&channel.id).to_string();
    let id = channel.id.clone();
    let user = channel.user.clone();
    row()
        .key("channel-title")
        .role("button")
        .label(format!("{name}, details"))
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .shrink()
        .h(30.0)
        .px(4.0)
        .gap(2.0)
        .center_y()
        .radius(6.0)
        .hover_fill(theme::hover())
        .on_press(move |s: &mut State, tx: &mut Tx| match &user {
            Some(user) => s.open_profile(user, tx),
            None => details::open(s, &id, details::Tab::About, tx),
        })
        .child(match &channel.user {
            Some(user) => ui::avatar_with_presence(s, user, 24.0).mr(6.0),
            None => sidebar::channel_mark(s, channel, theme::text()).size(18.0, 20.0),
        })
        .child(
            text(name)
                .role("heading")
                .font(theme::TITLE)
                .color(theme::text())
                .shrink()
                .truncate(),
        )
}

/// The topic, or the status of the person in a direct message.
fn about(s: &State, channel: &Channel) -> El {
    let line = row().gap(6.0).center_y().pl(25.0).pr(16.0);
    let quiet = |label: String| {
        text(label)
            .font(theme::LABEL)
            .color(theme::muted())
            .shrink()
            .truncate()
    };
    if let Some(user) = &channel.user {
        let Some(user) = s.store().user(user).cloned() else {
            return line;
        };
        let emoji =
            (!user.status_emoji.is_empty()).then(|| body::emoji(s, &user.status_emoji, 16.0));
        return line.children(emoji).child(quiet(user.status_text.clone()));
    }
    if channel.topic.is_empty() {
        return line;
    }
    let topic = body::plain(
        s,
        &taut_slack::body::mrkdwn(&taut_slack::body::escape(&channel.topic)),
    );
    let id = channel.id.clone();
    line.key("topic")
        .role("button")
        .label(format!("Topic: {topic}"))
        .help_when_truncated(topic.clone())
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State, tx: &mut Tx| details::open(s, &id, details::Tab::About, tx))
        .child(quiet(topic))
}

/// A few faces and how many people there are.
fn members(s: &State, channel: &Channel) -> Option<El> {
    if channel.user.is_some() {
        return None;
    }
    let own = s.plugins.channel_count(channel);
    let store = s.store();
    let known = store
        .members(&channel.id)
        .filter(|members| !members.is_empty())
        .unwrap_or(&channel.people);
    // The people who wrote last stand in for the members, so the header needs no request.
    let mut writers: Vec<Id> = Vec::new();
    if known.is_empty() {
        let messages = store
            .timeline(&channel.id)
            .map(|timeline| &timeline.messages);
        for message in messages.into_iter().flatten().rev() {
            if let Some(user) = message.user.as_ref().filter(|user| !writers.contains(user)) {
                writers.push(user.clone());
            }
            if writers.len() == 3 {
                break;
            }
        }
    }
    let known = if known.is_empty() { &writers } else { known };
    let count = own.or(channel.members);
    let count = count.map_or(known.len(), |count| count as usize);
    if count == 0 {
        return None;
    }
    // Grey squares hold the place until Slack names the members.
    let blank = Id::default();
    let unknown = std::iter::repeat_n(&blank, count.saturating_sub(known.len()));
    let faces = known
        .iter()
        .chain(unknown)
        .take(3)
        .enumerate()
        .map(|(at, user)| {
            el().padding(1.0)
                .radius(6.0)
                .fill(theme::bg())
                .ml(if at == 0 { 0.0 } else { -6.0 })
                .child(ui::avatar(
                    &s.pictures,
                    store.user(user).map(|user| &**user),
                    22.0,
                ))
        });
    let id = channel.id.clone();
    Some(
        row()
            .key("members")
            .role("button")
            .label(ui::count(count, "member"))
            .help("See the members of this conversation")
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .h(28.0)
            .px(4.0)
            .gap(6.0)
            .mr(8.0)
            .center_y()
            .radius(6.0)
            .hover_fill(theme::hover())
            .on_press(move |s: &mut State, tx: &mut Tx| {
                details::open(s, &id, details::Tab::Members, tx);
            })
            .child(row().center_y().children(faces))
            .child(
                text(count.to_string())
                    .font(theme::LABEL_BOLD)
                    .color(theme::muted()),
            ),
    )
}
