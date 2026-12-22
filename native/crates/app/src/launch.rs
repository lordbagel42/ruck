//! Command-line flags. Rune reads its own flags, such as `--snap`, from the same line.

use std::path::PathBuf;

use taut_mock::{ME, Mock};
use taut_slack::client::Session;

use crate::persist;

const HELP: &str = "\
usage: taut [--mock | --connect URL [--user ID]] [--quiet] [--messages N] [--data DIR]

  --mock          open local test workspaces, no sign-in needed
  --quiet         with --mock: nobody else talks
  --messages N    with --mock: messages in #general
  --connect URL   use a taut-mock server that already runs
  --user ID       with --connect: who to sign in as (default U0ME)
  --data DIR      keep settings, workspaces and plugins in this folder";

#[derive(Clone, Debug, Default)]
pub struct Launch {
    /// Start a test workspace in this process.
    pub mock: Option<taut_mock::Options>,
    /// Start a second test workspace beside it.
    pub second: bool,
    /// Use this session instead of the saved one.
    pub session: Option<Session>,
    pub data: Option<PathBuf>,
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

    pub fn from_args(args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut launch = Self::default();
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
                "--messages" => messages = Some(value()?.parse().map_err(|_| HELP.to_owned())?),
                "--connect" => url = Some(value()?),
                "--user" => user = value()?,
                "--data" => launch.data = Some(value()?.into()),
                "--help" | "-h" => return Err(HELP.to_owned()),
                _ => {}
            }
        }
        if let Some(mock) = &mut launch.mock {
            mock.chatter = !quiet;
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
