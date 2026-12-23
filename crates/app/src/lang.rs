//! Dates in the language of Slack's setting. Every other text of Ruck is English.

use std::cell::Cell;

/// What stands where in a date.
#[derive(Clone, Copy, PartialEq)]
enum Order {
    /// `March 4th, 2026`
    MonthDay,
    /// `4 March 2026`, with the word between day, month and year.
    DayMonth(&'static str, &'static str),
    /// `2026年3月4日`
    YearMonth([&'static str; 3]),
}

pub struct Lang {
    code: &'static str,
    /// Separated by spaces. Empty where months are numbers.
    months: &'static str,
    short: &'static str,
    /// From Thursday on, because 1 January 1970 was one.
    days: [&'static str; 7],
    /// Yesterday, today and tomorrow.
    near: [&'static str; 3],
    /// What stands between a day and a time.
    pub at: &'static str,
    order: Order,
}

const ENGLISH: &str =
    "January February March April May June July August September October November December";
const ENGLISH_SHORT: &str = "Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec";
const ENGLISH_DAYS: [&str; 7] = [
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
];
const SPANISH: Lang = Lang {
    code: "es-ES",
    months: "enero febrero marzo abril mayo junio julio agosto septiembre octubre noviembre diciembre",
    short: "ene feb mar abr may jun jul ago sept oct nov dic",
    days: [
        "jueves",
        "viernes",
        "sábado",
        "domingo",
        "lunes",
        "martes",
        "miércoles",
    ],
    near: ["ayer", "hoy", "mañana"],
    at: " a las ",
    order: Order::DayMonth(" de ", " de "),
};

const LANGS: [Lang; 12] = [
    Lang {
        code: "en-US",
        months: ENGLISH,
        short: ENGLISH_SHORT,
        days: ENGLISH_DAYS,
        near: ["Yesterday", "Today", "Tomorrow"],
        at: " at ",
        order: Order::MonthDay,
    },
    Lang {
        code: "en-GB",
        months: ENGLISH,
        short: ENGLISH_SHORT,
        days: ENGLISH_DAYS,
        near: ["Yesterday", "Today", "Tomorrow"],
        at: " at ",
        order: Order::DayMonth(" ", " "),
    },
    Lang {
        code: "de-DE",
        months: "Januar Februar März April Mai Juni Juli August September Oktober November Dezember",
        short: "Jan. Feb. März Apr. Mai Juni Juli Aug. Sept. Okt. Nov. Dez.",
        days: [
            "Donnerstag",
            "Freitag",
            "Samstag",
            "Sonntag",
            "Montag",
            "Dienstag",
            "Mittwoch",
        ],
        near: ["Gestern", "Heute", "Morgen"],
        at: " um ",
        order: Order::DayMonth(". ", " "),
    },
    SPANISH,
    Lang {
        code: "es-LA",
        ..SPANISH
    },
    Lang {
        code: "fr-FR",
        months: "janvier février mars avril mai juin juillet août septembre octobre novembre décembre",
        short: "janv. févr. mars avr. mai juin juil. août sept. oct. nov. déc.",
        days: [
            "jeudi", "vendredi", "samedi", "dimanche", "lundi", "mardi", "mercredi",
        ],
        near: ["Hier", "Aujourd’hui", "Demain"],
        at: " à ",
        order: Order::DayMonth(" ", " "),
    },
    Lang {
        code: "it-IT",
        months: "gennaio febbraio marzo aprile maggio giugno luglio agosto settembre ottobre novembre dicembre",
        short: "gen feb mar apr mag giu lug ago set ott nov dic",
        days: [
            "giovedì",
            "venerdì",
            "sabato",
            "domenica",
            "lunedì",
            "martedì",
            "mercoledì",
        ],
        near: ["Ieri", "Oggi", "Domani"],
        at: " alle ",
        order: Order::DayMonth(" ", " "),
    },
    Lang {
        code: "pt-BR",
        months: "janeiro fevereiro março abril maio junho julho agosto setembro outubro novembro dezembro",
        short: "jan. fev. mar. abr. mai. jun. jul. ago. set. out. nov. dez.",
        days: [
            "quinta-feira",
            "sexta-feira",
            "sábado",
            "domingo",
            "segunda-feira",
            "terça-feira",
            "quarta-feira",
        ],
        near: ["Ontem", "Hoje", "Amanhã"],
        at: " às ",
        order: Order::DayMonth(" de ", " de "),
    },
    Lang {
        code: "ja-JP",
        months: "",
        short: "",
        days: [
            "木曜日",
            "金曜日",
            "土曜日",
            "日曜日",
            "月曜日",
            "火曜日",
            "水曜日",
        ],
        near: ["昨日", "今日", "明日"],
        at: " ",
        order: Order::YearMonth(["年", "月", "日"]),
    },
    Lang {
        code: "zh-CN",
        months: "",
        short: "",
        days: [
            "星期四",
            "星期五",
            "星期六",
            "星期日",
            "星期一",
            "星期二",
            "星期三",
        ],
        near: ["昨天", "今天", "明天"],
        at: " ",
        order: Order::YearMonth(["年", "月", "日"]),
    },
    Lang {
        code: "zh-TW",
        months: "",
        short: "",
        days: [
            "星期四",
            "星期五",
            "星期六",
            "星期日",
            "星期一",
            "星期二",
            "星期三",
        ],
        near: ["昨天", "今天", "明天"],
        at: " ",
        order: Order::YearMonth(["年", "月", "日"]),
    },
    Lang {
        code: "ko-KR",
        months: "",
        short: "",
        days: [
            "목요일",
            "금요일",
            "토요일",
            "일요일",
            "월요일",
            "화요일",
            "수요일",
        ],
        near: ["어제", "오늘", "내일"],
        at: " ",
        order: Order::YearMonth(["년 ", "월 ", "일"]),
    },
];

thread_local! {
    static OPEN: Cell<usize> = const { Cell::new(0) };
}

/// Changes the language of dates. Returns whether it was another one.
pub fn set(code: &str) -> bool {
    let at = LANGS.iter().position(|lang| lang.code == code);
    let at = at.unwrap_or(0);
    OPEN.replace(at) != at
}

/// A number for the language, for what remembers how it drew a date.
pub fn version() -> usize {
    OPEN.get()
}

pub fn open() -> &'static Lang {
    &LANGS[OPEN.get()]
}

impl Lang {
    /// The name of a day, counted from 1970.
    pub fn weekday(&self, day: i64) -> &'static str {
        self.days[day.rem_euclid(7) as usize]
    }

    /// `Today` and its neighbours, where 1 is tomorrow.
    pub fn near(&self, ahead: i64) -> Option<&'static str> {
        let at = usize::try_from(ahead + 1).ok()?;
        self.near.get(at).copied()
    }

    /// The name of a month from 1 to 12.
    pub fn month(&self, month: u32) -> String {
        match self.order {
            Order::YearMonth([_, unit, _]) => format!("{month}{}", unit.trim_end()),
            _ => pick(self.months, month).to_owned(),
        }
    }

    /// `March 4th, 2026`, or `Mar 4`. Only English of the United States has `4th`.
    pub fn date(&self, month: u32, day: u32, year: Option<i32>, short: bool, nth: bool) -> String {
        let names = if short { self.short } else { self.months };
        match self.order {
            Order::MonthDay => {
                let name = pick(names, month);
                let day = if nth { ordinal(day) } else { day.to_string() };
                match year {
                    Some(year) => format!("{name} {day}, {year}"),
                    None => format!("{name} {day}"),
                }
            }
            Order::DayMonth(first, second) => {
                let name = pick(names, month);
                let (first, second) = match first {
                    " de " if short => (" ", " "),
                    first => (first, second),
                };
                match year {
                    Some(year) => format!("{day}{first}{name}{second}{year}"),
                    None => format!("{day}{first}{name}"),
                }
            }
            Order::YearMonth([y, m, d]) => match year {
                Some(year) => format!("{year}{y}{month}{m}{day}{d}"),
                None => format!("{month}{m}{day}{d}"),
            },
        }
    }

    /// `Tuesday, March 4th`.
    pub fn with_weekday(&self, weekday: &str, date: &str) -> String {
        match self.order {
            Order::YearMonth(_) => format!("{date} {weekday}"),
            _ => format!("{weekday}, {date}"),
        }
    }
}

fn pick(names: &'static str, month: u32) -> &'static str {
    let at = month.saturating_sub(1) as usize;
    names.split(' ').nth(at).unwrap_or_default()
}

pub fn ordinal(day: u32) -> String {
    let ending = match (day % 10, day % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{day}{ending}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_language_has_its_own_order() {
        let date = |code: &str, short| {
            let lang = LANGS.iter().find(|lang| lang.code == code).unwrap();
            lang.date(3, 4, Some(2026), short, true)
        };
        assert_eq!(date("en-US", false), "March 4th, 2026");
        assert_eq!(date("en-GB", false), "4 March 2026");
        assert_eq!(date("de-DE", false), "4. März 2026");
        assert_eq!(date("es-LA", false), "4 de marzo de 2026");
        assert_eq!(date("es-LA", true), "4 mar 2026");
        assert_eq!(date("ja-JP", true), "2026年3月4日");
        assert_eq!(date("ko-KR", false), "2026년 3월 4일");
        for lang in &LANGS {
            for month in 1..=12 {
                assert!(!lang.month(month).is_empty(), "{} {month}", lang.code);
                assert!(!lang.date(month, 1, None, true, false).contains("  "));
            }
        }
    }
}
