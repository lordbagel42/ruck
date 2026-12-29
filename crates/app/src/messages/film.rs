//! A file that a player reads while the rest of it is still on its way.

use std::collections::BTreeMap;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use ruck_slack::client::{Client, Error};
use rune::ByteStream;

/// A connection that would need longer than this many bytes to get to a place opens again there.
const NEAR: u64 = 1 << 20;
/// How much the download takes at a place where a reader waits, before it goes back to the place
/// that plays. Players also look into the middle and the end of a file, to learn what it is.
const TASTE: u64 = 1 << 19;
/// A server that says nothing for so long is gone.
const SILENCE: Duration = Duration::from_secs(30);
/// How often a broken connection goes on by itself.
const TRIES: u32 = 4;

/// The copy of a file on the disk. The download starts at the first byte, but it takes first what
/// the player needs: the index of a video, which phones write last, and the place to which the user
/// goes.
pub struct Film {
    path: PathBuf,
    ext: String,
    /// `None` until the download begins.
    disk: Mutex<Option<std::fs::File>>,
    got: Mutex<Got>,
    /// More bytes are here, or nobody waits for them any more.
    news: Condvar,
}

#[derive(Default)]
struct Got {
    size: Option<u64>,
    /// The parts that are here, each from its first byte to the one after its last.
    parts: BTreeMap<u64, u64>,
    /// The place from which the video plays. The download goes on from there.
    from: u64,
    /// Where somebody waits for bytes. They come first.
    wanted: Option<u64>,
    index: Index,
    end: Option<Result<(), String>>,
    /// Grows when reads that wait must give up.
    turn: u64,
    /// Nobody plays it any more.
    closed: bool,
}

/// The part of a video that says where each picture is. No player starts without it.
#[derive(Clone, Copy)]
enum Index {
    /// It is in the box that starts here, or in one after that.
    From(u64),
    Here,
}

impl Default for Index {
    fn default() -> Self {
        Self::From(0)
    }
}

impl Got {
    /// How far the part goes that has this byte.
    fn end_of(&self, at: u64) -> Option<u64> {
        let (_, end) = self.parts.range(..=at).next_back()?;
        (*end > at).then_some(*end)
    }

    fn add(&mut self, from: u64, to: u64) {
        let (mut from, mut to) = (from, to);
        let touching: Vec<u64> = self
            .parts
            .range(..=to)
            .filter(|(_, end)| **end >= from)
            .map(|(start, _)| *start)
            .collect();
        for start in touching {
            to = to.max(self.parts.remove(&start).unwrap_or(to));
            from = from.min(start);
        }
        self.parts.insert(from, to);
    }

    /// The first byte from `at` on that is not here.
    fn missing(&self, at: u64) -> Option<u64> {
        let at = self.end_of(at).unwrap_or(at);
        self.size.is_none_or(|size| at < size).then_some(at)
    }

    /// The byte that the download takes next.
    fn next(&self) -> Option<u64> {
        let wanted = self.wanted.and_then(|at| {
            let next = self.missing(at)?;
            (next < at + TASTE).then_some(next)
        });
        wanted
            .or_else(|| self.missing(self.from))
            .or_else(|| self.missing(0))
    }
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Film {
    pub fn new(ext: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let next = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("ruck-{}-{next}.{ext}", std::process::id());
        Self {
            path: std::env::temp_dir().join(name),
            ext: ext.to_owned(),
            disk: Mutex::default(),
            got: Mutex::default(),
            news: Condvar::new(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// How the download ended, if it did.
    pub fn end(&self) -> Option<Result<(), String>> {
        lock(&self.got).end.clone()
    }

    /// Whether a player can open it.
    pub fn has_index(&self) -> bool {
        let got = lock(&self.got);
        got.size.is_some() && matches!(got.index, Index::Here)
    }

    /// How much is here from a place on, both as parts of the whole file.
    pub fn ahead(&self, from: f64) -> f64 {
        let got = lock(&self.got);
        let Some(size) = got.size.filter(|size| *size > 0) else {
            return 0.0;
        };
        let at = (from.clamp(0.0, 1.0) * size as f64) as u64;
        match got.end_of(at) {
            Some(end) if end >= size => f64::INFINITY,
            Some(end) => (end - at) as f64 / size as f64,
            None if at >= size => f64::INFINITY,
            None => 0.0,
        }
    }

    /// The player goes to a place, from 0 to 1. The download goes there too.
    pub fn go(&self, to: f64) {
        let mut got = lock(&self.got);
        if let Some(size) = got.size {
            got.from = (to.clamp(0.0, 1.0) * size as f64) as u64;
            got.wanted = None;
        }
        got.turn += 1;
        self.news.notify_all();
    }

    /// Ends the download and every read that waits for it.
    pub fn close(&self) {
        lock(&self.got).closed = true;
        self.news.notify_all();
    }

    /// Downloads the file, until all of it is here or nobody wants it.
    pub async fn fetch(self: Arc<Self>, client: Client, url: String) {
        let end = self.take(&client, &url).await;
        lock(&self.got).end = Some(end);
        self.news.notify_all();
    }

    async fn take(&self, client: &Client, url: &str) -> Result<(), String> {
        let mut options = std::fs::File::options();
        let file = options.read(true).write(true).create_new(true);
        let file = file.open(&self.path).map_err(|error| error.to_string())?;
        *lock(&self.disk) = Some(file);
        let mut failures = 0;
        // Whether the server can start in the middle of a file.
        let mut jumps = true;
        'connect: loop {
            if failures > 0 {
                tokio::time::sleep(Duration::from_secs(1 << failures)).await;
            }
            let from = {
                let got = lock(&self.got);
                let next = if jumps { got.next() } else { got.missing(0) };
                match next {
                    Some(_) if got.closed => return Ok(()),
                    Some(next) => next,
                    None => return Ok(()),
                }
            };
            let mut response = match client.open_file(url, from).await {
                Ok(response) => response,
                Err(error @ Error::Slack(_)) => return Err(error.to_string()),
                Err(error) if failures == TRIES => return Err(error.to_string()),
                Err(_) => {
                    failures += 1;
                    continue;
                }
            };
            let mut at = from;
            if from > 0 && response.status().as_u16() != 206 {
                (at, jumps) = (0, false);
            }
            if let Some(rest) = response.content_length() {
                lock(&self.got).size = Some(at + rest);
            }
            loop {
                match tokio::time::timeout(SILENCE, response.chunk()).await {
                    Ok(Ok(Some(chunk))) => {
                        failures = 0;
                        self.put(at, &chunk).map_err(|error| error.to_string())?;
                        at += chunk.len() as u64;
                        let got = lock(&self.got);
                        let far = |next: u64| next < at || next > at + NEAR;
                        // Nobody wants more, a part follows that is here, or another is urgent.
                        let next = got.next();
                        if got.closed || next.is_none() || jumps && next.is_some_and(far) {
                            continue 'connect;
                        }
                    }
                    Ok(Ok(None)) => {
                        lock(&self.got).size.get_or_insert(at);
                        self.look();
                        if at == from {
                            failures += 1;
                        }
                        if failures > TRIES {
                            return Err("The file is shorter than Slack said".into());
                        }
                        continue 'connect;
                    }
                    _ if failures == TRIES => return Err("The connection broke".into()),
                    _ => {
                        failures += 1;
                        continue 'connect;
                    }
                }
            }
        }
    }

    fn put(&self, at: u64, bytes: &[u8]) -> io::Result<()> {
        let end = at + bytes.len() as u64;
        let mut from = at;
        // What is here stays, because `rename` can have changed it.
        while let Some(start) = self.gap(from).filter(|start| *start < end) {
            let stop = lock(&self.got)
                .parts
                .range(start..)
                .next()
                .map(|part| *part.0);
            let stop = stop.unwrap_or(end).min(end);
            self.on_disk(start, |disk| {
                disk.write_all(&bytes[(start - at) as usize..(stop - at) as usize])
            })?;
            lock(&self.got).add(start, stop);
            from = stop;
        }
        self.look();
        self.news.notify_all();
        Ok(())
    }

    fn gap(&self, from: u64) -> Option<u64> {
        lock(&self.got).missing(from)
    }

    fn on_disk(
        &self,
        at: u64,
        work: impl FnOnce(&mut std::fs::File) -> io::Result<()>,
    ) -> io::Result<()> {
        let mut disk = lock(&self.disk);
        let disk = disk.as_mut().ok_or(io::ErrorKind::NotFound)?;
        disk.seek(SeekFrom::Start(at))?;
        work(disk)
    }

    fn get(&self, at: u64, into: &mut [u8]) -> io::Result<()> {
        self.on_disk(at, |disk| disk.read_exact(into))
    }

    /// Looks for the index in the bytes that are here, and asks for the ones that say more.
    fn look(&self) {
        let mut got = lock(&self.got);
        if matches!(got.index, Index::Here) {
            return;
        }
        while let Index::From(at) = got.index {
            let here = got.end_of(at).unwrap_or(at) - at;
            let mut head = [0; 16];
            let whole = got.size.is_some_and(|size| at + here >= size);
            if here < 16 && !whole {
                got.wanted = Some(at + here);
                return;
            }
            // The end of the file, or a file of another kind.
            if here < 16 || self.get(at, &mut head).is_err() || !head[4..8].iter().all(is_name) {
                got.index = Index::Here;
                break;
            }
            let number = |bytes: &[u8]| {
                bytes
                    .iter()
                    .fold(0, |sum, byte| sum << 8 | u64::from(*byte))
            };
            let length = match number(&head[..4]) {
                0 => u64::MAX - at,
                1 => number(&head[8..]),
                length => length,
            };
            if &head[4..8] != b"moov" {
                got.index = Index::From(at.saturating_add(length.max(8)));
                if got
                    .size
                    .is_some_and(|size| at.saturating_add(length) >= size)
                {
                    got.index = Index::Here;
                }
                continue;
            }
            if here < length && !whole {
                got.wanted = Some(at + here);
                return;
            }
            let _ = self.rename(at, here.min(length));
            got.index = Index::Here;
        }
        got.wanted = None;
    }

    /// `hev1` and `hvc1` are two names for the same kind of video. macOS plays only `hvc1`, and
    /// shows nothing for the other one.
    fn rename(&self, at: u64, length: u64) -> io::Result<()> {
        let mut index = vec![0; usize::try_from(length).unwrap_or(0)];
        self.get(at, &mut index)?;
        // The name of the kind comes 16 bytes after the name of the list of kinds.
        let kinds = index.windows(20).enumerate();
        let old = kinds.filter(|(_, kind)| kind.starts_with(b"stsd") && kind.ends_with(b"hev1"));
        for (place, _) in old {
            let place = at + place as u64 + 16;
            self.on_disk(place, |disk| disk.write_all(b"hvc1"))?;
        }
        Ok(())
    }
}

fn is_name(byte: &u8) -> bool {
    byte.is_ascii_alphanumeric() || *byte == b' '
}

impl ByteStream for Film {
    fn len(&self) -> u64 {
        lock(&self.got).size.unwrap_or(0)
    }

    fn mime(&self) -> &str {
        ""
    }

    fn ext(&self) -> &str {
        &self.ext
    }

    /// Waits until all of the bytes are here, or until nobody needs them any more. GStreamer takes
    /// a part of them for the end of the video.
    fn read_at(&self, offset: u64, dst: &mut [u8]) -> io::Result<usize> {
        let mut got = lock(&self.got);
        let turn = got.turn;
        let end = loop {
            let size = got.size.unwrap_or(0);
            let here = got.end_of(offset).unwrap_or(offset);
            let over = got.end.is_some() || got.closed;
            if over || here >= size.min(offset.saturating_add(dst.len() as u64)) {
                break here;
            }
            if got.turn != turn {
                // The player goes elsewhere and drops these bytes. Making up zeros here would
                // hand a player bytes that are not in the file.
                return Ok(0);
            }
            got.wanted = Some(here);
            got = self.news.wait(got).unwrap_or_else(PoisonError::into_inner);
        };
        drop(got);
        if end == offset {
            return Ok(0);
        }
        let count = usize::try_from(end - offset).map_or(dst.len(), |rest| rest.min(dst.len()));
        self.get(offset, &mut dst[..count])?;
        Ok(count)
    }
}

impl Drop for Film {
    fn drop(&mut self) {
        // The system clears this folder if a player still has the file open.
        let _ = std::fs::remove_file(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use ruck_slack::client::NewFile;

    use super::*;
    use crate::testing::Window;

    fn part(name: &[u8], inside: &[u8]) -> Vec<u8> {
        let length = (inside.len() + 8) as u32;
        [&length.to_be_bytes(), name, inside].concat()
    }

    /// A phone writes the index last, and macOS does not know the name `hev1`.
    fn phone_video() -> Vec<u8> {
        let pictures: Vec<u8> = (0..4_000_000_u32).map(|at| (at % 251) as u8).collect();
        let kinds = part(
            b"stsd",
            &[&[0, 0, 0, 0, 0, 0, 0, 1], &part(b"hev1", &[7; 78])[..]].concat(),
        );
        let index = part(b"moov", &[part(b"mvhd", b"hev1"), kinds].concat());
        [part(b"ftyp", b"isomhev1"), part(b"mdat", &pictures), index].concat()
    }

    #[test]
    fn a_video_can_start_and_jump_before_all_of_it_is_here() {
        let window = Window::new();
        let state = &window.rt.state;
        let engine = state.engine.as_ref().unwrap();
        let (client, runtime) = (engine.client().clone(), engine.spawner().unwrap());
        let sent = phone_video();
        let file = NewFile {
            name: "a.mp4".into(),
            description: String::new(),
            bytes: sent.clone(),
            kind: None,
        };
        let ids = runtime.block_on(client.upload(vec![file], |_| {})).unwrap();
        let mock = state.mock.as_ref().unwrap();
        let url = format!("{}/files/{}/a.mp4", mock.url(), ids[0]);

        mock.trickle(1_000_000);
        let film = Arc::new(Film::new("mp4"));
        let path = film.path().to_owned();
        let work = runtime.spawn(film.clone().fetch(client, url));
        let start = Instant::now();
        while !film.has_index() {
            assert!(start.elapsed() < Duration::from_secs(3));
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut wanted = sent.clone();
        let at = sent.len() - 78 - 4;
        wanted[at..at + 4].copy_from_slice(b"hvc1");
        let read = |from: usize, count: usize| {
            let mut out = vec![0; count];
            assert_eq!(film.read_at(from as u64, &mut out).unwrap(), count);
            assert_eq!(out, wanted[from..from + count]);
        };
        read(at - 20, 24);
        read(0, 100_000);
        film.go(0.7);
        read(sent.len() * 7 / 10, 100);
        assert_eq!(film.ahead(0.5), 0.0);
        assert!(film.end().is_none());

        runtime.block_on(work).unwrap();
        assert_eq!(film.end(), Some(Ok(())));
        assert_eq!(film.ahead(0.0), f64::INFINITY);
        assert!(std::fs::read(&path).unwrap() == wanted);
        assert_eq!(film.read_at(sent.len() as u64, &mut [0]).unwrap(), 0);
        drop(film);
        assert!(!path.exists());
    }

    #[test]
    fn a_read_that_a_jump_interrupts_gets_no_bytes() {
        let window = Window::new();
        let state = &window.rt.state;
        let engine = state.engine.as_ref().unwrap();
        let (client, runtime) = (engine.client().clone(), engine.spawner().unwrap());
        let sent = phone_video();
        let file = NewFile {
            name: "a.mp4".into(),
            description: String::new(),
            bytes: sent.clone(),
            kind: None,
        };
        let ids = runtime.block_on(client.upload(vec![file], |_| {})).unwrap();
        let mock = state.mock.as_ref().unwrap();
        let url = format!("{}/files/{}/a.mp4", mock.url(), ids[0]);
        mock.trickle(1_000_000);
        let film = Arc::new(Film::new("mp4"));
        let _work = runtime.spawn(film.clone().fetch(client, url));
        let start = Instant::now();
        while !film.has_index() || film.ahead(0.0) < 0.1 {
            assert!(start.elapsed() < Duration::from_secs(3));
            std::thread::sleep(Duration::from_millis(5));
        }
        let reader = film.clone();
        let read = std::thread::spawn(move || {
            let mut out = vec![7; 64];
            let count = reader.read_at(2_500_000, &mut out).unwrap();
            (count, out)
        });
        std::thread::sleep(Duration::from_millis(50));
        film.go(0.9);
        let (count, out) = read.join().unwrap();
        assert_eq!(count, 0, "a jump gave the player bytes that are not here");
        assert!(out.iter().all(|byte| *byte == 7));
    }
}
