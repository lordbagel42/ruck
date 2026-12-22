//! Measures the way around a large workspace. Run it with `native/scripts/measure`.

use std::sync::Arc;

use rune::{Key, Mods};
use taut_slack::Ts;
use taut_slack::engine::Event;
use taut_slack::model::{Channel, Message, User};
use taut_slack::store::{Snapshot, Store};

use crate::messages::speed::Times;
use crate::testing::Window;

const CHANNELS: usize = 5_000;
const PEOPLE: usize = 20_000;

/// A window on a workspace with thousands of channels, some with news.
fn large() -> Window {
    let mut window = Window::new();
    let channels = (0..CHANNELS).map(|at| Channel {
        id: format!("CLARGE{at:05}").as_str().into(),
        name: format!("channel-{at}"),
        is_member: true,
        has_unreads: at % 9 == 0,
        mentions: u32::from(at % 90 == 0),
        ..Channel::default()
    });
    let channels = channels.collect();
    window.run(|s, _| {
        s.store_mut()
            .apply(Event::Channels(channels), std::time::Instant::now())
    });
    for _ in 0..60 {
        window.frame();
    }
    window
}

#[test]
#[ignore = "a measurement, not a check"]
fn speed_of_a_large_workspace() {
    let mut window = large();
    for (what, by) in [
        ("scroll the sidebar, 40 pt a frame", 40.0),
        ("fling the sidebar, 600 pt a frame", -600.0),
    ] {
        Times::of(1000, |_| {
            window.rt.wheel(200.0, 500.0, -by);
            window.rt.frame(1.0 / 120.0);
        })
        .print(what);
    }
    let alt = Mods {
        alt: true,
        ..Mods::NONE
    };
    Times::of(400, |_| window.press_with(Key::Down, alt)).print("the next channel, not loaded");
    Times::of(400, |at| {
        window.run(|s, _| {
            let id = format!("CLARGE{at:05}");
            let known = s.store().channel(&id).cloned();
            let mut channel = Channel::clone(&known.unwrap());
            channel.topic = format!("topic {at}");
            let event = Event::Channel(Box::new(channel));
            s.store_mut().apply(event, std::time::Instant::now());
        });
    })
    .print("a channel gets a topic");
    Times::of(400, |at| {
        window.run(|s, _| {
            let message = Message {
                ts: Ts(2_000_000_000_000_000 + at as u64),
                user: Some("U1".into()),
                ..Message::default()
            };
            let event = Event::Message {
                channel: format!("CLARGE{:05}", 4_000 + at).as_str().into(),
                message: Arc::new(message),
            };
            s.store_mut().apply(event, std::time::Instant::now());
        });
    })
    .print("a message arrives elsewhere");
    window.press_with(
        Key::Command('k'),
        Mods {
            cmd: true,
            ctrl: true,
            ..Mods::NONE
        },
    );
    let letters = "channel-4321";
    Times::of(120, |at| {
        if at % 24 < 12 {
            window.write(&letters[at % 24..=at % 24]);
        } else {
            window.press(Key::Backspace);
        }
    })
    .print("a key in the switcher");
}

/// The window thread makes the copy, and the first frame waits until it is read.
#[test]
#[ignore = "a measurement, not a check"]
fn speed_of_a_large_copy() {
    let window = large();
    let people = (0..PEOPLE).map(|at| User {
        id: format!("ULARGE{at:05}").as_str().into(),
        handle: format!("person{at}"),
        display_name: format!("Person {at}"),
        real_name: format!("Person Number {at}"),
        title: "Makes things".to_owned(),
        avatar: Some(format!(
            "https://avatars.slack-edge.com/2024-01-01/{at}_72.png"
        )),
        avatar_large: Some(format!(
            "https://avatars.slack-edge.com/2024-01-01/{at}_512.png"
        )),
        ..User::default()
    });
    let mut store = window.rt.state.store_mut();
    store.apply(Event::Users(people.collect()), std::time::Instant::now());
    Times::of(20, |_| drop(store.snapshot())).print("take a copy of the workspace");
    let copy = serde_json::to_vec(&store.snapshot()).unwrap();
    println!("the copy is {:.1} MB", copy.len() as f64 / 1e6);
    Times::of(20, |_| {
        serde_json::from_slice::<Snapshot>(&copy).unwrap();
    })
    .print("read the copy");
    Times::of(20, |_| {
        let mut fresh = Store::default();
        fresh.restore(serde_json::from_slice(&copy).unwrap());
    })
    .print("read and restore the copy");
}

/// What the app does on a workspace as large as the largest ones. Start
/// `taut-mock --quiet --large 5 --port 4041` first, and run this with
/// `TAUT_MOCK_URL=http://127.0.0.1:4041`.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "a measurement, not a check"]
fn speed_of_the_largest_workspace() {
    use std::time::{Duration, Instant};

    use crate::messages::tests::resident;

    let url = std::env::var("TAUT_MOCK_URL").expect("TAUT_MOCK_URL");
    let start = Instant::now();
    let mut window = Window::connected(&url);
    println!("shows messages after {} ms", start.elapsed().as_millis());
    let say = |window: &Window, what: &str| {
        let store = window.rt.state.store();
        println!(
            "{what:<34} {:6.1} MB, knows {} people, {} channels, {} emoji",
            resident(),
            store.users().count(),
            store.channels().count(),
            store.emoji.len(),
        );
    };
    let rest = |window: &mut Window, seconds: f64| {
        let until = Instant::now() + Duration::from_secs_f64(seconds);
        let mut times = Vec::new();
        while Instant::now() < until {
            let start = Instant::now();
            window.frame();
            times.push(start.elapsed().as_secs_f64() * 1e3);
            std::thread::sleep(Duration::from_millis(8));
        }
        Times::from(times)
    };
    rest(&mut window, 3.0);
    say(&window, "after the start");
    let busy: taut_slack::Id = "CXBUSY".into();
    window.run(|s, tx| s.open_channel(&busy, tx));
    rest(&mut window, 0.5);
    let root = window.rt.state.store().timeline(&busy).and_then(|open| {
        let mut all = open.messages.iter();
        all.find(|message| message.reply_count >= 1_000)
            .map(|root| root.ts)
    });
    assert!(root.is_some(), "the thread with many replies is new enough");
    Times::of(600, |at| {
        window
            .rt
            .wheel(200.0, 500.0, if at < 300 { -200.0 } else { 200.0 });
        window.rt.frame(1.0 / 120.0);
    })
    .print("scroll the sidebar");
    let alt = Mods {
        alt: true,
        ..Mods::NONE
    };
    let switches = |window: &mut Window, what: &str| {
        // The first time, the frame of the key shows grey bars. The messages come in a later one.
        let (mut first, mut slowest) = (Vec::new(), Vec::new());
        for _ in 0..100 {
            let start = Instant::now();
            window.press_with(Key::Down, alt);
            let time = start.elapsed().as_secs_f64() * 1e3;
            let later = rest(window, 0.1).0;
            first.push(time);
            slowest.push(later.into_iter().fold(time, f64::max));
        }
        println!("{what}");
        Times::from(first).print("  the frame of the key");
        Times::from(slowest).print("  the slowest frame until it rests");
        for _ in 0..100 {
            window.press_with(Key::Up, alt);
        }
        say(window, "");
    };
    switches(&mut window, "to 100 channels, not loaded");
    switches(&mut window, "to the same channels again");

    let ctrl = Mods {
        cmd: true,
        ctrl: true,
        ..Mods::NONE
    };
    let keys = |window: &mut Window, what: &str, text: &str| {
        let mut times = Vec::new();
        for _ in 0..4 {
            for letter in text.chars() {
                let start = Instant::now();
                window.write(&letter.to_string());
                times.push(start.elapsed().as_secs_f64() * 1e3);
                times.extend(rest(window, 0.12).0);
            }
            for _ in text.chars() {
                window.press(Key::Backspace);
            }
        }
        Times::from(times).print(what);
        say(window, "");
    };
    window.press_with(Key::Command('k'), ctrl);
    keys(&mut window, "a key in the switcher", "robotics-help-24");
    window.press(Key::Escape);
    rest(&mut window, 0.3);

    window.run(|s, tx| s.open_channel(&busy, tx));
    rest(&mut window, 1.0);
    window.run(|_, tx| tx.focus("composer", false));
    rest(&mut window, 0.5);
    keys(&mut window, "write a mention", "@hassan");
    keys(&mut window, "write an emoji", ":parrot-s");
    window.run(|s, tx| {
        crate::emoji_picker::open(s, crate::emoji_picker::Target::default(), "composer", tx);
    });
    rest(&mut window, 0.5).print("the emoji picker opens");
    keys(&mut window, "a key in the emoji picker", "parrot");
    let (x, y) = (900.0, 500.0);
    let mut times = Vec::new();
    for _ in 0..900 {
        window.rt.wheel(x, y, -300.0);
        let start = Instant::now();
        window.rt.frame(1.0 / 120.0);
        times.push(start.elapsed().as_secs_f64() * 1e3);
        std::thread::sleep(Duration::from_millis(4));
    }
    Times::from(times).print("scroll the emoji picker");
    say(&window, "");
    window.press(Key::Escape);
    rest(&mut window, 0.3);

    rest(&mut window, 60.0).print("a busy channel for a minute");
    say(&window, "");
    if let Some(root) = root {
        let start = Instant::now();
        window.run(|s, tx| s.open_thread(&busy, root, tx));
        window.until("the thread loads", |s| {
            let store = s.store();
            store
                .thread(&busy, root)
                .is_some_and(|thread| thread.messages.len() > 1_000)
        });
        println!("1,000 replies after {} ms", start.elapsed().as_millis());
        Times::of(1200, |at| {
            window
                .rt
                .wheel(1100.0, 400.0, if at < 600 { 200.0 } else { -200.0 });
            window.rt.frame(1.0 / 120.0);
        })
        .print("scroll the thread");
        say(&window, "");
    }
    window.run(crate::directory::open);
    rest(&mut window, 2.0).print("all channels open");
    window.run(crate::directory::open_people);
    rest(&mut window, 2.0).print("all people open");
    say(&window, "at the end");
}

/// The memory of somebody who reads all day in the largest workspace: conversations with photos,
/// films and emoji that move, long threads and the emoji picker. The server is the same as above.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "a measurement, not a check"]
fn memory_of_a_long_day() {
    use std::time::{Duration, Instant};

    use crate::messages::tests::resident;

    let url = std::env::var("TAUT_MOCK_URL").expect("TAUT_MOCK_URL");
    let rounds = std::env::var("TAUT_ROUNDS").map_or(300, |text| text.parse().unwrap());
    let mut window = Window::connected(&url);
    let rest = |window: &mut Window, seconds: f64| {
        let until = Instant::now() + Duration::from_secs_f64(seconds);
        while Instant::now() < until {
            window.frame();
            std::thread::sleep(Duration::from_millis(8));
        }
    };
    rest(&mut window, 3.0);
    let mut mine: Vec<taut_slack::Id> = {
        let store = window.rt.state.store();
        let mine = store.channels().filter(|channel| channel.is_member);
        mine.map(|channel| channel.id.clone()).collect()
    };
    mine.sort();
    let busy: taut_slack::Id = "CXBUSY".into();
    let start = Instant::now();
    for round in 0..rounds {
        if round % 10 == 0 {
            let store = window.rt.state.store();
            println!(
                "{:4.0} s  round {round:4}  {:6.1} MB  pictures {:6.1} MB  {} people",
                start.elapsed().as_secs_f64(),
                resident(),
                window.rt.state.pictures.bytes() as f64 / 1e6,
                store.users().count(),
            );
        }
        let place = if round % 5 == 4 {
            &busy
        } else {
            &mine[round * 7 % mine.len()]
        };
        window.run(|s, tx| s.open_channel(place, tx));
        rest(&mut window, 0.3);
        for _ in 0..40 {
            window.rt.wheel(800.0, 400.0, 250.0);
            window.frame();
            std::thread::sleep(Duration::from_millis(8));
        }
        rest(&mut window, 0.5);
        if round % 20 == 10 {
            window.run(|s, tx| {
                crate::emoji_picker::open(
                    s,
                    crate::emoji_picker::Target::default(),
                    "composer",
                    tx,
                );
            });
            for _ in 0..200 {
                window.rt.wheel(900.0, 500.0, -300.0);
                window.frame();
                std::thread::sleep(Duration::from_millis(4));
            }
            window.press(Key::Escape);
        }
    }
    window.run(|s, tx| s.open_channel(&mine[0], tx));
    rest(&mut window, 5.0);
    println!("at rest {:6.1} MB", resident());
}
