//! Pictures from Slack: avatars, custom emoji, files and previews.
//!
//! A view gets a handle at once. The picture appears in it when the download ends, so no view is
//! built again for that. Only a picture that failed, or whose size a view had to guess, does that.

use std::cell::RefCell;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

use rune::{Image, ImageCache, ImageError, ImageLimits, Pixels, Waker};
use rustc_hash::{FxHashMap, FxHasher};
use taut_slack::Engine;
use taut_slack::client::Client;
use taut_slack::engine::Source;
use tokio::sync::Semaphore;

/// Decoded pictures may take this much memory. Those on screen stay in any case.
const BUDGET: usize = 128 << 20;
/// The largest download that is worth decoding.
const MAX_ENCODED: usize = 64 << 20;
/// Pictures in lists are at most this many pixels wide or high.
const PREVIEW_SIDE: u32 = 1024;
const FULL_SIDE: u32 = 8192;
const DOWNLOADS: usize = 16;
const RETRY_AFTER: Duration = Duration::from_secs(20);
/// A long fling asks for thousands of pictures. Only the last ones can still show.
const MAX_WAITING: usize = 300;

/// A picture that may still load.
#[derive(Clone)]
pub struct Picture {
    pixels: Pixels,
    state: Arc<Progress>,
}

#[derive(Default)]
struct Progress {
    /// The size, or when it failed. `None` where the picture was not worth the wait.
    end: OnceLock<Result<[u32; 2], Option<Instant>>>,
    /// A view needs to know the size to lay the picture out.
    awaited: AtomicBool,
    /// The decoder of a picture that moves.
    moving: OnceLock<Image>,
}

impl Picture {
    pub fn pixels(&self) -> &Pixels {
        &self.pixels
    }

    /// Its size in pixels. `Pictures::changes` grows once an unknown size is known.
    pub fn size(&self) -> Option<[u32; 2]> {
        let size = self.state.end.get().and_then(|end| end.as_ref().ok());
        if size.is_none() {
            self.state.awaited.store(true, Ordering::Relaxed);
        }
        size.copied()
    }

    pub fn failed(&self) -> bool {
        matches!(self.state.end.get(), Some(Err(_)))
    }

    fn bytes(&self) -> usize {
        match self.state.moving.get() {
            Some(image) => image.decoded_bytes(),
            None => {
                let (width, height) = self.pixels.size();
                width as usize * height as usize * 4
            }
        }
    }
}

struct Entry {
    picture: Picture,
    used: u64,
}

#[derive(Default)]
struct Known {
    entries: FxHashMap<(Box<str>, bool), Entry>,
    clock: u64,
}

struct Job {
    url: String,
    side: u32,
    picture: Picture,
    /// Where a picture that moves waits for its bytes.
    decoder: Option<mpsc::Sender<Vec<u8>>>,
}

#[derive(Clone)]
struct Network {
    client: Client,
    runtime: tokio::runtime::Handle,
    slots: Arc<Semaphore>,
    /// The newest job runs first, because the user looks at what they scrolled to last.
    jobs: Arc<Mutex<Vec<Job>>>,
}

/// Loads each address once and keeps the result while there is room.
#[derive(Default)]
pub struct Pictures {
    /// The cache and how it wakes the window.
    cache: RefCell<Option<(Arc<ImageCache>, Waker)>>,
    network: RefCell<Option<Network>>,
    known: RefCell<Known>,
    changes: Arc<AtomicU64>,
    waiting: Arc<AtomicU64>,
}

impl Pictures {
    pub fn set_waker(&self, waker: Waker) {
        let cache = Arc::new(ImageCache::new(waker.clone()));
        self.cache.replace(Some((cache, waker)));
    }

    /// Uses this connection from now on and forgets the pictures of the one before.
    pub fn connect(&self, engine: &Engine) {
        self.known.take();
        self.network
            .replace(engine.spawner().map(|runtime| Network {
                client: engine.client().clone(),
                runtime,
                slots: Arc::new(Semaphore::new(DOWNLOADS)),
                jobs: Arc::default(),
            }));
    }

    /// A picture that the user is about to upload. `id` names it in this run of the app.
    pub fn local(&self, id: u64, source: &Source) -> Option<Picture> {
        let key = (format!("local:{id}").into_boxed_str(), false);
        let mut known = self.known.borrow_mut();
        known.clock += 1;
        let used = known.clock;
        if let Some(entry) = known.entries.get_mut(&key) {
            entry.used = used;
            return Some(entry.picture.clone());
        }
        let source = source.clone();
        let cache = self.cache.borrow();
        let (cache, waker) = cache.as_ref()?;
        let state = Arc::new(Progress::default());
        let (progress, changes, waker) = (state.clone(), self.changes.clone(), waker.clone());
        let image = cache.fetch_keyed(self::key(&key.0), move |_| {
            let bytes: Arc<[u8]> = match source {
                Source::Bytes(bytes) => bytes,
                Source::Snippet { .. } | Source::Clip(_) | Source::Name(_) | Source::Film(_) => {
                    return Err(ImageError("this file has no picture".into()));
                }
                Source::Path(path) => std::fs::read(path)
                    .map(Arc::from)
                    .map_err(|error| ImageError(error.to_string()))?,
            };
            let size = rune::probe_raster(&bytes, ImageLimits::new());
            let end = size
                .map(|size| size.encoded_size)
                .map_err(|_| Some(Instant::now()));
            progress.end.set(end).ok();
            if progress.awaited.load(Ordering::Relaxed) {
                changes.fetch_add(1, Ordering::Relaxed);
                waker();
            }
            Ok(bytes)
        });
        let picture = Picture {
            pixels: image.pixels().clone(),
            state,
        };
        picture.state.moving.set(image).ok();
        let entry = Entry {
            picture: picture.clone(),
            used,
        };
        known.entries.insert(key, entry);
        Some(picture)
    }

    /// Grows when a picture failed, or when one has a size that a view did not know.
    pub fn changes(&self) -> u64 {
        self.changes.load(Ordering::Relaxed)
    }

    /// The network is back, so what failed loads again.
    pub fn retry(&self) {
        let entries = &mut self.known.borrow_mut().entries;
        let before = entries.len();
        entries.retain(|_, entry| !entry.picture.failed());
        if entries.len() < before {
            self.changes.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Whether every picture that a view asked for has loaded or failed.
    pub fn is_idle(&self) -> bool {
        self.waiting.load(Ordering::Acquire) == 0
    }

    /// The picture at an address, small enough for a list. It starts to load on the first call.
    pub fn get(&self, url: &str) -> Option<Picture> {
        self.load(url, false)
    }

    /// The picture in its own size, for the viewer.
    pub fn get_full(&self, url: &str) -> Option<Picture> {
        self.load(url, true)
    }

    fn load(&self, url: &str, full: bool) -> Option<Picture> {
        if url.is_empty() {
            return None;
        }
        let (network, cache) = (self.network.borrow(), self.cache.borrow());
        let (network, (cache, waker)) = (network.as_ref()?, cache.as_ref()?);
        let mut known = self.known.borrow_mut();
        known.clock += 1;
        let clock = known.clock;
        let key = (Box::from(url), full);
        if let Some(entry) = known.entries.get_mut(&key) {
            entry.used = clock;
            let old = |at: &Option<Instant>| at.is_none_or(|at| at.elapsed() > RETRY_AFTER);
            let end = entry.picture.state.end.get();
            let stale = end.is_some_and(|end| end.as_ref().is_err_and(old));
            if !stale {
                return Some(entry.picture.clone());
            }
        }
        if clock.is_multiple_of(32) {
            known.trim();
        }
        let picture = self.start(network, cache, waker, url, full);
        let entry = Entry {
            picture: picture.clone(),
            used: clock,
        };
        known.entries.insert(key, entry);
        Some(picture)
    }

    fn start(
        &self,
        network: &Network,
        cache: &Arc<ImageCache>,
        waker: &Waker,
        url: &str,
        full: bool,
    ) -> Picture {
        let state = Arc::new(Progress::default());
        // Only Rune's own cache plays animations. Its fetch threads wait here for the bytes.
        let (pixels, decoder) = if is_gif(url) {
            let (sender, bytes) = mpsc::channel::<Vec<u8>>();
            let image = cache.fetch_keyed(key(url), move |_| {
                bytes
                    .recv_timeout(Duration::from_secs(60))
                    .map(Arc::from)
                    .map_err(|error| ImageError(error.to_string()))
            });
            let pixels = image.pixels().clone();
            state.moving.set(image).ok();
            (pixels, Some(sender))
        } else {
            (Pixels::new(), None)
        };
        let picture = Picture { pixels, state };
        let job = Job {
            url: url.to_owned(),
            side: if full { FULL_SIDE } else { PREVIEW_SIDE },
            picture: picture.clone(),
            decoder,
        };
        self.waiting.fetch_add(1, Ordering::AcqRel);
        {
            let mut jobs = lock(&network.jobs);
            jobs.push(job);
            if jobs.len() > MAX_WAITING {
                // Its view asks again if it comes back.
                jobs.remove(0).picture.state.end.set(Err(None)).ok();
            }
        }
        let (network, cache) = (network.clone(), cache.clone());
        let (changes, waiting) = (self.changes.clone(), self.waiting.clone());
        let waker = waker.clone();
        let runtime = network.runtime.clone();
        runtime.spawn(async move {
            let slot = network.slots.acquire().await;
            let next = lock(&network.jobs).pop();
            if let Some(job) = next {
                let state = job.picture.state.clone();
                let end = run(&network.client, &cache, job).await;
                let failed = end.is_err();
                state.end.set(end.map_err(Some)).ok();
                if failed || state.awaited.load(Ordering::Relaxed) {
                    changes.fetch_add(1, Ordering::Relaxed);
                }
            }
            drop(slot);
            waiting.fetch_sub(1, Ordering::AcqRel);
            waker();
        });
        picture
    }
}

impl Known {
    /// Forgets the pictures that no view asked for lately, until the rest fits.
    fn trim(&mut self) {
        let mut bytes: usize = self.entries.values().map(|e| e.picture.bytes()).sum();
        if bytes <= BUDGET {
            return;
        }
        let mut ages: Vec<u64> = self.entries.values().map(|entry| entry.used).collect();
        ages.sort_unstable();
        // Half goes, so that this does not run again soon.
        let middle = ages[ages.len() / 2];
        self.entries.retain(|_, entry| {
            let keep = entry.used > middle || bytes <= BUDGET / 2;
            if !keep {
                bytes -= entry.picture.bytes().min(bytes);
            }
            keep
        });
    }
}

async fn run(client: &Client, cache: &ImageCache, job: Job) -> Result<[u32; 2], Instant> {
    let failed = |_| Instant::now();
    let bytes = client
        .download(&job.url, MAX_ENCODED)
        .await
        .map_err(|_| Instant::now())?;
    if let Some(decoder) = job.decoder {
        let size = rune::probe_raster(&bytes, ImageLimits::new()).map_err(failed)?;
        decoder.send(bytes).map_err(|_| Instant::now())?;
        return Ok(size.encoded_size);
    }
    let limits = ImageLimits::new();
    let (width, height, rgba) = rune::decode_rgba_scaled(bytes, job.side, limits)
        .await
        .map_err(failed)?;
    cache.rgba_into(&job.picture.pixels, width, height, rgba);
    Ok([width, height])
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|broken| broken.into_inner())
}

fn is_gif(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    path.len() > 4 && path[path.len() - 4..].eq_ignore_ascii_case(".gif")
}

fn key(url: &str) -> [u8; 32] {
    let mut key = [0; 32];
    for (part, seed) in key.as_chunks_mut::<8>().0.iter_mut().zip(0_u64..) {
        let mut hasher = FxHasher::default();
        (seed, url).hash(&mut hasher);
        part.copy_from_slice(&hasher.finish().to_le_bytes());
    }
    key
}
