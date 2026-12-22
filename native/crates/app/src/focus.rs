//! Focus mode: a quiet, gray app without notifications, bold names and counts. A moon on the rail
//! turns it on, and its card says for how long.

use std::rc::Rc;

use rune::{Align, Cursor, El, Side, Tx, col, el, row, spacer, text};

use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::state::State;
use crate::{settings, theme, times, ui};

/// When it ends, in seconds. Slack keeps it, so it is on in every app of the user.
const PREF: &str = "focus_mode_expiration_ts";
/// Slack's time for "never".
const ENDLESS: i64 = 9_999_999_999;
const BUTTON: &str = "focus-mode";
const LENGTH: &str = "focus-length";
/// How many seconds the pointer rests on the moon before the card opens.
const REST: f64 = 0.3;
/// How many seconds it has to get from the moon to the card.
const LEAVE: f64 = 0.25;

/// How long it lasts, in minutes.
const LENGTHS: [(&str, i64); 4] = [
    ("30 minutes", 30),
    ("1 hour", 60),
    ("2 hours", 120),
    ("Don’t turn off", 0),
];
const WORDS: [&str; 6] = [
    "Enjoy the quiet time",
    "May you avoid all distractions",
    "Don’t forget to remember…",
    "You are one with the focus",
    "Snacks are in your future",
    "Gaze up to the sky",
];

#[derive(Default)]
pub struct Ui {
    /// What the last frame showed.
    was_on: bool,
    /// The user chose a time of day in place of a length.
    custom: bool,
    /// Which of the words the card shows.
    words: usize,
    open: bool,
    inside: bool,
    opens: Option<f64>,
    closes: Option<f64>,
}

pub(crate) fn ends(s: &State) -> i64 {
    let store = s.store();
    let ends = store.pref(PREF);
    let number = ends.as_i64();
    number.unwrap_or_else(|| {
        ends.as_str()
            .and_then(|ends| ends.parse().ok())
            .unwrap_or(0)
    })
}

pub fn is_on(s: &State) -> bool {
    ends(s) > times::now()
}

fn set(s: &mut State, ends: i64) {
    let cmd = s.store_mut().set_pref(PREF, ends);
    s.send(cmd);
}

/// Turns it on for as long as the last time, or off.
pub fn toggle(s: &mut State, tx: &mut Tx) {
    let on = !is_on(s);
    if on {
        s.focus.words = 0;
        start(s, s.prefs.focus_minutes);
    } else {
        s.focus.custom = false;
        set(s, 0);
    }
    s.focus.opens = None;
    s.focus.open = on;
    // The keyboard goes on in the card.
    if on && tx.press_point().is_none() {
        tx.focus_when_shown(LENGTH, false);
    }
}

fn start(s: &mut State, minutes: i64) {
    s.focus.custom = false;
    s.prefs.focus_minutes = minutes;
    let ends = if minutes > 0 {
        times::now() + minutes * 60
    } else {
        ENDLESS
    };
    set(s, ends);
}

fn hover(s: &mut State, on: bool, tx: &mut Tx) {
    let ui = &mut s.focus;
    ui.inside = on;
    let now = tx.clock();
    if !on {
        ui.opens = None;
        ui.closes = Some(now + LEAVE);
        tx.wake_at(now + LEAVE);
    } else if ui.open {
        ui.closes = None;
    } else if s.overlay.is_none() && is_on(s) {
        s.focus.opens = Some(now + REST);
        tx.wake_at(now + REST);
    }
}

/// Ends it when its time comes, and opens and closes the card. Returns whether something changed.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let on = is_on(s);
    let mut changed = std::mem::replace(&mut s.focus.was_on, on) != on;
    if on && ends(s) < ENDLESS {
        let left = (ends(s) - times::now()).clamp(1, 3600);
        tx.wake_after(std::time::Duration::from_secs(left as u64));
    }
    let busy = s.overlay.is_some();
    let ui = &mut s.focus;
    if ui.opens.is_some_and(|at| at <= now) {
        ui.opens = None;
        ui.open = true;
        changed = true;
    }
    let left = !ui.inside && !busy && ui.closes.is_some_and(|at| at <= now);
    if ui.open && (!on || left) {
        ui.open = false;
        ui.closes = None;
        // The next time it says something else.
        ui.words = (times::now() as usize) % WORDS.len();
        changed = true;
    }
    changed
}

/// The moon on the rail.
pub fn button(s: &State) -> El {
    let chrome = s.prefs.chrome();
    let on = theme::is_focus();
    let ink = if on {
        theme::hex(0x10_12_14)
    } else {
        chrome.plate(0.8)
    };
    let star = |size: f32, right: f32, top: f32| {
        el().size(size, size)
            .pin(None, Some(top), Some(right), None)
            .child(Icon::Twinkle.el(size, ink))
            .group_opacity(0.0, 1.0)
    };
    let button = el()
        .key(BUTTON)
        .role("button")
        .label(if on {
            "Exit focus mode"
        } else {
            "Turn on focus mode"
        })
        .hover_group()
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .size(36.0, 36.0)
        .center()
        .radius(18.0)
        .mb(16.0)
        .hover_scale(1.1)
        .fill(if on {
            theme::hex(0xe0_e0_e0)
        } else {
            chrome.plate(0.25)
        })
        .on_hover_change(hover)
        .on_press(toggle)
        .child(if on { Icon::MoonFilled } else { Icon::Moon }.el(20.0, ink))
        .child(star(4.0, 11.0, 9.0))
        .child(star(6.0, 6.0, 12.0));
    if on {
        return button.expanded(s.focus.open);
    }
    button
        .help("Turn on focus mode")
        .help_row("Pause notifications and reduce badging and bolding.")
        .help_side(Side::Right)
}

fn pick_length(s: &mut State, tx: &mut Tx) {
    let (custom, now) = (s.focus.custom, s.prefs.focus_minutes);
    let mut rows: Vec<Row> = LENGTHS
        .iter()
        .map(|(label, minutes)| {
            Item::plain(*label, move |s, _| start(s, *minutes))
                .checked(!custom && now == *minutes)
                .into()
        })
        .collect();
    let choose = |s: &mut State, tx: &mut Tx| {
        let then = Rc::new(|s: &mut State, ends: i64, _: &mut Tx| {
            s.focus.custom = true;
            set(s, ends);
        });
        times::ask(s, "Focus mode", "Save", then, tx);
    };
    rows.push(Item::plain("Custom", choose).checked(custom).into());
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, LENGTH, Side::Bottom, Align::Start);
    menus::width(s, 288.0);
}

/// What the pointer on the moon opens.
pub fn card(s: &State) -> Option<El> {
    if !s.focus.open || !theme::is_focus() {
        return None;
    }
    let ends = ends(s);
    let pause = if ends < ENDLESS {
        format!("Notifications paused until {}", times::name(s, ends))
    } else {
        "Notifications paused".to_owned()
    };
    let length = LENGTHS.iter().find(|one| one.1 == s.prefs.focus_minutes);
    let length = match length {
        Some((label, _)) if !s.focus.custom => label,
        _ => "Custom",
    };
    let vips = s.store().pref_on("priority_dnd_override", false);
    let header = row()
        .w_full()
        .h(44.0)
        .pl(16.0)
        .pr(8.0)
        .center_y()
        .child(
            text("You’re in focus mode")
                .role("heading")
                .font(theme::NAME)
                .color(theme::text()),
        )
        .child(spacer())
        .child(
            ui::icon_button("focus-settings", "Focus mode preferences", Icon::Gear).on_press(
                |s: &mut State| {
                    s.focus.open = false;
                    settings::open(s, "Notifications");
                },
            ),
        );
    let night = el()
        .size(64.0, 64.0)
        .radius(32.0)
        .center()
        .fill(theme::aubergine_plate()[0])
        .child(Icon::MoonFilled.el(36.0, theme::hex(0xf2_c7_44)))
        .child(Icon::Twinkle.el(12.0, theme::hex(0xf8_f8_f8)).pin(
            Some(39.0),
            Some(14.0),
            None,
            None,
        ))
        .child(Icon::Twinkle.el(8.0, theme::hex(0xf8_f8_f8)).pin(
            Some(48.0),
            Some(27.0),
            None,
            None,
        ));
    let banner = row()
        .w_full()
        .px(16.0)
        .py(12.0)
        .gap(12.0)
        .center_y()
        .fill(theme::raised())
        .child(night)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(
                    text(WORDS[s.focus.words])
                        .font(theme::BODY_BOLD)
                        .color(theme::text())
                        .wrap(),
                )
                .child(
                    text(pause)
                        .font(theme::CAPTION)
                        .color(theme::muted())
                        .wrap(),
                ),
        );
    let options = col()
        .w_full()
        .padding(16.0)
        .gap(8.0)
        .child(text("Duration").font(theme::BODY_BOLD).color(theme::text()))
        .child(ui::select(LENGTH, length).on_press(pick_length))
        .child(
            settings::option(
                "focus-vips",
                "Continue to get notifications from VIPs",
                "",
                vips,
                false,
            )
            .on_press(move |s: &mut State| {
                let cmd = s.store_mut().set_pref("priority_dnd_override", !vips);
                s.send(cmd);
            }),
        );
    let card = ui::surface(col())
        .key("focus-card")
        .role("dialog")
        .label("You’re in focus mode")
        .w(320.0)
        .radius(12.0)
        .clip_rounded(12.0)
        .shadow(18.0, 48.0, theme::shadow())
        .on_hover_change(hover)
        .on_focus_within_change(|s: &mut State, on, tx| {
            if !on {
                hover(s, false, tx);
            }
        })
        .child(header)
        .child(banner)
        .child(options)
        .anchored(BUTTON, Side::Right, Align::End, 12.0);
    // Keeps presses on the card away from what is under it.
    Some(card.cursor(Cursor::Default).on_press(|_: &mut State| {}))
}
