//! Opens a new build without a gap. This window saves everything, stops its work and glimmers while
//! the new build starts beside it. When the new one has drawn its window, this one leaves.
//!
//! The new window first shows a picture of the old one under the same light. It takes that away when
//! its own page is complete, so that the user does not see the page load.
//!
//! From the start of a handover the files belong to the new build, so the old process no longer
//! writes any, and it no longer takes input. If the new build does not show itself, Ruck restarts.

use std::ffi::OsString;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use ruck_slack::otel;
use rune::{Cx, El, FramePixels, Pixels, SurfaceFit, Tween, Tx, WindowEvent, el};

use ruck_slack::store::{Load, Timeline};

use crate::simple;
use crate::state::{Page, Pane, State};
use crate::{channel_tabs, composer, downloads, feedback, theme, update};

/// Rune puts a file in the folder with this name when the first frame of a process shows.
pub const READY: &str = "RUNE_READY_DIR";
/// Rune then waits for the end of this process.
const AFTER: &str = "RUNE_RELAUNCH_AFTER";
/// With this, Rune opens its first window without the focus.
const INACTIVE: &str = "RUNE_OPEN_INACTIVE=1";
/// A start takes about a second.
const LIMIT: f64 = 12.0;
/// How often to look for that file.
const LOOK: f64 = 0.015;
/// How long the light takes from one corner to the other, in milliseconds.
const SWEEP: i64 = 1100;
/// The name of the picture of the old window, beside the folder of [`READY`].
const PICTURE: &str = "window";
/// The new window waits so long for the page to be complete, in seconds.
const PATIENCE: f64 = 4.0;
/// The page is complete when nothing loads for so long, in seconds.
const CALM: f64 = 0.15;
const FADE: f64 = 0.15;
/// An update opens by itself when the user did nothing here for so long, in seconds.
const REST: f64 = 10.0;
/// After so long nobody reads or writes any more, in seconds.
const AWAY: f64 = 300.0;
/// How often to look again while something holds the update back, in seconds.
const AGAIN: f64 = 5.0;

pub struct Handover {
    /// None in a scene, which starts nothing.
    next: Option<Next>,
    light: Light,
    /// The window as it was when the update began, under the light. Until it arrives the cover
    /// shows nothing, so what the user sees does not change and the picture is of that too.
    picture: Option<Picture>,
    /// A scene that starts no other window shows the light from the start.
    glow: bool,
}

/// The window as it was drawn, in its own points.
struct Picture {
    pixels: Pixels,
    size: (f32, f32),
}

impl Picture {
    fn of(shot: &FramePixels, zoom: f32) -> Self {
        let scale = shot.scale * zoom;
        let size = (shot.width as f32 / scale, shot.height as f32 / scale);
        let pixels = Pixels::from_shared(shot.width, shot.height, shot.rgba.clone());
        Self { pixels, size }
    }
}

/// Draws a picture of a window at its top left, in the size it has in points.
fn picture(pixels: &Pixels, size: (f32, f32)) -> El {
    el().inert()
        .key("handover-picture")
        .pin(Some(0.0), Some(0.0), None, None)
        .size(size.0, size.1)
        .pixels_fit(pixels, SurfaceFit::Fit)
}

struct Next {
    /// The program. After the update the system no longer knows this from the process.
    exe: PathBuf,
    /// Only this user can read what is in it.
    folder: PathBuf,
    child: Child,
    until: f64,
}

struct Light {
    /// The side of the square that has the light on its diagonal.
    side: f32,
    offset: Tween<[f32; 2]>,
}

/// What lies over a new window until its page is complete.
pub struct Arrival {
    /// The old window, and its size in points at the zoom of the page.
    picture: Pixels,
    size: (f32, f32),
    light: Light,
    /// When the light started, in Unix milliseconds.
    began: i64,
    until: Option<f64>,
    calm: Option<f64>,
    /// The end of the last motion, and its value.
    fade: Option<(f64, Tween<f32>)>,
    /// The picture is gone, and the light finishes its sweep over the new page.
    gone: bool,
}

impl Light {
    /// The rest of its way, for a light that started `age` milliseconds ago.
    fn new(window: (f32, f32), age: i64) -> Self {
        let side = window.0 + window.1;
        // Just outside of the window at both ends.
        let far = side * 0.4;
        let left = SWEEP - age.clamp(0, SWEEP);
        let at = far - 2.0 * far * left as f32 / SWEEP as f32;
        let time = Duration::from_millis(left.max(1) as u64);
        Self {
            side,
            offset: Tween::linear([at; 2], [far; 2], time),
        }
    }

    fn view(&self, window: (f32, f32)) -> El {
        let shine = |strength: f32| match theme::is_light() {
            true => theme::alpha(theme::hex(0x1d_9b_d1), strength * 0.22),
            false => theme::white(strength * 0.2),
        };
        let stops = [
            (0.38, shine(0.0)),
            (0.46, shine(0.45)),
            (0.5, shine(1.0)),
            (0.54, shine(0.45)),
            (0.62, shine(0.0)),
        ];
        let (x, y) = ((window.0 - self.side) / 2.0, (window.1 - self.side) / 2.0);
        el().inert()
            .key("handover-light")
            .pin(Some(x), Some(y), None, None)
            .size(self.side, self.side)
            .linear_gradient(std::f32::consts::FRAC_PI_4 * 3.0, stops)
            .live_offset(&self.offset)
    }
}

/// Starts the build that waits. Returns false where a restart has to do.
pub fn begin(s: &mut State, tx: &mut Tx) -> bool {
    if s.handover.is_some() {
        return true;
    }
    if !cfg!(unix) || !s.update_ready || rune::is_headless() {
        return false;
    }
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let folder = std::env::temp_dir().join(format!("ruck-handover-{}", std::process::id()));
    fs::remove_dir_all(&folder).ok();
    let ready = folder.join("ready");
    if private(&folder)
        .and_then(|()| fs::create_dir(&ready))
        .is_err()
    {
        return false;
    }
    // The new build reads these files at once.
    s.quit();
    rune::release_instance();
    s.desktop.release_tray();
    // The new build takes its place first, so that the process started here is it, without a
    // second start to put it in place.
    let exe = update::prepare_handover().unwrap_or(exe);
    let zoom = simple::zoom(s);
    match start(&exe, READY, ready.into()) {
        Ok(child) => {
            let until = tx.clock() + LIMIT;
            let began = tx.unix_ms();
            let picture = folder.join(PICTURE);
            tx.capture_frame(move |s: &mut State, shot, _| {
                let Ok(shot) = shot else {
                    return;
                };
                // Without it the user sees the page load, and nothing else is wrong.
                keep(&picture, began, &shot).ok();
                if let Some(it) = &mut s.handover {
                    it.picture = Some(Picture::of(&shot, zoom));
                }
            });
            let next = Next {
                exe,
                folder,
                child,
                until,
            };
            freeze(s, Some(next), tx);
            true
        }
        Err(error) => {
            tell(&error.to_string());
            fs::remove_dir_all(&folder).ok();
            false
        }
    }
}

/// Notes that the user is here, from each raw event of the window. Rune gives no input to what
/// lies beside a dialog, so the handlers of the page hear nothing while one is open.
pub fn touch(s: &mut State, event: &WindowEvent, tx: &mut Tx) -> bool {
    match event {
        WindowEvent::Key(_)
        | WindowEvent::Ime(_)
        | WindowEvent::PointerMoved { .. }
        | WindowEvent::PointerButton { .. }
        | WindowEvent::Wheel { .. }
        | WindowEvent::Touch { .. }
        | WindowEvent::PinchGesture { .. }
        | WindowEvent::RotationGesture { .. }
        | WindowEvent::DoubleTapGesture { .. } => s.touched = tx.clock(),
        _ => {}
    }
    false
}

pub fn watches_idle(s: &State) -> bool {
    s.update_ready && s.prefs.restart_when_idle
}

/// Opens an update when the user rests, unless they would lose something or notice more than the
/// light.
pub fn watch(s: &mut State, now: f64, tx: &mut Tx) {
    if !watches_idle(s) || s.handover.is_some() || s.arrival.is_some() {
        return;
    }
    let rested = now - s.touched;
    if rested < REST {
        return tx.wake_at(s.touched + REST);
    }
    // A window that nobody sees would come to the front. One in full screen has a virtual desktop of
    // its own on a Mac, so the user would see that one go and another one come.
    let seen = s.window_focused || ruck_banner::is_seen();
    if seen
        && !s.full_screen.get()
        && !is_busy(s)
        && (keeps_place(s) || rested >= AWAY)
        && begin(s, tx)
    {
        return;
    }
    // Each poll must ask for the same moment.
    tx.wake_at(((now / AGAIN).floor() + 1.0) * AGAIN);
}

/// Whether a new process would end or lose something.
fn is_busy(s: &State) -> bool {
    s.overlay.is_some()
        || s.engine.is_none()
        || s.link.offline
        || s.sign_in.open
        || s.sign_in.waits()
        || s.prefs.links_borrowed.is_some()
        || s.huddle.live.is_some()
        || s.huddle.window.is_some()
        || !s.split.is_empty()
        || !s.windows.is_empty()
        || matches!(s.page, Page::Compose | Page::Workflow(_))
        || !s.asks.then.is_empty()
        || feedback::is_open(s)
        || composer::is_busy(s)
        || downloads::is_busy(s)
        || s.messages.media.has_player()
}

/// Whether the user can go on in the new window as in this one. It opens each conversation at its
/// end and every other page at its start, and keys that come during the change are lost.
fn keeps_place(s: &State) -> bool {
    let page = matches!(&s.page, Page::Channel(id)
        if s.draw(false, || channel_tabs::here(s, id)) == channel_tabs::Tab::default());
    let pane = matches!(s.pane, None | Some(Pane::Thread { .. } | Pane::Profile(_)));
    page && pane && s.messages.is_at_end() && !composer::is_writing(s)
}

/// Makes a folder that no other user can look into.
fn private(folder: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(folder)
}

/// Writes the picture for the new build, which can look for it at any time.
fn keep(path: &Path, began: i64, shot: &FramePixels) -> io::Result<()> {
    let part = path.with_extension("part");
    let mut file = fs::File::create(&part)?;
    file.write_all(&began.to_le_bytes())?;
    file.write_all(&shot.width.to_le_bytes())?;
    file.write_all(&shot.height.to_le_bytes())?;
    file.write_all(&shot.scale.to_le_bytes())?;
    file.write_all(&shot.rgba)?;
    fs::rename(part, path)
}

/// The picture that the build before this one left, for the first frame.
pub fn arrive(zoom: f32) -> Option<Arrival> {
    let ready = PathBuf::from(std::env::var_os(READY)?);
    let path = ready.with_file_name(PICTURE);
    let bytes = wait(&path)?;
    let now = std::time::UNIX_EPOCH.elapsed().ok()?.as_millis();
    read(&bytes, i64::try_from(now).ok()?, zoom)
}

/// Reads the picture, waiting a moment for the old window to write it after it started this one.
fn wait(path: &Path) -> Option<Vec<u8>> {
    for turn in 0..40 {
        if let Ok(bytes) = fs::read(path) {
            return Some(bytes);
        }
        if turn + 1 < 40 {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    None
}

fn read(bytes: &[u8], now: i64, zoom: f32) -> Option<Arrival> {
    let (began, rest) = bytes.split_first_chunk()?;
    let (width, rest) = rest.split_first_chunk()?;
    let (height, rest) = rest.split_first_chunk()?;
    let (scale, rgba) = rest.split_first_chunk()?;
    let began = i64::from_le_bytes(*began);
    let (width, height) = (u32::from_le_bytes(*width), u32::from_le_bytes(*height));
    let scale = f32::from_le_bytes(*scale);
    if rgba.len() as u64 != u64::from(width) * u64::from(height) * 4 {
        return None;
    }
    let scale = scale * zoom;
    let size = (width as f32 / scale, height as f32 / scale);
    Some(Arrival {
        picture: Pixels::from_shared(width, height, rgba.into()),
        size,
        light: Light::new(size, now - began),
        began,
        until: None,
        calm: None,
        fade: None,
        gone: false,
    })
}

/// Takes the picture away when the page under it is complete, and keeps the light until it has
/// swept the whole window. Returns whether anything changed.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let calm = s.store().booted
        && !s.store().is_wanting()
        && s.pictures.is_idle()
        && loaded(&s.store(), &s.page);
    let Some(it) = &mut s.arrival else {
        return false;
    };
    if it.gone {
        let left = it.began + SWEEP - tx.unix_ms();
        if left <= 0 {
            s.arrival = None;
            return true;
        }
        tx.wake_at(now + left as f64 / 1000.0 + 0.001);
        return false;
    }
    if let Some((end, _)) = it.fade {
        if now >= end {
            it.gone = true;
            let left = it.began + SWEEP - tx.unix_ms();
            if left <= 0 {
                s.arrival = None;
            } else {
                tx.wake_at(now + left as f64 / 1000.0 + 0.001);
            }
            return true;
        }
        tx.wake_at(end);
        return false;
    }
    let until = *it.until.get_or_insert(now + PATIENCE);
    it.calm = calm.then(|| it.calm.unwrap_or(now));
    let complete = it.calm.is_some_and(|since| now >= since + CALM);
    if now < until && !complete {
        tx.wake_at(now + LOOK);
        return false;
    }
    let fade = Tween::linear(1.0, 0.0, Duration::from_secs_f64(FADE));
    it.fade = Some((now + FADE, fade));
    tx.wake_at(now + FADE);
    true
}

/// Whether the page that the window opens has its messages already.
fn loaded(store: &ruck_slack::store::Store, page: &Page) -> bool {
    let ready = |timeline: Option<&Timeline>| timeline.is_none_or(|it| it.load == Load::Ready);
    match page {
        Page::Channel(channel) => ready(store.timeline(channel)),
        Page::Thread { channel, root } => ready(store.thread(channel, *root)),
        _ => true,
    }
}

/// Stops all work. The window stays as it is.
fn freeze(s: &mut State, next: Option<Next>, tx: &mut Tx) {
    s.engine = None;
    for side in &mut s.sides {
        side.engine = None;
    }
    s.handover = Some(Handover {
        next,
        light: Light::new(s.window.get(), 0),
        picture: None,
        glow: false,
    });
    tx.blur();
    tx.wake_at(tx.clock() + LOOK);
}

/// Shows what the user sees, without a new build.
pub fn scene(s: &mut State, tx: &mut Tx) {
    // Nothing has drawn yet.
    if s.window.get() == (0.0, 0.0) {
        s.window.set((1280.0, 800.0));
    }
    freeze(s, None, tx);
    if let Some(it) = &mut s.handover {
        it.glow = true;
    }
}

/// Starts the replacement without activating it, so macOS keeps the current Space.
fn start(exe: &Path, name: &str, value: OsString) -> io::Result<Child> {
    let args = std::env::args_os().skip(1);
    let args = args.filter(|arg| !update::is_for_one_start(arg));
    let bundle = exe.ancestors().nth(3).filter(|_| cfg!(target_os = "macos"));
    let mut command = match bundle {
        // The system must know the new process as an app of its own.
        Some(bundle) => {
            let mut open = Command::new("/usr/bin/open");
            let mut set = OsString::from(format!("{name}="));
            set.push(&value);
            open.args(["-n", "--env"]).arg(set);
            // Never activate the replacement while the old window still owns the current Space.
            // macOS can otherwise switch to the Space where it last saw this application.
            open.args(["-g", "--env", INACTIVE]);
            open.arg(bundle);
            open.arg("--args").args(args);
            open
        }
        None => {
            let mut program = Command::new(exe);
            program.args(args).env_remove(AFTER).env_remove(READY);
            program.env(name, value);
            program
        }
    };
    let quiet = command.stdin(Stdio::null()).stdout(Stdio::null());
    quiet.spawn()
}

/// Runs in place of all other work of the app.
pub fn poll(s: &mut State, now: f64, tx: &mut Tx) {
    let Some(it) = &mut s.handover else {
        return;
    };
    let Some(next) = &mut it.next else {
        return;
    };
    let shown =
        fs::read_dir(next.folder.join("ready")).is_ok_and(|mut files| files.next().is_some());
    if shown {
        otel::event("handover", |_| {});
        fs::remove_dir_all(&next.folder).ok();
        it.next = None;
        return tx.quit();
    }
    // On a Mac this is only the program that opens the app.
    let ended = match next.child.try_wait() {
        Ok(Some(status)) => !cfg!(target_os = "macos") || !status.success(),
        Ok(None) => false,
        Err(_) => true,
    };
    if !ended && now < next.until {
        return tx.wake_at(now + LOOK);
    }
    tell(if ended { "it ended" } else { "it is late" });
    fs::remove_dir_all(&next.folder).ok();
    next.child.kill().ok();
    next.child.wait().ok();
    let exe = next.exe.clone();
    it.next = None;
    if cfg!(target_os = "macos") {
        return tx.relaunch();
    }
    if let Err(error) = start(&exe, AFTER, std::process::id().to_string().into()) {
        eprintln!("ruck: cannot start again: {error}");
    }
    tx.quit();
}

fn tell(why: &str) {
    otel::event("handover", |span| {
        span.fail(why);
    });
    eprintln!("ruck: the new build does not show itself: {why}");
}

/// Lies over a window and takes its input. One light runs over it from the corner at the top left.
pub fn view(s: &State, cx: &Cx<State>) -> Option<El> {
    let window = cx.window_size();
    let cover = el()
        .key("handover")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .clip_rounded(0.0);
    if let Some(it) = &s.handover {
        let cover = cover.label("Ruck updates").hit();
        if let Some(shot) = &it.picture {
            let picture = picture(&shot.pixels, shot.size);
            return Some(cover.child(picture).child(it.light.view(window)));
        }
        if !it.glow {
            return Some(cover);
        }
        return Some(cover.child(it.light.view(window)));
    }
    let it = s.arrival.as_ref().filter(|_| !s.in_window())?;
    if it.gone {
        return Some(cover.child(it.light.view(window)).inert());
    }
    let shot = picture(&it.picture, it.size);
    Some(match &it.fade {
        Some((_, fade)) => cover
            .child(shot.live_opacity(fade))
            .child(it.light.view(window))
            .inert(),
        None => cover
            .label("Ruck updates")
            .hit()
            .child(shot)
            .child(it.light.view(window)),
    })
}

#[cfg(test)]
mod tests {
    use super::WindowEvent;
    use crate::testing::Window;

    #[test]
    fn a_window_that_leaves_shows_the_same_and_takes_no_input() {
        let mut window = Window::new();
        window.loaded();
        window.click("composer");
        let texts = |window: &Window| -> Vec<String> {
            let elements = window.rt.elements().into_iter();
            elements.filter_map(|it| it.text).collect()
        };
        let before = texts(&window);
        window.run(super::scene);
        window.frame();
        window.write("too late");
        window.press_with(
            rune::Key::Command('k'),
            rune::Mods {
                cmd: true,
                ..rune::Mods::NONE
            },
        );
        window.frame();
        assert_eq!(texts(&window), before);
        assert!(window.rt.state.overlay.is_none());
    }

    #[test]
    fn a_new_window_hides_its_page_until_it_is_complete() {
        let mut window = Window::new();
        let path = std::env::temp_dir().join(format!("ruck-picture-{}", std::process::id()));
        let shot = rune::FramePixels {
            width: 4,
            height: 2,
            scale: 2.0,
            rgba: [7, 8, 9, 255].repeat(8).into(),
        };
        super::keep(&path, 1_000, &shot).expect("a file");
        let bytes = std::fs::read(&path).expect("the picture");
        std::fs::remove_file(&path).ok();
        assert!(super::read(&bytes[..bytes.len() - 1], 1_000, 1.0).is_none());
        let zoomed = super::read(&bytes, 1_500, 2.0).expect("a picture");
        assert_eq!(zoomed.size, (1.0, 0.5), "it has the size of the window");
        let arrival = super::read(&bytes, 1_500, 1.0).expect("a picture");
        assert_eq!(arrival.size, (2.0, 1.0));
        window.run(|s, _| s.arrival = Some(arrival));
        let covered = |window: &Window| {
            window
                .rt
                .elements()
                .iter()
                .any(|it| it.key.as_deref() == Some("handover"))
        };
        assert!(covered(&window));
        window.loaded();
        window.until("the picture goes", |s| s.arrival.is_none());
        window.frame();
        assert!(!covered(&window));
    }

    #[test]
    fn the_light_runs_over_the_window_as_it_was() {
        let mut window = Window::new();
        window.loaded();
        let has = |window: &Window, key: &str| {
            let elements = window.rt.elements();
            elements.iter().any(|it| it.key.as_deref() == Some(key))
        };
        window.run(super::scene);
        // A scene glows without a picture. A handover waits for the picture first, so that the
        // frame it captures is the window as it was.
        window.run(|s, _| {
            let it = s.handover.as_mut().expect("a handover");
            it.glow = false;
        });
        window.frame();
        assert!(!has(&window, "handover-light"));
        assert!(!has(&window, "handover-picture"));
        let shot = rune::FramePixels {
            width: 16,
            height: 10,
            scale: 1.0,
            rgba: [7, 8, 9, 255].repeat(160).into(),
        };
        window.run(|s, _| {
            let zoom = crate::simple::zoom(s);
            let it = s.handover.as_mut().expect("a handover");
            it.picture = Some(super::Picture::of(&shot, zoom));
        });
        window.frame();
        assert!(has(&window, "handover-picture"));
        assert!(has(&window, "handover-light"));
    }

    #[test]
    fn the_light_finishes_over_the_new_page() {
        let mut window = Window::new();
        window.loaded();
        window.run(|s, tx| {
            let now = tx.clock();
            let size = (2.0, 1.0);
            s.arrival = Some(super::Arrival {
                picture: super::Pixels::from_shared(4, 2, [7u8, 8, 9, 255].repeat(8).into()),
                size,
                light: super::Light::new(size, 0),
                began: tx.unix_ms(),
                until: None,
                calm: None,
                fade: None,
                gone: false,
            });
            // The picture waits its patience, then fades, while the light still sweeps.
            super::tick(s, now, tx);
            super::tick(s, now + super::PATIENCE + 0.1, tx);
            super::tick(s, now + super::PATIENCE + 0.3, tx);
            let it = s.arrival.as_ref().expect("the light goes on");
            assert!(it.gone);
        });
        let keys = |window: &Window, key: &str| {
            let elements = window.rt.elements();
            elements.iter().any(|it| it.key.as_deref() == Some(key))
        };
        assert!(keys(&window, "handover-light"), "the sweep goes on");
        assert!(!keys(&window, "handover-picture"));
    }

    #[test]
    fn a_new_window_waits_for_the_picture() {
        let path = std::env::temp_dir().join(format!("ruck-wait-{}", std::process::id()));
        std::fs::remove_file(&path).ok();
        let writing = path.clone();
        let thread = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(30));
            std::fs::write(&writing, b"a picture").unwrap();
        });
        assert_eq!(super::wait(&path).as_deref(), Some(&b"a picture"[..]));
        thread.join().unwrap();
        std::fs::remove_file(&path).ok();
    }

    #[test]
    fn input_inside_a_dialog_counts_as_activity() {
        let mut window = Window::new();
        window.loaded();
        window.run(|s, tx| {
            crate::settings::open(s, "Ruck");
            assert!(super::is_busy(s));
            s.touched = 0.0;
            let click = WindowEvent::PointerButton {
                button: rune::PointerButton::Primary,
                pressed: true,
                position: Some((300.0, 200.0)),
                mods: rune::Mods::NONE,
            };
            assert!(!super::touch(s, &click, tx));
            assert_eq!(s.touched, tx.clock());
            let moved = WindowEvent::PointerMoved {
                x: 310.0,
                y: 210.0,
                physical_x: 620.0,
                physical_y: 420.0,
                mods: rune::Mods::NONE,
            };
            assert!(!super::touch(s, &moved, tx));
            assert_eq!(s.touched, tx.clock());
            // What the system does is not the user.
            s.touched = 0.0;
            assert!(!super::touch(
                s,
                &WindowEvent::ModifiersChanged(rune::Mods::NONE),
                tx
            ));
            assert_eq!(s.touched, 0.0);
        });
    }

    #[test]
    fn an_update_waits_until_nothing_can_be_lost() {
        let mut window = Window::new();
        window.loaded();
        window.until("the messages are here", |s| s.messages.is_at_end());
        window.until("nothing loads", |s| !super::is_busy(s));
        assert!(super::keeps_place(&window.rt.state));
        window.write("half a thought");
        assert!(super::is_busy(&window.rt.state));
        window.until("Slack has the draft", |s| !super::is_busy(s));
        assert!(!super::keeps_place(&window.rt.state));
    }
}
