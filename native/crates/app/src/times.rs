//! Choices of a later time, and the dialog and calendar that pick one.

use std::rc::Rc;

use rune::{Align, Cursor, Cx, El, LocalTime, Side, Tx, col, el, row, text};
use taut_slack::Ts;

use crate::icons::Icon;
use crate::menus::{self, Item, Row, Target};
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::ui::{self, Look};
use crate::{lang, theme};

const DAY: i64 = 86_400;
/// What to do with the time that the user picks, in Unix seconds.
pub type Then = Rc<dyn Fn(&mut State, i64, &mut Tx)>;
/// What to do with the day that the user picks, counted from 1970.
pub type ThenDay = Rc<dyn Fn(&mut State, i64, &mut Tx)>;

/// A dialog that asks for a time.
struct Ask {
    title: &'static str,
    ok: &'static str,
    day: i64,
    /// Minutes since midnight.
    minute: i64,
    then: Then,
}

/// The calendar that is open.
struct Month {
    /// The field that it hangs on.
    anchor: String,
    year: i32,
    month: u32,
    chosen: i64,
    /// The last day, where the user picks a range.
    until: Option<i64>,
    then: Picked,
}

/// What a press on a day does.
#[derive(Clone)]
enum Picked {
    Day(ThenDay),
    /// For a value that can also be empty.
    Days {
        range: bool,
        /// Whether the first day is there and the last one is not.
        half: bool,
        then: ThenDays,
    },
}

/// Runs with one day, with the first and last one, or with none.
type ThenDays = Rc<dyn Fn(&mut State, Vec<i64>, &mut Tx)>;

#[derive(Default)]
pub struct Ui {
    ask: Option<Ask>,
    month: Option<Month>,
}

pub fn now() -> i64 {
    Ts::now().secs()
}

/// The number of the local day at a time.
pub fn day_of(secs: i64) -> i64 {
    (secs + i64::from(LocalTime::at(secs * 1000).offset)).div_euclid(DAY)
}

/// The time at some minutes past the midnight that starts a local day.
pub fn at(day: i64, minute: i64) -> i64 {
    let local = day * DAY + minute * 60;
    // The offset at that hour, which a change to summer time can move.
    let guess = local - i64::from(LocalTime::at(local * 1000).offset);
    local - i64::from(LocalTime::at(guess * 1000).offset)
}

/// The number of the day that a date names.
pub fn day(year: i32, month: u32, day: u32) -> i64 {
    // Howard Hinnant's `days_from_civil`.
    let year = i64::from(year) - i64::from(month <= 2);
    let era = year.div_euclid(400);
    let of_era = year.rem_euclid(400);
    let shifted = i64::from(if month > 2 { month - 3 } else { month + 9 });
    let of_year = (153 * shifted + 2) / 5 + i64::from(day) - 1;
    era * 146_097 + of_era * 365 + of_era / 4 - of_era / 100 + of_year - 719_468
}

/// Year, month and day of a day's number.
pub fn date(day: i64) -> (i32, u32, u32) {
    let time = LocalTime::at_offset(day * DAY * 1000, 0);
    (time.year, time.month, time.day)
}

/// `9:00 AM`, or `09:00`.
pub fn clock(s: &State, minute: i64) -> String {
    let (hour, minute) = (minute / 60, minute % 60);
    if s.store().prefs.hours_24 {
        return format!("{hour:02}:{minute:02}");
    }
    let half = if hour < 12 { "AM" } else { "PM" };
    format!("{}:{minute:02} {half}", (hour + 11) % 12 + 1)
}

/// `Today`, `Tomorrow` or `Dec 24, 2026`.
pub fn day_name(day: i64) -> String {
    let lang = lang::open();
    lang.near(day - day_of(now()))
        .map(str::to_owned)
        .unwrap_or_else(|| {
            let (year, month, day) = date(day);
            lang.date(month, day, Some(year), true, false)
        })
}

/// `Tomorrow at 9:00 AM`.
pub fn name(s: &State, secs: i64) -> String {
    let day = day_of(secs);
    let ahead = day - day_of(now());
    let name = if (2..7).contains(&ahead) {
        lang::open().weekday(day).to_owned()
    } else {
        day_name(day)
    };
    let clock = clock(s, (secs - at(day, 0)) / 60);
    format!("{name}{}{clock}", lang::open().at)
}

/// `December 28th`, or `Dec 28th`.
pub fn month_day(day: i64, short: bool) -> String {
    let (_, month, day) = date(day);
    lang::open().date(month, day, None, short, true)
}

/// `tomorrow at 9:00 AM`, or `on December 28th at 9:00 AM`.
pub fn on(s: &State, secs: i64) -> String {
    let day = day_of(secs);
    let time = clock(s, (secs - at(day, 0)) / 60);
    match day - day_of(now()) {
        0 => format!("today at {time}"),
        1 => format!("tomorrow at {time}"),
        _ => {
            format!("on {} at {time}", month_day(day, false))
        }
    }
}

/// The mornings that Slack offers: this one or the next one, and Monday's.
fn mornings(s: &State, early: bool) -> Vec<(String, i64)> {
    let now = now();
    let (today, nine) = (day_of(now), 9 * 60);
    let clock = clock(s, nine);
    let mut out = Vec::new();
    if early && at(today, nine) > now + 60 {
        out.push((format!("Later today at {clock}"), at(today, nine)));
    } else {
        out.push((format!("Tomorrow at {clock}"), at(today + 1, nine)));
    }
    let monday = today + 1 + (3 - today).rem_euclid(7);
    if monday != today + 1 || out[0].1 != at(monday, nine) {
        out.push((format!("Monday at {clock}"), at(monday, nine)));
    }
    out
}

/// The times for a menu that sends a message later.
pub fn schedule(s: &State) -> Vec<(String, i64)> {
    mornings(s, true)
}

/// The menu under `Remind me`, for the message that the menu acts on.
pub fn reminders(s: &State) -> Vec<Row> {
    let Some(Target::Message { channel, ts }) = s.menus.target.clone() else {
        return Vec::new();
    };
    let remind = move |s: &mut State, at: i64, tx: &mut Tx| {
        let cmd = s.store_mut().remind(&channel, ts, at);
        s.send(cmd);
        let when = name(s, at);
        let when = when
            .replacen("Today", "today", 1)
            .replacen("Tomorrow", "tomorrow", 1);
        s.toast(format!("Taut Native reminds you {when}"), tx);
    };
    let mut rows = reminder_rows(s, true, Rc::new(remind));
    if let Some(Row::Item(custom)) = rows.pop() {
        rows.push(custom.keys("M").into());
    }
    rows
}

/// The times to remind the user at. `first` is false after a heading that reads on, as "Snooze…".
pub fn reminder_rows(s: &State, first: bool, then: Then) -> Vec<Row> {
    let later = if first {
        ["In 30 mins", "In 1 hour", "In 3 hours"]
    } else {
        ["30 mins", "1 hour", "3 hours"]
    };
    let later = later.into_iter().zip([30, 60, 180]);
    let later = later.map(|(label, minutes)| (label.to_owned(), now() + minutes * 60));
    let mut rows: Vec<Row> = later
        .chain(mornings(s, false))
        .map(|(label, at)| {
            let then = then.clone();
            Item::plain(label, move |s, tx| then(s, at, tx)).into()
        })
        .collect();
    rows.push(
        Item::plain("Custom…", move |s, tx| {
            ask(s, "Reminder", "Save", then.clone(), tx);
        })
        .into(),
    );
    rows
}

/// Asks for a day and a time. It starts at the next full hour.
pub fn ask(s: &mut State, title: &'static str, ok: &'static str, then: Then, tx: &mut Tx) {
    let next = (now() / 3600 + 1) * 3600;
    let day = day_of(next);
    s.times.ask = Some(Ask {
        title,
        ok,
        day,
        minute: (next - at(day, 0)) / 60,
        then,
    });
    tx.instant();
    overlay::push(s, Overlay::Time);
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let Some(ask) = &s.times.ask else { return el() };
    let zone = LocalTime::at(now() * 1000).offset;
    let sign = if zone < 0 { '-' } else { '+' };
    let zone = format!(
        "Time zone: UTC{sign}{}:{:02}",
        zone.abs() / 3600,
        zone.abs() / 60 % 60
    );
    let picks = row()
        .w_full()
        .gap(12.0)
        .child(
            el().grow(1.6).shrink().child(
                ui::picker("time-day", Icon::Calendar, &day_name(ask.day))
                    .autofocus()
                    .on_press(|s: &mut State, tx: &mut Tx| {
                        let day = s.times.ask.as_ref().map_or(0, |ask| ask.day);
                        let then = |s: &mut State, day, _: &mut Tx| {
                            if let Some(ask) = &mut s.times.ask {
                                ask.day = day;
                            }
                        };
                        calendar(s, "time-day", day, Rc::new(then), tx);
                    }),
            ),
        )
        .child(el().grow(1.0).shrink().child(
            ui::picker("time-clock", Icon::Clock, &clock(s, ask.minute)).on_press(
                |s: &mut State, tx: &mut Tx| {
                    let minute = s.times.ask.as_ref().map_or(0, |ask| ask.minute);
                    let then = |s: &mut State, minute, _: &mut Tx| {
                        if let Some(ask) = &mut s.times.ask {
                            ask.minute = minute;
                        }
                    };
                    clocks(s, "time-clock", minute, Rc::new(then), tx);
                },
            ),
        ));
    let late = at(ask.day, ask.minute) <= now();
    let mut ok = ui::button("time-ok", ask.ok, Look::Primary).default_button();
    ok = if late {
        ui::off_button("time-ok", ask.ok)
    } else {
        ok.on_press(|s: &mut State, tx: &mut Tx| {
            let Some(ask) = s.times.ask.take() else {
                return;
            };
            overlay::close(s, tx);
            (ask.then)(s, at(ask.day, ask.minute), tx);
        })
    };
    ui::modal(
        "time",
        ask.title,
        520.0,
        vec![
            text(zone)
                .font(theme::LABEL)
                .color(theme::muted())
                .mt(-18.0)
                .mb(8.0),
            picks,
        ],
        vec![
            ui::button("time-cancel", "Cancel", Look::Plain).on_press(overlay::close),
            ok,
        ],
        overlay::close,
    )
}

/// Opens a list of times below the field with this key.
pub fn clocks(s: &mut State, anchor: &str, chosen: i64, then: Then, tx: &mut Tx) {
    let rows = (0..48).map(|half| {
        let (minute, then) = (half * 30, then.clone());
        Item::plain(clock(s, minute), move |s, tx| then(s, minute, tx))
            .checked(minute == chosen)
            .into()
    });
    let rows = rows.collect();
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, anchor, Side::Bottom, Align::Start);
    menus::width(s, 200.0);
    menus::start_at(s, (chosen / 30) as usize, tx);
}

/// Opens a month below the field with this key.
pub fn calendar(s: &mut State, anchor: &str, chosen: i64, then: ThenDay, tx: &mut Tx) {
    show_month(s, anchor, &[chosen], Picked::Day(then), tx);
}

/// Opens a month for a value that can be empty, or a range with a first and a last day.
pub fn days(s: &mut State, anchor: &str, chosen: &[i64], range: bool, then: ThenDays, tx: &mut Tx) {
    let then = Picked::Days {
        range,
        half: false,
        then,
    };
    show_month(s, anchor, chosen, then, tx);
}

fn show_month(s: &mut State, anchor: &str, chosen: &[i64], then: Picked, tx: &mut Tx) {
    let first = chosen.first().copied();
    let (year, month, _) = date(first.unwrap_or_else(|| day_of(now())));
    s.times.month = Some(Month {
        anchor: anchor.to_owned(),
        year,
        month,
        chosen: first.unwrap_or(i64::MIN),
        until: chosen.get(1).copied(),
        then,
    });
    tx.instant();
    overlay::push(s, Overlay::Calendar);
}

fn press(s: &mut State, day: i64, tx: &mut Tx) {
    let Some(open) = &mut s.times.month else {
        return;
    };
    let days = match &mut open.then {
        Picked::Days {
            range: true, half, ..
        } => {
            if !*half {
                *half = true;
                (open.chosen, open.until) = (day, None);
                return;
            }
            vec![open.chosen.min(day), open.chosen.max(day)]
        }
        _ => vec![day],
    };
    end(s, days, tx);
}

/// Closes the month and hands over the days.
fn end(s: &mut State, days: Vec<i64>, tx: &mut Tx) {
    let Some(open) = s.times.month.take() else {
        return;
    };
    overlay::close(s, tx);
    match open.then {
        Picked::Day(then) => {
            if let Some(day) = days.first() {
                then(s, *day, tx);
            }
        }
        Picked::Days { then, .. } => then(s, days, tx),
    }
}

fn turn(s: &mut State, by: i32) {
    if let Some(open) = &mut s.times.month {
        let months = open.year * 12 + open.month as i32 - 1 + by;
        open.year = months.div_euclid(12);
        open.month = months.rem_euclid(12) as u32 + 1;
    }
}

pub fn calendar_view(s: &State, cx: &Cx<State>) -> El {
    let Some(open) = &s.times.month else {
        return el();
    };
    let today = day_of(now());
    let first = day(open.year, open.month, 1);
    let next = if open.month == 12 {
        day(open.year + 1, 1, 1)
    } else {
        day(open.year, open.month + 1, 1)
    };
    // Weeks start on Sunday. Day 0 was a Thursday.
    let from = first - (first + 4).rem_euclid(7);
    let head = row()
        .w_full()
        .center_y()
        .child(
            ui::icon_button("year-back", "Previous year", Icon::DoubleLeft)
                .on_press(|s: &mut State| turn(s, -12)),
        )
        .child(
            ui::icon_button("month-back", "Previous month", Icon::Left)
                .on_press(|s: &mut State| turn(s, -1)),
        )
        .child(
            text(format!("{} {}", lang::open().month(open.month), open.year))
                .font(theme::BODY_BOLD)
                .color(theme::text())
                .grow(1.0)
                .align(Align::Center),
        )
        .child(
            ui::icon_button("month-next", "Next month", Icon::Right)
                .on_press(|s: &mut State| turn(s, 1)),
        )
        .child(
            ui::icon_button("year-next", "Next year", Icon::DoubleRight)
                .on_press(|s: &mut State| turn(s, 12)),
        );
    let names = row()
        .w_full()
        .children(["Su", "Mo", "Tu", "We", "Th", "Fr", "Sa"].map(|name| {
            text(name)
                .font(theme::SMALL)
                .color(theme::faint())
                .w(36.0)
                .align(Align::Center)
        }));
    let weeks = (from..next).step_by(7).map(|week| {
        row().children((week..week + 7).map(|day| {
            if day < first || day >= next {
                return el().size(36.0, 36.0);
            }
            let (_, _, number) = date(day);
            let chosen = day == open.chosen || Some(day) == open.until;
            let between = open
                .until
                .is_some_and(|until| day > open.chosen && day < until);
            let past = day < today;
            let mut cell = el()
                .key(format!("day-{day}"))
                .role("button")
                .label(day_name(day))
                .size(36.0, 36.0)
                .center()
                .radius(18.0)
                .child(text(number.to_string()).font(theme::BODY).color(if chosen {
                    theme::on_color()
                } else if past {
                    theme::faint()
                } else {
                    theme::text()
                }));
            if chosen {
                cell = cell.fill(theme::selected()).a11y_selected(true);
            } else {
                cell = cell.hover_fill(theme::hover());
                if between {
                    cell = cell.fill(theme::link_wash());
                }
                if day == today {
                    cell = cell.border(1.0, theme::input_edge());
                }
            }
            cell.focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State, tx: &mut Tx| press(s, day, tx))
        }))
    });
    let clear = matches!(open.then, Picked::Days { .. }).then(|| {
        ui::plain_button("month-clear", "Clear selection")
            .w_full()
            .h(36.0)
            .center()
            .hover_fill(theme::hover())
            .child(
                text("Clear selection")
                    .font(theme::LABEL_BOLD)
                    .color(theme::text()),
            )
            .on_press(|s: &mut State, tx: &mut Tx| end(s, Vec::new(), tx))
    });
    let surface = ui::surface(col())
        .key("calendar")
        .role("dialog")
        .label("Choose a day");
    ui::beside(
        s,
        cx,
        surface,
        &open.anchor,
        Side::Bottom,
        Align::Start,
        4.0,
    )
    .focus_return(open.anchor.clone())
    .modal_tx(true, overlay::close)
    .padding(12.0)
    .gap(8.0)
    .child(head)
    .child(names)
    .child(col().children(weeks))
    .children(clear)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_date_and_its_number_agree() {
        assert_eq!(day(1970, 1, 1), 0);
        assert_eq!(day(2026, 12, 22), 20_809);
        for number in [-1, 0, 59, 60, 11_016, 11_017, 20_809, 47_540] {
            let (year, month, of) = date(number);
            assert_eq!(day(year, month, of), number, "{year}-{month}-{of}");
        }
    }

    #[test]
    fn a_local_time_reads_back() {
        for secs in [1_797_897_600, 1_803_600_000, 1_790_000_100] {
            let day = day_of(secs);
            assert_eq!(at(day, (secs - at(day, 0)) / 60), secs / 60 * 60);
        }
    }
}
