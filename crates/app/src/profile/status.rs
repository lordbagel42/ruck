//! The window that sets the user's own status.

use rune::{Align, Cursor, Cx, El, LocalTime, Side, TextEdit, Tx, col, el, row, text, text_input};
use taut_slack::engine::Cmd;

use super::clock;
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
    s.profile.status = Ui {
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
    s.profile.status.emoji = name;
}

fn save(s: &mut State, tx: &mut Tx) {
    let now = tx.unix_ms() / 1000;
    let offset = LocalTime::at(now * 1000).offset;
    let until = s.profile.status.lasts.end(now, offset.into());
    let text = s.profile.status.text.text.trim().to_owned();
    let mut emoji = s.profile.status.emoji.clone();
    if emoji.is_empty() && !text.is_empty() {
        "speech_balloon".clone_into(&mut emoji);
    }
    let until = if emoji.is_empty() { 0 } else { until };
    overlay::close(s, tx);
    s.send(Cmd::SetStatus { emoji, text, until });
}

pub fn status_view(s: &State, _: &mut Cx<State>) -> El {
    let ui = &s.profile.status;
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
        .radius(12.0)
        .border(1.0, theme::input_edge())
        .focus_within_ring(1.0, -1.0, theme::link())
        .child(ui::glow("status-text").radius(12.0))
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
            text_input(&ui.text, theme::SUBTITLE)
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
                .on_edit_opt(|s: &mut State| Some(&mut s.profile.status.text)),
        );
    if !empty {
        line = line.child(
            ui::icon_button("status-clear", "Clear status", Icon::Close)
                .mx(8.0)
                .on_press(|s: &mut State, tx: &mut Tx| {
                    s.profile.status = Ui::default();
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
        ui::off_button("status-save", "Save")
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
                s.profile.status = Ui {
                    emoji: emoji.to_owned(),
                    text: edit,
                    lasts,
                };
                tx.focus("status-text", false);
            })
    }
}

fn choose_end(s: &mut State, tx: &mut Tx) {
    let now = s.profile.status.lasts;
    let kept = matches!(now, Lasts::Until(_)).then_some(now);
    let rows = kept.into_iter().chain(CHOICES).map(|lasts| {
        let mut item = Item::plain(lasts.label(), move |s: &mut State, _: &mut Tx| {
            s.profile.status.lasts = lasts;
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
}
