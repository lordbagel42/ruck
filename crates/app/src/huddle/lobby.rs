//! What the huddle's window shows before the user goes in, as Slack does with "Show audio and
//! video preview": who is there, the user's own camera, and the devices.

use std::sync::mpsc::{Receiver, channel};

use rune::{Align, El, Side, SurfaceFit, Tx, col, el, rich, row, spacer, text};
use taut_huddle::Event;
use taut_huddle::check::{self, Trial};
use taut_slack::{Id, Ts};

use super::panels::{camera_rows, device_name, device_rows};
use super::video;
use crate::icons::Icon;
use crate::keys::MAC;
use crate::state::State;
use crate::{feedback, menus, overlay, settings, theme, ui};

pub const SIZE: (f32, f32) = (524.0, 760.0);
/// Slack's sizes: the row of the window's buttons, the row that says who is there, the devices
/// with the gap over them, and the room of the two buttons below.
const TITLE: f32 = 35.0;
const WHO: f32 = 48.0;
const DEVICES: f32 = 60.0;
const FOOT: f32 = 106.0;
/// The preference of Slack that turns this window off.
pub const PREF: &str = "huddles_show_join_preview";

pub struct Lobby {
    team: Id,
    channel: Id,
    thread: Option<Ts>,
    muted: bool,
    /// The microphone for the user alone.
    trial: Option<Trial>,
    news: Receiver<Event>,
    speaks: bool,
    microphone: bool,
}

impl Lobby {
    pub fn place(&self) -> (&Id, &Id) {
        (&self.team, &self.channel)
    }
}

pub fn open(s: &mut State, channel: &Id, thread: Option<Ts>, tx: &mut Tx) {
    let waits = s.huddle.lobby.as_ref();
    if waits.is_none_or(|lobby| lobby.channel != *channel || lobby.team != s.link.account) {
        let (sender, news) = channel_of_news(s);
        let trial = check::listen(super::devices(s), sender);
        let muted = s.store().pref_on("huddles_mute_by_default", false);
        s.huddle.lobby = Some(Lobby {
            team: s.link.account.clone(),
            channel: channel.clone(),
            thread,
            muted,
            trial: trial.ok(),
            news,
            speaks: false,
            microphone: true,
        });
        super::look_for_devices(s);
    }
    super::show_window(s, tx);
}

/// Takes news from the microphone, but only what changes the window.
fn channel_of_news(s: &State) -> (impl FnMut(Event) + Send + 'static, Receiver<Event>) {
    let (sender, news) = channel();
    let waker = s.waker.clone();
    let mut spoke = false;
    let take = move |event| {
        if let Event::Heard(level) = event {
            let speaks = level > super::LOUD;
            if std::mem::replace(&mut spoke, speaks) == speaks {
                return;
            }
        }
        let _ = sender.send(event);
        if let Some(waker) = &waker {
            waker();
        }
    };
    (take, news)
}

pub fn tick(s: &mut State) -> bool {
    let Some(lobby) = &mut s.huddle.lobby else {
        return false;
    };
    let mut changed = false;
    for event in lobby.news.try_iter() {
        changed = true;
        match event {
            Event::Heard(level) => lobby.speaks = level > super::LOUD,
            Event::Microphone(found) => lobby.microphone = found,
            _ => {}
        }
    }
    changed
}

/// The user chose other devices.
pub fn follow(s: &State, devices: &taut_huddle::Devices) {
    let trial = s.huddle.lobby.as_ref().and_then(|it| it.trial.as_ref());
    if let Some(trial) = trial {
        trial.send(taut_huddle::Command::Devices(devices.clone()));
    }
}

/// Puts the camera and the microphone away.
pub fn clear(s: &mut State) {
    if s.huddle.lobby.take().is_some() {
        s.huddle.look_away();
    }
}

pub fn cancel(s: &mut State, tx: &mut Tx) {
    clear(s);
    if let Some(window) = s.huddle.window.take() {
        window.close();
    }
    overlay::moved(s, false);
    tx.instant();
}

pub fn join(s: &mut State, tx: &mut Tx) {
    let Some(lobby) = s.huddle.lobby.take() else {
        return;
    };
    let films = s.huddle.preview.is_some();
    // The call needs the camera and the microphone for itself.
    s.huddle.look_away();
    if !s.huddle.poses {
        tx.resize_window(super::SMALL);
    }
    let Lobby {
        team,
        channel,
        thread,
        muted,
        trial,
        ..
    } = lobby;
    drop(trial);
    let went = s.at(&team, |s| super::go_in(s, &channel, thread, tx));
    if went.is_none() {
        return cancel(s, tx);
    }
    if let Some(live) = &mut s.huddle.live {
        live.muted = muted;
        live.people[0].muted = muted;
        live.had_camera = films;
    }
}

fn toggle_camera(s: &mut State, _: &mut Tx) {
    if s.huddle.preview.is_some() {
        s.huddle.look_away();
    } else {
        video::look_at(s, s.prefs.camera.clone());
    }
}

// ---- the window ----

pub fn view(s: &State, cx: &mut rune::Cx<State>) -> El {
    crate::view::set_mode(s, cx);
    let size = cx.window_size();
    let root = el()
        .key("huddle-root")
        .w_full()
        .h_full()
        .child(settings::backdrop(s, size));
    let Some(lobby) = &s.huddle.lobby else {
        return root;
    };
    let chrome = s.prefs.chrome();
    let (words, bold, others) = who(s, lobby);
    let body = col()
        .mx(8.0)
        .grow(1.0)
        .min_h(0.0)
        .radius(12.0)
        .clip_rounded(12.0)
        .fill(theme::alpha(
            if chrome.on_window.g > 0.5 {
                rune::Color::BLACK
            } else {
                theme::WHITE
            },
            0.5,
        ))
        .child(
            row()
                .key("lobby-who")
                .w_full()
                .h(WHO)
                .px(12.0)
                .gap(8.0)
                .center()
                .children(faces(s, &others))
                .child(
                    rich(words, bold)
                        .role("heading")
                        .font(theme::BODY)
                        .color(chrome.on_window)
                        .shrink()
                        .truncate(),
                ),
        )
        .child(preview(s, lobby, cx.env().scale, size));
    let join_label = if others.is_empty() {
        "Start Huddle"
    } else {
        "Join"
    };
    let foot = row()
        .w_full()
        .h(FOOT)
        .center()
        .gap(24.0)
        .child(button(s, "lobby-cancel", "Cancel", Icon::Close, false).on_press(cancel))
        .child(button(s, "lobby-join", join_label, Icon::Headphones, true).on_press(join));
    root.child(
        col()
            .w_full()
            .h_full()
            .min_h(0.0)
            .child(title(s, lobby))
            .child(body)
            .child(foot),
    )
    .children(overlay::view(s, cx))
    .children(feedback::view(s, cx))
}

fn title(s: &State, lobby: &Lobby) -> El {
    let chrome = s.prefs.chrome();
    let side = if MAC { 86.0 } else { 27.0 };
    row()
        .key("huddle-title")
        .w_full()
        .h(TITLE)
        .px(side)
        .center_y()
        .window_drag()
        .child(spacer())
        .child(
            text(ui::place_name(s, &lobby.channel))
                .font(theme::LABEL)
                .color(chrome.plate(0.75))
                .shrink()
                .truncate(),
        )
        .child(spacer())
        .child(feedback::button(s).pin(None, Some((TITLE - 28.0) / 2.0), Some(12.0), None))
}

/// Slack's line about the huddle, its bold parts, and the people who are there.
fn who(s: &State, lobby: &Lobby) -> (String, Vec<rune::Span>, Vec<Id>) {
    let (others, direct) = {
        let store = s.store();
        let people = store.huddle(&lobby.channel).map(|it| it.people.clone());
        let mut others = people.unwrap_or_default();
        others.retain(|user| *user != store.me);
        let known = store.channel(&lobby.channel);
        (others, known.is_some_and(|channel| channel.is_dm()))
    };
    let (mut words, mut bold) = (String::new(), Vec::new());
    let mut strong = |words: &mut String, part: &str| {
        let from = words.len();
        words.push_str(part);
        bold.push(rune::Span::new(from, words.len()).weight(700.0));
    };
    if !direct || others.is_empty() {
        words.push_str(match (others.is_empty(), direct) {
            (true, true) => "Start huddle with ",
            (true, false) => "Start huddle in ",
            _ => "Join huddle in ",
        });
        strong(&mut words, &ui::place_name(s, &lobby.channel));
    }
    if let Some(first) = others.first() {
        if !words.is_empty() {
            words.push_str(". ");
        }
        strong(&mut words, &s.user_name(first));
        match &others[1..] {
            [] => words.push_str(" is"),
            [second] => {
                words.push_str(" and ");
                strong(&mut words, &s.user_name(second));
                words.push_str(" are");
            }
            rest => words.push_str(&format!(" and {} others are", rest.len())),
        }
        words.push_str(" already there.");
    }
    (words, bold, others)
}

fn faces(s: &State, others: &[Id]) -> Option<El> {
    let chrome = s.prefs.chrome();
    let shown = if others.len() > 3 { 2 } else { others.len() };
    let rest = others.len() - shown;
    let more = (rest > 0).then(|| {
        el().h(20.0)
            .px(4.0)
            .ml(-1.0)
            .radius(4.0)
            .center()
            .fill(chrome.plate(0.13))
            .child(
                text(format!("+{rest}"))
                    .font(theme::SMALL_BOLD)
                    .color(chrome.on_window),
            )
    });
    (!others.is_empty()).then(|| {
        row()
            .center_y()
            .a11y_hidden()
            .children(super::parts::faces(s, others.iter().take(shown)))
            .children(more)
    })
}

fn preview(s: &State, lobby: &Lobby, scale: f32, (width, height): (f32, f32)) -> El {
    let chrome = s.prefs.chrome();
    let room = height - TITLE - WHO - FOOT - DEVICES - 48.0;
    let side = (width - 16.0 - 40.0).min(room).max(120.0);
    let whole = |el: El| el.pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0));
    let films = s.huddle.preview.is_some();
    let film = films.then(|| s.huddle.own_view(side, side, scale, SurfaceFit::Fill));
    let (film, problem) = match film {
        Some(Ok(film)) => (Some(film.radius(12.0).clip_rounded(12.0)), None),
        Some(Err(why)) => (None, Some(why)),
        None => (None, None),
    };
    let avatar = {
        let store = s.store();
        let me = store.user(&store.me).map(|user| &**user);
        ui::avatar(&s.pictures, me, side).radius(12.0)
    };
    let problem = problem.map(|why| {
        let words = text(why)
            .role("status")
            .font(theme::BODY)
            .color(theme::WHITE)
            .wrap();
        whole(el().px(24.0).center().radius(12.0))
            .fill(theme::alpha(rune::Color::BLACK, 0.7))
            .child(words)
    });
    let speaks = lobby.speaks && !lobby.muted;
    let pill = speaks.then(|| {
        el().key("lobby-speaks")
            .size(35.0, 27.0)
            .radius(14.0)
            .fill(theme::WHITE)
            .center()
            .child(Icon::MicFilled.el(18.0, theme::BLACK))
            .pin(Some(12.0), None, None, Some(12.0))
    });
    let hears = lobby.microphone && !lobby.muted;
    let mic = match (lobby.microphone, lobby.muted) {
        (false, _) => "Can’t access microphone",
        (_, true) => "Unmute microphone",
        _ => "Mute microphone",
    };
    let tools = row()
        .gap(12.0)
        .justify_center()
        .pin(Some(0.0), None, Some(0.0), Some(16.0))
        .child(
            over_picture(
                "lobby-mic",
                mic,
                if hears { Icon::Mic } else { Icon::MicOff },
                hears,
            )
            .on_press(|s: &mut State, _: &mut Tx| {
                if let Some(lobby) = &mut s.huddle.lobby {
                    lobby.muted = !lobby.muted;
                }
            }),
        )
        .child(
            over_picture(
                "lobby-camera",
                if films {
                    "Turn off video"
                } else {
                    "Turn on video"
                },
                if films { Icon::Video } else { Icon::VideoOff },
                films,
            )
            .on_press(toggle_camera),
        );
    let picture = el()
        .size(side, side)
        .radius(12.0)
        .child(avatar)
        .children(film.map(|film| whole(film).key("lobby-film").a11y_hidden()))
        .children(problem)
        .children(speaks.then(|| whole(el().radius(12.0).border(3.0, theme::WHITE))))
        .children(pill)
        .child(tools);
    let camera = {
        let known = super::known_cameras(s);
        let mut cameras = known.iter();
        let used = cameras.find(|camera| Some(&camera.id) == s.prefs.camera.as_ref());
        let used = used.or(known.first());
        used.map_or("No cameras found", |camera| camera.name.as_str())
            .to_owned()
    };
    let devices = row()
        .w(side.max((width - 56.0).min(320.0)))
        .gap(8.0)
        .child(
            device(
                s,
                "lobby-microphone",
                "Microphone",
                Icon::Mic,
                &device_name(s, true),
            )
            .on_press(|s: &mut State, tx: &mut Tx| choose(s, "lobby-microphone", tx)),
        )
        .child(
            device(
                s,
                "lobby-speaker",
                "Speaker",
                Icon::Volume,
                &device_name(s, false),
            )
            .on_press(|s: &mut State, tx: &mut Tx| choose(s, "lobby-speaker", tx)),
        )
        .child(
            device(s, "lobby-source", "Camera", Icon::Video, &camera)
                .on_press(|s: &mut State, tx: &mut Tx| choose(s, "lobby-source", tx)),
        );
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(24.0)
        .center()
        .radius(12.0)
        .fill(chrome.window)
        .child(whole(
            el().radius(12.0)
                .fill(chrome.plate(0.18))
                .border(1.0, chrome.plate(0.12)),
        ))
        .child(picture)
        .child(devices)
}

fn over_picture(key: &'static str, label: &str, icon: Icon, on: bool) -> El {
    ui::plain_button(key, label)
        .size(45.0, 45.0)
        .radius(12.0)
        .fill(theme::alpha(rune::Color::BLACK, 0.6))
        .border(1.0, theme::alpha(theme::WHITE, 0.2))
        .hover_brightness(1.3)
        .checked(on)
        .child(icon.el(20.0, theme::WHITE))
}

fn device(s: &State, key: &'static str, label: &str, icon: Icon, name: &str) -> El {
    let chrome = s.prefs.chrome();
    let ink = chrome.plate(0.75);
    ui::plain_button(key, &format!("{label}: {name}"))
        .grow(1.0)
        .flex_basis(0.0)
        .min_w(36.0)
        .h(34.0)
        .px(11.0)
        .radius(8.0)
        .border(1.0, chrome.plate(0.13))
        .fill(chrome.window)
        .hover_brightness(1.2)
        .child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(icon.el(18.0, ink))
                .child(
                    text(name)
                        .font(theme::BODY_BOLD)
                        .color(ink)
                        .grow(1.0)
                        .shrink()
                        .truncate(),
                )
                .child(Icon::Down.el(16.0, ink)),
        )
}

fn choose(s: &mut State, key: &'static str, tx: &mut Tx) {
    super::look_for_devices(s);
    overlay::moved(s, true);
    let rows = if key == "lobby-source" {
        let used = s.prefs.camera.clone();
        camera_rows(s, used.as_ref(), |s, id, _| {
            s.prefs.camera = Some(id.clone());
            if s.huddle.preview.is_some() {
                video::look_at(s, Some(id));
            }
        })
    } else {
        device_rows(s, key == "lobby-microphone")
    };
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, key, Side::Top, Align::Center);
}

fn button(s: &State, key: &'static str, label: &str, icon: Icon, main: bool) -> El {
    let chrome = s.prefs.chrome();
    let (fill, ink) = if main {
        (chrome.pressed(), chrome.window)
    } else {
        (chrome.plate(0.24), chrome.on_window)
    };
    let font = if main { theme::BODY_BOLD } else { theme::BODY };
    let plate = el()
        .size(45.0, 45.0)
        .radius(12.0)
        .fill(fill)
        .center()
        .child(icon.el(20.0, ink));
    let button = ui::plain_button(key, label)
        .min_w(84.0)
        .hover_brightness(1.12)
        .child(
            col()
                .gap(4.0)
                .center_y()
                .child(plate)
                .child(text(label).font(font).color(chrome.on_window)),
        );
    if main {
        button.default_button()
    } else {
        button
    }
}
