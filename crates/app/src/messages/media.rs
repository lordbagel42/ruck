//! Plays videos and recordings inside their messages. One plays at a time.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use ruck_slack::client::Client;
use ruck_slack::model::File;
use ruck_slack::{Id, Ts, otel, trace};
use rune::{
    Align, Cursor, Drag, El, MediaStream, Phase, Player, PlayerState, Side, SurfaceFit, Tx, col,
    el, row, text,
};

use super::film::Film;
use super::{Spot, files, when};
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::overlay::Overlay;
use crate::state::State;
use crate::{downloads, theme, ui};

/// How often the time and the bars follow the player.
const STEP: Duration = Duration::from_millis(100);
/// How many seconds of a video must be here before it starts.
const START: f64 = 2.0;
/// A video with fewer seconds ahead waits for more.
const LOW: f64 = 0.5;
/// How many seconds a video may play without a picture.
const BLIND: f64 = 1.5;
/// The longest that it waits for, in seconds of the video.
const MOST: f64 = 32.0;
const SPEEDS: [f32; 6] = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0];
/// The narrowest video whose bar holds the volume button.
const VOLUME_ROOM: f32 = 170.0;
/// The narrowest video whose bar holds the volume button and the speed.
const SPEED_ROOM: f32 = 210.0;

const BARS: usize = 42;
const BAR: f32 = 3.0;
const WAVE_HEIGHT: f32 = 34.0;
const WAVE_WIDTH: f32 = BAR * (2 * BARS - 1) as f32;

#[derive(Default)]
pub struct Ui {
    playing: Option<Playing>,
    words: Option<Words>,
    /// The choices of the user, for every file until the app closes.
    muted: bool,
}

impl Ui {
    pub fn has_player(&self) -> bool {
        self.playing.is_some()
    }
}

struct Playing {
    spot: Spot,
    ts: Ts,
    file: File,
    /// The player reads this copy on the disk, because not every system's player can send the
    /// user's credentials.
    film: Arc<Film>,
    /// Where else the file is, if this one does not play.
    others: Vec<(String, String)>,
    /// `None` until enough of the copy is here.
    player: Option<Player>,
    /// Whether macOS gives the pictures in the form for odd sizes, see `ruck_banner::odd_videos`.
    odd: bool,
    /// Whether the player stands still until more of the copy is here.
    waits: bool,
    /// How many seconds it waits for. Each time that a slow line runs dry, it is more.
    need: f64,
    speed: f32,
    /// Where the user drags the time to.
    target: Option<f64>,
    /// Where a new player starts and whether it plays, after the user goes elsewhere while the
    /// file is still on its way.
    start: Option<(f64, bool)>,
    /// Grows when the message must draw again.
    version: u64,
    /// The time in tenths of a second and whether it moves, as the message shows them.
    shown: (i64, bool),
}

impl Drop for Playing {
    fn drop(&mut self) {
        // A player that waits for bytes could not end.
        self.film.close();
    }
}

/// The words of a recording with their times in seconds.
type Lines = Vec<(f64, String)>;

struct Words {
    file: Id,
    anchor: String,
    lines: Arc<OnceLock<Result<Lines, String>>>,
    seen: bool,
}

impl Playing {
    fn is_playing(&self) -> bool {
        // It starts as soon as it can.
        self.waits || self.player.as_ref().is_none_or(Player::is_playing)
    }

    /// How many seconds after this one are here.
    fn ahead(&self) -> f64 {
        let length = self.length();
        let from = if length > 0.0 {
            self.time() / length
        } else {
            0.0
        };
        // Without a length, only the whole file is enough.
        let part = self.film.ahead(from);
        if part.is_finite() {
            part * length
        } else {
            part
        }
    }

    fn go(&mut self, to: f64) {
        let length = self.length();
        let plays = self.waits || self.player.as_ref().is_none_or(Player::is_playing);
        if self.film.end().is_none() && length > 0.0 {
            // A player reading the stream cannot move to bytes that are not here: wake whatever
            // read it waits on and drop it, then start a new one where the user went.
            let old = self.player.take();
            self.film.go(to / length);
            drop(old);
            self.start = Some((to, plays));
            self.waits = false;
            self.need = START;
            return;
        }
        let Some(player) = &self.player else {
            return;
        };
        player.seek(to);
        self.waits = false;
    }

    fn length(&self) -> f64 {
        let known = self.player.as_ref().and_then(Player::duration);
        known.unwrap_or(self.file.duration_ms as f64 / 1e3)
    }

    fn time(&self) -> f64 {
        let time = || self.player.as_ref().map_or(0.0, Player::time);
        self.target
            .or_else(|| self.start.map(|(at, _)| at))
            .unwrap_or_else(time)
    }

    fn progress(&self) -> f32 {
        let length = self.length();
        if length > 0.0 {
            (self.time() / length).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }
}

impl Ui {
    pub fn is_playing(&self, file: &Id) -> bool {
        let playing = self.playing.as_ref();
        playing.is_some_and(|playing| playing.file.id == *file && playing.is_playing())
    }

    /// Changes when the message with the player must draw again.
    pub fn version(&self, spot: &Spot, ts: Ts) -> Option<u64> {
        let playing = self.playing.as_ref()?;
        (playing.ts == ts && playing.spot == *spot).then_some(playing.version)
    }

    fn at(&self, spot: &Spot, ts: Ts, file: &Id) -> Option<&Playing> {
        let playing = self.playing.as_ref()?;
        (playing.ts == ts && playing.spot == *spot && playing.file.id == *file).then_some(playing)
    }

    /// The player of a file, for the view over the whole window.
    pub fn player(&self, file: &Id) -> Option<&Player> {
        let playing = self.playing.as_ref()?;
        playing.player.as_ref().filter(|_| playing.file.id == *file)
    }

    /// Whether the file plays or stands still, or will play when enough of it is here.
    pub fn has(&self, file: &Id) -> bool {
        let playing = self.playing.as_ref();
        playing.is_some_and(|playing| playing.file.id == *file)
    }
}

/// Where a file is and the ending of its name, the best place last. Slack makes a version of most
/// recordings that every player reads.
fn places(file: &File) -> Vec<(String, String)> {
    let (easy, ext) = if file.is_audio() {
        (&file.aac, "m4a")
    } else {
        (&file.mp4, "mp4")
    };
    let own = file.name.rsplit_once('.').map_or("", |(_, ext)| ext);
    let mut out = vec![(file.url_private.clone(), own.to_ascii_lowercase())];
    if !easy.is_empty() && *easy != file.url_private {
        out.push((easy.clone(), ext.to_owned()));
    }
    out
}

/// Starts to copy a file to the disk.
fn fetch(s: &State, url: String, ext: &str) -> Arc<Film> {
    let film = Arc::new(Film::new(ext));
    if let Some((client, runtime)) = network(s) {
        let (work, waker) = (film.clone().fetch(client, url), s.waker.clone());
        runtime.spawn(async move {
            work.await;
            if let Some(waker) = waker {
                waker();
            }
        });
    }
    film
}

/// What downloads need to run beside the window.
pub fn network(s: &State) -> Option<(Client, tokio::runtime::Handle)> {
    let engine = s.engine.as_ref()?;
    Some((engine.client().clone(), engine.spawner()?))
}

/// Starts a file, or stops and continues it where it plays already.
pub fn toggle(s: &mut State, spot: &Spot, ts: Ts, file: &File) {
    if s.messages
        .media
        .playing
        .as_ref()
        .is_some_and(|playing| playing.file.id == file.id && (playing.spot == *spot || is_large(s)))
    {
        return pause(s);
    }
    let mut others = places(file);
    let Some((url, ext)) = others.pop() else {
        return;
    };
    otel::event("play", |span| {
        span.set("url", &url).debug("file", file);
    });
    trace::step("player", "wanted");
    let film = fetch(s, url, &ext);
    s.messages.media.playing = Some(Playing {
        spot: spot.clone(),
        ts,
        file: file.clone(),
        film,
        others,
        player: None,
        odd: false,
        waits: false,
        need: START,
        speed: 1.0,
        target: None,
        start: None,
        version: 0,
        shown: (0, true),
    });
}

/// Whether the view over the whole window has the player.
fn is_large(s: &State) -> bool {
    matches!(s.overlay, Some(Overlay::Viewer))
}

/// Stops the player, or continues it.
fn pause(s: &mut State) {
    if let Some(playing) = &mut s.messages.media.playing
        && let Some(player) = &playing.player
    {
        if playing.is_playing() {
            player.pause();
            playing.waits = false;
        } else {
            player.play();
        }
    }
    touch(s);
}

/// Forgets the player, where the user leaves its conversation.
pub fn leave(s: &mut State, still_open: impl Fn(&Spot) -> bool) {
    let media = &mut s.messages.media;
    if media
        .playing
        .as_ref()
        .is_some_and(|playing| !still_open(&playing.spot))
    {
        media.playing = None;
    }
}

fn touch(s: &mut State) {
    if let Some(playing) = &mut s.messages.media.playing {
        playing.version += 1;
    }
}

/// Goes to a part of the file, from 0 to 1.
fn seek(s: &mut State, part: f32, end: bool) {
    let Some(playing) = &mut s.messages.media.playing else {
        return;
    };
    let to = f64::from(part.clamp(0.0, 1.0)) * playing.length();
    playing.target = (!end).then_some(to);
    // The picture follows the pointer only where all of the file is here.
    if end {
        playing.go(to);
    } else if let Some(player) = playing.player.as_ref().filter(|player| !player.is_audio())
        && playing.film.end().is_some()
    {
        player.seek_fast(to);
    }
    playing.version += 1;
}

/// Moves by seconds.
pub fn skip(s: &mut State, by: f64) {
    if let Some(playing) = &mut s.messages.media.playing {
        playing.go((playing.time() + by).clamp(0.0, playing.length()));
    }
    touch(s);
}

pub fn poll(s: &mut State, tx: &mut Tx) -> bool {
    let mut changed = false;
    if let Some(words) = &mut s.messages.media.words
        && !words.seen
        && words.lines.get().is_some()
    {
        words.seen = true;
        changed = true;
    }
    let (waker, muted) = (s.waker.clone(), s.messages.media.muted);
    let Some(playing) = &mut s.messages.media.playing else {
        return changed;
    };
    let mut error = None;
    let end = playing.film.end();
    if playing.player.is_none() {
        let audio = playing.file.is_audio();
        let enough = !audio && playing.film.has_index() && playing.ahead() >= START;
        match &end {
            Some(Err(why)) => error = Some(why.clone()),
            None if !enough => {
                tx.wake_after(STEP);
                return changed;
            }
            _ => {
                let path = playing.film.path().to_owned();
                ruck_banner::odd_videos(playing.odd);
                let player = match &end {
                    Some(_) if audio => Player::audio(path),
                    Some(_) => Player::file(path),
                    None => Player::stream(MediaStream::new(playing.film.clone())),
                };
                if let Some(waker) = waker {
                    player.set_waker(waker);
                }
                player.set_muted(muted);
                player.set_rate(playing.speed);
                let restart = playing.start.take();
                if let Some((at, _)) = restart {
                    player.seek(at);
                }
                if restart.is_none_or(|(_, play)| play) {
                    player.play();
                }
                otel::event("player", |span| {
                    span.set("file", &playing.file.id)
                        .set("complete", end.is_some());
                });
                trace::step("player", "plays");
                playing.player = Some(player);
                playing.version += 1;
                changed = true;
            }
        }
    }
    let ahead = playing.ahead();
    if let Some(player) = &playing.player {
        match player.state() {
            PlayerState::Failed(why) => error = Some(why.to_string()),
            PlayerState::Ended if player.is_playing() => player.pause(),
            _ => {}
        }
        // macOS plays the sound of a video whose pictures it cannot read, and says nothing.
        let blind = cfg!(target_os = "macos") && !player.is_audio();
        if blind && player.time() > BLIND && player.presented_time().is_none() {
            error = Some("This computer cannot show its pictures.".into());
        }
        if let Some(Err(why)) = &end {
            error = Some(why.clone());
        } else if playing.waits && (end.is_some() || ahead >= playing.need) {
            playing.waits = false;
            player.play();
        } else if !playing.waits && end.is_none() && player.is_playing() && ahead < LOW {
            playing.waits = true;
            playing.need = (playing.need * 2.0).min(MOST);
            player.pause();
        }
        if playing.waits {
            tx.wake_after(STEP);
        }
        if player.is_playing() || player.is_seeking() {
            tx.wake_after(STEP);
        }
    }
    let shown = ((playing.time() * 10.0) as i64, playing.is_playing());
    if shown != playing.shown {
        playing.shown = shown;
        playing.version += 1;
        changed = true;
    }
    if let Some(why) = &error
        && why.contains("even dimensions")
        && !playing.odd
    {
        otel::event("player", |span| {
            span.set("file", &playing.file.id).set("odd", true);
        });
        playing.odd = true;
        playing.player = None;
        playing.waits = false;
        playing.version += 1;
        tx.wake_after(STEP);
        return true;
    }
    if let Some(why) = error {
        // The words can hold the address of the file, so the log gets none of them.
        trace::note(trace::What::Problem {
            what: "player".into(),
            code: playing.file.filetype.clone(),
        });
        trace::step("player", "failed");
        otel::event("player", |span| {
            span.fail(&why).debug("file", &playing.file);
            span.set("other_places", &playing.others);
        });
        if let Some((url, ext)) = playing.others.pop()
            && let film = fetch(s, url, &ext)
            && let Some(playing) = &mut s.messages.media.playing
        {
            playing.film.close();
            playing.film = film;
            playing.player = None;
            playing.waits = false;
            playing.version += 1;
            tx.wake_after(STEP);
            return true;
        }
        let Some(file) = s.messages.media.playing.as_ref().map(|p| p.file.clone()) else {
            return true;
        };
        s.messages.media.playing = None;
        s.toast(format!("Ruck cannot play this file here. {why}"), tx);
        downloads::save(s, &file.url_private, &file.name, true, tx);
        changed = true;
    }
    changed
}

fn speed_name(speed: f32) -> String {
    format!("{speed}x")
}

fn speeds(s: &mut State, key: &str, tx: &mut Tx) {
    let now = s.messages.media.playing.as_ref().map_or(1.0, |p| p.speed);
    let rows = SPEEDS.map(|speed| {
        let set = move |s: &mut State, _: &mut Tx| {
            if let Some(playing) = &mut s.messages.media.playing {
                playing.speed = speed;
                if let Some(player) = &playing.player {
                    player.set_rate(speed);
                }
                playing.version += 1;
            }
        };
        Row::Item(Item::plain(speed_name(speed), set).checked(speed == now))
    });
    menus::show(s, rows.into(), [0.0; 2], tx);
    menus::beside(s, key, Side::Top, Align::Center);
    menus::width(s, 120.0);
}

/// The button that changes the speed. It shows the speed.
fn speed(playing: Option<&Playing>, place: &str, color: rune::Color) -> El {
    let key = format!("speed-{place}");
    let anchor = key.clone();
    let off = playing.is_none();
    let label = speed_name(playing.map_or(1.0, |playing| playing.speed));
    let out = el()
        .key(key)
        .role("button")
        .label("Speed")
        .help("Speed")
        .h(28.0)
        .min_w(28.0)
        .px(4.0)
        .center()
        .radius(4.0)
        .child(text(label).font(theme::LABEL_BOLD).color(color));
    if off {
        return out.opacity(0.6);
    }
    out.cursor(Cursor::Pointer)
        .hover_fill(theme::white(0.12))
        .on_press(move |s: &mut State, tx: &mut Tx| speeds(s, &anchor, tx))
}

/// Lets the user drag the time over an element.
fn scrubs(out: El) -> El {
    out.role("slider")
        .label("Time")
        .cursor(Cursor::Pointer)
        .on_drag(|s: &mut State, drag: &mut Drag, tx: &mut Tx| {
            tx.instant();
            seek(s, drag.x / drag.w.max(1.0), drag.phase == Phase::Up);
        })
}

fn track(progress: f32) -> El {
    scrubs(
        el().h(20.0).grow(1.0).shrink().items_center().child(
            el().w_full()
                .h(4.0)
                .radius(2.0)
                .fill(theme::white(0.35))
                .child(
                    el().w_frac(progress)
                        .h_full()
                        .radius(2.0)
                        .fill(theme::white(1.0)),
                ),
        ),
    )
}

/// The controls of a video, over its lower edge. `width` is the room across them.
pub fn controls(s: &State, file: &File, place: &str, width: f32) -> El {
    let playing = s.messages.media.playing.as_ref();
    let playing = playing.filter(|playing| playing.file.id == file.id);
    let white = theme::white(1.0);
    let mut line = row().w_full().gap(8.0).items_center();
    let Some(playing) = playing else {
        return line;
    };
    line = line.child(track(playing.progress()));
    if width < VOLUME_ROOM {
        return line;
    }
    let muted = s.messages.media.muted;
    let volume = if muted { Icon::VolumeOff } else { Icon::Volume };
    line = line.child(
        el().key(format!("volume-{place}"))
            .role("button")
            .label(if muted { "Unmute" } else { "Mute" })
            .help(if muted { "Unmute" } else { "Mute" })
            .cursor(Cursor::Pointer)
            .size(28.0, 28.0)
            .center()
            .radius(4.0)
            .hover_fill(theme::white(0.12))
            .child(volume.el(18.0, white))
            .on_press(|s: &mut State| {
                let media = &mut s.messages.media;
                media.muted = !media.muted;
                if let Some(player) = media.playing.as_ref().and_then(|p| p.player.as_ref()) {
                    player.set_muted(media.muted);
                }
                touch(s);
            }),
    );
    if width < SPEED_ROOM {
        return line;
    }
    line.child(speed(Some(playing), place, white))
}

/// The time of a video, with the sign of what a press does.
pub fn clock(s: &State, file: &File) -> El {
    let playing = s.messages.media.playing.as_ref();
    let playing = playing.filter(|playing| playing.file.id == file.id);
    let (icon, time) = match playing {
        Some(playing) if playing.player.is_none() => {
            return files::pill(Icon::Clock, "Loading…");
        }
        // The words would move the bar away from the pointer.
        Some(playing) if playing.waits => (Icon::Clock, playing.time()),
        Some(playing) if playing.is_playing() => (Icon::Pause, playing.time()),
        Some(playing) => (Icon::Play, playing.time()),
        None => (Icon::Play, file.duration_ms as f64 / 1e3),
    };
    files::pill(icon, &when::length(time))
}

/// A video in a message. `picture` is its place with a frame of it, `width` the room across it.
pub fn video(s: &State, spot: &Spot, ts: Ts, file: &File, picture: El, width: f32) -> El {
    let playing = s.messages.media.at(spot, ts, &file.id);
    let place = format!("{}-{}", file.id, spot.key(ts));
    let large = is_large(s);
    let mut out = picture.clip_rounded(8.0);
    if let Some(player) = playing.and_then(|p| p.player.as_ref()).filter(|_| !large) {
        let mut screen = el()
            .key("screen")
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .clip_rounded(8.0);
        // The still stays until the first picture is there.
        if player.presented_time().is_some() {
            screen = screen.fill(theme::hex(0));
        }
        out = out.child(screen.video(player, SurfaceFit::Fit));
    }
    let (at, shown) = (spot.clone(), file.clone());
    let bar = row()
        .key("bar")
        .pin(Some(12.0), None, Some(12.0), Some(12.0))
        .gap(12.0)
        .items_center()
        .child(clock(s, file));
    let bar = if playing.is_some() {
        // The controls hold presses that are for them.
        bar.child(
            controls(s, file, &place, width)
                .grow(1.0)
                .shrink()
                .group_opacity(0.0, 1.0),
        )
    } else {
        bar
    };
    out.key(format!("video-{place}"))
        .role("button")
        .label(format!("Play {}", file.label()))
        .cursor(Cursor::Pointer)
        .hover_group()
        .on_press(move |s: &mut State| toggle(s, &at, ts, &shown))
        .child(bar)
        .child(files::actions(file, Some((spot.clone(), ts))).group_opacity(0.0, 1.0))
}

/// How loud each bar is, from 0 to 1.
fn bars(samples: &[f32]) -> [f32; BARS] {
    std::array::from_fn(|bar| {
        let from = bar * samples.len() / BARS;
        let to = ((bar + 1) * samples.len() / BARS).max(from + 1);
        let part = &samples[from.min(samples.len())..to.min(samples.len())];
        part.iter()
            .fold(0.0_f32, |a, b| a.max(*b))
            .clamp(0.0, 100.0)
            / 100.0
    })
}

/// A recording in a message, with its sound as bars and the start of its words.
pub fn audio(s: &State, spot: &Spot, ts: Ts, file: &File, width: f32) -> El {
    let playing = s.messages.media.at(spot, ts, &file.id);
    let place = format!("{}-{}", file.id, spot.key(ts));
    let running = playing.is_some_and(Playing::is_playing);
    let progress = playing.map_or(0.0, Playing::progress);
    let (at, shown) = (spot.clone(), file.clone());
    let play = el()
        .key(format!("play-{place}"))
        .role("button")
        .label(if running { "Pause" } else { "Play" })
        .cursor(Cursor::Pointer)
        .size(34.0, 34.0)
        .center()
        .radius(17.0)
        .fill(PLAYED)
        .hover_brightness(1.1)
        .child(if running { Icon::Pause } else { Icon::Play }.el(18.0, theme::white(1.0)))
        .on_press(move |s: &mut State| toggle(s, &at, ts, &shown));
    let wave = if file.audio_wave_samples.is_empty() {
        track(progress)
    } else {
        let quiet = theme::surface_strong();
        let mut wave = row().w(WAVE_WIDTH).h(WAVE_HEIGHT).gap(BAR).items_center();
        for (at, loud) in bars(&file.audio_wave_samples).into_iter().enumerate() {
            let played = (at as f32 + 0.5) / BARS as f32 <= progress;
            wave = wave.child(
                el().w(BAR)
                    .h((loud * WAVE_HEIGHT).max(BAR))
                    .radius(BAR / 2.0)
                    .fill(if played { PLAYED } else { quiet }),
            );
        }
        if playing.is_some() {
            scrubs(wave)
        } else {
            wave
        }
    };
    let time = playing.map_or(file.duration_ms as f64 / 1e3, |playing| {
        if running || playing.time() > 0.0 {
            playing.time()
        } else {
            playing.length()
        }
    });
    let time = if time > 0.0 {
        when::length(time)
    } else {
        String::new()
    };
    let (url, name) = (file.url_private.clone(), file.name.clone());
    let line = row()
        .w(width)
        .max_w_full()
        .h(60.0)
        .pl(12.0)
        .pr(8.0)
        .gap(4.0)
        .items_center()
        .radius(12.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .child(play)
        .child(row().grow(1.0).shrink().px(8.0).child(wave))
        .child(text(time).font(theme::LABEL).color(theme::time()))
        .child(speed(playing, &place, theme::time()))
        .child(
            ui::icon_button(format!("save-{place}"), "Download", Icon::Download).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    downloads::save(s, &url, &name, false, tx);
                },
            ),
        );
    let mut out = col().w_full().gap(8.0).child(line);
    if let Some(words) = transcript(file, &place) {
        out = out.child(words);
    }
    out
}

/// Slack's blue for sound that played, in both modes.
pub const PLAYED: rune::Color = theme::hex(0x1d_9b_d1);

/// The start of what a recording says, with a button for the rest.
pub fn transcript(file: &File, place: &str) -> Option<El> {
    let preview = &file.transcription.preview;
    if file.transcription.status == "processing" {
        let words = "Processing transcript…";
        return Some(text(words).font(theme::LABEL).color(theme::time()));
    }
    if preview.content.is_empty() {
        return None;
    }
    let more = if preview.has_more { "…" } else { "" };
    let words = text(format!("{}{more}", preview.content))
        .font(theme::BODY)
        .color(theme::body())
        .w_full()
        .wrap()
        .selectable(true);
    let mut content = vec![words];
    if !file.vtt.is_empty() {
        let key = format!("words-{place}");
        let (file, anchor) = (file.clone(), key.clone());
        content.push(
            text("View transcript")
                .key(key)
                .role("button")
                .font(theme::BODY)
                .color(theme::link())
                .self_start()
                .cursor(Cursor::Pointer)
                .on_press(move |s: &mut State| read(s, &file, &anchor)),
        );
    }
    Some(super::body::quote(content))
}

/// Opens the words of a recording beside the button that asked for them.
fn read(s: &mut State, file: &File, anchor: &str) {
    let lines = Arc::new(OnceLock::new());
    if let Some((client, runtime)) = network(s) {
        let url = file.vtt.clone();
        let (slot, waker) = (lines.clone(), s.waker.clone());
        runtime.spawn(async move {
            let bytes = client.download(&url, 4 << 20).await;
            let lines = bytes
                .map(|bytes| captions(&String::from_utf8_lossy(&bytes)))
                .map_err(|error| error.to_string());
            slot.get_or_init(|| lines);
            if let Some(waker) = waker {
                waker();
            }
        });
    }
    s.messages.media.words = Some(Words {
        file: file.id.clone(),
        anchor: anchor.to_owned(),
        lines,
        seen: false,
    });
    s.overlay = Some(Overlay::Words);
}

/// The words of a recording with their times. A press on a line goes there.
pub fn words(s: &State) -> El {
    let Some(words) = &s.messages.media.words else {
        return el();
    };
    let playing = s.messages.media.playing.as_ref();
    let time = playing
        .filter(|playing| playing.file.id == words.file)
        .map(Playing::time);
    let mut list = ui::scroller("words").w_full().max_h(400.0);
    list = match words.lines.get() {
        None => list.child(ui::loading("Loading").py(24.0)),
        Some(Err(error)) => list.child(
            text(format!("The transcript did not load. {error}"))
                .font(theme::BODY)
                .color(theme::muted())
                .wrap()
                .padding(16.0),
        ),
        Some(Ok(lines)) => {
            let now = time.and_then(|time| lines.iter().rposition(|(from, _)| *from <= time));
            let mut rows = col().w_full().px(20.0).py(16.0).gap(4.0);
            for (at, (from, words)) in lines.iter().enumerate() {
                let (from, here) = (*from, now == Some(at));
                let color = |other| if here { theme::link() } else { other };
                let mut line = row()
                    .key(format!("line-{at}"))
                    .w_full()
                    .gap(8.0)
                    .items_start()
                    .child(
                        text(when::length(from))
                            .font(theme::LABEL)
                            .color(color(theme::edited()))
                            .pt(2.0),
                    )
                    .child(
                        text(words.clone())
                            .font(theme::BODY)
                            .color(color(theme::body()))
                            .grow(1.0)
                            .shrink()
                            .wrap()
                            .selectable(time.is_none()),
                    );
                if time.is_some() {
                    line = line.cursor(Cursor::Pointer).on_press(move |s: &mut State| {
                        if let Some(playing) = &mut s.messages.media.playing {
                            playing.go(from);
                        }
                    });
                }
                rows = rows.child(line);
            }
            list.child(rows)
        }
    };
    el().key("words-layer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .child(
            el().key("words-close")
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .on_press(|s: &mut State| s.overlay = None),
        )
        .child(
            el().key("words-box")
                .role("dialog")
                .label("Transcript")
                .anchored(words.anchor.clone(), Side::Right, Align::Start, 8.0)
                .w(440.0)
                .radius(8.0)
                .fill(theme::bg())
                .border(1.0, theme::border())
                .shadow(4.0, 12.0, theme::shadow())
                .child(list),
        )
}

/// Reads WebVTT: a time line, then the words until an empty line.
fn captions(source: &str) -> Lines {
    let mut out = Lines::new();
    let mut lines = source.lines().map(str::trim);
    while let Some(line) = lines.next() {
        let Some((from, _)) = line.split_once("-->") else {
            continue;
        };
        let mut parts = from.trim().split(':').map(|part| part.parse::<f64>());
        let from = parts.try_fold(0.0, |sum, part| Some(sum * 60.0 + part.ok()?));
        let words: Vec<&str> = lines.by_ref().take_while(|line| !line.is_empty()).collect();
        // Tags such as `<v Ada>` name who speaks.
        let mut words = words.join(" ");
        while let Some(start) = words.find('<')
            && let Some(end) = words[start..].find('>')
        {
            words.replace_range(start..=start + end, "");
        }
        if let Some(from) = from {
            out.push((from, ruck_slack::body::unescape(words.trim())));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captions_have_times_and_plain_words() {
        let source = "WEBVTT\n\n1\n00:00:01.500 --> 00:00:03.000\n<v Ada>Hi &amp; hello\nthere\n\n\
                      01:02.000 --> 01:04.000 align:start\nbye";
        let lines = captions(source);
        assert_eq!(
            lines,
            [(1.5, "Hi & hello there".into()), (62.0, "bye".into())]
        );
    }

    #[test]
    fn bars_keep_the_loudest_sample_of_their_part() {
        let mut samples = vec![10.0; 420];
        samples[25] = 90.0;
        let bars = bars(&samples);
        assert_eq!((bars[1], bars[2], bars[41]), (0.1, 0.9, 0.1));
        assert_eq!(super::bars(&[50.0])[41], 0.5);
    }
}
