//! Files on their way from Slack to the computer: a card for each one, and the list of all.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use rune::{Cursor, El, FileDialogOptions, Tx, col, el, row, text};
use serde::{Deserialize, Serialize};
use taut_slack::client::Client;
use taut_slack::model::File;
use taut_slack::{Id, engine::Waker, otel, trace};
use tokio::io::{AsyncSeekExt, AsyncWriteExt};
use tokio::sync::watch;

use crate::icons::Icon;
use crate::messages::files::{size, tile};
use crate::messages::media;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::ui::{self, Look};
use crate::{keys, theme};

/// How many seconds a card stays after the end.
const CARD_LASTS: f64 = 10.0;
/// How many downloads the list remembers.
const MOST: usize = 100;
/// How often a card moves its bar.
const STEP: Duration = Duration::from_millis(100);
/// A server that says nothing for so long is gone.
const SILENCE: Duration = Duration::from_secs(60);
/// How often a broken download goes on by itself.
const TRIES: u32 = 4;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    id: u64,
    team: Id,
    /// Empty for a file that Ruck made itself.
    url: String,
    name: String,
    path: Option<PathBuf>,
    stage: Stage,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Stage {
    Runs,
    Paused,
    Done,
    Stopped,
    Failed(String),
}

#[derive(Default)]
pub struct Ui {
    /// The newest is the last one.
    live: BTreeMap<u64, Live>,
    cards: Vec<Card>,
    /// Files that another program shows as soon as they are here. The list does not have them.
    opening: Vec<Item>,
}

/// A download that is not at its end.
struct Live {
    news: Arc<News>,
    /// Whether it waits. The download stops when this is gone.
    waits: watch::Sender<bool>,
    seen: u64,
}

/// What the network thread tells.
#[derive(Default)]
struct News {
    got: AtomicU64,
    /// 0 while nobody knows it.
    size: AtomicU64,
    path: OnceLock<PathBuf>,
    end: Mutex<Option<Result<(), String>>>,
}

struct Card {
    id: u64,
    /// The window that asked for the file.
    window: Option<String>,
    /// When it goes. The pointer over it keeps it.
    until: Option<f64>,
}

enum Place {
    Folder(PathBuf),
    /// The user chose this file, and said that it may replace the old one.
    At(PathBuf),
}

enum Source {
    Url(Client, String),
    Text(String),
}

// ---- to the disk ----

/// Where downloads go, if the user chose no other folder.
pub fn usual_folder() -> &'static Path {
    static FOLDER: OnceLock<PathBuf> = OnceLock::new();
    FOLDER.get_or_init(|| {
        if let Some(folder) = std::env::var_os("XDG_DOWNLOAD_DIR") {
            return folder.into();
        }
        let home = std::env::home_dir().unwrap_or_default();
        let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
        let config = config.unwrap_or_else(|| home.join(".config"));
        let named = std::fs::read_to_string(config.join("user-dirs.dirs"))
            .ok()
            .and_then(|text| named_folder(&text, &home));
        named.unwrap_or_else(|| home.join("Downloads"))
    })
}

/// The folder in the file that Linux desktops keep for this.
fn named_folder(text: &str, home: &Path) -> Option<PathBuf> {
    let value = text
        .lines()
        .find_map(|line| line.trim().strip_prefix("XDG_DOWNLOAD_DIR="))?
        .trim_matches('"');
    Some(match value.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(value),
    })
    .filter(|folder| folder.is_absolute())
}

pub fn folder(s: &State) -> PathBuf {
    let chosen = s.prefs.download_folder.clone();
    chosen.unwrap_or_else(|| usual_folder().to_owned())
}

/// The name comes from another person, so it must not leave the folder.
fn clean(name: &str) -> String {
    let name = name.replace(['/', '\\', '\0'], "_");
    match name.trim_matches('.') {
        "" => "file".to_owned(),
        name => name.to_owned(),
    }
}

fn disk(error: std::io::Error) -> String {
    format!("Cannot write the file: {error}")
}

/// Makes a file beside the ones that are already there.
async fn new_file(folder: &Path, name: &str) -> Result<(PathBuf, tokio::fs::File), String> {
    tokio::fs::create_dir_all(folder).await.map_err(disk)?;
    let (stem, dot, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) => (stem, ".", extension),
        None => (name, "", ""),
    };
    let mut count = 0;
    loop {
        let name = match count {
            0 => name.to_owned(),
            _ => format!("{stem} ({count}){dot}{extension}"),
        };
        let path = folder.join(name);
        match tokio::fs::File::create_new(&path).await {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => count += 1,
            Err(error) => return Err(disk(error)),
        }
    }
}

/// Runs one download. It ends early, and leaves no file, when nobody holds the other end of
/// `waits` any more.
async fn work(
    source: Source,
    place: Place,
    name: String,
    news: Arc<News>,
    mut waits: watch::Receiver<bool>,
    wake: Waker,
) {
    let made = match place {
        Place::Folder(folder) => new_file(&folder, &name).await,
        Place::At(path) => match tokio::fs::File::create(&path).await {
            Ok(file) => Ok((path, file)),
            Err(error) => Err(disk(error)),
        },
    };
    let end = match made {
        Ok((path, mut file)) => {
            news.path.get_or_init(|| path.clone());
            let end = match source {
                Source::Url(client, url) => {
                    fetch(&client, &url, &mut file, &news, &mut waits, &wake).await
                }
                Source::Text(text) => file.write_all(text.as_bytes()).await.map_err(disk),
            };
            let end = match end {
                Ok(()) => file.flush().await.map_err(disk),
                end => end,
            };
            if end.is_err() {
                tokio::fs::remove_file(&path).await.ok();
            }
            end
        }
        Err(error) => Err(error),
    };
    *news.end.lock().unwrap_or_else(PoisonError::into_inner) = Some(end);
    wake();
}

async fn fetch(
    client: &Client,
    url: &str,
    file: &mut tokio::fs::File,
    news: &News,
    waits: &mut watch::Receiver<bool>,
    wake: &Waker,
) -> Result<(), String> {
    let gone = |_| "Canceled".to_owned();
    let (mut got, mut failures) = (0, 0);
    let mut told = Instant::now();
    'connect: loop {
        // A pause closes the connection, because Slack would not wait. The rest follows later.
        waits.wait_for(|waits| !waits).await.map_err(gone)?;
        if failures > 0 {
            tokio::time::sleep(Duration::from_secs(1 << failures)).await;
        }
        let mut response = tokio::select! {
            order = waits.wait_for(|waits| *waits) => {
                order.map_err(gone)?;
                continue;
            }
            response = client.open_file(url, got) => match response {
                Ok(response) => response,
                Err(error) if got == 0 || failures == TRIES => return Err(error.to_string()),
                Err(_) => {
                    failures += 1;
                    continue;
                }
            },
        };
        if got > 0 && response.status().as_u16() != 206 {
            // This server only knows whole files.
            got = 0;
            file.set_len(0).await.map_err(disk)?;
            file.rewind().await.map_err(disk)?;
        }
        if let Some(rest) = response.content_length() {
            news.size.store(got + rest, Ordering::Relaxed);
        }
        loop {
            let chunk = tokio::select! {
                order = waits.wait_for(|waits| *waits) => {
                    order.map_err(gone)?;
                    continue 'connect;
                }
                chunk = tokio::time::timeout(SILENCE, response.chunk()) => chunk,
            };
            match chunk {
                Ok(Ok(Some(chunk))) => {
                    file.write_all(&chunk).await.map_err(disk)?;
                    got += chunk.len() as u64;
                    failures = 0;
                    news.got.store(got, Ordering::Relaxed);
                    if told.elapsed() > STEP {
                        told = Instant::now();
                        wake();
                    }
                }
                Ok(Ok(None)) => return Ok(()),
                _ if failures == TRIES => return Err("The connection broke".into()),
                _ => {
                    failures += 1;
                    continue 'connect;
                }
            }
        }
    }
}

// ---- what the user does ----

/// Downloads a file for the user, or to open it at once.
pub fn save(s: &mut State, url: &str, name: &str, open: bool, tx: &mut Tx) {
    let item = new_item(s, url, name);
    if open {
        let place = Place::Folder(std::env::temp_dir().join("taut"));
        s.downloads.opening.push(item.clone());
        return start(s, &item, None, place, tx);
    }
    choose(s, item, None, tx);
}

/// Downloads several files. The question for the place comes once.
pub fn save_all(s: &mut State, files: &[(String, String)], tx: &mut Tx) {
    let files: Vec<Item> = files
        .iter()
        .map(|(url, name)| new_item(s, url, name))
        .collect();
    let run = move |s: &mut State, folder: &Path, tx: &mut Tx| {
        for item in &files {
            s.prefs.downloads.push(item.clone());
            start(s, item, None, Place::Folder(folder.to_owned()), tx);
        }
    };
    let folder = folder(s);
    if !s.prefs.download_asks {
        return run(s, &folder, tx);
    }
    let options = FileDialogOptions {
        title: "Save files".into(),
        directory: Some(folder),
        ..FileDialogOptions::default()
    };
    tx.open_folder(options, move |s: &mut State, answer, tx| match answer {
        Ok(Some(folder)) => run(s, &folder, tx),
        Ok(None) => {}
        Err(error) => s.toast(format!("Could not save the files. {error}"), tx),
    });
}

/// Writes a file that the app made to the user's downloads.
pub fn write(s: &mut State, name: &str, content: String, tx: &mut Tx) {
    let item = new_item(s, "", name);
    choose(s, item, Some(content), tx);
}

fn new_item(s: &State, url: &str, name: &str) -> Item {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    // Unique also among those of an earlier start.
    let now = u64::try_from(crate::times::now()).unwrap_or(0);
    NEXT.fetch_max(now << 12, Ordering::Relaxed);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    Item {
        id,
        team: s.link.account.clone(),
        url: url.to_owned(),
        name: clean(name),
        path: None,
        stage: Stage::Runs,
    }
}

/// Asks for the place if the user wants that.
fn choose(s: &mut State, item: Item, content: Option<String>, tx: &mut Tx) {
    let folder = folder(s);
    if !s.prefs.download_asks {
        s.prefs.downloads.push(item.clone());
        return start(s, &item, content, Place::Folder(folder), tx);
    }
    let options = FileDialogOptions {
        title: "Save file".into(),
        directory: Some(folder),
        file_name: Some(item.name.clone()),
        ..FileDialogOptions::default()
    };
    tx.save_file(options, move |s: &mut State, answer, tx| match answer {
        Ok(Some(path)) => {
            s.prefs.downloads.push(item.clone());
            start(s, &item, content, Place::At(path), tx);
        }
        Ok(None) => {}
        Err(error) => s.toast(format!("Could not save the file. {error}"), tx),
    });
}

fn start(s: &mut State, item: &Item, content: Option<String>, place: Place, _: &mut Tx) {
    let id = item.id;
    let window = s.window_key();
    let cards = &mut s.downloads.cards;
    cards.retain(|card| card.id != id);
    cards.push(Card {
        id,
        window,
        until: None,
    });
    let more = s.prefs.downloads.len().saturating_sub(MOST);
    let live = &s.downloads.live;
    let mut gone = 0;
    s.prefs.downloads.retain(|item| {
        let goes = gone < more && !live.contains_key(&item.id);
        gone += usize::from(goes);
        !goes
    });
    let net = s.at(&item.team, |s| media::network(s)).flatten();
    let (Some((client, threads)), Some(wake)) = (net, s.waker.clone()) else {
        let why = "You are not signed in to this workspace".to_owned();
        return ended(s, id, Err(why), None);
    };
    let source = match content {
        Some(text) => Source::Text(text),
        None => Source::Url(client, item.url.clone()),
    };
    let news = Arc::new(News::default());
    let (waits, orders) = watch::channel(false);
    let name = item.name.clone();
    threads.spawn(work(source, place, name, news.clone(), orders, wake));
    let live = Live {
        news,
        waits,
        seen: 0,
    };
    s.downloads.live.insert(id, live);
}

fn find(s: &mut State, id: u64) -> Option<&mut Item> {
    let opening = s.downloads.opening.iter_mut();
    let mut all = opening.chain(&mut s.prefs.downloads);
    all.find(|item| item.id == id)
}

fn ended(s: &mut State, id: u64, end: Result<(), String>, path: Option<PathBuf>) {
    if let Some(item) = find(s, id) {
        otel::event("download", |span| {
            span.set("name", &item.name).set("url", &item.url);
            if let Err(error) = &end {
                span.fail(error);
            }
        });
        let step = if end.is_ok() { "done" } else { "failed" };
        trace::step("download", step);
        item.path = path;
        item.stage = match end {
            Ok(()) => Stage::Done,
            Err(error) => Stage::Failed(error),
        };
    }
}

/// Takes the news of the network threads. Returns whether anything changed.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let mut changed = false;
    let mut ends = Vec::new();
    s.downloads.live.retain(|id, live| {
        let got = live.news.got.load(Ordering::Relaxed);
        changed |= std::mem::replace(&mut live.seen, got) != got;
        let mut end = live.news.end.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(end) = end.take() else {
            return true;
        };
        ends.push((*id, end, live.news.path.get().cloned()));
        false
    });
    changed |= !ends.is_empty();
    for (id, end, path) in ends {
        let opening = |item: &Item| item.id == id;
        if let (Ok(()), Some(path)) = (&end, &path)
            && s.downloads.opening.iter().any(opening)
        {
            s.downloads.opening.retain(|item| item.id != id);
            s.downloads.cards.retain(|card| card.id != id);
            if tx.open_path(path).is_err() {
                s.toast(format!("Saved to {}", path.display()), tx);
            }
            continue;
        }
        ended(s, id, end, path);
    }
    let State {
        downloads, prefs, ..
    } = s;
    let Ui {
        cards,
        opening,
        live,
    } = downloads;
    let before = cards.len();
    cards.retain_mut(|card| {
        if !live.contains_key(&card.id) {
            let until = *card.until.get_or_insert(now + CARD_LASTS);
            if until > now && until.is_finite() {
                tx.wake_at(until);
            }
            return until > now;
        }
        true
    });
    opening
        .retain(|item| live.contains_key(&item.id) || cards.iter().any(|card| card.id == item.id));
    cards.retain(|card| {
        let mut all = opening.iter().chain(&prefs.downloads);
        all.any(|item| item.id == card.id)
    });
    changed || cards.len() != before
}

/// The app closes. What is only half here goes, and the list says so at the next start.
pub fn quit(s: &mut State) {
    for (_, live) in std::mem::take(&mut s.downloads.live) {
        if let Some(path) = live.news.path.get() {
            let _ = std::fs::remove_file(path);
        }
    }
}

pub fn is_busy(s: &State) -> bool {
    !s.downloads.live.is_empty()
}

/// Nothing runs at the start, whatever the last run wrote.
pub fn restore(items: &mut [Item]) {
    for item in items {
        if matches!(item.stage, Stage::Runs | Stage::Paused) {
            item.stage = Stage::Stopped;
        }
    }
}

fn pause(s: &mut State, id: u64, on: bool) {
    if let Some(live) = s.downloads.live.get(&id) {
        live.waits.send_replace(on);
        if let Some(item) = find(s, id) {
            item.stage = if on { Stage::Paused } else { Stage::Runs };
        }
    }
}

fn cancel(s: &mut State, id: u64) {
    // The thread sees that nobody waits for the file, and removes it.
    s.downloads.live.remove(&id);
    if let Some(item) = find(s, id) {
        item.stage = Stage::Stopped;
    }
}

fn retry(s: &mut State, id: u64, tx: &mut Tx) {
    let Some(item) = find(s, id) else {
        return;
    };
    item.stage = Stage::Runs;
    let item = item.clone();
    let opens = s.downloads.opening.iter().any(|item| item.id == id);
    let folder = match opens {
        true => std::env::temp_dir().join("taut"),
        false => folder(s),
    };
    start(s, &item, None, Place::Folder(folder), tx);
}

/// Opens a file, or its folder. The user can have moved it.
fn show(s: &mut State, id: u64, folder: bool, tx: &mut Tx) {
    let Some(path) = find(s, id).and_then(|item| item.path.clone()) else {
        return;
    };
    let done = match (path.exists(), folder) {
        (false, _) => return s.toast("This file is no longer there".to_owned(), tx),
        (true, true) => tx.reveal_path(&path),
        (true, false) => tx.open_path(&path),
    };
    if done.is_err() {
        s.toast(format!("The file is {}", path.display()), tx);
    }
}

pub fn open(s: &mut State, _: &mut Tx) {
    // The list shows them too.
    let listed = &s.prefs.downloads;
    let cards = &mut s.downloads.cards;
    cards.retain(|card| listed.iter().all(|item| item.id != card.id));
    if !matches!(s.overlay, Some(Overlay::Downloads)) {
        overlay::push(s, Overlay::Downloads);
    }
}

/// Lets the user choose the folder.
pub fn change_folder(s: &mut State, tx: &mut Tx) {
    let options = FileDialogOptions {
        title: "Download location".into(),
        directory: Some(folder(s)),
        ..FileDialogOptions::default()
    };
    tx.open_folder(options, |s: &mut State, answer, tx| match answer {
        Ok(Some(folder)) => s.prefs.download_folder = Some(folder),
        Ok(None) => {}
        Err(error) => s.toast(format!("Could not change the folder. {error}"), tx),
    });
}

// ---- how it looks ----

fn is_over(item: &Item) -> bool {
    !matches!(item.stage, Stage::Runs | Stage::Paused)
}

fn reveal_words() -> &'static str {
    if keys::MAC {
        "Show in Finder"
    } else {
        "Open containing folder"
    }
}

/// The picture, the name and how far it is.
fn head(s: &State, item: &Item) -> El {
    let extension = item.name.rsplit_once('.').map_or("", |(_, end)| end);
    let filetype = extension.to_lowercase();
    let mimetype = match filetype.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "heic" => "image/",
        "mp4" | "mov" | "webm" | "mkv" | "avi" => "video/",
        "mp3" | "m4a" | "wav" | "ogg" | "flac" | "aac" => "audio/",
        _ => "",
    };
    let file = File {
        name: item.name.clone(),
        mimetype: mimetype.to_owned(),
        // Only a file with an address counts as a picture.
        url_private: item.url.clone(),
        filetype,
        ..File::default()
    };
    let news = s.downloads.live.get(&item.id).map(|live| &live.news);
    let read =
        |of: fn(&News) -> &AtomicU64| news.map_or(0, |news| of(news).load(Ordering::Relaxed));
    let (got, all) = (read(|news| &news.got), read(|news| &news.size));
    let so_far = match all {
        0 => size(got),
        all => format!("{} of {}", size(got), size(all)),
    };
    let (note, color) = match &item.stage {
        Stage::Runs if got == 0 => ("Starting…".to_owned(), theme::muted()),
        Stage::Runs => (so_far, theme::muted()),
        Stage::Paused => (format!("Paused, {so_far}"), theme::muted()),
        Stage::Done => ("Downloaded".to_owned(), theme::muted()),
        Stage::Stopped => ("Canceled".to_owned(), theme::muted()),
        Stage::Failed(error) => (error.clone(), theme::danger()),
    };
    row()
        .grow(1.0)
        .shrink()
        .gap(12.0)
        .center_y()
        .child(tile(&file))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(
                    text(item.name.clone())
                        .font(theme::BODY_BOLD)
                        .color(theme::text())
                        .shrink()
                        .truncate(),
                )
                .child(
                    text(note)
                        .font(theme::LABEL)
                        .color(color)
                        .shrink()
                        .truncate(),
                ),
        )
}

fn bar(s: &State, item: &Item) -> Option<El> {
    if is_over(item) {
        return None;
    }
    let news = &s.downloads.live.get(&item.id)?.news;
    let all = news.size.load(Ordering::Relaxed);
    let part = match all {
        0 => 0.0,
        all => news.got.load(Ordering::Relaxed) as f64 / all as f64,
    };
    let part = part.clamp(0.0, 1.0) as f32;
    Some(
        el().w_full()
            .h(6.0)
            .radius(3.0)
            .role("progressbar")
            .label(format!("{} %", (part * 100.0) as u32))
            .fill(theme::hex(0xdd_dd_dd))
            .child(
                el().w_frac(part)
                    .h_full()
                    .radius(3.0)
                    .fill(theme::hex(0x1d_9b_d1)),
            ),
    )
}

/// What can happen to it now, under the bar.
fn controls(item: &Item) -> Vec<El> {
    let id = item.id;
    let small =
        |key: &str, label: &str| ui::small_button(format!("{key}-{id}"), label, Look::Plain);
    let cancel_it = || small("cancel", "Cancel").on_press(move |s: &mut State| cancel(s, id));
    match item.stage {
        Stage::Runs => vec![
            small("pause", "Pause").on_press(move |s: &mut State| pause(s, id, true)),
            cancel_it(),
        ],
        Stage::Paused => vec![
            small("resume", "Resume").on_press(move |s: &mut State| pause(s, id, false)),
            cancel_it(),
        ],
        Stage::Stopped | Stage::Failed(_) if !item.url.is_empty() => vec![
            small("retry", "Retry").on_press(move |s: &mut State, tx: &mut Tx| retry(s, id, tx)),
        ],
        _ => Vec::new(),
    }
}

/// Makes the head of a finished file open it.
fn opens(item: &Item, head: El) -> El {
    let id = item.id;
    let head = head.key(format!("download-{id}"));
    if item.stage != Stage::Done {
        return head;
    }
    head.role("button")
        .label(format!("Open {}", item.name))
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State, tx: &mut Tx| show(s, id, false, tx))
}

/// The cards in the corner of this window.
pub fn cards(s: &State) -> Vec<El> {
    let here = s.window_key();
    let mine = |card: &&Card| match &card.window {
        // A window that is closed since leaves its cards to the main one.
        Some(key) => here.as_ref() == Some(key) || (here.is_none() && !s.has_window(key)),
        None => here.is_none(),
    };
    let cards: Vec<&Card> = s.downloads.cards.iter().filter(mine).collect();
    let last = cards.len().saturating_sub(1);
    let one = cards.len() == 1;
    let cards = cards.into_iter().enumerate().filter_map(|(at, card)| {
        let id = card.id;
        let mut all = s.downloads.opening.iter().chain(&s.prefs.downloads);
        let item = all.find(|item| item.id == id)?;
        let more = (at == last && item.stage == Stage::Done).then(|| {
            if one {
                ui::small_button("reveal", reveal_words(), Look::Plain)
                    .on_press(move |s: &mut State, tx: &mut Tx| show(s, id, true, tx))
            } else {
                ui::small_button("all-downloads", "View all downloads", Look::Plain)
                    .help_keys([keys::name("Shift+J")])
                    .on_press(open)
            }
        });
        let buttons: Vec<El> = controls(item).into_iter().chain(more).collect();
        let close = ui::icon_button("card-close", "Dismiss", Icon::Close)
            .on_press(move |s: &mut State| s.downloads.cards.retain(|card| card.id != id));
        Some(
            ui::surface(col())
                .key(format!("download-card-{id}"))
                .role("status")
                .w(360.0)
                .padding(12.0)
                .gap(10.0)
                .on_hover_change(move |s: &mut State, on, tx: &mut Tx| {
                    let mut cards = s.downloads.cards.iter_mut();
                    if let Some(card) = cards.find(|card| card.id == id)
                        && card.until.is_some()
                    {
                        let until = if on {
                            f64::INFINITY
                        } else {
                            tx.clock() + CARD_LASTS
                        };
                        card.until = Some(until);
                    }
                })
                .child(
                    row()
                        .w_full()
                        .gap(4.0)
                        .center_y()
                        .child(opens(item, head(s, item)))
                        .child(close),
                )
                .children(bar(s, item))
                .children((!buttons.is_empty()).then(|| row().gap(8.0).children(buttons))),
        )
    });
    cards.collect()
}

/// The list of all downloads, newest first.
pub fn view(s: &State) -> El {
    let items = &s.prefs.downloads;
    let clear = (!items.is_empty()).then(|| {
        ui::small_button("clear-downloads", "Clear downloads", Look::Plain).on_press(
            |s: &mut State| {
                let live = &s.downloads.live;
                s.prefs.downloads.retain(|item| live.contains_key(&item.id));
            },
        )
    });
    let body = if items.is_empty() {
        vec![
            col()
                .w_full()
                .h(280.0)
                .center()
                .gap(4.0)
                .child(
                    text("Keep track of your downloads")
                        .font(theme::BODY_BOLD)
                        .color(theme::text()),
                )
                .child(
                    text("Files you download from Slack to your computer will appear here.")
                        .font(theme::BODY)
                        .color(theme::muted())
                        .align(rune::Align::Center)
                        .wrap(),
                ),
        ]
    } else {
        vec![
            col()
                .w_full()
                .children(items.iter().rev().map(|item| line(s, item))),
        ]
    };
    ui::modal(
        "downloads",
        "Downloads",
        520.0,
        body,
        clear.into_iter().collect(),
        overlay::close,
    )
}

fn line(s: &State, item: &Item) -> El {
    let id = item.id;
    let mut buttons = controls(item);
    if item.stage == Stage::Done {
        buttons.push(
            ui::icon_button(format!("reveal-{id}"), reveal_words(), Icon::Folder)
                .on_press(move |s: &mut State, tx: &mut Tx| show(s, id, true, tx)),
        );
    }
    if is_over(item) {
        buttons.push(
            ui::icon_button(format!("clear-{id}"), "Clear download", Icon::Close)
                .on_press(move |s: &mut State| s.prefs.downloads.retain(|item| item.id != id)),
        );
    }
    col()
        .key(format!("line-{id}"))
        .w_full()
        .py(10.0)
        .gap(8.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(opens(item, head(s, item)))
                .children(buttons),
        )
        .children(bar(s, item).map(|bar| el().w_full().pl(48.0).child(bar)))
}

/// For the snapshots: one download of each kind.
pub fn example(s: &mut State, tx: &mut Tx) {
    let stages = [
        (
            "Broken scan.png",
            Stage::Failed("The connection broke".into()),
        ),
        ("Budget 2027.xlsx", Stage::Stopped),
        ("Poster for the sprint.pdf", Stage::Done),
        (
            "A recording with a name that is much too long to fit in one line.mp4",
            Stage::Paused,
        ),
        ("photos.zip", Stage::Runs),
    ];
    for (at, (name, stage)) in stages.into_iter().enumerate() {
        let mut item = new_item(s, "/files/none", name);
        item.stage = stage;
        if !is_over(&item) {
            let news = Arc::new(News::default());
            news.size.store(48_200_000, Ordering::Relaxed);
            news.got.store(6_300_000 * at as u64, Ordering::Relaxed);
            let waits = watch::channel(false).0;
            let live = Live {
                news,
                waits,
                seen: 0,
            };
            s.downloads.live.insert(item.id, live);
        }
        s.prefs.downloads.push(item);
    }
    open(s, tx);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Window;

    #[test]
    fn a_desktop_can_name_the_folder() {
        let home = Path::new("/home/ada");
        let of = |text: &str| named_folder(text, home);
        let text = "# made by xdg\nXDG_DESKTOP_DIR=\"$HOME/Desktop\"\nXDG_DOWNLOAD_DIR=\"$HOME/Herunter\"\n";
        assert_eq!(of(text), Some("/home/ada/Herunter".into()));
        assert_eq!(of("XDG_DOWNLOAD_DIR=\"/big\""), Some("/big".into()));
        assert_eq!(of("#XDG_DOWNLOAD_DIR=\"/big\""), None);
    }

    #[test]
    fn a_name_stays_in_its_folder() {
        assert_eq!(clean("../../.ssh/keys"), "_.._.ssh_keys");
        assert_eq!(clean(".."), "file");
        assert_eq!(clean("a.tar.gz"), "a.tar.gz");
    }

    fn folder_of(window: &mut Window, name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("taut-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        window.rt.state.prefs.download_folder = Some(folder.clone());
        folder
    }

    /// The address of a picture in #general.
    fn picture(window: &mut Window) -> String {
        let find = |s: &State| {
            let store = s.store();
            let messages = &store.timeline("C0001GENERAL")?.messages;
            let mut files = messages.iter().flat_map(|message| &message.files);
            let file = files.find(|file| file.is_image())?;
            Some(file.url_private.clone())
        };
        window.until("a picture is there", |s| find(s).is_some());
        find(&window.rt.state).unwrap()
    }

    fn stage(s: &State) -> Option<&Stage> {
        s.prefs.downloads.last().map(|item| &item.stage)
    }

    fn trickle(window: &Window, rate: u64) {
        window.rt.state.mock.as_ref().unwrap().trickle(rate);
    }

    #[test]
    fn a_pause_loses_no_byte_and_a_cancel_leaves_no_file() {
        let mut window = Window::new();
        let folder = folder_of(&mut window, "downloads");
        let url = picture(&mut window);
        let begin = |window: &mut Window| {
            let url = url.clone();
            window.run(move |s, tx| save(s, &url, "../a.png", false, tx));
        };
        begin(&mut window);
        window.until("the file is here", |s| stage(s) == Some(&Stage::Done));
        let whole = std::fs::read(folder.join("_a.png")).unwrap();

        trickle(&window, whole.len() as u64 * 2);
        begin(&mut window);
        let got = |s: &State| s.downloads.live.values().map(|live| live.seen).max();
        window.until("a part is here", |s| got(s) > Some(0));
        let id = window.rt.state.prefs.downloads[1].id;
        window.click(&format!("pause-{id}"));
        let part = got(&window.rt.state).unwrap();
        assert!(part < whole.len() as u64);
        std::thread::sleep(Duration::from_millis(700));
        window.frame();
        assert_eq!(stage(&window.rt.state), Some(&Stage::Paused));
        window.click(&format!("resume-{id}"));
        window.until("the rest is here", |s| stage(s) == Some(&Stage::Done));
        assert_eq!(std::fs::read(folder.join("_a (1).png")).unwrap(), whole);

        begin(&mut window);
        window.until("a third one begins", |s| got(s) > Some(0));
        let id = window.rt.state.prefs.downloads[2].id;
        window.click(&format!("cancel-{id}"));
        assert_eq!(stage(&window.rt.state), Some(&Stage::Stopped));
        let gone = folder.join("_a (2).png");
        window.until("the part is gone", |_| !gone.exists());
        trickle(&window, 0);
        window.click(&format!("retry-{id}"));
        window.until("it is here after all", |s| stage(s) == Some(&Stage::Done));
        assert_eq!(std::fs::read(gone).unwrap(), whole);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn a_file_that_opens_is_not_in_the_list() {
        let mut window = Window::new();
        let url = picture(&mut window);
        window.run(move |s, tx| save(s, &url, "b.png", true, tx));
        window.until("it is here", |s| s.downloads.opening.is_empty());
        assert_eq!(window.rt.take_path_requests().len(), 1);
        assert!(window.rt.state.prefs.downloads.is_empty());
        let url = "/files/none/c.png";
        window.run(move |s, tx| save(s, url, "c.png", true, tx));
        window.until("it fails", |s| {
            let first = s.downloads.opening.first();
            first.is_some_and(|item| matches!(item.stage, Stage::Failed(_)))
        });
    }
}
