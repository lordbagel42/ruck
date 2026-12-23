//! Times as Slack writes them.

use std::cell::RefCell;
use std::time::Instant;

use rune::LocalTime;
use rustc_hash::FxHashMap;
use taut_slack::Ts;

use crate::lang;

/// Zones change their offset on a quarter of an hour.
const QUARTER: i64 = 900;

/// The time on the user's clock. Every row of a list asks for some, and the system reads a file
/// for each answer, so the offsets stay here for some seconds.
pub fn local(secs: i64) -> LocalTime {
    thread_local! {
        static OFFSETS: RefCell<(Option<Instant>, FxHashMap<i64, i32>)> = RefCell::default();
    }
    let offset = OFFSETS.with_borrow_mut(|(since, offsets)| {
        // The user can move to another zone.
        if since.is_none_or(|since| since.elapsed().as_secs() > 5) {
            offsets.clear();
            *since = Some(Instant::now());
        }
        let quarter = secs.div_euclid(QUARTER);
        let ask = || LocalTime::at(quarter * QUARTER * 1000).offset;
        *offsets.entry(quarter).or_insert_with(ask)
    });
    LocalTime::at_offset(secs * 1000, offset)
}

/// The number of the local day, for comparing two times.
pub fn day(secs: i64) -> i64 {
    (secs + i64::from(local(secs).offset)).div_euclid(86_400)
}

pub fn today() -> i64 {
    day(Ts::now().secs())
}

/// `9:41 AM`, or `09:41`.
pub fn clock(secs: i64, hours_24: bool) -> String {
    let time = local(secs);
    if hours_24 {
        return format!("{:02}:{:02}", time.hour, time.minute);
    }
    let half = if time.hour < 12 { "AM" } else { "PM" };
    let hour = (time.hour + 11) % 12 + 1;
    format!("{hour}:{:02} {half}", time.minute)
}

fn relative(secs: i64, today: i64) -> Option<&'static str> {
    lang::open().near(day(secs) - today)
}

fn weekday(secs: i64) -> &'static str {
    lang::open().weekday(day(secs))
}

/// `today`, `yesterday` or `on March 4`, inside a sentence.
pub fn near(secs: i64) -> String {
    match relative(secs, today()) {
        Some(name) => name.to_lowercase(),
        None => format!("on {}", month_day(secs)),
    }
}

/// `Today`, or `Tuesday, March 4th`, for the line between two days.
pub fn divider(secs: i64, today: i64) -> String {
    if let Some(name) = relative(secs, today) {
        return name.to_owned();
    }
    let time = local(secs);
    let year = (today - day(secs) > 300).then_some(time.year);
    let lang = lang::open();
    let date = lang.date(time.month, time.day, year, false, true);
    lang.with_weekday(weekday(secs), &date)
}

/// `Today at 9:41 AM`, or `Mar 4 at 9:41 AM`.
pub fn short(secs: i64, hours_24: bool) -> String {
    let clock = clock(secs, hours_24);
    let day = relative(secs, today()).map_or_else(|| month_day(secs), str::to_owned);
    format!("{day}{}{clock}", lang::open().at)
}

/// `9:41 AM` for today, else `Yesterday`, else as [`stamp`].
pub fn compact(secs: i64, hours_24: bool) -> String {
    match relative(secs, today()) {
        _ if day(secs) == today() => clock(secs, hours_24),
        Some(name) => name.to_owned(),
        None => stamp(secs, hours_24),
    }
}

/// The same with the day as a number in a row: `Mar 4th at 9:41 AM`.
pub fn stamp(secs: i64, hours_24: bool) -> String {
    let day = relative(secs, today()).map_or_else(
        || {
            let time = local(secs);
            let year = (today() - day(secs) > 300).then_some(time.year);
            lang::open().date(time.month, time.day, year, true, true)
        },
        str::to_owned,
    );
    format!("{day}{}{}", lang::open().at, clock(secs, hours_24))
}

/// `Just now`, `5 minutes ago`, `Today at 9:41 AM`, `Sunday at 9:41 AM` or `Mar 4 at 9:41 AM`,
/// for the messages of a thread.
pub fn long(secs: i64, hours_24: bool) -> String {
    match Ts::now().secs() - secs {
        ..60 => return "Just now".to_owned(),
        60..3600 => return ago(secs),
        _ => {}
    }
    let clock = clock(secs, hours_24);
    let day = match today() - day(secs) {
        near @ ..2 => lang::open().near(-near).unwrap_or_default().to_owned(),
        2..7 => weekday(secs).to_owned(),
        _ => month_day(secs),
    };
    format!("{day}{}{clock}", lang::open().at)
}

/// Changes whenever [`long`] writes something else.
pub fn age(secs: i64) -> (i64, i64) {
    let minutes = (Ts::now().secs() - secs) / 60;
    (minutes.min(60), today())
}

/// `March 4, 2026`.
pub fn long_day(secs: i64) -> String {
    let time = local(secs);
    lang::open().date(time.month, time.day, Some(time.year), false, false)
}

/// `Mar 4`, with the year where it is another one.
pub fn month_day(secs: i64) -> String {
    let time = local(secs);
    let year = (today() - day(secs) > 300).then_some(time.year);
    lang::open().date(time.month, time.day, year, true, false)
}

/// `Tuesday, March 4th at 9:41:07 AM`, for a tooltip.
pub fn full(secs: i64, hours_24: bool) -> String {
    let time = local(secs);
    let clock = clock(secs, hours_24);
    let (hours, half) = clock.split_once(' ').unwrap_or((&clock, ""));
    let day = divider(secs, today());
    format!("{day}{}{hours}:{:02} {half}", lang::open().at, time.second)
        .trim_end()
        .to_owned()
}

/// `3 minutes ago`, for replies in the last month. Older ones get their date.
pub fn ago(secs: i64) -> String {
    let gone = (Ts::now().secs() - secs).max(0);
    let count = |count: i64, unit: &str| {
        let plural = if count == 1 { "" } else { "s" };
        format!("{count} {unit}{plural} ago")
    };
    match gone {
        0..60 => "just now".to_owned(),
        60..3600 => count(gone / 60, "minute"),
        3600..86_400 => count(gone / 3600, "hour"),
        86_400..2_592_000 => count(gone / 86_400, "day"),
        _ => month_day(secs),
    }
}

/// `20 minutes`, `1 hour` or `3 days`, rounded as Slack rounds the time to a to-do.
pub fn span(secs: i64) -> String {
    let secs = secs.abs();
    let rounded = |unit: i64| (secs + unit / 2) / unit;
    let (count, unit) = match secs {
        ..2700 => (rounded(60).max(1), "minute"),
        2700..5400 => (1, "hour"),
        5400..86_400 => (rounded(3600), "hour"),
        86_400..172_800 => (1, "day"),
        _ => (rounded(86_400), "day"),
    };
    crate::ui::count(count as usize, unit)
}

/// When the newest reply came. One reply needs no word for which one it was.
pub fn last_reply(secs: i64, count: u32, hours_24: bool) -> String {
    let only = count == 1;
    if day(secs) == today() {
        let start = if only { "Today" } else { "Last reply today" };
        format!("{start} at {}", clock(secs, hours_24))
    } else if only {
        ago(secs)
    } else {
        format!("Last reply {}", ago(secs))
    }
}

/// Fills in Slack's date format, such as `{date_short} at {time}`.
pub fn format(secs: i64, format: &str, hours_24: bool) -> String {
    let time = local(secs);
    let lang = lang::open();
    let date = |short, nth| lang.date(time.month, time.day, Some(time.year), short, nth);
    let mut out = String::with_capacity(format.len() + 16);
    let mut rest = format;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else {
            rest = &rest[open..];
            break;
        };
        let name = &after[..close];
        let pretty = name
            .ends_with("_pretty")
            .then(|| relative(secs, today()))
            .flatten();
        if let Some(day) = pretty {
            out.push_str(&if out.is_empty() {
                day.to_owned()
            } else {
                day.to_lowercase()
            });
        } else {
            match name.trim_end_matches("_pretty") {
                "date_num" => {
                    out.push_str(&format!("{}-{:02}-{:02}", time.year, time.month, time.day));
                }
                "date_slash" => {
                    out.push_str(&format!("{:02}/{:02}/{}", time.month, time.day, time.year));
                }
                "date" => out.push_str(&date(false, true)),
                "date_short" => out.push_str(&date(true, false)),
                "date_long" => {
                    out.push_str(&lang.with_weekday(weekday(secs), &date(false, true)));
                }
                "day_divider" => out.push_str(&divider(secs, today())),
                "time" => out.push_str(&clock(secs, hours_24)),
                "time_secs" => out.push_str(
                    full(secs, hours_24)
                        .rsplit_once(lang.at)
                        .map_or("", |(_, time)| time),
                ),
                "ago" => out.push_str(&ago(secs)),
                other => {
                    out.push('{');
                    out.push_str(other);
                    out.push('}');
                }
            }
        }
        rest = &after[close + 1..];
    }
    out.push_str(rest);
    out
}

/// `3:07`, for the length of a recording.
pub fn length(secs: f64) -> String {
    let secs = secs.max(0.0) as u64;
    if secs >= 3600 {
        return format!("{}:{:02}:{:02}", secs / 3600, secs / 60 % 60, secs % 60);
    }
    format!("{}:{:02}", secs / 60, secs % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_and_ordinals() {
        // 2024-01-01 was a Monday, whatever the offset of this computer at noon.
        let noon = 1_704_110_400 - i64::from(local(1_704_110_400).offset);
        assert_eq!(weekday(noon), "Monday");
        assert_eq!(divider(noon, day(noon) + 9), "Monday, January 1st");
        assert_eq!(divider(noon, day(noon) + 1), "Yesterday");
        assert_eq!(clock(noon, false), "12:00 PM");
        assert_eq!(clock(noon - 12 * 3600, false), "12:00 AM");
        assert_eq!(
            format(noon, "On {date_num} at {time} {x}", true),
            "On 2024-01-01 at 12:00 {x}"
        );
        assert_eq!(
            [1, 2, 3, 4, 11, 13, 21, 22].map(lang::ordinal).join(" "),
            "1st 2nd 3rd 4th 11th 13th 21st 22nd"
        );
    }
}
