//! What Taut did in the last moments, for the log at Taut's server and for bug reports. Both send
//! the same [`Entry`]s, so the server needs only one model.
//!
//! An entry holds names, codes, sizes and times. It never holds what people wrote, the name or ID
//! of a person, a channel or a workspace, an address, a token or a cookie. Names that the app
//! chooses are `&'static str`, so that nothing else can get in. Names from outside go through the
//! filters of [`report`].

use std::collections::VecDeque;
use std::panic;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::client::{Client, http};
use crate::report;
use crate::store::client_msg_id as uuid;

/// The version of the JSON. A change that an older server cannot read makes it larger.
pub const VERSION: u32 = 1;
/// Taut's own server, for the log, bug reports and updates.
pub const SERVER: &str = "https://tn.raygen.dev";
/// The largest screenshot that the server takes, in bytes.
pub const LARGEST: usize = 10 << 20;
/// How long the server may take for one request.
const PATIENCE: Duration = Duration::from_secs(30);
/// How far back a bug report looks.
pub const RECENT: Duration = Duration::from_secs(30);
/// The longest description that the server takes, in characters.
pub const LONGEST: usize = 4000;
/// The most entries that stay in memory.
const MOST: usize = 2000;

/// One thing that happened.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Entry {
    /// Counts up from 1 in each run. With [`Source::session`] it names the entry, so the server
    /// keeps an entry once when it comes in the log and in a report.
    pub seq: u64,
    /// Unix milliseconds.
    pub at: i64,
    #[serde(flatten)]
    pub what: What,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum What {
    /// A request to Slack, when its answer came.
    Request {
        /// A method such as `conversations.replies`, `plugin` for one that a plugin chose, or
        /// `file` for a download.
        method: String,
        /// Absent where no answer came.
        status: Option<u16>,
        /// Slack's error code, or `no_connection`, `no_answer` or `connection_lost`.
        code: Option<String>,
        ms: u32,
        /// Bytes of the answer.
        size: u64,
    },
    /// Something that [`report`] counts.
    Problem { what: String, code: String },
    /// The user went to another place.
    Page(Page),
    /// Taut itself failed.
    Error {
        /// `panic`, `plugin` or `task`.
        source: &'static str,
        /// The place in Taut's code, such as `crates/app/src/view.rs:12:5`. Never the message,
        /// which can quote what somebody wrote.
        place: String,
    },
    /// A number, such as the time that a frame took.
    Measure { name: &'static str, value: f64 },
}

/// Where the user is, without which channel or person it is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Page {
    /// Such as `channel`, `activity` or `search`.
    pub view: &'static str,
    /// Such as `public`, `private`, `direct` or `group`.
    pub conversation: Option<&'static str>,
    /// The side pane, such as `thread` or `profile`.
    pub pane: Option<&'static str>,
}

/// The app that sends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Source {
    pub app: &'static str,
    pub version: &'static str,
    /// Such as `macos-aarch64`.
    pub platform: String,
    /// Another random UUID in each run.
    pub session: String,
}

/// Entries of the last [`RECENT`] time, oldest first.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Context {
    /// Unix milliseconds.
    pub from: i64,
    pub to: i64,
    /// Whether the memory had no room for all of them.
    pub cut: bool,
    pub entries: Vec<Entry>,
}

/// What the user points at. Its name can quote a message, so the form shows it before it goes.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Element {
    /// Such as `button`.
    pub role: String,
    pub name: String,
    /// Left, top, width and height, in points of the window.
    pub bounds: [f32; 4],
    /// Width and height.
    pub window: [f32; 2],
}

/// The body of `POST /v1/reports`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Report {
    pub v: u32,
    /// A random UUID. The server keeps a report that comes twice once.
    pub id: String,
    pub source: Source,
    /// The user's own words, which nothing filters.
    pub description: String,
    pub page: Page,
    pub element: Option<Element>,
    /// Whether a picture came before, with `PUT /v1/reports/{id}/screenshot`.
    pub screenshot: bool,
    pub context: Context,
}

impl Report {
    /// Takes what happened until now. Make it when the user opens the form, or the form itself
    /// pushes the fault out of the time that it covers.
    pub fn new() -> Self {
        let log = log();
        Self {
            v: VERSION,
            id: uuid(),
            source: SOURCE.clone(),
            description: String::new(),
            page: log.page,
            element: None,
            screenshot: false,
            context: log.recent(now()),
        }
    }

    pub fn describe(&mut self, words: &str) {
        self.description = words.trim().chars().take(LONGEST).collect();
    }

    /// Sends the report on another thread. `picture` is a PNG. `done` runs on that thread, with
    /// the ID of the report or with what to tell the user. The same report can go again after a
    /// failure: the server keeps it once.
    pub fn send(
        mut self,
        server: String,
        picture: Option<Vec<u8>>,
        done: impl FnOnce(Result<String, String>) + Send + 'static,
    ) {
        self.screenshot = picture.is_some();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            done(match runtime {
                Ok(runtime) => runtime.block_on(self.deliver(&server, picture)),
                Err(error) => Err(error.to_string()),
            });
        });
    }

    async fn deliver(self, server: &str, picture: Option<Vec<u8>>) -> Result<String, String> {
        if picture.as_ref().is_some_and(|png| png.len() > LARGEST) {
            return Err("The screenshot is too large".into());
        }
        let failed = |error: reqwest::Error| match error.status() {
            Some(status) => format!("Taut's server refused the report: {status}"),
            None => "No connection to Taut's server".to_owned(),
        };
        let http = http().timeout(PATIENCE).build().map_err(failed)?;
        let reports = format!("{server}/v1/reports");
        if let Some(png) = picture {
            let place = format!("{reports}/{}/screenshot", self.id);
            let sent = http
                .put(place)
                .header("Content-Type", "image/png")
                .body(png);
            let answer = sent.send().await.map_err(failed)?;
            answer.error_for_status().map_err(failed)?;
        }
        let body = serde_json::to_vec(&self).map_err(|error| error.to_string())?;
        let sent = http
            .post(reports)
            .header("Content-Type", "application/json");
        let answer = sent.body(body).send().await.map_err(failed)?;
        answer.error_for_status().map_err(failed)?;
        Ok(self.id)
    }
}

impl Default for Report {
    fn default() -> Self {
        Self::new()
    }
}

pub static SOURCE: LazyLock<Source> = LazyLock::new(|| Source {
    app: "native",
    version: env!("CARGO_PKG_VERSION"),
    platform: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
    session: uuid(),
});

#[derive(Default)]
struct Log {
    entries: VecDeque<Entry>,
    last: u64,
    page: Page,
}

static LOG: LazyLock<Mutex<Log>> = LazyLock::new(Mutex::default);

fn log() -> MutexGuard<'static, Log> {
    LOG.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |now| now.as_millis() as i64)
}

impl Log {
    fn add(&mut self, at: i64, what: What) {
        if self.entries.len() == MOST {
            self.entries.pop_front();
        }
        self.last += 1;
        let seq = self.last;
        self.entries.push_back(Entry { seq, at, what });
    }

    fn recent(&self, to: i64) -> Context {
        let from = to - RECENT.as_millis() as i64;
        let entries: Vec<_> = self
            .entries
            .iter()
            .filter(|e| e.at >= from)
            .cloned()
            .collect();
        // The oldest one that is left can be younger than the time that the report covers.
        let cut = self
            .entries
            .front()
            .is_some_and(|e| e.seq > 1 && e.at > from);
        Context {
            from,
            to,
            cut,
            entries,
        }
    }
}

/// Where the log and reports go. `TAUT_SERVER` changes it, and what happens on a test workspace
/// stays there.
pub fn server(client: Option<&Client>) -> String {
    std::env::var("TAUT_SERVER").unwrap_or_else(|_| {
        let test = client.filter(|client| client.is_local());
        test.map_or(SERVER, |client| &client.session().base_url)
            .to_owned()
    })
}

pub fn note(what: What) {
    log().add(now(), what);
}

/// Tells where the user is now.
pub fn page(page: Page) {
    let mut log = log();
    if log.page != page {
        log.page = page;
        log.add(now(), What::Page(page));
    }
}

/// Notes a request to Slack. `method` and `code` can come from a server or a plugin.
pub(crate) fn request(
    method: &str,
    status: Option<u16>,
    code: Option<&str>,
    start: Instant,
    size: u64,
) {
    note(What::Request {
        method: report::method(method).to_owned(),
        status,
        code: code.map(|code| report::code(code).to_owned()),
        ms: start.elapsed().as_millis() as u32,
        size,
    });
}

/// Notes each panic, then does what was done before.
pub fn watch_panics() {
    let before = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        let place = info.location().map_or_else(String::new, |at| {
            format!("{}:{}:{}", short(at.file()), at.line(), at.column())
        });
        // A panic while this thread holds the log must not wait for itself.
        if let Ok(mut log) = LOG.try_lock() {
            let source = "panic";
            log.add(now(), What::Error { source, place });
        }
        before(info);
    }));
}

/// A path without the folders of the person who built Taut.
fn short(path: &str) -> &str {
    let at = path.rfind("crates/").or_else(|| path.rfind("/src/"));
    at.map_or("?", |at| path[at..].trim_start_matches('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measure(name: &'static str) -> What {
        What::Measure { name, value: 1.0 }
    }

    #[test]
    fn a_context_covers_only_the_last_moments() {
        let mut log = Log::default();
        log.add(9_999, measure("before"));
        log.add(10_000, measure("first"));
        log.add(40_000, measure("last"));
        let context = log.recent(40_000);
        let seqs: Vec<_> = context.entries.iter().map(|entry| entry.seq).collect();
        assert_eq!((seqs, context.cut), (vec![2, 3], false));
        for _ in 0..MOST {
            log.add(40_001, measure("more"));
        }
        let context = log.recent(40_001);
        assert_eq!((context.entries.len(), context.cut), (MOST, true));
    }

    /// Taut's server reads exactly this.
    #[test]
    fn the_json_is_the_one_that_the_server_reads() {
        let mut log = Log::default();
        let code = Some("ratelimited".to_owned());
        log.add(
            1_000,
            What::Request {
                method: "conversations.replies".into(),
                status: Some(429),
                code,
                ms: 184,
                size: 52,
            },
        );
        log.add(
            2_000,
            What::Page(Page {
                view: "channel",
                conversation: Some("private"),
                pane: None,
            }),
        );
        let entries = serde_json::to_value(log.recent(3_000).entries).unwrap();
        let wanted = serde_json::json!([
            {"seq": 1, "at": 1000, "kind": "request", "method": "conversations.replies",
             "status": 429, "code": "ratelimited", "ms": 184, "size": 52},
            {"seq": 2, "at": 2000, "kind": "page", "view": "channel", "conversation": "private",
             "pane": null},
        ]);
        assert_eq!(entries, wanted);
    }

    #[test]
    fn a_place_does_not_tell_who_built_taut() {
        assert_eq!(
            short("/Users/orpheus/taut/crates/app/src/view.rs"),
            "crates/app/src/view.rs"
        );
        assert_eq!(
            short("/home/orpheus/.cargo/registry/tokio-1.2/src/lib.rs"),
            "src/lib.rs"
        );
        assert_eq!(short("/home/orpheus/notes.rs"), "?");
    }
}
