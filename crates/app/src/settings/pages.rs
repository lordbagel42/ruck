//! What each page of the Preferences dialog has, in Slack's order and with Slack's words.

use rune::{Cursor, Cx, El, Key, PayloadHoverPhase, Tx, col, el, row, text};

use super::{
    Check, Choice, Part, Setting, accounts, appearance, check, devices, explained, field, holds,
    inverse, option, parts, plugins, radio, report, select, set, small, verbosity, words,
};
use crate::icons::Icon;
use crate::messages::when;
use crate::sounds::{self, Sound};
use crate::state::{State, Tab};
use crate::ui::{self, Look};
use crate::{composer, desktop, downloads, simple, theme};

pub struct Page {
    pub title: &'static str,
    pub icon: Icon,
    pub view: fn(&State, &mut Cx<State>) -> Vec<El>,
}

pub const PAGES: &[Page] = &[
    Page {
        title: "Notifications",
        icon: Icon::Bell,
        view: |s, cx| parts(s, cx, NOTIFICATIONS),
    },
    Page {
        title: "VIP",
        icon: Icon::Vip,
        view: |s, cx| parts(s, cx, VIP),
    },
    Page {
        title: "Navigation",
        icon: Icon::Rail,
        view: |s, cx| parts(s, cx, NAVIGATION),
    },
    Page {
        title: "Home",
        icon: Icon::Home,
        view: |s, cx| parts(s, cx, HOME),
    },
    Page {
        title: "Appearance",
        icon: Icon::Brush,
        view: appearance::view,
    },
    Page {
        title: "Messages & media",
        icon: Icon::Message,
        view: |s, cx| parts(s, cx, MESSAGES),
    },
    Page {
        title: "Language & region",
        icon: Icon::Globe,
        view: |s, cx| parts(s, cx, LANGUAGE),
    },
    Page {
        title: "Accessibility",
        icon: Icon::Laptop,
        view: |s, cx| parts(s, cx, ACCESSIBILITY),
    },
    Page {
        title: "Mark as read",
        icon: Icon::CheckCircle,
        view: |s, cx| parts(s, cx, MARK_AS_READ),
    },
    Page {
        title: "Audio & video",
        icon: Icon::Video,
        view: |s, cx| parts(s, cx, AUDIO),
    },
    Page {
        title: "Connected accounts",
        icon: Icon::Plug,
        view: |s, cx| parts(s, cx, ACCOUNTS),
    },
    Page {
        title: "Privacy & visibility",
        icon: Icon::Lock,
        view: |s, cx| parts(s, cx, PRIVACY),
    },
    Page {
        title: "Advanced",
        icon: Icon::Gear,
        view: |s, cx| parts(s, cx, ADVANCED),
    },
    Page {
        title: "Ruck",
        icon: Icon::Puzzle,
        view: plugins::view,
    },
];

// ---- Notifications ----

const NOTIFICATIONS: &[Part] = &[
    Part::Help(
        "About notifications",
        "https://slack.com/help/articles/201355156",
    ),
    Part::Title("Messaging defaults"),
    Part::Text(
        "~Tell us what you’d generally like to be notified about. You can also set specific rules for specific conversations.~",
    ),
    Part::Gap(10.0),
    Part::Head("How to notify you"),
    Part::Text("~These appear as a banner on your desktop or mobile device.~"),
    check("global_desktop_push_enabled", true, "Desktop notifications"),
    Part::Own(mobile),
    Part::Gap(16.0),
    Part::Head("What to notify you about"),
    Part::Own(what_to_notify),
    Part::Gap(20.0),
    Part::Head("Also notify you about:"),
    check("threads_everything", true, "Thread replies"),
    check(
        "priority_dnd_override",
        false,
        "Messages from VIPs, even if notifications are paused",
    ),
    check("huddles_allow_smart_notif", false, "New huddles"),
    check(
        "activity_include_threads_in_badge_count",
        false,
        "Include thread replies in badge counts on Activity",
    ),
    Part::Own(mobile_overrides),
    Part::Gap(16.0),
    Part::Head("Channel keywords"),
    Part::Text(
        "~These act like mentions but can be set for topics that are important to you.~ [Learn more.](https://slack.com/help/articles/201355156)",
    ),
    Part::Own(|s, _| {
        let words = s.store().pref_text("global_keywords").to_owned();
        let save = |s: &mut State, text: String, _: &mut Tx| set(s, "global_keywords", &text);
        field(s, "keywords", "Channel keywords", "", &words, 4.0, save)
    }),
    Part::Gap(4.0),
    Part::Note("Use commas to separate each keyword. Keywords are not case sensitive."),
    Part::Line,
    Part::Title("Notification schedule"),
    Part::Gap(6.0),
    Part::Head("Allow notifications:"),
    Part::Own(schedule),
    Part::Gap(18.0),
    Part::Head("Set a default time for reminder notifications:"),
    Part::Own(|s, _| {
        let now = s.store().pref_text("reminder_notification_time").to_owned();
        let label = if now.is_empty() {
            "Time".into()
        } else {
            clock(s, &now)
        };
        let items = HOURS.iter().map(|time| {
            let set = move |s: &mut State, _: &mut Tx| set(s, "reminder_notification_time", time);
            (clock(s, time), now == *time, set)
        });
        select("reminder_notification_time", 200.0, &label, items.collect())
    }),
    Part::Gap(6.0),
    Part::Note(
        "Reminders you set for a specific day (like “tomorrow”) will be sent at the time you select.",
    ),
    Part::Gap(16.0),
    Part::Head("When you’re not active on desktop…"),
    Part::Text("Send notifications to my *mobile devices*:"),
    Part::Select(
        "push_idle_wait",
        "0",
        523.0,
        &[
            Choice("-1", "Immediately, even if I’m active", ""),
            Choice("0", "As soon as I’m inactive", ""),
            Choice("1", "After I’ve been inactive for 1 minute", ""),
            Choice("2", "After I’ve been inactive for 2 minutes", ""),
            Choice("5", "After I’ve been inactive for 5 minutes", ""),
            Choice("10", "After I’ve been inactive for 10 minutes", ""),
            Choice("15", "After I’ve been inactive for 15 minutes", ""),
            Choice("20", "After I’ve been inactive for 20 minutes", ""),
            Choice("30", "After I’ve been inactive for 30 minutes", ""),
        ],
    ),
    Part::Gap(18.0),
    check(
        "inactive_user_summary_notification",
        false,
        "If I’m not active for more than 2 weeks, send me a mobile notification, summarizing activity I’ve missed",
    ),
    Part::Gap(16.0),
    Part::Text(
        "Set email notifications, including for when you’re not active on desktop, in your account settings",
    ),
    Part::Own(|s, _| {
        let domain = s.store().team.domain.clone();
        ui::button("email-settings", "Set Email Notifications", Look::Plain)
            .w_fit()
            .gap(8.0)
            .child(Icon::External.el(16.0, theme::text()))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let page = format!("https://{domain}.slack.com/account/notifications");
                s.open_url(&page, tx);
            })
    }),
    Part::Line,
    Part::Title("Sounds & appearance"),
    Part::Gap(8.0),
    Part::Own(|_, _| {
        ui::small_button("show-example", "Show an Example", Look::Plain)
            .w_fit()
            .on_press(|s: &mut State, tx: &mut Tx| crate::notify::example(s, tx))
    }),
    Part::Gap(14.0),
    Part::Own(|_, _| {
        let help = "Turn them off here to keep them on for your other computers.";
        small(help)
    }),
    Part::Check(Check {
        setting: Setting::App(|p| p.notifications, |p, on| p.notifications = on),
        label: "Show notifications on this computer",
        note: "",
        default: true,
        indent: false,
    }),
    inverse(
        "no_text_in_notifications",
        "Include a preview of the message in each notification ~(disable this for extra privacy)~",
        "",
    ),
    check("mute_sounds", false, "Mute all messaging sounds from Slack"),
    Part::Gap(4.0),
    Part::Text("Notification sound (messages)"),
    Part::Own(|s, _| sound_select(s, "desktop_sound", false)),
    Part::Gap(4.0),
    Part::Text("Notification sound (VIP messages only)"),
    Part::Own(vip_sound),
    Part::Gap(4.0),
    Part::Text("Notification sound (sending a message)"),
    Part::Own(|s, _| sound_select(s, "a11y_play_sound_for_sent_dm_choice", false)),
    Part::Gap(4.0),
    Part::Text("Notification sound (receiving a message while in the conversation)"),
    Part::Own(|s, _| sound_select(s, "a11y_play_sound_for_incoming_dm_choice", false)),
    Part::Gap(8.0),
    check(
        "mute_huddle_sounds",
        false,
        "Mute all huddle sounds from Slack",
    ),
    Part::Gap(8.0),
    Part::Text("Notification sound (huddles)"),
    Part::Own(|s, _| sound_select(s, sounds::CALL, false)),
];

/// Plays each sound that the user picks.
fn sound_select(s: &State, setting: &'static str, off: bool) -> El {
    let now = sounds::chosen(s, setting);
    let pick = |value: &'static str| {
        move |s: &mut State, _: &mut Tx| {
            set(s, setting, value);
            if let Some(sound) = Sound::find(value) {
                sounds::play(s, sound);
            }
        }
    };
    let mut items = vec![("None".to_owned(), now.is_none(), pick(""))];
    // The last one is only for huddles.
    let count = if setting == sounds::CALL { 14 } else { 13 };
    items.extend(sounds::SOUNDS.iter().take(count).map(|sound| {
        let on = now.is_some_and(|now| now.value == sound.value);
        (sound.name.to_owned(), on, pick(sound.value))
    }));
    let field = select(setting, 225.0, now.map_or("None", |now| now.name), items);
    if off {
        field.disabled(true).opacity(0.5)
    } else {
        field
    }
}

fn vip_sound(s: &State, _: &mut Cx<State>) -> El {
    let nobody = vips(s).is_empty();
    let hint = nobody.then(|| small("[Add to your VIP list](VIP) to enable sound"));
    let field = sound_select(s, "priority_desktop_sound", nobody);
    col().w_full().gap(4.0).children(hint).child(field)
}

/// What the notifications of the desktop, or those of the phone, are about.
fn rule(s: &State, name: &str) -> &'static str {
    let store = s.store();
    match store.pref_text(name) {
        "everything" => "everything",
        "nothing" => "nothing",
        _ => "mentions_dms",
    }
}

/// Whether the phone has a rule of its own. It has none without notifications.
fn overrides(s: &State) -> bool {
    let phone = rule(s, "global_mobile");
    let differs = phone != rule(s, "global_desktop");
    phone != "nothing" && s.settings.overrides.unwrap_or(differs)
}

fn mobile(s: &State, _: &mut Cx<State>) -> El {
    let on = rule(s, "global_mobile") != "nothing";
    option(
        "mobile-notifications",
        "Mobile notifications",
        "",
        on,
        false,
    )
    .on_press(move |s: &mut State, _: &mut Tx| {
        let next = if on {
            "nothing"
        } else {
            rule(s, "global_desktop")
        };
        s.settings.overrides = on.then_some(false);
        set(s, "global_mobile", next);
    })
}

/// A menu for what the notifications of the desktop or of the phone are about.
fn rule_select(s: &State, name: &'static str) -> El {
    let now = rule(s, name);
    let items = [
        ("everything", "Everything"),
        ("mentions_dms", "Mentions and direct messages"),
    ];
    let label = items[usize::from(now != "everything")].1;
    let items = items.map(|(value, label)| {
        let set = move |s: &mut State, _: &mut Tx| {
            // The two devices have one rule until the user asks for two.
            let both =
                name == "global_desktop" && rule(s, "global_mobile") != "nothing" && !overrides(s);
            if both {
                set(s, "global_mobile", value);
            }
            set(s, name, value);
        };
        (label.to_owned(), now == value, set)
    });
    select(name, 300.0, label, items.into())
}

fn what_to_notify(s: &State, _: &mut Cx<State>) -> El {
    rule_select(s, "global_desktop")
}

fn mobile_overrides(s: &State, _: &mut Cx<State>) -> El {
    const LABEL: &str = "Set up mobile overrides";
    let on = overrides(s);
    if rule(s, "global_mobile") == "nothing" {
        return super::option_off("mobile-overrides", LABEL, false);
    }
    let check = option("mobile-overrides", LABEL, "", on, false).on_press(
        move |s: &mut State, _: &mut Tx| {
            s.settings.overrides = Some(!on);
            if on {
                set(s, "global_mobile", rule(s, "global_desktop"));
            }
        },
    );
    let own = on.then(|| rule_select(s, "global_mobile").ml(24.0));
    col().w_full().child(check).children(own)
}

/// Slack writes the end of the day as its last minute.
const MIDNIGHT: u32 = 23 * 60 + 59;

/// Each half hour of a day, as Slack writes them.
const HOURS: [&str; 48] = [
    "00:00", "00:30", "01:00", "01:30", "02:00", "02:30", "03:00", "03:30", "04:00", "04:30",
    "05:00", "05:30", "06:00", "06:30", "07:00", "07:30", "08:00", "08:30", "09:00", "09:30",
    "10:00", "10:30", "11:00", "11:30", "12:00", "12:30", "13:00", "13:30", "14:00", "14:30",
    "15:00", "15:30", "16:00", "16:30", "17:00", "17:30", "18:00", "18:30", "19:00", "19:30",
    "20:00", "20:30", "21:00", "21:30", "22:00", "22:30", "23:00", "23:30",
];

fn clock(s: &State, time: &str) -> String {
    let minutes = crate::notify::minutes(time).unwrap_or(0);
    if minutes == MIDNIGHT {
        return "Midnight".to_owned();
    }
    let (hour, minute) = (minutes / 60, minutes % 60);
    if s.store().prefs.hours_24 {
        format!("{hour:02}:{minute:02}")
    } else {
        let half = if hour < 12 { "AM" } else { "PM" };
        format!("{}:{minute:02} {half}", (hour + 11) % 12 + 1)
    }
}

/// The days of a schedule of its own: Slack's names for whether the day is quiet, when
/// notifications start and when they end.
pub const DAYS: [(&str, [&str; 3]); 7] = [
    (
        "Monday",
        [
            "dnd_enabled_monday",
            "dnd_before_monday",
            "dnd_after_monday",
        ],
    ),
    (
        "Tuesday",
        [
            "dnd_enabled_tuesday",
            "dnd_before_tuesday",
            "dnd_after_tuesday",
        ],
    ),
    (
        "Wednesday",
        [
            "dnd_enabled_wednesday",
            "dnd_before_wednesday",
            "dnd_after_wednesday",
        ],
    ),
    (
        "Thursday",
        [
            "dnd_enabled_thursday",
            "dnd_before_thursday",
            "dnd_after_thursday",
        ],
    ),
    (
        "Friday",
        [
            "dnd_enabled_friday",
            "dnd_before_friday",
            "dnd_after_friday",
        ],
    ),
    (
        "Saturday",
        [
            "dnd_enabled_saturday",
            "dnd_before_saturday",
            "dnd_after_saturday",
        ],
    ),
    (
        "Sunday",
        [
            "dnd_enabled_sunday",
            "dnd_before_sunday",
            "dnd_after_sunday",
        ],
    ),
];

/// The two menus for when notifications start and end. `None` as a start is a quiet day.
fn hours(
    s: &State,
    key: &str,
    (from, to): (Option<&str>, &str),
    offers_none: bool,
    change: impl Fn(&mut State, Option<&str>, &str) + Clone + 'static,
) -> El {
    let same = |a: &str, b: &str| crate::notify::minutes(a) == crate::notify::minutes(b);
    let none = offers_none.then_some(None);
    let starts = none.into_iter().chain(HOURS.iter().copied().map(Some));
    let starts = starts.map(|time| {
        let (change, to) = (change.clone(), to.to_owned());
        let label = time.map_or("None".to_owned(), |time| clock(s, time));
        let on = match (time, from) {
            (Some(time), Some(from)) => same(time, from),
            (time, from) => time.is_none() && from.is_none(),
        };
        let set = move |s: &mut State, _: &mut Tx| change(s, time, &to);
        (label, on, set)
    });
    let start = from.map_or("None".to_owned(), |from| clock(s, from));
    let start = select(&format!("{key}_from"), 130.0, &start, starts.collect());
    let line = row().gap(8.0).center_y().child(start);
    let Some(from) = from else { return line };
    let ends = HOURS[1..].iter().chain(&["23:59"]).map(|time| {
        let (change, from) = (change.clone(), from.to_owned());
        let set = move |s: &mut State, _: &mut Tx| change(s, Some(&from), time);
        (clock(s, time), same(to, time), set)
    });
    let end = select(&format!("{key}_to"), 130.0, &clock(s, to), ends.collect());
    line.child(text("to").font(theme::BODY).color(theme::text()))
        .child(end)
}

/// Slack saves the quiet hours: from `dnd_start_hour` to `dnd_end_hour`. The page shows the others.
fn schedule(s: &State, _: &mut Cx<State>) -> El {
    const CHOICES: [(&str, &str); 3] = [
        ("every_day", "Every day"),
        ("weekdays", "Weekdays"),
        ("custom", "Custom"),
    ];
    let time = |name: &str, default: &str| match s.store().pref_text(name) {
        "" => default.to_owned(),
        time => time.to_owned(),
    };
    let on = s.store().pref_on("dnd_enabled", false);
    let now = time("dnd_days", "every_day");
    let days = CHOICES.map(|(value, name)| {
        let set = move |s: &mut State, _: &mut Tx| set(s, "dnd_days", value);
        (name.to_owned(), now == value, set)
    });
    let day = CHOICES.iter().find(|(value, _)| *value == now);
    let day = day.unwrap_or(&CHOICES[0]).1;
    let first = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(select("dnd_days", 160.0, day, days.into()).mr(8.0));
    if now == "custom" {
        let rows = DAYS.map(|(day, names)| day_hours(s, day, names, &time));
        return col().w_full().gap(12.0).child(first).children(rows);
    }
    let (from, to) = if on {
        (
            time("dnd_end_hour", "08:00"),
            time("dnd_start_hour", "22:00"),
        )
    } else {
        ("00:00".to_owned(), "23:59".to_owned())
    };
    let change = |s: &mut State, from: Option<&str>, to: &str| {
        let from = from.unwrap_or("00:00");
        set(s, "dnd_end_hour", from);
        set(s, "dnd_start_hour", to);
        let quiet = from != "00:00" || to != "23:59";
        set(s, "dnd_enabled", if quiet { "true" } else { "false" });
    };
    let first = first.child(hours(s, "dnd", (Some(&from), &to), false, change));
    let note = "You won’t receive notifications on Saturday or Sunday.";
    col()
        .w_full()
        .gap(8.0)
        .child(first)
        .children((now == "weekdays").then(|| small(note)))
}

fn day_hours(
    s: &State,
    day: &str,
    names: [&'static str; 3],
    time: &impl Fn(&str, &str) -> String,
) -> El {
    let [state, before, after] = names;
    let kind = time(state, "disabled");
    let (from, to) = match kind.as_str() {
        "partial" => (time(before, "08:00"), time(after, "22:00")),
        _ => ("00:00".to_owned(), "23:59".to_owned()),
    };
    // One day has to stay open.
    let quiet = DAYS
        .iter()
        .filter(|(_, [name, ..])| time(name, "") == "all_day");
    let offers_none = kind == "all_day" || quiet.count() < 6;
    let change = move |s: &mut State, from: Option<&str>, to: &str| {
        match from {
            Some(from) => {
                set(s, before, from);
                set(s, after, to);
                set(s, state, "partial");
            }
            None => set(s, state, "all_day"),
        }
        set(s, "dnd_enabled", "true");
    };
    let from = (kind != "all_day").then_some(&*from);
    row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            text(day.to_owned())
                .font(theme::BODY)
                .color(theme::text())
                .w(168.0),
        )
        .child(hours(s, state, (from, &to), offers_none, change))
}

// ---- VIP ----

const VIP: &[Part] = &[
    Part::Head("VIP Notifications"),
    Part::Gap(12.0),
    explained(
        "priority_dnd_override",
        false,
        "Always allow notifications from VIPs",
        "Still get message notifications from your VIPs, even when general notifications are paused",
    ),
    Part::Gap(8.0),
    Part::Text(
        "Change the sound for VIP notifications from [your notification sound settings](Notifications)",
    ),
    Part::Line,
    Part::Head("VIP List"),
    Part::Gap(10.0),
    Part::Text(
        "Decide who or what you want prioritized at the top of your Home, DMs and Activity.",
    ),
    Part::Gap(8.0),
    Part::Own(vip_list),
];

fn vips(s: &State) -> Vec<String> {
    let store = s.store();
    let ids = store.pref_text("vip_users").split(',');
    ids.filter(|id| !id.is_empty()).map(str::to_owned).collect()
}

fn vip_list(s: &State, _: &mut Cx<State>) -> El {
    let people = vips(s);
    let edit = super::field_text(s, "vip", "");
    let query = edit.text.trim().to_owned();
    let hint = "Search to add people, apps and workflows";
    let search = ui::search_field(&edit, "vip", hint, |s| {
        s.settings.fields.entry("vip".to_owned()).or_default()
    });
    let mut found = Vec::new();
    if !query.is_empty() {
        let ids = s.store().find_users(&query, 5, &Default::default());
        found.extend(
            ids.into_iter()
                .filter(|id| !people.contains(&id.to_string())),
        );
    }
    let person = |id: &str, action: &'static str, add: bool| {
        let user = s.store().user(id).cloned();
        let owner = id.to_owned();
        row()
            .key(format!("vip-{id}"))
            .w_full()
            .h(44.0)
            .gap(10.0)
            .center_y()
            .child(ui::avatar(&s.pictures, user.as_deref(), 32.0))
            .child(
                text(s.user_name(id).to_string())
                    .font(theme::BODY_BOLD)
                    .color(theme::text())
                    .grow(1.0)
                    .shrink()
                    .truncate(),
            )
            .child(
                ui::small_button(format!("vip-{action}-{id}"), action, Look::Plain).on_press(
                    move |s: &mut State| {
                        let mut people = vips(s);
                        people.retain(|known| *known != owner);
                        if add {
                            people.push(owner.clone());
                            s.settings.fields.remove("vip");
                        }
                        set(s, "vip_users", &people.join(","));
                    },
                ),
            )
    };
    let list = col()
        .w_full()
        .child(search)
        .children(found.iter().map(|id| person(id, "Add", true)))
        .child(
            text("Added to your VIP list")
                .font(theme::LABEL_BOLD)
                .color(theme::text())
                .pt(24.0)
                .pb(8.0),
        );
    if people.is_empty() {
        let none = text("No VIPs added yet")
            .font(theme::BODY)
            .color(theme::text());
        return list.child(row().w_full().justify_center().pt(16.0).child(none));
    }
    list.children(people.iter().map(|id| person(id, "Remove", false)))
}

// ---- Navigation ----

const NAVIGATION: &[Part] = &[
    Part::Head("Configure these tabs in the navigation bar:"),
    Part::Note(
        "Select the tabs you want to show, and drag to reorder them. At smaller window sizes, not all selected tabs may appear.",
    ),
    Part::Gap(6.0),
    Part::Own(rail_tabs),
    Part::Gap(24.0),
    Part::Head("Navigation Tab Appearance"),
    Part::Radio(
        "ia4_compact_mode",
        "false",
        &[
            Choice("false", "Icons & text", ""),
            Choice(
                "true",
                "Icons only",
                "Makes navigation tabs smaller, and automatically turns off numerical badges.",
            ),
        ],
    ),
];

/// A tab that can be on the rail.
pub struct RailTab {
    /// Slack's name for it.
    pub name: &'static str,
    pub key: &'static str,
    pub label: &'static str,
    pub tab: Tab,
    /// The second one shows while the tab is open.
    pub icons: [Icon; 2],
    /// Whether the user can take it off the rail.
    can_hide: bool,
}

const fn rail_tab(
    [name, key, label]: [&'static str; 3],
    tab: Tab,
    icons: [Icon; 2],
    can_hide: bool,
) -> RailTab {
    RailTab {
        name,
        key,
        label,
        tab,
        icons,
        can_hide,
    }
}

const RAIL: &[RailTab] = &[
    rail_tab(
        ["home", "tab-home", "Home"],
        Tab::Home,
        [Icon::Home, Icon::HomeFilled],
        false,
    ),
    rail_tab(
        ["dms", "tab-dms", "DMs"],
        Tab::Dms,
        [Icon::Dms, Icon::DmsFilled],
        true,
    ),
    rail_tab(
        ["activity", "tab-activity", "Activity"],
        Tab::Activity,
        [Icon::Bell, Icon::BellFilled],
        false,
    ),
    rail_tab(
        ["unified-files", "tab-files", "Files"],
        Tab::Files,
        [Icon::Files, Icon::FilesFilled],
        true,
    ),
    rail_tab(
        ["later", "tab-later", "To-dos"],
        Tab::Later,
        [Icon::CheckCircle, Icon::CheckCircleFilled],
        true,
    ),
    rail_tab(
        ["platform", "tab-tools", "Agents & tools"],
        Tab::Tools,
        [Icon::Agents, Icon::AgentsFilled],
        true,
    ),
];

const RAIL_SHOWN: &str = "tab_rail_customization";
const RAIL_ORDER: &str = "tab_rail_customization_order";

/// Whether the rail shows a tab. Slack keeps all of them in one setting.
pub fn shows_tab(s: &State, tab: &RailTab) -> bool {
    let store = s.store();
    let saved: serde_json::Value =
        serde_json::from_str(store.pref_text(RAIL_SHOWN)).unwrap_or_default();
    !tab.can_hide || saved[tab.name].as_bool().unwrap_or(true)
}

/// The tabs of the rail in the user's order, also those that are off. One that the user's order
/// does not name keeps its usual place, as in Slack.
pub fn rail(s: &State) -> Vec<&'static RailTab> {
    let saved: Vec<String> =
        serde_json::from_str(s.store().pref_text(RAIL_ORDER)).unwrap_or_default();
    let mut out: Vec<&RailTab> = Vec::new();
    for name in &saved {
        let known = RAIL.iter().find(|tab| tab.name == name);
        out.extend(known.filter(|tab| !out.iter().any(|it| it.name == tab.name)));
    }
    for (at, tab) in RAIL.iter().enumerate() {
        if !out.iter().any(|it| it.name == tab.name) {
            out.insert(at.min(out.len()), tab);
        }
    }
    out
}

/// Puts a tab in the place of another one.
fn move_tab(s: &State, name: &str, to: usize) {
    // Slack has tabs that Ruck does not know. They keep their places.
    let saved = s.store().pref_text(RAIL_ORDER).to_owned();
    let saved: Vec<String> = serde_json::from_str(&saved).unwrap_or_default();
    let mut names: Vec<String> = rail(s).iter().map(|tab| tab.name.to_owned()).collect();
    let Some(from) = names.iter().position(|known| known == name) else {
        return;
    };
    let moved = names.remove(from);
    names.insert(to.min(names.len()), moved);
    for (at, other) in saved.into_iter().enumerate() {
        if !names.contains(&other) {
            names.insert(at.min(names.len()), other);
        }
    }
    set(s, RAIL_ORDER, &serde_json::json!(names).to_string());
}

struct DraggedTab(&'static str);

fn rail_tabs(s: &State, _: &mut Cx<State>) -> El {
    let tabs = rail(s);
    let count = tabs.len();
    // The line shows where the dragged tab goes.
    let place = |line: El, at: usize| {
        let mark = (s.settings.rail_over == Some(at)).then(|| {
            el().h(2.0)
                .fill(theme::link())
                .pin(Some(0.0), Some(-6.0), Some(0.0), None)
        });
        line.accepts_payload(|_: &State, payload| payload.downcast_ref::<DraggedTab>().is_some())
            .on_payload_hover(move |s: &mut State, hover, _: &mut Tx| {
                let is_here = hover.phase() != PayloadHoverPhase::Leave;
                s.settings.rail_over = is_here.then_some(at);
            })
            .on_payload_drop_as(move |s: &mut State, dragged: &DraggedTab, _, _: &mut Tx| {
                s.settings.rail_over = None;
                let from = rail(s).iter().position(|tab| tab.name == dragged.0);
                // Without the tab itself, the ones after it are one place further up.
                let to = if from.is_some_and(|from| from < at) {
                    at - 1
                } else {
                    at
                };
                move_tab(s, dragged.0, to);
            })
            .children(mark)
    };
    let lines = tabs.into_iter().enumerate().map(|(at, tab)| {
        let on = shows_tab(s, tab);
        let help = format!(
            "{} and {} move it.",
            crate::keys::name("↑"),
            crate::keys::name("↓")
        );
        let line = icon_check(tab.name, tab.icons[0], tab.label, on, tab.can_hide)
            .h(28.0)
            .help(help)
            .focusable(true)
            .hover_group()
            .hover_group_focus()
            .child(
                Icon::Grip
                    .el(16.0, theme::muted())
                    .pin(Some(-20.0), Some(6.0), None, None)
                    .group_opacity(0.0, 1.0),
            )
            .on_key(move |s: &mut State, event, _: &mut Tx| {
                let held = if cfg!(target_os = "macos") {
                    event.mods.cmd
                } else {
                    event.mods.ctrl
                };
                let to = match event.key {
                    Key::Up => at.checked_sub(1),
                    Key::Down => Some(at + 1),
                    _ => return false,
                };
                if let Some(to) = to.filter(|_| held) {
                    move_tab(s, tab.name, to);
                }
                held
            })
            .drag_payload(DraggedTab(tab.name))
            .drag_preview_label(tab.label)
            .on_payload_drag_end(|s: &mut State, _, _: &mut Tx| s.settings.rail_over = None);
        let line = if tab.can_hide {
            line.press_on_return().cursor(Cursor::Pointer).on_press(
                move |s: &mut State, _: &mut Tx| {
                    let saved = s.store().pref_text(RAIL_SHOWN).to_owned();
                    let mut tabs: serde_json::Map<String, serde_json::Value> =
                        serde_json::from_str(&saved).unwrap_or_default();
                    tabs.insert(tab.name.to_owned(), (!on).into());
                    let tabs = serde_json::Value::Object(tabs).to_string();
                    set(s, RAIL_SHOWN, &tabs);
                },
            )
        } else {
            line
        };
        place(line, at)
    });
    let lines: Vec<El> = lines.collect();
    let end = place(el().w_full().h(10.0), count);
    col().w_full().pl(24.0).gap(9.5).children(lines).child(end)
}

/// A checkbox with an icon before its label.
fn icon_check(key: &'static str, icon: Icon, label: &'static str, on: bool, enabled: bool) -> El {
    let ink = if enabled {
        theme::text()
    } else {
        theme::faint()
    };
    row()
        .key(key)
        .role("checkbox")
        .label(label)
        .checked(on)
        .disabled(!enabled)
        .w_full()
        .gap(12.0)
        .center_y()
        .child(super::mark(on, false, enabled))
        .child(
            row()
                .gap(4.0)
                .center_y()
                .child(icon.el(16.0, ink))
                .child(text(label).font(theme::PREFS).color(ink)),
        )
}

/// What always shows above the sections of the sidebar.
fn sidebar_rows(s: &State, _: &mut Cx<State>) -> El {
    const ROWS: [(&str, bool, &str, Icon); 5] = [
        ("enable_unread_view", false, "Unreads", Icon::Unread),
        (
            "enable_huddles_home_view",
            false,
            "Huddles",
            Icon::Headphones,
        ),
        ("enable_threads_view", true, "Threads", Icon::Thread),
        ("enable_sent_view", false, "Drafts & sent", Icon::Drafts),
        (
            "enable_unified_directory_view",
            false,
            "Directories",
            Icon::Directory,
        ),
    ];
    col().w_full().children(
        ROWS.map(|(name, default, label, icon)| icon_row(s, name, default, label, icon).h(35.0)),
    )
}

/// One of Slack's settings as a checkbox with an icon.
fn icon_row(s: &State, name: &'static str, default: bool, label: &'static str, icon: Icon) -> El {
    let on = s.store().pref_on(name, default);
    icon_check(name, icon, label, on, true)
        .h(28.0)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State| set(s, name, if on { "false" } else { "true" }))
}

// ---- Home ----

const HOME: &[Part] = &[
    Part::Head("Channel organization"),
    Part::Gap(4.0),
    check(
        "channel_join_experience_enabled",
        true,
        "Get recommendations to organize your channels",
    ),
    Part::Line,
    Part::Head("Show activity"),
    Part::Gap(4.0),
    Part::Own(|s, _| {
        let label = "Show a dot on the Home icon when there is unread activity";
        icon_row(s, "home_unread_dot", true, label, Icon::Home)
    }),
    Part::Line,
    Part::Help("Learn more", "https://slack.com/help/articles/212596808"),
    Part::Head("Always show in the sidebar:"),
    Part::Own(sidebar_rows),
    Part::Line,
    Part::Head("Show…"),
    Part::Gap(4.0),
    Part::Radio(
        "sidebar_behavior",
        "",
        &[
            Choice("", "All your conversations", ""),
            Choice("hide_read_channels", "Unreads only", ""),
            Choice("show_mentions_only", "Mentions only", ""),
            Choice(
                "hide_read_channels_unless_starred",
                "Custom, depending on the section",
                "Choose your settings for each section from the sidebar",
            ),
        ],
    ),
    Part::Line,
    Part::Head("Sort…"),
    Part::Gap(4.0),
    Part::Radio(
        "channel_sort",
        "default",
        &[
            Choice("default", "Alphabetically", ""),
            Choice("recent", "By most recent", ""),
            Choice("priority", "By priority", ""),
        ],
    ),
    Part::Gap(12.0),
    Part::Note(
        "You can also choose how individual sections are sorted directly from your sidebar.",
    ),
    Part::Line,
    check(
        "show_sidebar_avatars",
        false,
        "Show profile photos next to DMs",
    ),
    check(
        "separate_private_channels",
        false,
        "Separate private channels from public ones in sidebar",
    ),
    check(
        "undo_channel_intermix",
        true,
        "Separate direct messages and apps from channels in sidebar",
    ),
    check(
        "boost_mentions",
        false,
        "Move items with unread mentions to top of sections",
    ),
    check(
        "should_show_connect_section",
        false,
        "Organize external conversations into the External Connections section",
    ),
    Part::Own(|s, _| {
        const NAME: &str = "show_muted_items_outside_sidebar_menus";
        // Slack turned this setting around for some accounts, with its words.
        let on = s.store().pref_on(NAME, false);
        let label = if s.store().hides_muted() == on {
            "Hide muted channels from your sidebar"
        } else {
            "Display muted items outside of sidebar menus"
        };
        option(NAME, label, "", on, false).on_press(move |s: &mut State| {
            set(s, NAME, if on { "false" } else { "true" });
        })
    }),
];

// ---- Messages & media ----

const MESSAGES: &[Part] = &[
    Part::Head("Theme"),
    Part::Gap(4.0),
    Part::Radio(
        "messages_theme",
        "default",
        &[
            Choice("default", "Clean", ""),
            Choice("dense", "Compact", ""),
        ],
    ),
    Part::Gap(8.0),
    Part::Own(|s, _| example(s, "Feeling great!")),
    Part::Line,
    Part::Head("Names"),
    Part::Gap(4.0),
    Part::Radio(
        "display_real_names_override",
        "0",
        &[
            Choice("1", "Full & display names", ""),
            Choice("0", "Just display names", ""),
        ],
    ),
    Part::Gap(8.0),
    Part::Own(|s, _| {
        let me = s.store().me.clone();
        let name = s.user_name(&me);
        example(s, &format!("👋 Hi, I’m [@{name}](Profile)"))
    }),
    Part::Gap(14.0),
    Part::Text("To change your full or display name, head to [your profile](Profile)."),
    Part::Line,
    Part::Head("Additional options"),
    Part::Gap(4.0),
    check(
        "show_typing",
        true,
        "Display information about who is currently typing a message",
    ),
    check("time24", false, "Show times with 24-hour clock"),
    inverse(
        "hide_hex_swatch",
        "Display color swatches next to hexadecimal values",
        "",
    ),
    Part::Line,
    Part::Head("Emoji"),
    Part::Gap(4.0),
    Part::Text("Default Skin Tone"),
    Part::Note(
        "Choose the default skin tone that will be used whenever you use certain emojis in reactions and messages.",
    ),
    Part::Gap(10.0),
    Part::Own(skin_tones),
    Part::Gap(18.0),
    Part::Check(Check {
        setting: Setting::Slack("emoji_mode", "as_text", "default"),
        label: "Display emoji as plain text",
        note: "",
        default: false,
        indent: false,
    }),
    explained(
        "jumbomoji",
        true,
        "Show *JUMBOMOJI*",
        "Display the jumbo versions of emoji (up to 23 at a time!) in messages without text.",
    ),
    check(
        "convert_emoticons",
        true,
        "Convert my typed emoticons to emoji, so :D becomes 😄",
    ),
    Part::Check(Check {
        setting: Setting::Slack("user_customized_quick_reactions_display_feature", "1", "0"),
        label: "Show one-click reactions on messages",
        note: "",
        default: true,
        indent: false,
    }),
    Part::Line,
    Part::Head("Inline media & links"),
    Part::Gap(4.0),
    check(
        "expand_internal_inline_imgs",
        true,
        "Show images and files uploaded to Slack",
    ),
    check(
        "expand_inline_imgs",
        true,
        "Show images and files from linked websites",
    ),
    Part::Check(Check {
        setting: Setting::Slack("obey_inline_img_limit", "false", "true"),
        label: "Even if they’re larger than 20MB",
        note: "",
        default: false,
        indent: true,
    }),
    check(
        "expand_non_media_attachments",
        true,
        "Show text previews of linked websites",
    ),
    Part::Line,
    Part::Head("Bring emails into Slack"),
    Part::Text(
        "You can upload any important email to Slack by forwarding it to a unique email address. Slack will deliver the email, and you can keep it private or share it with your team.",
    ),
    Part::Gap(8.0),
    Part::Own(super::email::view),
];

/// A message as the settings above it draw one.
fn example(s: &State, message: &str) -> El {
    let me = s.store().me.clone();
    let user = s.store().user(&me).cloned();
    let time = when::clock(taut_slack::Ts::now().secs(), s.store().prefs.hours_24);
    let name = text(s.user_name(&me).to_string())
        .font(theme::NAME)
        .color(theme::text());
    let time = text(time).font(theme::SMALL).color(theme::time());
    let body = words(message, theme::body(), false);
    let card = row()
        .w_full()
        .px(16.0)
        .radius(4.0)
        .fill(theme::raised())
        .border(1.0, theme::border());
    let card = if holds(&s.store(), "messages_theme", "dense") == Some(true) {
        let body = el().grow(1.0).shrink().child(body);
        card.key("compact")
            .py(10.0)
            .gap(8.0)
            .child(time.pt(4.0))
            .child(name)
            .child(body)
    } else {
        let head = row().gap(8.0).items_end().child(name).child(time);
        let body = col().grow(1.0).shrink().child(head).child(body);
        let face = ui::avatar(&s.pictures, user.as_deref(), 36.0);
        card.py(14.0).gap(10.0).child(face).child(body)
    };
    col()
        .w_full()
        .child(small("Here’s an example:").pb(8.0))
        .child(card)
}

fn skin_tones(s: &State, _: &mut Cx<State>) -> El {
    let now = s.store().skin_tone.max(1);
    let hands = ["✋", "✋🏻", "✋🏼", "✋🏽", "✋🏾", "✋🏿"];
    row()
        .role("radiogroup")
        .gap(12.0)
        .children((1..=6).zip(hands).map(|(tone, hand)| {
            let on = tone == now;
            let mut font = theme::BODY;
            (font.size, font.line_height) = (20.0, 24.0);
            el().key(format!("tone-{tone}"))
                .role("radio")
                .label(format!("Skin tone {tone}"))
                .checked(on)
                .focusable(true)
                .press_on_return()
                .cursor(rune::Cursor::Pointer)
                .size(40.0, 40.0)
                .center()
                .radius(4.0)
                .border(
                    if on { 1.5 } else { 1.0 },
                    if on { theme::accent() } else { theme::border() },
                )
                .hover_fill(theme::hover())
                .child(text(hand).font(font))
                .on_press(move |s: &mut State, _: &mut Tx| {
                    let cmd = s.store_mut().set_skin_tone(tone);
                    s.send(cmd);
                })
        }))
}

// ---- Language & region ----

const LANGUAGE: &[Part] = &[
    Part::Head("Language"),
    Part::Gap(4.0),
    Part::Select(
        "locale",
        "en-US",
        523.0,
        &[
            Choice("en-US", "English (US)", ""),
            Choice("de-DE", "Deutsch (Deutschland)", ""),
            Choice("en-GB", "English (UK)", ""),
            Choice("es-ES", "Español (España)", ""),
            Choice("es-LA", "Español (Latinoamérica)", ""),
            Choice("fr-FR", "Français (France)", ""),
            Choice("it-IT", "Italiano (Italia)", ""),
            Choice("pt-BR", "Português (Brasil)", ""),
            Choice("ja-JP", "日本語", ""),
            Choice("zh-CN", "简体中文", ""),
            Choice("zh-TW", "繁體中文", ""),
            Choice("ko-KR", "한국어", ""),
        ],
    ),
    Part::Gap(8.0),
    Part::Text(
        "Choose the language you’d like to use with Slack. ~Ruck writes dates in it. Its other text is English.~",
    ),
    Part::Gap(20.0),
    Part::Head("Time zone"),
    check("set_tz_automatically", true, "Set time zone automatically"),
    Part::Own(time_zone),
    Part::Gap(8.0),
    Part::Text(
        "Slack uses your time zone to send summary and notification emails, for times in your activity feeds, and for reminders.",
    ),
    Part::Gap(20.0),
    Part::Head("Spellcheck"),
    Part::Check(Check {
        setting: Setting::App(|p| p.spellcheck, |p, on| p.spellcheck = on),
        label: "Enable spellcheck on your messages and canvases",
        note: "",
        default: true,
        indent: false,
    }),
    Part::Own(crate::spelling::languages),
];

const ZONES: &[(&str, &str)] = &[
    ("Pacific/Honolulu", "(UTC-10:00) Hawaii"),
    ("America/Anchorage", "(UTC-09:00) Alaska"),
    (
        "America/Los_Angeles",
        "(UTC-08:00) Pacific Time (US and Canada)",
    ),
    ("America/Phoenix", "(UTC-07:00) Arizona"),
    (
        "America/Denver",
        "(UTC-07:00) Mountain Time (US and Canada), Navajo Nation",
    ),
    (
        "America/Chicago",
        "(UTC-06:00) Central Time (US and Canada)",
    ),
    (
        "America/Mexico_City",
        "(UTC-06:00) Guadalajara, Mexico City, Monterrey",
    ),
    (
        "America/New_York",
        "(UTC-05:00) Eastern Time (US and Canada)",
    ),
    ("America/Bogota", "(UTC-05:00) Bogota, Lima, Quito"),
    ("America/Halifax", "(UTC-04:00) Atlantic Time (Canada)"),
    ("America/Sao_Paulo", "(UTC-03:00) Brasilia"),
    ("Atlantic/Azores", "(UTC-01:00) Azores"),
    ("Europe/London", "(UTC) Dublin, Edinburgh, Lisbon, London"),
    ("Africa/Lagos", "(UTC+01:00) West Central Africa"),
    (
        "Europe/Amsterdam",
        "(UTC+01:00) Amsterdam, Berlin, Bern, Rome, Stockholm, Vienna",
    ),
    (
        "Europe/Paris",
        "(UTC+01:00) Brussels, Copenhagen, Madrid, Paris",
    ),
    ("Europe/Athens", "(UTC+02:00) Athens"),
    ("Africa/Cairo", "(UTC+02:00) Cairo"),
    ("Africa/Johannesburg", "(UTC+02:00) Harare, Pretoria"),
    ("Europe/Istanbul", "(UTC+03:00) Istanbul"),
    ("Africa/Nairobi", "(UTC+03:00) Nairobi"),
    ("Asia/Dubai", "(UTC+04:00) Abu Dhabi, Muscat"),
    ("Asia/Karachi", "(UTC+05:00) Islamabad, Karachi"),
    (
        "Asia/Kolkata",
        "(UTC+05:30) Chennai, Kolkata, Mumbai, New Delhi",
    ),
    ("Asia/Dhaka", "(UTC+06:00) Dhaka"),
    ("Asia/Bangkok", "(UTC+07:00) Bangkok, Hanoi, Jakarta"),
    ("Asia/Shanghai", "(UTC+08:00) Beijing, Chongqing, Hong Kong"),
    ("Asia/Singapore", "(UTC+08:00) Kuala Lumpur, Singapore"),
    ("Australia/Perth", "(UTC+08:00) Perth"),
    ("Asia/Tokyo", "(UTC+09:00) Osaka, Sapporo, Tokyo"),
    ("Asia/Seoul", "(UTC+09:00) Seoul"),
    ("Australia/Adelaide", "(UTC+09:30) Adelaide"),
    ("Australia/Brisbane", "(UTC+10:00) Brisbane"),
    (
        "Australia/Sydney",
        "(UTC+10:00) Canberra, Melbourne, Sydney",
    ),
    ("Pacific/Auckland", "(UTC+12:00) Auckland, Wellington"),
];

fn time_zone(s: &State, _: &mut Cx<State>) -> El {
    zone_select(s, 523.0, None, set_zone)
}

pub fn set_zone(s: &mut State, zone: &'static str) {
    set(s, "set_tz_automatically", "false");
    set(s, "tz", zone);
}

/// Shows the time zone in Slack, or the one in `chosen` that is not saved yet.
pub fn zone_select(
    s: &State,
    width: f32,
    chosen: Option<&str>,
    set: fn(&mut State, &'static str),
) -> El {
    let (now, own) = {
        let store = s.store();
        let own = store.user(&store.me).map(|me| me.tz_label.clone());
        let now = chosen.unwrap_or(store.pref_text("tz")).to_owned();
        (now, own.unwrap_or_default())
    };
    let label = ZONES.iter().find(|(zone, _)| *zone == now);
    let label = label.map_or(if now.is_empty() { &*own } else { &*now }, |(_, label)| {
        label
    });
    let items = ZONES.iter().map(|(zone, label)| {
        let set = move |s: &mut State, _: &mut Tx| set(s, zone);
        ((*label).to_owned(), *zone == now, set)
    });
    select("tz", width, label, items.collect())
}

// ---- Accessibility ----

const ACCESSIBILITY: &[Part] = &[
    Part::Title("Display"),
    Part::Gap(6.0),
    Part::Head("Simplified layout mode"),
    Part::Text(
        "All of Slack’s functionality in a compact, more predictable layout designed to be easier to navigate and promote focus.",
    ),
    Part::Gap(8.0),
    Part::Own(simple_layout),
    Part::Gap(16.0),
    Part::Head("Zoom"),
    Part::Gap(4.0),
    Part::Own(|s, _| col().w_full().children(simple::zooms(s, 0))),
    Part::Text("You can also change the zoom level by pressing `Ctrl` `+` or `Ctrl` `-`"),
    Part::Gap(16.0),
    Part::Head("Alt text reminders"),
    check(
        "a11y_show_alt_text_reminders",
        false,
        "Remind me to add an image description on image uploads",
    ),
    Part::Gap(16.0),
    Part::Head("Other display options"),
    check(
        "a11y_peeks_enabled_on_mouse_enter",
        true,
        "Show previews when hovering over tabs",
    ),
    check("underline_links", false, "Underline links to websites"),
    explained(
        "a11y_animations",
        true,
        "Allow animations",
        "Applies to emoji animation, GIFs, and reactions & effects in huddles and across Slack",
    ),
    Part::Line,
    Part::Title("Keyboard"),
    Part::Text(
        "You can improve the way you use Slack by learning our [handy keyboard shortcuts](Shortcuts).",
    ),
    Part::Gap(6.0),
    Part::Head("Press `↑` in the empty message field to:"),
    Part::Own(up_key),
    Part::Text("Note: You can always press `Ctrl` + `↑` to edit your last message."),
    Part::Line,
    Part::Title("Screen reader"),
    Part::Text("Customize your screen reader experience"),
    Part::Gap(6.0),
    Part::Head("Message verbosity"),
    Part::Text(
        "Choose which parts of a message to include and the order in which they are announced.",
    ),
    Part::Own(verbosity::view),
    Part::Gap(16.0),
    Part::Head("Screen reader announcements"),
    check(
        "a11y_dm_read_out",
        true,
        "Automatically read new messages in the current conversation",
    ),
    check(
        "huddles_reactions_read_out_loud",
        false,
        "Read emoji reactions received in a huddle",
    ),
    check(
        "huddles_reactions_play_sound",
        false,
        "Play a sound when an emoji is sent or received in a huddle",
    ),
    Part::Text("To change notification sounds, go to [Notifications](Notifications)."),
    Part::Line,
    Part::Text(
        "Looking to change the font? Check out *Font* under [Appearance](Appearance) preferences.",
    ),
];

fn up_key(s: &State, _: &mut Cx<State>) -> El {
    // What the key does before the user picks.
    let default = match composer::up_key(&s.store()) {
        1 => "1",
        _ => "3",
    };
    radio(
        s,
        "composer_up_arrow_shortcut",
        default,
        &[
            Choice(
                "1",
                "*Move focus to the message list*",
                "The most recent message in the list will be selected",
            ),
            Choice(
                "2",
                "*Move focus to the message list, only if the message field is empty*",
                "The most recent message in the list will be selected",
            ),
            Choice(
                "3",
                "*Edit your last message*",
                "The last message you sent will be selected and in editing mode",
            ),
        ],
    )
}

fn simple_layout(s: &State, _: &mut Cx<State>) -> El {
    let on = s.prefs.simple;
    let label = if on { "Turn Off" } else { "Turn On" };
    let button = ui::button("simple-layout", label, Look::Plain).w_fit();
    let button = button.on_press(if on { simple::stop } else { simple::start });
    let actions = on.then(|| simple::actions(s).mt(12.0));
    col().w_full().child(button).children(actions)
}

// ---- Mark as read ----

const MARK_AS_READ: &[Part] = &[
    Part::Text(
        "Slack marks a channel read as soon as you view it. You can change this if you’d like.",
    ),
    Part::Gap(10.0),
    Part::Head("When I view a channel:"),
    Part::Gap(4.0),
    Part::Radio(
        "mark_msgs_read_immediately+start_scroll_at_oldest",
        "true+true",
        &[
            Choice(
                "true+true",
                "Start me where I left off, and mark the channel read",
                "",
            ),
            Choice(
                "true+false",
                "Start me at the newest message, and mark the channel read",
                "",
            ),
            Choice(
                "false+false",
                "Start me at the newest message, but leave unseen messages unread",
                "",
            ),
        ],
    ),
    Part::Gap(12.0),
    Part::Head("When I mark everything as read:"),
    check("confirm_clear_all_unreads", true, "Prompt to confirm"),
    Part::Gap(16.0),
    Part::Head("Keyboard shortcuts"),
    Part::Gap(4.0),
    Part::Text("Mark all messages in current channel as read `Esc`"),
    Part::Text("Mark all messages as read `Shift` `Esc`"),
    Part::Text("Mark a message as unread `Alt` and click message"),
    Part::Gap(12.0),
    Part::Own(|_, _| {
        let keys = crate::keys::name("/");
        let words = format!(
            "And that’s just the beginning. To view the full list of [keyboard shortcuts](Shortcuts), just press `{keys}`",
        );
        super::words(&words, theme::body(), false)
    }),
];

// ---- Audio & video ----

const AUDIO: &[Part] = &[
    Part::Head("Camera"),
    Part::Gap(6.0),
    Part::Own(devices::camera),
    Part::Line,
    Part::Head("Microphone"),
    Part::Gap(6.0),
    Part::Own(devices::microphone),
    Part::Gap(16.0),
    Part::Head("Speaker"),
    Part::Gap(6.0),
    Part::Own(devices::speaker),
    Part::Line,
    Part::Head("When joining a huddle…"),
    Part::Gap(6.0),
    explained(
        "huddles_set_status",
        false,
        "Set my status to “🎧 In a huddle…”",
        "If you already have a status set, Slack won’t change it.",
    ),
    check("huddles_mute_by_default", false, "Mute my microphone"),
    check(
        "huddles_cc_by_default",
        false,
        "Automatically turn on captions when you’re in a huddle",
    ),
    check(
        "huddles_show_shouty_rooster",
        false,
        "Send a warning if you’re starting a huddle in a channel with more than 150 members",
    ),
    Part::Own(devices::blur),
    Part::Gap(16.0),
    Part::Head("Huddle motion"),
    Part::Gap(6.0),
    Part::Own(devices::motion),
    Part::Gap(16.0),
    Part::Head("When alone in a huddle…"),
    Part::Gap(6.0),
    check("huddles_play_music_when_last", false, "Play music"),
    Part::Line,
    Part::Head("Troubleshooting"),
    Part::Gap(4.0),
    Part::Own(devices::troubleshooting),
];

// ---- Connected accounts ----

const ACCOUNTS: &[Part] = &[
    Part::Title("Connected accounts"),
    Part::Text(
        "~You can connect your Slack account with other apps and services for faster sign-in, rich previews of links and more.~ [Learn more](https://slack.com/help/articles/360001537467)",
    ),
    Part::Line,
    Part::Head("Apps connected through workflows"),
    Part::Gap(6.0),
    Part::Text(
        "~Accounts from third-parties that you setup while creating and using workflows, functions, and apps~",
    ),
    Part::Gap(12.0),
    Part::Own(accounts::view),
];

// ---- Privacy & visibility ----

const PRIVACY: &[Part] = &[
    Part::Head("Slack Connect discoverability"),
    Part::Text(
        "Choose who can find you via Slack search. They’ll only be able to see that you’re on Slack - no personal or workspace details will be shared. [Learn more](https://slack.com/help/articles/1500012572621)",
    ),
    Part::Gap(6.0),
    Part::Radio(
        "who_can_see_account_by_searching_email",
        "EVERYONE",
        &[
            Choice("EVERYONE", "Anyone with your email address *({email})*", ""),
            Choice("NO_ONE", "No one", ""),
        ],
    ),
    Part::Gap(16.0),
    Part::Own(|_, _| {
        row()
            .w_full()
            .px(18.0)
            .py(14.0)
            .gap(12.0)
            .items_start()
            .radius(8.0)
            .fill(theme::link_wash())
            .child(Icon::Info.el(20.0, theme::link()))
            .child(col().grow(1.0).shrink().children([
                words("Preferences only apply to this workspace", theme::body(), true),
                words(
                    "To make sure no one can search for you, you’ll need to change this preference across all your workspaces. [Find my workspaces](https://slack.com/signin/find)",
                    theme::body(),
                    false,
                ),
            ]))
    }),
    Part::Line,
    Part::Head("Contact sharing"),
    Part::Text(
        "Choose who’s allowed to share your contact info — so they can introduce you to people outside {team}. [Learn more](https://slack.com/help/articles/11400564146963)",
    ),
    Part::Gap(14.0),
    Part::Radio(
        "who_can_share_contact_card",
        "EVERYONE",
        &[
            Choice(
                "EVERYONE",
                "All your contacts",
                "Includes people from {team} and any external people you’re using Slack Connect to work with.",
            ),
            Choice("TEAM_MEMBERS", "Only people at {team}", ""),
            Choice("NO_ONE", "No one", ""),
        ],
    ),
    Part::Line,
    Part::Head("Invitations you’ve blocked"),
    Part::Text("You’ve stopped receiving Slack Connect invitations from these people."),
    Part::Own(|s, _| {
        let domain = s.store().team.domain.clone();
        ui::button("blocked", "See Them on Slack’s Website", Look::Plain)
            .w_fit()
            .on_press(move |s: &mut State, tx: &mut Tx| {
                s.open_url(&format!("https://{domain}.slack.com/account/settings"), tx);
            })
    }),
    Part::Line,
    Part::Head("People you’ve hidden"),
    Part::Text(
        "You won’t get notifications or see messages from these people. [Learn more](https://slack.com/help/articles/16651905985939)",
    ),
    Part::Gap(16.0),
    Part::Own(hidden_people),
];

fn hidden_people(s: &State, _: &mut Cx<State>) -> El {
    let hidden: Vec<taut_slack::Id> = {
        let store = s.store();
        let ids = store.pref_text("hidden_users").split(',');
        ids.filter(|id| !id.is_empty())
            .map(taut_slack::Id::new)
            .collect()
    };
    if hidden.is_empty() {
        let none = text("You haven’t hidden anyone yet.")
            .font(theme::BODY)
            .color(theme::text());
        return row()
            .w_full()
            .h(47.0)
            .px(17.0)
            .gap(11.0)
            .center_y()
            .radius(8.0)
            .border(1.0, theme::input_edge())
            .child(Icon::Info.el(20.0, theme::muted()))
            .child(none);
    }
    col().w_full().gap(8.0).children(hidden.iter().map(|id| {
        let name = text(s.user_name(id).to_string())
            .font(theme::BODY)
            .color(theme::text());
        let user = id.clone();
        row()
            .key(id.to_string())
            .w_full()
            .center_y()
            .justify_between()
            .child(name)
            .child(
                ui::small_button(format!("unhide-{id}"), "Unhide", ui::Look::Plain).on_press(
                    move |s: &mut State, tx: &mut Tx| crate::profile::unhide(s, &user, tx),
                ),
            )
    }))
}

// ---- Advanced ----

const ADVANCED: &[Part] = &[
    Part::Head("Input options"),
    Part::Gap(12.0),
    inverse(
        "disable_smart_symbols",
        "Enable smart quotes and symbols",
        "Type quotation marks `\" \"` to create curly ones `“ ”`\nType `--` to create an em-dash `—`\nType `...` to create an ellipsis `…`\nType `-` and `>` , or `<` and `-` to create arrows `→` `←`",
    ),
    explained(
        "enter_is_special_in_tbt",
        false,
        "When typing code with ```, `Enter` should not send the message.",
        "With this checked use `Shift` `Enter` to send.",
    ),
    explained(
        "plain_text_mode",
        false,
        "Format messages with markup",
        "The text formatting toolbar won’t show in the composer.",
    ),
    inverse(
        "disable_link_truncation",
        "Shorten external links",
        "When pasting links to places outside Slack, URLs will be shortened.",
    ),
    Part::Gap(16.0),
    Part::Head("When writing a message, press `Enter` to…"),
    Part::Gap(4.0),
    Part::Radio(
        "msg_input_send_btn",
        "false",
        &[
            Choice("false", "Send the message", ""),
            Choice("true", "Start a new line (use `Ctrl` `Enter` to send)", ""),
        ],
    ),
    Part::Line,
    Part::Head("Search options"),
    Part::Gap(4.0),
    Part::Own(excluded),
    Part::Gap(20.0),
    Part::Head("Sort option default:"),
    Part::Radio(
        "stick_user_sort",
        "false",
        &[
            Choice("false", "Most relevant", ""),
            Choice(
                "true",
                "Last used:",
                "Each new search defaults you to the option you last used",
            ),
        ],
    ),
    Part::Line,
    Part::Head("Confirmations and warnings"),
    Part::Gap(12.0),
    Part::Check(Check {
        setting: Setting::Slack("should_show_unsend_message_confirmation", "true", "false"),
        label: if cfg!(target_os = "macos") {
            "Show me a confirmation when I use `⌘` `Z` to unsend a message I just sent"
        } else {
            "Show me a confirmation when I use `Ctrl` `Z` to unsend a message I just sent"
        },
        note: "",
        default: true,
        indent: false,
    }),
    check(
        "confirm_user_marked_away",
        false,
        "Ask if I want to toggle my away status when I log in after having set myself away",
    ),
    inverse(
        "suppress_link_warning",
        "Warn me about potentially malicious links",
        "",
    ),
    inverse(
        "hide_sc_files_sharing_speed_bump",
        "Warn me when sharing files with external organizations",
        "",
    ),
    inverse(
        "hide_external_members_canvas_sharing_speed_bump",
        "Warn me when sharing canvases with external organizations",
        "",
    ),
    Part::Line,
    Part::Head("Other options"),
    Part::Gap(12.0),
    Part::Own(desktop_options),
    check(
        "overloaded_message_enabled",
        false,
        "Send me occasional channel suggestions",
    ),
    explained(
        "in_prod_surveys_enabled",
        false,
        "Send me occasional surveys",
        "We’re always working to make Slack better, and we’d love your thoughts.",
    ),
    Part::Line,
    Part::Head("Download location"),
    Part::Gap(8.0),
    Part::Own(download_options),
    Part::Line,
    Part::Head("Help make Ruck better"),
    Part::Gap(12.0),
    Part::Check(Check {
        setting: Setting::App(
            |p| p.shares_log,
            |p, on| {
                p.shares_log = on;
                taut_slack::trace::share(on);
            },
        ),
        label: "Send a log to the people who make Ruck",
        note: "It has the names of Slack’s methods, error codes, times, sizes, the kind of page that is open, and where Ruck failed. It has no messages, names, IDs, tokens or cookies. Only the devices of Ruck’s owner also send messages, names and IDs.",
        default: true,
        indent: false,
    }),
    Part::Line,
    Part::Head("What Slack refused"),
    Part::Text(
        "~A report for the people who make Ruck. It has the names of Slack’s methods, the error codes, how often and when. It has no messages, names, tokens or cookies.~",
    ),
    Part::Gap(10.0),
    Part::Own(report::view),
];

/// What this computer does with Ruck.
fn desktop_options(s: &State, _: &mut Cx<State>) -> El {
    let ui = &s.desktop;
    let login = ui.at_login.map(|on| {
        option("at-login", "Launch app on login", "", on, false)
            .on_press(move |s: &mut State, _: &mut Tx| desktop::start_at_login(s, !on))
    });
    let stays = desktop::HAS_TRAY.then(|| {
        let on = s.prefs.stays;
        let label = "Leave app running in notification area when the window is closed";
        option("stays", label, "", on, false).on_press(move |s: &mut State| s.prefs.stays = !on)
    });
    let links = ui.takes_links.map(|on| {
        let label = "Open Slack links in Ruck";
        let note =
            "Links from your browser and other programs open here, and not in Slack’s own app.";
        option("takes-links", label, note, on, false)
            .on_press(move |s: &mut State, _: &mut Tx| desktop::take_links(s, !on))
    });
    col()
        .w_full()
        .children(login)
        .children(stays)
        .children(links)
}

fn download_options(s: &State, _: &mut Cx<State>) -> El {
    let asks = s.prefs.download_asks;
    let folder = text(downloads::folder(s).display().to_string())
        .font(theme::BODY)
        .color(theme::text())
        .shrink()
        .truncate();
    col()
        .w_full()
        .gap(12.0)
        .child(
            row().w_full().gap(12.0).center_y().child(folder).child(
                ui::small_button("download-folder", "Change", Look::Plain)
                    .on_press(downloads::change_folder),
            ),
        )
        .child(
            option(
                "download-asks",
                "Ask where to save each file",
                "",
                asks,
                false,
            )
            .on_press(move |s: &mut State| s.prefs.download_asks = !asks),
        )
}

/// The channels that a search leaves out.
fn excluded(s: &State, _: &mut Cx<State>) -> El {
    const NAME: &str = "search_exclude_channels";
    let ids = |s: &State| -> Vec<String> {
        let store = s.store();
        let ids = store.pref_text(NAME).split(',');
        ids.filter(|id| !id.is_empty()).map(str::to_owned).collect()
    };
    let now = ids(s);
    let edit = super::field_text(s, "exclude", "");
    let query = edit.text.trim().trim_start_matches('#').to_lowercase();
    let mut found = Vec::new();
    if !query.is_empty() {
        let store = s.store();
        let mut channels: Vec<_> = store
            .channels()
            .filter(|channel| !channel.is_dm() && channel.is_member)
            .filter(|channel| {
                channel.name.contains(&query) && !now.contains(&channel.id.to_string())
            })
            .map(|channel| (channel.name.clone(), channel.id.clone()))
            .collect();
        channels.sort_unstable();
        found.extend(channels.into_iter().take(5));
    }
    let chip = |id: &String| {
        let owner = id.clone();
        row()
            .key(format!("excluded-{id}"))
            .h(28.0)
            .pl(8.0)
            .gap(2.0)
            .center_y()
            .radius(4.0)
            .fill(theme::blue_wash())
            .child(
                text(format!("#{}", s.channel_name(id)))
                    .font(theme::BODY)
                    .color(theme::link()),
            )
            .child(
                ui::icon_button(format!("include-{id}"), "Remove", Icon::Close)
                    .size(24.0, 24.0)
                    .on_press(move |s: &mut State| {
                        let mut now = ids(s);
                        now.retain(|known| *known != owner);
                        set(s, NAME, &now.join(","));
                    }),
            )
    };
    let field = ui::field(
        &edit,
        "exclude",
        "Exclude a channel",
        "Type a channel name…",
    )
    .border(1.0, theme::input_edge())
    .on_edit(|s: &mut State| s.settings.fields.entry("exclude".to_owned()).or_default());
    col()
        .w_full()
        .gap(6.0)
        .child(words(
            "Exclude these channels from search results:",
            theme::body(),
            true,
        ))
        .children((!now.is_empty()).then(|| {
            row()
                .w_full()
                .flex_wrap()
                .gap(6.0)
                .children(now.iter().map(chip))
        }))
        .child(field)
        .children(found.into_iter().map(|(name, id)| {
            ui::menu_item(format!("exclude-{id}"), Some(Icon::Hash), &name).on_press(
                move |s: &mut State| {
                    let mut now = ids(s);
                    now.push(id.to_string());
                    s.settings.fields.remove("exclude");
                    set(s, NAME, &now.join(","));
                },
            )
        }))
}
