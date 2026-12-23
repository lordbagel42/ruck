//! The whole app in a test: the real window without a screen, on a test workspace of its own.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use taut_mock::{ME, Mock};
use taut_slack::client::Session;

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
        let options = taut_mock::Options {
            chatter: false,
            messages,
            ..taut_mock::Options::default()
        };
        let mut window = Self::open((1280.0, 800.0), Some(options), None);
        window.loaded();
        window
    }

    /// A window with two workspaces that are connected.
    pub fn pair() -> Self {
        let options = taut_mock::Options {
            chatter: false,
            ..taut_mock::Options::default()
        };
        let app = crate::app(Launch {
            mock: Some(options),
            second: true,
            ..Launch::default()
        });
        let mut window = Self {
            rt: app.headless_runtime((1280.0, 800.0), Env::default()),
        };
        window.loaded();
        window.until("the other workspace loads", |s| s.places().len() == 2);
        window
    }

    /// The same in a window of another size.
    pub fn sized(width: f32, height: f32) -> Self {
        let options = taut_mock::Options {
            chatter: false,
            ..taut_mock::Options::default()
        };
        let mut window = Self::open((width, height), Some(options), None);
        window.loaded();
        window
    }

    /// A window on a `taut-mock` that runs in a process of its own, so that what this process
    /// uses is what the app uses.
    #[cfg(target_os = "linux")]
    pub fn connected(url: &str) -> Self {
        Self::with_session(Session {
            base_url: url.to_owned(),
            token: Mock::token(ME),
            cookie: Mock::cookie(ME),
            ..Session::default()
        })
    }

    pub fn with_session(session: Session) -> Self {
        let app = crate::app(Launch {
            session: Some(session),
            ..Launch::default()
        });
        let mut window = Self {
            rt: app.headless_runtime((1280.0, 800.0), Env::default()),
        };
        window.loaded();
        window
    }

    /// A window that keeps its files in a folder, before anything is loaded.
    pub fn open(size: (f32, f32), mock: Option<taut_mock::Options>, data: Option<PathBuf>) -> Self {
        let app = crate::app(Launch {
            mock,
            data,
            ..Launch::default()
        });
        Self {
            rt: app.headless_runtime(size, Env::default()),
        }
    }

    pub fn loaded(&mut self) {
        self.until("the workspace loads", |s| {
            s.store().booted && s.page != crate::state::Page::Empty
        });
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

    /// Presses the middle of an element, as a pointer does. `Runtime::click` ends all motion
    /// first, and that moves a list to its end.
    #[track_caller]
    pub fn click(&mut self, key: &str) {
        self.frame();
        // It can be outside the part of a list that shows.
        let near = key.to_owned();
        self.run(move |_, tx| tx.scroll_into_view(near));
        let Some((x, y)) = self.rt.find(key) else {
            panic!("there is no {key}");
        };
        self.click_at(x, y);
    }

    pub fn click_at(&mut self, x: f32, y: f32) {
        self.rt.pointer_move(x, y);
        self.rt.pointer_down(x, y);
        self.rt.pointer_up(x, y);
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
