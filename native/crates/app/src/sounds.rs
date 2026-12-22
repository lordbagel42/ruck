//! The sounds of messages and huddles.
//!
//! Slack's recordings belong to Slack, so Taut has none of its own. It gets each one from Slack when
//! it is first heard, as Slack's client does, and keeps it on this computer.

use std::mem::discriminant;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rune::media::{AudioOutput, AudioOutputSpec, SampleFormat};
use rune_audio::mp3::{Mp3Limits, decode_mp3_into};
use rune_audio::wav::decode_wav;
use taut_slack::Id;
use taut_slack::client::Client;
use taut_slack::model::Message;

use crate::huddle::scenery::SLACK;
use crate::messages::media::network;
use crate::state::State;
use crate::{persist, profile};

/// The largest recording that is worth a try, in bytes.
const LIMIT: usize = 1 << 20;

/// A sound that the user can pick.
pub struct Sound {
    /// What Slack saves.
    pub value: &'static str,
    pub name: &'static str,
    /// Its name on Slack's server, which changes with what is in it.
    file: &'static str,
}

const fn sound(value: &'static str, name: &'static str, file: &'static str) -> Sound {
    Sound { value, name, file }
}

/// Every sound of a message, in Slack's order.
pub const SOUNDS: [Sound; 14] = [
    sound("b2.mp3", "Ding", "b2-5fd58e3"),
    sound("animal_stick.mp3", "Boing", "animal_stick-caaec1f"),
    sound("been_tree.mp3", "Drop", "been_tree-6428cfb"),
    sound(
        "complete_quest_requirement.mp3",
        "Ta-da",
        "complete_quest_requirement-74d22f6",
    ),
    sound("confirm_delivery.mp3", "Plink", "confirm_delivery-7da5529"),
    sound("flitterbug.mp3", "Wow", "flitterbug-a658890"),
    sound(
        "here_you_go_lighter.mp3",
        "Here you go",
        "here_you_go_lighter-313ec4e",
    ),
    sound("hi_flowers_hit.mp3", "Hi", "hi_flowers_hit-8fa995c"),
    sound("knock_brush.mp3", "Knock Brush", "knock_brush-ac2b6e8"),
    sound(
        "save_and_checkout.mp3",
        "Whoa!",
        "save_and_checkout-3792bb8",
    ),
    sound("item_pickup.mp3", "Yoink", "item_pickup-b0e3113"),
    sound("hummus.mp3", "Hummus", "hummus-2e2613c"),
    sound("boop.mp3", "Boop", "boop-0ccd0e9"),
    sound("boop_remix.mp3", "Boop Plus", "boop_remix-fbf4aad"),
];

/// What Slack plays until the user picks another sound.
const USUAL: &str = "knock_brush.mp3";
const USUAL_CALL: &str = "boop_remix.mp3";

/// What happens in the huddle that the user is in.
#[derive(Clone, Copy, Debug)]
pub enum Cue {
    Join {
        own: bool,
    },
    Leave {
        own: bool,
    },
    Mute,
    Unmute,
    /// An effect fills the window.
    Reaction {
        effect: bool,
    },
}

impl Cue {
    /// The recording that Slack plays.
    fn file(self) -> &'static str {
        match self {
            Self::Join { own: true } => "you_joined_call_v2-7029418",
            Self::Join { own: false } => "they_joined_call_v2-570b169",
            Self::Leave { own: true } => "you_left_call_v2-1bc1290",
            Self::Leave { own: false } => "they_left_call_v2-95d3260",
            Self::Mute => "channel_message-a6a20ac",
            Self::Unmute => "channel_message_2x-30383b9",
            Self::Reaction { effect: true } => "save_and_checkout-3792bb8",
            Self::Reaction { effect: false } => "bop_soft-d482391",
        }
    }

    /// For how long the same kind of sound is not heard again, in seconds, so that a crowd that
    /// arrives makes one sound.
    fn rests(self) -> u64 {
        match self {
            Self::Join { .. } | Self::Leave { .. } => 7,
            Self::Mute | Self::Unmute => 0,
            Self::Reaction { .. } => 5,
        }
    }
}

impl Sound {
    pub fn find(value: &str) -> Option<&'static Self> {
        SOUNDS.iter().find(|sound| sound.value == value)
    }

    pub async fn load(&self, client: &Client) -> Option<PathBuf> {
        load(self.file, client).await
    }
}

/// A recording on this computer. The first time, it comes from Slack.
async fn load(file: &str, client: &Client) -> Option<PathBuf> {
    let path = folder()?.join(format!("taut-{file}.wav"));
    if !path.is_file() {
        let url = format!("{SLACK}/{file}.mp3");
        let mp3 = client.download(&url, LIMIT).await.ok()?;
        keep(&path, &wav(&mp3)?).ok()?;
    }
    Some(path)
}

/// Where the recordings are. macOS finds the sound of a notification only in its own folder.
fn folder() -> Option<PathBuf> {
    if taut_banner::PLAYS {
        std::env::home_dir().map(|home| home.join("Library/Sounds"))
    } else {
        persist::default_folder().map(|folder| folder.join("sounds"))
    }
}

/// Writes a file all at once, because two messages can want the same sound.
fn keep(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let next = NEXT.fetch_add(1, Ordering::Relaxed);
    let part = path.with_extension(format!("{}-{next}.part", std::process::id()));
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(&part, bytes)
        .and_then(|()| std::fs::rename(&part, path))
        .inspect_err(|_| drop(std::fs::remove_file(&part)))
}

/// Turns an MP3 file into a WAV file with 16 bits. macOS does not promise to play an MP3 file with
/// a notification.
fn wav(mp3: &[u8]) -> Option<Vec<u8>> {
    let mut samples = Vec::new();
    let info = decode_mp3_into(mp3, &Mp3Limits::default(), &mut samples).ok()?;
    let size = u32::try_from(samples.len() * 2).ok()?;
    let frame = info.channels * 2;
    let mut out = Vec::with_capacity(44 + samples.len() * 2);
    out.extend(b"RIFF");
    out.extend((36 + size).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16_u32.to_le_bytes());
    out.extend(1_u16.to_le_bytes());
    out.extend(info.channels.to_le_bytes());
    out.extend(info.sample_rate.to_le_bytes());
    out.extend((info.sample_rate * u32::from(frame)).to_le_bytes());
    out.extend(frame.to_le_bytes());
    out.extend(16_u16.to_le_bytes());
    out.extend(b"data");
    out.extend(size.to_le_bytes());
    for sample in samples {
        let sample = (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16;
        out.extend(sample.to_le_bytes());
    }
    Some(out)
}

/// Plays a sound, whatever the system says about disturbing the user. A notification goes through
/// `notify` instead.
pub fn play(s: &State, sound: &'static Sound) {
    start(s, sound.file, 1.0);
}

/// Plays a recording at a part of its loudness.
fn start(s: &State, file: &'static str, loudness: f32) {
    if rune::is_headless() {
        return;
    }
    let Some((client, runtime)) = network(s) else {
        return;
    };
    runtime.spawn(async move {
        if let Some(path) = load(file, &client).await {
            play_file(path, loudness);
        }
    });
}

/// Plays on a thread of its own, because a sound card can be slow to open.
pub fn play_file(path: PathBuf, loudness: f32) {
    std::thread::spawn(move || {
        let wav = std::fs::read(path).ok();
        let Some(mut audio) = wav.and_then(|wav| decode_wav(&wav).ok()) else {
            return;
        };
        audio
            .samples
            .iter_mut()
            .for_each(|sample| *sample *= loudness);
        let (rate, channels) = (audio.info.sample_rate, audio.info.channels);
        let frames = audio.samples.len() as f32 / f32::from(channels);
        let spec = AudioOutputSpec::new(SampleFormat::F32, rate, channels)
            .app_name("Taut Native")
            .stream_name("Notification");
        // Without a sound card there is nothing to hear.
        let Ok(output) = AudioOutput::open(spec) else {
            return;
        };
        output.push_f32(&audio.samples).ok();
        output.play();
        output.finish();
        // The output stops when it is dropped. The rest is the delay of the device.
        let lasts = Duration::from_secs_f32(frames / rate as f32);
        std::thread::sleep(lasts + Duration::from_millis(400));
    });
}

/// The sound of a setting, if it has one. An empty value is "None".
pub fn chosen(s: &State, setting: &str) -> Option<&'static Sound> {
    let store = s.store();
    let value = match store.pref_text(setting) {
        "" if store.pref(setting).is_null() => match setting {
            "desktop_sound" => USUAL,
            CALL => USUAL_CALL,
            _ => "",
        },
        value => value,
    };
    Sound::find(value)
}

/// The setting for the sound of an invitation to a huddle.
pub const CALL: &str = "huddle_invite_sound_v2";

fn mutes_huddles(s: &State) -> bool {
    s.store().pref_on("mute_huddle_sounds", false)
}

/// The sound of an invitation to a huddle.
pub fn call(s: &State) -> Option<&'static Sound> {
    chosen(s, CALL).filter(|_| !mutes_huddles(s))
}

/// The sound of something that happens in the user's huddle.
pub fn huddle(s: &mut State, cue: Cue) {
    let reaction = matches!(cue, Cue::Reaction { .. });
    let quiet = reaction && !s.store().pref_on("huddles_reactions_play_sound", false);
    if quiet || mutes_huddles(s) {
        return;
    }
    let now = std::time::Instant::now();
    let last = s.notifier.cues.get(&discriminant(&cue));
    if last.is_some_and(|last| now - *last < Duration::from_secs(cue.rests())) {
        return;
    }
    s.notifier.cues.insert(discriminant(&cue), now);
    // Slack plays reactions softly, because people talk.
    start(s, cue.file(), if reaction { 0.25 } else { 1.0 });
}

pub fn mutes(s: &State) -> bool {
    s.store().pref_on("mute_sounds", false)
}

/// The sound of a notification for this message.
pub fn notify(s: &mut State, channel: &Id, message: &Message) -> Option<&'static Sound> {
    if mutes(s) {
        return None;
    }
    // Slack plays one sound for messages that follow each other.
    let place = (channel.clone(), message.thread_ts);
    let now = std::time::Instant::now();
    let last = s.notifier.heard.insert(place, now);
    if last.is_some_and(|last| now - last < Duration::from_secs(5)) {
        return None;
    }
    let vip = message
        .user
        .as_ref()
        .is_some_and(|id| profile::is_vip(s, id));
    let special = vip.then(|| chosen(s, "priority_desktop_sound")).flatten();
    special.or_else(|| chosen(s, "desktop_sound"))
}

/// The sound for a message that the user sends, or sees arrive.
pub fn message(s: &State, mine: bool) {
    let setting = if mine {
        "a11y_play_sound_for_sent_dm_choice"
    } else {
        "a11y_play_sound_for_incoming_dm_choice"
    };
    if let Some(sound) = chosen(s, setting).filter(|_| !mutes(s)) {
        play(s, sound);
    }
}
