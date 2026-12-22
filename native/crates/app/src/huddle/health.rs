//! How a huddle does: the connection, this machine and its devices, the mode without videos, and
//! help with what often goes wrong.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use rune::{Color, Cx, El, Tx, col, el, row, spacer, text};
use taut_huddle::{Command, Health};

use super::{Link, Live, Panel, panels, video};
use crate::icons::Icon;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::theme;
use crate::ui;

/// From here on, a value is high. The first three are in ms.
const SLOW: u128 = 300;
const UNEVEN: u128 = 30;
const LATE: u128 = 300;
const LOST: f32 = 0.05;
const BUSY: f32 = 50.0;
/// The seconds between two looks at the machine.
const LOOK: f64 = 2.0;
/// The parts of the microphone's scale.
const BUBBLES: f32 = 9.0;
/// The sticker of a person without videos.
const SPEAKER: &str = "speaker";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Network,
    System,
    Devices,
}

/// What the open panel shows.
#[derive(Default)]
pub struct Checkup {
    pub section: Option<Section>,
    /// The open page of [`HELP`].
    help: Option<usize>,
    machine: Arc<Mutex<Machine>>,
    look_at: f64,
    listens: bool,
}

/// This machine at the last look. Nothing is where the system does not tell it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Machine {
    /// The programs that wait or run, for each processor.
    load: Option<f32>,
    battery: Option<bool>,
    /// The part of the processors that this app uses, in percent.
    cpu: Option<f32>,
    /// The time that the app used until then, in seconds.
    used: Option<(Instant, f32)>,
}

impl Machine {
    #[cfg(target_os = "linux")]
    fn look(before: Self) -> Self {
        use std::fs::read_to_string as read;
        let cores = std::thread::available_parallelism().map_or(1.0, |count| count.get() as f32);
        let load = read("/proc/loadavg").ok();
        let load = load.and_then(|load| load.split(' ').next()?.parse::<f32>().ok());
        let used = read("/proc/self/stat").ok().and_then(|stat| {
            // The name of the program can hold anything, so count from its end. The kernel
            // counts in hundredths of a second.
            let mut parts = stat.rsplit_once(')')?.1.split(' ').skip(12);
            let mut next = || parts.next()?.parse::<f32>().ok();
            Some((Instant::now(), (next()? + next()?) / 100.0))
        });
        let cpu = before.used.zip(used).map(|((then, old), (now, new))| {
            (new - old) / (now - then).as_secs_f32().max(0.1) / cores * 100.0
        });
        let supplies = std::fs::read_dir("/sys/class/power_supply").into_iter();
        let battery = supplies.flatten().flatten().any(|supply| {
            let status = read(supply.path().join("status"));
            status.is_ok_and(|status| status.trim() == "Discharging")
        });
        Self {
            load: load.map(|load| load / cores),
            battery: Some(battery),
            cpu,
            used,
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn look(before: Self) -> Self {
        before
    }
}

fn look_at_machine(s: &State) {
    let (known, waker) = (s.huddle.checkup.machine.clone(), s.waker.clone());
    if rune::is_headless() || cfg!(test) {
        *known.lock().unwrap_or_else(|p| p.into_inner()) = Machine {
            load: Some(0.4),
            battery: Some(false),
            cpu: Some(3.0),
            used: None,
        };
        return;
    }
    std::thread::spawn(move || {
        let before = *known.lock().unwrap_or_else(|p| p.into_inner());
        let now = Machine::look(before);
        *known.lock().unwrap_or_else(|p| p.into_inner()) = now;
        if let Some(waker) = waker {
            waker();
        }
    });
}

/// How many values of the network are high.
fn faults(health: &Health) -> usize {
    let high = [
        health.latency.is_some_and(|time| time.as_millis() > SLOW),
        health.jitter.as_millis() > UNEVEN,
        health.lost > LOST,
        health.delay.as_millis() > LATE,
    ];
    high.into_iter().filter(|high| *high).count()
}

/// How many seconds a connection is bad until the user hears about it.
const PATIENCE: u32 = 3;

/// Whether the user hears that the connection is bad.
pub fn is_unstable(live: &Live) -> bool {
    live.link == Link::Good && live.faulty >= PATIENCE
}

/// Takes news from the call. Returns whether a view shows it.
pub fn heard(s: &mut State, health: Health) -> bool {
    let shown = shows(s);
    let Some(live) = &mut s.huddle.live else {
        return false;
    };
    let before = is_unstable(live);
    live.health = Some(health);
    live.faulty = if faults(&health) > 0 {
        live.faulty + 1
    } else {
        0
    };
    shown || before != is_unstable(live)
}

pub fn listened(s: &mut State, level: f32) -> bool {
    let Some(live) = &mut s.huddle.live else {
        return false;
    };
    let old = std::mem::replace(&mut live.voice, level);
    (old * BUBBLES).round() != (level * BUBBLES).round()
}

fn shows(s: &State) -> bool {
    overlay::is_open(s, |overlay| {
        matches!(overlay, Overlay::Huddle(Panel::Health))
    })
}

/// Keeps what the open panel shows fresh, and forgets a closed one.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) {
    let shown = shows(s);
    let checkup = &mut s.huddle.checkup;
    if !shown {
        (checkup.section, checkup.help) = (None, None);
    }
    let listens = checkup.section == Some(Section::Devices)
        || checkup.help.is_some_and(|at| HELP[at].microphone);
    if listens != checkup.listens {
        checkup.listens = listens;
        if let Some(live) = &s.huddle.live {
            live.send(Command::Listen(listens));
        }
        super::look_for_devices(s);
    }
    let checkup = &mut s.huddle.checkup;
    if checkup.section == Some(Section::System) {
        if checkup.look_at <= now {
            checkup.look_at = now + LOOK;
            look_at_machine(s);
        }
        tx.wake_at(s.huddle.checkup.look_at);
    }
}

/// Turns the videos off to save work, or on again with the user's camera as it was.
pub fn set_audio_only(s: &mut State, on: bool, tx: &mut Tx) {
    let Some(live) = &mut s.huddle.live else {
        return;
    };
    if live.audio_only == on {
        return;
    }
    let films = live.videos.camera.is_some();
    live.audio_only = on;
    let resumes = std::mem::replace(&mut live.had_camera, on && films);
    let sticker = live.sticker.as_deref() == Some(SPEAKER);
    if on != sticker {
        super::set_sticker(s, SPEAKER);
    }
    if on && films || !on && resumes {
        video::toggle_camera(s, tx);
    }
}

// ---- the panel ----

fn card() -> El {
    col()
        .w_full()
        .padding(12.0)
        .radius(8.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
}

pub fn view(s: &State, cx: &Cx<State>) -> El {
    let Some(live) = &s.huddle.live else {
        return el();
    };
    let checkup = &s.huddle.checkup;
    let panel = panels::panel(
        "huddle-health",
        "Connection and devices",
        "huddle-signal",
        rune::Align::Start,
    )
    .w(420.0)
    .fill(theme::bg());
    let body = ui::scroller("huddle-health-body")
        .w_full()
        .max_h(526.0)
        .padding(12.0)
        .pt(24.0)
        .gap(12.0);
    let body = match checkup.help {
        Some(at) => body
            .child(
                row()
                    .key("huddle-help-back")
                    .role("button")
                    .label("Go Back")
                    .focusable(true)
                    .press_on_return()
                    .cursor(rune::Cursor::Pointer)
                    .center_y()
                    .child(Icon::CaretLeft.el(20.0, theme::text()))
                    .child(text("Go Back").font(theme::BODY_BOLD).color(theme::text()))
                    .on_press(|s: &mut State, _: &mut Tx| s.huddle.checkup.help = None),
            )
            .child(help(s, &HELP[at])),
        None => body
            .children(warnings(live))
            .child(audio_only(live))
            .child(sections(s, live, cx)),
    };
    panel.child(body.child(questions(checkup.help)))
}

/// A box that says what is wrong now.
fn warning(key: &str, title: &str, detail: &str, tips: &[&str]) -> El {
    let ink = theme::text();
    let tips = tips.iter().map(|tip| bullet(tip));
    row()
        .key(key)
        .role("status")
        .w_full()
        .padding(12.0)
        .gap(8.0)
        .items_start()
        .radius(8.0)
        .fill(theme::yellow_wash())
        .border(1.0, theme::orange())
        .child(Icon::Warning.el(20.0, theme::orange()))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(text(title).font(theme::BODY_BOLD).color(ink))
                .child(text(detail).font(theme::BODY).color(ink).wrap())
                .children(tips),
        )
}

fn bullet(tip: &str) -> El {
    row()
        .role("listitem")
        .w_full()
        .items_start()
        .gap(8.0)
        .pl(8.0)
        .child(text("•").font(theme::BODY).color(theme::text()))
        .child(
            text(tip)
                .font(theme::BODY)
                .color(theme::text())
                .wrap()
                .grow(1.0)
                .shrink(),
        )
}

fn warnings(live: &Live) -> Vec<El> {
    if live.link == Link::Broken {
        let detail = "We’re attempting to reconnect.";
        return vec![warning("huddle-lost", "Connection lost", detail, &[])];
    }
    let mut out = Vec::new();
    if !live.microphone {
        out.push(warning(
            "huddle-no-microphone",
            "Can’t access microphone",
            "Check your system settings to make sure Taut Native has permission to access your \
             microphone. Also make sure it is not in use by other applications.",
            &[],
        ));
    }
    if is_unstable(live) {
        out.push(warning(
            "huddle-unstable",
            "Your connection is unstable",
            "Having audio or video issues? Try these tips:",
            &[
                "Turn on audio-only mode.",
                "Move closer to your Wi-Fi router",
                "Close other apps you have running",
            ],
        ));
    }
    out
}

fn audio_only(live: &Live) -> El {
    let on = live.audio_only;
    let detail = match (on, live.had_camera) {
        (false, _) => "Turn off videos and camera to improve performance.",
        (true, false) => "Turning this off will re-enable all videos.",
        (true, true) => "Turning this off will re-enable videos and your camera.",
    };
    let [fill, edge, ink, quiet] = if on {
        [
            theme::green_wash(),
            theme::huddle(),
            theme::good(),
            theme::good(),
        ]
    } else {
        [theme::bg(), theme::border(), theme::text(), theme::faint()]
    };
    row()
        .w_full()
        .padding(12.0)
        .gap(12.0)
        .center_y()
        .radius(8.0)
        .fill(fill)
        .border(1.0, edge)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(text("Audio-only mode").font(theme::BODY_BOLD).color(ink))
                .child(text(detail).font(theme::BODY).color(quiet).wrap()),
        )
        .child(
            ui::plain_button("huddle-audio-only", "Toggle audio-only mode")
                .role("switch")
                .checked(on)
                .child(switch(on))
                .on_press(move |s: &mut State, tx: &mut Tx| set_audio_only(s, !on, tx)),
        )
}

/// Slack's large switch.
fn switch(on: bool) -> El {
    let [fill, edge, knob] = if on {
        [theme::huddle(), theme::huddle(), theme::WHITE]
    } else {
        [theme::bg(), theme::edge(), theme::muted()]
    };
    row()
        .w(56.0)
        .h(32.0)
        .px(6.0)
        .center_y()
        .radius(16.0)
        .fill(fill)
        .border(1.0, edge)
        .children(on.then(spacer))
        .child(el().size(20.0, 20.0).radius(10.0).fill(knob))
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    Good,
    Weak,
    Bad,
}

fn sections(s: &State, live: &Live, cx: &Cx<State>) -> El {
    let machine = *s
        .huddle
        .checkup
        .machine
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let network = match live.health.filter(|_| live.link == Link::Good) {
        Some(health) => match faults(&health) {
            0 => Rank::Good,
            1 => Rank::Weak,
            _ => Rank::Bad,
        },
        None if live.link == Link::Broken => Rank::Bad,
        None => Rank::Good,
    };
    let busy = machine.load.is_some_and(|load| load > 1.0);
    let system = if busy { Rank::Weak } else { Rank::Good };
    let devices = if live.microphone {
        Rank::Good
    } else {
        Rank::Bad
    };
    let open = s.huddle.checkup.section;
    let section = |section: Section, name: &'static str, rank: Rank, body: &dyn Fn() -> El| {
        let shown = open == Some(section);
        let (word, ink) = match rank {
            Rank::Good => ("Good", theme::good()),
            Rank::Weak => ("Weak", theme::weak()),
            Rank::Bad => ("Bad", theme::bad()),
        };
        let caret = if shown { Icon::Up } else { Icon::Down };
        col()
            .w_full()
            .gap(10.0)
            .child(
                row()
                    .key(format!("huddle-section-{name}"))
                    .role("button")
                    .label(name)
                    .expanded(shown)
                    .focusable(true)
                    .press_on_return()
                    .cursor(rune::Cursor::Pointer)
                    .w_full()
                    .center_y()
                    .child(
                        text(name)
                            .font(theme::BODY_BOLD)
                            .color(theme::text())
                            .grow(1.0),
                    )
                    .child(text(word).font(theme::BODY_BOLD).color(ink).mr(6.0))
                    .child(caret.el(16.0, theme::muted()))
                    .on_press(move |s: &mut State, _: &mut Tx| {
                        s.huddle.checkup.section = (!shown).then_some(section);
                    }),
            )
            .children(shown.then(body))
    };
    card()
        .gap(10.0)
        .child(section(Section::Network, "Network", network, &|| {
            table(network_rows(live))
        }))
        .child(section(Section::System, "System", system, &|| {
            let drawn = cx.gpu_adapter_info();
            let drawn = drawn.is_none_or(|info| info.device_type != rune::DeviceType::Cpu);
            table(system_rows(machine, drawn))
        }))
        .child(section(Section::Devices, "Devices", devices, &|| {
            row()
                .w_full()
                .gap(10.0)
                .child(el().w(6.0).h_full().radius(3.0).fill(theme::surface()))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .gap(12.0)
                        .child(microphone(s, live))
                        .child(camera(s))
                        .child(speaker(s)),
                )
        }))
}

/// A line of a table: what it is, what that means, and how it is.
struct Metric {
    name: &'static str,
    detail: &'static str,
    good: bool,
    word: &'static str,
    value: String,
}

fn high(name: &'static str, detail: &'static str, high: bool, value: String) -> Metric {
    Metric {
        name,
        detail,
        good: !high,
        word: if high { "High" } else { "Normal" },
        value,
    }
}

fn network_rows(live: &Live) -> Vec<Metric> {
    const NAMES: [(&str, &str); 4] = [
        ("Latency", "Time for data to travel between participants"),
        ("Jitter", "Variance or fluctuation in latency"),
        ("Packet loss", "Amount of data lost during transfer"),
        ("Speaker delay", "Delay in audio playback"),
    ];
    let Some(health) = live.health.filter(|_| live.link == Link::Good) else {
        let none = |(name, detail)| Metric {
            name,
            detail,
            good: false,
            word: "N/A",
            value: "-".into(),
        };
        return NAMES.map(none).into();
    };
    let ms = |time: std::time::Duration| time.as_millis();
    let latency = health.latency.map(ms);
    let [a, b, c, d] = NAMES;
    let mut rows = Vec::new();
    if let Some(latency) = latency {
        rows.push(high(a.0, a.1, latency > SLOW, format!("{latency}ms")));
    }
    let jitter = ms(health.jitter);
    rows.push(high(b.0, b.1, jitter > UNEVEN, format!("{jitter}ms")));
    let lost = format!("{:.0}%", health.lost * 100.0);
    rows.push(high(c.0, c.1, health.lost > LOST, lost));
    let delay = ms(health.delay);
    rows.push(high(d.0, d.1, delay > LATE, format!("{delay}ms")));
    rows
}

/// `drawn` says whether a graphics card draws the windows.
fn system_rows(machine: Machine, drawn: bool) -> Vec<Metric> {
    let load = machine.load.map(|load| {
        high(
            "System load",
            "The amount of computational work that your system performs",
            load > 1.0,
            String::new(),
        )
    });
    let power = machine.battery.map(|battery| Metric {
        name: "Power source",
        detail: if battery {
            "Your computer may degrade audio and video quality while on battery."
        } else {
            "Your computer is plugged into a power source, which will optimize performance."
        },
        good: !battery,
        word: if battery { "Battery" } else { "Plugged in" },
        value: String::new(),
    });
    let card = Metric {
        name: "Hardware acceleration",
        detail: "Enables greater efficiency by offloading certain tasks to your GPU",
        good: drawn,
        word: if drawn { "Enabled" } else { "Disabled" },
        value: String::new(),
    };
    let cpu = machine
        .cpu
        .map(|cpu| high("CPU use", "", cpu > BUSY, format!("{cpu:.0}%")));
    let rows = [load, power, Some(card), cpu];
    rows.into_iter().flatten().collect()
}

fn table(rows: Vec<Metric>) -> El {
    let last = rows.len().saturating_sub(1);
    let rows = rows.into_iter().enumerate().map(|(at, metric)| {
        let below = if at < last { 1.0 } else { 0.0 };
        let ink = if metric.good {
            theme::good()
        } else {
            theme::bad()
        };
        let say = |line: &str, font, ink: Color| text(line).font(font).color(ink).wrap();
        row()
            .role("listitem")
            .label(format!("{}: {} {}", metric.name, metric.word, metric.value))
            .w_full()
            .border_sides([0.0, 0.0, below, 0.0], theme::border())
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .padding(9.0)
                    .child(say(metric.name, theme::BODY_BOLD, theme::muted()))
                    .children(
                        (!metric.detail.is_empty())
                            .then(|| say(metric.detail, theme::BODY, theme::faint())),
                    ),
            )
            .child(
                col()
                    .w(75.0)
                    .padding(9.0)
                    .border_sides([0.0, 0.0, 0.0, 1.0], theme::border())
                    .child(say(metric.word, theme::BODY_BOLD, ink))
                    .child(say(&metric.value, theme::BODY, theme::faint())),
            )
    });
    col()
        .role("list")
        .w_full()
        .radius(8.0)
        .border(1.0, theme::border())
        .children(rows)
}

// ---- the devices ----

fn device(label: &str, beside: Option<El>, select: El) -> El {
    col()
        .w_full()
        .gap(6.0)
        .child(
            row()
                .w_full()
                .center_y()
                .child(text(label).font(theme::BODY).color(theme::text()).grow(1.0))
                .children(beside),
        )
        .child(select)
}

/// A small button that shows the chosen device and opens the list.
fn choice(key: &str, name: &str) -> El {
    ui::plain_button(key, name)
        .role("combobox")
        .w_full()
        .h(28.0)
        .px(9.0)
        .gap(8.0)
        .center_y()
        .radius(8.0)
        .border(1.0, theme::input_edge())
        .hover_fill(theme::surface())
        .child(
            text(name)
                .font(theme::LABEL)
                .color(theme::text())
                .grow(1.0)
                .shrink()
                .truncate(),
        )
        .child(Icon::Down.el(14.0, theme::text()))
}

fn microphone(s: &State, live: &Live) -> El {
    let lit = (live.voice * BUBBLES).round() as usize;
    let bubbles = (0..BUBBLES as usize).map(|at| {
        el().w(20.0).h(8.0).radius(4.0).fill(if at < lit {
            theme::link()
        } else {
            theme::hex(0xdd_dd_dd)
        })
    });
    let level = row()
        .role("meter")
        .label("Input Level")
        .help(format!("{:.0}%", live.voice * 100.0))
        .gap(4.0)
        .children(bubbles);
    let name = panels::device_name(s, true);
    let select = choice("huddle-check-microphone", &name).on_press(|s: &mut State, tx: &mut Tx| {
        panels::choose_device(s, true, "huddle-check-microphone", tx);
    });
    device("Microphone", Some(level), select)
}

fn camera(s: &State) -> El {
    let known = s.huddle.devices.lock().unwrap_or_else(|p| p.into_inner());
    let mut all = known.cameras.iter();
    let used = all.find(|camera| Some(&camera.id) == s.prefs.camera.as_ref());
    let used = used.or(known.cameras.first());
    let name = used.map_or("No cameras found", |camera| camera.name.as_str());
    let select = choice("huddle-check-camera", name)
        .on_press(|s: &mut State, tx: &mut Tx| panels::choose_camera(s, "huddle-check-camera", tx));
    device("Camera", None, select)
}

fn speaker(s: &State) -> El {
    let test =
        ui::link("huddle-test-speaker", "Test Speaker").on_press(|s: &mut State, _: &mut Tx| {
            if let Some(live) = &s.huddle.live {
                live.send(Command::TestSpeaker);
            }
        });
    let name = panels::device_name(s, false);
    let select = choice("huddle-check-speaker", &name).on_press(|s: &mut State, tx: &mut Tx| {
        panels::choose_device(s, false, "huddle-check-speaker", tx);
    });
    device("Speakers", Some(test), select)
}

// ---- help ----

struct Help {
    title: &'static str,
    icon: Icon,
    tips: &'static [&'static str],
    microphone: bool,
    camera: bool,
    speaker: bool,
}

const HELP: [Help; 5] = [
    Help {
        title: "No one can hear me",
        icon: Icon::MicOff,
        tips: &[
            "Check your system settings to make sure Taut Native has permission to access your microphone",
            "If you use an external microphone, disconnect and reconnect it",
            "Try a different microphone",
        ],
        microphone: true,
        camera: false,
        speaker: true,
    },
    Help {
        title: "I can’t hear anyone",
        icon: Icon::VolumeOff,
        tips: &[
            "Make sure the correct speaker is selected",
            "If you’re using an external speaker, disconnect and reconnect it",
            "Try a different speaker",
        ],
        microphone: false,
        camera: false,
        speaker: true,
    },
    Help {
        title: "Audio issues",
        icon: Icon::VolumeOff,
        tips: &[
            "Try closing other apps you have running",
            "If using wifi, move closer to your router",
            "Try using a different speaker (we’ve found that wired devices often work better \
             than Bluetooth)",
        ],
        microphone: true,
        camera: false,
        speaker: true,
    },
    Help {
        title: "Camera issues",
        icon: Icon::VideoOff,
        tips: &[
            "Check your system settings to make sure Taut Native has permission to access your camera",
            "If you use an external camera, disconnect and reconnect it",
            "Try a different camera",
        ],
        microphone: false,
        camera: true,
        speaker: false,
    },
    Help {
        title: "I can’t share my screen",
        icon: Icon::Screen,
        tips: &[
            "Check your system settings to make sure Taut Native has permission to access your screen",
            "If you have multiple monitors, try disconnecting them",
        ],
        microphone: false,
        camera: false,
        speaker: false,
    },
];

fn help(s: &State, page: &Help) -> El {
    let live = s.huddle.live.as_ref();
    card()
        .key("huddle-help-page")
        .role("region")
        .label(page.title)
        .gap(16.0)
        .child(
            row()
                .gap(8.0)
                .center_y()
                .child(page.icon.el(20.0, theme::text()))
                .child(text(page.title).font(theme::BODY_BOLD).color(theme::text())),
        )
        .child(
            col()
                .w_full()
                .children(page.tips.iter().map(|tip| bullet(tip))),
        )
        .children(
            live.filter(|_| page.microphone)
                .map(|live| microphone(s, live)),
        )
        .children(page.camera.then(|| camera(s)))
        .children(page.speaker.then(|| speaker(s)))
}

/// The buttons to the pages of [`HELP`].
fn questions(open: Option<usize>) -> El {
    let pills = HELP.iter().enumerate().map(|(at, page)| {
        let here = open == Some(at);
        let [fill, ink] = theme::lagoon_plate();
        let pill = ui::plain_button(format!("huddle-help-{at}"), page.title)
            .h(28.0)
            .px(8.0)
            .center()
            .radius(8.0)
            .child(text(page.title).font(theme::BODY).color(if here {
                theme::faint()
            } else {
                ink
            }));
        if here {
            pill.fill(theme::surface()).border(1.0, theme::border())
        } else {
            pill.fill(fill)
                .border(1.0, theme::alpha(ink, 0.12))
                .hover_brightness(1.15)
                .on_press(move |s: &mut State, _: &mut Tx| s.huddle.checkup.help = Some(at))
        }
    });
    col()
        .w_full()
        .child(
            text("Get help with common issues")
                .font(theme::BODY_BOLD)
                .color(theme::text()),
        )
        .child(row().w_full().flex_wrap().py(4.0).gap(8.0).children(pills))
}
