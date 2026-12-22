//! The devices on the Audio & video page, and the test of everything that a huddle needs.

use std::sync::mpsc::{Receiver, channel};

use rune::{Color, Cx, El, SurfaceFit, Tx, col, el, row, text};
use taut_huddle::check::{self, Check, Kit, News, Outcome, Part, Trial};
use taut_huddle::{Command, Credentials, Devices, Event};
use taut_slack::huddles::Entry;

use super::{option, words};
use crate::huddle::{self, panels, video};
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::ui::{self, Look};
use crate::{menus, theme};

/// The parts of the scale of the microphone.
const BUBBLES: f32 = 15.0;

#[derive(Default)]
pub struct Ui {
    ear: Option<Ear>,
    test: Option<Test>,
}

/// Listens to the microphone while the page is open.
struct Ear {
    trial: Trial,
    news: Receiver<Event>,
    level: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Pending,
    Runs,
    Ended(Outcome),
}

struct Test {
    stages: [Stage; Part::ALL.len()],
    /// The largest picture of the camera.
    size: Option<(usize, usize)>,
    /// The name of the meeting, once Slack gave one.
    call: String,
    check: Option<(Check, Receiver<News>)>,
    /// Why it could not start.
    problem: Option<String>,
}

impl Test {
    fn new() -> Self {
        Self {
            stages: [Stage::Pending; Part::ALL.len()],
            size: None,
            call: String::new(),
            check: None,
            problem: None,
        }
    }

    fn runs(&self) -> bool {
        self.problem.is_none() && !self.ended()
    }

    fn ended(&self) -> bool {
        let done = |stage: &Stage| matches!(stage, Stage::Ended(_));
        self.stages.iter().all(done)
    }

    fn hear(&mut self, news: News) {
        match news {
            News::Began(part) => self.stages[at(part)] = Stage::Runs,
            News::Size(width, height) => self.size = Some((width, height)),
            News::Ended(part, outcome) => self.stages[at(part)] = Stage::Ended(outcome),
        }
    }
}

fn at(part: Part) -> usize {
    let mut parts = Part::ALL.iter();
    parts.position(|known| *known == part).unwrap_or(0)
}

/// Whether the page shows, perhaps under a menu.
pub fn shows(s: &State) -> bool {
    s.settings.page == "Audio & video"
        && overlay::is_open(s, |overlay| matches!(overlay, Overlay::Settings))
}

/// Uses the devices while the page is open, and frees them for the test. Returns whether anything
/// changed.
pub fn tick(s: &mut State) -> bool {
    if !shows(s) {
        let was = s.settings.devices.ear.is_some() || s.settings.devices.test.is_some();
        if was {
            s.settings.devices = Ui::default();
        }
        return false;
    }
    let mut changed = false;
    if let Some(test) = &mut s.settings.devices.test
        && let Some((_, news)) = &test.check
    {
        for news in news.try_iter().collect::<Vec<_>>() {
            test.hear(news);
            changed = true;
        }
        if test.ended() {
            test.check = None;
        }
    }
    let tests = s.settings.devices.test.as_ref().is_some_and(Test::runs);
    if tests {
        s.settings.devices.ear = None;
        s.huddle.look_away();
        return changed;
    }
    if s.settings.devices.ear.is_none() {
        huddle::look_for_devices(s);
        s.settings.devices.ear = listen(s);
        changed = true;
    }
    if s.huddle.looks_at() != Some(s.prefs.camera.as_ref()) {
        video::look_at(s, s.prefs.camera.clone());
        changed = true;
    }
    if let Some(ear) = &mut s.settings.devices.ear {
        for event in ear.news.try_iter() {
            if let Event::Heard(level) = event {
                let lit = |level: f32| (level * BUBBLES).round();
                changed |= lit(ear.level) != lit(level);
                ear.level = level;
            }
        }
    }
    changed
}

fn listen(s: &State) -> Option<Ear> {
    let (sender, news) = channel();
    let waker = s.waker.clone();
    let mut last = -1.0;
    let trial = check::listen(huddle::devices(s), move |event| {
        // A quiet microphone must not wake the app ten times a second.
        if let Event::Heard(level) = event {
            let lit = (level * BUBBLES).round();
            if std::mem::replace(&mut last, lit) == lit {
                return;
            }
        }
        let _ = sender.send(event);
        if let Some(waker) = &waker {
            waker();
        }
    });
    Some(Ear {
        trial: trial.ok()?,
        news,
        level: 0.0,
    })
}

/// The user chose other devices.
pub fn follow(s: &State, devices: &Devices) {
    if let Some(ear) = &s.settings.devices.ear {
        ear.trial.send(Command::Devices(devices.clone()));
    }
}

// ---- the devices ----

pub fn camera(s: &State, cx: &mut Cx<State>) -> El {
    let film = s
        .huddle
        .own_view(440.0, 260.0, cx.env().scale, SurfaceFit::Fill);
    let film = match film {
        Ok(film) => film.radius(8.0).clip_rounded(8.0),
        Err(why) => el()
            .size(440.0, 260.0)
            .px(24.0)
            .center()
            .child(words(why, theme::muted(), false).w_fit()),
    };
    let known = huddle::known_cameras(s);
    let mut cameras = known.iter();
    let used = cameras.find(|camera| Some(&camera.id) == s.prefs.camera.as_ref());
    let used = used.or(known.first());
    let name = used.map_or("No cameras found", |camera| camera.name.as_str());
    let select = ui::select("prefs-camera", name)
        .on_press(|s: &mut State, tx: &mut Tx| panels::choose_camera(s, "prefs-camera", tx));
    col()
        .w_full()
        .child(
            el().size(440.0, 260.0)
                .max_w_full()
                .radius(8.0)
                .fill(theme::surface())
                .child(film),
        )
        .child(select.mt(20.0))
}

pub fn microphone(s: &State, _: &mut Cx<State>) -> El {
    let level = s.settings.devices.ear.as_ref().map_or(0.0, |ear| ear.level);
    let lit = (level * BUBBLES).round() as usize;
    let bubbles = (0..BUBBLES as usize).map(|at| {
        el().w(24.0).h(12.0).radius(8.0).fill(if at < lit {
            theme::link()
        } else {
            theme::hex(0xdd_dd_dd)
        })
    });
    let meter = row()
        .role("meter")
        .label("Input level")
        .help(format!("{:.0}%", level * 100.0))
        .grow(1.0)
        .justify_between()
        .children(bubbles);
    let gain = !s.prefs.keeps_gain;
    let noise = !s.prefs.keeps_noise;
    let gain = option("agc", "Enable automatic gain control", "", gain, false)
        .w(226.0)
        .on_press(move |s: &mut State, _: &mut Tx| {
            s.prefs.keeps_gain = gain;
            huddle::use_devices(s);
        });
    let noise = option("ns", "Enable noise suppression", "", noise, false)
        .w(226.0)
        .on_press(move |s: &mut State, _: &mut Tx| {
            s.prefs.keeps_noise = noise;
            huddle::use_devices(s);
        });
    let name = panels::device_name(s, true);
    col()
        .w_full()
        .child(
            ui::select("prefs-microphone", &name).on_press(|s: &mut State, tx: &mut Tx| {
                panels::choose_device(s, true, "prefs-microphone", tx);
            }),
        )
        .child(
            row()
                .w_full()
                .py(4.0)
                .gap(16.0)
                .center_y()
                .child(text("Input level:").font(theme::PREFS).color(theme::body()))
                .child(meter),
        )
        .child(row().w_full().gap(32.0).child(gain).child(noise))
}

pub fn speaker(s: &State, _: &mut Cx<State>) -> El {
    let name = panels::device_name(s, false);
    let test = ui::button("prefs-test-speaker", "Test Speaker", Look::Plain).on_press(
        |s: &mut State, _: &mut Tx| {
            if let Some(ear) = &s.settings.devices.ear {
                ear.trial.send(Command::TestSpeaker);
            }
        },
    );
    col()
        .w_full()
        .items_start()
        .gap(8.0)
        .child(
            ui::select("prefs-speaker", &name).on_press(|s: &mut State, tx: &mut Tx| {
                panels::choose_device(s, false, "prefs-speaker", tx);
            }),
        )
        .child(test)
}

pub fn blur(s: &State, _: &mut Cx<State>) -> El {
    option(
        "video_background_filter",
        "Blur your video background when you’re in a huddle with your camera on",
        "",
        huddle::scenery::is_blur(s),
        false,
    )
    .on_press(|s: &mut State, _: &mut Tx| huddle::scenery::toggle_blur(s))
}

pub fn motion(s: &State, _: &mut Cx<State>) -> El {
    const NAME: &str = "huddles_reaction_explosions";
    const LABEL: &str = "Allow for reactions & effects";
    let moves = s.store().pref_on("a11y_animations", true);
    let on = moves && s.store().pref_on(NAME, true);
    if moves {
        return option(NAME, LABEL, "", on, false).on_press(move |s: &mut State, _: &mut Tx| {
            super::set(s, NAME, if on { "false" } else { "true" });
        });
    }
    let row = row()
        .key(NAME)
        .role("checkbox")
        .label(LABEL)
        .checked(false)
        .disabled(true)
        .w_full()
        .pb(4.0)
        .gap(12.0)
        .items_start()
        .child(super::mark(false, false, false).mt(5.0))
        .child(words(LABEL, theme::muted(), false).grow(1.0).shrink());
    col().w_full().child(row).child(super::small(
        "Animations are turned off in [Accessibility preferences](Accessibility).",
    ))
}

// ---- the test ----

fn start(s: &mut State, _: &mut Tx) {
    s.settings.devices.test = Some(Test::new());
    s.ask_for_trial(|s, answer, _| {
        let entry = answer.and_then(|answer| {
            let entry = Entry::for_test(&answer);
            entry.ok_or_else(|| "Slack gave no meeting.".to_owned())
        });
        if !shows(s) || s.settings.devices.test.is_none() {
            return;
        }
        let begun = entry.and_then(|entry| {
            let (sender, news) = channel();
            let waker = s.waker.clone();
            let (camera, screen) = video::test_films(s);
            let kit = Kit {
                devices: huddle::devices(s),
                camera,
                screen,
                credentials: Credentials {
                    attendee: entry.attendee,
                    token: entry.token,
                    signaling_url: entry.signaling_url,
                    audio_host: entry.audio_host,
                },
            };
            let check = check::run(kit, move |event| {
                let _ = sender.send(event);
                if let Some(waker) = &waker {
                    waker();
                }
            });
            let check = check.map_err(|error| error.to_string())?;
            Ok((entry.huddle.id, (check, news)))
        });
        let Some(test) = &mut s.settings.devices.test else {
            return;
        };
        match begun {
            Ok((call, check)) => (test.call, test.check) = (call, Some(check)),
            Err(why) => test.problem = Some(why),
        }
    });
}

/// The page with a running test, for a snapshot.
pub fn scene(s: &mut State, tx: &mut Tx) {
    super::open(s, "Audio & video");
    let mut test = Test::new();
    test.stages[..4].fill(Stage::Ended(Outcome::Good));
    test.stages[at(Part::Sound)] = Stage::Ended(Outcome::Unconnected);
    test.stages[at(Part::Video)] = Stage::Runs;
    test.size = Some((1280, 720));
    s.settings.devices.test = Some(test);
    tx.scroll_into_view("prefs-copy-test");
}

/// The name of a part in the table, and in the copied text.
fn names(part: Part) -> [&'static str; 2] {
    match part {
        Part::Microphone => ["Microphone", "audio-input"],
        Part::Speaker => ["Speaker", "audio-output"],
        Part::Camera => ["Camera", "video-input"],
        Part::Sizes => ["Camera resolution", "camera-resolution"],
        Part::Sound => ["Audio connectivity", "audio-connectivity"],
        Part::Video => ["Video connectivity", "video-connectivity"],
        Part::Screen => ["Screen sharing", "content-share"],
        Part::Udp => ["Network UDP connectivity", "network-udp"],
        Part::Tcp => ["Network TCP connectivity", "network-tcp"],
    }
}

/// What the table says, and what the copied text says.
fn result(outcome: Outcome) -> [&'static str; 2] {
    match outcome {
        Outcome::Good => ["Pass", "Succeeded"],
        Outcome::Failed => ["Fail", "Failed"],
        Outcome::Denied => ["Permission denied", "PermissionDenied"],
        Outcome::Unconnected => ["Connection failed", "ConnectionFailed"],
        Outcome::Unsent => ["Video not sent", "VideoNotSent"],
        Outcome::NoWay => ["ICE negotiation failed", "ICENegotiationFailed"],
        Outcome::Late => ["Timed out", "TimedOut"],
    }
}

/// The sizes that Slack asks for and this camera can fill.
fn sizes((width, height): (usize, usize)) -> String {
    const ASKED: [(usize, usize); 13] = [
        (3840, 2160),
        (1920, 1080),
        (1600, 1200),
        (1280, 720),
        (960, 540),
        (800, 600),
        (640, 480),
        (640, 360),
        (352, 288),
        (320, 240),
        (176, 144),
        (160, 120),
        (450, 450),
    ];
    let fits = ASKED.iter().filter(|(w, h)| *w <= width && *h <= height);
    let fits: Vec<_> = fits.map(|(w, h)| format!("({w}x{h})")).collect();
    fits.join(", ")
}

/// The result for the people who help.
fn report(s: &State, test: &Test) -> String {
    let mut out = format!("team-id={},\ncall-id={},\n", s.store().team.id, test.call);
    for (part, stage) in Part::ALL.into_iter().zip(test.stages) {
        let outcome = match stage {
            Stage::Ended(outcome) => result(outcome)[1],
            _ => "Pending",
        };
        out += &format!("{}={outcome},\n", names(part)[1]);
        if part == Part::Sizes
            && let Some(size) = test.size
        {
            out += &format!("supported-resolutions={},\n", sizes(size));
        }
    }
    let camera = huddle::known_cameras(s);
    let mut cameras = camera.iter();
    let used = cameras.find(|camera| Some(&camera.id) == s.prefs.camera.as_ref());
    let camera = used
        .or(camera.first())
        .map_or("", |camera| camera.name.as_str());
    let (microphone, speaker) = (panels::device_name(s, true), panels::device_name(s, false));
    out + &format!("microphone={microphone},\ncamera={camera},\nspeaker={speaker}")
}

fn copy(s: &mut State, tx: &mut Tx) {
    if let Some(test) = &s.settings.devices.test {
        menus::copy(s, report(s, test), "the test result", tx);
    }
}

pub fn troubleshooting(s: &State, _: &mut Cx<State>) -> El {
    let test = s.settings.devices.test.as_ref();
    let runs = test.is_some_and(Test::runs);
    let button = ui::button("prefs-run-test", "Run Test", Look::Plain);
    let button = if runs {
        ui::off(button)
    } else {
        button.on_press(start)
    };
    let head = row()
        .w_full()
        .center_y()
        .gap(16.0)
        .child(
            words(
                "Run an audio, video and screensharing test.",
                theme::body(),
                false,
            )
            .grow(1.0)
            .shrink(),
        )
        .child(button);
    let table = col().w_full().child(head);
    let Some(test) = test else { return table };
    if let Some(why) = &test.problem {
        let why = format!("The test could not start. {why}");
        return table.child(words(&why, theme::bad(), false).role("alert"));
    }
    let title = |label: &str| {
        text(label)
            .font(theme::LABEL_BOLD)
            .color(theme::body())
            .grow(1.0)
            .flex_basis(0.0)
    };
    let titles = row()
        .w_full()
        .my(8.0)
        .pl(12.0)
        .child(title("Test"))
        .child(title("Status"));
    let rows = Part::ALL.into_iter().zip(test.stages);
    let rows = rows.map(|(part, stage)| line(part, stage, test));
    let button = ui::button("prefs-copy-test", "Copy Results", Look::Plain);
    let button = if test.ended() {
        button.on_press(copy)
    } else {
        ui::off(button)
    };
    let copy = row().w_full().mt(24.0).pr(4.0).justify_end().child(button);
    table.child(titles).children(rows).child(copy)
}

fn line(part: Part, stage: Stage, test: &Test) -> El {
    let ink = match stage {
        Stage::Pending => theme::text(),
        Stage::Runs => theme::link(),
        Stage::Ended(Outcome::Good) => theme::good(),
        Stage::Ended(_) => theme::bad(),
    };
    let say = |label: &str, ink: Color| text(label).font(theme::PREFS).color(ink).wrap();
    let status = match (stage, part) {
        (Stage::Pending, _) => say("Pending", ink),
        (Stage::Runs, Part::Speaker) => {
            let answer = |key, label, yes: bool| {
                ui::button(key, label, Look::Plain).min_w(56.0).on_press(
                    move |s: &mut State, _: &mut Tx| {
                        let test = s.settings.devices.test.as_ref();
                        if let Some((check, _)) = test.and_then(|test| test.check.as_ref()) {
                            check.hears(yes);
                        }
                    },
                )
            };
            row()
                .w_full()
                .gap(8.0)
                .pr(4.0)
                .my(-7.0)
                .center_y()
                .child(say("Can you hear this?", theme::muted()).grow(1.0).shrink())
                .child(answer("prefs-hear", "Yes", true))
                .child(answer("prefs-hear-not", "No", false))
        }
        (Stage::Runs, _) => ui::spinner(20.0, ink),
        (Stage::Ended(outcome), _) => say(result(outcome)[0], ink),
    };
    let sizes = test.size.filter(|_| part == Part::Sizes).map(|size| {
        let list = format!("Supported resolutions: {}", sizes(size));
        text(list).font(theme::SMALL).color(ink).wrap()
    });
    let half = || col().grow(1.0).shrink().flex_basis(0.0);
    let name = names(part)[0];
    row()
        .key(format!("prefs-test-{name}"))
        .role("row")
        .label(name)
        .w_full()
        .min_h(63.0)
        .py(20.0)
        .pl(12.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(half().pr(8.0).child(say(name, ink)).children(sizes))
        .child(half().child(status))
}

#[cfg(test)]
impl super::Ui {
    pub fn waits_for_ears(&self) -> bool {
        let test = self.devices.test.as_ref();
        test.is_some_and(|test| test.stages[at(Part::Speaker)] == Stage::Runs)
    }

    pub fn ended_test(&self) -> bool {
        self.devices.test.as_ref().is_some_and(Test::ended)
    }
}

#[cfg(test)]
pub fn copied(s: &State) -> String {
    let test = s.settings.devices.test.as_ref();
    test.map_or_else(String::new, |test| report(s, test))
}
