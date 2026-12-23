//! Traces of all that Ruck does, with OpenTelemetry's model: spans with a parent, a time, an end and
//! attributes. One action of the user, or one message of the socket, is one trace, and it goes on
//! through the threads until the result shows.
//!
//! These hold what people wrote and who they are. So they go out only from a device that Ruck's
//! server trusts, and the server says so when Ruck starts. For all others [`trace`](crate::trace)
//! stays the only log, and a span here costs one look at a number. No credential may go out from
//! anywhere: all text passes [`clean`] on its way to the server or the disk.
//!
//! The user can turn them off, or leave out everything but names of methods, codes and numbers.
//! What a [`Topic`] may never note has no span either. See [`crate::privacy`].

use std::borrow::Cow;
use std::cell::Cell;
use std::fmt::Write as _;
use std::future::Future;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock, PoisonError};
use std::task::Poll;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use regex::{Captures, Regex};
use serde::Serialize;

use crate::client::http;
use crate::privacy::Topic;
use crate::report;
use crate::trace::SOURCE;

/// How often the traces go out, so that somebody can follow them live.
const EVERY: Duration = Duration::from_secs(10);
/// How often a device asks whether the server trusts it now.
const ASK_AGAIN: Duration = Duration::from_secs(3600);
const PATIENCE: Duration = Duration::from_secs(60);
/// The largest answer that a span keeps whole, in bytes.
const LARGEST: usize = 256 << 10;
/// The most text that waits in memory, in bytes. What comes after is lost, and counted.
const MOST: usize = 32 << 20;
/// The most batches that wait for a server that does not answer.
const MOST_BATCHES: usize = 200;

const OFF: u8 = 0;
/// The server did not answer yet whether it trusts this device. The start of Ruck is worth keeping.
const ASKING: u8 = 1;
const ON: u8 = 2;
static STATE: AtomicU8 = AtomicU8::new(OFF);
/// Whether the user lets the traces go.
static ALLOWED: AtomicBool = AtomicBool::new(true);
/// Whether they may hold texts, and not only numbers.
static CONTENTS: AtomicBool = AtomicBool::new(true);
static STARTED: AtomicBool = AtomicBool::new(false);
/// Counts how often [`clear`] ran. A span from before holds what may not go any more.
static CLEARED: AtomicU64 = AtomicU64::new(0);

/// Lines of JSON that wait for the next batch.
static WAITING: Mutex<String> = Mutex::new(String::new());
/// What goes out next, the oldest first. A batch stays until the server has it.
static QUEUE: Mutex<Vec<Batch>> = Mutex::new(Vec::new());
static LOST: AtomicU64 = AtomicU64::new(0);
static BATCHES: AtomicU64 = AtomicU64::new(0);
static FOLDER: OnceLock<PathBuf> = OnceLock::new();
static BUILD: OnceLock<String> = OnceLock::new();
static HURRY: LazyLock<tokio::sync::Notify> = LazyLock::new(tokio::sync::Notify::new);

/// Whether anybody wants to know. Look at this before work that is only for a span.
pub fn on() -> bool {
    STATE.load(Ordering::Relaxed) != OFF && ALLOWED.load(Ordering::Relaxed)
}

/// Whether the server takes the traces of this device.
pub fn trusted() -> bool {
    STATE.load(Ordering::Relaxed) == ON && ALLOWED.load(Ordering::Relaxed)
}

/// Whether the traces of this device hold what people wrote.
pub fn has_contents() -> bool {
    trusted() && CONTENTS.load(Ordering::Relaxed)
}

/// The topic of the spans with a name. Those without one hold what the socket brings and what
/// Ruck does with it.
fn topic(name: &str) -> Option<Topic> {
    Some(match name {
        "error" | "panic" | "crash" | "plugin" | "update" | "handover" => Topic::Errors,
        "problem" => Topic::Refusals,
        "connection" | "socket opened" => Topic::Connection,
        "slow view" => Topic::Speed,
        "page" => Topic::Pages,
        "press" => Topic::Clicks,
        "shortcut" => Topic::Shortcuts,
        "key" => Topic::Keys,
        "notification" => Topic::Notifications,
        "download" => Topic::Downloads,
        "huddle" | "huddle step" | "huddle sent" | "huddle received" => Topic::Huddles,
        "play" | "player" => Topic::Media,
        "file" | "upload" | "fetch" | "picture" => Topic::Requests,
        // A method of Slack.
        name if name.contains(['.', '/']) => Topic::Requests,
        _ => return None,
    })
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---- where something belongs ----

/// The span that new ones belong to. It can go to another thread with the work.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Context {
    trace: u128,
    span: u64,
}

thread_local! {
    static CURRENT: Cell<Context> = const { Cell::new(Context { trace: 0, span: 0 }) };
}

pub fn current() -> Context {
    CURRENT.get()
}

impl Context {
    pub fn is_none(self) -> bool {
        self.span == 0
    }

    /// Runs something as a part of this span.
    pub fn run<T>(self, work: impl FnOnce() -> T) -> T {
        let _back = Back(CURRENT.replace(self));
        work()
    }
}

struct Back(Context);

impl Drop for Back {
    fn drop(&mut self) {
        CURRENT.set(self.0);
    }
}

/// A future that is a part of a span, on whichever thread it runs.
pub struct Within<F> {
    context: Context,
    work: Pin<Box<F>>,
}

impl<F: Future> Future for Within<F> {
    type Output = F::Output;

    fn poll(mut self: Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> Poll<F::Output> {
        let context = self.context;
        context.run(|| self.work.as_mut().poll(cx))
    }
}

pub fn within<F: Future>(context: Context, work: F) -> Within<F> {
    let work = Box::pin(work);
    Within { context, work }
}

/// Starts a task that belongs to the span that starts it.
pub(crate) fn spawn<F>(work: F) -> tokio::task::JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    tokio::spawn(within(current(), work))
}

// ---- spans ----

/// Something that takes time. It ends when it is dropped.
#[must_use]
pub struct Span(Option<Box<Open>>);

struct Open {
    context: Context,
    parent: u64,
    /// [`CLEARED`] at the start.
    cleared: u64,
    name: Cow<'static, str>,
    /// Unix microseconds.
    at: u64,
    start: Instant,
    /// `,"key":value` for each attribute.
    attributes: String,
    error: Option<String>,
}

/// Starts a span in the current one, or a new trace where there is none.
pub fn span(name: impl Into<Cow<'static, str>>) -> Span {
    child(current(), name)
}

/// Starts a new trace.
pub fn root(name: impl Into<Cow<'static, str>>) -> Span {
    child(Context::default(), name)
}

pub fn child(parent: Context, name: impl Into<Cow<'static, str>>) -> Span {
    if !on() {
        return Span(None);
    }
    let mut name = name.into();
    if topic(&name).is_some_and(|topic| !topic.is_noted()) {
        return Span(None);
    }
    // A plugin chooses the names of its own calls.
    if !CONTENTS.load(Ordering::Relaxed)
        && let Cow::Owned(method) = &name
    {
        name = report::method(method).to_owned().into();
    }
    let trace = match parent.trace {
        0 => u128::from(random()) << 64 | u128::from(random()),
        trace => trace,
    };
    let span = random();
    Span(Some(Box::new(Open {
        context: Context { trace, span },
        parent: parent.span,
        cleared: CLEARED.load(Ordering::Relaxed),
        name,
        at: now(),
        start: Instant::now(),
        attributes: String::new(),
        error: None,
    })))
}

/// Says that something happened, in the current span.
pub fn event(name: impl Into<Cow<'static, str>>, about: impl FnOnce(&mut Span)) {
    if on() {
        let mut span = span(name);
        about(&mut span);
        span.end("event");
    }
}

impl Serialize for Context {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        to.serialize_str(&format!("{:032x}/{:016x}", self.trace, self.span))
    }
}

impl Span {
    pub fn none() -> Self {
        Self(None)
    }

    pub fn rename(&mut self, name: &'static str) {
        if let Some(open) = &mut self.0 {
            open.name = name.into();
        }
    }

    pub fn context(&self) -> Context {
        self.0.as_ref().map_or_else(current, |open| open.context)
    }

    /// Runs something as a part of this span.
    pub fn run<T>(&self, work: impl FnOnce() -> T) -> T {
        match &self.0 {
            Some(open) => open.context.run(work),
            None => work(),
        }
    }

    pub fn set(&mut self, key: &str, value: impl Serialize) -> &mut Self {
        if let Some(open) = &mut self.0
            && let Ok(value) = serde_json::to_string(&value)
        {
            open.add(key, &value);
        }
        self
    }

    /// The same for something that has no contents, such as a part of [`crate::trace`].
    pub fn known(&mut self, key: &str, value: impl Serialize) -> &mut Self {
        if let Some(open) = &mut self.0
            && let Ok(value) = serde_json::to_string(&value)
        {
            open.write(key, &value);
        }
        self
    }

    /// Keeps something as its `Debug` text, up to a length. The rest is not even written.
    pub fn debug(&mut self, key: &str, value: &dyn std::fmt::Debug) -> &mut Self {
        if self.0.is_some() {
            let mut short = Short(String::new());
            // It stops with an error once the text is long enough.
            let _ = write!(short, "{value:?}");
            self.set(key, short.0);
        }
        self
    }

    /// Keeps JSON as it came. One that is too large, or no JSON, becomes a text with its start.
    pub(crate) fn json(&mut self, key: &str, bytes: &[u8], valid: bool) -> &mut Self {
        let Some(open) = &mut self.0 else { return self };
        match std::str::from_utf8(bytes) {
            // JSON has line breaks only between its parts, and a line here is one span.
            Ok(text) if valid && bytes.len() <= LARGEST => {
                open.add(key, &text.replace(['\n', '\r'], " "));
                self
            }
            _ => {
                let start = String::from_utf8_lossy(&bytes[..bytes.len().min(LARGEST)]);
                self.set(&format!("{key}_start"), start)
            }
        }
    }

    pub fn fail(&mut self, error: impl std::fmt::Display) -> &mut Self {
        if let Some(open) = &mut self.0 {
            let error = error.to_string();
            open.error = Some(match CONTENTS.load(Ordering::Relaxed) {
                true => error,
                false => report::code(&error).to_owned(),
            });
        }
        self
    }

    fn end(&mut self, kind: &str) {
        if let Some(open) = self.0.take()
            && open.cleared == CLEARED.load(Ordering::Relaxed)
        {
            keep(&open.line(kind));
        }
    }
}

impl Drop for Span {
    fn drop(&mut self) {
        self.end("span");
    }
}

impl Open {
    fn add(&mut self, key: &str, value: &str) {
        // Numbers, `true`, `false` and `null` say nothing that somebody wrote.
        let plain = !value.starts_with(['"', '{', '[']);
        if plain || CONTENTS.load(Ordering::Relaxed) {
            self.write(key, value);
        }
    }

    fn write(&mut self, key: &str, value: &str) {
        let key = serde_json::to_string(key).unwrap_or_default();
        // Writing to a string cannot fail.
        let _ = write!(self.attributes, ",{key}:{value}");
    }

    fn line(&self, kind: &str) -> String {
        let quoted = |text: &str| serde_json::to_string(text).unwrap_or_default();
        let Context { trace, span } = self.context;
        let mut line = format!(
            r#"{{"kind":"{kind}","trace":"{trace:032x}","span":"{span:016x}","name":{},"at":{},"us":{}"#,
            quoted(&self.name),
            self.at,
            self.start.elapsed().as_micros(),
        );
        if self.parent != 0 {
            let _ = write!(line, r#","parent":"{:016x}""#, self.parent);
        }
        if let Some(error) = &self.error {
            let _ = write!(line, r#","error":{}"#, quoted(error));
        }
        let attributes = self.attributes.trim_start_matches(',');
        let _ = writeln!(line, r#","attributes":{{{attributes}}}}}"#);
        line
    }
}

fn keep(line: &str) {
    let mut waiting = lock(&WAITING);
    if waiting.len() + line.len() <= MOST {
        waiting.push_str(line);
    } else {
        LOST.fetch_add(1, Ordering::Relaxed);
    }
}

struct Short(String);

impl std::fmt::Write for Short {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        const LONGEST: usize = 2000;
        let room = LONGEST.saturating_sub(self.0.len());
        if text.len() <= room {
            self.0.push_str(text);
            return Ok(());
        }
        let end = (0..=room).rev().find(|at| text.is_char_boundary(*at));
        self.0.push_str(&text[..end.unwrap_or(0)]);
        self.0.push('…');
        Err(std::fmt::Error)
    }
}

fn now() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |now| now.as_micros() as u64)
}

/// A number for an ID, never zero. It needs to be different, not secret.
fn random() -> u64 {
    use std::hash::{BuildHasher, Hasher, RandomState};
    RandomState::new().build_hasher().finish().max(1)
}

// ---- no credentials ----

static SECRETS: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Names a credential of the user, which then never goes out.
pub(crate) fn secret(text: &str) {
    // Such a one is no credential, and hiding it would hide ordinary words and times.
    if text.len() < 8 || text.bytes().all(|byte| byte.is_ascii_digit()) {
        return;
    }
    let plain = unescape(text);
    let mut escaped = String::new();
    for byte in plain.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) {
            escaped.push(byte.into());
        } else {
            let _ = write!(escaped, "%{byte:02X}");
        }
    }
    let mut secrets = lock(&SECRETS);
    for form in [text.to_owned(), plain, escaped] {
        if !secrets.contains(&form) {
            secrets.push(form);
        }
    }
}

fn unescape(text: &str) -> String {
    let mut out = Vec::new();
    let mut rest = text.as_bytes();
    while let [byte, after @ ..] = rest {
        let hex = after.get(..2).filter(|_| *byte == b'%');
        let hex = hex.and_then(|hex| std::str::from_utf8(hex).ok());
        match hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
            Some(value) => {
                out.push(value);
                rest = &after[2..];
            }
            None => {
                out.push(*byte);
                rest = after;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_owned())
}

/// Hides every credential in lines of JSON: those of the user, and all that looks like one.
fn clean(mut text: String) -> String {
    const HIDDEN: &str = "[hidden]";
    static LOOKS: LazyLock<Vec<(Regex, bool)>> = LazyLock::new(|| {
        let name = r"[\w.\-]*(?:token|secret|password|passwd|cookie|credential|proof|crumb|authorization|-auth|api[_-]?key|private_?key|signature)";
        [
            // Slack's tokens, those of its files, and signed ones of others.
            (
                r"xox[a-z][\-.][\w%/+=.~\-]+|xapp-[\w\-]+|z-app-[\w\-]+".to_owned(),
                false,
            ),
            (r"eyJ[\w\-]{8,}\.[\w\-]+(?:\.[\w\-]*)?".to_owned(), false),
            // A field with such a name, also in JSON or `Debug` that is a text in JSON.
            (
                format!(r#"(?i)("{name}"\s*:\s*")(?:[^"\\]|\\.)+"#),
                true,
            ),
            (
                format!(r#"(?i)(\\+"{name}\\+"\s*[:,]\s*\\+")[^"\\]+"#),
                true,
            ),
            // A part of an address.
            (
                format!(
                    r#"(?i)([?&;](?:{name}|[\w\-]*(?:sig|auth|magic|ticket)|key|code)=)[^&"\\\s<>|]+"#
                ),
                true,
            ),
            (r#"(?i)(/[\w\-]*magic[\w\-]*/)[^"\\\s<>|]+"#.to_owned(), true),
            (r"(?i)(\b(?:bearer|basic) )[\w.~+/=\-]{8,}".to_owned(), true),
        ]
        .into_iter()
        .filter_map(|(look, named)| Some((Regex::new(&look).ok()?, named)))
        .collect()
    });
    for secret in lock(&SECRETS).iter() {
        if text.contains(secret) {
            text = text.replace(secret, HIDDEN);
        }
    }
    for (look, named) in LOOKS.iter() {
        let hide = |found: &Captures| match (named, found.get(1)) {
            (true, Some(name)) => format!("{}{HIDDEN}", name.as_str()),
            _ => HIDDEN.to_owned(),
        };
        if let Cow::Owned(new) = look.replace_all(&text, hide) {
            text = new;
        }
    }
    text
}

// ---- on the way to the server ----

/// A compressed part of the traces, with its name at the server. It can go twice with this name.
#[derive(Clone)]
struct Batch {
    name: String,
    bytes: Vec<u8>,
}

/// Takes what waits. It can take a while, so not on the UI thread.
fn take() -> Option<Batch> {
    let text = std::mem::take(&mut *lock(&WAITING));
    if text.is_empty() {
        return None;
    }
    let source = serde_json::json!({
        "kind": "source",
        "session": SOURCE.session,
        "version": SOURCE.version,
        "platform": SOURCE.platform,
        "build": BUILD.get(),
        "lost": LOST.swap(0, Ordering::Relaxed),
    });
    let text = clean(text);
    let mut out = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let written = writeln!(out, "{source}").and_then(|()| out.write_all(text.as_bytes()));
    let bytes = written.and_then(|()| out.finish()).ok()?;
    let number = BATCHES.fetch_add(1, Ordering::Relaxed);
    let name = format!("{}/{number}?at={}", SOURCE.session, now() / 1000);
    Some(Batch { name, bytes })
}

/// Starts to keep traces, and asks the server from time to time whether it wants them. `key` names
/// this device, as in a bug report. `folder` is for what a run leaves over. After [`allow`] turned
/// them off and on again, this goes on.
pub fn start(server: String, key: String, folder: Option<PathBuf>, build: String) {
    if key.is_empty() {
        return;
    }
    secret(&key);
    BUILD.set(build).ok();
    if let Some(folder) = &folder {
        FOLDER.set(folder.clone()).ok();
    }
    STATE.store(ASKING, Ordering::Relaxed);
    if STARTED.swap(true, Ordering::Relaxed) {
        return hurry();
    }
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        if let (Ok(runtime), Ok(http)) = (runtime, http().timeout(PATIENCE).build()) {
            runtime.block_on(upload(&http, &server, &key));
        }
    });
}

/// Puts the user's choice into effect. `less` says that a topic may note less than before.
pub(crate) fn allow(traces: bool, contents: bool, less: bool) {
    let before = ALLOWED.swap(traces, Ordering::Relaxed);
    let had = CONTENTS.swap(contents, Ordering::Relaxed);
    if !traces {
        STATE.store(OFF, Ordering::Relaxed);
    }
    if less || before && !traces || had && !contents {
        clear();
    }
}

/// Deletes all that waits.
fn clear() {
    CLEARED.fetch_add(1, Ordering::Relaxed);
    lock(&WAITING).clear();
    lock(&QUEUE).clear();
    if let Some(folder) = FOLDER.get() {
        // What waits there was for the server, too.
        let _ = std::fs::remove_dir_all(folder);
    }
}

/// Sends what there is without a wait, such as before a bug report.
pub(crate) fn hurry() {
    HURRY.notify_one();
}

async fn upload(http: &reqwest::Client, server: &str, key: &str) {
    let left = left(FOLDER.get().map(PathBuf::as_path));
    lock(&QUEUE).extend(left);
    let mut asked = None;
    loop {
        if !ALLOWED.load(Ordering::Relaxed) {
            // `start` wakes it. Until then the server hears nothing from this device.
            HURRY.notified().await;
            asked = None;
            continue;
        }
        if asked.is_none_or(|at: Instant| at.elapsed() > ASK_AGAIN) {
            match ask(http, server, key).await {
                Some(true) => STATE.store(ON, Ordering::Relaxed),
                Some(false) => {
                    STATE.store(OFF, Ordering::Relaxed);
                    clear();
                }
                None => {}
            }
            asked = Some(Instant::now());
        }
        match STATE.load(Ordering::Relaxed) {
            OFF => {
                let _ = tokio::time::timeout(ASK_AGAIN, HURRY.notified()).await;
                continue;
            }
            // Without an answer it asks again soon.
            ASKING => asked = None,
            _ => {
                queue();
                while let Some(batch) = first() {
                    let to = format!("{server}/v1/traces/{}", batch.name);
                    let put = http.put(to).header("Taut-Key", key);
                    let answer = put.body(batch.bytes).send().await;
                    let Ok(answer) = answer else { break };
                    let status = answer.status();
                    if status == reqwest::StatusCode::FORBIDDEN {
                        asked = None;
                        break;
                    }
                    if status.is_server_error() || status == reqwest::StatusCode::TOO_MANY_REQUESTS
                    {
                        break;
                    }
                    lock(&QUEUE).retain(|other| other.name != batch.name);
                }
            }
        }
        let _ = tokio::time::timeout(EVERY, HURRY.notified()).await;
    }
}

/// Puts what waits behind the other batches.
fn queue() {
    let mut queue = lock(&QUEUE);
    queue.extend(take());
    let extra = queue.len().saturating_sub(MOST_BATCHES);
    queue.drain(..extra);
}

fn first() -> Option<Batch> {
    lock(&QUEUE).first().cloned()
}

async fn ask(http: &reqwest::Client, server: &str, key: &str) -> Option<bool> {
    let sent = http.get(format!("{server}/v1/device"));
    let answer = sent.header("Taut-Key", key).send().await.ok()?;
    let answer = answer.error_for_status().ok()?.bytes().await.ok()?;
    let answer: serde_json::Value = serde_json::from_slice(&answer).ok()?;
    answer["traces"].as_bool()
}

/// The batches of an earlier run.
fn left(folder: Option<&Path>) -> Vec<Batch> {
    let files = folder.and_then(|folder| std::fs::read_dir(folder).ok());
    let read = |file: std::fs::DirEntry| {
        let bytes = std::fs::read(file.path()).ok()?;
        let name = file.file_name().into_string().ok()?;
        let _ = std::fs::remove_file(file.path());
        // `save` wrote the name without the characters that a file may not have.
        Some(Batch {
            name: name.replacen('_', "/", 1).replacen('_', "?at=", 1),
            bytes,
        })
    };
    files
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(read)
        .collect()
}

/// Writes the rest for the next run, when the app closes or fails.
pub(crate) fn save() {
    if !trusted() {
        return;
    }
    // The uploader may have one of them for a moment. After a panic, this thread itself may.
    let end = Instant::now() + Duration::from_millis(500);
    while WAITING.try_lock().is_err() || QUEUE.try_lock().is_err() {
        if Instant::now() > end {
            return;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    queue();
    if let Some(folder) = FOLDER.get() {
        // There is nobody to tell when this fails.
        let _ = std::fs::create_dir_all(folder);
        for batch in lock(&QUEUE).drain(..) {
            let name = batch.name.replace('/', "_").replace("?at=", "_");
            let _ = std::fs::write(folder.join(name), batch.bytes);
        }
    }
}
