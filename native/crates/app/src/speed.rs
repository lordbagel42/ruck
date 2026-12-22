//! Measures the way around a large workspace. Run it with `native/scripts/measure`.

use rune::{Key, Mods};
use taut_slack::engine::Event;
use taut_slack::model::Channel;

use crate::messages::speed::Times;
use crate::testing::Window;

const CHANNELS: usize = 5_000;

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
            channel.has_unreads = !channel.has_unreads;
            let event = Event::Channel(Box::new(channel));
            s.store_mut().apply(event, std::time::Instant::now());
        });
    })
    .print("a channel gets news");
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
