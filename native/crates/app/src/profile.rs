//! A person's profile in the side pane, and the window that sets the user's own status.

use rune::{
    Align, Cursor, Cx, El, LocalTime, ScrollSpec, Side, TextEdit, Tx, col, el, row, spacer, text,
    text_input,
};
use taut_slack::Id;
use taut_slack::engine::Cmd;
use taut_slack::model::User;

use crate::icons::Icon;
use crate::menus::{self, Item};
use crate::messages::body;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::ui::{self, Look};
use crate::{emoji_picker, theme};

#[derive(Default)]
pub struct Ui {
    emoji: String,
    text: TextEdit,
    lasts: Lasts,
}

// ---- pane ----

pub fn view(s: &State, id: &Id, cx: &mut Cx<State>) -> El {
    let header = row()
        .w_full()
        .h(50.0)
        .pl(16.0)
        .pr(12.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(text("Profile").font(theme::TITLE).color(theme::text()))
        .child(spacer())
        .child(
            ui::icon_button("profile-close", "Close", Icon::Close)
                .on_press(|s: &mut State, tx: &mut Tx| s.open_pane(None, tx)),
        );
    let pane = col()
        .key("profile")
        .role("complementary")
        .label("Profile")
        .w(380.0)
        .h_full()
        .min_h(0.0)
        .fill(theme::bg())
        .border_sides([0.0, 0.0, 0.0, 1.0], theme::border())
        .child(header);
    let Some(user) = s.store().user(id).cloned() else {
        return pane.child(
            col()
                .w_full()
                .grow(1.0)
                .center()
                .child(text("Loading…").font(theme::BODY).color(theme::muted())),
        );
    };
    let sections = col()
        .w_full()
        .child(top(s, &user, cx))
        .children(contact(&user))
        .children(plugins(s, &user));
    pane.child(
        col()
            .key("profile-scroll")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(sections),
    )
}

/// The local time of a person, such as `3:45 PM`.
pub fn local_time(user: &User, now: i64) -> String {
    clock(&LocalTime::at_offset(now, user.tz_offset))
}

fn clock(time: &LocalTime) -> String {
    let half = if time.hour < 12 { "AM" } else { "PM" };
    let hour = match time.hour % 12 {
        0 => 12,
        hour => hour,
    };
    format!("{hour}:{:02} {half}", time.minute)
}

fn top(s: &State, user: &User, cx: &mut Cx<State>) -> El {
    let me = user.id == s.store().me;
    let active = s.store().is_active(&user.id);
    let line = |icon: El, line: String| {
        row().w_full().gap(8.0).child(icon).child(
            text(line)
                .font(theme::BODY)
                .color(theme::text())
                .shrink()
                .wrap(),
        )
    };
    let icon = |icon: Icon| el().h(22.0).center().child(icon.el(17.0, theme::muted()));
    let title = |line: &str, color| {
        (!line.is_empty()).then(|| {
            text(line.to_owned())
                .font(theme::BODY)
                .color(color)
                .selectable(true)
                .w_full()
                .wrap()
        })
    };
    let shown = s.user_name(&user.id).to_string();
    let full = Some(user.real_name.as_str()).filter(|real| *real != shown);
    let badge = if user.deleted {
        Some("Deactivated")
    } else if user.is_bot {
        Some("App")
    } else if user.is_guest {
        Some("Guest")
    } else {
        None
    };
    let name = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            text(shown)
                .role("heading")
                .font(theme::HEADING)
                .color(theme::text())
                .selectable(true)
                .shrink()
                .truncate(),
        )
        .child(ui::presence_dot(active, 10.0))
        .children(badge.map(ui::label_tag))
        .children(
            s.plugins
                .member_tags(user)
                .into_iter()
                .map(|tag| ui::tag(&tag)),
        );
    let status = (!user.status_emoji.is_empty() || !user.status_text.is_empty()).then(|| {
        let emoji = match user.status_emoji.as_str() {
            "" => "speech_balloon",
            emoji => emoji,
        };
        let picture = el().h(22.0).center().child(body::emoji(s, emoji, 18.0));
        line(picture, user.status_text.clone())
    });
    // Bots have no zone, and their local time says nothing.
    let time = (!user.is_bot && !user.tz_label.is_empty()).then(|| {
        cx.wake_at_unix((cx.unix_ms() / 60_000 + 1) * 60_000);
        let time = local_time(user, cx.unix_ms());
        line(icon(Icon::Clock), format!("{time} local time")).help(user.tz_label.clone())
    });
    let state = line(
        el().h(22.0)
            .w(17.0)
            .center()
            .child(ui::presence_dot(active, 9.0)),
        if active { "Active" } else { "Away" }.to_owned(),
    );
    let large = ui::avatar(&s.pictures, Some(user), 256.0).radius(8.0);
    let dm = user.id.clone();
    let mut buttons = row().w_full().gap(8.0);
    if me {
        buttons = buttons
            .child(ui::button("profile-status", "Set a status", Look::Plain).on_press(open_status))
            .child(presence_button(active));
    } else if !user.deleted {
        buttons = buttons.child(
            ui::button("profile-message", "Message", Look::Plain)
                .on_press(move |s: &mut State, _: &mut Tx| s.send(Cmd::OpenDm(vec![dm.clone()]))),
        );
    }
    let id = user.id.clone();
    buttons = buttons.child(
        ui::button("profile-more", "", Look::Plain)
            .label("More actions")
            .min_w(36.0)
            .w(36.0)
            .px(0.0)
            .child(Icon::More.el(18.0, theme::text()))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                menus::open(s, menus::Target::User(id.clone()), [0.0, 0.0], tx);
                menus::beside(s, "profile-more", Side::Bottom, Align::Start);
            }),
    );
    col()
        .w_full()
        .padding(16.0)
        .gap(16.0)
        .child(row().w_full().justify_center().child(large))
        .child(
            col()
                .w_full()
                .gap(2.0)
                .child(name)
                .children(full.and_then(|full| title(full, theme::muted())))
                .children(title(&user.pronouns, theme::muted()))
                .children(title(&user.title, theme::text())),
        )
        .child(
            col()
                .w_full()
                .gap(6.0)
                .children(status)
                .child(state)
                .children(time),
        )
        .child(buttons)
}

fn presence_button(active: bool) -> El {
    let label = if active {
        "Set yourself as away"
    } else {
        "Set yourself as active"
    };
    ui::button("profile-away", label, Look::Plain)
        .on_press(move |s: &mut State, _: &mut Tx| s.send(Cmd::SetAway(active)))
}

fn section(title: &str) -> El {
    col()
        .w_full()
        .padding(16.0)
        .gap(12.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
        .child(
            text(title)
                .role("heading")
                .font(theme::NAME)
                .color(theme::text()),
        )
}

fn contact(user: &User) -> Option<El> {
    let line = |icon: Icon, label: &str, value: &str, link: String| {
        row()
            .w_full()
            .gap(12.0)
            .center_y()
            .child(
                el().size(36.0, 36.0)
                    .radius(4.0)
                    .center()
                    .fill(theme::surface())
                    .child(icon.el(18.0, theme::muted())),
            )
            .child(
                col()
                    .shrink()
                    .child(text(label).font(theme::LABEL_BOLD).color(theme::muted()))
                    .child(
                        text(value)
                            .key(format!("contact-{label}"))
                            .role("link")
                            .font(theme::BODY)
                            .color(theme::link())
                            .cursor(Cursor::Pointer)
                            .focusable(true)
                            .press_on_return()
                            .truncate()
                            .on_press(move |s: &mut State, tx: &mut Tx| s.open_url(&link, tx)),
                    ),
            )
    };
    if user.email.is_empty() && user.phone.is_empty() {
        return None;
    }
    let mut out = section("Contact information");
    if !user.email.is_empty() {
        let link = format!("mailto:{}", user.email);
        out = out.child(line(Icon::Mail, "Email address", &user.email, link));
    }
    if !user.phone.is_empty() {
        let link = format!("tel:{}", user.phone);
        out = out.child(line(Icon::Phone, "Phone", &user.phone, link));
    }
    Some(out)
}

fn plugins(s: &State, user: &User) -> Option<El> {
    let parts = s.plugins.member_profile::<State>(user);
    (!parts.is_empty()).then(|| {
        col()
            .w_full()
            .padding(16.0)
            .gap(12.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
            .children(parts)
    })
}

// ---- status ----

/// How long a status stays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Lasts {
    #[default]
    Always,
    Minutes(i64),
    Today,
    Week,
    /// Keeps the end that it already has, in Unix seconds.
    Until(i64),
}

const CHOICES: [Lasts; 6] = [
    Lasts::Always,
    Lasts::Minutes(30),
    Lasts::Minutes(60),
    Lasts::Minutes(240),
    Lasts::Today,
    Lasts::Week,
];

impl Lasts {
    fn label(self) -> String {
        match self {
            Self::Always => "Don’t clear".into(),
            Self::Minutes(60) => "1 hour".into(),
            Self::Minutes(minutes) if minutes % 60 == 0 => format!("{} hours", minutes / 60),
            Self::Minutes(minutes) => format!("{minutes} minutes"),
            Self::Today => "Today".into(),
            Self::Week => "This week".into(),
            Self::Until(at) => {
                let time = LocalTime::at(at * 1000);
                let month = [
                    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov",
                    "Dec",
                ][time.month as usize - 1];
                format!("{month} {} at {}", time.day, clock(&time))
            }
        }
    }

    /// When it ends in Unix seconds, or 0. `offset` is how far the clock here is east of UTC.
    fn end(self, now: i64, offset: i64) -> i64 {
        const DAY: i64 = 86_400;
        let here = now + offset;
        let tonight = here - here.rem_euclid(DAY) + DAY - 1;
        match self {
            Self::Always => 0,
            Self::Minutes(minutes) => now + minutes * 60,
            Self::Today => tonight - offset,
            Self::Week => {
                // 1970-01-01 was a Thursday. A week ends on Sunday.
                let weekday = (here.div_euclid(DAY) + 3).rem_euclid(7);
                tonight + (6 - weekday) * DAY - offset
            }
            Self::Until(at) => at,
        }
    }
}

/// Slack's own suggestions.
const PRESETS: [(&str, &str, Lasts); 5] = [
    ("spiral_calendar_pad", "In a meeting", Lasts::Minutes(60)),
    ("bus", "Commuting", Lasts::Minutes(30)),
    ("face_with_thermometer", "Out sick", Lasts::Today),
    ("palm_tree", "Vacationing", Lasts::Always),
    ("house_with_garden", "Working remotely", Lasts::Today),
];

pub fn open_status(s: &mut State, tx: &mut Tx) {
    let me = {
        let store = s.store();
        store.user(&store.me).cloned()
    };
    let me = me.unwrap_or_default();
    let now = tx.unix_ms() / 1000;
    let mut edit = TextEdit::new(me.status_text.clone());
    edit.set_caret(edit.text.len());
    s.profile = Ui {
        emoji: me.status_emoji.clone(),
        text: edit,
        lasts: if me.status_until > now {
            Lasts::Until(me.status_until)
        } else {
            Lasts::Always
        },
    };
    tx.instant();
    overlay::push(s, Overlay::Status);
}

pub fn set_status_emoji(s: &mut State, name: String) {
    s.profile.emoji = name;
}

fn save(s: &mut State, tx: &mut Tx) {
    let now = tx.unix_ms() / 1000;
    let offset = LocalTime::at(now * 1000).offset;
    let until = s.profile.lasts.end(now, offset.into());
    let text = s.profile.text.text.trim().to_owned();
    let mut emoji = s.profile.emoji.clone();
    if emoji.is_empty() && !text.is_empty() {
        "speech_balloon".clone_into(&mut emoji);
    }
    let until = if emoji.is_empty() { 0 } else { until };
    overlay::close(s, tx);
    s.send(Cmd::SetStatus { emoji, text, until });
}

pub fn clear_status(s: &mut State, _: &mut Tx) {
    s.send(Cmd::SetStatus {
        emoji: String::new(),
        text: String::new(),
        until: 0,
    });
}

pub fn status_view(s: &State, _: &mut Cx<State>) -> El {
    let ui = &s.profile;
    let empty = ui.emoji.is_empty() && ui.text.text.trim().is_empty();
    let face = if ui.emoji.is_empty() {
        Icon::Smile.el(20.0, theme::muted())
    } else {
        body::emoji(s, &ui.emoji, 20.0)
    };
    let mut line = row()
        .key("status-line")
        .w_full()
        .h(44.0)
        .center_y()
        .radius(8.0)
        .border(1.0, theme::input_edge())
        .focus_ring_for("status-text", 2.0, -1.0, theme::link())
        .focus_ring_always()
        .child(
            el().key("status-emoji")
                .role("button")
                .label("Choose an emoji")
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .size(44.0, 44.0)
                .center()
                .radius(8.0)
                .hover_fill(theme::hover())
                .child(face)
                .on_press(|s: &mut State, tx: &mut Tx| {
                    emoji_picker::open(s, emoji_picker::Target::Status, "status-emoji", tx);
                }),
        )
        .child(
            text_input(&ui.text, theme::BODY)
                .key("status-text")
                .label("Status")
                .autofocus()
                .single_line()
                .max_len(100)
                .no_focus_ring()
                .color(theme::text())
                .placeholder("What’s your status?", theme::faint())
                .grow(1.0)
                .shrink()
                .h(42.0)
                .align_y(Align::Center)
                .on_edit_opt(|s: &mut State| Some(&mut s.profile.text)),
        );
    if !empty {
        line = line.child(
            ui::icon_button("status-clear", "Clear status", Icon::Close)
                .mx(8.0)
                .on_press(|s: &mut State, tx: &mut Tx| {
                    s.profile = Ui::default();
                    tx.focus("status-text", false);
                }),
        );
    }
    let mut parts = vec![line];
    if empty {
        let team = s.store().team.name.clone();
        parts.push(
            text(format!("For {team}"))
                .font(theme::LABEL)
                .color(theme::faint())
                .pt(10.0),
        );
        parts.push(col().w_full().children(PRESETS.map(preset(s))));
    } else {
        parts.push(
            col()
                .w_full()
                .gap(8.0)
                .pt(6.0)
                .child(
                    text("Remove status after…")
                        .font(theme::BODY_BOLD)
                        .color(theme::text()),
                )
                .child(ui::select("status-lasts", &ui.lasts.label()).on_press(choose_end)),
        );
    }
    let had = {
        let store = s.store();
        let me = store.user(&store.me);
        me.is_some_and(|me| !me.status_emoji.is_empty() || !me.status_text.is_empty())
    };
    let ready = !empty || had;
    let mut done = ui::button("status-save", "Save", Look::Primary).default_button();
    done = if ready {
        done.on_press(save)
    } else {
        done.disabled(true).opacity(0.4)
    };
    ui::modal(
        "status",
        "Set a status",
        520.0,
        parts,
        vec![
            ui::button("status-cancel", "Cancel", Look::Plain).on_press(overlay::close),
            done,
        ],
        overlay::close,
    )
}

fn preset(s: &State) -> impl Fn((&'static str, &'static str, Lasts)) -> El + '_ {
    |(emoji, label, lasts)| {
        row()
            .key(format!("preset-{emoji}"))
            .role("button")
            .label(label)
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .w_full()
            .h(30.0)
            .px(12.0)
            .gap(12.0)
            .center_y()
            .radius(6.0)
            .hover_fill(theme::accent())
            .child(body::emoji(s, emoji, 18.0))
            .child(text(label).font(theme::BODY).color(theme::text()))
            .child(
                text(format!("— {}", lasts.label()))
                    .font(theme::LABEL)
                    .color(theme::muted()),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let mut edit = TextEdit::new(label);
                edit.set_caret(label.len());
                s.profile = Ui {
                    emoji: emoji.to_owned(),
                    text: edit,
                    lasts,
                };
                tx.focus("status-text", false);
            })
    }
}

fn choose_end(s: &mut State, tx: &mut Tx) {
    let now = s.profile.lasts;
    let kept = matches!(now, Lasts::Until(_)).then_some(now);
    let rows = kept.into_iter().chain(CHOICES).map(|lasts| {
        let mut item = Item::plain(lasts.label(), move |s: &mut State, _: &mut Tx| {
            s.profile.lasts = lasts;
        });
        item.active = lasts == now;
        item.into()
    });
    menus::show(s, rows.collect(), [0.0, 0.0], tx);
    menus::beside(s, "status-lasts", Side::Bottom, Align::Start);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_ends_on_the_users_clock() {
        // Tuesday 2026-12-22 23:30 UTC is Wednesday 00:30 one hour to the east.
        let now = 1_797_982_200;
        assert_eq!(Lasts::Minutes(30).end(now, 0), now + 1800);
        assert_eq!(Lasts::Today.end(now, 0), now + 1799);
        assert_eq!(Lasts::Today.end(now, 3600), now + 84_599);
        assert_eq!(Lasts::Week.end(now, 0), now + 1799 + 5 * 86_400);
        assert_eq!(Lasts::Week.end(now, 3600), now + 84_599 + 4 * 86_400);
        assert_eq!(Lasts::Always.end(now, 0), 0);
    }

    #[test]
    fn clocks_have_two_halves() {
        let at =
            |hour: i64, minute: i64| clock(&LocalTime::at_offset((hour * 60 + minute) * 60_000, 0));
        assert_eq!(
            [at(0, 5), at(12, 0), at(13, 9)],
            ["12:05 AM", "12:00 PM", "1:09 PM"]
        );
    }
}
