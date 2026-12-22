//! The menu on a day line that jumps to another day.

use rune::{Align, Cursor, El, Side, Tx, col, el, text};
use taut_slack::Ts;

use super::{list, when};
use crate::overlay::Overlay;
use crate::state::{Page, State};
use crate::theme;

const DAY: i64 = 86_400;

pub fn open(s: &mut State, ts: Ts, _: &mut Tx) {
    s.overlay = Some(Overlay::Dates(ts));
}

pub fn view(s: &State, anchor: Ts) -> El {
    let today = when::today();
    // Noon, so that a change to summer time does not move the day.
    let start = |day: i64| {
        let noon = day * DAY + DAY / 2;
        noon - i64::from(when::local(noon).offset) - DAY / 2
    };
    let month = {
        let mut day = today;
        while when::local(start(day) + DAY / 2).day != 1 {
            day -= 1;
        }
        day
    };
    let created = match &s.page {
        Page::Channel(channel) => s.store().channel(channel).map_or(0, |c| c.created),
        _ => 0,
    };
    let last_week = today - 7 - (today + 3).rem_euclid(7);
    let entries = [
        ("Most recent", None),
        ("Yesterday", Some(start(today - 1))),
        ("Last week", Some(start(last_week))),
        ("This month", Some(start(month))),
        ("The very beginning", Some(created)),
    ];
    let mut menu = col()
        .key("dates")
        .role("menu")
        .label("Jump to a date")
        .anchored(format!("day-{anchor}"), Side::Bottom, Align::Center, 4.0)
        .w(240.0)
        .py(8.0)
        .radius(8.0)
        .fill(theme::raised())
        .border(1.0, theme::edge())
        .shadow(4.0, 12.0, theme::shadow())
        .child(
            text("Jump to…")
                .font(theme::LABEL)
                .color(theme::muted())
                .px(24.0)
                .py(4.0),
        );
    for (label, secs) in entries {
        menu = menu.child(
            el().key(label)
                .role("menuitem")
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .w_full()
                .h(28.0)
                .px(24.0)
                .items_center()
                .hover_fill(theme::selected())
                .child(text(label).font(theme::BODY).color(theme::text()))
                .on_press(move |s: &mut State, tx: &mut Tx| go(s, secs, tx)),
        );
    }
    el().key("dates-layer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .child(
            el().key("dates-close")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .on_press(|s: &mut State| s.overlay = None),
        )
        .child(menu)
}

fn go(s: &mut State, secs: Option<i64>, tx: &mut Tx) {
    s.overlay = None;
    let Page::Channel(channel) = s.page.clone() else {
        return;
    };
    match secs {
        Some(secs) => {
            let ts = Ts(u64::try_from(secs).unwrap_or(0) * 1_000_000);
            list::jump_to_time(s, &channel, ts, tx);
        }
        None => {
            let spot = super::Spot {
                channel,
                thread: None,
            };
            super::to_end(s, &spot, tx);
        }
    }
}
