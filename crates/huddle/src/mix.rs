//! The pictures of a video clip: a camera, a screen, or a screen with a small camera over its
//! corner. Each one can start and stop while the clip goes on, and the size stays the same.

use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use fast_image_resize::Resizer;

use crate::codec::Error;
use crate::film::{Dresser, Feed, Film, Source, cut};
use crate::picture::{Frame, fit};

/// The size of the clip. A file has only one.
pub const SIZE: (usize, usize) = (1280, 720);
/// The camera over a screen is a square: its side, its distance from the edges and its round
/// corners, as in Slack's own recorder.
const SIDE: usize = 144;
const EDGE: usize = 14;
const ROUND: usize = 6;
/// How often it looks for a new picture.
const LOOK: Duration = Duration::from_millis(8);
/// How long a new screen waits for the camera, so that both change in one picture.
const WAIT: Duration = Duration::from_millis(60);

/// What the pictures show now, for another thread.
type Hear = Box<dyn Fn(bool) + Send + Sync>;

/// The switches of the camera and of the screen.
#[derive(Clone)]
pub struct Mixer(Arc<Shared>);

struct Shared {
    layers: Mutex<Layers>,
    /// Hears whether a screen shows, before the first picture with it and without it.
    hear: Hear,
}

#[derive(Default)]
struct Layers {
    camera: Option<Layer>,
    screen: Option<Layer>,
    /// Why the screen stopped by itself.
    problem: Option<String>,
    /// Counts the changes.
    version: u32,
}

/// A running camera or screen. It stops when this is dropped.
struct Layer {
    film: Film,
    feed: Arc<Feed>,
}

impl Drop for Layer {
    fn drop(&mut self) {
        self.feed.close();
    }
}

impl Layer {
    fn new(film: Film) -> std::io::Result<Self> {
        let feed = film.roll()?;
        Ok(Self { film, feed })
    }
}

impl fmt::Debug for Mixer {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str("Mixer")
    }
}

impl PartialEq for Mixer {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Mixer {}

impl Mixer {
    pub fn new(hear: impl Fn(bool) + Send + Sync + 'static) -> Self {
        Self(Arc::new(Shared {
            layers: Mutex::default(),
            hear: Box::new(hear),
        }))
    }

    fn layers(&self) -> MutexGuard<'_, Layers> {
        let layers = self.0.layers.lock();
        layers.unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts or changes the camera, or stops it.
    pub fn set_camera(&self, film: Option<Film>) -> std::io::Result<()> {
        // Two films cannot always use one camera.
        let old = self.layers().camera.take();
        drop(old);
        let camera = film.map(Layer::new).transpose()?;
        let mut layers = self.layers();
        layers.camera = camera;
        layers.version += 1;
        Ok(())
    }

    /// Starts to share a screen, or stops it.
    pub fn set_screen(&self, film: Option<Film>) -> std::io::Result<()> {
        let screen = film.map(Layer::new).transpose()?;
        let mut layers = self.layers();
        layers.problem = None;
        layers.screen = screen;
        layers.version += 1;
        Ok(())
    }

    /// Whether a screen is shared, or the system asks which one. The system can stop it too.
    pub fn shares(&self) -> bool {
        self.layers().screen.is_some()
    }

    /// Why the screen stopped by itself, once.
    pub fn take_problem(&self) -> Option<String> {
        self.layers().problem.take()
    }
}

impl Source for Mixer {
    fn run(self: Box<Self>, feed: &Arc<Feed>) -> Result<(), Error> {
        let mut desk = Desk::default();
        let end = loop {
            if !feed.rest(LOOK) {
                break Ok(());
            }
            match self.look(&mut desk) {
                Ok(false) => {}
                Ok(true) => {
                    if desk.told != Some(desk.back.is_some()) {
                        desk.told = Some(desk.back.is_some());
                        (self.0.hear)(desk.back.is_some());
                    }
                    feed.put(|frame| desk.draw(frame));
                }
                Err(error) => break Err(error),
            }
        };
        *self.layers() = Layers::default();
        end
    }
}

impl Mixer {
    /// Takes what is new. Returns whether there is something to draw.
    fn look(&self, desk: &mut Desk) -> Result<bool, Error> {
        let mut layers = self.layers();
        let changed = desk.version != layers.version;
        if let Some(screen) = &layers.screen {
            let (new, end) = screen.feed.take(&mut desk.spare);
            if let Some(new) = new {
                desk.set_back(&new)?;
                desk.spare.push(new);
                desk.waits.get_or_insert_with(Instant::now);
            }
            if let Some(end) = end {
                layers.screen = None;
                layers.problem = end.err().map(|error| error.to_string());
                layers.version += 1;
            }
        }
        let mut fresh = false;
        if let Some(camera) = &layers.camera {
            let (new, end) = camera.feed.take(&mut desk.spare);
            if let Some(end) = end {
                end?;
            }
            if let Some(new) = new {
                desk.spare.extend(desk.face.replace(new));
                desk.dresser.scenery = camera.film.scenery.clone();
                fresh = true;
            }
        }
        // A picture from before a change must not show after it.
        if layers.camera.is_none() {
            desk.face = None;
        }
        if layers.screen.is_none() {
            desk.back = None;
            desk.waits = None;
        }
        desk.version = layers.version;
        drop(layers);
        if fresh && let Some(face) = &mut desk.face {
            // Nobody may see what the user hides.
            desk.dresser.dress(face)?;
        }
        let late = desk.waits.is_some_and(|since| since.elapsed() >= WAIT);
        let alone = desk.waits.is_some() && desk.face.is_none();
        let draws = fresh || late || alone || changed && desk.told.is_some();
        if draws {
            desk.waits = None;
        }
        Ok(draws)
    }
}

/// The side that draws.
#[derive(Default)]
struct Desk {
    version: u32,
    face: Option<Frame>,
    /// The screen on black, in the size of the clip.
    back: Option<Frame>,
    /// Since when a new screen is not drawn.
    waits: Option<Instant>,
    /// Whether somebody heard that a screen shows.
    told: Option<bool>,
    dresser: Dresser,
    resizer: Resizer,
    small: Frame,
    spare: Vec<Frame>,
}

impl Desk {
    fn set_back(&mut self, screen: &Frame) -> Result<(), Error> {
        let (width, height) = fit((screen.width, screen.height), SIZE);
        self.small.resize(width, height);
        let all = [0, 0, screen.width, screen.height];
        cut(&mut self.resizer, screen, all, &mut self.small)?;
        let back = self.back.get_or_insert_default();
        black(back);
        let place = [(SIZE.0 - width) / 2, (SIZE.1 - height) / 2];
        paste(&self.small, back, place, 0);
        Ok(())
    }

    fn draw(&mut self, out: &mut Frame) -> Result<(), Error> {
        let Some(back) = &self.back else {
            let Some(face) = &self.face else {
                black(out);
                return Ok(());
            };
            out.resize(SIZE.0, SIZE.1);
            return cut(&mut self.resizer, face, middle(face, SIZE), out);
        };
        out.resize(SIZE.0, SIZE.1);
        for (to, from) in out.data.iter_mut().zip(&back.data) {
            to.copy_from_slice(from);
        }
        if let Some(face) = &self.face {
            self.small.resize(SIDE, SIDE);
            let part = middle(face, (SIDE, SIDE));
            cut(&mut self.resizer, face, part, &mut self.small)?;
            let place = [SIZE.0 - SIDE - EDGE, SIZE.1 - SIDE - EDGE];
            paste(&self.small, out, place, ROUND);
        }
        Ok(())
    }
}

fn black(frame: &mut Frame) {
    frame.resize(SIZE.0, SIZE.1);
    frame.fill([0, 0, SIZE.0 as i32, SIZE.1 as i32], [0; 3]);
}

/// The largest part from the middle of a picture that has the shape of `like`: its left and top
/// edge, its width and its height, all even.
fn middle(frame: &Frame, like: (usize, usize)) -> [usize; 4] {
    let (width, height) = (frame.width, frame.height);
    let wide = (height * like.0 / like.1).min(width) & !1;
    let high = (width * like.1 / like.0).min(height) & !1;
    [
        ((width - wide) / 2) & !1,
        ((height - high) / 2) & !1,
        wide.max(2),
        high.max(2),
    ]
}

/// Copies a small picture to an even place in a larger one, with round corners.
fn paste(small: &Frame, to: &mut Frame, [left, top]: [usize; 2], round: usize) {
    for at in 0..3 {
        let part = if at == 0 { 1 } else { 2 };
        let (wide, stride) = (small.width / part, to.width / part);
        let (left, top, round) = (left / part, top / part, round / part);
        let high = small.height / part;
        let lines = small.data[at].chunks_exact(wide.max(1)).enumerate();
        for (line, from) in lines.take(high) {
            // How far this line is into the round part at the top or at the bottom.
            let deep = round.saturating_sub(line.min(high - 1 - line)) as f32;
            let gone = round as f32 - ((round * round) as f32 - deep * deep).max(0.0).sqrt();
            let gone = gone.round() as usize;
            let start = (top + line) * stride + left;
            to.data[at][start + gone..start + wide - gone]
                .copy_from_slice(&from[gone..wide - gone]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Input, Scene};

    /// A picture whose left half and right half have these colours.
    fn halves(width: usize, height: usize, colours: [[u8; 3]; 2]) -> Frame {
        let mut frame = Frame::default();
        frame.resize(width, height);
        let half = width as i32 / 2;
        for (at, colour) in colours.into_iter().enumerate() {
            frame.fill([at as i32 * half, 0, half, height as i32], colour);
        }
        frame
    }

    fn bright(frame: &Frame, x: usize, y: usize) -> u8 {
        frame.data[0][y * frame.width + x]
    }

    const WHITE: u8 = 235;
    const BLACK: u8 = 16;

    #[test]
    fn a_screen_keeps_its_shape_and_the_camera_lies_over_its_corner() {
        // A high screen, so that there is black at both sides.
        let screen = halves(1000, 1000, [[255; 3], [255; 3]]);
        // A wide camera, whose middle square has a dark left and a white right half.
        let face = halves(1920, 1080, [[60; 3], [255; 3]]);
        let mut desk = Desk {
            face: Some(face),
            ..Desk::default()
        };
        let mut out = Frame::default();
        assert!(desk.set_back(&screen).is_ok() && desk.draw(&mut out).is_ok());
        assert_eq!((out.width, out.height), SIZE);
        assert_eq!(bright(&out, 270, 360), BLACK);
        assert_eq!(bright(&out, 290, 360), WHITE);
        assert_eq!(bright(&out, 990, 360), WHITE);
        assert_eq!(bright(&out, 1010, 360), BLACK);
        let (left, top) = (SIZE.0 - EDGE - SIDE, SIZE.1 - EDGE - SIDE);
        let dark = bright(&out, left + 20, top + 72);
        assert!(dark > BLACK + 20 && dark < 100, "{dark}");
        assert_eq!(bright(&out, left + 124, top + 72), WHITE);
        // The corner is round, and the edge around it is free.
        assert_eq!(bright(&out, left + SIDE - 1, top), BLACK);
        assert_eq!(bright(&out, left + SIDE - 1, top + 20), WHITE);
        assert_eq!(bright(&out, left + SIDE, top + 20), BLACK);

        // Without the screen the camera fills the same size.
        desk.back = None;
        assert!(desk.draw(&mut out).is_ok());
        assert_eq!((out.width, out.height), SIZE);
        assert_eq!(bright(&out, 1010, 10), WHITE);
        assert!(bright(&out, 270, 710) < 100);
    }

    #[test]
    fn a_camera_of_another_shape_is_cut_and_not_bent() {
        let frame = halves(640, 480, [[0; 3]; 2]);
        assert_eq!(middle(&frame, SIZE), [0, 60, 640, 360]);
        let frame = halves(2560, 1080, [[0; 3]; 2]);
        assert_eq!(middle(&frame, SIZE), [320, 0, 1920, 1080]);
    }

    #[test]
    fn a_screen_comes_and_goes_while_the_pictures_go_on() {
        let film = |scene| Film::new(Input::Fake(scene), None);
        let heard = Arc::new(Mutex::new(Vec::new()));
        let tells = heard.clone();
        let mixer = Mixer::new(move |shows| tells.lock().unwrap().push(shows));
        assert!(
            mixer
                .set_camera(Some(film(Scene::Person([200; 3]))))
                .is_ok()
        );
        let Ok(feed) = Film::new(Input::Mix(mixer.clone()), None).roll() else {
            panic!("no thread");
        };
        let mut spare = Vec::new();
        let mut until = |what: &str, good: &dyn Fn(&Frame) -> bool| {
            let start = Instant::now();
            loop {
                if let (Some(frame), _) = feed.take(&mut spare)
                    && good(&frame)
                {
                    return;
                }
                assert!(start.elapsed() < Duration::from_secs(5), "{what}");
                std::thread::sleep(Duration::from_millis(3));
            }
        };
        // The wall is bright, and the bar of the editor is dark.
        until("the camera", &|frame| bright(frame, 1200, 10) > 150);
        assert!(mixer.set_screen(Some(film(Scene::Screen))).is_ok());
        let corner = SIZE.0 - EDGE - 10;
        until("the screen with the camera", &|frame| {
            bright(frame, 1200, 10) < 100 && bright(frame, corner, 600) > 150
        });
        assert!(mixer.set_camera(None).is_ok());
        until("the screen alone", &|frame| {
            bright(frame, 1200, 10) < 100 && bright(frame, corner, 600) < 100
        });
        assert!(mixer.set_screen(None).is_ok() && !mixer.shares());
        until("nothing", &|frame| bright(frame, 300, 300) == BLACK);
        assert_eq!(*heard.lock().unwrap(), [false, true, false]);
        feed.close();
    }
}
