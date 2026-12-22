//! The whole app in a test: the real window without a screen, on a test workspace of its own.

use std::time::{Duration, Instant};

use rune::{Env, Ime, Key, KeyEvent, Mods, Runtime, Tx};

use crate::launch::Launch;
use crate::state::State;

pub struct Window {
    pub rt: Runtime<State>,
}

impl Window {
    /// A window that shows a loaded workspace.
    pub fn new() -> Self {
        Self::with_messages(taut_mock::Options::default().messages)
    }

    /// The same with this many messages in #general.
    pub fn with_messages(messages: usize) -> Self {
        let launch = Launch {
            mock: Some(taut_mock::Options {
                chatter: false,
                messages,
                ..taut_mock::Options::default()
            }),
            ..Launch::default()
        };
        let app = crate::app(launch);
        let mut window = Self {
            rt: app.headless_runtime((1280.0, 800.0), Env::default()),
        };
        window.until("the workspace loads", |s| {
            s.store().booted && s.page != crate::state::Page::Empty
        });
        window
    }

    pub fn frame(&mut self) {
        self.rt.frame(1.0 / 60.0);
    }

    /// Draws until something holds, for what needs the network.
    pub fn until(&mut self, what: &str, holds: impl Fn(&State) -> bool) {
        let start = Instant::now();
        loop {
            self.rt.invalidate();
            self.frame();
            if holds(&self.rt.state) {
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "waited until {what}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Runs what a button would run.
    pub fn run(&mut self, run: impl FnOnce(&mut State, &mut Tx)) {
        self.rt.update(run);
        self.frame();
    }

    pub fn click(&mut self, key: &str) {
        self.rt.click(key);
        self.frame();
    }

    /// Types text one character at a time, as a keyboard does.
    pub fn write(&mut self, text: &str) {
        for c in text.chars() {
            self.rt.ime(Ime::Commit(c.to_string()));
            self.frame();
        }
    }

    pub fn press(&mut self, key: Key) {
        self.press_with(key, Mods::default());
    }

    pub fn press_with(&mut self, key: Key, mods: Mods) {
        self.rt.key(KeyEvent { key, mods });
        self.frame();
    }
}
