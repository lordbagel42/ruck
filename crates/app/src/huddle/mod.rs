//! Huddles: the call that the user is in, and what the app shows about the others.
//!
//! `ruck-huddle` holds the call on a thread of its own. Its events land in [`tick`]. The huddle
//! has a window of its own (`window.rs`); `parts.rs` draws what the main window shows of it.
//! `video.rs` holds the cameras and screens, `stage.rs` draws a shared screen, and `scenery.rs`
//! chooses what shows behind the user. `lobby.rs` is the window before the user goes in.

mod drawing;
mod health;
mod lobby;
pub mod moods;
pub mod panels;
mod parts;
pub mod scenery;
pub mod scenes;
mod stage;
#[cfg(test)]
mod tests;
pub mod themes;
pub mod video;
mod window;

pub use video::{Place, known_screens, own_camera, own_film, own_screen};
pub use window::TOOLBAR;

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ruck_huddle::{Call, Command, Credentials, Device, Devices, End, Fake, Voice, Way};
use ruck_plugins::huddle_json;
use ruck_slack::engine::{Cmd, Event};
use ruck_slack::huddles::{self, Entry, Huddle, Peer, ReactionKind, Transcript};
use ruck_slack::{Id, Ts, otel, trace};
use rune::{El, KeyEvent, SharedWindowSpec, TextEdit, Tx, WindowHandle};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Value, json};

pub use panels::{Panel, view as panel_view};
pub use parts::{bar, card, faces, header_button, invites, sidebar_mark};
pub use window::view as window_view;

use crate::menus::{self, Item, Row};
use crate::overlay::{self, Confirm};
use crate::sounds::{self, Cue};
use crate::state::State;
use crate::{feedback, icons::Icon, settings};

/// The key of the huddle's window.
pub const WINDOW: &str = "huddle";
pub const SMALL: (f32, f32) = (565.0, 356.0);
pub const LARGE: (f32, f32) = (1100.0, 760.0);
const LEAST: (f32, f32) = (420.0, 300.0);

/// A person counts as speaking for this many seconds after the last sound.
const SPEAKS: f64 = 0.3;
/// The loudness, from 0 to 1, from which somebody speaks.
const LOUD: f32 = 0.05;
/// How long news for the plugins waits for the names of its people.
const NAMES: Duration = Duration::from_secs(3);
/// How many seconds a reaction shows.
const REACTION: f64 = 5.0;
/// How often the others hear which sticker is on, and when a silent person's sticker goes, in
/// seconds. Slack's client uses the same times.
const REPEAT: f64 = 30.0;
const SILENT: f64 = 60.0;
/// How often the status is renewed, and how long Slack keeps it, in seconds.
const STATUS: f64 = 240.0;
const STATUS_LASTS: i64 = 300;
/// Slack warns before a huddle starts in a channel with more members than this.
const CROWD: u32 = 150;

pub const RAISED_HAND: &str = "raised_hand";

#[derive(Default)]
pub struct Ui {
    /// Whether the last view of the window was a small one.
    small: Cell<bool>,
    pub live: Option<Live>,
    lobby: Option<lobby::Lobby>,
    /// The time of the last [`tick`], in the main window and in the world.
    ticked: Option<(f64, Instant)>,
    /// Invitations that the user put away, by huddle.
    ignored: FxHashSet<String>,
    /// Who asked the user to come, by conversation.
    callers: FxHashMap<Id, Id>,
    pub window: Option<WindowHandle>,
    devices: Arc<Mutex<Known>>,
    /// What the plugins do not know yet, and since when it waits.
    news: RefCell<VecDeque<(Instant, Value)>>,
    /// The camera that the user looks at before the others see it.
    preview: Option<video::Preview>,
    scenery: scenery::Ui,
    /// What the user writes as the huddle's topic.
    topic: TextEdit,
    /// Whether the direct message that opens next starts a huddle.
    pub waits_for_dm: bool,
    checkup: health::Checkup,
    themes: themes::Themes,
    /// The part of the picker behind the smiley that was open last.
    mood: moods::Mood,
    /// Whether a scene already sent its guests.
    met: bool,
    /// Whether a scene still waits for its guests.
    pub stages: bool,
    /// How many videos the scene turned on.
    films: usize,
    /// Whether the main window shows the huddle's window, because a snapshot takes the main one.
    pub poses: bool,
}

/// What this machine has to hear, speak and show with, as it was at the last look.
#[derive(Clone, Default)]
struct Known {
    inputs: Vec<Device>,
    outputs: Vec<Device>,
    cameras: Vec<Device>,
    /// The screens to choose from. There are none when the system itself asks the user.
    screens: Vec<Device>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Link {
    Connecting,
    Good,
    Broken,
}

/// The huddle that the user is in.
pub struct Live {
    team: Id,
    /// The user in that workspace.
    me: Id,
    /// Whether another workspace is open.
    away: bool,
    pub channel: Id,
    /// The huddle's ID, once Slack gave the way in.
    pub room: String,
    attendee: String,
    credentials: Option<Credentials>,
    call: Option<Call>,
    events: Option<mpsc::Receiver<ruck_huddle::Event>>,
    pub link: Link,
    pub muted: bool,
    pub microphone: bool,
    /// The people as the call knows them, the user first.
    pub people: Vec<Person>,
    /// When each person spoke last.
    spoke: FxHashMap<Id, f64>,
    pub reactions: Vec<Reaction>,
    effects: Vec<moods::Effect>,
    stickers: FxHashMap<Id, (String, f64)>,
    pub thread: Option<Ts>,
    pub shows_thread: bool,
    /// The plugin whose tab shows in place of the thread.
    pub tab: Option<Rc<str>>,
    /// The user's own sticker.
    pub sticker: Option<String>,
    pub hides_self: bool,
    /// The people that the user pinned to the first tiles.
    pub pins: Vec<Id>,
    pub page: usize,
    pub videos: video::Videos,
    pub health: Option<ruck_huddle::Health>,
    /// For how many seconds the connection was bad without a pause.
    faulty: u32,
    /// How loud the microphone is while the connection panel shows it, from 0 to 1.
    voice: f32,
    /// Whether the user turned all cameras off, and whether their own was on before that or before
    /// they went in.
    pub audio_only: bool,
    had_camera: bool,
    pub look: stage::Look,
    pub drawing: drawing::Drawing,
    repeat_at: f64,
    status_at: f64,
    /// Whether Ruck wrote the status that others see.
    wrote_status: bool,
    count: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Person {
    pub user: Id,
    pub muted: bool,
    /// One for each device that the person joined on.
    attendees: Vec<String>,
}

pub struct Reaction {
    pub id: u64,
    pub user: Id,
    /// The name of an emoji, or the address of a GIF.
    pub emoji: String,
    pub gif: bool,
    until: f64,
}

impl Live {
    pub fn is_speaking(&self, user: &str) -> bool {
        self.spoke.contains_key(user)
    }

    pub fn sticker_of(&self, user: &str) -> Option<&str> {
        self.stickers.get(user).map(|(emoji, _)| emoji.as_str())
    }

    fn send(&self, command: Command) {
        if let Some(call) = &self.call {
            call.send(command);
        }
    }

    fn tell(&self, topic: &str, peer: &Peer) {
        self.send(Command::Send {
            topic: topic.to_owned(),
            data: peer.write(),
            lifetime_ms: 0,
        });
    }

    fn tell_sticker(&self, me: &str) {
        let sticker = self.sticker.as_deref();
        let peer = Peer::sticker(&self.room, me, sticker, unix_ms());
        self.tell(huddles::STAYS, &peer);
    }
}

fn unix_ms() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |now| now.as_millis() as i64)
}

/// Whether the user is in the huddle of this conversation, or on the way there.
pub fn is_in(s: &State, channel: &str) -> bool {
    let live = s.huddle.live.as_ref();
    live.is_some_and(|live| *live.channel == *channel && live.team == s.link.account)
}

/// Runs something in the workspace of the huddle, which goes on while another one is open.
/// Returns nothing if there is no huddle or its workspace is gone.
fn at_home<R>(s: &mut State, run: impl FnOnce(&mut State) -> R) -> Option<R> {
    let team = s.huddle.live.as_ref()?.team.clone();
    s.at(&team, run)
}

fn draw_at_home(s: &State, draw: impl FnOnce(&State) -> El) -> El {
    let live = s.huddle.live.as_ref();
    let el = live.and_then(|live| s.draw_at(&live.team, draw));
    el.unwrap_or_else(rune::el)
}

/// Opens the workspace of the huddle.
fn go_home(s: &mut State, tx: &mut Tx) {
    if let Some(team) = s.huddle.live.as_ref().map(|live| live.team.clone()) {
        s.open_workspace(&team, tx);
    }
}

/// Whether the view draws the huddle's own window.
pub fn is_window(s: &State, cx: &rune::Cx<State>) -> bool {
    s.huddle.poses || cx.window_key() == Some(WINDOW)
}

// ---- coming and going ----

/// Starts or joins the huddle of a conversation. Asks first where that calls many people, or
/// where it ends another huddle for the user.
pub fn enter(s: &mut State, channel: &Id, tx: &mut Tx) {
    enter_from(s, channel, None, tx);
}

/// Starts a huddle about a thread, whose replies show beside it. Joins the one that runs.
pub fn enter_from(s: &mut State, channel: &Id, thread: Option<Ts>, tx: &mut Tx) {
    if is_in(s, channel) {
        return show_window(s, tx);
    }
    let (runs, members, warns, preview) = {
        let store = s.store();
        let known = store.channel(channel);
        (
            store.huddle(channel).is_some(),
            known.and_then(|known| known.members).unwrap_or(0),
            store.pref_on("huddles_show_shouty_rooster", false),
            store.pref_on(lobby::PREF, true),
        )
    };
    let place = crate::ui::place_name(s, channel);
    let ask = if s.huddle.live.is_some() {
        Some((
            "Switch huddles?",
            format!("You leave the huddle that you are in and go to the one in {place}."),
            "Switch",
        ))
    } else if warns && !runs && members > CROWD {
        Some((
            "Start a huddle here?",
            format!("{place} has {members} members. They all see that a huddle is happening."),
            "Start huddle",
        ))
    } else if runs && !preview {
        Some((
            "Join huddle?",
            format!("Join the huddle in {place}?"),
            "Join",
        ))
    } else {
        None
    };
    let Some((title, text, ok)) = ask else {
        return if preview {
            lobby::open(s, channel, thread, tx);
        } else {
            go_in(s, channel, thread, tx);
        };
    };
    let channel = channel.clone();
    let confirm = Confirm {
        title: title.into(),
        text,
        ok: ok.into(),
        danger: false,
        run: Rc::new(move |s, tx| go_in(s, &channel, thread, tx)),
    };
    overlay::confirm(s, confirm);
}

/// Says yes to an invitation, which asks nothing more, as in Slack.
pub fn accept(s: &mut State, channel: &Id, tx: &mut Tx) {
    if s.huddle.live.is_some() {
        enter(s, channel, tx);
    } else {
        go_in(s, channel, None, tx);
    }
}

/// Goes into a huddle with people, in the direct message with them.
pub fn enter_with(s: &mut State, people: &[Id], tx: &mut Tx) {
    match s.direct_with(people) {
        Some(dm) => enter(s, &dm, tx),
        None => {
            s.huddle.waits_for_dm = true;
            s.send(Cmd::OpenDm(people.to_vec()));
        }
    }
}

fn go_in(s: &mut State, channel: &Id, thread: Option<Ts>, tx: &mut Tx) {
    if s.huddle.live.is_some() {
        leave(s, tx);
    }
    lobby::clear(s);
    let me = s.store().me.clone();
    let muted = s.store().pref_on("huddles_mute_by_default", false);
    let team = s.link.account.clone();
    s.huddle.live = Some(Live {
        team,
        me: me.clone(),
        away: false,
        channel: channel.clone(),
        room: String::new(),
        attendee: String::new(),
        credentials: None,
        call: None,
        events: None,
        link: Link::Connecting,
        muted,
        microphone: true,
        people: vec![Person {
            user: me,
            muted,
            attendees: Vec::new(),
        }],
        spoke: FxHashMap::default(),
        reactions: Vec::new(),
        effects: Vec::new(),
        stickers: FxHashMap::default(),
        thread: None,
        shows_thread: true,
        tab: None,
        sticker: None,
        hides_self: false,
        pins: Vec::new(),
        page: 0,
        videos: video::Videos::default(),
        health: None,
        faulty: 0,
        voice: 0.0,
        audio_only: false,
        had_camera: false,
        look: stage::Look::default(),
        drawing: drawing::Drawing::default(),
        repeat_at: 0.0,
        status_at: f64::INFINITY,
        wrote_status: false,
        count: 0,
    });
    themes::load(s);
    s.huddle.callers.remove(channel);
    s.send(Cmd::JoinHuddle {
        channel: channel.clone(),
        thread,
    });
    look_for_devices(s);
    show_window(s, tx);
}

/// Slack answered with the way into the huddle.
fn came_in(s: &mut State, entry: Entry, tx: &mut Tx) {
    let devices = devices(s);
    let waker = s.waker.clone();
    let Some(live) = &mut s.huddle.live else {
        return;
    };
    let credentials = Credentials {
        attendee: entry.attendee.clone(),
        token: entry.token,
        signaling_url: entry.signaling_url,
        audio_host: entry.audio_host,
    };
    let (sender, events) = mpsc::channel();
    live.credentials = Some(credentials.clone());
    let call = ruck_huddle::join(credentials, devices, live.muted, move |event| {
        // The window can be gone before the call hears that it is over.
        let _ = sender.send(event);
        if let Some(waker) = &waker {
            waker();
        }
    });
    let call = match call {
        Ok(call) => call,
        Err(error) => {
            leave(s, tx);
            return s.toast(format!("Could not join the huddle. {error}"), tx);
        }
    };
    live.room.clone_from(&entry.huddle.id);
    live.attendee = entry.attendee;
    live.thread = entry.huddle.thread;
    live.call = Some(call);
    live.events = Some(events);
    let films = std::mem::take(&mut live.had_camera);
    // Slack can leave out the room.
    let known = Some(entry.huddle).filter(|huddle| huddle.started > 0);
    *s.shared.huddle.borrow_mut() = known;
    emit(s, json!({"type": "enter"}));
    if films {
        video::use_camera(s, s.prefs.camera.clone(), tx);
    }
}

/// Tells the plugins what changed in the huddle that the user is in.
fn tell_plugins(s: &State, huddle: &Huddle, by: Option<&Id>, joined: Option<bool>) {
    let before = s.shared.huddle.replace(Some(huddle.clone()));
    let by = by.map(Id::as_str);
    match (joined, before) {
        (Some(joined), _) => {
            let kind = if joined { "join" } else { "leave" };
            emit(s, json!({"type": kind, "user": by}));
        }
        (None, Some(before)) if before != *huddle && huddle.is_open() => {
            let (before, now) = (huddle_json(&before), huddle_json(huddle));
            let mut change = json!({"type": "room", "before": before, "now": now});
            if let Some(by) = by {
                change["by"] = by.into();
            }
            emit(s, change);
        }
        _ => {}
    }
}

/// Tells the plugins, in order, and each time only once the people in the news have their names.
/// A plugin that writes a line about somebody would else call them "Someone".
fn emit(s: &State, change: Value) {
    if s.plugins.listens("huddle") {
        s.huddle
            .news
            .borrow_mut()
            .push_back((Instant::now(), change));
        flush(s);
    }
}

/// Returns whether news still waits.
fn flush(s: &State) -> bool {
    loop {
        let next = {
            let mut news = s.huddle.news.borrow_mut();
            let Some((at, change)) = news.front() else {
                return false;
            };
            let store = s.store();
            let people = people_in(change).into_iter();
            let strangers: Vec<&str> = people.filter(|id| store.user(id).is_none()).collect();
            if !strangers.is_empty() && at.elapsed() < NAMES {
                strangers.iter().for_each(|id| store.want(id));
                return true;
            }
            drop(strangers);
            news.pop_front()
        };
        if let Some((_, change)) = next {
            s.plugins.emit_huddle(&change);
        }
    }
}

/// The people that a plugin can write about.
fn people_in(change: &Value) -> Vec<&str> {
    let named = ["user", "by"]
        .iter()
        .filter_map(|key| change[*key].as_str());
    let lists = ["invites", "knocks"].iter();
    let lists = lists.filter_map(|key| change["now"][*key].as_object());
    named
        .chain(lists.flat_map(|list| list.keys().map(String::as_str)))
        .filter(|id| !id.is_empty())
        .collect()
}

pub fn devices(s: &State) -> Devices {
    if rune::is_headless() || cfg!(test) {
        return Devices {
            fake: Some(Fake {
                voice: Voice::Silence,
                ..Fake::default()
            }),
            ..Devices::default()
        };
    }
    Devices {
        input: s.prefs.microphone.clone(),
        output: s.prefs.speaker.clone(),
        keeps_gain: s.prefs.keeps_gain,
        keeps_noise: s.prefs.keeps_noise,
        ..Devices::default()
    }
}

/// Whether this machine has a microphone, as far as the app knows.
pub fn has_microphone(s: &State) -> bool {
    let known = s.huddle.devices.lock();
    rune::is_headless() || cfg!(test) || known.is_ok_and(|known| !known.inputs.is_empty())
}

/// The cameras that the system knows.
pub fn known_cameras(s: &State) -> Vec<Device> {
    let known = s.huddle.devices.lock().unwrap_or_else(|p| p.into_inner());
    known.cameras.clone()
}

pub fn has_camera(s: &State) -> bool {
    !known_cameras(s).is_empty()
}

/// Asks the system for its microphones, speakers, cameras and screens, which can take a while.
pub fn look_for_devices(s: &State) {
    if rune::is_headless() || cfg!(test) {
        s.huddle
            .devices
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .cameras = video::cameras();
        return;
    }
    let (known, waker) = (s.huddle.devices.clone(), s.waker.clone());
    std::thread::spawn(move || {
        let (inputs, outputs) = ruck_huddle::audio::list();
        let cameras = video::cameras();
        let screens = ruck_huddle::screens();
        *known.lock().unwrap_or_else(|p| p.into_inner()) = Known {
            inputs,
            outputs,
            cameras,
            screens,
        };
        if let Some(waker) = waker {
            waker();
        }
    });
}

pub fn leave(s: &mut State, tx: &mut Tx) {
    let Some(live) = s.huddle.live.take() else {
        return;
    };
    live.send(Command::Leave);
    *s.shared.huddle.borrow_mut() = None;
    if !live.room.is_empty() {
        // What still waits is about a huddle that is over.
        s.huddle.news.borrow_mut().clear();
        emit(s, json!({"type": "exit"}));
        sounds::huddle(s, Cue::Leave { own: true });
    }
    if !live.room.is_empty() {
        let team = live.team.clone();
        // The media server tells Slack that the user left.
        s.at(&team, |s| clear_status(s, &live));
    }
    if let Some(window) = s.huddle.window.take() {
        window.close();
    }
    overlay::moved(s, false);
    tx.instant();
}

/// The media server ended the call.
fn ended(s: &mut State, end: &End, tx: &mut Tx) {
    leave(s, tx);
    let news = match end {
        End::Left => return,
        End::Over => "The huddle ended".to_owned(),
        End::Removed => "You were removed from the huddle".to_owned(),
        End::Elsewhere => "You joined this huddle on another device".to_owned(),
        End::Failed(why) => format!("The huddle stopped. {why}"),
    };
    s.toast(news, tx);
}

// ---- status ----

fn profile(s: &mut State, profile: serde_json::Value) {
    let params = vec![("profile", profile.to_string())];
    s.ask("users.profile.set", params, |_, _, _| {});
}

/// Tells the workspace that the user is in a huddle.
fn renew_status(s: &mut State, now: f64) {
    let writes = s.store().pref_on("huddles_set_status", false);
    let free = {
        let store = s.store();
        let me = store.user(&store.me);
        me.is_none_or(|me| me.status_text.is_empty() && me.status_emoji.is_empty())
    };
    let Some(live) = &mut s.huddle.live else {
        return;
    };
    let first = live.status_at.is_infinite();
    live.status_at = now + STATUS;
    let mut fields = serde_json::json!({
        "huddle_state": "in_a_huddle",
        "huddle_state_expiration_ts": unix_ms() / 1000 + STATUS_LASTS,
        "huddle_state_call_id": live.room,
    });
    if first && writes && free {
        live.wrote_status = true;
        fields["status_emoji"] = ":headphones:".into();
        fields["status_text"] = "In a huddle".into();
        fields["status_expiration"] = 0.into();
    }
    profile(s, fields);
}

fn clear_status(s: &mut State, live: &Live) {
    let mut fields = serde_json::json!({
        "huddle_state": "default_unset",
        "huddle_state_expiration_ts": 0,
        "huddle_state_call_id": "",
    });
    if live.wrote_status {
        fields["status_emoji"] = "".into();
        fields["status_text"] = "".into();
    }
    profile(s, fields);
}

// ---- events ----

/// Something arrived from Slack and is in the store.
pub fn landed(s: &mut State, event: &Event, tx: &mut Tx) {
    match event {
        Event::HuddleEntry { channel, entry } => {
            if !is_in(s, channel) {
                return;
            }
            match entry {
                Ok(entry) => came_in(s, (**entry).clone(), tx),
                Err(error) => {
                    let error = error.to_string();
                    leave(s, tx);
                    s.toast(format!("Could not join the huddle. {error}"), tx);
                }
            }
        }
        Event::Huddle { huddle, by, joined } => {
            let live = s.huddle.live.as_ref();
            if live.is_some_and(|live| live.room == huddle.id) {
                tell_plugins(s, huddle, by.as_ref(), *joined);
            }
            if let Some(live) = &mut s.huddle.live
                && live.room == huddle.id
                && huddle.thread.is_some()
            {
                live.thread = huddle.thread;
            }
            if !huddle.is_open() {
                s.huddle.ignored.remove(&huddle.id);
                s.huddle.callers.remove(&huddle.channel);
            }
        }
        Event::DmOpened(channel) if std::mem::take(&mut s.huddle.waits_for_dm) => {
            enter(s, channel, tx);
        }
        Event::HuddleInvite { channel, from } => {
            if !is_in(s, channel) {
                s.huddle.callers.insert(channel.clone(), from.clone());
                crate::notify::huddle(s, channel, from);
            }
        }
        Event::HuddleInviteGone(channel) => {
            s.huddle.callers.remove(channel);
        }
        _ => {}
    }
}

/// Loads the huddle's thread when it becomes known, and again if the store let go of it.
fn load_thread(s: &mut State) -> bool {
    let live = s.huddle.live.as_ref();
    let Some((channel, root)) = live.and_then(|live| Some((live.channel.clone(), live.thread?)))
    else {
        return false;
    };
    if s.store().thread(&channel, root).is_some() {
        return false;
    }
    let cmd = s.store_mut().open_thread(&channel, root);
    s.send(cmd);
    true
}

/// The time that [`tick`] counts in, for what the user does in either window. Each window has a
/// clock of its own, so `Tx::clock` is another time in the huddle's window. The main window must
/// look again at what is due, and this wakes it.
pub fn clock(s: &State) -> f64 {
    if let Some(waker) = &s.waker {
        waker();
    }
    let Some((now, at)) = s.huddle.ticked else {
        return 0.0;
    };
    let made_up = rune::is_headless() || cfg!(test);
    now + if made_up {
        0.0
    } else {
        at.elapsed().as_secs_f64()
    }
}

/// Takes what the call says, and does what is due. Returns whether anything changed.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    s.huddle.ticked = Some((now, Instant::now()));
    let open = s.link.account.clone();
    let looked = video::tick_preview(s) | lobby::tick(s);
    let Some(live) = &mut s.huddle.live else {
        return looked;
    };
    let away = live.team != open;
    let moved = std::mem::replace(&mut live.away, away) != away;
    let changed = at_home(s, |s| tick_at_home(s, now, tx));
    changed.map_or_else(
        || {
            // Slack ended the session, or the user removed the workspace.
            leave(s, tx);
            true
        },
        |changed| changed | moved | looked,
    )
}

fn tick_at_home(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let Some(live) = &s.huddle.live else {
        return false;
    };
    let away = live.away;
    let events: Vec<_> = live
        .events
        .iter()
        .flat_map(|events| events.try_iter())
        .collect();
    let mut changed = false;
    for event in events {
        changed |= heard(s, event, now, tx);
    }
    // A workspace that is not open keeps no threads.
    changed |= !away && load_thread(s);
    changed |= video::tick(s, now, tx);
    changed |= scenery::tick(s, tx);
    health::tick(s, now, tx);
    if flush(s) {
        tx.wake_at(now + 0.1);
    }
    let me = s.store().me.clone();
    let Some(live) = &mut s.huddle.live else {
        return true;
    };
    let (speakers, reactions) = (live.spoke.len(), live.reactions.len());
    let effects = live.effects.len();
    live.effects.retain(|effect| effect.until > now);
    changed |= effects != live.effects.len();
    live.spoke.retain(|_, at| now - *at < SPEAKS);
    live.reactions.retain(|reaction| reaction.until > now);
    changed |= speakers != live.spoke.len() || reactions != live.reactions.len();
    let (drawn, due) = live.drawing.tick(now);
    changed |= drawn;
    if let Some(due) = due {
        tx.wake_at(due);
    }
    let renews = live.status_at <= now;
    if live.link == Link::Good {
        if live.repeat_at <= now {
            live.repeat_at = now + REPEAT;
            if live.sticker.is_some() {
                live.tell_sticker(&me);
            }
            let stickers = live.stickers.len();
            let own = &me;
            live.stickers
                .retain(|user, (_, at)| user == own || now - *at < SILENT);
            changed |= stickers != live.stickers.len();
        }
        tx.wake_at(live.repeat_at);
    }
    let speech = live.spoke.values().map(|at| at + SPEAKS);
    let marks = live.reactions.iter().map(|reaction| reaction.until);
    let marks = marks.chain(live.effects.iter().map(|effect| effect.until));
    if let Some(due) = speech.chain(marks).reduce(f64::min) {
        tx.wake_at(due);
    }
    if renews {
        renew_status(s, now);
    }
    changed
}

/// Traces each step of every call, with all frames of its signaling socket. It happens on the
/// thread of the call, so the times are exact, and the window does not wake for it.
pub fn trace_steps() {
    ruck_huddle::observe(|step| {
        let name = match step.way {
            Way::Sent => "huddle sent",
            Way::Received => "huddle received",
            Way::Inside => "huddle step",
        };
        otel::event(name, |span| {
            span.known("what", &step.what)
                .set("attendee", &step.attendee)
                .set("connection", step.connection);
            for (key, value) in &step.details {
                span.set(key, value);
            }
        });
    });
}

fn heard(s: &mut State, event: ruck_huddle::Event, now: f64, tx: &mut Tx) -> bool {
    use ruck_huddle::Event as Heard;
    let me = s.store().me.clone();
    let Some(live) = &mut s.huddle.live else {
        return false;
    };
    // The call itself traces its health, with more numbers.
    if !matches!(event, Heard::Levels(_) | Heard::Heard(_) | Heard::Health(_)) {
        otel::event("huddle", |span| {
            span.set("room", &live.room).debug("event", &event);
        });
    }
    match &event {
        Heard::Connected => trace::step("huddle", "connected"),
        Heard::Reconnecting(_) => trace::step("huddle", "connection broke"),
        Heard::Microphone(false) => trace::step("huddle", "no microphone"),
        Heard::Ended(_) => trace::step("huddle", "ended"),
        _ => {}
    }
    match event {
        Heard::Connected => {
            let first = live.status_at.is_infinite();
            live.link = Link::Good;
            // The others answer with the stickers that they have on.
            live.tell(huddles::STAYS, &Peer::ask(&live.room, &me));
            if first {
                renew_status(s, now);
                sounds::huddle(s, Cue::Join { own: true });
            }
        }
        Heard::Reconnecting(_) => live.link = Link::Broken,
        Heard::Health(health) => return health::heard(s, health),
        Heard::Heard(level) => return health::listened(s, level),
        Heard::People(people) => {
            let mut list: Vec<Person> = Vec::with_capacity(people.len());
            for person in people {
                let Some(user) = huddles::attendee_user(&person.user) else {
                    continue;
                };
                let muted = person.muted;
                match list.iter_mut().find(|known| known.user == user) {
                    // The same person on 2 devices is muted when both are.
                    Some(known) => {
                        known.muted &= muted;
                        known.attendees.push(person.attendee);
                    }
                    None => list.push(Person {
                        user,
                        muted,
                        attendees: vec![person.attendee],
                    }),
                }
            }
            if !list.iter().any(|person| person.user == me) {
                let muted = live.muted;
                list.push(Person {
                    user: me.clone(),
                    muted,
                    attendees: Vec::new(),
                });
            }
            // Those who were here keep their places.
            let place = |person: &Person| {
                let at = live
                    .people
                    .iter()
                    .position(|known| known.user == person.user);
                (person.user != me, at.unwrap_or(usize::MAX))
            };
            list.sort_by_key(place);
            live.stickers
                .retain(|user, _| list.iter().any(|person| person.user == *user));
            if live.people == list {
                return false;
            }
            for person in &list {
                s.shared.store.borrow().want(&person.user);
            }
            let before = std::mem::replace(&mut live.people, list);
            drawing::left(live);
            drawing::offer(live);
            // Those who were here before the user make no sound, because the user's own just did.
            let has_new = |old: &[Person], new: &[Person]| {
                let is_new = |person: &Person| old.iter().all(|one| one.user != person.user);
                new.iter().any(is_new)
            };
            let joined = has_new(&before, &live.people);
            let left = has_new(&live.people, &before);
            if joined {
                sounds::huddle(s, Cue::Join { own: false });
            }
            if left {
                sounds::huddle(s, Cue::Leave { own: false });
            }
        }
        Heard::Levels(levels) => {
            let mut changed = false;
            for (attendee, level) in levels {
                if level < LOUD {
                    continue;
                }
                let mut people = live.people.iter();
                if let Some(person) = people.find(|one| one.attendees.contains(&attendee)) {
                    changed |= live.spoke.insert(person.user.clone(), now).is_none();
                }
            }
            return changed;
        }
        Heard::Message(message) if message.topic == huddles::TRANSCRIPT => {
            let news = Transcript::read(&message.data);
            let events = news.into_iter().flat_map(|news| news.events);
            for status in events.filter_map(|event| event.status) {
                if let Some(on) = status.runs() {
                    emit(
                        s,
                        json!({
                            "type": "transcription", "on": on,
                            "language": status.language(), "at": status.at_ms,
                        }),
                    );
                }
            }
            return false;
        }
        Heard::Message(message) => {
            let (Some(from), Some(peer)) = (
                huddles::attendee_user(&message.user),
                Peer::read(&message.data),
            ) else {
                return false;
            };
            return told(s, &from, &message.attendee, &peer, now);
        }
        Heard::Microphone(works) => live.microphone = works,
        Heard::Unheard => video::unheard(s, tx),
        Heard::Videos(videos) => video::came(s, videos),
        Heard::Film(news) => video::filmed(s, news, tx),
        Heard::Ended(end) => ended(s, &end, tx),
    }
    true
}

/// Another person sent something over the call.
fn told(s: &mut State, from: &Id, attendee: &str, peer: &Peer, now: f64) -> bool {
    let me = s.store().me.clone();
    let Some(live) = &mut s.huddle.live else {
        return false;
    };
    if let Some(draw) = &peer.draw {
        live.drawing.take(attendee, from, draw, now);
        return true;
    }
    if let Some(allows) = &peer.allows {
        live.drawing.allow(attendee, allows.drawing);
        return true;
    }
    if let Some(reaction) = &peer.reaction
        && reaction.kind == ReactionKind::Effect as i32
    {
        moods::play(live, &reaction.emoji, now);
        react_from(live, from, &reaction.emoji, now);
        sounds::huddle(s, Cue::Reaction { effect: true });
        return true;
    }
    if let Some(reaction) = &peer.reaction
        && reaction.kind == ReactionKind::Gif as i32
    {
        show_gif(live, from, &reaction.emoji, now);
        return true;
    }
    if let Some(reaction) = &peer.reaction
        && reaction.kind == ReactionKind::Standard as i32
    {
        react_from(live, from, &reaction.emoji, now);
        let emoji = reaction.emoji.trim_matches(':');
        emit(
            s,
            json!({"type": "reaction", "user": &**from, "emoji": emoji}),
        );
        sounds::huddle(s, Cue::Reaction { effect: false });
        return true;
    }
    if let Some(state) = &peer.state
        && *from != me
    {
        let emoji = state
            .get_sticker()
            .map(|emoji| emoji.trim_matches(':').to_owned());
        let before = match &emoji {
            Some(emoji) => live.stickers.insert(from.clone(), (emoji.clone(), now)),
            None => live.stickers.remove(from),
        };
        // The others repeat what they have on.
        if before.map(|(emoji, _)| emoji) != emoji {
            tell_sticker(s, from, emoji.as_deref());
        }
        return true;
    }
    if peer.gone.is_some() {
        return live.stickers.remove(from).is_some();
    }
    if peer.query.is_some() && live.sticker.is_some() {
        live.tell_sticker(&me);
    }
    if let Some(kick) = &peer.kick {
        emit(s, json!({"type": "kick", "by": &**from, "user": kick.user}));
    }
    let (Some(whom), Some(live)) = (peer.mute.as_ref().map(|whom| &whom.peer), &s.huddle.live)
    else {
        return false;
    };
    let mutes_user = *whom == live.attendee;
    let user = if mutes_user {
        Some(me)
    } else {
        let mut people = live.people.iter();
        let person = people.find(|person| person.attendees.contains(whom));
        person.map(|person| person.user.clone())
    };
    if mutes_user && live.muted {
        return false;
    }
    if mutes_user {
        set_muted(s, true);
    }
    if let Some(user) = user {
        tell_mute(s, from, &user);
    }
    mutes_user
}

fn tell_mute(s: &State, by: &Id, user: &Id) {
    emit(s, json!({"type": "mute", "by": &**by, "user": &**user}));
}

fn tell_sticker(s: &State, user: &Id, emoji: Option<&str>) {
    emit(
        s,
        json!({"type": "sticker", "user": &**user, "emoji": emoji}),
    );
}

fn react_from(live: &mut Live, user: &Id, emoji: &str, now: f64) {
    live.count += 1;
    live.reactions.push(Reaction {
        id: live.count,
        user: user.clone(),
        emoji: emoji.trim_matches(':').to_owned(),
        gif: false,
        until: now + REACTION,
    });
    if live.reactions.len() > 8 {
        live.reactions.remove(0);
    }
}

/// Shows a GIF over the person's tile, and small among the reactions.
fn show_gif(live: &mut Live, user: &Id, url: &str, now: f64) {
    react_from(live, user, url, now);
    if let Some(reaction) = live.reactions.last_mut() {
        reaction.gif = true;
    }
}

// ---- what the user does ----

pub fn set_muted(s: &mut State, muted: bool) {
    if let Some(live) = &mut s.huddle.live {
        let me = live.me.clone();
        live.muted = muted;
        live.send(Command::Mute(muted));
        for person in live.people.iter_mut().filter(|person| person.user == me) {
            person.muted = muted;
        }
        if muted {
            live.spoke.remove(&me);
        }
    }
}

pub fn toggle_mute(s: &mut State) {
    if let Some(live) = &s.huddle.live {
        let muted = !live.muted;
        set_muted(s, muted);
    }
}

/// Puts a sticker on the user's own tile. The same one again takes it off.
pub fn set_sticker(s: &mut State, emoji: &str) {
    let now = clock(s);
    if let Some(live) = &mut s.huddle.live {
        let me = live.me.clone();
        live.sticker = (live.sticker.as_deref() != Some(emoji)).then(|| emoji.to_owned());
        match &live.sticker {
            Some(emoji) => live.stickers.insert(me.clone(), (emoji.clone(), now)),
            None => live.stickers.remove(&me),
        };
        live.tell_sticker(&me);
        let sticker = live.sticker.clone();
        tell_sticker(s, &me, sticker.as_deref());
    }
}

pub fn react(s: &mut State, emoji: &str) {
    let now = clock(s);
    if let Some(live) = &mut s.huddle.live {
        let me = live.me.clone();
        let peer = Peer::react(&live.attendee, emoji, ReactionKind::Standard);
        live.tell(huddles::MOMENTS, &peer);
        react_from(live, &me, emoji, now);
        emit(s, json!({"type": "reaction", "user": &*me, "emoji": emoji}));
        sounds::huddle(s, Cue::Reaction { effect: false });
    }
}

/// Asks another person to mute. Their own client does it.
fn ask_to_mute(s: &State, user: &Id) {
    let Some(live) = &s.huddle.live else { return };
    let person = live.people.iter().find(|person| person.user == *user);
    for attendee in person.into_iter().flat_map(|person| &person.attendees) {
        let peer = Peer {
            mute: Some(huddles::Whom {
                peer: attendee.clone(),
            }),
            from: live.attendee.clone(),
            ..Peer::default()
        };
        live.tell(huddles::MOMENTS, &peer);
    }
    tell_mute(s, &live.me, user);
}

fn use_device(s: &mut State, input: bool, id: Option<String>) {
    if input {
        s.prefs.microphone = id;
    } else {
        s.prefs.speaker = id;
    }
    use_devices(s);
}

/// Uses the devices of the preferences from now on.
pub fn use_devices(s: &State) {
    let devices = devices(s);
    settings::use_devices(s, &devices);
    lobby::follow(s, &devices);
    if let Some(live) = &s.huddle.live {
        live.send(Command::Devices(devices));
    }
}

/// Asks a person to come into the huddle.
pub fn invite(s: &mut State, user: &Id) {
    let Some(live) = &s.huddle.live else { return };
    let params = vec![
        ("channel_id", live.channel.to_string()),
        ("room_id", live.room.clone()),
        ("user_id", user.to_string()),
    ];
    at_home(s, |s| {
        let name = s.user_name(user);
        s.ask("rooms.notifyMember", params, move |s, result, tx| {
            s.toast(
                match result {
                    Ok(_) => format!("{name} was asked to join"),
                    Err(error) => format!("Could not ask {name} to join. {error}"),
                },
                tx,
            );
        });
    });
}

/// The huddles to which the user is invited, with the person who asked.
pub fn ringing(s: &State) -> Vec<(Id, String, Id)> {
    let store = s.store();
    let mut out: Vec<_> = store
        .huddles()
        .filter(|huddle| !is_in(s, &huddle.channel) && !s.huddle.ignored.contains(&huddle.id))
        .filter_map(|huddle| {
            let caller = s.huddle.callers.get(&huddle.channel);
            let rings = caller.is_some() || huddle.rings(&store.me);
            let from = caller.unwrap_or(&huddle.started_by).clone();
            rings.then(|| (huddle.channel.clone(), huddle.id.clone(), from))
        })
        .collect();
    out.sort();
    out
}

pub fn decline(s: &mut State, channel: &Id, room: &str) {
    s.huddle.ignored.insert(room.to_owned());
    s.huddle.callers.remove(channel);
    let params = vec![
        ("channel_id", channel.to_string()),
        ("room_id", room.to_owned()),
        ("response", "decline".to_owned()),
    ];
    s.ask("rooms.inviteResponse", params, |_, _, _| {});
}

pub fn link(s: &State, channel: &Id) -> String {
    let store = s.store();
    let known = store.huddle(channel).map(|huddle| huddle.link.clone());
    known
        .filter(|link| !link.is_empty())
        .unwrap_or_else(|| format!("https://app.slack.com/huddle/{}/{channel}", store.team.id))
}

/// What the arrow beside the huddle button offers.
pub fn menu_rows(s: &State, channel: &Id) -> Vec<Row> {
    let (to, from) = (channel.clone(), channel.clone());
    let mut rows = Vec::new();
    if is_in(s, channel) {
        rows.push(Item::new("Open huddle window", Icon::External, show_window).into());
        rows.push(Item::new("Leave huddle", Icon::Headphones, leave).into());
    } else {
        let label = if s.store().huddle(channel).is_some() {
            "Join Huddle"
        } else {
            "Start Huddle"
        };
        rows.push(Item::new(label, Icon::Headphones, move |s, tx| enter(s, &to, tx)).into());
    }
    rows.push(
        Item::new("Copy huddle link", Icon::Link, move |s, tx| {
            let link = link(s, &from);
            menus::copy(s, link, "the link", tx);
        })
        .into(),
    );
    rows
}

pub fn people_count(count: usize) -> String {
    match count {
        1 => "1 person".to_owned(),
        count => format!("{count} people"),
    }
}

// ---- the window ----

/// Opens the huddle's window, or brings it to the front.
pub fn show_window(s: &mut State, tx: &mut Tx) {
    let place = s
        .huddle
        .lobby
        .as_ref()
        .map(|lobby| (lobby.place(), lobby::SIZE));
    let live = s.huddle.live.as_ref();
    let live = live.map(|live| ((&live.team, &live.channel), SMALL));
    let Some(((team, channel), size)) = place.or(live) else {
        return;
    };
    if s.huddle
        .window
        .as_ref()
        .is_some_and(|window| !window.is_closed())
    {
        return tx.focus_window(WINDOW);
    }
    let name = s.draw_at(team, |s| s.channel_name(channel));
    let title = format!("Huddle in {}", name.unwrap_or_default());
    let spec = SharedWindowSpec::new(WINDOW, title, size, crate::view::view)
        .min_size(LEAST)
        .on_key_capture(on_key)
        .on_mods(feedback::on_mods)
        .on_focus(|s: &mut State, focused, _| {
            if focused {
                overlay::moved(s, true);
            }
        })
        // The huddle goes on without its window, as in Slack.
        .on_close(|s: &mut State, _| {
            s.huddle.window = None;
            lobby::clear(s);
            feedback::huddle_closed(s);
            overlay::moved(s, false);
        });
    let window = tx.open_shared_window(spec);
    window.set_always_on_top(true);
    s.huddle.window = Some(window);
}

/// Makes the huddle's window large or small. Where the large one does not fit on the screen, it
/// fills the screen. Only the small one stays above the windows of other apps.
fn resize(s: &State, large: bool, tx: &mut Tx) {
    if let Some(window) = &s.huddle.window {
        window.set_always_on_top(!large);
    }
    let displays = rune::displays();
    let display = displays.iter().find(|one| one.primary).or(displays.first());
    let fits = display.is_none_or(|display| {
        let ((_, _), (w, h)) = display.work_area();
        let fits = |screen: u32, small: f32, large: f32| {
            let screen = screen as f32 / display.scale as f32;
            // Wayland lets no app move its window. A small one in the middle grows from its corner.
            let room = if cfg!(target_os = "linux") {
                f32::midpoint(screen, small)
            } else {
                screen
            };
            large + 32.0 <= room
        };
        fits(w, SMALL.0, LARGE.0) && fits(h, SMALL.1, LARGE.1)
    });
    if tx.window_maximized() != (large && !fits) {
        tx.toggle_maximized();
    }
    if !large {
        tx.resize_window(SMALL);
    } else if fits {
        tx.resize_window(LARGE);
        tx.center_window();
    }
}

fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    crate::log::key(event);
    feedback::on_key(s);
    if feedback::is_open(s) {
        return false;
    }
    if event.mods.shift && event.is_command('b') {
        feedback::open(s, tx);
        return true;
    }
    if s.overlay.is_some() {
        return false;
    }
    if s.huddle.lobby.is_some() && event.key == rune::Key::Escape {
        lobby::cancel(s, tx);
        return true;
    }
    let full = s.huddle.live.as_ref().is_some_and(|live| live.look.full);
    if full && event.key == rune::Key::Escape {
        stage::set_full(s, false, tx);
        return true;
    }
    key(s, event, tx)
}

/// Slack's keys for huddles, which work in both windows.
pub fn key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !event.mods.shift || event.mods.alt {
        return false;
    }
    if event.is_command('h') {
        let open = s.shared.open.borrow().channel.clone();
        if s.huddle.live.is_some() {
            leave(s, tx);
        } else if let Some(channel) = open {
            enter(s, &channel, tx);
        }
        return true;
    }
    if event.is_command(' ') && s.huddle.live.is_some() {
        toggle_mute(s);
        let muted = s.huddle.live.as_ref().is_some_and(|live| live.muted);
        sounds::huddle(s, if muted { Cue::Mute } else { Cue::Unmute });
        return true;
    }
    false
}

/// Opens them over the huddle, where the user pressed the button. A small window grows first, as in
/// Slack.
fn open_preferences(s: &mut State, tx: &mut Tx) {
    if s.huddle.small.get() {
        resize(s, true, tx);
    }
    settings::open(s, "Audio & video");
}
