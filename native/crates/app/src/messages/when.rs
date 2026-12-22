//! Times as Slack writes them.

use rune::LocalTime;
use taut_slack::Ts;

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS: [&str; 7] = [
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
];

pub fn local(secs: i64) -> LocalTime {
    LocalTime::at(secs * 1000)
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

fn ordinal(day: u32) -> String {
    let ending = match (day % 10, day % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{day}{ending}")
}

fn relative(secs: i64, today: i64) -> Option<&'static str> {
    match today - day(secs) {
        0 => Some("Today"),
        1 => Some("Yesterday"),
        -1 => Some("Tomorrow"),
        _ => None,
    }
}

fn weekday(secs: i64) -> &'static str {
    DAYS[day(secs).rem_euclid(7) as usize]
}

/// `Today`, or `Tuesday, March 4th`, for the line between two days.
pub fn divider(secs: i64, today: i64) -> String {
    if let Some(name) = relative(secs, today) {
        return name.to_owned();
    }
    let time = local(secs);
    let mut out = format!(
        "{}, {} {}",
        weekday(secs),
        MONTHS[time.month as usize - 1],
        ordinal(time.day)
    );
    if today - day(secs) > 300 {
        out.push_str(&format!(", {}", time.year));
    }
    out
}

/// `Today at 9:41 AM`, or `Mar 4 at 9:41 AM`.
pub fn short(secs: i64, hours_24: bool) -> String {
    let clock = clock(secs, hours_24);
    let day = relative(secs, today()).map_or_else(|| month_day(secs), str::to_owned);
    format!("{day} at {clock}")
}

/// `Yesterday at 9:41 AM`, `Sunday at 9:41 AM` or `Mar 4th at 9:41 AM`, and only the time for today.
pub fn long(secs: i64, hours_24: bool) -> String {
    let clock = clock(secs, hours_24);
    let day = match today() - day(secs) {
        0 => return clock,
        1 => "Yesterday".to_owned(),
        2..7 => weekday(secs).to_owned(),
        _ => month_day(secs),
    };
    format!("{day} at {clock}")
}

/// `March 4, 2026`.
pub fn long_day(secs: i64) -> String {
    let time = local(secs);
    let month = MONTHS[time.month as usize - 1];
    format!("{month} {}, {}", time.day, time.year)
}

/// `Mar 4`, with the year where it is another one.
pub fn month_day(secs: i64) -> String {
    let time = local(secs);
    let month = &MONTHS[time.month as usize - 1][..3];
    if today() - day(secs) > 300 {
        return format!("{month} {}, {}", time.day, time.year);
    }
    format!("{month} {}", time.day)
}

/// `Tuesday, March 4th at 9:41:07 AM`, for a tooltip.
pub fn full(secs: i64, hours_24: bool) -> String {
    let time = local(secs);
    let clock = clock(secs, hours_24);
    let (hours, half) = clock.split_once(' ').unwrap_or((&clock, ""));
    let day = divider(secs, today());
    format!("{day} at {hours}:{:02} {half}", time.second)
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
    let month = MONTHS[time.month as usize - 1];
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
                "date" => {
                    out.push_str(&format!("{month} {}, {}", ordinal(time.day), time.year));
                }
                "date_short" => {
                    out.push_str(&format!("{} {}, {}", &month[..3], time.day, time.year));
                }
                "date_long" => out.push_str(&format!(
                    "{}, {month} {}, {}",
                    weekday(secs),
                    ordinal(time.day),
                    time.year
                )),
                "day_divider" => out.push_str(&divider(secs, today())),
                "time" => out.push_str(&clock(secs, hours_24)),
                "time_secs" => out.push_str(
                    full(secs, hours_24)
                        .rsplit_once(" at ")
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
            [1, 2, 3, 4, 11, 13, 21, 22].map(ordinal).join(" "),
            "1st 2nd 3rd 4th 11th 13th 21st 22nd"
        );
    }
}
