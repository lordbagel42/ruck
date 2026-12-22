//! The bar over a conversation.

use rune::{Cursor, Cx, El, Tx, el, row, text};
use taut_plugins::Hook;
use taut_slack::Id;
use taut_slack::model::Channel;

use crate::details;
use crate::icons::Icon;
use crate::messages::body;
use crate::state::State;
use crate::{keys, search, sidebar, switcher, theme, ui};

pub fn view(s: &State, id: &Id, cx: &mut Cx<State>) -> El {
    let bar = row()
        .key("header")
        .w_full()
        .h(49.0)
        .pl(18.0)
        .pr(16.0)
        .gap(4.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border());
    let Some(channel) = s.store().channel(id).cloned() else {
        return bar;
    };
    let direct = channel.is_dm();
    let roomy = cx.window_width() > 900.0 || s.pane.is_none();
    let extra = if s.plugins.draws(Hook::ChannelHeader) {
        s.plugins.channel_header::<State>(&channel)
    } else {
        Vec::new()
    };
    bar.children((!direct && channel.is_member).then(|| star(s, id)))
        .child(title(s, &channel))
        .children(s.store().is_muted(id).then(|| {
            el().help("Muted")
                .child(Icon::BellOff.el(16.0, theme::muted()))
                .mr(4.0)
        }))
        .child(about(s, &channel).grow(1.0).shrink())
        .child(row().gap(8.0).center_y().children(extra))
        .children(roomy.then(|| members(s, &channel)).flatten())
        .child(
            ui::icon_button("search-here", "Search in this conversation", Icon::Search)
                .help_keys([keys::name("F")])
                .on_press({
                    let id = id.clone();
                    move |s: &mut State, tx: &mut Tx| {
                        let query = search::scope(s, &id);
                        switcher::open_search(s, &query, tx);
                    }
                }),
        )
        .child(ui::icon_button("details", "Details", Icon::More).on_press({
            let id = id.clone();
            move |s: &mut State, tx: &mut Tx| details::open(s, &id, details::Tab::About, tx)
        }))
}

fn star(s: &State, id: &Id) -> El {
    let on = s.store().is_starred(id);
    let id = id.clone();
    let (label, icon, color) = if on {
        ("Remove from Starred", Icon::Starred, theme::yellow())
    } else {
        ("Move to Starred", Icon::Star, theme::muted())
    };
    ui::icon_button("star", label, icon)
        .child(icon.el(18.0, color).pin(Some(5.0), Some(5.0), None, None))
        .on_press(move |s: &mut State| {
            let cmd = s.store_mut().set_starred(&id, !on);
            s.send(cmd);
        })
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
        .h(32.0)
        .px(6.0)
        .gap(6.0)
        .center_y()
        .radius(6.0)
        .hover_fill(theme::hover())
        .on_press(move |s: &mut State, tx: &mut Tx| match &user {
            Some(user) => s.open_profile(user, tx),
            None => details::open(s, &id, details::Tab::About, tx),
        })
        .child(match &channel.user {
            Some(user) => ui::avatar_with_presence(s, user, 24.0),
            None => sidebar::channel_mark(s, channel, theme::text()),
        })
        .child(
            text(name)
                .role("heading")
                .font(theme::TITLE)
                .color(theme::text())
                .shrink()
                .truncate(),
        )
        .children((channel.user.is_none()).then(|| Icon::Down.el(14.0, theme::muted())))
}

/// The topic, or the status of the person in a direct message.
fn about(s: &State, channel: &Channel) -> El {
    let line = row().gap(6.0).center_y().px(4.0);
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
    let store = s.store();
    let known = store
        .members(&channel.id)
        .filter(|members| !members.is_empty())
        .unwrap_or(&channel.people);
    let count = channel.members.map_or(known.len(), |count| count as usize);
    if count == 0 {
        return None;
    }
    let faces = known.iter().take(3).enumerate().map(|(at, user)| {
        el().px(2.0)
            .py(2.0)
            .radius(6.0)
            .fill(theme::bg())
            .ml(if at == 0 { 0.0 } else { -8.0 })
            .child(ui::avatar(
                &s.pictures,
                store.user(user).map(|user| &**user),
                20.0,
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
            .h(30.0)
            .px(4.0)
            .gap(4.0)
            .center_y()
            .radius(8.0)
            .border(1.0, theme::border())
            .hover_fill(theme::hover())
            .on_press(move |s: &mut State, tx: &mut Tx| {
                details::open(s, &id, details::Tab::Members, tx);
            })
            .child(row().center_y().children(faces))
            .child(
                text(count.to_string())
                    .font(theme::LABEL_BOLD)
                    .color(theme::text())
                    .pr(4.0),
            ),
    )
}
