//! The receiving half of a call's sound: puts packets in order, hides lost ones and decodes them.
//!
//! Nothing here has a timer. The speaker asks for 20 ms when it needs them, so its clock sets the
//! pace. The buffer grows when packets arrive unevenly and shrinks again on a calm network.

use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};

use crate::audio::{FRAME, ms};

/// The least and the most sound that waits in the buffer.
const TARGET: std::ops::RangeInclusive<f32> = 20.0..=240.0;
/// How far over its target the buffer goes before it skips sound to catch up.
const SLACK: f32 = 80.0;
/// Frames that the decoder makes up when nothing arrives, before the sound stops.
const CONCEALED: u32 = 3;

pub struct Playout {
    decoder: opus::Decoder,
    packets: BTreeMap<u64, Arc<[u8]>>,
    /// The time of the next sample to play, on the sender's 48 kHz clock.
    next: u64,
    playing: bool,
    concealed: u32,
    late: u32,
    /// A packet came just too late, so play one made-up frame to wait longer from now on.
    behind: bool,
    /// The first packet, which the arrival of every other is compared with.
    origin: Option<(Instant, u64)>,
    /// The delay of the packets that arrive fastest, in ms after the first.
    fastest: f32,
    /// How much sound to hold, in ms.
    target: f32,
}

impl Playout {
    pub fn new() -> Result<Self, opus::Error> {
        Ok(Self {
            decoder: opus::Decoder::new(crate::audio::RATE, opus::Channels::Mono)?,
            packets: BTreeMap::new(),
            next: 0,
            playing: false,
            concealed: 0,
            late: 0,
            behind: false,
            origin: None,
            fastest: 0.0,
            target: *TARGET.start(),
        })
    }

    /// Forgets the stream, for a new connection.
    pub fn reset(&mut self) {
        self.packets.clear();
        self.next = 0;
        self.playing = false;
        self.origin = None;
        self.late = 0;
    }

    pub fn push(&mut self, at: Instant, time: u64, packet: Arc<[u8]>) {
        let (start, zero) = *self.origin.get_or_insert((at, time));
        let sent = (time as i64 - zero as i64) as f32 / 48.0;
        let delay = at.saturating_duration_since(start).as_secs_f32() * 1000.0 - sent;
        // The slow rise lets the two clocks drift apart.
        self.fastest = delay.min(self.fastest + 0.01);
        self.target = (delay - self.fastest + *TARGET.start())
            .max(self.target - 0.05)
            .clamp(*TARGET.start(), *TARGET.end());
        if time < self.next {
            // A long run of late packets is a sender whose clock started again.
            self.late += 1;
            if self.late < 10 {
                self.behind = self.held() < self.target;
                return;
            }
            self.reset();
            self.target = *TARGET.start();
            return self.push(at, time, packet);
        }
        self.late = 0;
        self.packets.insert(time, packet);
    }

    /// The sound that waits in the buffer.
    fn held(&self) -> f32 {
        match (
            self.packets.first_key_value(),
            self.packets.last_key_value(),
        ) {
            (Some((first, _)), Some((last, _))) => {
                let from = if self.playing { self.next } else { *first };
                (last + FRAME as u64).saturating_sub(from) as f32 / 48.0
            }
            _ => 0.0,
        }
    }

    /// Adds the next frame to `out`, 20 ms for the packets that calls use.
    pub fn pull(&mut self, out: &mut Vec<f32>) {
        if !self.playing {
            if self.packets.is_empty() || self.held() < self.target {
                out.resize(out.len() + FRAME, 0.0);
                return;
            }
            self.playing = true;
            self.next = *self.packets.keys().next().unwrap_or(&0);
        }
        if std::mem::take(&mut self.behind) {
            let next = self.next;
            self.decode(&[], false, out);
            self.next = next;
            return;
        }
        if self.held() > self.target + SLACK {
            // Decode what is skipped, so that the decoder's state stays right.
            let from = out.len();
            self.frame(out);
            let loud = out[from..].iter().any(|s| s.abs() > 0.02);
            if !loud || self.held() > self.target + 3.0 * SLACK {
                out.truncate(from);
                self.frame(out);
            }
            return;
        }
        self.frame(out);
    }

    fn frame(&mut self, out: &mut Vec<f32>) {
        if let Some(packet) = self.packets.remove(&self.next) {
            self.concealed = 0;
            return self.decode(&packet, false, out);
        }
        match self.packets.first_key_value() {
            Some((&first, packet)) if first > self.next + ms(200) as u64 => {
                let packet = packet.clone();
                self.packets.remove(&first);
                self.next = first;
                self.decode(&packet, false, out);
            }
            // Opus can send a rough copy of a frame inside the one that follows.
            Some((&first, packet)) => {
                let follows = first == self.next + FRAME as u64;
                let packet = if follows { packet.clone() } else { [].into() };
                self.decode(&packet, follows, out);
            }
            None if self.concealed < CONCEALED => {
                self.concealed += 1;
                self.decode(&[], false, out);
            }
            None => {
                self.playing = false;
                out.resize(out.len() + FRAME, 0.0);
            }
        }
    }

    /// Decodes a packet, or makes up a frame when it is empty.
    fn decode(&mut self, packet: &[u8], fec: bool, out: &mut Vec<f32>) {
        let from = out.len();
        // 120 ms is the longest packet of Opus.
        let room = if fec || packet.is_empty() {
            FRAME
        } else {
            ms(120)
        };
        out.resize(from + room, 0.0);
        let count = match self.decoder.decode_float(packet, &mut out[from..], fec) {
            Ok(count) => count,
            Err(_) => {
                out[from..].fill(0.0);
                FRAME
            }
        };
        out.truncate(from + count);
        self.next += count as u64;
    }

    /// The delay that the buffer adds now.
    pub fn delay(&self) -> Duration {
        Duration::from_secs_f32(self.held().max(0.0) / 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HZ: f32 = 440.0;

    /// A second of a tone, as packets.
    fn packets() -> Vec<Arc<[u8]>> {
        let mut encoder =
            opus::Encoder::new(48_000, opus::Channels::Mono, opus::Application::Voip).unwrap();
        encoder.set_inband_fec(true).unwrap();
        encoder.set_packet_loss_perc(10).unwrap();
        (0..50)
            .map(|frame| {
                let samples: Vec<f32> = (0..FRAME)
                    .map(|i| {
                        let t = (frame * FRAME + i) as f32 / 48_000.0;
                        0.3 * (t * HZ * std::f32::consts::TAU).sin()
                    })
                    .collect();
                encoder.encode_vec_float(&samples, 1500).unwrap().into()
            })
            .collect()
    }

    /// Plays packets that arrive at the given times, and returns the frames.
    fn play(arrivals: &[(u64, usize)], frames: u64) -> Vec<Vec<f32>> {
        let packets = packets();
        let start = Instant::now();
        let mut playout = Playout::new().unwrap();
        (0..frames)
            .map(|frame| {
                let now = frame * 20;
                let since = (now.checked_sub(20).map_or(0, |t| t + 1))..=now;
                for (at, packet) in arrivals.iter().filter(|(at, _)| since.contains(at)) {
                    let time = 90_000 + (packet * FRAME) as u64;
                    let at = start + Duration::from_millis(*at);
                    playout.push(at, time, packets[*packet].clone());
                }
                let mut out = Vec::new();
                playout.pull(&mut out);
                out
            })
            .collect()
    }

    fn loudness(frame: &[f32]) -> f32 {
        (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt()
    }

    #[test]
    fn plays_every_frame_of_an_even_stream() {
        let arrivals: Vec<_> = (0..50).map(|n| (n as u64 * 20, n)).collect();
        let frames = play(&arrivals, 50);
        assert!(frames.iter().all(|frame| frame.len() == FRAME));
        let heard = frames.iter().filter(|f| loudness(f) > 0.15).count();
        assert!(heard >= 48, "{heard} of 50 frames had the tone");
    }

    #[test]
    fn hides_lost_and_swapped_packets() {
        let mut arrivals: Vec<_> = (0..50)
            .map(|n| (n as u64 * 20 + (n as u64 % 2) * 15, n))
            .collect();
        arrivals.retain(|(_, n)| ![10, 20, 21, 30].contains(n));
        arrivals.swap(5, 6);
        let frames = play(&arrivals, 50);
        let quiet = frames[5..].iter().filter(|f| loudness(f) < 0.05).count();
        assert_eq!(quiet, 0, "a gap is audible");
    }

    #[test]
    fn grows_with_an_uneven_network_and_catches_up_after_a_stall() {
        // Nothing arrives for 200 ms, then everything at once.
        let arrivals: Vec<_> = (0..50)
            .map(|n| (n as u64 * 20, n))
            .map(|(at, n)| (if (10..20).contains(&n) { 400 } else { at }, n))
            .collect();
        let frames = play(&arrivals, 50);
        let quiet = frames[25..].iter().filter(|f| loudness(f) < 0.05).count();
        assert_eq!(quiet, 0, "the sound did not come back");
    }

    #[test]
    fn follows_a_sender_that_starts_again() {
        let packets = packets();
        let start = Instant::now();
        let mut playout = Playout::new().unwrap();
        let mut out = Vec::new();
        for (n, packet) in packets.iter().enumerate() {
            let at = start + Duration::from_millis(n as u64 * 20);
            let base = if n < 20 { 1_000_000 } else { 0 };
            playout.push(at, base + (n * FRAME) as u64, packet.clone());
            out.clear();
            playout.pull(&mut out);
        }
        assert!(loudness(&out) > 0.15);
    }
}
