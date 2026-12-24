//! The sound of a call: the microphone, the speaker, and the way between them and the packets.
//!
//! The callbacks of the sound system only move samples in and out of lock-free rings. Everything
//! else, such as echo removal and Opus, runs on the thread of the call.

use std::{
    f32::consts::TAU,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use cpal::{
    FromSample, SampleFormat, SizedSample, SupportedStreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use sonora::{
    AudioProcessing, Config, StreamConfig,
    config::{EchoCanceller, GainController2, NoiseSuppression},
};

use crate::allow::{self, Access};
use crate::playout::Playout;

pub const RATE: u32 = 48_000;
/// The samples of one packet, 20 ms.
pub const FRAME: usize = ms(20);
/// The samples that the echo canceller takes at a time, 10 ms.
const BLOCK: usize = ms(10);

pub const fn ms(count: usize) -> usize {
    count * RATE as usize / 1000
}

/// Where a call takes its sound from, and where it plays it.
#[derive(Clone, Debug, Default)]
pub struct Devices {
    /// The ID of a microphone, or the one that the system uses.
    pub input: Option<String>,
    pub output: Option<String>,
    /// Replaces both devices, for tests and for machines without sound.
    pub fake: Option<Fake>,
    /// Uses no device at all.
    pub silent: bool,
    /// Uses the microphone alone, for a voice message.
    pub only_records: bool,
    /// Leaves the microphone as loud or as quiet as it is.
    pub keeps_gain: bool,
    /// Leaves the noise of the room in the sound.
    pub keeps_noise: bool,
}

impl Devices {
    /// What happens to the sound of the microphone.
    fn cleaning(&self) -> Config {
        Config {
            echo_canceller: Some(EchoCanceller::default()),
            noise_suppression: (!self.keeps_noise).then(NoiseSuppression::default),
            gain_controller2: (!self.keeps_gain).then(|| GainController2 {
                adaptive_digital: Some(Default::default()),
                ..Default::default()
            }),
            ..Default::default()
        }
    }
}

/// A microphone that hears a tone, and a speaker that writes down what it plays.
#[derive(Clone, Debug, Default)]
pub struct Fake {
    pub voice: Voice,
    pub heard: Arc<Mutex<Vec<f32>>>,
}

/// What a fake microphone hears.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Voice {
    #[default]
    Silence,
    /// A steady tone in Hz.
    Tone(f32),
    /// Someone with a voice at this pitch who mumbles a sentence now and then.
    Mumble(f32),
}

impl Voice {
    /// The sample at a time, in samples since the start.
    fn sample(self, at: usize) -> f32 {
        let wave =
            |hz: f32| ((at as f64 * f64::from(hz) / f64::from(RATE)).fract() as f32 * TAU).sin();
        match self {
            Self::Silence => 0.0,
            Self::Tone(hz) => 0.3 * wave(hz),
            Self::Mumble(hz) => {
                // The pitch also sets when a person speaks, so that two of them take turns.
                let seconds = at as f32 / RATE as f32 + hz / 20.0;
                if seconds % 8.0 > 2.6 {
                    return 0.0;
                }
                let syllable = (seconds * 4.5 * TAU / 2.0).sin().abs();
                let tone = [0.0, 40.0, 15.0, 60.0][(seconds * 4.5) as usize * 7 % 4];
                0.09 * syllable
                    * (wave(hz + tone) + 0.5 * wave(2.0 * (hz + tone)) + 0.25 * wave(900.0))
            }
        }
    }
}

/// A microphone or a speaker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    pub name: String,
}

/// The microphones and the speakers of this machine. Asking the system can take a while.
pub fn list() -> (Vec<Device>, Vec<Device>) {
    let host = cpal::default_host();
    let named = |device: cpal::Device| {
        Some(Device {
            id: device.id().ok()?.to_string(),
            name: device.description().ok()?.name().to_owned(),
        })
    };
    let inputs = host
        .input_devices()
        .map(|all| all.filter_map(named).collect());
    let outputs = host
        .output_devices()
        .map(|all| all.filter_map(named).collect());
    (inputs.unwrap_or_default(), outputs.unwrap_or_default())
}

/// One packet to send.
pub struct Packet {
    pub data: Vec<u8>,
    /// On a clock of 48 kHz.
    pub time: u64,
    /// The loudness in dB, from -127 to 0.
    pub level: i8,
}

/// Both directions of a call's sound.
pub struct Audio {
    devices: Devices,
    mic: Option<Mic>,
    /// Whether the system lets Ruck use a microphone.
    pub access: Access,
    speaker: Option<Speaker>,
    /// When to look for a missing device again.
    retry: Instant,
    pub muted: bool,
    pub playout: Playout,
    cleaner: AudioProcessing,
    encoder: opus::Encoder,
    /// Samples from the microphone at 48 kHz, not cleaned yet.
    raw: Vec<f32>,
    /// Cleaned samples that do not fill a packet yet.
    voice: Vec<f32>,
    /// Samples for the speaker that the echo canceller did not see yet.
    playing: Vec<f32>,
    sent: u64,
    last: Instant,
    started: Instant,
    /// How many samples the fake devices have moved.
    moved: usize,
    /// The loudness of the microphone, from 0 to 1, whether muted or not.
    pub level: f32,
    /// How far the test sound is.
    test: Option<usize>,
    /// The sound that waits in the speaker's ring.
    waiting: Duration,
}

/// The sample of the test sound at a time, in samples: two soft bells.
fn bell(at: usize) -> Option<f32> {
    const NOTES: [(usize, f32); 2] = [(0, 659.3), (ms(180), 987.8)];
    let note = |(start, hz): (usize, f32)| {
        let time = at.checked_sub(start)? as f32 / RATE as f32;
        let fade = (time * 200.0).min(1.0) * (-time * 6.0).exp();
        Some(0.2 * fade * (time * hz * TAU).sin())
    };
    (at < ms(900)).then(|| NOTES.into_iter().filter_map(note).sum())
}

pub(crate) fn encoder() -> Result<opus::Encoder, opus::Error> {
    let mut encoder = opus::Encoder::new(RATE, opus::Channels::Mono, opus::Application::Voip)?;
    encoder.set_bitrate(opus::Bitrate::Bits(40_000))?;
    Ok(encoder)
}

/// Encodes 20 ms of sound, and tells its loudness.
pub(crate) fn pack(
    encoder: &mut opus::Encoder,
    frame: &[f32],
) -> Result<(Vec<u8>, i8), opus::Error> {
    let power = frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32;
    let level = (10.0 * power.max(1e-13).log10()).clamp(-127.0, 0.0) as i8;
    Ok((encoder.encode_vec_float(frame, 1200)?, level))
}

impl Audio {
    pub fn new(devices: Devices, muted: bool) -> Result<Self, opus::Error> {
        let mut encoder = encoder()?;
        encoder.set_inband_fec(true)?;
        encoder.set_packet_loss_perc(10)?;
        let format = StreamConfig::new(RATE, 1);
        let cleaner = AudioProcessing::builder()
            .config(devices.cleaning())
            .capture_config(format)
            .render_config(format)
            .build();
        let now = Instant::now();
        let mut audio = Self {
            devices,
            mic: None,
            access: Access::Allowed,
            speaker: None,
            retry: now,
            muted,
            playout: Playout::new()?,
            cleaner,
            encoder,
            raw: Vec::new(),
            voice: Vec::new(),
            playing: Vec::new(),
            sent: 0,
            last: now,
            started: now,
            moved: 0,
            level: 0.0,
            test: None,
            waiting: Duration::ZERO,
        };
        audio.open(now);
        Ok(audio)
    }

    /// Uses other devices from now on.
    pub fn set_devices(&mut self, devices: Devices) {
        if devices.input != self.devices.input {
            self.mic = None;
        }
        if devices.output != self.devices.output {
            self.speaker = None;
        }
        if (devices.keeps_gain, devices.keeps_noise)
            != (self.devices.keeps_gain, self.devices.keeps_noise)
        {
            self.cleaner.apply_config(devices.cleaning());
        }
        self.devices = devices;
        self.open(Instant::now());
    }

    /// Plays a short sound to the user.
    pub fn test_speaker(&mut self) {
        self.test = Some(0);
    }

    /// Whether the test sound still plays.
    pub fn tests_speaker(&self) -> bool {
        self.test.is_some()
    }

    pub fn has_speaker(&self) -> bool {
        self.devices.fake.is_some() || self.speaker.is_some()
    }

    /// The time from the arrival of a sound until it plays.
    pub fn delay(&self) -> Duration {
        self.playout.delay() + self.waiting
    }

    /// Adds the next part of the test sound.
    fn mix_test(test: &mut Option<usize>, out: &mut [f32]) {
        let Some(at) = test else { return };
        for sample in out {
            let Some(more) = bell(*at) else {
                *test = None;
                return;
            };
            *sample += more;
            *at += 1;
        }
    }

    /// Follows the loudness of a block from the microphone: up at once, and slowly down.
    fn listen(level: &mut f32, block: &[f32]) {
        let power = block.iter().map(|s| s * s).sum::<f32>() / block.len().max(1) as f32;
        // Speech is from about -50 dB to -10 dB.
        let now = (10.0 * power.max(1e-13).log10() + 50.0) / 40.0;
        *level = now.clamp(0.0, 1.0).max(*level - 0.03);
    }

    pub fn has_mic(&self) -> bool {
        self.devices.fake.is_some() || self.mic.is_some()
    }

    fn open(&mut self, now: Instant) {
        self.retry = now + Duration::from_secs(3);
        if self.devices.fake.is_some() || self.devices.silent {
            return;
        }
        if self.mic.is_none() {
            self.access = allow::microphone();
            match self.access {
                Access::Allowed => self.mic = Mic::open(self.devices.input.as_deref()),
                Access::Asks => self.retry = now + Duration::from_millis(300),
                Access::Forbidden => {}
            }
        }
        if self.speaker.is_none() && !self.devices.only_records {
            self.speaker = Speaker::open(self.devices.output.as_deref());
        }
    }

    /// Moves sound in both directions. Call it every 10 ms.
    pub fn tick(&mut self, now: Instant, mut send: impl FnMut(Packet)) {
        if self
            .mic
            .as_ref()
            .is_some_and(|mic| mic.lost.load(Ordering::Relaxed))
        {
            self.mic = None;
        }
        if self
            .speaker
            .as_ref()
            .is_some_and(|s| s.lost.load(Ordering::Relaxed))
        {
            self.speaker = None;
        }
        if (self.mic.is_none() || self.speaker.is_none()) && now >= self.retry {
            self.open(now);
        }
        self.play();
        self.record(now);
        while self.voice.len() >= FRAME {
            let frame: Vec<f32> = self.voice.drain(..FRAME).collect();
            self.encode(&frame, now, &mut send);
        }
        // Without a microphone the call still needs packets, or the server drops us.
        if now.duration_since(self.last) > Duration::from_millis(100) {
            for _ in 0..5 {
                self.encode(&[0.0; FRAME], now, &mut send);
            }
        }
    }

    fn encode(&mut self, frame: &[f32], now: Instant, send: &mut impl FnMut(Packet)) {
        if let Ok((data, level)) = pack(&mut self.encoder, frame) {
            send(Packet {
                data,
                time: self.sent,
                level,
            });
        }
        self.sent += FRAME as u64;
        self.last = now;
    }

    fn play(&mut self) {
        if let Some(fake) = &self.devices.fake {
            let due = self.started.elapsed().as_micros() as usize * 48 / 1000;
            let mut out = Vec::new();
            while self.moved + out.len() < due {
                self.playout.pull(&mut out);
            }
            self.moved += out.len();
            Self::mix_test(&mut self.test, &mut out);
            // A minute is enough for every test, and a long call must not grow.
            if let Ok(mut heard) = fake.heard.lock()
                && heard.len() < RATE as usize * 60
            {
                heard.extend_from_slice(&out);
            }
            let voice = if self.muted {
                Voice::Silence
            } else {
                fake.voice
            };
            let from = self.moved - out.len();
            let real = (from..self.moved).map(|at| fake.voice.sample(at));
            Self::listen(&mut self.level, &real.collect::<Vec<_>>());
            self.voice
                .extend((from..self.moved).map(|at| voice.sample(at)));
            return;
        }
        let Some(speaker) = &mut self.speaker else {
            return;
        };
        // Two of the speaker's own steps and one of ours keep it fed.
        let goal = speaker.rate.input(2 * speaker.step.load(Ordering::Relaxed)) + BLOCK;
        let capacity = speaker.ring.buffer().capacity();
        while speaker.rate.input(capacity - speaker.ring.slots()) < goal {
            let from = self.playing.len();
            self.playout.pull(&mut self.playing);
            Self::mix_test(&mut self.test, &mut self.playing[from..]);
            let new = &self.playing[from..];
            speaker.rate.convert(new, |sample| {
                let _ = speaker.ring.push(sample);
            });
            let mut unused = [0.0; BLOCK];
            while self.playing.len() >= BLOCK {
                let block = &self.playing[..BLOCK];
                let _ = self
                    .cleaner
                    .process_render_f32(&[block], &mut [&mut unused[..]]);
                self.playing.drain(..BLOCK);
            }
        }
        let waiting = speaker.rate.input(capacity - speaker.ring.slots()) * 1000 / RATE as usize;
        self.waiting = Duration::from_millis(waiting as u64);
        let _ = self
            .cleaner
            .set_stream_delay_ms((waiting as i32 + 20).min(500));
    }

    fn record(&mut self, _now: Instant) {
        let Some(mic) = &mut self.mic else { return };
        let ready = mic.ring.slots();
        if let Ok(chunk) = mic.ring.read_chunk(ready) {
            let (a, b) = chunk.as_slices();
            for part in [a, b] {
                mic.rate.convert(part, |sample| self.raw.push(sample));
            }
            chunk.commit_all();
        }
        let mut clean = [0.0; BLOCK];
        let mut done = 0;
        for block in self.raw.as_chunks::<BLOCK>().0 {
            let _ = self
                .cleaner
                .process_capture_f32(&[&block[..]], &mut [&mut clean[..]]);
            Self::listen(&mut self.level, &clean);
            if self.muted {
                clean.fill(0.0);
            }
            self.voice.extend_from_slice(&clean);
            done += BLOCK;
        }
        self.raw.drain(..done);
        // After a pause of this thread, old sound is worse than lost sound.
        if self.voice.len() > ms(200) {
            self.voice.drain(..self.voice.len() - FRAME);
        }
    }
}

struct Mic {
    ring: rtrb::Consumer<f32>,
    rate: Rate,
    lost: Arc<AtomicBool>,
    _stream: cpal::Stream,
}

struct Speaker {
    ring: rtrb::Producer<f32>,
    rate: Rate,
    /// The most samples that the system asked for at once.
    step: Arc<AtomicUsize>,
    lost: Arc<AtomicBool>,
    _stream: cpal::Stream,
}

/// The default settings of a device, at 48 kHz when it can do that.
fn settings(
    default: SupportedStreamConfig,
    all: impl Iterator<Item = cpal::SupportedStreamConfigRange>,
) -> SupportedStreamConfig {
    if default.sample_rate() == RATE {
        return default;
    }
    all.filter(|c| {
        c.channels() == default.channels() && c.sample_format() == default.sample_format()
    })
    .find_map(|c| c.try_with_sample_rate(RATE))
    .unwrap_or(default)
}

fn find(
    id: Option<&str>,
    other: impl Fn(&cpal::Host) -> Option<cpal::Device>,
) -> Option<cpal::Device> {
    let host = cpal::default_host();
    id.and_then(|id| host.device_by_id(&id.parse().ok()?))
        .or_else(|| other(&host))
}

/// Marks a device as lost for the errors that end its stream.
fn watch(lost: &Arc<AtomicBool>) -> impl FnMut(cpal::Error) + Send + 'static {
    let lost = lost.clone();
    move |error| {
        use cpal::ErrorKind::{DeviceChanged, RealtimeDenied, Xrun};
        if !matches!(error.kind(), DeviceChanged | RealtimeDenied | Xrun) {
            lost.store(true, Ordering::Relaxed);
        }
    }
}

/// Runs `open` with a buffer of 10 ms, or with the device's own size when it refuses that.
fn with_small_buffer(
    settings: &SupportedStreamConfig,
    open: impl Fn(cpal::StreamConfig) -> Option<cpal::Stream>,
) -> Option<cpal::Stream> {
    let mut config = settings.config();
    config.buffer_size = cpal::BufferSize::Fixed(config.sample_rate / 100);
    let stream = open(config).or_else(|| open(settings.config()))?;
    stream.play().ok()?;
    Some(stream)
}

impl Mic {
    fn open(id: Option<&str>) -> Option<Self> {
        let device = find(id, |host| host.default_input_device())?;
        let settings = settings(
            device.default_input_config().ok()?,
            device.supported_input_configs().ok()?,
        );
        match settings.sample_format() {
            SampleFormat::F32 => Self::start::<f32>(&device, &settings),
            SampleFormat::I16 => Self::start::<i16>(&device, &settings),
            SampleFormat::I32 => Self::start::<i32>(&device, &settings),
            SampleFormat::U16 => Self::start::<u16>(&device, &settings),
            SampleFormat::U8 => Self::start::<u8>(&device, &settings),
            _ => None,
        }
    }

    fn start<T: SizedSample>(
        device: &cpal::Device,
        settings: &SupportedStreamConfig,
    ) -> Option<Self>
    where
        f32: FromSample<T>,
    {
        let rate = settings.sample_rate();
        let channels = usize::from(settings.channels());
        let lost = Arc::new(AtomicBool::new(false));
        let shared = Mutex::new(None);
        let stream = with_small_buffer(settings, |config| {
            let (mut ring, reader) = rtrb::RingBuffer::new(rate as usize / 2);
            let stream = device
                .build_input_stream::<T, _, _>(
                    config,
                    move |samples, _| {
                        for frame in samples.chunks_exact(channels) {
                            let sum: f32 = frame.iter().map(|s| f32::from_sample_(*s)).sum();
                            let _ = ring.push(sum / channels as f32);
                        }
                    },
                    watch(&lost),
                    Some(Duration::from_secs(3)),
                )
                .ok()?;
            *shared.lock().ok()? = Some(reader);
            Some(stream)
        })?;
        Some(Self {
            ring: shared.into_inner().ok()??,
            rate: Rate::new(rate, RATE),
            lost,
            _stream: stream,
        })
    }
}

impl Speaker {
    fn open(id: Option<&str>) -> Option<Self> {
        let device = find(id, |host| host.default_output_device())?;
        let settings = settings(
            device.default_output_config().ok()?,
            device.supported_output_configs().ok()?,
        );
        match settings.sample_format() {
            SampleFormat::F32 => Self::start::<f32>(&device, &settings),
            SampleFormat::I16 => Self::start::<i16>(&device, &settings),
            SampleFormat::I32 => Self::start::<i32>(&device, &settings),
            SampleFormat::U16 => Self::start::<u16>(&device, &settings),
            SampleFormat::U8 => Self::start::<u8>(&device, &settings),
            _ => None,
        }
    }

    fn start<T: SizedSample + FromSample<f32>>(
        device: &cpal::Device,
        settings: &SupportedStreamConfig,
    ) -> Option<Self> {
        let rate = settings.sample_rate();
        let channels = usize::from(settings.channels());
        let lost = Arc::new(AtomicBool::new(false));
        let step = Arc::new(AtomicUsize::new(rate as usize / 100));
        let shared = Mutex::new(None);
        let stream = with_small_buffer(settings, |config| {
            let (writer, mut ring) = rtrb::RingBuffer::<f32>::new(rate as usize / 2);
            let step = step.clone();
            let stream = device
                .build_output_stream::<T, _, _>(
                    config,
                    move |samples, _| {
                        let frames = samples.len() / channels;
                        step.fetch_max(frames.min(rate as usize / 10), Ordering::Relaxed);
                        for frame in samples.chunks_exact_mut(channels) {
                            frame.fill(T::from_sample_(ring.pop().unwrap_or(0.0)));
                        }
                    },
                    watch(&lost),
                    Some(Duration::from_secs(3)),
                )
                .ok()?;
            *shared.lock().ok()? = Some(writer);
            Some(stream)
        })?;
        Some(Self {
            ring: shared.into_inner().ok()??,
            rate: Rate::new(RATE, rate),
            step,
            lost,
            _stream: stream,
        })
    }
}

/// Changes the sample rate with a smooth curve through four samples. Almost every device runs at
/// 48 kHz, where samples pass through unchanged.
pub(crate) struct Rate {
    from: u32,
    to: u32,
    /// The position between the two middle samples, in steps of `1 / to`.
    at: u32,
    last: [f32; 4],
}

impl Rate {
    pub fn new(from: u32, to: u32) -> Self {
        Self {
            from,
            to,
            at: 0,
            last: [0.0; 4],
        }
    }

    /// How many input samples make this many output samples.
    fn input(&self, output: usize) -> usize {
        (output as u64 * u64::from(self.from) / u64::from(self.to)) as usize
    }

    pub fn convert(&mut self, samples: &[f32], mut put: impl FnMut(f32)) {
        if self.from == self.to {
            samples.iter().for_each(|s| put(*s));
            return;
        }
        for sample in samples {
            self.last.rotate_left(1);
            self.last[3] = *sample;
            while self.at < self.to {
                let t = self.at as f32 / self.to as f32;
                let [a, b, c, d] = self.last;
                let (p, q) = (0.5 * (c - a), 0.5 * (d - b));
                let r = 2.0 * (b - c) + p + q;
                put(((r * t + (c - b - p - r)) * t + p) * t + b);
                self.at += self.from;
            }
            self.at -= self.to;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_rate_keeps_the_length_and_the_tone() {
        let tone = |i: usize, rate: f32| (i as f32 / rate * 300.0 * TAU).sin();
        let input: Vec<f32> = (0..44_100).map(|i| tone(i, 44_100.0)).collect();
        let mut rate = Rate::new(44_100, 48_000);
        let mut output = Vec::new();
        for part in input.chunks(441) {
            rate.convert(part, |s| output.push(s));
        }
        assert!(output.len().abs_diff(48_000) <= 1, "{}", output.len());
        // The curve runs two input samples behind.
        let late = 2.0 * 48_000.0 / 44_100.0;
        let error = (100..47_000)
            .map(|i| {
                let t = (i as f32 - late) / 48_000.0;
                (output[i] - (t * 300.0 * TAU).sin()).abs()
            })
            .fold(0.0, f32::max);
        assert!(error < 0.02, "{error}");
    }
}
