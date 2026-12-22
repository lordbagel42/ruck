//! Measures what the reader waits for. It says little in a debug build, so run it with
//! `cargo test --profile fast -p taut speed -- --ignored --nocapture`.

use std::time::Instant;

use taut_slack::Id;

use super::timeline;
use crate::messages::Spot;
use crate::testing::Window;

const MESSAGES: usize = 10_000;

pub(crate) struct Times(pub(crate) Vec<f64>);

impl From<Vec<f64>> for Times {
    fn from(mut times: Vec<f64>) -> Self {
        times.sort_by(f64::total_cmp);
        Self(times)
    }
}

impl Times {
    pub(crate) fn of(count: usize, mut run: impl FnMut(usize)) -> Self {
        let times: Vec<f64> = (0..count)
            .map(|at| {
                let start = Instant::now();
                run(at);
                start.elapsed().as_secs_f64() * 1e3
            })
            .collect();
        Self::from(times)
    }

    fn at(&self, part: f64) -> f64 {
        self.0[((self.0.len() - 1) as f64 * part).round() as usize]
    }

    pub(crate) fn print(&self, what: &str) {
        println!(
            "{what:<34} p50 {:6.2}  p90 {:6.2}  p99 {:6.2}  max {:6.2} ms",
            self.at(0.5),
            self.at(0.9),
            self.at(0.99),
            self.at(1.0)
        );
    }
}

fn channel(window: &Window, name: &str) -> Id {
    let store = window.rt.state.store();
    let found = store.channels().find(|channel| *channel.name == *name);
    found.map(|channel| channel.id.clone()).expect(name)
}

fn scroll(window: &mut Window, what: &str, frames: usize, by: f32) {
    Times::of(frames, |_| {
        window.rt.wheel(700.0, 400.0, by);
        window.rt.frame(1.0 / 120.0);
    })
    .print(what);
}

/// A window with every message of `#general` loaded.
fn loaded() -> (Window, Id) {
    let mut window = Window::with_messages(MESSAGES);
    let general = channel(&window, "general");
    let spot = Spot {
        channel: general.clone(),
        thread: None,
        split: false,
    };
    window.until("every message is loaded", |s| {
        let cmd = s.shared.store.borrow_mut().load_older(&spot.channel);
        s.send(cmd);
        let store = s.store();
        timeline(&store, &spot).is_some_and(|t| t.messages.len() > 200 && !t.has_more)
    });
    let count = timeline(&window.rt.state.store(), &spot).map_or(0, |t| t.messages.len());
    println!("{count} messages");
    for _ in 0..200 {
        window.frame();
    }
    (window, general)
}

#[test]
#[ignore = "a measurement, not a check"]
fn speed_of_scrolling() {
    let (mut window, _) = loaded();
    scroll(&mut window, "scroll up, 40 pt a frame", 2000, 40.0);
    scroll(&mut window, "scroll back down", 2000, -40.0);
    scroll(&mut window, "fling up, 600 pt a frame", 1000, 600.0);
    scroll(&mut window, "fling down", 1000, -600.0);

    Times::of(300, |at| {
        let y = 200.0 + (at % 80) as f32 * 5.0;
        window.rt.pointer_move(700.0, y);
        window.rt.frame(1.0 / 120.0);
    })
    .print("move the pointer over messages");
}

#[test]
#[ignore = "a measurement, not a check"]
fn speed_of_switching() {
    let (mut window, general) = loaded();
    let code = channel(&window, "code");
    for id in [&code, &general] {
        window.run(|s, tx| s.open_channel(id, tx));
        window.until("the channel loads", |s| {
            let store = s.store();
            store.timeline(id).is_some_and(|t| !t.messages.is_empty())
        });
        for _ in 0..100 {
            window.frame();
        }
    }
    Times::of(400, |at| {
        let id = if at % 2 == 0 { &code } else { &general };
        window.rt.update(|s, tx| s.open_channel(id, tx));
        window.rt.frame(1.0 / 120.0);
    })
    .print("switch between loaded channels");
}
