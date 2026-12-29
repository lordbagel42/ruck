//! Keeps Ruck up to date: asks the server for a newer build at the start and each minute. A build
//! that loads fast enough at the start opens at once. Any other loads in the background and takes
//! the place of this one at the next start.
//!
//! Only a build that `scripts/package` made knows its number and updates itself. A new build waits
//! in a folder beside the app, so that it takes the place of the old one with a rename. Until then,
//! nothing touches the old one.
//!
//! The old build then stays beside the new one until the new one has shown its window and run for a
//! while. A build that fails at the start [`TRIES`] times in a row gives its place back, and Ruck
//! takes only a later one.

use std::ffi::OsString;
use std::fmt;
use std::fs::{self, File};
use std::io::{self, Write};
use std::panic;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Once, OnceLock};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use ring::{digest, signature};
use ruck_slack::otel;
use ruck_slack::trace::{self, What};
use rune::{AppHandle, El, Tx, text};
use serde::Deserialize;

use crate::launch::Launch;
use crate::state::State;
use crate::whats_new::{self, Change};
use crate::{desktop, handover, theme, times};

/// The UTC time of the build, such as 202612221530.
const BUILD: Option<&str> = option_env!("TAUT_BUILD");
const SERVER: &str = match option_env!("TAUT_UPDATE_SERVER") {
    Some(server) => server,
    None => "https://ruck.raygen.dev/update",
};
/// `scripts/update` made it. The other half signs each build.
const KEY: &str = include_str!("../../../update.pub");

/// How long the start waits for the server's answer, and then for a build to load.
const ANSWER: Duration = Duration::from_millis(500);
const LOAD: Duration = Duration::from_secs(6);
/// The start has more urgent work than what went wrong.
const FIRST: Duration = Duration::from_secs(10);
const MINUTE: Duration = Duration::from_secs(60);
const DAY: Duration = Duration::from_secs(24 * 3600);
/// How long the server may say nothing.
const SILENCE: Duration = Duration::from_secs(30);

/// How often a new build may fail before the old one comes back.
const TRIES: u64 = 2;
/// A build that lives so long did start.
const PROOF: Duration = Duration::from_secs(60);

/// The files in the folder of a build: its number, or in [`Place::old`] that of the build on
/// trial, how often that one started, and what it said when it failed.
const NUMBER: &str = "build";
const STARTS: &str = "starts";
const PANIC: &str = "panic";

/// Where the old build waits while this one is on trial.
static TRIAL: OnceLock<PathBuf> = OnceLock::new();
/// The app, once there is one. The first look for a build comes before it.
static APP: OnceLock<Arc<OnceLock<AppHandle<State>>>> = OnceLock::new();

type Outcome<T> = Result<T, Fault>;

/// Why there is no update. Only the word goes to the log, because the rest can name a folder.
#[derive(Debug)]
struct Fault(&'static str, String);

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.0, self.1)
    }
}

impl Fault {
    fn tell(&self) {
        otel::event("update", |span| {
            span.fail(self);
        });
        trace::note(What::Error {
            source: "update",
            place: self.0.to_owned(),
        });
    }
}

/// Gives an error its word.
fn fault<E: fmt::Display>(word: &'static str) -> impl Fn(E) -> Fault + Copy {
    move |error| Fault(word, error.to_string())
}

fn measure(name: &'static str, value: f64) {
    trace::note(What::Measure { name, value });
}

pub fn version() -> String {
    match BUILD {
        Some(build) => format!("ruck {} (build {build})", env!("CARGO_PKG_VERSION")),
        None => format!("ruck {}", env!("CARGO_PKG_VERSION")),
    }
}

fn build() -> Option<u64> {
    BUILD?.parse().ok()
}

/// The time in the number of a build, such as 202612221530, in seconds.
fn built_at(build: u64) -> i64 {
    let part = |unit: u64, size: u64| (build / unit % size) as u32;
    let day = times::day(
        part(100_000_000, 10_000) as i32,
        part(1_000_000, 100),
        part(10_000, 100),
    );
    // The minute that the number names began before the build.
    day * 86_400 + i64::from(part(100, 100)) * 3600 + i64::from(part(1, 100)) * 60 + 59
}

/// What the server says about the newest build.
#[derive(Deserialize)]
struct Offer {
    version: String,
    build: u64,
    url: String,
    size: u64,
    sha256: String,
    signature: String,
}

impl Offer {
    fn check(&self, platform: &str, key: &[u8]) -> Outcome<()> {
        let (version, build) = (&self.version, self.build);
        let said = format!("{platform}\n{version}\n{build}\n{}", self.sha256);
        let signature = BASE64_STANDARD.decode(&self.signature);
        let signature = signature.map_err(fault("signature"))?;
        signature::UnparsedPublicKey::new(&signature::ED25519, key)
            .verify(said.as_bytes(), &signature)
            .map_err(fault("signature"))
    }
}

/// Where this app is.
struct Place {
    /// What an update replaces: the bundle on a Mac, else the program.
    app: PathBuf,
}

impl Place {
    fn of(exe: &Path) -> Option<Self> {
        if cfg!(target_os = "macos") {
            let bundle = exe.ancestors().nth(3)?;
            let app = bundle.extension()? == "app";
            return app.then(|| Self { app: bundle.into() });
        }
        // The package manager brings the updates of a package.
        let packaged = exe.starts_with("/usr") && !exe.starts_with("/usr/local");
        let updates = cfg!(target_os = "linux") && !packaged;
        updates.then(|| Self { app: exe.into() })
    }

    /// The new build is here when it is complete.
    fn ready(&self) -> PathBuf {
        self.app.with_file_name(".taut-update")
    }

    /// A download, which may be cut.
    fn part(&self) -> PathBuf {
        self.app.with_file_name(".taut-update.part")
    }

    /// The build before this one, for as long as this one is on trial.
    fn old(&self) -> PathBuf {
        self.app.with_file_name(".taut-update.old")
    }

    /// The number of a build that did not start. What it said follows until the server knows it.
    fn bad(&self) -> PathBuf {
        self.app.with_file_name(".taut-update.bad")
    }

    /// The program in an unpacked archive.
    fn program(folder: &Path) -> PathBuf {
        // The builds from before the app was called Ruck look for this name on a Mac.
        folder.join(if cfg!(target_os = "macos") {
            "Taut.app/Contents/MacOS/taut"
        } else {
            "bin/ruck"
        })
    }

    /// Whether this build is new here and the old one can still come back.
    fn is_on_trial(&self, now: u64) -> bool {
        let old = self.old();
        number(&old.join(NUMBER)) == Some(now) && Self::program(&old).is_file()
    }

    /// Changes the build in this place where that is due. Returns whether it did.
    fn apply(&self, now: u64) -> io::Result<bool> {
        // A later build may be the repair of one that fails, so it goes first.
        Ok(self.install(now)? || self.put_back(now)?)
    }

    /// Puts a build that waits in the place of this one.
    fn install(&self, now: u64) -> io::Result<bool> {
        let ready = self.ready();
        if !ready.exists() {
            return Ok(false);
        }
        let Some(build) = number(&ready.join(NUMBER)).filter(|build| *build > now) else {
            fs::remove_dir_all(&ready)?;
            return Ok(false);
        };
        // Only one of two starts at the same time gets the folder.
        let (from, old) = (self.part(), self.old());
        fs::remove_dir_all(&from).ok();
        fs::rename(&ready, &from)?;
        let unproven = self.is_on_trial(now);
        self.swap(&from)?;
        if unproven {
            // This build is no way back. The one before it is.
            fs::remove_file(old.join(STARTS)).ok();
            fs::write(old.join(NUMBER), build.to_string()).ok();
            fs::remove_dir_all(&from).ok();
        } else {
            fs::remove_dir_all(&old).ok();
            fs::rename(&from, &old).ok();
        }
        Ok(true)
    }

    /// Counts the starts of a build on trial. After too many, the old build gets its place back.
    fn put_back(&self, now: u64) -> io::Result<bool> {
        if !self.is_on_trial(now) {
            return Ok(false);
        }
        let old = self.old();
        let starts = number(&old.join(STARTS)).unwrap_or(0);
        if starts < TRIES {
            fs::write(old.join(STARTS), (starts + 1).to_string())?;
            return Ok(false);
        }
        let said = fs::read_to_string(old.join(PANIC)).unwrap_or_default();
        self.swap(&old)?;
        fs::write(self.bad(), format!("{now}\n{said}")).ok();
        fs::remove_dir_all(&old).ok();
        Ok(true)
    }

    /// A build keeps the place of the one before it, which can have a name that the app had earlier.
    /// Returns where the program is after the change.
    #[cfg(target_os = "macos")]
    fn rename(&self) -> Option<PathBuf> {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        let name = self.app.file_name()?;
        if name != "Taut.app" && name != "Taut Native.app" {
            return None;
        }
        let new = self.app.with_file_name("Ruck.app");
        renameat_with(CWD, &self.app, CWD, &new, RenameFlags::NOREPLACE).ok()?;
        Some(new.join("Contents/MacOS/taut"))
    }

    #[cfg(not(target_os = "macos"))]
    fn rename(&self) -> Option<PathBuf> {
        None
    }

    /// Has macOS read the app again. It keeps the icon of an app that changes in its place, so the
    /// Dock would show the one of the first build.
    fn show_icon(&self) {
        const REGISTER: &str = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister";
        if !cfg!(target_os = "macos") {
            return;
        }
        let app = self.app.clone();
        std::thread::spawn(move || {
            let now = std::time::SystemTime::now();
            File::open(&app)
                .and_then(|folder| folder.set_modified(now))
                .ok();
            Command::new(REGISTER).arg("-f").arg(app).output().ok();
        });
    }

    /// Exchanges the app with the one in a folder.
    #[cfg(target_os = "macos")]
    fn swap(&self, from: &Path) -> io::Result<()> {
        use rustix::fs::{CWD, RenameFlags, renameat_with};
        let new = from.join("Taut.app");
        renameat_with(CWD, new, CWD, &self.app, RenameFlags::EXCHANGE)?;
        Ok(())
    }

    #[cfg(not(target_os = "macos"))]
    fn swap(&self, from: &Path) -> io::Result<()> {
        // The menu entry and the icons beside it stay. The user may have changed them.
        let (new, kept) = (Self::program(from), from.join("kept"));
        // The place is never empty, so the old program first gets a second name.
        fs::hard_link(&self.app, &kept).or_else(|_| fs::copy(&self.app, &kept).map(drop))?;
        fs::rename(&new, &self.app)?;
        // Without the old program there is no trial, but the new one is in its place.
        fs::rename(&kept, &new).ok();
        Ok(())
    }
}

/// The number at the start of a small file.
fn number(file: &Path) -> Option<u64> {
    let text = fs::read_to_string(file).ok()?;
    text.lines().next()?.trim().parse().ok()
}

/// Keeps what this build says when it fails, for the old one to tell.
fn watch(old: PathBuf) {
    let file = old.join(PANIC);
    let before = panic::take_hook();
    panic::set_hook(Box::new(move |info| {
        fs::write(&file, info.to_string()).ok();
        before(info);
    }));
    TRIAL.set(old).ok();
}

/// The user ends Ruck, so this start did not fail.
pub fn quit() {
    if let Some(old) = TRIAL.get() {
        fs::remove_file(old.join(STARTS)).ok();
    }
}

/// Runs beside a build on trial. When it has shown its window and still runs a while later, the old
/// one is no longer needed.
async fn prove(old: &Path) {
    tokio::time::sleep(PROOF).await;
    quit();
    // Ruck can start behind its icon and get a window much later.
    let shown = || {
        let mut marks = rune::marks::marks().into_iter();
        marks.any(|(name, _)| name == "frame.first.presented")
    };
    while !shown() {
        tokio::time::sleep(PROOF).await;
    }
    tokio::time::sleep(PROOF).await;
    fs::remove_dir_all(old).ok();
}

/// What macOS noted when a build stopped: why, and where its thread was.
#[cfg(target_os = "macos")]
fn crash_note(build: u64) -> Option<serde_json::Value> {
    use serde_json::{Value, json};
    let folder = Path::new(&std::env::var_os("HOME")?).join("Library/Logs/DiagnosticReports");
    let notes = fs::read_dir(folder).ok()?.flatten().filter_map(|file| {
        let name = file.file_name().into_string().ok()?;
        (name.starts_with("taut-") && name.ends_with(".ips")).then(|| file.path())
    });
    // The first line says which build it was. The rest is one JSON value.
    let note = notes.filter_map(|file| {
        let text = fs::read_to_string(file).ok()?;
        let (head, body) = text.split_once('\n')?;
        let head: Value = serde_json::from_str(head).ok()?;
        let ours = head["build_version"] == build.to_string();
        ours.then(|| serde_json::from_str::<Value>(body).ok())?
    });
    let note = note.max_by_key(|note| note["captureTime"].to_string())?;
    let mut threads = note["threads"].as_array()?.iter();
    let thread = threads.find(|thread| thread["triggered"] == true)?;
    let frames = thread["frames"].as_array()?.iter().take(40);
    let frames: Vec<&Value> = frames
        .map(|frame| frame.get("symbol").unwrap_or(&frame["imageOffset"]))
        .collect();
    Some(json!({"exception": note["exception"], "end": note["termination"], "frames": frames}))
}

#[cfg(not(target_os = "macos"))]
fn crash_note(_: u64) -> Option<serde_json::Value> {
    None
}

/// Runs at the start, when no other Ruck runs. If a new build waits or loads fast enough, this
/// process becomes it. Under a Ruck that runs, the program must not change: Linux then no longer knows how to start it again.
pub fn apply(launch: &Launch) {
    let Some(now) = build().filter(|_| launch.is_own()) else {
        return;
    };
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(place) = Place::of(&exe) else {
        return;
    };
    // This comes first, because the restart after it must not count as a try of a new build.
    let renamed = place.rename();
    let changed = match &renamed {
        Some(_) => Ok(true),
        None => place.apply(now),
    };
    if place.is_on_trial(now) {
        watch(place.old());
        place.show_icon();
    }
    let changed = changed.and_then(|changed| {
        if changed {
            return Ok(true);
        }
        // Behind a handover, a window waits already.
        let handed = std::env::var_os(handover::READY).is_some();
        Ok(!rune::is_headless() && !handed && loads_at_start() && place.install(now)?)
    });
    match changed {
        Ok(true) => {}
        Ok(false) => return,
        Err(error) => {
            Fault("install", String::new()).tell();
            return eprintln!("ruck: cannot install the update: {error}");
        }
    }
    // Rune starts Ruck again with the same words. They must not hide the window or open a link
    // for a second time.
    let again = std::env::var_os("RUNE_RELAUNCH_AFTER").is_some();
    let args = std::env::args_os().skip(1);
    let args = args.filter(|arg| !(again && is_for_one_start(arg)));
    rune::release_instance();
    let exe = renamed.unwrap_or(exe);
    // It returns only when it fails. The old build then runs one more time.
    #[cfg(unix)]
    let error = std::os::unix::process::CommandExt::exec(Command::new(&exe).args(args));
    #[cfg(not(unix))]
    let error = Command::new(&exe).args(args).status();
    Fault("restart", String::new()).tell();
    eprintln!("ruck: cannot start the update: {error:?}");
}

/// Starts to look for builds, and waits a moment for one. What takes longer goes on in the
/// background.
fn loads_at_start() -> bool {
    let (tell, told) = mpsc::channel();
    begin(tell);
    told.recv_timeout(ANSWER) == Ok(true) && told.recv_timeout(LOAD) == Ok(true)
}

pub fn is_for_one_start(arg: &OsString) -> bool {
    let arg = arg.to_string_lossy();
    arg == "--hidden" || arg.starts_with("slack:") || arg.starts_with("https:")
}

/// Puts a build that waits in the place of this one, so that a handover starts it at once.
/// Returns where the program is after the change.
pub fn prepare_handover() -> Option<PathBuf> {
    let now = build()?;
    let exe = std::env::current_exe().ok()?;
    let place = Place::of(&exe)?;
    let exe = place.rename().unwrap_or(exe);
    place.install(now).ok();
    Some(exe)
}

// ---- looking for a build ----

struct Updater {
    place: Place,
    server: String,
    platform: String,
    key: Vec<u8>,
    http: reqwest::Client,
}

impl Updater {
    async fn find(&self, now: u64) -> Outcome<Option<Offer>> {
        let url = format!("{}/{}", self.server, self.platform);
        let answer = self.http.get(url).timeout(SILENCE).send().await;
        let answer = answer.and_then(reqwest::Response::error_for_status);
        let answer = answer.map_err(fault("answer"))?;
        if answer.status() == reqwest::StatusCode::NO_CONTENT {
            return Ok(None);
        }
        let answer = answer.bytes().await.map_err(fault("answer"))?;
        let offer: Offer = serde_json::from_slice(&answer).map_err(fault("answer"))?;
        Ok((offer.build > now).then_some(offer))
    }

    /// Loads a build and leaves it ready for the next start.
    async fn load(&self, offer: &Offer) -> Outcome<()> {
        offer.check(&self.platform, &self.key)?;
        let part = self.place.part();
        fs::remove_dir_all(&part).ok();
        let done = self.fill(offer, &part).await;
        if done.is_err() {
            fs::remove_dir_all(&part).ok();
        }
        done
    }

    async fn fill(&self, offer: &Offer, part: &Path) -> Outcome<()> {
        let disk = fault::<io::Error>("disk");
        fs::create_dir(part).map_err(disk)?;
        let archive = part.join("archive");
        let mut file = File::create_new(&archive).map_err(disk)?;
        self.download(offer, &mut file).await?;
        drop(file);
        let packed = File::open(&archive).map_err(disk)?;
        let packed = flate2::read::GzDecoder::new(io::BufReader::new(packed));
        tar::Archive::new(packed).unpack(part).map_err(disk)?;
        fs::remove_file(&archive).map_err(disk)?;
        // It may need a library or a system that this computer does not have.
        let said = first_line(&Place::program(part)).map_err(fault("start"))?;
        if !said.ends_with(&format!("(build {})", offer.build)) {
            return Err(Fault("start", format!("it says {said:?}")));
        }
        fs::write(part.join(NUMBER), offer.build.to_string()).map_err(disk)?;
        // After a loss of power, the folder must not have its last name without its files.
        File::open(Place::program(part))
            .and_then(|file| file.sync_all())
            .map_err(disk)?;
        let ready = self.place.ready();
        fs::remove_dir_all(&ready).ok();
        fs::rename(part, ready).map_err(disk)
    }

    async fn download(&self, offer: &Offer, file: &mut File) -> Outcome<()> {
        let net = fault::<reqwest::Error>("network");
        let start = Instant::now();
        let answer = self.http.get(&offer.url).send().await.map_err(net)?;
        let mut answer = answer.error_for_status().map_err(net)?;
        let mut sum = digest::Context::new(&digest::SHA256);
        let mut size = 0;
        while let Some(chunk) = answer.chunk().await.map_err(net)? {
            size += chunk.len() as u64;
            if size > offer.size {
                return Err(Fault("too_long", format!("more than {}", offer.size)));
            }
            sum.update(&chunk);
            file.write_all(&chunk).map_err(fault("disk"))?;
        }
        if size != offer.size {
            return Err(Fault("cut", format!("{size} of {}", offer.size)));
        }
        let sum: String = sum
            .finish()
            .as_ref()
            .iter()
            .fold(String::new(), |all, byte| all + &format!("{byte:02x}"));
        if sum != offer.sha256.to_lowercase() {
            return Err(Fault("damaged", format!("its hash is {sum}")));
        }
        measure("update_size", size as f64);
        measure("update_ms", start.elapsed().as_secs_f64() * 1e3);
        Ok(())
    }

    /// Tells the log about a build that did not start. Returns its number, and whether that is news.
    fn tell_bad(&self, own: u64) -> Option<(u64, bool)> {
        let file = self.place.bad();
        let bad = number(&file)?;
        if bad <= own {
            fs::remove_file(&file).ok();
            return None;
        }
        let text = fs::read_to_string(&file).unwrap_or_default();
        let news = text.split_once('\n');
        if let Some((_, said)) = news {
            Fault("rolled_back", format!("build {bad} did not start: {said}")).tell();
            if let Some(note) = crash_note(bad) {
                otel::event("crash", |span| {
                    span.set("build", bad).set("note", note);
                });
            }
            fs::write(&file, bad.to_string()).ok();
        }
        Some((bad, news.is_some()))
    }

    /// Looks at the start and then each minute, for as long as Ruck runs. Tells the start whether
    /// there is a build, and then whether it is ready.
    async fn run(&self, own: u64, start: Sender<bool>) {
        fs::remove_dir_all(self.place.part()).ok();
        if !self.place.is_on_trial(own) {
            fs::remove_dir_all(self.place.old()).ok();
        }
        // What's new comes with the start, beside the first look for a build.
        tokio::spawn(changes_of(self.http.clone(), self.server.clone(), own));
        // A build that did not start is no update.
        let mut now = number(&self.place.bad()).unwrap_or(own).max(own);
        let mut pause = MINUTE;
        let (mut answered, mut greeted, mut ready) = (true, false, false);
        loop {
            let found = self.find(now).await;
            start.send(matches!(found, Ok(Some(_)))).ok();
            let answers = found.is_ok();
            match found {
                Ok(None) => pause = MINUTE,
                // Without a network, each look fails. The first one says it all.
                Err(error) if answered => {
                    error.tell();
                    eprintln!("ruck: no answer about updates: {error}");
                }
                Err(_) => {}
                Ok(Some(offer)) => {
                    let loaded = self.load(&offer).await;
                    start.send(loaded.is_ok()).ok();
                    match loaded {
                        Ok(()) => {
                            now = offer.build;
                            pause = MINUTE;
                            ready = true;
                        }
                        Err(error) => {
                            error.tell();
                            eprintln!("ruck: update {} does not load: {error}", offer.build);
                            // A build that never fits must not cost its size each minute.
                            pause = (pause * 2).min(DAY);
                        }
                    }
                }
            }
            answered = answers;
            if !greeted {
                greeted = true;
                tokio::time::sleep(FIRST).await;
                self.greet(own).await;
            }
            if ready && let Some(app) = app() {
                ready = false;
                app.update(|s, tx| {
                    s.update_ready = true;
                    s.touched = tx.clock();
                });
            }
            tokio::time::sleep(pause).await;
        }
    }

    /// Tells the user once that a build did not start.
    async fn greet(&self, own: u64) {
        if let Some((_, true)) = self.tell_bad(own)
            && let Some(app) = app()
        {
            let words = "The new version did not start, so the one before it is back.";
            app.update(move |s, tx| s.toast(words.to_owned(), tx));
        }
    }
}

/// Loads the changes of the last builds and gives them to the window as soon as they arrive.
/// Nothing else needs them, so a failure is quiet.
async fn changes_of(http: reqwest::Client, server: String, own: u64) {
    let url = format!("{server}/whats-new");
    let Ok(answer) = http.get(url).timeout(SILENCE).send().await else {
        return;
    };
    let Ok(bytes) = answer.bytes().await else {
        return;
    };
    let Ok(changes) = serde_json::from_slice::<Vec<Change>>(&bytes) else {
        return;
    };
    // The update thread can start before the window does.
    let mut waited = Duration::ZERO;
    let app = loop {
        if let Some(app) = app() {
            break Some(app);
        }
        if waited >= SILENCE {
            break None;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        waited += Duration::from_millis(50);
    };
    if let Some(app) = app {
        app.update(move |s, _| whats_new::take(s, changes, built_at(own)));
    }
}

fn app() -> Option<&'static AppHandle<State>> {
    APP.get()?.get()
}

/// What a program says about its version.
fn first_line(program: &Path) -> io::Result<String> {
    let mut child = Command::new(program)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let end = Instant::now() + Duration::from_secs(20);
    while child.try_wait()?.is_none() {
        if Instant::now() > end {
            child.kill()?;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let said = child.wait_with_output()?.stdout;
    let said = String::from_utf8_lossy(&said);
    Ok(said.lines().next().unwrap_or_default().to_owned())
}

pub fn start(app: Arc<OnceLock<AppHandle<State>>>) {
    APP.set(app).ok();
    begin(mpsc::channel().0);
}

/// Looks for builds on a thread of its own. Only the first call does something.
fn begin(tell: Sender<bool>) {
    static BEGUN: Once = Once::new();
    BEGUN.call_once(|| look(tell));
}

fn look(tell: Sender<bool>) {
    let place = std::env::current_exe().ok().and_then(|exe| Place::of(&exe));
    let (Some(now), Some(place)) = (build(), place) else {
        return;
    };
    let run = move || {
        let platform = format!("{}-{}", std::env::consts::OS, std::env::consts::ARCH);
        let http = reqwest::Client::builder()
            .user_agent(format!(
                "Ruck/{} ({now}; {platform})",
                env!("CARGO_PKG_VERSION")
            ))
            .connect_timeout(SILENCE)
            .read_timeout(SILENCE)
            .build();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        let (Ok(http), Ok(runtime), Ok(key)) = (http, runtime, BASE64_STANDARD.decode(KEY.trim()))
        else {
            return;
        };
        let server = std::env::var("TAUT_UPDATE_SERVER").unwrap_or_else(|_| SERVER.to_owned());
        let updater = Updater {
            place,
            server,
            platform,
            key,
            http,
        };
        runtime.block_on(async {
            if let Some(old) = TRIAL.get() {
                tokio::spawn(prove(old));
            }
            updater.run(now, tell).await;
        });
    };
    let thread = std::thread::Builder::new().name("update".to_owned());
    thread.spawn(run).ok();
}

// ---- the button ----

pub fn button(s: &State) -> Option<El> {
    let chrome = s.prefs.chrome();
    s.update_ready.then(|| {
        text("Update ready, restart")
            .key("update")
            .role("button")
            .focusable(true)
            .press_on_return()
            .cursor(rune::Cursor::Pointer)
            .font(theme::LABEL_BOLD)
            .color(chrome.on_window)
            .h(28.0)
            .px(8.0)
            .radius(6.0)
            .align_y(rune::Align::Center)
            .hover_fill(chrome.plate(0.1))
            .press_fill(chrome.plate(0.2))
            .on_press(|s: &mut State, tx: &mut Tx| desktop::restart(s, tx))
    })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    use std::io::Read;
    use std::net::TcpListener;
    use std::os::unix::fs::PermissionsExt;

    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    const OLD: u64 = 202612010000;
    const NEW: u64 = 202612020000;

    fn program(build: u64) -> String {
        format!("#!/bin/sh\necho 'ruck 0.1.0 (build {build})'\n")
    }

    fn archive(build: u64) -> Vec<u8> {
        let packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut packed = tar::Builder::new(packed);
        let program = program(build);
        let mut header = tar::Header::new_gnu();
        header.set_size(program.len() as u64);
        header.set_mode(0o755);
        let path = Place::program(Path::new(""));
        packed
            .append_data(&mut header, path, program.as_bytes())
            .unwrap();
        packed.into_inner().unwrap().finish().unwrap()
    }

    /// An installed old build, and a server that has an archive.
    struct Bench {
        folder: PathBuf,
        updater: Updater,
        offer: Offer,
        program: PathBuf,
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            fs::set_permissions(&self.folder, fs::Permissions::from_mode(0o755)).ok();
            fs::remove_dir_all(&self.folder).ok();
        }
    }

    /// The server says that the archive has `length` bytes.
    fn bench(name: &str, served: Vec<u8>, length: usize) -> Bench {
        let folder =
            std::env::temp_dir().join(format!("taut-update-{}-{name}", std::process::id()));
        fs::remove_dir_all(&folder).ok();
        let (app, program_path) = if cfg!(target_os = "macos") {
            let app = folder.join("Taut.app");
            (app, Place::program(&folder))
        } else {
            (folder.join("taut"), folder.join("taut"))
        };
        fs::create_dir_all(program_path.parent().unwrap()).unwrap();
        fs::write(&program_path, program(OLD)).unwrap();
        fs::set_permissions(&program_path, fs::Permissions::from_mode(0o755)).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let body = served.clone();
        std::thread::spawn(move || {
            while let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.read(&mut [0; 4096]);
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {length}\r\n\r\n");
                stream.write_all(head.as_bytes()).ok();
                stream.write_all(&body).ok();
            }
        });

        let pair = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let pair = Ed25519KeyPair::from_pkcs8(pair.as_ref()).unwrap();
        let good = archive(NEW);
        let sha256 = digest::digest(&digest::SHA256, &good);
        let sha256: Vec<String> = sha256
            .as_ref()
            .iter()
            .map(|it| format!("{it:02x}"))
            .collect();
        let sha256 = sha256.concat();
        let said = format!("here\n0.1.0\n{NEW}\n{sha256}");
        Bench {
            updater: Updater {
                place: Place { app },
                server: String::new(),
                platform: "here".to_owned(),
                key: pair.public_key().as_ref().to_vec(),
                http: reqwest::Client::new(),
            },
            offer: Offer {
                version: "0.1.0".to_owned(),
                build: NEW,
                url: format!("http://{address}/"),
                size: good.len() as u64,
                sha256,
                signature: BASE64_STANDARD.encode(pair.sign(said.as_bytes())),
            },
            folder,
            program: program_path,
        }
    }

    impl Bench {
        fn load(&self) -> Outcome<()> {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            runtime.unwrap().block_on(self.updater.load(&self.offer))
        }

        /// The update fails with this reason, and the old build is still whole at the next start.
        fn stays_old(&self, word: &str) {
            let error = self.load().unwrap_err();
            assert_eq!(error.0, word, "{error}");
            assert!(!self.updater.place.apply(OLD).unwrap());
            assert_eq!(fs::read_to_string(&self.program).unwrap(), program(OLD));
            let left = fs::read_dir(&self.folder).unwrap().count();
            assert_eq!(left, 1, "nothing else stays in the folder");
        }
    }

    fn whole(name: &str) -> Bench {
        let good = archive(NEW);
        let length = good.len();
        bench(name, good, length)
    }

    #[test]
    fn a_new_build_takes_the_place_at_the_next_start() {
        let bench = whole("good");
        bench.load().unwrap();
        assert_eq!(fs::read_to_string(&bench.program).unwrap(), program(OLD));
        assert!(bench.updater.place.apply(OLD).unwrap());
        assert_eq!(fs::read_to_string(&bench.program).unwrap(), program(NEW));
        assert!(!bench.updater.place.apply(NEW).unwrap());
    }

    #[test]
    fn a_build_that_does_not_start_gives_its_place_back() {
        let bench = whole("failing");
        let place = &bench.updater.place;
        bench.load().unwrap();
        assert!(place.apply(OLD).unwrap());
        for _ in 0..TRIES {
            assert!(!place.apply(NEW).unwrap(), "it gets another try");
            assert!(place.is_on_trial(NEW));
        }
        fs::write(place.old().join(PANIC), "it fell over").unwrap();
        assert!(place.apply(NEW).unwrap());
        assert_eq!(fs::read_to_string(&bench.program).unwrap(), program(OLD));
        assert!(!place.apply(OLD).unwrap());

        // The same build does not come again, also not after the log heard of it.
        let said = fs::read_to_string(place.bad()).unwrap();
        assert_eq!(said, format!("{NEW}\nit fell over"));
        assert_eq!(bench.updater.tell_bad(OLD), Some((NEW, true)));
        assert_eq!(bench.updater.tell_bad(OLD), Some((NEW, false)));
        assert_eq!(fs::read_to_string(place.bad()).unwrap(), NEW.to_string());
        assert_eq!(bench.updater.tell_bad(NEW + 1), None);
        assert_eq!(fs::read_dir(&bench.folder).unwrap().count(), 1);
    }

    #[test]
    fn a_later_build_replaces_one_on_trial_and_the_proven_one_stays() {
        let bench = whole("repair");
        let place = &bench.updater.place;
        bench.load().unwrap();
        assert!(place.apply(OLD).unwrap());
        for _ in 0..TRIES {
            assert!(!place.apply(NEW).unwrap());
        }
        let ready = Place::program(&place.ready());
        fs::create_dir_all(ready.parent().unwrap()).unwrap();
        fs::write(&ready, program(NEW + 1)).unwrap();
        fs::write(place.ready().join(NUMBER), (NEW + 1).to_string()).unwrap();
        assert!(place.apply(NEW).unwrap());
        assert_eq!(
            fs::read_to_string(&bench.program).unwrap(),
            program(NEW + 1)
        );

        for _ in 0..TRIES {
            assert!(!place.apply(NEW + 1).unwrap(), "it has all of its tries");
        }
        assert!(place.apply(NEW + 1).unwrap());
        assert_eq!(fs::read_to_string(&bench.program).unwrap(), program(OLD));
    }

    #[test]
    fn a_build_that_the_user_already_has_is_dropped() {
        let bench = whole("known");
        bench.load().unwrap();
        assert!(!bench.updater.place.apply(NEW).unwrap());
        assert!(!bench.updater.place.ready().exists());
        assert_eq!(fs::read_to_string(&bench.program).unwrap(), program(OLD));
    }

    #[test]
    fn a_bad_download_leaves_the_old_build() {
        let good = archive(NEW);
        let length = good.len();
        let mut damaged = good.clone();
        damaged[length / 2] ^= 1;
        let half = good[..length / 2].to_vec();
        let long = [good, vec![0]].concat();
        bench("cut", half.clone(), length).stays_old("network");
        bench("short", half, length / 2).stays_old("cut");
        bench("long", long, length + 1).stays_old("too_long");
        bench("damaged", damaged, length).stays_old("damaged");
    }

    #[test]
    fn only_the_owner_of_the_key_can_offer_a_build() {
        let mut later = whole("later");
        later.offer.build += 1;
        later.stays_old("signature");
        let mut other = whole("other");
        other.offer.sha256 = "0".repeat(64);
        other.stays_old("signature");
        let mut elsewhere = whole("elsewhere");
        elsewhere.updater.platform = "there".to_owned();
        elsewhere.stays_old("signature");
    }

    #[test]
    fn a_folder_that_cannot_change_keeps_the_old_build() {
        let bench = whole("fixed");
        fs::set_permissions(&bench.folder, fs::Permissions::from_mode(0o555)).unwrap();
        bench.stays_old("disk");
    }

    #[test]
    fn whats_new_is_asked_for_at_the_start() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let folder = std::env::temp_dir().join(format!("taut-update-{}-news", std::process::id()));
        fs::remove_dir_all(&folder).ok();
        let (app, program_path) = if cfg!(target_os = "macos") {
            let app = folder.join("Taut.app");
            (app, Place::program(&folder))
        } else {
            (folder.join("taut"), folder.join("taut"))
        };
        fs::create_dir_all(program_path.parent().unwrap()).unwrap();
        fs::write(&program_path, program(OLD)).unwrap();
        fs::set_permissions(&program_path, fs::Permissions::from_mode(0o755)).unwrap();

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let asked = Arc::new(AtomicBool::new(false));
        let seen = Arc::clone(&asked);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buf = [0u8; 1024];
                let read = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..read]);
                let body = if request.starts_with("GET /whats-new ") {
                    seen.store(true, Ordering::SeqCst);
                    "[]"
                } else {
                    ""
                };
                let status = if body.is_empty() {
                    "404 Not Found"
                } else {
                    "200 OK"
                };
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                );
                stream.write_all(head.as_bytes()).ok();
                stream.write_all(body.as_bytes()).ok();
            }
        });
        let updater = Updater {
            place: Place { app },
            server: format!("http://{address}"),
            platform: "here".to_owned(),
            key: Vec::new(),
            http: reqwest::Client::new(),
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (tell, _told) = mpsc::channel();
        runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(2), updater.run(OLD, tell))
                .await
                .ok();
        });
        fs::remove_dir_all(&folder).ok();
        assert!(
            asked.load(Ordering::SeqCst),
            "what's new is asked for at the start, not after the first ten seconds"
        );
    }
}
