//! Video clips: the window that records the camera or a screen, and shows the result.

use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};

use rune::{
    Align, Color, Cx, Drag, El, FileDialogOptions, Key, KeyEvent, Phase, Player, PlayerState, Side,
    SurfaceFit, Tx, col, el, row, spacer, text,
};
use taut_huddle::Filming;
use taut_huddle::audio::Voice;
use taut_huddle::clip::{Clip, Recorder};
use taut_slack::engine::Source;

use super::{Spot, upload};
use crate::huddle::{self, Place};
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::overlay::{self, Confirm, Overlay};
use crate::state::State;
use crate::ui::{self, Look};
use crate::{theme, times};

/// Slack ends a clip after 5 minutes.
const LIMIT: f64 = 300.0;
/// How long the user can look into the camera before it records, in seconds.
const COUNT: f64 = 3.0;
/// How often the time moves, in seconds.
const STEP: f64 = 0.1;
/// The window, and the place of the picture in it.
const SIZE: [f32; 2] = [600.0, 640.0];
const PICTURE: [f32; 2] = [525.0, 296.0];
const BAND: f32 = 72.0;

#[derive(Default)]
pub struct Ui {
    session: Option<Session>,
}

struct Session {
    spot: Spot,
    /// Records a screen, not the camera.
    screen: bool,
    muted: bool,
    place: Arc<Place>,
    stage: Stage,
    news: mpsc::Receiver<Filming>,
    /// The window knows that there are pictures.
    seen: bool,
    /// Why there are no pictures.
    problem: Option<String>,
}

enum Stage {
    /// The camera is off.
    Dark,
    /// The user sees the pictures, and nothing records.
    Ready(Recorder),
    /// It records from this time on, and shows these seconds.
    Count(Recorder, f64, u32),
    Runs(Recorder),
    Review(Review),
}

struct Review {
    file: Arc<[u8]>,
    length: f64,
    player: Player,
    path: PathBuf,
    /// Where the user drags the time to.
    target: Option<f64>,
}

impl Drop for Review {
    fn drop(&mut self) {
        // The system clears this folder if the player still has the file open.
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The last picture of a clip that waits to be sent.
#[derive(Clone)]
pub struct Still(Arc<Place>);

impl fmt::Debug for Still {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("Still")
    }
}

impl Still {
    pub fn el(&self, size: f32, scale: f32) -> El {
        self.0.el(size, size, scale, SurfaceFit::Fill)
    }
}

pub fn open(s: &mut State, spot: &Spot, tx: &mut Tx) {
    look(s, spot.clone(), false, false);
    tx.instant();
    overlay::push(s, Overlay::Film);
    tx.focus_when_shown("film-record", false);
    tx.wake_at(tx.clock() + STEP);
}

/// Opens it for the open conversation.
pub fn open_here(s: &mut State, tx: &mut Tx) {
    let channel = s.shared.open.borrow().channel.clone();
    if let Some(channel) = channel {
        let spot = Spot::new(s, &channel, None);
        open(s, &spot, tx);
    }
}

/// Shows the camera or a screen, and forgets what was recorded.
fn look(s: &mut State, spot: Spot, screen: bool, muted: bool) {
    // Two films cannot always use one camera.
    s.composer.film.session = None;
    let (place, film) = huddle::own_film(s, screen);
    let (sender, news) = mpsc::channel();
    let waker = s.waker.clone();
    let recorder = Recorder::film(film, move |event| {
        let _ = sender.send(event);
        if let Some(waker) = &waker {
            waker();
        }
    });
    let problem = recorder.as_ref().err().map(ToString::to_string);
    let stage = recorder.map_or(Stage::Dark, Stage::Ready);
    s.composer.film.session = Some(Session {
        spot,
        screen,
        muted,
        place,
        stage,
        seen: false,
        news,
        problem,
    });
}

/// Goes back to the start with the camera, or with a screen.
fn again(s: &mut State, screen: bool, tx: &mut Tx) {
    if let Some(old) = s.composer.film.session.take() {
        look(s, old.spot, screen, old.muted);
        tx.focus_when_shown("film-record", false);
        tx.wake_at(tx.clock() + STEP);
    }
}

fn toggle_camera(s: &mut State, tx: &mut Tx) {
    let Some(session) = &mut s.composer.film.session else {
        return;
    };
    if matches!(session.stage, Stage::Dark) || session.screen {
        return again(s, false, tx);
    }
    session.stage = Stage::Dark;
    session.problem = None;
}

fn toggle_sound(s: &mut State) {
    if let Some(session) = &mut s.composer.film.session {
        session.muted = !session.muted;
    }
}

/// Chooses the camera.
fn settings(s: &mut State, tx: &mut Tx) {
    let used = s.prefs.camera.clone();
    let rows = huddle::known_cameras(s).into_iter().enumerate();
    let rows = rows.map(|(at, camera)| {
        let on = Some(&camera.id) == used.as_ref() || used.is_none() && at == 0;
        let id = camera.id.clone();
        let item = Item::plain(camera.name, move |s, tx| {
            s.prefs.camera = Some(id.clone());
            again(s, false, tx);
        });
        Row::from(item.checked(on))
    });
    let place = s.composer.film.session.as_ref();
    let place = place.filter(|session| !session.screen && !matches!(session.stage, Stage::Dark));
    let place = place.map(|session| session.place.clone());
    let scenery = Item::plain("Video background", move |s, tx| {
        huddle::scenery::open_with(s, place.clone(), tx);
    });
    let rows = [Row::Heading("Camera".to_owned())].into_iter().chain(rows);
    let rows = rows.chain([Row::Line, scenery.into()]);
    menus::show(s, rows.collect(), [0.0; 2], tx);
    menus::beside(s, "film-settings", Side::Bottom, Align::Start);
}

fn record(s: &mut State, tx: &mut Tx) {
    if let Some(session) = &mut s.composer.film.session
        && let Stage::Ready(recorder) = std::mem::replace(&mut session.stage, Stage::Dark)
    {
        session.stage = Stage::Count(recorder, tx.clock() + COUNT, COUNT as u32);
        tx.focus_when_shown("film-stop", false);
        tx.wake_at(tx.clock() + STEP);
    }
}

fn pause(s: &mut State, tx: &mut Tx) {
    if let Some(session) = &s.composer.film.session
        && let Stage::Runs(recorder) = &session.stage
    {
        recorder.pause(!recorder.paused());
        tx.wake_at(tx.clock() + STEP);
    }
}

fn stop(s: &mut State, tx: &mut Tx) {
    let Some(session) = &mut s.composer.film.session else {
        return;
    };
    match std::mem::replace(&mut session.stage, Stage::Dark) {
        Stage::Runs(recorder) => {
            let clip = recorder.finish();
            match review(clip) {
                Ok(review) => session.stage = Stage::Review(review),
                Err(error) => session.problem = Some(error.to_string()),
            }
            session.place.mirror(false);
            tx.focus_when_shown("film-done", false);
            tx.wake_at(tx.clock() + STEP);
        }
        // Nothing was recorded.
        Stage::Count(..) => {
            let screen = session.screen;
            again(s, screen, tx);
        }
        other => session.stage = other,
    }
}

fn review(clip: Clip) -> std::io::Result<Review> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    let name = format!("taut-clip-{}-{next}.mp4", std::process::id());
    let path = std::env::temp_dir().join(name);
    std::fs::write(&path, &clip.file)?;
    let player = Player::file(&path);
    player.play();
    Ok(Review {
        file: clip.file.into(),
        length: clip.length.as_secs_f64(),
        player,
        path,
        target: None,
    })
}

fn play(s: &mut State, tx: &mut Tx) {
    if let Some(session) = &s.composer.film.session
        && let Stage::Review(review) = &session.stage
    {
        if review.player.is_playing() {
            review.player.pause();
        } else {
            review.player.play();
        }
        tx.wake_at(tx.clock() + STEP);
    }
}

fn seek(s: &mut State, drag: &mut Drag, tx: &mut Tx) {
    tx.instant();
    if let Some(session) = &mut s.composer.film.session
        && let Stage::Review(review) = &mut session.stage
    {
        let part = (drag.x / drag.w.max(1.0)).clamp(0.0, 1.0);
        let to = f64::from(part) * review.length;
        let end = drag.phase == Phase::Up;
        review.target = (!end).then_some(to);
        if end {
            review.player.seek(to);
        } else {
            review.player.seek_fast(to);
        }
        tx.wake_at(tx.clock() + STEP);
    }
}

/// Slack's name for a clip.
fn name(s: &State) -> String {
    let now = times::now();
    let day = times::day_of(now);
    let ((year, month, date), since) = (times::date(day), now - times::at(day, 0));
    let clock = times::clock(s, since / 60);
    let second = format!(":{:02}", since % 60);
    // The seconds go before AM or PM.
    let clock = match clock.split_once(' ') {
        Some((clock, half)) => format!("{clock}{second} {half}"),
        None => clock + &second,
    };
    format!("Video - {year}-{month:02}-{date:02} {clock}.mp4")
}

fn download(s: &mut State, tx: &mut Tx) {
    let Some(Stage::Review(review)) = s.composer.film.session.as_ref().map(|it| &it.stage) else {
        return;
    };
    let file = review.file.clone();
    let options = FileDialogOptions {
        title: "Save the video clip".into(),
        file_name: Some(name(s)),
        ..FileDialogOptions::default()
    };
    tx.save_file(options, move |s: &mut State, answer, tx| {
        let written = match answer {
            Ok(Some(path)) => std::fs::write(path, &file).map_err(|error| error.to_string()),
            Ok(None) => return,
            Err(error) => Err(error.to_string()),
        };
        let news = match written {
            Ok(()) => "The video clip is saved".to_owned(),
            Err(error) => format!("Could not save the video clip. {error}"),
        };
        s.toast(news, tx);
    });
}

fn done(s: &mut State, tx: &mut Tx) {
    let Some(session) = s.composer.film.session.take() else {
        return;
    };
    overlay::close(s, tx);
    let Stage::Review(review) = &session.stage else {
        return;
    };
    let name = name(s);
    let source = Source::Film(review.file.clone());
    upload::attach(s, &session.spot, vec![(name, source)], tx);
    if let Some(file) = s.composer.draft_mut(&session.spot).files.last_mut() {
        file.still = Some(Still(session.place.clone()));
    }
}

/// Closes the window. It asks first where the user would lose a clip.
fn close(s: &mut State, tx: &mut Tx) {
    let stage = s.composer.film.session.as_ref().map(|it| &it.stage);
    if !matches!(stage, Some(Stage::Runs(_) | Stage::Review(_))) {
        return leave(s, tx);
    }
    if let Some(Stage::Runs(recorder)) = stage {
        recorder.pause(true);
    }
    overlay::confirm(
        s,
        Confirm {
            title: "Discard this video clip?".to_owned(),
            text: "You did not add it to your message yet.".to_owned(),
            ok: "Discard".to_owned(),
            danger: true,
            run: std::rc::Rc::new(leave),
        },
    );
}

fn leave(s: &mut State, tx: &mut Tx) {
    if matches!(s.overlay, Some(Overlay::Film)) {
        overlay::close(s, tx);
    }
    if let Some(session) = s.composer.film.session.take() {
        tx.focus(super::key(&session.spot), false);
    }
}

/// Takes a video file in place of a clip.
fn choose(s: &mut State, tx: &mut Tx) {
    if let Some(session) = &s.composer.film.session {
        let spot = session.spot.clone();
        leave(s, tx);
        upload::pick(spot, tx);
    }
}

/// Moves the time on. Returns whether something visible changed.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    if s.composer.film.session.is_none() {
        return false;
    }
    if !overlay::is_open(s, |overlay| matches!(overlay, Overlay::Film)) {
        s.composer.film.session = None;
        return true;
    }
    let mut devices = huddle::devices(s);
    if let Some(fake) = &mut devices.fake {
        fake.voice = Voice::Mumble(140.0);
    }
    let Some(session) = &mut s.composer.film.session else {
        return false;
    };
    let mut ended = false;
    for news in session.news.try_iter() {
        match news {
            Filming::Runs(..) => {}
            Filming::Ended => ended = true,
            Filming::Missing => session.problem = Some("No cameras found".to_owned()),
            Filming::Failed(why) => session.problem = Some(why),
        }
    }
    let runs = matches!(session.stage, Stage::Runs(_));
    if session.problem.is_some() || ended && !runs {
        if !matches!(session.stage, Stage::Review(_)) {
            session.stage = Stage::Dark;
        }
        return true;
    }
    match &mut session.stage {
        Stage::Dark => return false,
        // The place shows new pictures by itself, after the first one.
        Stage::Ready(_) if session.place.size().is_some() => {
            return !std::mem::replace(&mut session.seen, true);
        }
        Stage::Ready(_) => {
            tx.wake_at(now + STEP);
            return false;
        }
        Stage::Count(_, until, left) if now < *until => *left = (*until - now).ceil() as u32,
        Stage::Count(..) => {
            if let Stage::Count(mut recorder, ..) =
                std::mem::replace(&mut session.stage, Stage::Dark)
            {
                recorder.mute(session.muted);
                recorder.start(devices);
                session.stage = Stage::Runs(recorder);
                tx.focus_when_shown("film-pause", false);
            }
        }
        Stage::Runs(recorder) => {
            if let Some(problem) = recorder.problem() {
                session.problem = Some(problem);
                session.stage = Stage::Dark;
                return true;
            }
            if ended || recorder.length().as_secs_f64() >= LIMIT {
                stop(s, tx);
                return true;
            }
            if recorder.paused() {
                return false;
            }
        }
        Stage::Review(review) => {
            let player = &review.player;
            if matches!(player.state(), PlayerState::Ended) && player.is_playing() {
                player.pause();
            }
            if !player.is_playing() && !player.is_seeking() {
                return false;
            }
        }
    }
    tx.wake_at(now + STEP);
    true
}

fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let space = matches!(&event.key, Key::Text(text) if text == " ");
    if space {
        match s.composer.film.session.as_ref().map(|it| &it.stage) {
            Some(Stage::Runs(_)) => pause(s, tx),
            Some(Stage::Review(_)) => play(s, tx),
            _ => return false,
        }
    }
    space
}

fn time(seconds: f64) -> String {
    format!("{}:{:02}", seconds as u32 / 60, seconds as u32 % 60)
}

/// A button without an edge, as in Slack's recorder.
fn flat(key: &str, icon: Icon, label: &str) -> El {
    row()
        .key(key.to_owned())
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .h(36.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .radius(8.0)
        .hover_fill(theme::hover())
        .child(icon.el(20.0, theme::muted()))
        .child(text(label).font(theme::BODY_BOLD).color(theme::muted()))
}

/// A round-cornered button over the picture.
fn over(key: &str, icon: Icon, label: &str) -> El {
    ui::icon_button(key.to_owned(), label, icon)
        .size(36.0, 36.0)
        .radius(8.0)
        .fill(theme::BLACK.alpha(0.8))
        .border(1.0, theme::white(0.3))
}

fn shroud() -> El {
    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .fill(theme::BLACK.alpha(0.7))
}

fn picture(s: &State, session: &Session, scale: f32) -> El {
    let [width, height] = PICTURE;
    let frame = el()
        .size(width, height)
        .radius(8.0)
        .clip_rounded(8.0)
        .fill(Color::BLACK);
    let film = |fit| session.place.el(width, height, scale, fit);
    let fit = if session.screen {
        SurfaceFit::Fit
    } else {
        SurfaceFit::Fill
    };
    let white = |words: String, font| text(words).font(font).color(theme::WHITE);
    match &session.stage {
        Stage::Dark => {
            let store = s.store();
            let me = store.user(&store.me);
            let what = match &session.problem {
                Some(why) => text(why.clone())
                    .role("status")
                    .font(theme::BODY)
                    .color(theme::muted())
                    .wrap(),
                None => ui::avatar(&s.pictures, me.map(|me| &**me), 116.0),
            };
            frame
                .fill(theme::surface())
                .px(40.0)
                .center()
                .child(what)
                .child(tools(session))
        }
        Stage::Ready(_) => {
            let waits = session.place.size().is_none().then(|| {
                let words = if session.screen {
                    "Choose what to share…"
                } else {
                    "Starting the camera…"
                };
                shroud().child(white(words.to_owned(), theme::LABEL_BOLD).role("status"))
            });
            frame.child(film(fit)).children(waits).child(tools(session))
        }
        Stage::Count(.., left) => {
            let words = format!("Recording begins in {left}…");
            frame
                .child(film(fit))
                .child(shroud().child(white(words, theme::HEADING).role("status")))
        }
        Stage::Runs(recorder) => frame.child(film(fit)).children(recorder.paused().then(|| {
            let line = |words: &str| white(words.to_owned(), theme::LABEL_BOLD);
            let lines = col()
                .items_center()
                .child(line("Press spacebar to"))
                .child(line("resume recording"));
            shroud().child(lines)
        })),
        Stage::Review(review) => {
            let failed = matches!(review.player.state(), PlayerState::Failed(_));
            let still = film(SurfaceFit::Fit);
            if failed {
                return frame.child(still);
            }
            frame.child(still).child(
                el().key("film-player")
                    .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .video(&review.player, SurfaceFit::Fit),
            )
        }
    }
}

/// The buttons over the picture before it records.
fn tools(session: &Session) -> El {
    let dark = matches!(session.stage, Stage::Dark) || session.screen;
    let (camera, action) = if dark {
        (Icon::VideoOff, "Turn camera on")
    } else {
        (Icon::Video, "Turn camera off")
    };
    let (sound, change) = if session.muted {
        (Icon::MicOff, "Unmute")
    } else {
        (Icon::Mic, "Mute")
    };
    row()
        .pin(Some(8.0), None, None, Some(8.0))
        .gap(8.0)
        .child(over("film-camera", camera, action).on_press(toggle_camera))
        .child(over("film-sound", sound, change).on_press(toggle_sound))
        .child(over("film-settings", Icon::Gear, "Settings").on_press(settings))
}

/// How far it is, over the edge of the footer.
fn bar(part: f64) -> El {
    row()
        .pin(Some(17.0), Some(-6.0), Some(17.0), None)
        .h(6.0)
        .radius(3.0)
        .clip_rounded(3.0)
        .fill(theme::white(1.0))
        .child(
            el().w_frac(part.clamp(0.0, 1.0) as f32)
                .h_full()
                .fill(theme::accent()),
        )
}

fn foot(session: &Session) -> El {
    let foot = row().w_full().h(BAND).px(24.0).gap(12.0).center_y();
    let edged = |foot: El| foot.border_sides([1.0, 0.0, 0.0, 0.0], theme::border());
    let clock = |now: f64, end: f64| {
        let words = format!("{} / {}", time(now), time(end));
        text(words).font(theme::BODY).color(theme::text())
    };
    let red = |label: &str| {
        let key = if label == "Record" {
            "film-record"
        } else {
            "film-stop"
        };
        ui::button(key, label, Look::Danger)
    };
    match &session.stage {
        Stage::Dark | Stage::Ready(_) => {
            let ready = matches!(session.stage, Stage::Ready(_)) && session.place.size().is_some();
            let record = if ready {
                red("Record").on_press(record)
            } else {
                ui::button("film-record", "Record", Look::Plain)
                    .border(0.0, theme::CLEAR)
                    .fill(theme::surface())
                    .opacity(0.6)
                    .disabled(true)
            };
            let screen = session.screen;
            let share = if screen {
                "Stop Sharing"
            } else {
                "Share Screen"
            };
            edged(foot)
                .child(flat("film-upload", Icon::CloudUp, "Upload Video").on_press(choose))
                .child(spacer())
                .child(
                    flat("film-screen", Icon::Screen, share)
                        .on_press(move |s: &mut State, tx: &mut Tx| again(s, !screen, tx)),
                )
                .child(record)
        }
        Stage::Count(..) => edged(foot).justify_end().child(red("Stop").on_press(stop)),
        Stage::Runs(recorder) => {
            let now = recorder.length().as_secs_f64();
            let (icon, label) = if recorder.paused() {
                (Icon::Run, "Resume")
            } else {
                (Icon::Pause, "Pause")
            };
            foot.child(bar(now / LIMIT))
                .child(clock(now, LIMIT))
                .child(spacer())
                .child(flat("film-pause", icon, label).on_press(pause))
                .child(red("Stop").on_press(stop))
        }
        Stage::Review(review) => {
            let now = review.target.unwrap_or_else(|| review.player.time());
            let now = now.min(review.length);
            let (icon, label) = if review.player.is_playing() {
                (Icon::Pause, "Pause")
            } else {
                (Icon::Run, "Play")
            };
            foot.child(
                bar(now / review.length.max(0.1))
                    .role("slider")
                    .label("Time")
                    .cursor(rune::Cursor::Pointer)
                    .on_drag(seek),
            )
            .child(
                ui::icon_button("film-play", label, icon)
                    .size(36.0, 36.0)
                    .on_press(play),
            )
            .child(clock(now, review.length))
            .child(spacer())
            .child(flat("film-save", Icon::CloudDown, "Download").on_press(download))
            .child(
                ui::button("film-done", "Done", Look::Primary)
                    .default_button()
                    .on_press(done),
            )
        }
    }
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let Some(session) = &s.composer.film.session else {
        return el();
    };
    let starts = matches!(session.stage, Stage::Dark | Stage::Ready(_));
    let paused = matches!(&session.stage, Stage::Runs(recorder) if recorder.paused());
    let over = paused || matches!(session.stage, Stage::Review(_));
    let screen = session.screen;
    let head = row()
        .w_full()
        .h(BAND)
        .pl(28.0)
        .pr(20.0)
        .gap(8.0)
        .center_y()
        .border_sides(
            [0.0, 0.0, if starts { 1.0 } else { 0.0 }, 0.0],
            theme::border(),
        )
        .children(starts.then(|| {
            text("Record video clip")
                .role("heading")
                .font(theme::HEADING)
                .color(theme::text())
        }))
        .child(spacer())
        .children(over.then(|| {
            flat("film-again", Icon::Retry, "Start Over")
                .on_press(move |s: &mut State, tx: &mut Tx| again(s, screen, tx))
        }))
        .child(
            ui::icon_button("dialog-close", "Close", Icon::Close)
                .size(36.0, 36.0)
                .on_press(close),
        );
    let window = ui::surface(col())
        .key("film")
        .role("dialog")
        .label("Record video clip")
        .modal_tx(true, close)
        .on_key(on_key)
        .size(SIZE[0], SIZE[1])
        .radius(8.0)
        .fill(theme::bg())
        .child(head)
        .child(
            el().w_full()
                .grow(1.0)
                .center()
                .child(picture(s, session, cx.env().scale)),
        )
        .child(foot(session));
    el().key("film-backdrop")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .fill(theme::scrim())
        .child(window)
}

#[cfg(test)]
pub fn ready(s: &State) -> bool {
    let session = s.composer.film.session.as_ref();
    session.is_some_and(|session| session.seen)
}

#[cfg(test)]
pub fn length(s: &State) -> Option<f64> {
    match &s.composer.film.session.as_ref()?.stage {
        Stage::Runs(recorder) => Some(recorder.length().as_secs_f64()),
        _ => None,
    }
}
