//! What Ruck did in the last moments, for the log at Ruck's server and for bug reports. Both send
//! the same [`Entry`]s, so the server needs only one model.
//!
//! [`upload`] sends the log, and what is left at the end of a run waits in a small file for the
//! next one. That is how a crash gets there. The user chooses for each [`Topic`] whether it is
//! noted at all and whether it goes to the disk and the server, see [`privacy`].
//!
//! An entry holds names, codes, sizes and times. It never holds what people wrote, the name or ID
//! of a person, a channel or a workspace, an address, a token or a cookie. A key is in it only
//! when it writes nothing. Names that the app
//! chooses are `&'static str`, so that nothing else can get in. Names from outside go through the
//! filters of [`report`].

use std::collections::VecDeque;
use std::panic;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use ring::rand::{SecureRandom, SystemRandom};
use serde::Serialize;

use crate::client::{Client, http};
use crate::privacy::{self, Share, Topic};
use crate::store::client_msg_id as uuid;
use crate::{otel, report};

/// The version of the JSON. A change that an older server cannot read makes it larger.
pub const VERSION: u32 = 1;
/// Ruck's own server, for the log, bug reports and updates.
pub const SERVER: &str = "https://ruck.raygen.dev";
/// The largest screenshot that the server takes, in bytes.
pub const LARGEST: usize = 10 << 20;
/// How long the server may take for one request.
const PATIENCE: Duration = Duration::from_secs(30);
/// The longest description that the server takes, in characters.
pub const LONGEST: usize = 4000;
/// The most entries that stay in memory, and that the server takes at once.
const MOST: usize = 2000;
/// How often the log goes to the server.
const EVERY: Duration = Duration::from_secs(20);
/// So long the same thing again counts on in the entry that is there, in milliseconds. A key that
/// somebody holds down comes 30 times a second.
const TOGETHER: i64 = 5000;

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
    /// How often it came in a row.
    #[serde(skip_serializing_if = "is_one")]
    pub times: u32,
    /// Whether the user let it go to the server by itself when it happened.
    #[serde(skip)]
    goes: bool,
}

fn is_one(times: &u32) -> bool {
    *times == 1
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
    /// Ruck itself failed.
    Error {
        /// `panic`, `plugin` or `update`.
        source: &'static str,
        /// The place in Ruck's code, such as `crates/app/src/view.rs:12:5`, the ID of the
        /// plugin, or what went wrong with an update. Never the message, which can quote what somebody wrote.
        place: String,
    },
    /// A number, such as the time that a frame took.
    Measure { name: &'static str, value: f64 },
    /// A window over the app opened, or the last one closed.
    Dialog { name: Option<&'static str> },
    /// Ruck's main window changed. The size is in points.
    Window { focused: bool, size: [u32; 2] },
    /// The user pressed a button of the mouse.
    Click {
        /// Such as `primary`.
        button: &'static str,
        /// The names of the part and of those around it, without what belongs to the user.
        part: String,
        /// Where, in points of the window.
        point: [i32; 2],
        /// Such as `Shift+`, or empty.
        with: String,
    },
    /// The user pressed keys that write nothing, such as `Ctrl+Shift+K` or `Escape`.
    Key { keys: String, shortcut: bool },
    /// Something that takes a while went on.
    Step {
        /// `notification`, `download`, `huddle` or `player`.
        feature: &'static str,
        /// How far it is, or why it did not happen.
        step: &'static str,
    },
}

impl What {
    fn topic(&self) -> Topic {
        match self {
            Self::Request { .. } => Topic::Requests,
            Self::Problem { .. } => Topic::Refusals,
            Self::Page(_) => Topic::Pages,
            Self::Error { .. } => Topic::Errors,
            Self::Measure { name, .. } => match *name {
                "socket_open" | "offline" => Topic::Connection,
                "channels" | "channels_joined" | "people_not_found" => Topic::Counts,
                "thread_replies" | "thread_replies_missing" => Topic::Counts,
                _ => Topic::Speed,
            },
            Self::Dialog { .. } => Topic::Dialogs,
            Self::Window { .. } => Topic::Window,
            Self::Click { .. } => Topic::Clicks,
            Self::Key { shortcut: true, .. } => Topic::Shortcuts,
            Self::Key { .. } => Topic::Keys,
            Self::Step { feature, .. } => match *feature {
                "notification" => Topic::Notifications,
                "download" => Topic::Downloads,
                "huddle" => Topic::Huddles,
                _ => Topic::Media,
            },
        }
    }

    /// Whether this goes into the entry of `last`, which came just before.
    fn goes_on(&self, last: &Self) -> bool {
        match self {
            Self::Key { .. } | Self::Step { .. } => self == last,
            // A window that somebody resizes has another size in each frame.
            Self::Window { focused, .. } => {
                matches!(last, Self::Window { focused: before, .. } if before == focused)
            }
            _ => false,
        }
    }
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

/// Entries of the last [`privacy::recent`] time, oldest first.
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
    /// The other parts, when the user points at several.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub more: Vec<Element>,
}

/// The app at one moment, without anything that people wrote.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Snapshot {
    /// The version with the number of the build.
    pub build: String,
    pub window_focused: bool,
    pub offline: bool,
    pub light: bool,
    pub zoom: i8,
    /// Slack's simplified layout.
    pub simple: bool,
    /// The parts on the screen that have a name.
    pub parts: Vec<Part>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Part {
    pub role: &'static str,
    /// Filtered as the one of an [`Element`].
    pub name: String,
    pub bounds: [f32; 4],
    pub focused: bool,
    pub disabled: bool,
    /// Its text has no room.
    pub cut: bool,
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
    pub snapshot: Option<Snapshot>,
    /// Whether a picture came before, with `PUT /v1/reports/{id}/screenshot`.
    pub screenshot: bool,
    pub context: Context,
}

impl Report {
    /// Takes what happened until now. Make it when the user points at the fault, or the time to
    /// write pushes the fault out of what it covers.
    pub fn new() -> Self {
        let log = log();
        Self {
            v: VERSION,
            id: uuid(),
            source: SOURCE.clone(),
            description: String::new(),
            page: log.page,
            element: None,
            snapshot: None,
            screenshot: false,
            context: log.recent(now()),
        }
    }

    pub fn describe(&mut self, words: &str) {
        self.description = words.trim().chars().take(LONGEST).collect();
    }

    /// Sends the report on another thread. `key` is the [`key`] of this device, and `picture` is a
    /// PNG. `done` runs on that thread, with
    /// the ID of the report or with what to tell the user. The same report can go again after a
    /// failure: the server keeps it once.
    pub fn send(
        mut self,
        server: String,
        key: String,
        picture: Option<Vec<u8>>,
        done: impl FnOnce(Result<String, String>) + Send + 'static,
    ) {
        self.screenshot = picture.is_some();
        otel::hurry();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            done(match runtime {
                Ok(runtime) => runtime.block_on(self.deliver(&server, &key, picture)),
                Err(error) => Err(error.to_string()),
            });
        });
    }

    async fn deliver(
        self,
        server: &str,
        key: &str,
        picture: Option<Vec<u8>>,
    ) -> Result<String, String> {
        if picture.as_ref().is_some_and(|png| png.len() > LARGEST) {
            return Err("The screenshot is too large".into());
        }
        let failed = |error: reqwest::Error| match error.status() {
            Some(status) => format!("Ruck's server refused the report: {status}"),
            None => "No connection to Ruck's server".to_owned(),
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
            .header("Taut-Key", key)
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

/// A new secret that names this device in its bug reports. The server knows only its hash, and
/// starts an agent only for the devices that it trusts. Empty where the system gives nothing
/// random, and the server then trusts nobody.
pub fn key() -> String {
    let mut bytes = [0; 32];
    match SystemRandom::new().fill(&mut bytes) {
        Ok(()) => bytes.iter().map(|byte| format!("{byte:02x}")).collect(),
        Err(_) => String::new(),
    }
}

pub static SOURCE: LazyLock<Source> = LazyLock::new(|| Source {
    app: "native",
    version: env!("CARGO_PKG_VERSION"),
    platform: format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH),
    session: uuid(),
});

/// The body of `POST /v1/log`.
#[derive(Serialize)]
struct Batch<'a> {
    v: u32,
    source: &'a Source,
    entries: Vec<&'a Entry>,
}

#[derive(Default)]
struct Log {
    entries: VecDeque<Entry>,
    last: u64,
    /// The last entry that the server has.
    sent: u64,
    /// When the last entry was that had no more room.
    lost: Option<i64>,
    page: Page,
    dialog: Option<&'static str>,
    window: Option<(bool, [u32; 2])>,
    /// Where the rest of the log waits for the next run.
    folder: Option<PathBuf>,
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
        let share = what.topic().share();
        if share == Share::Never {
            return;
        }
        // What happens without the user's leave does not go later either.
        let goes = share == Share::Always;
        if let Some(last) = self.entries.back_mut()
            && what.goes_on(&last.what)
            && last.seq > self.sent
            && last.goes == goes
            && at - last.at < TOGETHER
        {
            last.what = what;
            last.times += 1;
            return;
        }
        if self.entries.len() == MOST {
            self.lost = self.entries.pop_front().map(|entry| entry.at);
        }
        self.last += 1;
        self.entries.push_back(Entry {
            seq: self.last,
            at,
            what,
            times: 1,
            goes,
        });
    }

    /// Deletes what the user no longer lets Ruck note.
    fn forget(&mut self) {
        self.entries.retain(|entry| entry.what.topic().is_noted());
        for entry in &mut self.entries {
            entry.goes &= entry.what.topic().share() == Share::Always;
        }
        if !Topic::Pages.is_noted() {
            self.page = Page::default();
        }
    }

    /// What the server does not have yet, as JSON, with the number of its last entry.
    fn rest(&self) -> Option<(u64, String)> {
        let entries: Vec<_> = self
            .entries
            .iter()
            .filter(|e| e.goes && e.seq > self.sent)
            .collect();
        let last = entries.last()?.seq;
        let batch = Batch {
            v: VERSION,
            source: &SOURCE,
            entries,
        };
        Some((last, serde_json::to_string(&batch).ok()?))
    }

    /// Writes the rest for the next run. The last seconds of a run are in no other place.
    fn save(&self) {
        if let (Some(folder), Some((_, rest))) = (&self.folder, self.rest()) {
            // There is nobody to tell when this fails.
            let _ = std::fs::create_dir_all(folder);
            let _ = std::fs::write(folder.join(format!("{}.json", SOURCE.session)), rest);
        }
    }

    fn recent(&self, to: i64) -> Context {
        let from = to - privacy::recent().as_millis() as i64;
        let entries: Vec<_> = self
            .entries
            .iter()
            .filter(|e| e.at >= from)
            .cloned()
            .collect();
        let cut = self.lost.is_some_and(|at| at >= from);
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
    if what.topic().is_noted() {
        tell(&what);
        log().add(now(), what);
    }
}

/// Says the same in the traces, with what it belongs to. The others have a span there already.
fn tell(what: &What) {
    let name = match what {
        What::Request { .. } | What::Click { .. } | What::Key { .. } | What::Step { .. } => return,
        What::Problem { .. } => "problem",
        What::Page(_) => "page",
        What::Error { .. } => "error",
        What::Measure { .. } => "measure",
        What::Dialog { .. } => "dialog",
        What::Window { .. } => "window",
    };
    otel::event(name, |span| match what {
        What::Problem { what, code } => {
            span.set("what", what).fail(code);
        }
        What::Error { source, place } => {
            span.set("source", source).fail(place);
        }
        other => {
            span.known("about", other);
        }
    });
}

pub fn measure(name: &'static str, value: f64) {
    note(What::Measure { name, value });
}

/// Notes that a part of Ruck failed. `place` can come from outside.
pub fn error(source: &'static str, place: &str) {
    let place = report::method(place).to_owned();
    note(What::Error { source, place });
}

/// Notes a step of something that takes a while. See [`What::Step`].
pub fn step(feature: &'static str, step: &'static str) {
    note(What::Step { feature, step });
}

/// Deletes what the user no longer lets Ruck note or send.
pub(crate) fn forget() {
    let mut log = log();
    log.forget();
    // What waits there was written while the user let it go.
    if let Some(folder) = &log.folder {
        let _ = std::fs::remove_dir_all(folder);
    }
}

/// Sends the log now and then, from its own thread. `folder` is for what a run leaves over.
pub fn upload(server: String, folder: Option<PathBuf>) {
    log().folder = folder.clone();
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        if let (Ok(runtime), Ok(http)) = (runtime, http().timeout(PATIENCE).build()) {
            runtime.block_on(send_log(&http, &format!("{server}/v1/log"), folder));
        }
    });
}

async fn send_log(http: &reqwest::Client, to: &str, folder: Option<PathBuf>) {
    let post = async |body: String| -> bool {
        let sent = http.post(to).header("Content-Type", "application/json");
        let answer = sent.body(body).send().await;
        // What the server does not take now, it will not take later.
        answer.is_ok_and(|answer| {
            let status = answer.status();
            status.is_success()
                || status.is_client_error() && status != reqwest::StatusCode::TOO_MANY_REQUESTS
        })
    };
    let mut old: Vec<PathBuf> = folder
        .and_then(|folder| std::fs::read_dir(folder).ok())
        .map(|all| all.flatten().map(|file| file.path()).collect())
        .unwrap_or_default();
    loop {
        if !privacy::shares() {
            tokio::time::sleep(EVERY).await;
            continue;
        }
        while let Some(file) = old.last() {
            if let Ok(body) = std::fs::read_to_string(file)
                && !post(body).await
            {
                break;
            }
            let _ = std::fs::remove_file(file);
            old.pop();
        }
        let rest = log().rest();
        if let Some((last, body)) = rest
            // The traces say all of this and more.
            && (otel::trusted() || post(body).await)
        {
            log().sent = last;
        }
        tokio::time::sleep(EVERY).await;
    }
}

/// Keeps the rest of the log for the next run, when the app closes.
pub fn finish() {
    log().save();
    otel::save();
}

/// Tells where the user is now.
pub fn page(page: Page) {
    let mut log = log();
    if log.page != page && Topic::Pages.is_noted() {
        tell(&What::Page(page));
        log.page = page;
        log.add(now(), What::Page(page));
    }
}

/// Tells which window lies over the app now.
pub fn dialog(name: Option<&'static str>) {
    let before = std::mem::replace(&mut log().dialog, name);
    if before != name {
        note(What::Dialog { name });
    }
}

/// Tells how the main window is now.
pub fn window(focused: bool, size: [u32; 2]) {
    let before = log().window.replace((focused, size));
    if before != Some((focused, size)) {
        note(What::Window { focused, size });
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
            log.save();
        }
        otel::event("panic", |span| {
            span.fail(info);
        });
        otel::save();
        before(info);
    }));
}

/// A path without the folders of the person who built Ruck.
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
        log.add(130_000, measure("last"));
        let context = log.recent(130_000);
        let seqs: Vec<_> = context.entries.iter().map(|entry| entry.seq).collect();
        assert_eq!((seqs, context.cut), (vec![2, 3], false));
        for _ in 0..MOST {
            log.add(130_001, measure("more"));
        }
        let context = log.recent(130_001);
        assert_eq!((context.entries.len(), context.cut), (MOST, true));
    }

    /// Ruck's server reads exactly this.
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
