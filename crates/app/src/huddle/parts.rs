//! What the main window shows of huddles.

use rune::{Align, El, Side, Tx, col, el, row, spacer, text};
use taut_slack::Id;
use taut_slack::huddles::Huddle;
use taut_slack::model::Message;

use super::{accept, enter, is_in, menu_rows, ringing, show_window};
use crate::icons::Icon;
use crate::messages::body;
use crate::state::State;
use crate::{chrome, menus, theme, ui};

/// The bar under everything while the user is in a huddle.
pub fn bar(s: &State) -> Option<El> {
    let live = s.huddle.live.as_ref()?;
    let look = s.prefs.chrome();
    let facts = s.draw_at(&live.team, |s| {
        let store = s.store();
        let channel = store.channel(&live.channel);
        let direct = channel.is_some_and(|known| known.is_dm());
        let outside = channel.is_some_and(|known| known.is_huddle);
        let team = store.team.name.clone();
        (ui::place_name(s, &live.channel), direct, outside, team)
    });
    let (place, direct, outside, team) = facts?;
    let title = match live.link {
        super::Link::Connecting if outside => "Joining the huddle…".to_owned(),
        super::Link::Connecting => format!("Joining the huddle in {place}…"),
        _ if outside => "Huddle".to_owned(),
        _ if direct => format!("Huddle with {place}"),
        _ => format!("Huddle in {place}"),
    };
    let title = if live.away {
        format!("{title} · {team}")
    } else {
        title
    };
    Some(
        row()
            .key("huddle-bar")
            .role("region")
            .label("Huddle")
            .h(48.0)
            .mx(4.0)
            .mb(4.0)
            .pl(12.0)
            .pr(12.0)
            .gap(8.0)
            .center_y()
            .radius(12.0)
            .fill(look.sidebar)
            .child(Icon::Headphones.el(20.0, look.strong))
            .child(
                text(title)
                    .font(theme::BODY_BOLD)
                    .color(look.strong)
                    .grow(1.0)
                    .shrink()
                    .truncate(),
            )
            .children(live.muted.then(|| {
                ui::plain_button("bar-unmute", "Unmute microphone")
                    .size(32.0, 32.0)
                    .radius(8.0)
                    .fill(look.plate(0.25))
                    .hover_brightness(1.12)
                    .child(Icon::MicOff.el(18.0, look.on_window))
                    .on_press(|s: &mut State, _: &mut Tx| super::toggle_mute(s))
            }))
            .child(
                ui::plain_button("bar-window", "Open huddle window")
                    .size(32.0, 32.0)
                    .radius(8.0)
                    .fill(look.plate(0.25))
                    .hover_brightness(1.12)
                    .child(Icon::NewWindow.el(21.0, look.on_window))
                    .on_press(show_window),
            )
            .child(super::window::leave_button(s, live, "bar", 32.0)),
    )
}

/// The headphones over a conversation. The first part goes into its huddle, the arrow opens the
/// rest.
pub fn header_button(s: &State, channel: &Id) -> El {
    let count = s
        .store()
        .huddle(channel)
        .map_or(0, |huddle| huddle.people.len());
    let here = is_in(s, channel);
    let on = here || count > 0;
    let ink = if on {
        theme::on_color()
    } else {
        theme::muted()
    };
    let (to, from) = (channel.clone(), channel.clone());
    let words = match (here, count) {
        (true, _) => None,
        (false, 0) => Some("Huddle".to_owned()),
        (false, count) => Some(count.to_string()),
    };
    let label = match (here, count) {
        (true, _) => "Open huddle window".to_owned(),
        (_, 0) => "Start huddle".to_owned(),
        (_, count) => format!("Join huddle with {}", super::people_count(count)),
    };
    let hover = if on {
        theme::white(0.12)
    } else {
        theme::hover()
    };
    let main = ui::plain_button("huddle", &label)
        .h(28.0)
        .px(4.0)
        .radius(8.0)
        .hover_fill(hover)
        .child(
            row()
                .gap(4.0)
                .center_y()
                .child(Icon::Headphones.el(16.0, ink))
                .children(words.map(|words| text(words).font(theme::LABEL_BOLD).color(ink))),
        )
        .on_press(move |s: &mut State, tx: &mut Tx| enter(s, &to, tx));
    let more = ui::plain_button("huddle-menu", "Huddle options")
        .size(20.0, 28.0)
        .radius(8.0)
        .hover_fill(hover)
        .child(Icon::Down.el(16.0, ink))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let rows = menu_rows(s, &from);
            menus::show(s, rows, [0.0; 2], tx);
            menus::beside(s, "huddle-menu", Side::Bottom, Align::Center);
            menus::gap(s, -5.0);
            menus::width(s, 198.0);
        });
    let button = row().center_y().radius(8.0).child(main).child(more);
    if on {
        button.fill(theme::huddle())
    } else {
        button
    }
}

/// The people of a running huddle, for the row of its conversation.
pub fn sidebar_mark(s: &State, huddle: &Huddle, selected: bool) -> El {
    let look = s.prefs.chrome();
    let ink = if selected {
        look.on_selected
    } else {
        look.strong
    };
    let store = s.store();
    let others = huddle.people.iter().filter(|user| **user != store.me);
    let faces = faces(s, others.take(2));
    row()
        .key("huddle-mark")
        .role("img")
        .label(format!(
            "Huddle with {}",
            super::people_count(huddle.people.len())
        ))
        .h(20.0)
        .center_y()
        .radius(5.0)
        .clip_rounded(5.0)
        .fill(theme::alpha(ink, 0.18))
        .children(faces)
        .child(
            row()
                .px(6.0)
                .gap(3.0)
                .center_y()
                .child(Icon::Headphones.el(13.0, ink))
                .child(
                    text(huddle.people.len().to_string())
                        .font(theme::LABEL)
                        .color(ink),
                ),
        )
}

pub fn faces<'a>(s: &State, people: impl Iterator<Item = &'a Id>) -> Vec<El> {
    let store = s.store();
    let faces = people.enumerate().map(|(at, user)| {
        let user = store.user(user).map(|user| &**user);
        ui::avatar(&s.pictures, user, 20.0).ml(if at == 0 { 0.0 } else { -1.0 })
    });
    faces.collect()
}

/// The parts of a message about a huddle.
pub struct Card {
    /// In place of the author's picture.
    pub mark: El,
    pub title: El,
    pub words: Option<El>,
    /// The colour of the row while the huddle runs.
    pub tint: Option<rune::Color>,
}

pub fn card(s: &State, channel: &Id, message: &Message, size: f32) -> Option<Card> {
    let huddle = message.huddle.as_ref()?;
    let live = huddle.is_open();
    let here = is_in(s, channel);
    let me = s.store().me.clone();
    let was_here = huddle.history.contains(&me);
    let missed = !live && !was_here && huddle.invited.iter().any(|(user, _)| *user == me);
    let title = match (live, missed) {
        (true, _) => "A huddle is happening",
        (_, true) => "You missed a huddle",
        _ => "A huddle happened",
    };
    let topic = Some(&huddle.name).filter(|topic| !topic.is_empty());
    let title = topic.map_or_else(
        || title.to_owned(),
        |topic| match live {
            true => format!("{topic} is happening"),
            false => format!("{topic} happened"),
        },
    );
    let to = channel.clone();
    let mark = el()
        .size(size, size)
        .center()
        .radius(ui::corner(size))
        .fill(if live {
            theme::active()
        } else {
            theme::white(0.13)
        })
        .child(Icon::Headphones.el(size * 0.55, if live { theme::WHITE } else { theme::time() }));
    let badge = live.then(|| {
        el().h(18.0)
            .px(8.0)
            .center()
            .radius(9.0)
            .fill(theme::huddle_badge())
            .child(
                text("LIVE")
                    .font(theme::TINY_BOLD)
                    .color(theme::on_huddle_badge()),
            )
    });
    let title = row()
        .h(22.5)
        .gap(4.0)
        .center_y()
        .child(text(title).font(theme::NAME).color(theme::text()))
        .children(badge);
    let line = words(s, huddle, here, was_here, &me).map(|words| {
        text(words)
            .font(theme::BODY)
            .color(theme::muted())
            .wrap()
            .selectable(true)
            .key("huddle-words")
    });
    let tea = !live && was_here && huddle.history.len() <= 1;
    let line = line.map(|line| {
        if tea {
            row()
                .gap(4.0)
                .center_y()
                .child(line.shrink())
                .child(body::emoji(s, "tea", 20.0))
        } else {
            line
        }
    });
    let join = (live && !here).then(|| {
        let faces = faces(s, huddle.people.iter().take(3));
        ui::plain_button("huddle-join", "Join Huddle")
            .h(36.0)
            .px(12.0)
            .my(8.0)
            .gap(8.0)
            .center()
            .radius(8.0)
            .border(1.0, theme::border())
            .fill(theme::bg())
            .child(row().children(faces))
            .child(
                text("Join Huddle")
                    .font(theme::BODY_BOLD)
                    .color(theme::text()),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| enter(s, &to, tx))
    });
    let words = (line.is_some() || join.is_some())
        .then(|| col().w_full().items_start().children(line).children(join));
    Some(Card {
        mark,
        title,
        words,
        tint: live.then(theme::green_wash),
    })
}

/// `ada`, `ada and wren` or `ada, wren, and 3 others`.
fn names(s: &State, people: &[&Id], you: bool) -> String {
    let mut all: Vec<String> = you.then(|| "You".to_owned()).into_iter().collect();
    let shown = if people.len() > 2 { 2 } else { people.len() };
    all.extend(
        people[..shown]
            .iter()
            .map(|user| s.user_name(user).to_string()),
    );
    match people.len() - shown {
        0 => {}
        1 => all.push("1 other".into()),
        more => all.push(format!("{more} others")),
    }
    match all.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [one, two] => format!("{one} and {two}"),
        [first @ .., last] => format!("{}, and {last}", first.join(", ")),
    }
}

fn words(s: &State, huddle: &Huddle, here: bool, was_here: bool, me: &Id) -> Option<String> {
    let others = |people: &'_ [Id]| -> Vec<Id> {
        people.iter().filter(|user| *user != me).cloned().collect()
    };
    let now = others(&huddle.people);
    let all = others(&huddle.history);
    let is = |count: usize| if count == 1 { "is" } else { "are" };
    if huddle.is_open() {
        let list: Vec<&Id> = now.iter().collect();
        return match (here, list.len()) {
            (true, 0) => Some("Enjoy the tranquility, or invite someone.".into()),
            (false, 0) => None,
            (true, count) => Some(format!(
                "{} {} here too.",
                names(s, &list, false),
                is(count)
            )),
            (false, count) => Some(format!(
                "{} {} already there.",
                names(s, &list, false),
                is(count)
            )),
        };
    }
    let list: Vec<&Id> = all.iter().collect();
    let time = length(huddle.ended - huddle.started);
    match (was_here, list.len()) {
        (true, 0) => Some(format!(
            "You were in the huddle by yourself for {time}. A nice, meditative session"
        )),
        (false, 0) => None,
        (was_here, count) => {
            let verb = if count == 1 && !was_here {
                "was"
            } else {
                "were"
            };
            let names = names(s, &list, was_here);
            Some(format!("{names} {verb} in the huddle for {time}."))
        }
    }
}

/// `21m` or `1h 5m`, without seconds, as Slack writes it.
fn length(secs: i64) -> String {
    let minutes = secs.max(0) / 60;
    match minutes / 60 {
        0 => format!("{minutes}m"),
        hours => format!("{hours}h {}m", minutes % 60),
    }
}

/// The huddles to which others invite the user, over the sidebar.
pub fn invites(s: &State) -> Option<El> {
    let waiting = ringing(s);
    if waiting.is_empty() {
        return None;
    }
    let cards = waiting.into_iter().map(|(channel, room, from)| {
        let place = ui::place_name(s, &channel);
        let name = s.user_name(&from);
        let direct = s
            .store()
            .channel(&channel)
            .is_some_and(|known| known.is_dm());
        let words = if direct {
            format!("{name} invites you to a huddle")
        } else {
            format!("{name} invites you to a huddle in {place}")
        };
        let to = channel.clone();
        ui::surface(col())
            .key(format!("huddle-call-{channel}"))
            .role("alertdialog")
            .label(words.clone())
            .w(280.0)
            .padding(12.0)
            .gap(12.0)
            .radius(12.0)
            .child(
                row()
                    .w_full()
                    .gap(10.0)
                    .child(ui::avatar_with_presence(s, &from, 36.0))
                    .child(
                        text(words)
                            .font(theme::BODY)
                            .color(theme::text())
                            .grow(1.0)
                            .shrink()
                            .wrap(),
                    ),
            )
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .child(spacer())
                    .child(
                        ui::small_button(
                            format!("huddle-decline-{channel}"),
                            "Decline",
                            ui::Look::Plain,
                        )
                        .on_press(move |s: &mut State, _: &mut Tx| {
                            super::decline(s, &channel, &room);
                        }),
                    )
                    .child(
                        ui::small_button(format!("huddle-accept-{to}"), "Join", ui::Look::Primary)
                            .on_press(move |s: &mut State, tx: &mut Tx| accept(s, &to, tx)),
                    ),
            )
    });
    let bottom = if s.huddle.live.is_some() { 64.0 } else { 12.0 };
    Some(
        col()
            .key("huddle-calls")
            .gap(8.0)
            .pin(Some(chrome::RAIL + 4.0), None, None, Some(bottom))
            .children(cards),
    )
}
