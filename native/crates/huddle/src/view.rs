//! The videos of the others. One thread decodes all of them and gives each picture to its sink.

use std::{
    collections::HashMap,
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

use crate::{
    codec::{self, Decoder},
    picture::{Frame, Pool, Show},
};

/// How often to ask for a whole picture while none comes.
const ASK: Duration = Duration::from_secs(1);

/// A video that somebody looks at.
#[derive(Clone)]
pub struct Watch {
    /// The number of a [`crate::Video`].
    pub stream: u32,
    pub on: Arc<dyn Show>,
}

/// One frame from the network.
pub struct Coded {
    pub stream: u32,
    pub data: Arc<[u8]>,
    /// A decoder can start with this frame.
    pub whole: bool,
    /// Nothing is missing between the last frame and this one.
    pub follows: bool,
}

pub enum Job {
    Watch(Vec<Watch>),
    Decode(Coded),
}

/// Starts the thread, which ends when the sender is gone. `ask` gets the streams that need a whole
/// picture.
pub fn start(ask: impl Fn(u32) + Send + 'static) -> std::io::Result<mpsc::Sender<Job>> {
    let (sender, jobs) = mpsc::channel();
    std::thread::Builder::new()
        .name("huddle-decode".into())
        .spawn(move || run(&jobs, ask))?;
    Ok(sender)
}

struct Line {
    watch: Watch,
    decoder: Option<Box<dyn Decoder>>,
    /// When this line last asked for the whole picture that it waits for.
    waits: Option<Instant>,
    pool: Pool,
}

fn run(jobs: &mpsc::Receiver<Job>, ask: impl Fn(u32)) {
    let mut lines = HashMap::<u32, Line>::new();
    let mut spare = Default::default();
    while let Ok(first) = jobs.recv() {
        // Everything that waits by now. Only the newest picture of a video is worth showing, and
        // only the frames from the last whole one on are worth decoding.
        let batch: Vec<Job> = std::iter::once(first).chain(jobs.try_iter()).collect();
        let last = |fits: &dyn Fn(&Coded) -> bool| {
            batch.iter().rposition(|job| match job {
                Job::Decode(coded) => fits(coded),
                Job::Watch(_) => false,
            })
        };
        for (at, job) in batch.iter().enumerate() {
            let coded = match job {
                Job::Watch(watches) => {
                    follow(&mut lines, watches);
                    continue;
                }
                Job::Decode(coded) => coded,
            };
            let Some(line) = lines.get_mut(&coded.stream) else {
                continue;
            };
            let same = |other: &Coded| other.stream == coded.stream;
            if last(&|other| same(other) && other.whole) > Some(at) {
                continue;
            }
            let newest = last(&same) == Some(at);
            line.take(coded, newest, &mut spare, &ask);
        }
    }
}

/// Keeps the decoders of the videos that are still watched.
fn follow(lines: &mut HashMap<u32, Line>, watches: &[Watch]) {
    lines.retain(|stream, _| watches.iter().any(|watch| watch.stream == *stream));
    for watch in watches {
        lines
            .entry(watch.stream)
            .and_modify(|line| line.watch = watch.clone())
            .or_insert_with(|| Line {
                watch: watch.clone(),
                decoder: None,
                waits: None,
                pool: Pool::default(),
            });
    }
}

impl Line {
    fn take(&mut self, coded: &Coded, show: bool, spare: &mut [Frame; 2], ask: &impl Fn(u32)) {
        if coded.whole {
            self.waits = None;
        } else if !coded.follows || self.decoder.is_none() || self.waits.is_some() {
            // A picture on top of a hole is broken, so the last good one stays until a whole one
            // comes.
            return self.ask(ask);
        }
        let decoder = match &mut self.decoder {
            Some(decoder) => decoder,
            none => match codec::decoder() {
                Ok(decoder) => none.insert(decoder),
                Err(_) => return,
            },
        };
        let (watch, pool) = (&self.watch, &self.pool);
        let done = decoder.decode(&coded.data, &mut |planes| {
            let width = watch.on.width();
            if show && width > 0 {
                watch.on.show(planes.pack(width, pool, spare));
            }
        });
        if done.is_err() {
            self.ask(ask);
        }
    }

    fn ask(&mut self, ask: &impl Fn(u32)) {
        if self.waits.is_none_or(|at| at.elapsed() > ASK) {
            self.waits = Some(Instant::now());
            ask(self.watch.stream);
        }
    }
}
