//! When a workflow starts by itself, and how often it does so again.

use serde_json::{Value, json};

use crate::state::State;
use crate::times;

/// The days as Slack writes them.
pub const WEEK: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const DAY: i64 = 86_400;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Often {
    #[default]
    Once,
    Daily,
    Weekly,
    Weekdays,
    Monthly,
    Yearly,
    Custom,
}

impl Often {
    pub const ALL: [Self; 7] = [
        Self::Once,
        Self::Daily,
        Self::Weekly,
        Self::Weekdays,
        Self::Monthly,
        Self::Yearly,
        Self::Custom,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::Once => "once",
            Self::Daily => "daily",
            Self::Weekly => "weekly",
            Self::Weekdays => "weekdays",
            Self::Monthly => "monthly",
            Self::Yearly => "yearly",
            Self::Custom => "custom",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Unit {
    Hour,
    #[default]
    Day,
    Week,
    Month,
    Year,
}

impl Unit {
    pub const ALL: [Self; 5] = [Self::Hour, Self::Day, Self::Week, Self::Month, Self::Year];

    pub fn name(self) -> &'static str {
        match self {
            Self::Hour => "Hour",
            Self::Day => "Day",
            Self::Week => "Week",
            Self::Month => "Month",
            Self::Year => "Year",
        }
    }

    /// Slack's word for something that repeats by it.
    fn kind(self) -> &'static str {
        match self {
            Self::Hour => "hourly",
            Self::Day => "daily",
            Self::Week => "weekly",
            Self::Month => "monthly",
            Self::Year => "yearly",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ends {
    #[default]
    Never,
    /// The last day, counted from 1970.
    On(i64),
    /// After it ran this often.
    After(u32),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Schedule {
    /// The first day in its time zone, counted from 1970.
    pub day: i64,
    /// Minutes since midnight.
    pub minute: i64,
    pub zone: String,
    pub often: Often,
    pub every: u32,
    pub unit: Unit,
    /// Places in [`WEEK`].
    pub days: Vec<usize>,
    pub ends: Ends,
}

/// The place of a day in [`WEEK`].
fn weekday(day: i64) -> usize {
    // 1 January 1970 was a Thursday.
    (day + 4).rem_euclid(7) as usize
}

/// Which one of its weekday a day is in its month, from 1.
fn nth(day: i64) -> i64 {
    let (_, _, of_month) = times::date(day);
    i64::from(of_month - 1) / 7 + 1
}

/// How far a zone is ahead of UTC at a time, in seconds.
fn offset(zone: &str, secs: i64) -> i64 {
    let zone = tzdb::tz_by_name(zone);
    let local = zone.and_then(|zone| zone.find_local_time_type(secs).ok());
    local.map_or(0, |local| i64::from(local.ut_offset()))
}

/// The time at some minutes past midnight of a day in a zone.
fn at(zone: &str, day: i64, minute: i64) -> i64 {
    let local = day * DAY + minute * 60;
    let guess = local - offset(zone, local);
    local - offset(zone, guess)
}

fn iso(secs: i64) -> String {
    let (year, month, day) = times::date(secs.div_euclid(DAY));
    let of_day = secs.rem_euclid(DAY);
    let (hour, minute) = (of_day / 3600, of_day / 60 % 60);
    format!("{year}-{month:02}-{day:02}T{hour:02}:{minute:02}:00Z")
}

/// Reads `2026-12-23T15:00:00Z`, also with parts of a second or an offset.
fn from_iso(words: &str) -> Option<i64> {
    let part = |from: usize, to: usize| words.get(from..to)?.parse::<i64>().ok();
    let day = times::day(
        i32::try_from(part(0, 4)?).ok()?,
        u32::try_from(part(5, 7)?).ok()?,
        u32::try_from(part(8, 10)?).ok()?,
    );
    let (hour, minute) = (part(11, 13)?, part(14, 16)?);
    let rest = words.get(16..).unwrap_or_default();
    let ahead = rest.find(['+', '-']).and_then(|sign| {
        // `+05:30` or `+0530`.
        let zone = rest[sign + 1..].replace(':', "");
        let hours: i64 = zone.get(..2)?.parse().ok()?;
        let minutes: i64 = zone.get(2..4).unwrap_or("0").parse().ok()?;
        let ahead = hours * 60 + minutes;
        Some(if rest[sign..].starts_with('-') {
            -ahead
        } else {
            ahead
        })
    });
    Some(day * DAY + (hour * 60 + minute - ahead.unwrap_or(0)) * 60)
}

impl Schedule {
    /// What a new one starts with.
    pub fn tomorrow(today: i64, zone: &str) -> Self {
        Self {
            day: today + 1,
            minute: 7 * 60,
            zone: if zone.is_empty() { "Etc/UTC" } else { zone }.to_owned(),
            every: 1,
            days: vec![weekday(today + 1)],
            ..Self::default()
        }
    }

    pub fn read(value: &Value) -> Self {
        let zone = value["timezone"].as_str().unwrap_or("Etc/UTC");
        let local = |key: &str| {
            let secs = value[key].as_str().and_then(from_iso)?;
            Some(secs + offset(zone, secs))
        };
        let start = local("start_time").unwrap_or(0);
        let day = start.div_euclid(DAY);
        let how = &value["frequency"];
        let kind = how["type"].as_str().unwrap_or("once");
        let days = how["on_days"].as_array().into_iter().flatten();
        let mut days: Vec<usize> = days
            .filter_map(|day| WEEK.iter().position(|name| day == name))
            .collect();
        days.sort_unstable();
        let every = how["repeats_every"].as_u64().unwrap_or(1).max(1);
        let every = u32::try_from(every).unwrap_or(1);
        let ends = match (local("end_time"), value["occurrence_count"].as_u64()) {
            (Some(end), _) => Ends::On(end.div_euclid(DAY)),
            (None, Some(count)) => Ends::After(u32::try_from(count).unwrap_or(1)),
            _ => Ends::Never,
        };
        let unit = Unit::ALL.into_iter().find(|unit| unit.kind() == kind);
        let own = days.is_empty() || days == [weekday(day)];
        let plain = every == 1 && ends == Ends::Never;
        let often = match unit {
            None => Often::Once,
            Some(Unit::Day) if plain => Often::Daily,
            Some(Unit::Week) if plain && days == [1, 2, 3, 4, 5] => Often::Weekdays,
            Some(Unit::Week) if plain && own => Often::Weekly,
            Some(Unit::Month) if plain => Often::Monthly,
            Some(Unit::Year) if plain => Often::Yearly,
            Some(_) => Often::Custom,
        };
        Self {
            day,
            minute: start.rem_euclid(DAY) / 60,
            zone: zone.to_owned(),
            often,
            every,
            unit: unit.unwrap_or_default(),
            days: if days.is_empty() {
                vec![weekday(day)]
            } else {
                days
            },
            ends,
        }
    }

    pub fn write(&self) -> Value {
        let mut out = json!({
            "start_time": iso(at(&self.zone, self.day, self.minute)),
            "timezone": self.zone,
        });
        let unit = match self.often {
            Often::Once => return out,
            Often::Daily => Unit::Day,
            Often::Weekly | Often::Weekdays => Unit::Week,
            Often::Monthly => Unit::Month,
            Often::Yearly => Unit::Year,
            Often::Custom => self.unit,
        };
        let custom = self.often == Often::Custom;
        let every = if custom { self.every } else { 1 };
        let mut how = json!({"type": unit.kind(), "repeats_every": every});
        let names = |days: &[usize]| -> Value { days.iter().map(|day| WEEK[*day]).collect() };
        let own = [weekday(self.day)];
        match unit {
            Unit::Week => {
                how["on_days"] = match self.often {
                    Often::Weekdays => names(&[1, 2, 3, 4, 5]),
                    Often::Custom => names(&self.days),
                    _ => names(&own),
                };
            }
            Unit::Month => {
                how["on_days"] = names(&own);
                // Not every month has a fifth one.
                let nth = nth(self.day);
                how["on_week_num"] = json!(if nth > 4 { -1 } else { nth });
            }
            _ => {}
        }
        out["frequency"] = how;
        if custom {
            match self.ends {
                Ends::Never => {}
                Ends::On(day) => out["end_time"] = json!(iso(at(&self.zone, day, self.minute))),
                Ends::After(count) => out["occurrence_count"] = json!(count),
            }
        }
        out
    }

    /// What keeps it from being saved.
    pub fn wrong(&self, now: i64) -> Option<&'static str> {
        // One that repeats goes on from an old start.
        if self.often == Often::Once && at(&self.zone, self.day, self.minute) <= now {
            return Some(
                "Your workflow is scheduled to start in the past. Select a future time or date to continue.",
            );
        }
        if self.often != Often::Custom {
            return None;
        }
        match self.ends {
            _ if self.every == 0 => Some("Must be at least 1"),
            Ends::On(day) if day < self.day => Some("The end must come after the start."),
            Ends::After(0) => Some("Must be at least 1"),
            _ => None,
        }
    }

    /// `fourth Wednesday`, for the first day.
    fn which(&self) -> String {
        let nth = ["first", "second", "third", "fourth", "last"][nth(self.day) as usize - 1];
        format!("{nth} {}", WEEK[weekday(self.day)])
    }

    /// A choice in the menu, for this first day.
    pub fn label(&self, often: Often) -> String {
        match often {
            Often::Once => "Once".to_owned(),
            Often::Daily => "Daily".to_owned(),
            Often::Weekly => format!("Weekly on {}s", WEEK[weekday(self.day)]),
            Often::Weekdays => "Every weekday (Monday to Friday)".to_owned(),
            Often::Monthly => format!("Monthly on the {}", self.which()),
            Often::Yearly => format!("Annually on {}", times::month_day(self.day, false)),
            Often::Custom => "Custom".to_owned(),
        }
    }

    /// The whole plan, for the card.
    pub fn words(&self, s: &State) -> String {
        let day = match self.day - times::day_of(times::now()) {
            0 => "today".to_owned(),
            1 => "tomorrow".to_owned(),
            _ => times::day_name(self.day),
        };
        let time = times::clock(s, self.minute);
        let again = match self.often {
            Often::Once => return format!("Starts {day} at {time}"),
            Often::Daily => "daily".to_owned(),
            Often::Weekly => format!("weekly on {}", WEEK[weekday(self.day)]),
            Often::Weekdays => "every weekday".to_owned(),
            Often::Monthly => format!("monthly on the {}", self.which()),
            Often::Yearly => "annually".to_owned(),
            Often::Custom if self.ends == Ends::Never && self.unit != Unit::Week => {
                let unit = self.unit.name().to_lowercase();
                match self.every {
                    1 => format!("every {unit}"),
                    every => format!("every {every} {unit}s"),
                }
            }
            Often::Custom => "on a custom schedule".to_owned(),
        };
        format!("Starts {day} at {time} and repeats {again}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wednesday, 23 December 2026.
    fn plan() -> Schedule {
        Schedule::tomorrow(times::day(2026, 12, 22), "America/New_York")
    }

    #[test]
    fn the_time_is_in_its_zone() {
        let written = plan().write();
        assert_eq!(written["start_time"], "2026-12-23T12:00:00Z");
        assert!(written["frequency"].is_null());
        let summer = Schedule {
            day: times::day(2026, 7, 1),
            ..plan()
        };
        assert_eq!(summer.write()["start_time"], "2026-07-01T11:00:00Z");
        // It is already the next day in UTC.
        let late = Schedule {
            minute: 22 * 60 + 30,
            ..plan()
        };
        assert_eq!(late.write()["start_time"], "2026-12-24T03:30:00Z");
        assert_eq!(Schedule::read(&late.write()).day, late.day);
        let secs = from_iso("2026-12-23T12:00:00Z");
        assert_eq!(from_iso("2026-12-23T07:00:00.000-05:00"), secs);
        assert_eq!(from_iso("2026-12-23T17:30:00+0530"), secs);
    }

    #[test]
    fn each_way_reads_back() {
        for often in Often::ALL {
            let plan = Schedule { often, ..plan() };
            let back = Schedule::read(&plan.write());
            // A custom plan that says no more than a simple one is the simple one.
            let same = if often == Often::Custom {
                Often::Daily
            } else {
                often
            };
            assert_eq!(back.often, same);
            assert_eq!((back.day, back.minute), (plan.day, plan.minute));
        }
        let custom = Schedule {
            often: Often::Custom,
            every: 2,
            unit: Unit::Week,
            days: vec![1, 5],
            ends: Ends::On(times::day(2027, 3, 1)),
            ..plan()
        };
        assert_eq!(Schedule::read(&custom.write()), custom);
        let custom = Schedule {
            ends: Ends::After(3),
            ..custom
        };
        assert_eq!(Schedule::read(&custom.write()), custom);
    }

    #[test]
    fn the_choices_name_the_first_day() {
        let plan = plan();
        assert_eq!(plan.label(Often::Weekly), "Weekly on Wednesdays");
        assert_eq!(
            plan.label(Often::Monthly),
            "Monthly on the fourth Wednesday"
        );
        assert_eq!(plan.label(Often::Yearly), "Annually on December 23rd");
        let last = Schedule {
            day: times::day(2026, 12, 30),
            often: Often::Monthly,
            ..plan
        };
        assert_eq!(last.label(Often::Monthly), "Monthly on the last Wednesday");
        assert_eq!(last.write()["frequency"]["on_week_num"], -1);
    }

    #[test]
    fn a_plan_in_the_past_is_wrong() {
        let plan = plan();
        let start = at(&plan.zone, plan.day, plan.minute);
        assert!(plan.wrong(start).is_some());
        assert!(plan.wrong(start - 1).is_none());
        let daily = Schedule {
            often: Often::Daily,
            ..plan
        };
        assert!(daily.wrong(start).is_none());
    }
}
