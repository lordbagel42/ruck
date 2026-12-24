//! Records a voice message or a video clip, as an MP4 file.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::Filming;
use crate::allow::Access;
use crate::audio::{Audio, Devices};
use crate::film::{Film, News, Studio};
use crate::mp4::{self, STEP, Shot};

/// How often a whole picture comes, so that a player can go to any part. In packets of sound.
const WHOLE: usize = 100;

/// A finished recording.
#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub file: Vec<u8>,
    pub length: Duration,
    /// The loudness from 0 to 1, 50 times a second.
    pub levels: Vec<f32>,
}

#[derive(Default)]
struct Tape {
    sound: Vec<Vec<u8>>,
    levels: Vec<f32>,
    film: mp4::Film,
    /// The clock time of the start, as if it never paused. None while it does not run.
    from: Option<Instant>,
    problem: Option<String>,
}

impl Tape {
    fn length(&self) -> Duration {
        STEP * self.sound.len() as u32
    }
}

#[derive(Default)]
struct Shared {
    tape: Mutex<Tape>,
    ended: AtomicBool,
    paused: AtomicBool,
    muted: AtomicBool,
}

impl Shared {
    fn tape(&self) -> MutexGuard<'_, Tape> {
        self.tape.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Records until it is finished or dropped. The sound is its clock.
pub struct Recorder {
    shared: Arc<Shared>,
    studio: Option<Arc<Studio>>,
    started: bool,
}

impl Recorder {
    pub fn sound() -> Self {
        Self {
            shared: Arc::default(),
            studio: None,
            started: false,
        }
    }

    /// Shows a camera or a screen at once, and records it from [`Self::start`] on. `news` runs on
    /// another thread.
    pub fn film(film: Film, news: impl Fn(Filming) + Send + 'static) -> std::io::Result<Self> {
        let mut recorder = Self::sound();
        let shared = recorder.shared.clone();
        let studio = Studio::new(film, move |told| match told {
            News::Runs(width, height) => {
                let mut tape = shared.tape();
                // A file has one size.
                if tape.film.shots.is_empty() {
                    (tape.film.width, tape.film.height) = (width, height);
                }
                drop(tape);
                news(Filming::Runs(width, height));
            }
            News::Frame(sent) => {
                let mut tape = shared.tape();
                let now = tape
                    .from
                    .map(|from| sent.at.saturating_duration_since(from));
                let at = now.unwrap_or_else(|| tape.length());
                tape.film.shots.push(Shot {
                    data: sent.data,
                    at,
                });
            }
            News::Ended(Ok(())) => news(Filming::Ended),
            News::Ended(Err(error)) => news(error.into()),
        })?;
        recorder.studio = Some(Arc::new(studio));
        Ok(recorder)
    }

    pub fn start(&mut self, devices: Devices) {
        self.started = true;
        let devices = Devices {
            only_records: true,
            ..devices
        };
        let (shared, studio) = (self.shared.clone(), self.studio.clone());
        std::thread::spawn(move || {
            if let Err(problem) = record(&shared, studio.as_deref(), devices) {
                shared.tape().problem = Some(problem);
            }
        });
    }

    pub fn started(&self) -> bool {
        self.started
    }

    pub fn pause(&self, pause: bool) {
        self.shared.paused.store(pause, Ordering::Relaxed);
    }

    pub fn paused(&self) -> bool {
        self.shared.paused.load(Ordering::Relaxed)
    }

    pub fn mute(&self, mute: bool) {
        self.shared.muted.store(mute, Ordering::Relaxed);
    }

    pub fn muted(&self) -> bool {
        self.shared.muted.load(Ordering::Relaxed)
    }

    /// The loudness so far, from 0 to 1, 50 times a second.
    pub fn levels(&self) -> Vec<f32> {
        self.shared.tape().levels.clone()
    }

    pub fn length(&self) -> Duration {
        self.shared.tape().length()
    }

    /// Why it stopped by itself, for example because the machine has no microphone.
    pub fn problem(&self) -> Option<String> {
        self.shared.tape().problem.clone()
    }

    pub fn finish(self) -> Clip {
        let mut tape = std::mem::take(&mut *self.shared.tape());
        let length = tape.length();
        tape.film.shots.retain(|shot| shot.at <= length);
        Clip {
            file: mp4::write(&tape.sound, &tape.film),
            length,
            levels: tape.levels,
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.shared.ended.store(true, Ordering::Relaxed);
    }
}

/// From 0 to 1. Speech is from about -50 dB to -10 dB.
pub(crate) fn loudness(level: i8) -> f32 {
    ((f32::from(level) + 50.0) / 40.0).clamp(0.0, 1.0)
}

fn record(shared: &Shared, studio: Option<&Studio>, devices: Devices) -> Result<(), String> {
    let mut audio = Audio::new(devices, false).map_err(|error| error.to_string())?;
    while audio.access == Access::Asks && !shared.ended.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(50));
        audio.tick(Instant::now(), |_| {});
    }
    if !audio.has_mic() {
        return Err("There is no microphone.".to_owned());
    }
    let mut films = false;
    while !shared.ended.load(Ordering::Relaxed) {
        let paused = shared.paused.load(Ordering::Relaxed);
        if let Some(studio) = studio
            && films == paused
        {
            films = !paused;
            studio.send(films);
        }
        audio.muted = shared.muted.load(Ordering::Relaxed);
        let now = Instant::now();
        let mut new = Vec::new();
        audio.tick(now, |packet| new.push(packet));
        if paused {
            shared.tape().from = None;
        } else if !new.is_empty() {
            let mut tape = shared.tape();
            let before = tape.sound.len();
            for packet in new {
                tape.sound.push(packet.data);
                tape.levels.push(loudness(packet.level));
            }
            if tape.from.is_none() {
                tape.from = now.checked_sub(tape.length());
            }
            let whole = before / WHOLE != tape.sound.len() / WHOLE;
            drop(tape);
            if let Some(studio) = studio.filter(|_| whole) {
                studio.refresh();
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Fake, Input, Scene};

    /// The content of the atom at this path.
    fn find<'a>(mut data: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
        let (name, rest) = path.split_first()?;
        while let Some((size, after)) = data.split_first_chunk::<4>() {
            let size = u32::from_be_bytes(*size) as usize;
            let (this, next) = (&data[8..size], &data[size..]);
            if after.starts_with(*name) {
                return if rest.is_empty() {
                    Some(this)
                } else {
                    find(this, rest)
                };
            }
            data = next;
        }
        None
    }

    fn word(data: &[u8], at: usize) -> usize {
        let bytes = data[at * 4..].first_chunk::<4>().copied();
        u32::from_be_bytes(bytes.unwrap_or_default()) as usize
    }

    #[test]
    fn a_film_leaves_out_its_pause_and_points_at_its_pictures() {
        let film = Film {
            most: (320, 180),
            ..Film::new(Input::Fake(Scene::Person([90, 40, 60])), None)
        };
        let Ok(mut recorder) = Recorder::film(film, |_| {}) else {
            panic!("no thread for the camera");
        };
        let devices = Devices {
            fake: Some(Fake::default()),
            ..Devices::default()
        };
        recorder.start(devices);
        let wait = |time: Duration| {
            while recorder.length() < time {
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        wait(Duration::from_secs(1));
        recorder.pause(true);
        std::thread::sleep(Duration::from_millis(1500));
        let paused = recorder.length();
        assert!(paused < Duration::from_millis(1300), "{paused:?}");
        recorder.pause(false);
        wait(paused + Duration::from_secs(1));
        let clip = recorder.finish();
        if let Some(path) = std::env::var_os("CLIP") {
            assert!(std::fs::write(path, &clip.file).is_ok());
        }
        assert_eq!(clip.levels.len() as u32 * STEP, clip.length);

        let table = [b"moov", b"trak", b"mdia", b"minf", b"stbl"];
        let get = |name| {
            let path: Vec<&[u8; 4]> = table.into_iter().chain([name]).collect();
            find(&clip.file, &path).unwrap_or_default()
        };
        let (places, sizes, wholes) = (get(b"stco"), get(b"stsz"), get(b"stss"));
        let count = word(places, 1);
        assert!(count > 20, "{count} pictures");
        // It starts with a whole picture, and again after the pause.
        assert_eq!(word(wholes, 2), 1);
        assert!(word(wholes, 1) > 1);
        for at in 0..count {
            let from = word(places, 2 + at);
            let part = word(&clip.file[from..], 0);
            assert!(part + 4 <= word(sizes, 3 + at), "picture {at}");
            let kind = clip.file[from + 4] & 0x1f;
            assert!(kind == 1 || kind == 5, "picture {at} is a {kind}");
        }
    }
}
