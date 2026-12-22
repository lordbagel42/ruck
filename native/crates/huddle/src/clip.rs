//! Records a voice message, as a WebM file with Opus sound.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::audio::{Audio, Devices};

/// The sound of one packet.
const STEP: Duration = Duration::from_millis(20);

/// Why there is no recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    NoMicrophone,
    NoEncoder,
}

/// A finished recording.
#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    pub file: Vec<u8>,
    pub length: Duration,
    /// The loudness from 0 to 1, 50 times a second.
    pub levels: Vec<f32>,
}

/// Records until it is finished or dropped.
pub struct Recorder {
    stop: Arc<AtomicBool>,
    levels: Arc<Mutex<Vec<f32>>>,
    thread: Option<JoinHandle<Result<Vec<Vec<u8>>, Error>>>,
}

impl Recorder {
    pub fn start(devices: Devices) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let levels = Arc::new(Mutex::new(Vec::new()));
        let (ended, heard) = (stop.clone(), levels.clone());
        let devices = Devices {
            only_records: true,
            ..devices
        };
        let thread = std::thread::spawn(move || {
            let mut audio = Audio::new(devices, false).map_err(|_| Error::NoEncoder)?;
            if !audio.has_mic() {
                return Err(Error::NoMicrophone);
            }
            let mut packets = Vec::new();
            while !ended.load(Ordering::Relaxed) {
                audio.tick(Instant::now(), |packet| {
                    packets.push(packet.data);
                    // Speech is from about -50 dB to -10 dB.
                    let level = (f32::from(packet.level) + 50.0) / 40.0;
                    if let Ok(mut heard) = heard.lock() {
                        heard.push(level.clamp(0.0, 1.0));
                    }
                });
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(packets)
        });
        Self {
            stop,
            levels,
            thread: Some(thread),
        }
    }

    /// The loudness so far, from 0 to 1, 50 times a second.
    pub fn levels(&self) -> Vec<f32> {
        self.levels
            .lock()
            .map_or_else(|_| Vec::new(), |levels| levels.clone())
    }

    pub fn length(&self) -> Duration {
        let count = self.levels.lock().map_or(0, |levels| levels.len());
        STEP * count as u32
    }

    /// Whether it stopped by itself, because the machine has no microphone.
    pub fn failed(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }

    pub fn finish(mut self) -> Result<Clip, Error> {
        self.stop.store(true, Ordering::Relaxed);
        let thread = self.thread.take().ok_or(Error::NoEncoder)?;
        let packets = thread.join().map_err(|_| Error::NoEncoder)??;
        Ok(Clip {
            file: webm(&packets),
            length: STEP * packets.len() as u32,
            levels: self.levels(),
        })
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// One element of a WebM file: its ID, its size and what it holds.
fn element(id: u32, content: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = id
        .to_be_bytes()
        .into_iter()
        .skip_while(|b| *b == 0)
        .collect();
    out.extend((content.len() as u64 | 1 << 56).to_be_bytes());
    out.extend(content);
    out
}

fn number(id: u32, value: u64) -> Vec<u8> {
    element(id, &value.to_be_bytes())
}

fn webm(packets: &[Vec<u8>]) -> Vec<u8> {
    /// The encoder's delay at 48 kHz, which a player leaves out.
    const DELAY: u16 = 312;
    let step = STEP.as_millis() as u64;
    let head = [
        number(0x4286, 1),
        number(0x42f7, 1),
        number(0x42f2, 4),
        number(0x42f3, 8),
        element(0x4282, b"webm"),
        number(0x4287, 4),
        number(0x4285, 2),
    ];
    let length = (packets.len() as u64 * step) as f64;
    let info = [
        // Times are in milliseconds.
        number(0x2a_d7b1, 1_000_000),
        element(0x4489, &length.to_be_bytes()),
        element(0x4d80, b"taut"),
        element(0x5741, b"taut"),
    ];
    let mut opus = b"OpusHead\x01\x01".to_vec();
    opus.extend(DELAY.to_le_bytes());
    opus.extend(48_000_u32.to_le_bytes());
    opus.extend([0, 0, 0]);
    let track = [
        number(0xd7, 1),
        number(0x73c5, 1),
        number(0x83, 2),
        number(0x9c, 0),
        element(0x86, b"A_OPUS"),
        element(0x63a2, &opus),
        number(0x56aa, u64::from(DELAY) * 1_000_000 / 48),
        number(0x56bb, 80_000_000),
        element(
            0xe1,
            &[element(0xb5, &48_000_f64.to_be_bytes()), number(0x9f, 1)].concat(),
        ),
    ];
    let mut body = element(0x1549_a966, &info.concat());
    body.extend(element(0x1654_ae6b, &element(0xae, &track.concat())));
    // The time of a packet in its cluster has 16 bits, so each cluster holds 10 s.
    let per_cluster = 10_000 / step as usize;
    for (at, packets) in packets.chunks(per_cluster).enumerate() {
        let mut cluster = number(0xe7, (at * per_cluster) as u64 * step);
        for (at, packet) in packets.iter().enumerate() {
            // Track 1, its time, and a mark that it needs no other packet.
            let mut block = vec![0x81];
            block.extend((at as u16 * step as u16).to_be_bytes());
            block.push(0x80);
            block.extend(packet);
            cluster.extend(element(0xa3, &block));
        }
        body.extend(element(0x1f43_b675, &cluster));
    }
    let mut file = element(0x1a45_dfa3, &head.concat());
    file.extend(element(0x1853_8067, &body));
    file
}
