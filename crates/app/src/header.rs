//! The bar over a conversation.

use rune::{Align, Cursor, El, Side, Tx, col, el, row, text};
use taut_plugins::Hook;
use taut_slack::Id;
use taut_slack::model::{Channel, ChannelKind};
use taut_slack::store::Level;

use crate::details;
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::messages::body;
use crate::overlay::{self, Overlay};
use crate::state::{State, Tab};
use crate::{activity, keys, search, settings, sidebar, switcher, theme, ui};

/// The buttons that have room in the header. The menu has the others.
#[derive(Clone, Copy)]
pub struct Tools {
    pub huddle: bool,
    pub notify: bool,
    pub search: bool,
    /// Also the topic.
    pub all: bool,
}

/// The limits are those of Slack's client.
pub fn tools(s: &State) -> Tools {
    let split = s.is_split();
    let width = s.card_width[usize::from(split)].get();
    // The split card needs room to close it.
    let width = if split {
        width - 32.0
    } else if ui::is_low(s) {
        width + s.card_width[2].get()
    } else {
        width
    };
    Tools {
        huddle: width > 340.0,
        notify: width > 450.0,
        search: width > 520.0,
        all: width > 560.0,
    }
}

pub fn view(s: &State, id: &Id) -> El {
    let head = col()
        .key("header")
        .w_full()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border());
    let bar = row().w_full().h(50.0).pt(1.0).pl(18.0).pr(13.0).center_y();
    let Some(channel) = s.store().channel(id).cloned() else {
        return head.child(bar);
    };
    // It stands beside the list that opened it.
    let beside = crate::view::is_wide(s) && !s.is_split();
    let direct = channel.is_dm();
    let tools = tools(s);
    let with_app = s.store().is_with_app(&channel);
    let slackbot = channel.user.as_deref() == Some("USLACKBOT");
    let extra = if s.plugins.draws(Hook::ChannelHeader) {
        s.plugins.channel_header::<State>(&channel)
    } else {
        Vec::new()
    };
    let bell = id.clone();
    let muted = s.store().is_muted(id);
    let bar = bar
        .gap(6.0)
        .children(ui::back(s))
        .children((!slackbot && (direct || channel.is_member)).then(|| star(s, id)))
        .child(title(s, &channel))
        .child(if tools.all {
            about(s, &channel).grow(1.0).shrink()
        } else {
            rune::spacer()
        })
        .child(row().gap(8.0).center_y().children(extra))
        .children(members(s, &channel, tools))
        .children((tools.huddle && !with_app).then(|| crate::huddle::header_button(s, id)))
        .children((channel.is_member && tools.notify && !slackbot).then(|| {
            tool(
                "notifications",
                "Edit notifications",
                if muted { Icon::BellOff } else { Icon::Bell },
            )
            .on_press(move |s: &mut State, tx: &mut Tx| notify_menu(s, &bell, tx))
        }))
        .children((tools.search && (slackbot || !with_app)).then(|| {
            let id = id.clone();
            tool("search-here", "Search in this conversation", Icon::Search)
                .help_keys([keys::name("F")])
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    let query = search::scope(s, &id);
                    switcher::open_search(s, &query, tx);
                })
        }))
        .child(tool("details", "More actions", Icon::More).on_press({
            let id = id.clone();
            move |s: &mut State, tx: &mut Tx| {
                menus::header(s, &id, "details", tx);
            }
        }))
        .children(
            (beside || s.tab == Tab::Dms && !s.is_split() && !s.prefs.simple).then(|| {
                tool("close-beside", "Close", Icon::Close)
                    .on_press(|s: &mut State, tx: &mut Tx| activity::home(s, tx))
            }),
        )
        .children(s.is_split().then(|| {
            tool("close-split", "Close split view", Icon::Close)
                .on_press(|s: &mut State, tx: &mut Tx| s.close_split(tx))
        }));
    if beside {
        return head.child(bar);
    }
    head.child(bar)
        .child(crate::channel_tabs::view(s, &channel))
}

fn tool(key: &'static str, label: &str, icon: Icon) -> El {
    ui::plain_button(key, label)
        .size(28.0, 28.0)
        .radius(8.0)
        .hover_fill(theme::hover())
        .press_fill(theme::press())
        .child(icon.el(16.0, theme::muted()))
}

/// The section that holds the conversation. A press moves it to another one.
fn star(s: &State, id: &Id) -> El {
    let store = s.store();
    let starred = store.is_starred(id);
    let mark = match store.section_emoji(id).map(str::to_owned) {
        Some(emoji) => body::emoji(s, &emoji, 16.0),
        None if starred => Icon::Starred.el(20.0, theme::star()),
        None if store.section_id(id).is_some() => Icon::Section.el(20.0, theme::body()),
        None => Icon::Star.el(20.0, theme::body()),
    };
    let button = ui::plain_button("star", "Move channel")
        .size(28.0, 28.0)
        .mt(1.0)
        .radius(8.0);
    let button = if starred {
        button.fill(theme::yellow_wash())
    } else if store.section_emoji(id).is_some() {
        button.fill(theme::hover()).hover_fill(theme::press())
    } else {
        button.hover_fill(theme::raised())
    };
    let id = id.clone();
    button
        .child(mark)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let mut rows = vec![Row::Heading("Move to…".into())];
            rows.extend(crate::sections::targets(s, &id));
            menus::show(s, rows, [0.0; 2], tx);
            menus::beside(s, "star", Side::Bottom, Align::Start);
        })
}

pub fn set_star(s: &mut State, id: &Id, on: bool) {
    let cmd = s.store_mut().set_starred(id, on);
    s.send(cmd);
}

pub fn notify_menu(s: &mut State, id: &Id, tx: &mut Tx) {
    let mut rows = vec![Row::Heading("Notify you about…".into())];
    rows.extend(notify_rows(s, id));
    menus::show(s, rows, [0.0, 0.0], tx);
    menus::beside(s, "notifications", Side::Bottom, Align::Center);
    menus::gap(s, -2.0);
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
    let id = id.clone();
    rows.push(Row::Line);
    rows.push(
        Item::new("Advanced options", Icon::Sliders, move |s, _| {
            overlay::push(s, Overlay::Notifications(id.clone(), false));
        })
        .into(),
    );
    rows.push(Row::Line);
    rows.push(
        Item::plain("Edit default preferences", |s, _| {
            crate::settings::open(s, "Notifications");
        })
        .into(),
    );
    rows
}

/// The notification settings of one conversation that its bell menu leaves out.
pub fn notify_view(s: &State, id: &Id, phone_open: bool) -> El {
    let store = s.store();
    let level = store.level(id);
    let on = |name: &str| *store.channel_pref(id, name) == true;
    let own = store.channel_pref(id, "desktop_push_enabled").as_bool();
    let desktop = own.unwrap_or_else(|| store.pref_on("global_desktop_push_enabled", true));
    let phone = store.push_level(id, "mobile");
    let (icon, now) = match level {
        Level::All => (Icon::BellRing, "Notifications set to all new posts"),
        Level::Mentions => (Icon::Bell, "Notifications set to just mentions"),
        Level::Muted => (Icon::BellOff, "Notifications are muted"),
    };
    let quiet = |label: &str| text(label).font(theme::BODY).color(theme::muted()).wrap();
    let change = |name: &'static str, value: serde_json::Value| {
        let id = id.clone();
        move |s: &mut State, _: &mut Tx| {
            let cmd = s.store_mut().set_channel_pref(&id, name, value.clone());
            s.send(cmd);
        }
    };
    let line = |key: &'static str, label: &str, note: Option<&str>, on: bool| {
        row()
            .key(key)
            .role("switch")
            .label(label)
            .checked(on)
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .w_full()
            .gap(16.0)
            .center_y()
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .child(text(label).font(theme::BODY_BOLD).color(theme::text()))
                    .children(note.map(quiet)),
            )
            .child(ui::wide_track(on))
    };
    let phone_next = match (phone, level) {
        ("nothing", Level::All) => "everything",
        ("nothing", _) => "mentions_dms",
        _ => "nothing",
    };
    let toggle = id.clone();
    let more = (level != Level::Muted && phone != "nothing").then(|| {
        let word = if phone_open { "Hide" } else { "Show" };
        let label = format!("{word} advanced mobile overrides");
        row()
            .key("notify-phone")
            .role("button")
            .label(&label)
            .expanded(phone_open)
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .gap(6.0)
            .center_y()
            .child(text(label).font(theme::BODY).color(theme::link()))
            .child(if phone_open { Icon::Up } else { Icon::Down }.el(16.0, theme::link()))
            .on_press(move |s: &mut State| {
                s.overlay = Some(Overlay::Notifications(toggle.clone(), !phone_open));
            })
    });
    let choice = |value: &'static str, label: &str, note: &str| {
        settings::option(value, label, note, phone == value, true)
            .on_press(change("mobile", value.into()))
    };
    let phone_part = col()
        .w_full()
        .gap(4.0)
        .child(
            line(
                "notify-mobile",
                "Mobile notifications",
                None,
                phone != "nothing",
            )
            .on_press(change("mobile", phone_next.into())),
        )
        .children(more)
        .children(
            (phone_open && phone != "nothing" && level != Level::Muted).then(|| {
                col()
                    .w_full()
                    .pt(12.0)
                    .gap(8.0)
                    .child(
                        text("Get different push notifications on mobile")
                            .font(theme::BODY_BOLD)
                            .color(theme::text()),
                    )
                    .child(choice(
                        "everything",
                        "All new posts",
                        "Messages and threads you follow",
                    ))
                    .child(choice(
                        "mentions_dms",
                        "Just mentions",
                        "@you, @channel, @here",
                    ))
            }),
        );
    let silent = (level == Level::All && !desktop && phone == "nothing").then(|| {
        row()
            .w_full()
            .px(16.0)
            .py(12.0)
            .gap(10.0)
            .radius(8.0)
            .border(1.0, theme::yellow())
            .child(Icon::Warning.el(20.0, theme::yellow()))
            .child(
                text(
                    "If you want to be notified about all new posts, you\u{2019}ll need to turn \
                     desktop or mobile notifications on.",
                )
                .font(theme::BODY)
                .color(theme::text())
                .shrink()
                .wrap(),
            )
    });
    let mut body = Vec::from_iter(silent);
    body.push(
        line(
            "notify-desktop",
            "Desktop notifications",
            Some("You\u{2019}ll see a banner when new messages come in."),
            desktop,
        )
        .on_press(change("desktop_push_enabled", (!desktop).into())),
    );
    body.push(phone_part);
    if level != Level::Muted {
        let threads = on("follow_all_threads");
        let quiet_all = on("suppress_at_channel");
        body.push(ui::separator());
        body.push(
            line(
                "notify-threads",
                "Follow every thread",
                Some("Get notified about every new thread and its replies."),
                threads,
            )
            .on_press(change("follow_all_threads", (!threads).into())),
        );
        if level == Level::Mentions {
            body.push(
                line(
                    "notify-broadcast",
                    "Get broadcast messages",
                    Some("Be notified anytime someone uses @channel or @here."),
                    !quiet_all,
                )
                .on_press(change("suppress_at_channel", (!quiet_all).into())),
            );
        }
    }
    let head = row()
        .w_full()
        .pl(28.0)
        .pr(20.0)
        .pt(20.0)
        .pb(16.0)
        .gap(18.0)
        .center_y()
        .child(
            el().size(40.0, 40.0)
                .center()
                .child(icon.el(24.0, theme::text())),
        )
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(
                    text("Advanced options")
                        .role("heading")
                        .font(theme::TITLE)
                        .color(theme::text()),
                )
                .child(text(now).font(theme::LABEL).color(theme::text())),
        )
        .child(
            ui::plain_button("close-dialog", "Close")
                .size(36.0, 36.0)
                .hover_fill(theme::hover())
                .child(Icon::Close.el(24.0, theme::text()))
                .on_press(overlay::close),
        );
    ui::dialog(
        "notify-dialog",
        "Advanced options",
        600.0,
        [
            head,
            ui::scroller("notify-options")
                .px(28.0)
                .pt(12.0)
                .pb(28.0)
                .gap(20.0)
                .children(body),
        ],
    )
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
        .h(26.5)
        .ml(-2.0)
        .px(4.0)
        .gap(2.0)
        .center_y()
        .radius(4.0)
        .hover_fill(theme::hover())
        .on_press(move |s: &mut State, tx: &mut Tx| match &user {
            Some(user) => s.open_profile(user, tx),
            None => details::open(s, &id, details::Tab::About, tx),
        })
        .child(match &channel.user {
            Some(user) => ui::avatar_with_presence(s, user, 24.0).mr(6.0),
            None if channel.kind == ChannelKind::Private => {
                Icon::LockFilled.el(18.0, theme::body())
            }
            None if channel.kind == ChannelKind::Public => Icon::HashBold.el(18.0, theme::body()),
            None => sidebar::channel_mark(s, channel, theme::body()).size(18.0, 20.0),
        })
        .child(
            text(name)
                .role("heading")
                .font(theme::TITLE)
                .color(theme::body())
                .shrink()
                .truncate(),
        )
}

/// The topic, or the status of the person in a direct message.
fn about(s: &State, channel: &Channel) -> El {
    let line = row().gap(6.0).center_y().pt(4.0).pl(18.0).pr(10.0);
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
    let content = taut_slack::body::mrkdwn(&channel.topic);
    let topic = body::plain(s, &content);
    let shown = body::preview(
        s,
        "",
        &content,
        body::Paint {
            style: theme::LABEL,
            color: theme::muted(),
            jumbo: false,
            ..body::Paint::default()
        },
    )
    .truncate();
    let id = channel.id.clone();
    line.key("topic")
        .role("button")
        .label(format!("Topic: {topic}"))
        .help_when_truncated(topic)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State, tx: &mut Tx| details::open(s, &id, details::Tab::About, tx))
        .child(shown)
}

/// A few faces and how many people there are.
fn members(s: &State, channel: &Channel, tools: Tools) -> Option<El> {
    if channel.user.is_some() {
        return None;
    }
    let own = s.plugins.channel_count(channel).or(channel.members);
    let count = match own {
        Some(count) => count as usize,
        None => s
            .store()
            .members(&channel.id)
            .map_or(channel.people.len(), |members| members.len()),
    };
    if count == 0 {
        return None;
    }
    let id = channel.id.clone();
    let mut faces = row().center_y();
    let shown = if tools.all && s.store().huddle(&id).is_none() {
        recent(s, channel)
    } else {
        Vec::new()
    };
    for (at, user) in shown.iter().enumerate() {
        let face = ui::avatar(&s.pictures, s.store().user(user).map(|user| &**user), 20.0);
        // A gap between two faces, where one lies on the next.
        faces = faces.child(if at == 0 {
            face
        } else {
            el().ml(-6.0)
                .padding(2.0)
                .radius(6.5)
                .fill(theme::bg())
                .child(face)
                .mr(-2.0)
        });
    }
    let alone = shown.is_empty();
    Some(
        row()
            .key("members")
            .role("button")
            .label(format!("View all {}", ui::count(count, "member")))
            .help("View all members of this channel")
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .h(28.0)
            .pl(4.0)
            .pr(if alone { 4.0 } else { 8.0 })
            .gap(if alone { 4.0 } else { 8.0 })
            .center_y()
            .radius(8.0)
            .hover_fill(theme::surface())
            .on_press(move |s: &mut State, tx: &mut Tx| {
                details::open(s, &id, details::Tab::Members, tx);
            })
            .child(if alone {
                Icon::Person.el(16.0, theme::muted())
            } else {
                faces
            })
            .child(
                text(count.to_string())
                    .font(theme::LABEL_BOLD)
                    .color(theme::muted()),
            ),
    )
}

/// Three people of a channel: those who wrote last, and others where these are too few.
fn recent(s: &State, channel: &Channel) -> Vec<Id> {
    /// Messages to look at, because only apps write in some channels.
    const FAR: usize = 200;
    let store = s.store();
    let is_person = |id: &Id| {
        let user = store.user(id);
        user.is_some_and(|user| !user.is_bot && !user.deleted) && *id != store.me
    };
    let written = store
        .timeline(&channel.id)
        .map_or(&[][..], |timeline| &timeline.messages[..]);
    let written = written.iter().rev().take(FAR);
    let written = written.filter_map(|message| message.user.as_ref());
    let others = store.members(&channel.id).unwrap_or(&channel.people);
    let mut out: Vec<Id> = Vec::new();
    for id in written.chain(others.iter().take(FAR)) {
        if is_person(id) && !out.contains(id) {
            out.push(id.clone());
            if out.len() == 3 {
                break;
            }
        }
    }
    out
}

/// What stands before the name of a conversation where it is small.
pub fn channel_icon(s: &State, id: &Id) -> Icon {
    let store = s.store();
    match store.channel(id).map(|channel| channel.kind) {
        Some(ChannelKind::Private) => Icon::Lock,
        Some(ChannelKind::Public) | None => Icon::Hash,
        Some(_) => Icon::Dms,
    }
}

#[cfg(test)]
mod tests {
    use crate::testing::Window;

    #[test]
    fn a_topic_resolves_slack_markup_and_still_opens_details() {
        let mut window = Window::new();
        window.until("the topic's user loads", |s| {
            s.store().user("UADA").is_some()
        });
        window.frame();
        window
            .rt
            .find_by_role(
                "button",
                "Topic: :blob-yay: Be kind. Ask @ada in #ship. Ship things.",
            )
            .expect("the topic shows names and link labels");
        window.click("topic");
        assert!(window.rt.find("details-dialog").is_some());
    }
}
