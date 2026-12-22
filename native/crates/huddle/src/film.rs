//! Our own video: a camera or a screen, and the thread that encodes its pictures.

use std::{
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};

use fast_image_resize::{
    PixelType, ResizeAlg, ResizeOptions, Resizer,
    images::{Image, ImageRef},
};

use crate::{
    codec::{self, Encoder, Error, Goal},
    effect::{Backdrop, Effect, Scenery},
    fake::Scene,
    picture::{Frame, Pool, Show, fit},
};

/// Where a video comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    /// A camera by its ID, or the first one.
    Camera(Option<String>),
    /// A screen by its ID, or the first one. On Linux the system asks the user for a screen or a
    /// window.
    Screen(Option<String>),
    /// A made-up picture that moves, for tests and for machines without a camera.
    Fake(Scene),
}

/// A video to send.
#[derive(Clone)]
pub struct Film {
    pub input: Input,
    /// The largest size to send. A larger picture shrinks.
    pub most: (usize, usize),
    pub fps: u32,
    pub kbps: u32,
    /// Shows our own video.
    pub preview: Option<Arc<dyn Show>>,
    /// What shows behind the person in front of a camera.
    pub scenery: Scenery,
}

impl Film {
    /// A video with the numbers that fit its kind: a screen needs sharp text, a face needs motion.
    pub fn new(input: Input, preview: Option<Arc<dyn Show>>) -> Self {
        let screen = matches!(input, Input::Screen(_) | Input::Fake(Scene::Screen));
        Self {
            input,
            most: if screen { (1920, 1080) } else { (1280, 720) },
            fps: if screen { 15 } else { 30 },
            kbps: if screen { 2500 } else { 1500 },
            preview,
            scenery: Scenery::default(),
        }
    }

    pub fn is_screen(&self) -> bool {
        matches!(self.input, Input::Screen(_) | Input::Fake(Scene::Screen))
    }

    /// The size on the network of a picture of this size.
    fn size(&self, frame: &Frame) -> (usize, usize) {
        fit((frame.width, frame.height), self.most)
    }
}

/// Makes pictures on a thread of its own. It returns when [`Feed::wanted`] says no, or when the
/// pictures end.
pub trait Source: Send {
    fn run(self: Box<Self>, feed: &Arc<Feed>) -> Result<(), Error>;
}

/// The place where a source leaves its newest picture. One that nobody took in time is gone.
#[derive(Default)]
pub struct Feed {
    slot: Mutex<Slot>,
    news: Condvar,
}

#[derive(Default)]
struct Slot {
    frame: Option<Frame>,
    spare: Vec<Frame>,
    /// Nobody wants more pictures.
    closed: bool,
    /// The source is done.
    ended: Option<Result<(), Error>>,
    orders: Orders,
}

/// What the call wants from the encoder.
#[derive(Clone, Copy, Debug, Default)]
struct Orders {
    /// The call takes frames.
    sends: bool,
    /// Somebody needs a whole picture.
    whole: bool,
    /// What the network can take.
    kbps: Option<u32>,
}

impl Feed {
    fn slot(&self) -> MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn change(&self, change: impl FnOnce(&mut Slot)) {
        change(&mut self.slot());
        self.news.notify_all();
    }

    pub fn wanted(&self) -> bool {
        !self.slot().closed
    }

    /// Waits, and tells whether somebody still wants pictures.
    pub fn rest(&self, time: Duration) -> bool {
        let wait = self
            .news
            .wait_timeout_while(self.slot(), time, |slot| !slot.closed);
        !wait.unwrap_or_else(PoisonError::into_inner).0.closed
    }

    /// Takes a new picture, which `draw` makes in a frame that can hold an old one. A picture that
    /// fails is lost.
    pub fn put(&self, draw: impl FnOnce(&mut Frame) -> Result<(), Error>) {
        let mut frame = self.slot().spare.pop().unwrap_or_default();
        frame.at = Instant::now();
        let good = draw(&mut frame).is_ok();
        self.change(|slot| {
            let spare = if good {
                slot.frame.replace(frame)
            } else {
                Some(frame)
            };
            slot.spare.extend(spare);
        });
    }
}

/// What the camera tells the call.
pub enum News {
    /// Pictures come, and this is their size on the network.
    Runs(usize, usize),
    Frame(Sent),
    Ended(Result<(), Error>),
}

/// One encoded frame.
pub struct Sent {
    pub data: Vec<u8>,
    pub at: Instant,
}

/// A running camera. It stops when this is dropped.
pub struct Studio {
    feed: Arc<Feed>,
}

impl Drop for Studio {
    fn drop(&mut self) {
        self.feed.change(|slot| slot.closed = true);
    }
}

impl Studio {
    pub fn new(film: Film, news: impl Fn(News) + Send + 'static) -> std::io::Result<Self> {
        let feed = Arc::new(Feed::default());
        let studio = Self { feed: feed.clone() };
        let source = open(&film);
        let slot = feed.clone();
        std::thread::Builder::new()
            .name("huddle-camera".into())
            .spawn(move || {
                let end = source.run(&slot);
                slot.change(|slot| slot.ended = Some(end));
            })?;
        std::thread::Builder::new()
            .name("huddle-encode".into())
            .spawn(move || {
                if let Err(error) = Desk::new(film).run(&feed, &news) {
                    news(News::Ended(Err(error)));
                }
            })?;
        Ok(studio)
    }

    /// Starts or stops the encoder. The preview goes on.
    pub fn send(&self, on: bool) {
        self.feed.change(|slot| {
            slot.orders.whole |= on;
            slot.orders.sends = on;
        });
    }

    /// Somebody needs a whole picture.
    pub fn refresh(&self) {
        self.feed.change(|slot| slot.orders.whole = true);
    }

    /// The network can take this much.
    pub fn limit(&self, kbps: u32) {
        self.feed.change(|slot| slot.orders.kbps = Some(kbps));
    }
}

fn open(film: &Film) -> Box<dyn Source> {
    match &film.input {
        Input::Fake(scene) => Box::new(scene.source(film.most, film.fps)),
        #[cfg(target_os = "linux")]
        Input::Camera(_) | Input::Screen(_) => Box::new(crate::linux::Capture(film.clone())),
        #[cfg(not(target_os = "linux"))]
        Input::Camera(_) | Input::Screen(_) => Box::new(crate::desktop::Capture(film.clone())),
    }
}

/// Why there are no pictures of a camera: there is none, or the user may not use it.
#[derive(Debug)]
pub struct Missing;

impl std::fmt::Display for Missing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("No cameras found")
    }
}

impl std::error::Error for Missing {}

/// The cameras of this machine. Asking the system can take a while.
pub fn cameras() -> Vec<crate::Device> {
    #[cfg(target_os = "linux")]
    return crate::linux::cameras();
    #[cfg(not(target_os = "linux"))]
    crate::desktop::cameras()
}

/// The screens to choose from. There are none on Linux, where the system asks the user.
pub fn screens() -> Vec<crate::Device> {
    #[cfg(target_os = "linux")]
    return Vec::new();
    #[cfg(not(target_os = "linux"))]
    crate::desktop::screens()
}

/// How long an unchanged picture waits before it goes out again. A screen gives no new picture
/// while nothing moves, and the encoder makes the old one sharper each time.
const REPEAT: Duration = Duration::from_secs(1);
/// The least time between two whole pictures.
const WHOLE: Duration = Duration::from_millis(500);
/// The least time between two changes of the bitrate, because each one costs a whole picture.
const STEADY: Duration = Duration::from_secs(5);

/// The side of the encoder.
struct Desk {
    film: Film,
    encoder: Option<(Goal, Box<dyn Encoder>)>,
    /// When the encoder got its bitrate.
    tuned: Instant,
    /// When the last frame and the last whole one went out.
    sent: Option<Instant>,
    whole: Option<Instant>,
    resizer: Resizer,
    small: Frame,
    pool: Pool,
    spare: [Frame; 2],
    effect: Option<Effect>,
}

impl Desk {
    fn new(film: Film) -> Self {
        Self {
            film,
            encoder: None,
            tuned: Instant::now(),
            sent: None,
            whole: None,
            resizer: Resizer::new(),
            small: Frame::default(),
            pool: Pool::default(),
            spare: Default::default(),
            effect: None,
        }
    }

    /// Puts the chosen picture or a blur behind the person.
    fn set_scene(&mut self, frame: &mut Frame) -> Result<(), Error> {
        let backdrop = self.film.scenery.get();
        if self.film.is_screen() || matches!(backdrop, Backdrop::Real) {
            self.effect = None;
            return Ok(());
        }
        let effect = match &mut self.effect {
            Some(effect) => effect,
            none => none.insert(Effect::new()?),
        };
        effect.apply(frame, &backdrop)
    }

    fn run(mut self, feed: &Feed, news: &dyn Fn(News)) -> Result<(), Error> {
        let mut last: Option<Frame> = None;
        let mut size = None;
        // The camera's own clock is not steady, so a frame may come this much early.
        let step = Duration::from_secs(1) / self.film.fps.max(1) * 3 / 4;
        let mut wait = REPEAT;
        loop {
            let mut slot = feed.slot();
            if slot.frame.is_none() && !slot.closed && slot.ended.is_none() {
                let woken = feed.news.wait_timeout(slot, wait);
                slot = woken.unwrap_or_else(PoisonError::into_inner).0;
            }
            if slot.closed {
                return Ok(());
            }
            if let Some(end) = slot.ended.take() {
                drop(slot);
                news(News::Ended(end));
                return Ok(());
            }
            let orders = slot.orders;
            let new = slot.frame.take();
            let fresh = new.is_some();
            if fresh {
                slot.spare.extend(std::mem::replace(&mut last, new));
            }
            drop(slot);
            if fresh
                && let Some(frame) = &mut last
                && let Err(error) = self.set_scene(frame)
            {
                // Nobody may see what the user hides.
                news(News::Ended(Err(error)));
                return Ok(());
            }
            let Some(frame) = &last else { continue };
            if fresh {
                let now = self.film.size(frame);
                if size.replace(now) != Some(now) {
                    news(News::Runs(now.0, now.1));
                }
                if let Some(preview) = &self.film.preview
                    && preview.width() > 0
                {
                    let planes = frame.planes();
                    preview.show(planes.pack(preview.width(), &self.pool, &mut self.spare));
                }
            }
            wait = REPEAT;
            if !orders.sends {
                continue;
            }
            let since = |at: Option<Instant>| at.map_or(Duration::MAX, |at| at.elapsed());
            let whole = orders.whole && since(self.whole) >= WHOLE;
            if orders.whole && !whole {
                wait = WHOLE;
            }
            let due = if fresh { step } else { REPEAT };
            if !whole && since(self.sent) < due {
                continue;
            }
            let mut data = Vec::new();
            let is_whole = self.encode(frame, whole, orders.kbps, &mut data)?;
            self.sent = Some(Instant::now());
            if is_whole {
                self.whole = self.sent;
                feed.change(|slot| slot.orders.whole = false);
            }
            if !data.is_empty() {
                let at = if fresh { frame.at } else { Instant::now() };
                news(News::Frame(Sent { data, at }));
            }
        }
    }

    fn encode(
        &mut self,
        frame: &Frame,
        whole: bool,
        kbps: Option<u32>,
        out: &mut Vec<u8>,
    ) -> Result<bool, Error> {
        let (width, height) = self.film.size(frame);
        let kbps = kbps.unwrap_or(u32::MAX).clamp(100, self.film.kbps);
        let old = self.encoder.as_ref().map(|(goal, _)| *goal);
        let keeps = old.is_some_and(|old| {
            let same = (old.width, old.height) == (width, height);
            let near = old.bits * 4 / 5 <= kbps * 1000 && kbps * 1000 <= old.bits * 5 / 4;
            same && (near || self.tuned.elapsed() < STEADY)
        });
        if !keeps {
            let goal = Goal {
                width,
                height,
                fps: self.film.fps,
                bits: kbps * 1000,
                screen: self.film.is_screen(),
            };
            self.encoder = Some((goal, codec::encoder(goal)?));
            self.tuned = Instant::now();
        }
        let Some((_, encoder)) = &mut self.encoder else {
            return Ok(false);
        };
        if (frame.width, frame.height) == (width, height) {
            return encoder.encode(frame, whole, out);
        }
        self.small.resize(width, height);
        shrink(&mut self.resizer, frame, &mut self.small)?;
        encoder.encode(&self.small, whole, out)
    }
}

fn shrink(resizer: &mut Resizer, from: &Frame, to: &mut Frame) -> Result<(), Error> {
    let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(
        fast_image_resize::FilterType::Bilinear,
    ));
    let sides = |frame: &Frame, at: usize| {
        let part = if at == 0 { 1 } else { 2 };
        ((frame.width / part) as u32, (frame.height / part) as u32)
    };
    for at in 0..3 {
        let (width, height) = sides(from, at);
        let source = ImageRef::new(width, height, &from.data[at], PixelType::U8)?;
        let (width, height) = sides(to, at);
        let mut target = Image::from_slice_u8(width, height, &mut to.data[at], PixelType::U8)?;
        resizer.resize(&source, &mut target, &options)?;
    }
    Ok(())
}
