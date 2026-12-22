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
