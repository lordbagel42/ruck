//! Desktop notifications for direct messages, mentions and followed threads.

use std::mem::Discriminant;
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use rune::{LocalTime, Tx};
use rune_notify::{Click, Identity};
use rustc_hash::{FxHashMap, FxHashSet};
use taut_banner::Banner;
use taut_slack::engine::Event;
use taut_slack::model::Message;
use taut_slack::store::Load;
use taut_slack::{Id, Store, Ts, otel, trace};

use crate::menus::{Item, Row};
use crate::messages::body;
use crate::messages::media::network;
use crate::sounds::Sound;
use crate::state::State;
use crate::{settings, sounds, times, ui};

/// Longer texts do not fit in a notification.
const MAX_TEXT: usize = 280;

#[derive(Default)]
pub struct Notifier {
    clicks: Option<mpsc::Receiver<Click>>,
    /// Conversations with a notification on the screen.
    shown: FxHashSet<Id>,
    /// The conversations and threads of new notifications, whose people and pictures load once
    /// their messages are there.
    warming: Vec<(Id, Option<Ts>, Instant)>,
    /// When each conversation or thread last made a sound.
    pub heard: FxHashMap<(Id, Option<Ts>), Instant>,
    /// When each kind of sound of a huddle was last heard.
    pub cues: FxHashMap<Discriminant<sounds::Cue>, Instant>,
}

/// When the pause ends, in words.
pub fn paused_until(s: &State) -> Option<String> {
    let until = s.link.paused;
    (until > times::now()).then(|| times::name(s, until))
}

/// Asks Slack whether the user paused notifications.
pub fn load(s: &mut State) {
    let params = vec![("user", s.store().me.to_string())];
    s.ask("dnd.info", params, |s, result, _| {
        if let Ok(info) = result {
            keep(s, &info);
        }
    });
}

fn keep(s: &mut State, info: &serde_json::Value) {
    if info["snooze_enabled"].is_boolean() {
        let until = info["snooze_endtime"].as_i64().unwrap_or(0);
        s.link.paused = if info["snooze_enabled"] == true {
            until
        } else {
            0
        };
    }
}

pub fn pause(s: &mut State, until: i64) {
    let before = std::mem::replace(&mut s.link.paused, until);
    let minutes = (until - times::now() + 59) / 60;
    let (method, params) = if minutes > 0 {
        ("dnd.setSnooze", vec![("num_minutes", minutes.to_string())])
    } else {
        ("dnd.endSnooze", Vec::new())
    };
    s.ask(method, params, move |s, result, tx| match result {
        Ok(info) => keep(s, &info),
        Err(error) => {
            s.link.paused = before;
            s.toast(format!("Could not change the pause. {error}"), tx);
        }
    });
}

/// How long the user can pause notifications, and when each choice ends.
pub fn pauses() -> [(&'static str, i64); 5] {
    let now = times::now();
    let today = times::day_of(now);
    [
        ("For 30 minutes", now + 30 * 60),
        ("For 1 hour", now + 60 * 60),
        ("For 2 hours", now + 2 * 60 * 60),
        ("Until tomorrow", times::at(today + 1, 9 * 60)),
        ("Until next week", times::at(today + 7, 9 * 60)),
    ]
}

/// The menu for that.
pub fn pause_rows(s: &State) -> Vec<Row> {
    let now = times::now();
    let mut rows = Vec::new();
    if s.link.paused > now {
        rows.push(Item::plain("Resume notifications", |s, _| pause(s, 0)).into());
        rows.push(Row::Line);
    }
    rows.push(Row::Heading("Pause notifications…".into()));
    rows.extend(
        pauses().map(|(label, until)| Row::from(Item::plain(label, move |s, _| pause(s, until)))),
    );
    let (vips, all) = {
        let store = s.store();
        let vips = !store.pref_text("vip_users").is_empty();
        (vips, store.pref_on("priority_dnd_override", false))
    };
    let (label, detail) = if vips {
        (
            "Always allow VIP messages",
            "Still get notified when VIPs send messages.",
        )
    } else {
        (
            "Pause for all except VIPs",
            "Always allow notifications from certain people by adding them as a VIP.",
        )
    };
    let allow = move |s: &mut State, _: &mut Tx| {
        let cmd = s.store_mut().set_pref("priority_dnd_override", !all);
        s.send(cmd);
    };
    rows.extend([
        Item::plain("Custom…", |s, tx| {
            let then = Rc::new(|s: &mut State, at, _: &mut Tx| pause(s, at));
            times::ask(s, "Pause notifications", "Save", then, tx);
        })
        .into(),
        Row::Line,
        Item::plain(label, allow).detail(detail).checked(all).into(),
        Row::Line,
        Item::plain("Set a notification schedule", |s, _| {
            settings::open(s, "Notifications");
        })
        .into(),
    ]);
    rows
}

/// Tells the system who posts. Call it before the window opens.
pub fn register() {
    if let Err(error) = rune_notify::register(&Identity::new("app.taut.native", "Ruck")) {
        eprintln!("ruck: no notifications: {error}");
    }
    // Until this finishes, Linux drops every notification.
    rune_notify::prepare();
}

/// Listens for clicks on notifications.
pub fn start(s: &mut State) {
    if rune::is_headless() {
        return;
    }
    let (send, receive) = mpsc::channel();
    let (send, waker) = (Mutex::new(send), s.waker.clone());
    rune_notify::on_click(move |click| {
        let sent = send.lock().is_ok_and(|send| send.send(click).is_ok());
        if let Some(waker) = waker.as_ref().filter(|_| sent) {
            waker();
        }
    });
    s.notifier.clicks = Some(receive);
}

/// Opens the message whose notification the user clicked.
pub fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let clicks = s.notifier.clicks.as_ref();
    let Some(click) = clicks.and_then(|clicks| clicks.try_iter().last()) else {
        return false;
    };
    let get = |key: &str| {
        let found = click.info.iter().find(|(name, _)| name == key);
        found.map(|(_, value)| value.as_str())
    };
    crate::desktop::show(s, click.activation_token(), tx);
    if let Some(team) = get("team") {
        s.enter_workspace(&Id::new(team), false, tx);
    }
    let (Some(channel), Some(ts)) = (get("channel"), get("ts").and_then(Ts::parse)) else {
        return true;
    };
    // The user can have left the workspace since.
    if s.store().channel(channel).is_some() {
        let channel = Id::new(channel);
        match get("thread").and_then(Ts::parse) {
            Some(root) => {
                s.open_channel(&channel, tx);
                s.open_thread(&channel, root, tx);
            }
            None => s.open_message(&channel, ts, tx),
        }
    } else {
        s.first_page(tx);
    }
    true
}

/// Reads `08:30` as the minutes since the day began.
pub fn minutes(time: &str) -> Option<u32> {
    let (hour, minute) = time.split_once(':')?;
    Some(hour.parse::<u32>().ok()? * 60 + minute.parse::<u32>().ok()?)
}

/// Whether the user's notification schedule keeps this moment quiet.
fn is_quiet(store: &Store, now: i64) -> bool {
    if !store.pref_on("dnd_enabled", false) {
        return false;
    }
    let at = LocalTime::at(now * 1000);
    // The first day of 1970 was a Thursday. Monday is 0.
    let weekday = ((now + i64::from(at.offset)).div_euclid(86_400) + 3).rem_euclid(7);
    if store.pref_text("dnd_days") == "weekdays" && weekday >= 5 {
        return true;
    }
    let time = |name| minutes(store.pref_text(name));
    let minute = at.hour * 60 + at.minute;
    if store.pref_text("dnd_days") == "custom" {
        let [state, before, after] = settings::DAYS[weekday as usize].1;
        return match store.pref_text(state) {
            "all_day" => true,
            "partial" => {
                let (Some(from), Some(to)) = (time(before), time(after)) else {
                    return false;
                };
                minute < from || minute > to
            }
            _ => false,
        };
    }
    let (Some(from), Some(to)) = (time("dnd_start_hour"), time("dnd_end_hour")) else {
        return false;
    };
    if from <= to {
        (from..to).contains(&minute)
    } else {
        minute >= from || minute < to
    }
}

/// Whether the text has one of the user's keywords, as whole words.
fn has_keyword(store: &Store, text: &str) -> bool {
    let words = store.pref_text("global_keywords").split(',');
    let mut words = words.map(str::trim).filter(|word| !word.is_empty());
    let text = text.to_lowercase();
    words.any(|word| {
        let word = word.to_lowercase();
        text.match_indices(&word).any(|(at, found)| {
            let before = text[..at].chars().next_back();
            let after = text[at + found.len()..].chars().next();
            let edge = |c: Option<char>| c.is_none_or(|c| !c.is_alphanumeric());
            edge(before) && edge(after)
        })
    })
}

/// Shows what a notification looks like.
pub fn example(s: &mut State, tx: &mut Tx) {
    let mut example = Banner {
        id: "example".into(),
        title: "Nice! This is a notification".into(),
        ..Banner::default()
    };
    if shows_text(s) {
        example.body = "You will see the message here.".into();
    }
    if rune::is_headless() {
        s.toast(example.title, tx);
    } else {
        let sound = sounds::chosen(s, "desktop_sound").filter(|_| !sounds::mutes(s));
        post(s, example, sound);
    }
}

/// How long a notification waits for its sound, which comes from Slack the first time.
const DOWNLOAD: Duration = Duration::from_secs(5);

/// Shows a notification with its sound, unless the system is not to disturb the user.
fn post(s: &State, mut banner: Banner, sound: Option<&'static Sound>) {
    if rune::is_headless() {
        return;
    }
    let Some((client, runtime)) = network(s) else {
        return;
    };
    runtime.spawn(async move {
        let file = match sound {
            Some(sound) => tokio::time::timeout(DOWNLOAD, sound.load(&client)).await,
            None => Ok(None),
        };
        let file = file.ok().flatten();
        let name = file.as_deref().and_then(Path::file_name);
        banner.sound = name.map(|name| name.to_string_lossy().into_owned());
        // The system's notification service can be slow to answer.
        std::thread::spawn(move || {
            banner.post();
            // macOS decides about the sound itself. If it shows nothing, it also plays nothing.
            if let Some(file) = file
                && !taut_banner::PLAYS
                && rune_notify::interruptions_allowed() != Some(false)
            {
                sounds::play_file(file, 1.0);
            }
        });
    });
}

fn shows_text(s: &State) -> bool {
    !s.store().pref_on("no_text_in_notifications", false)
}

/// Whether the user, their schedule or focus mode holds the notifications back.
pub fn is_paused(s: &State, now: i64) -> bool {
    s.link.paused > now || is_quiet(&s.store(), now) || crate::focus::is_on(s)
}

/// Why a message deserves no notification.
pub(crate) fn refused(s: &State, channel: &Id, message: &Message) -> Option<&'static str> {
    let store = s.store();
    let level = store.push_level(channel, "desktop");
    let own = store
        .channel_pref(channel, "desktop_push_enabled")
        .as_bool();
    let on = own.unwrap_or_else(|| store.pref_on("global_desktop_push_enabled", true));
    if !on || level == "nothing" {
        return Some("the channel sends none");
    }
    if !s.prefs.notifications || message.is_system() || message.ephemeral || message.is_deleted() {
        return Some("they are off, or this is no message of a person");
    }
    if message.user.as_ref() == Some(&store.me) {
        return Some("the user wrote it");
    }
    let muted = store.is_muted(channel);
    let thread = message.thread_ts.filter(|_| message.is_reply());
    let on_screen = s.is_watched(channel, thread);
    let followed = thread.is_some_and(|root| {
        store
            .message(channel, root)
            .is_some_and(|root| root.subscribed)
    });
    if on_screen {
        return Some("it is on the screen");
    }
    let author = message.user.as_deref().unwrap_or_default();
    if store.is_hidden(author) {
        return Some("the user hides its author");
    }
    let vip = store
        .pref_text("vip_users")
        .split(',')
        .any(|id| id == author);
    let now = times::now();
    if is_paused(s, now) && !(vip && store.pref_on("priority_dnd_override", false)) {
        return Some("notifications are paused");
    }
    let every_thread = *store.channel_pref(channel, "follow_all_threads") == true;
    let deserves = store.mentions_me(channel, message)
        || !muted
            && (followed && store.pref_on("threads_everything", true)
                || thread.is_some() && every_thread
                || thread.is_none() && level == "everything"
                || has_keyword(&store, &body::plain(s, &message.body)));
    if !deserves {
        return Some("it is not for the user");
    }
    let allowed = s.plugins.allow_notification(channel, message);
    (!allowed).then_some("a plugin stopped it")
}

/// How long a notification waits for the name of a person that Ruck does not know yet.
const PATIENCE: Duration = Duration::from_secs(3);

/// Something arrived and is in the store.
pub fn landed(s: &mut State, event: &Event) {
    if let Event::Message { channel, message } = event {
        let refused = refused(s, channel, message);
        otel::event("notification", |span| {
            span.set("not_because", refused);
        });
        trace::step("notification", refused.unwrap_or("shows"));
        if refused.is_none() {
            let waits = (channel.clone(), message.clone(), Instant::now());
            s.link.unnamed.push(waits);
            preload(s, channel, message);
        }
    }
    warm(s);
    if let Event::Message { channel, message } = event
        && s.is_watched(channel, None)
        && !message.is_reply()
        && !message.is_system()
        && message.user.as_ref() != Some(&s.store().me)
    {
        sounds::message(s, false);
    }
    let waiting = std::mem::take(&mut s.link.unnamed);
    for (channel, message, since) in waiting {
        let named = message.username.is_some()
            || message
                .user
                .as_ref()
                .is_none_or(|user| s.store().user(user).is_some());
        if named || since.elapsed() > PATIENCE {
            show(s, &channel, &message);
        } else {
            s.link.unnamed.push((channel, message, since));
        }
    }
}

/// How long the people of a preloaded conversation can take.
const WARMTH: Duration = Duration::from_secs(10);
/// About as many messages as fit on a large screen.
const SCREEN: usize = 30;

/// Loads the conversation of a notification and its thread, so that a click shows them at once.
fn preload(s: &mut State, channel: &Id, message: &Arc<Message>) {
    let thread = message.thread_ts.filter(|_| message.is_reply());
    let cmds = s.store_mut().preload(channel, message);
    for cmd in cmds {
        s.send(cmd);
    }
    let since = Instant::now();
    s.notifier.warming.push((channel.clone(), None, since));
    if thread.is_some() {
        s.notifier.warming.push((channel.clone(), thread, since));
    }
}

/// Loads the names and pictures of the preloaded messages that a click will show.
fn warm(s: &mut State) {
    let mut warming = std::mem::take(&mut s.notifier.warming);
    warming.retain(|(channel, thread, since)| {
        let store = s.store();
        let timeline = match thread {
            Some(root) => store.thread(channel, *root),
            None => store.timeline(channel),
        };
        let mut done = false;
        if let Some(timeline) = timeline.filter(|it| it.load == Load::Ready) {
            done = true;
            for message in timeline.messages.iter().rev().take(SCREEN) {
                let user = message.user.as_ref();
                let person = user.and_then(|id| store.user(id));
                done &= user.is_none() || person.is_some();
                // The pictures belong to the workspace that is open.
                if s.link.aside {
                    continue;
                }
                if let Some(url) = person.and_then(|person| person.avatar.as_deref()) {
                    s.pictures.get(url);
                }
                let files = message.files.iter().filter(|_| store.prefs.show_files);
                for file in files.filter(|file| file.is_image()) {
                    s.pictures.get(file.picture_url());
                }
            }
        }
        !done && since.elapsed() < WARMTH
    });
    s.notifier.warming = warming;
}

fn show(s: &mut State, channel: &Id, message: &Message) {
    let Some(banner) = compose(s, channel, message) else {
        return;
    };
    s.notifier.shown.insert(channel.clone());
    let sound = sounds::notify(s, channel, message);
    post(s, banner, sound);
}

/// Somebody asks the user to come into a huddle.
pub fn huddle(s: &mut State, channel: &Id, from: &Id) {
    let now = times::now();
    if !s.prefs.notifications || is_paused(s, now) {
        return;
    }
    let title = format!("{} invites you to a huddle", s.user_name(from));
    let banner = Banner {
        id: format!("{channel}-huddle"),
        title,
        body: place(s, channel),
        group: channel.to_string(),
        info: vec![("channel", channel.to_string())],
        sound: None,
    };
    s.notifier.shown.insert(channel.clone());
    post(s, banner, sounds::call(s));
}

fn compose(s: &State, channel: &Id, message: &Message) -> Option<Banner> {
    let author = ui::author(s, message);
    let direct = s.store().channel(channel)?.user.is_some();
    let title = match (direct, message.is_reply()) {
        (true, false) => author,
        (true, true) => format!("{author} in a thread"),
        (false, false) => format!("{author} in {}", place(s, channel)),
        (false, true) => format!("{author} in a thread in {}", place(s, channel)),
    };
    let team = s.store().team.clone();
    // Slack does the same where the user is in more than one workspace.
    let title = if s.places().len() > 1 || s.link.aside {
        let short = if team.domain.is_empty() {
            &team.name
        } else {
            &team.domain
        };
        format!("[{short}] {title}")
    } else {
        title
    };
    let mut text = body::plain(s, &message.body);
    if !shows_text(s) {
        text = "Sent a message".to_owned();
    } else if text.trim().is_empty() {
        let file = message.files.first().map(|file| file.label());
        let attached = message.attachments.first();
        let attached = attached.and_then(|attachment| attachment.title.as_deref());
        text = file.or(attached).unwrap_or("Sent a message").to_owned();
    }
    if let Some((end, _)) = text.char_indices().nth(MAX_TEXT) {
        text.truncate(end);
        text.push('…');
    }
    let mut info = vec![
        ("team", s.link.account.to_string()),
        ("channel", channel.to_string()),
        ("ts", message.ts.to_string()),
    ];
    if let Some(root) = message.thread_ts.filter(|_| message.is_reply()) {
        info.push(("thread", root.to_string()));
    }
    Some(Banner {
        id: format!("{channel}-{}", message.ts),
        title,
        body: text,
        group: channel.to_string(),
        info,
        sound: None,
    })
}

fn place(s: &State, channel: &Id) -> String {
    let name = s.channel_name(channel);
    let direct = s.store().channel(channel).is_some_and(|c| c.is_dm());
    if direct {
        name.to_string()
    } else {
        format!("#{name}")
    }
}

/// The user reads a conversation, so its notifications have done their work.
pub fn clear(s: &mut State, channel: &Id) {
    if s.notifier.shown.remove(channel) && !rune::is_headless() {
        let group = channel.to_string();
        std::thread::spawn(move || rune_notify::remove_group(&group));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store(prefs: &[(&'static str, &str)]) -> Store {
        let mut store = Store::default();
        for (name, value) in prefs {
            store.set_pref(name, *value);
        }
        store
    }

    #[test]
    fn keywords_are_whole_words() {
        let store = store(&[("global_keywords", "rust, 3D printer,")]);
        for found in ["I like Rust.", "the 3d printer is on fire", "(rust)"] {
            assert!(has_keyword(&store, found), "{found}");
        }
        for other in ["trusty", "3d print", "", "rusté"] {
            assert!(!has_keyword(&store, other), "{other}");
        }
    }

    #[test]
    fn the_schedule_can_cross_midnight() {
        // 1970 began on a Thursday, at midnight in UTC. The day here depends on the time zone.
        let at = |hour: i64| {
            let offset = i64::from(LocalTime::at(1_700_000_000_000).offset);
            let midnight = (1_700_000_000 + offset).div_euclid(86_400) * 86_400 - offset;
            midnight + hour * 3600
        };
        let night = [
            ("dnd_enabled", "true"),
            ("dnd_start_hour", "22:00"),
            ("dnd_end_hour", "08:00"),
        ];
        let store = self::store(&night);
        let quiet = [0, 7, 8, 12, 21, 22, 23].map(|hour| is_quiet(&store, at(hour)));
        assert_eq!(quiet, [true, true, false, false, false, true, true]);
        let day = [
            ("dnd_enabled", "true"),
            ("dnd_start_hour", "09:00"),
            ("dnd_end_hour", "17:00"),
        ];
        let store = self::store(&day);
        assert_eq!(
            [8, 9, 16, 17].map(|hour| is_quiet(&store, at(hour))),
            [false, true, true, false]
        );
        // 14 November 2023 was a Tuesday, so the Saturday is 4 days later.
        let weekdays = [
            ("dnd_enabled", "true"),
            ("dnd_days", "weekdays"),
            ("dnd_start_hour", "22:00"),
            ("dnd_end_hour", "08:00"),
        ];
        let store = self::store(&weekdays);
        assert!(!is_quiet(&store, at(12)));
        assert!(is_quiet(&store, at(12) + 4 * 86_400));
        // The Tuesday has hours of its own, the Wednesday is quiet and the Thursday is open.
        let custom = [
            ("dnd_enabled", "true"),
            ("dnd_days", "custom"),
            ("dnd_enabled_tuesday", "partial"),
            ("dnd_before_tuesday", "09:00"),
            ("dnd_after_tuesday", "17:00"),
            ("dnd_enabled_wednesday", "all_day"),
            ("dnd_enabled_thursday", "disabled"),
        ];
        let store = self::store(&custom);
        let quiet = [8, 9, 16, 18, 24 + 12, 48 + 3].map(|hour| is_quiet(&store, at(hour)));
        assert_eq!(quiet, [true, false, false, true, true, false]);
    }
}
