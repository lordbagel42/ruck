//! The videos of a huddle: where they show, which of them the call receives, and the user's own.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc;

use rune::native_surface::{
    ByteFrame, ColorGamut, ColorInfo, Format, Matrix, PlaneRecycler, Transfer,
};
use rune::{Align, El, LiveRev, NativeSurface, Side, SurfaceFit, Tx, Waker, el};
use taut_huddle::{
    Call, Command, Device, End, Event, Film, Filming, Input, Mixer, Picture, Pool, Scene, Show,
    Video, Watch,
};
use taut_slack::{Id, huddles};

use super::{Panel, scenery, stage};
use crate::icons::Icon;
use crate::menus::{self, Item};
use crate::overlay::{self, Overlay};
use crate::settings;
use crate::state::State;
use crate::theme;

/// A place in a window that shows one video. The threads of the call put their pictures in it, and
/// the window draws the newest one without asking the views.
pub struct Place {
    surface: NativeSurface,
    /// Changes with each picture. It wakes the windows that draw it, which the app's own waker
    /// does not do for a second window.
    beat: LiveRev,
    /// How many pixels wide it is. 0 while no view shows it.
    width: AtomicU32,
    /// Whether the last view drew it.
    drawn: AtomicBool,
    /// Nobody sees the window.
    hidden: Arc<AtomicBool>,
    /// The width and height of the last picture.
    size: AtomicU64,
    /// Whether the views must hear about a new shape.
    reshaped: AtomicBool,
    count: AtomicU64,
    /// Whether the window drew a picture. It first builds what draws videos, for up to 2 seconds.
    live: AtomicBool,
    waker: Option<Waker>,
}

impl Place {
    fn new(waker: Option<Waker>, hidden: &Arc<AtomicBool>) -> Arc<Self> {
        Arc::new(Self {
            surface: NativeSurface::new(),
            beat: LiveRev::new(),
            width: AtomicU32::new(0),
            drawn: AtomicBool::new(false),
            hidden: hidden.clone(),
            size: AtomicU64::new(0),
            reshaped: AtomicBool::new(false),
            count: AtomicU64::new(0),
            live: AtomicBool::new(false),
            waker,
        })
    }

    /// Turns the left side to the right, as a mirror does.
    pub fn mirror(&self, on: bool) {
        self.surface.set_mirrored(on);
    }

    /// The size of the video, once there is a picture.
    pub fn size(&self) -> Option<(f32, f32)> {
        let size = self.size.load(Relaxed);
        (size != 0).then_some(((size >> 32) as f32, size as u32 as f32))
    }

    /// Whether a view can count on the video to cover what is below it.
    pub fn is_live(&self) -> bool {
        self.live.load(Relaxed)
    }

    /// Whether the views must change since the last question.
    pub fn is_reshaped(&self) -> bool {
        self.reshaped.swap(false, Relaxed)
    }

    /// Shows the video in a box, and tells the call how sharp it must be.
    pub fn el(&self, width: f32, height: f32, scale: f32, fit: SurfaceFit) -> El {
        // A wide video that fills a square is larger than the square.
        let shape = self.size().map_or(1.0, |(w, h)| w / h);
        let wide = match fit {
            SurfaceFit::Fill => width.max(height * shape),
            _ => width.min(height * shape),
        };
        self.drawn.store(true, Relaxed);
        self.see((wide * scale) as u32);
        let beat = el()
            .size(1.0, 1.0)
            .shape_with_live(&self.beat, |_, _, shape| {
                shape.fill_svg("M0 0h1v1H0z", theme::alpha(theme::WHITE, 0.0))
            });
        el().size(width, height)
            .native_surface(&self.surface, fit)
            .child(beat.inert())
    }

    fn see(&self, width: u32) {
        let old = self.width.swap(width, Relaxed);
        // The call must hear when somebody starts or stops to look.
        if (old == 0) != (width == 0) {
            self.wake();
        }
    }

    fn wake(&self) {
        if let Some(waker) = &self.waker {
            waker();
        }
    }
}

struct Recycler(Pool);

impl PlaneRecycler for Recycler {
    fn recycle(&self, planes: [Vec<u8>; 2]) {
        self.0.give(planes);
    }
}

const COLOR: ColorInfo = ColorInfo {
    matrix: Matrix::Bt601,
    transfer: Transfer::Srgb,
    gamut: ColorGamut::Srgb,
};

impl Show for Place {
    fn width(&self) -> u32 {
        if self.hidden.load(Relaxed) {
            return 0;
        }
        self.width.load(Relaxed)
    }

    fn show(&self, picture: Picture) {
        let size = u64::from(picture.width) << 32 | u64::from(picture.height);
        let frame = ByteFrame::new(
            picture.width,
            picture.height,
            Format::Nv12Video,
            COLOR,
            picture.planes,
        );
        let id = self.count.fetch_add(1, Relaxed);
        let recycler = Arc::new(Recycler(picture.pool));
        // A picture that the window refuses is lost, and the next one comes soon.
        let _ = self.surface.push_bytes_with_recycler(frame, id, recycler);
        self.beat.bump();
        let old = self.size.swap(size, Relaxed);
        // Only the shape matters to the views.
        let shape = |size: u64| (size >> 32) as f32 / (size as u32).max(1) as f32;
        let first = !self.is_live() && self.surface.counts().1 > 0;
        if first {
            self.live.store(true, Relaxed);
        }
        if first || old == 0 || (shape(old) - shape(size)).abs() > 0.01 {
            self.reshaped.store(true, Relaxed);
            self.wake();
        }
    }
}

/// A video of somebody else.
pub struct Other {
    pub video: Video,
    pub user: Id,
    pub place: Arc<Place>,
}

/// A shared screen.
pub struct Share<'a> {
    /// None for the user's own.
    pub stream: Option<u32>,
    pub user: Id,
    pub place: &'a Arc<Place>,
}

impl Share<'_> {
    pub fn name(&self, s: &State) -> String {
        let store = s.store();
        let user = store.user(&self.user);
        user.map_or_else(String::new, |user| user.full_name().to_owned())
    }
}

/// The user's own camera or screen.
pub struct Own {
    pub place: Arc<Place>,
    /// A shared screen has a call of its own.
    call: Option<(Call, mpsc::Receiver<Event>)>,
}

#[derive(Default)]
pub struct Videos {
    pub others: Vec<Other>,
    pub camera: Option<Own>,
    pub screen: Option<Own>,
    /// The streams that the call sends us.
    watched: Vec<u32>,
    hidden: Arc<AtomicBool>,
    /// When to look again whether the window is hidden.
    look_at: f64,
    /// The pixels of a point in the window that shows the videos.
    pub scale: Cell<f32>,
}

impl Videos {
    /// The camera of a person.
    pub fn camera_of(&self, user: &str, me: &str) -> Option<&Arc<Place>> {
        if user == me {
            return self.camera.as_ref().map(|own| &own.place);
        }
        let mut others = self.others.iter();
        let found = others.find(|other| !other.video.screen && *other.user == *user);
        found.map(|other| &other.place)
    }

    /// How many videos have a picture.
    pub fn count_shown(&self) -> usize {
        self.places().filter(|place| place.size().is_some()).count()
    }

    #[cfg(test)]
    pub fn watches_nobody(&self) -> bool {
        self.watched.is_empty()
    }

    /// Every shared screen, the user's own last.
    pub fn shares(&self, me: &Id) -> Vec<Share<'_>> {
        let others = self.others.iter().filter(|other| other.video.screen);
        let others = others.map(|other| Share {
            stream: Some(other.video.stream),
            user: other.user.clone(),
            place: &other.place,
        });
        let own = self.screen.iter().map(|own| Share {
            stream: None,
            user: me.clone(),
            place: &own.place,
        });
        others.chain(own).collect()
    }

    /// Tells the places that this view did not draw that nobody sees them.
    pub fn sweep(&self) {
        for place in self.places() {
            if !place.drawn.swap(false, Relaxed) {
                place.see(0);
            }
        }
    }

    /// The videos of the others changed.
    fn arrange(&mut self, videos: Vec<Video>, waker: &Option<Waker>) {
        let mut old = std::mem::take(&mut self.others);
        for video in videos {
            let Some(user) = huddles::attendee_user(&video.user) else {
                continue;
            };
            // A new connection gives new numbers to the same videos.
            let same = old.iter().position(|other| {
                other.video.attendee == video.attendee && other.video.screen == video.screen
            });
            let place = match same {
                Some(at) => old.swap_remove(at).place,
                None => Place::new(waker.clone(), &self.hidden),
            };
            self.others.push(Other { video, user, place });
        }
    }

    fn places(&self) -> impl Iterator<Item = &Arc<Place>> {
        let own = self.camera.iter().chain(&self.screen).map(|own| &own.place);
        self.others.iter().map(|other| &other.place).chain(own)
    }

    /// Which videos to receive now, if that changed.
    fn wants(&mut self) -> Option<Vec<Watch>> {
        let hidden = self.hidden.load(Relaxed);
        let seen = self
            .others
            .iter()
            .filter(|other| !hidden && other.place.width.load(Relaxed) > 0);
        let watches: Vec<Watch> = seen
            .map(|other| Watch {
                stream: other.video.stream,
                on: other.place.clone(),
            })
            .collect();
        let streams: Vec<u32> = watches.iter().map(|watch| watch.stream).collect();
        if streams == self.watched {
            return None;
        }
        self.watched = streams;
        Some(watches)
    }
}

/// The made-up picture of the user.
pub const NO_CAMERA: &str = "No cameras found. Make sure your camera is connected and that you’ve \
    granted permission to share video with Ruck.";

pub const FORBIDDEN: &str = "macOS does not let Ruck use your camera. Turn on Ruck in System Settings, \
    under Privacy & Security, Camera.";
const UNHEARD: &str = "macOS does not let Ruck use your microphone. Turn on Ruck in System Settings, \
    under Privacy & Security, Microphone.";

/// Says what macOS does not allow, with a button to that page of its settings.
fn forbidden(s: &mut State, text: &str, page: &'static str, tx: &mut Tx) {
    let open: overlay::Run = Rc::new(move |s, tx| {
        let url = format!("x-apple.systempreferences:com.apple.preference.security?{page}");
        // Rune opens no links of this kind.
        if std::process::Command::new("/usr/bin/open")
            .arg(url)
            .spawn()
            .is_err()
        {
            s.toast("The settings cannot be opened".to_owned(), tx);
        }
    });
    overlay::toast_with(s, text.to_owned(), Some(("Open settings", open)), tx);
}

/// Nobody hears the user, because macOS does not allow the microphone.
pub fn unheard(s: &mut State, tx: &mut Tx) {
    forbidden(s, UNHEARD, "Privacy_Microphone", tx);
}

/// What to do about a camera that does not start.
fn busy(why: &str) -> String {
    format!(
        "Your camera is unavailable. Try closing other apps that may be using it, or switching to \
         a different camera. ({why})"
    )
}

const FACE: Scene = Scene::Person([74, 98, 116]);

/// Whether to show made-up pictures in place of a camera and a screen.
fn pretends() -> bool {
    rune::is_headless() || cfg!(test) || std::env::var_os("TAUT_FAKE_VIDEO").is_some()
}

pub fn cameras() -> Vec<Device> {
    if pretends() {
        return vec![Device {
            id: "fake".into(),
            name: "Test camera".into(),
        }];
    }
    taut_huddle::cameras()
}

fn camera(s: &State, id: Option<String>, place: &Arc<Place>) -> Film {
    camera_film(s, id, Some(place.clone()))
}

fn camera_film(s: &State, id: Option<String>, preview: Option<Arc<dyn Show>>) -> Film {
    let input = match pretends() {
        true => Input::Fake(FACE),
        false => Input::Camera(id),
    };
    let mut film = Film::new(input, preview);
    film.scenery = scenery::current(s);
    film
}

fn share(id: Option<String>, preview: Option<Arc<dyn Show>>) -> Film {
    let input = match pretends() {
        true => Input::Fake(Scene::Screen),
        false => Input::Screen(id),
    };
    Film::new(input, preview)
}

/// The place and the film of a clip. The mixer decides what it shows, and `shows` tells whether a
/// screen is in it.
pub fn own_film(s: &State, shows: Arc<AtomicBool>) -> (Arc<Place>, Mixer, Film) {
    let place = Place::new(s.waker.clone(), &Arc::default());
    place.mirror(true);
    let seen = place.clone();
    let mixer = Mixer::new(move |screen| {
        shows.store(screen, Relaxed);
        // The user looks in a mirror, but must read the screen.
        seen.mirror(!screen);
        seen.wake();
    });
    let mut film = Film::new(Input::Mix(mixer.clone()), Some(place.clone()));
    // A screen has small letters.
    film.kbps = 2000;
    (place, mixer, film)
}

/// The chosen camera for the mixer of a clip.
pub fn own_camera(s: &State) -> Film {
    camera_film(s, s.prefs.camera.clone(), None)
}

/// A screen for the mixer of a clip.
pub fn own_screen(id: Option<String>) -> Film {
    share(id, None)
}

/// The screens to choose from. There are none where the system asks the user.
pub fn known_screens(s: &State) -> Vec<Device> {
    let known = s.huddle.devices.lock();
    known.map_or_else(|_| Vec::new(), |known| known.screens.clone())
}

pub fn toggle_camera(s: &mut State, tx: &mut Tx) {
    let on = s.huddle.live.as_ref();
    match on.is_some_and(|live| live.videos.camera.is_some()) {
        true => stop_camera(s),
        false => start_camera(s, tx),
    }
}

fn stop_camera(s: &mut State) {
    if let Some(live) = &mut s.huddle.live {
        live.videos.camera = None;
        live.send(Command::Film(None));
    }
}

fn start_camera(s: &mut State, tx: &mut Tx) {
    if let Some(live) = &mut s.huddle.live
        && live.audio_only
    {
        live.had_camera = false;
        super::health::set_audio_only(s, false, tx);
    }
    let Some(live) = &s.huddle.live else { return };
    let place = Place::new(s.waker.clone(), &live.videos.hidden);
    place.mirror(true);
    let film = camera(s, s.prefs.camera.clone(), &place);
    if let Some(live) = &mut s.huddle.live {
        live.send(Command::Film(Some(film)));
        live.videos.camera = Some(Own { place, call: None });
    }
}

/// The user's camera before the others see it.
pub struct Preview {
    pub place: Arc<Place>,
    pub camera: Option<String>,
    /// Why there are no pictures.
    news: mpsc::Receiver<String>,
    pub problem: Option<String>,
    _film: Option<taut_huddle::Preview>,
}

/// Shows a camera to the user alone. None is the one that the system uses.
pub fn look_at(s: &mut State, id: Option<String>) {
    // Two films cannot always use one camera.
    s.huddle.preview = None;
    let place = Place::new(s.waker.clone(), &Arc::default());
    place.mirror(true);
    let (sender, news) = mpsc::channel();
    let waker = s.waker.clone();
    let film = camera(s, id.clone(), &place);
    let film = taut_huddle::preview(film, move |event| {
        let problem = match event {
            Filming::Missing => Some(NO_CAMERA.to_owned()),
            Filming::Forbidden => Some(FORBIDDEN.to_owned()),
            Filming::Failed(why) => Some(busy(&why)),
            Filming::Runs(..) | Filming::Ended => None,
        };
        if let Some(problem) = problem {
            let _ = sender.send(problem);
            if let Some(waker) = &waker {
                waker();
            }
        }
    });
    let problem = film.as_ref().err().map(ToString::to_string);
    s.huddle.preview = Some(Preview {
        place,
        camera: id,
        news,
        problem,
        _film: film.ok(),
    });
}

/// Shows a camera to everyone, and uses it from now on.
pub fn use_camera(s: &mut State, id: Option<String>, tx: &mut Tx) {
    s.prefs.camera = id;
    start_camera(s, tx);
}

pub fn toggle_screen(s: &mut State, tx: &mut Tx) {
    // The call of the share ends with it.
    let Some(live) = &mut s.huddle.live else {
        return;
    };
    if live.videos.screen.take().is_some() {
        return;
    }
    let screens = known_screens(s);
    if pretends() || screens.len() < 2 {
        return share_screen(s, None, tx);
    }
    let rows = screens.into_iter().map(|screen| {
        let share = move |s: &mut State, tx: &mut Tx| {
            share_screen(s, Some(screen.id.clone()), tx);
        };
        Item::new(screen.name, Icon::Screen, share).into()
    });
    menus::show(s, rows.collect(), [0.0; 2], tx);
    menus::beside(s, "huddle-share", Side::Top, Align::Center);
}

fn share_screen(s: &mut State, screen: Option<String>, tx: &mut Tx) {
    let Some(live) = &s.huddle.live else {
        return;
    };
    let Some(credentials) = live.credentials.clone() else {
        return s.toast("The huddle is not connected yet".to_owned(), tx);
    };
    let place = Place::new(s.waker.clone(), &live.videos.hidden);
    let film = share(screen, Some(place.clone()));
    let (sender, events) = mpsc::channel();
    let waker = s.waker.clone();
    let call = taut_huddle::share(&credentials, film, move |event| {
        // The share can be over before its call hears it.
        let _ = sender.send(event);
        if let Some(waker) = &waker {
            waker();
        }
    });
    match call {
        Ok(call) => {
            if let Some(live) = &mut s.huddle.live {
                let call = Some((call, events));
                live.videos.screen = Some(Own { place, call });
                super::drawing::offer(live);
            }
        }
        Err(error) => s.toast(format!("Could not share your screen. {error}"), tx),
    }
}

/// The videos of the others changed.
pub fn came(s: &mut State, videos: Vec<Video>) {
    let waker = s.waker.clone();
    if let Some(live) = &mut s.huddle.live {
        live.videos.arrange(videos, &waker);
    }
}

/// The user's own camera started or stopped.
pub fn filmed(s: &mut State, news: Filming, tx: &mut Tx) {
    let Some(live) = &mut s.huddle.live else {
        return;
    };
    match news {
        Filming::Runs(..) => {}
        Filming::Ended => live.videos.camera = None,
        Filming::Missing => {
            live.videos.camera = None;
            s.toast(NO_CAMERA.to_owned(), tx);
        }
        Filming::Forbidden => {
            live.videos.camera = None;
            forbidden(s, FORBIDDEN, "Privacy_Camera", tx);
        }
        Filming::Failed(why) => {
            live.videos.camera = None;
            s.toast(busy(&why), tx);
        }
    }
}

/// Follows the camera that only the user sees, until nothing shows it.
pub fn tick_preview(s: &mut State) -> bool {
    let Some(preview) = &mut s.huddle.preview else {
        return false;
    };
    let why = preview.news.try_recv();
    let changed = why.is_ok() | preview.place.is_reshaped();
    preview.problem = why.ok().or(preview.problem.take());
    let shows =
        |overlay: &Overlay| matches!(overlay, Overlay::Huddle(Panel::Camera | Panel::Scenery));
    if !overlay::is_open(s, shows) && !settings::shows_devices(s) && s.huddle.lobby.is_none() {
        s.huddle.preview = None;
    }
    changed
}

impl super::Ui {
    /// The camera that the user looks at. There is none when no camera runs for the user alone.
    pub fn looks_at(&self) -> Option<Option<&String>> {
        Some(self.preview.as_ref()?.camera.as_ref())
    }

    pub fn look_away(&mut self) {
        self.preview = None;
    }

    /// The user's own camera, or why it does not show.
    pub fn own_view(
        &self,
        width: f32,
        height: f32,
        scale: f32,
        fit: SurfaceFit,
    ) -> Result<El, &str> {
        match &self.preview {
            Some(preview) => match &preview.problem {
                Some(why) => Err(why),
                None => Ok(preview.place.el(width, height, scale, fit)),
            },
            None => Err(""),
        }
    }
}

/// The camera and the screen for the test of the devices.
pub fn test_films(s: &State) -> (Input, Input) {
    let camera = camera_film(s, s.prefs.camera.clone(), None).input;
    (camera, share(None, None).input)
}

/// Does what is due. Returns whether anything changed.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let mut changed = share_events(s, tx);
    let poses = s.huddle.poses || cfg!(test);
    let window = s.huddle.window.clone();
    let me = s.store().me.clone();
    let Some(live) = &mut s.huddle.live else {
        return changed;
    };
    let videos = &mut live.videos;
    if !videos.others.is_empty() || videos.camera.is_some() || videos.screen.is_some() {
        if videos.look_at <= now {
            videos.look_at = now + 1.0;
            let seen = window.is_some_and(|window| {
                !window.is_closed() && !window.is_minimized().unwrap_or(false)
            });
            videos.hidden.store(!seen && !poses, Relaxed);
        }
        tx.wake_at(videos.look_at);
    }
    for place in videos.places() {
        changed |= place.is_reshaped();
    }
    if let Some(watches) = videos.wants() {
        live.send(Command::Watch(watches));
    }
    stage::tidy(live, &me, tx);
    changed
}

fn share_events(s: &mut State, tx: &mut Tx) -> bool {
    let live = s.huddle.live.as_ref();
    let own = live.and_then(|live| live.videos.screen.as_ref()?.call.as_ref());
    let events: Vec<Event> = own.map_or_else(Vec::new, |(_, events)| events.try_iter().collect());
    let mut changed = false;
    for event in events {
        let why = match event {
            Event::Film(Filming::Failed(why)) | Event::Ended(End::Failed(why)) => Some(why),
            Event::Film(Filming::Ended) | Event::Ended(_) => None,
            _ => continue,
        };
        if let Some(live) = &mut s.huddle.live {
            live.videos.screen = None;
        }
        changed = true;
        if let Some(why) = why {
            s.toast(format!("Could not share your screen. {why}"), tx);
            break;
        }
    }
    changed
}
