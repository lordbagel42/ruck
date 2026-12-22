//! Command-line flags. Rune reads its own flags, such as `--snap`, from the same line.

use std::cell::Cell;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::Duration;

use rune::Cx;

use taut_mock::{ME, Mock};
use taut_slack::client::Session;

use crate::persist::{self, Frame, Saved};
use crate::state::{Page, State};

const HELP: &str = "\
usage: taut [--mock [--enterprise] | --connect URL [--user ID]] [--quiet] [--messages N] [--data DIR]
            [--times] [--hidden] [LINK]

  --mock          open local test workspaces, no sign-in needed
  --quiet         with --mock: nobody else talks
  --messages N    with --mock: messages in #general
  --enterprise    with --mock: the workspace belongs to an Enterprise organization
  --connect URL   use a taut-mock server that already runs
  --user ID       with --connect: who to sign in as (default U0ME)
  --data DIR      keep settings, workspaces and plugins in this folder
  --hidden        start behind the icon in the notification area
  --times         print how long the start takes. scripts/measure reads it
  --version       print the version
  LINK            open a slack:// link, or the https:// address of a channel or message";

#[derive(Clone, Debug, Default)]
pub struct Launch {
    /// Start a test workspace in this process.
    pub mock: Option<taut_mock::Options>,
    /// Start a second test workspace beside it.
    pub second: bool,
    /// Use this session instead of the saved one.
    pub session: Option<Session>,
    pub data: Option<PathBuf>,
    pub times: bool,
    pub hidden: bool,
}

impl Launch {
    /// Where to keep files. A test workspace has its own place, so that it never changes the
    /// user's settings. Snapshots and tests keep nothing, so that they repeat.
    pub fn folder(&self) -> Option<PathBuf> {
        if self.data.is_some() || cfg!(test) || rune::is_headless() {
            return self.data.clone();
        }
        let folder = persist::default_folder()?;
        let test = self.mock.is_some() || self.session.is_some();
        Some(if test {
            folder.with_file_name("taut-test")
        } else {
            folder
        })
    }

    /// Whether this is the user's own Taut, not one for a test.
    pub fn is_own(&self) -> bool {
        self.data.is_none() && self.mock.is_none() && self.session.is_none()
    }

    /// Where the main window was at the last run.
    pub fn frame(&self) -> Option<Frame> {
        persist::frame(&self.folder()?)
    }

    /// Starts to read what the window shows first, if a saved workspace opens.
    pub fn first_copy(&self) -> Option<Receiver<Saved>> {
        let saved = self.mock.is_none() && self.session.is_none();
        persist::first_copy(self.folder().filter(|_| saved)?)
    }

    pub fn from_args(args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut launch = Self::default();
        let mut enterprise = false;
        let (mut quiet, mut messages, mut url, mut user) = (false, None, None, ME.to_owned());
        let mut args = args;
        while let Some(arg) = args.next() {
            let mut value = || args.next().ok_or_else(|| HELP.to_owned());
            match arg.as_str() {
                "--mock" => {
                    launch.mock = Some(taut_mock::Options::default());
                    launch.second = true;
                }
                "--quiet" => quiet = true,
                "--enterprise" => enterprise = true,
                "--messages" => messages = Some(value()?.parse().map_err(|_| HELP.to_owned())?),
                "--connect" => url = Some(value()?),
                "--user" => user = value()?,
                "--times" => launch.times = true,
                "--hidden" => launch.hidden = !rune::is_headless(),
                "--data" => launch.data = Some(value()?.into()),
                "--version" => return Err(crate::update::version()),
                "--help" | "-h" => return Err(HELP.to_owned()),
                _ => {}
            }
        }
        if let Some(mock) = &mut launch.mock {
            mock.chatter = !quiet;
            mock.enterprise = enterprise;
            mock.messages = messages.unwrap_or(mock.messages);
        }
        launch.session = url.map(|url| Session {
            base_url: url.trim_end_matches('/').to_owned(),
            token: Mock::token(&user),
            cookie: Mock::cookie(&user),
            ..Session::default()
        });
        Ok(launch)
    }
}

/// Watches the start for `--times`: when a frame first shows a conversation with its messages.
#[derive(Default)]
pub struct Start {
    empty: Cell<bool>,
    full: Cell<bool>,
    said: bool,
}

impl Start {
    /// Runs with each view. Asks for a wake right after the first full frame.
    pub fn viewed(&self, s: &State, cx: &Cx<State>) {
        if !s.launch.times || self.full.get() {
            return;
        }
        rune::marks::mark("view");
        let store = s.store();
        let full = match &s.page {
            Page::Channel(id) => store.timeline(id).is_some_and(|it| !it.messages.is_empty()),
            _ => false,
        };
        self.full.set(full);
        if full {
            cx.wake_at_unix(cx.unix_ms());
        } else {
            self.empty.set(true);
        }
    }

    /// Runs after each view.
    pub fn drawn(&self, s: &State) {
        if s.launch.times && !self.said {
            rune::marks::mark("view.done");
        }
    }

    /// Runs after each frame.
    pub fn tell(&mut self, times: bool) {
        if !times || self.said || !self.full.get() {
            return;
        }
        self.said = true;
        let now = rune::process_age().unwrap_or_default();
        let say = |what: &str, age: Duration| println!("{what} {:.1}", age.as_secs_f64() * 1e3);
        let mut full = now;
        for (what, at) in rune::marks::marks() {
            let age = now.saturating_sub(at.elapsed());
            say(what, age);
            if what == "frame.first.presented" && !self.empty.get() {
                full = age;
            }
        }
        for (what, value) in rune::marks::metrics() {
            if what.ends_with("_ns") {
                println!("{what} {:.1} ms", value as f64 / 1e6);
            }
        }
        say("full", full);
        println!("empty-first {}", self.empty.get());
    }
}
