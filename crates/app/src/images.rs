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
use taut_slack::otel::{self, Span};
use tokio::sync::Semaphore;

use crate::log;

/// Decoded pictures may take this much memory. Those on screen stay in any case.
const BUDGET: usize = 96 << 20;
/// How often to look at the budget. A picture has no size before it is decoded, so the moment when
/// a view asks for it is too soon.
const TRIM_EVERY: Duration = Duration::from_millis(250);
/// A film with more decoded bytes than this decodes again while it plays. Two minutes of a GIF
/// would take a gigabyte. Most emoji are smaller, and dozens of them can play at once.
const MAX_FILM: u64 = 4 << 20;
/// The same for emoji. The picker can show a hundred of them.
const MAX_MOVING_EMOJI: u64 = 1 << 20;
/// The largest download that is worth decoding.
const MAX_ENCODED: usize = 64 << 20;
/// The largest emoji that takes its picture from [`Pictures::emoji`], in points.
pub const EMOJI: f32 = 32.0;

/// The side of a blurred copy in pixels, and how far a pass of the blur goes. Drawn over a panel,
/// that is about as wide as Slack's blur of 40 points.
const HAZE: u32 = 96;
const HAZE_REACH: usize = 2;
/// How bright a blurred copy is, as in Slack.
const HAZE_LIGHT: f32 = 0.4;

/// How large a picture is in memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Detail {
    /// A dark, blurred copy that fills the place behind a picture.
    Haze,
    Emoji,
    /// For lists.
    Preview,
    Full,
}

impl Detail {
    /// The most pixels that the picture is wide or high.
    fn side(self) -> u32 {
        match self {
            Self::Haze => HAZE,
            Self::Emoji => 2 * EMOJI as u32,
            Self::Preview => 1024,
            Self::Full => 8192,
        }
    }
}

/// How many pictures in full size stay, besides the previews.
const FULL_KEPT: usize = 3;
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
    /// The decoder of a picture that moves. The pixels are then in it.
    moving: OnceLock<Image>,
}

impl Picture {
    /// They change when a picture turns out to move. `Pictures::changes` grows then.
    pub fn pixels(&self) -> &Pixels {
        let moving = self.state.moving.get();
        moving.map_or(&self.pixels, |image| image.pixels())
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
    entries: FxHashMap<(Box<str>, Detail), Entry>,
    clock: u64,
    trimmed: Option<Instant>,
}

struct Job {
    url: String,
    detail: Detail,
    picture: Picture,
    /// From the moment when a view asked for it.
    span: Span,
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
        let key = (format!("local:{id}").into_boxed_str(), Detail::Preview);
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

    /// The decoded pictures that the cache holds.
    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        let known = self.known.borrow();
        known.entries.values().map(|one| one.picture.bytes()).sum()
    }

    /// Whether every picture that a view asked for has loaded or failed.
    pub fn is_idle(&self) -> bool {
        self.waiting.load(Ordering::Acquire) == 0
    }

    /// The picture at an address, small enough for a list. It starts to load on the first call.
    pub fn get(&self, url: &str) -> Option<Picture> {
        self.load(url, Detail::Preview)
    }

    /// The picture in its own size, for the viewer.
    pub fn get_full(&self, url: &str) -> Option<Picture> {
        self.load(url, Detail::Full)
    }

    /// The picture dark and blurred, to fill the place behind it. A film stands still there.
    pub fn haze(&self, url: &str) -> Option<Picture> {
        self.load(url, Detail::Haze)
    }

    /// A small copy for an emoji. Most emoji have 128 pixels and many frames.
    pub fn emoji(&self, url: &str) -> Option<Picture> {
        self.load(url, Detail::Emoji)
    }

    /// Lets go of a picture in its own size, which can take 256 MB.
    pub fn forget_full(&self, url: &str) {
        let key = (Box::from(url), Detail::Full);
        self.known.borrow_mut().entries.remove(&key);
    }

    fn load(&self, url: &str, detail: Detail) -> Option<Picture> {
        if url.is_empty() {
            return None;
        }
        let (network, cache) = (self.network.borrow(), self.cache.borrow());
        let (network, (cache, waker)) = (network.as_ref()?, cache.as_ref()?);
        let mut known = self.known.borrow_mut();
        known.clock += 1;
        let clock = known.clock;
        if known.trimmed.is_none_or(|at| at.elapsed() > TRIM_EVERY) {
            known.trim();
        }
        let key = (Box::from(url), detail);
        if let Some(entry) = known.entries.get_mut(&key) {
            entry.used = clock;
            let old = |at: &Option<Instant>| at.is_none_or(|at| at.elapsed() > RETRY_AFTER);
            let end = entry.picture.state.end.get();
            let stale = end.is_some_and(|end| end.as_ref().is_err_and(old));
            if !stale {
                return Some(entry.picture.clone());
            }
        }
        let picture = self.start(network, cache, waker, url, detail);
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
        detail: Detail,
    ) -> Picture {
        let state = Arc::new(Progress::default());
        // Only Rune's own cache plays animations. Its fetch threads wait here for the bytes.
        let (pixels, decoder) = if is_gif(url) && detail != Detail::Haze {
            let ask = || {
                let (sender, bytes) = mpsc::channel::<Vec<u8>>();
                let wait = move |_| {
                    bytes
                        .recv_timeout(Duration::from_secs(60))
                        .map(Arc::from)
                        .map_err(|error| ImageError(error.to_string()))
                };
                (play(cache, url, detail, wait), sender)
            };
            let (mut image, mut sender) = ask();
            // A view can still hold a picture that this cache let go. Rune then gives the same one.
            if image.error().is_some() {
                cache.evict(image.id());
                (image, sender) = ask();
            }
            let pixels = image.pixels().clone();
            let size = image.size();
            state.moving.set(image).ok();
            if let Some(size) = size {
                state.end.set(Ok(size)).ok();
                return Picture { pixels, state };
            }
            (pixels, Some(sender))
        } else {
            (Pixels::new(), None)
        };
        let picture = Picture { pixels, state };
        let mut span = otel::child(log::cause(), "picture");
        span.set("url", url).debug("detail", &detail);
        let job = Job {
            url: url.to_owned(),
            detail,
            span,
            picture: picture.clone(),
            decoder,
        };
        self.waiting.fetch_add(1, Ordering::AcqRel);
        {
            let mut jobs = lock(&network.jobs);
            jobs.push(job);
            if jobs.len() > MAX_WAITING {
                // Its view asks again if it comes back.
                let mut old = jobs.remove(0);
                old.span.fail("too many newer pictures wait");
                old.picture.state.end.set(Err(None)).ok();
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
                let known = state.moving.get().is_some();
                let end = run(&network.client, &cache, job).await;
                let failed = end.is_err();
                let new = !known && state.moving.get().is_some();
                state.end.set(end.map_err(Some)).ok();
                if failed || new || state.awaited.load(Ordering::Relaxed) {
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
    /// Forgets the pictures that no view asked for lately, until the rest takes half of the budget,
    /// so that this does not run again soon.
    fn trim(&mut self) {
        self.trimmed = Some(Instant::now());
        let mut ages: Vec<_> = self
            .entries
            .iter()
            .map(|((_, detail), entry)| {
                let full = *detail == Detail::Full;
                (full, entry.used, entry.picture.bytes())
            })
            .collect();
        ages.sort_unstable();
        // The pictures in full size come last. One of them can be larger than the budget.
        let (previews, full) = ages.split_at(ages.partition_point(|(full, ..)| !full));
        let mut bytes: usize = previews.iter().map(|(.., size)| size).sum();
        let mut old = 0;
        if bytes > BUDGET {
            for (_, used, size) in previews {
                if bytes <= BUDGET / 2 {
                    break;
                }
                bytes -= size;
                old = *used;
            }
        }
        let extra = full.len().checked_sub(FULL_KEPT + 1);
        let old_full = extra.map_or(0, |last| full[last].1);
        self.entries.retain(|(_, detail), entry| {
            let loads = entry.picture.state.end.get().is_none();
            let full = *detail == Detail::Full;
            loads || entry.used > if full { old_full } else { old }
        });
    }
}

async fn run(client: &Client, cache: &ImageCache, mut job: Job) -> Result<[u32; 2], Instant> {
    let mut span = std::mem::replace(&mut job.span, Span::none());
    let end = otel::within(span.context(), draw(client, cache, job)).await;
    match &end {
        Ok(size) => span.set("size", size),
        Err(error) => span.fail(error),
    };
    end.map_err(|_| Instant::now())
}

/// Decodes a picture with Rune's own cache, which also plays it.
fn play(
    cache: &ImageCache,
    url: &str,
    detail: Detail,
    bytes: impl FnOnce(usize) -> Result<Arc<[u8]>, ImageError> + Send + 'static,
) -> Image {
    let limits = ImageLimits::new();
    if detail == Detail::Emoji {
        let limits = limits.with_stream_animations_over(MAX_MOVING_EMOJI);
        cache.fetch_keyed_scaled_with_limits(key(url), EMOJI, 2.0, limits, bytes)
    } else {
        let limits = limits.with_stream_animations_over(MAX_FILM);
        cache.fetch_keyed_with_limits(key(url), limits, bytes)
    }
}

async fn draw(client: &Client, cache: &ImageCache, job: Job) -> Result<[u32; 2], String> {
    let failed = |error: ImageError| error.0;
    let bytes = client
        .download(&job.url, MAX_ENCODED)
        .await
        .map_err(|error| error.to_string())?;
    if let Some(decoder) = job.decoder {
        let size = rune::probe_raster(&bytes, ImageLimits::new()).map_err(failed)?;
        let gone = "nobody waits for it any more";
        decoder.send(bytes).map_err(|_| gone.to_owned())?;
        return Ok(size.encoded_size);
    }
    if job.detail != Detail::Haze && moves(&bytes) {
        let size = rune::probe_raster(&bytes, ImageLimits::new()).map_err(failed)?;
        let bytes: Arc<[u8]> = bytes.into();
        let image = play(cache, &job.url, job.detail, move |_| Ok(bytes));
        job.picture.state.moving.set(image).ok();
        return Ok(size.encoded_size);
    }
    let limits = ImageLimits::new();
    let (width, height, mut rgba) = rune::decode_rgba_scaled(bytes, job.detail.side(), limits)
        .await
        .map_err(failed)?;
    if job.detail == Detail::Haze {
        haze(&mut rgba, width as usize, height as usize);
    }
    cache.rgba_into(&job.picture.pixels, width, height, rgba);
    Ok([width, height])
}

/// Blurs and darkens a small picture. Three passes with a box are close to a Gaussian blur.
fn haze(rgba: &mut [u8], width: usize, height: usize) {
    let reach = HAZE_REACH as isize;
    let mut now: Vec<f32> = rgba.iter().map(|value| f32::from(*value)).collect();
    let mut next = now.clone();
    for _ in 0..3 {
        // Along the rows, and then along the columns.
        for (step, count) in [(4, width), (width * 4, height)] {
            for (at, value) in next.iter_mut().enumerate() {
                let place = (at / step % count) as isize;
                let near = (-reach..=reach).map(|by| {
                    let by = (place + by).clamp(0, count as isize - 1) - place;
                    now[at.wrapping_add_signed(by * step as isize)]
                });
                *value = near.sum::<f32>() / (2 * reach + 1) as f32;
            }
            std::mem::swap(&mut now, &mut next);
        }
    }
    let (pixels, _) = rgba.as_chunks_mut::<4>();
    for (pixel, blurred) in pixels.iter_mut().zip(now.as_chunks::<4>().0) {
        for (value, blurred) in pixel[..3].iter_mut().zip(blurred) {
            *value = (blurred * HAZE_LIGHT).round() as u8;
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|broken| broken.into_inner())
}

/// Whether a file can have more than one frame. Slack gives an emoji an address that ends in `.png`
/// when it is a WebP that moves.
fn moves(bytes: &[u8]) -> bool {
    let has = |at: usize, name: &[u8]| bytes.get(at..).is_some_and(|rest| rest.starts_with(name));
    if has(0, b"RIFF") && has(8, b"WEBPVP8X") {
        return bytes.get(20).is_some_and(|flags| flags & 0x02 != 0);
    }
    if !has(0, b"\x89PNG\r\n\x1a\n") {
        return has(0, b"GIF8");
    }
    // The chunk that tells the count of the frames comes before the first picture.
    let mut at = 8;
    while let Some(size) = bytes.get(at..).and_then(|rest| rest.first_chunk::<4>()) {
        if has(at + 4, b"acTL") || has(at + 4, b"IDAT") {
            return has(at + 4, b"acTL");
        }
        at = at.saturating_add(u32::from_be_bytes(*size) as usize + 12);
    }
    false
}

/// Such a picture needs a decoder before its bytes are here.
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

#[cfg(test)]
mod tests {
    use super::{Pictures, is_gif};
    use crate::testing::Window;

    fn is_drawn(pictures: &Pictures, url: &str) -> bool {
        pictures.get(url).is_some_and(|picture| picture.bytes() > 0)
    }

    #[test]
    fn an_emoji_moves_whatever_its_address_says() {
        let mut window = Window::new();
        let engine = window.rt.state.engine.as_ref().unwrap();
        let base = engine.client().session().base_url.clone();
        let moves = |s: &crate::state::State, name: &str| {
            let picture = s.pictures.emoji(&format!("{base}/public/emoji/{name}"));
            let picture = picture.filter(|it| it.bytes() > 0)?;
            Some(
                picture
                    .state
                    .moving
                    .get()
                    .is_some_and(|it| it.is_animated()),
            )
        };
        window.until("both are here", |s| {
            moves(s, "moving-ring.png").is_some() && moves(s, "blob-yay.png").is_some()
        });
        let s = &window.rt.state;
        assert_eq!(moves(s, "moving-ring.png"), Some(true));
        assert_eq!(moves(s, "blob-yay.png"), Some(false));
        // A WebP says it in its header.
        let webp = |flags: u8| [b"RIFF\0\0\0\0WEBPVP8X\x0a\0\0\0", &[flags][..]].concat();
        assert!(super::moves(&webp(0x12)));
        assert!(!super::moves(&webp(0x10)));
    }

    /// The film takes 55 MB with all of its frames, and people post longer ones.
    #[test]
    fn a_film_does_not_stay_in_memory_whole() {
        let mut window = Window::new();
        let engine = window.rt.state.engine.as_ref().unwrap();
        let url = format!(
            "{}/public/film/a-480x480.gif",
            engine.client().session().base_url
        );
        assert!(is_gif(&url));
        window.until("the film moves", |s| is_drawn(&s.pictures, &url));
        let held = window.rt.state.pictures.get(&url);
        let bytes = held.as_ref().unwrap().bytes();
        assert!(bytes < 16 << 20, "{bytes} bytes");

        // The cache let it go while a row shows it. The row asks again when it is built again.
        let s = &window.rt.state;
        s.pictures.connect(s.engine.as_ref().unwrap());
        let again = s.pictures.get(&url).unwrap();
        assert!(again.size().is_some(), "it would load again and fail");
    }
}
