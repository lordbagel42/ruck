//! Short sounds, made from a few notes. Slack's own recordings belong to Slack, so these share
//! only their names, which keeps the setting the same in every app of the user.

use std::time::Duration;

use rune::media::{AudioOutput, AudioOutputSpec, SampleFormat};
use taut_slack::Id;
use taut_slack::model::Message;

use crate::profile;
use crate::state::State;

const RATE: u32 = 48_000;
/// How loud the loudest moment is.
const LEVEL: f32 = 0.35;

pub struct Sound {
    /// What Slack saves.
    pub value: &'static str,
    pub name: &'static str,
    notes: &'static [Note],
}

struct Note {
    /// Seconds from the start of the sound.
    at: f32,
    lasts: f32,
    /// The pitch slides between these, in hertz.
    from: f32,
    to: f32,
    tone: Tone,
}

#[derive(Clone, Copy)]
enum Tone {
    /// Rings, and fades slowly.
    Bell,
    /// Short and dry.
    Wood,
    /// Holds its level, as somebody who hums.
    Voice,
}

const fn note(at: f32, lasts: f32, from: f32, to: f32, tone: Tone) -> Note {
    Note {
        at,
        lasts,
        from,
        to,
        tone,
    }
}

const fn sound(value: &'static str, name: &'static str, notes: &'static [Note]) -> Sound {
    Sound { value, name, notes }
}

/// Every sound of a message, in Slack's order.
pub const SOUNDS: [Sound; 14] = {
    use Tone::{Bell, Voice, Wood};
    [
        sound("b2.mp3", "Ding", &[note(0.0, 0.9, 1568.0, 1568.0, Bell)]),
        sound(
            "animal_stick.mp3",
            "Boing",
            &[
                note(0.0, 0.16, 180.0, 420.0, Voice),
                note(0.16, 0.28, 420.0, 240.0, Voice),
            ],
        ),
        sound(
            "been_tree.mp3",
            "Drop",
            &[note(0.0, 0.22, 520.0, 1250.0, Wood)],
        ),
        sound(
            "complete_quest_requirement.mp3",
            "Ta-da",
            &[
                note(0.0, 0.14, 587.3, 587.3, Voice),
                note(0.16, 0.7, 784.0, 784.0, Bell),
                note(0.16, 0.7, 987.8, 987.8, Bell),
                note(0.16, 0.7, 1174.7, 1174.7, Bell),
            ],
        ),
        sound(
            "confirm_delivery.mp3",
            "Plink",
            &[note(0.0, 0.35, 2093.0, 2093.0, Bell)],
        ),
        sound(
            "flitterbug.mp3",
            "Wow",
            &[
                note(0.0, 0.2, 260.0, 560.0, Voice),
                note(0.2, 0.3, 560.0, 230.0, Voice),
            ],
        ),
        sound(
            "here_you_go_lighter.mp3",
            "Here you go",
            &[
                note(0.0, 0.12, 659.3, 659.3, Wood),
                note(0.11, 0.12, 784.0, 784.0, Wood),
                note(0.22, 0.4, 1046.5, 1046.5, Bell),
            ],
        ),
        sound(
            "hi_flowers_hit.mp3",
            "Hi",
            &[note(0.0, 0.3, 740.0, 554.4, Voice)],
        ),
        sound(
            "knock_brush.mp3",
            "Knock Brush",
            &[
                note(0.0, 0.09, 340.0, 300.0, Wood),
                note(0.11, 0.09, 340.0, 300.0, Wood),
                note(0.22, 0.16, 510.0, 450.0, Wood),
            ],
        ),
        sound(
            "save_and_checkout.mp3",
            "Whoa!",
            &[
                note(0.0, 0.18, 480.0, 700.0, Voice),
                note(0.18, 0.36, 700.0, 330.0, Voice),
            ],
        ),
        sound(
            "item_pickup.mp3",
            "Yoink",
            &[note(0.0, 0.18, 300.0, 1300.0, Voice)],
        ),
        sound(
            "hummus.mp3",
            "Hummus",
            &[
                note(0.0, 0.18, 392.0, 392.0, Voice),
                note(0.2, 0.26, 329.6, 311.1, Voice),
            ],
        ),
        sound("boop.mp3", "Boop", &[note(0.0, 0.2, 440.0, 415.0, Voice)]),
        sound(
            "boop_remix.mp3",
            "Boop Plus",
            &[
                note(0.0, 0.16, 440.0, 415.0, Voice),
                note(0.18, 0.3, 587.3, 554.4, Voice),
            ],
        ),
    ]
};

/// What Slack plays until the user picks another sound.
const USUAL: &str = "knock_brush.mp3";
const USUAL_CALL: &str = "boop_remix.mp3";

/// What happens in the huddle that the user is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Cue {
    Join,
    Leave,
    Mute,
    Unmute,
    Reaction,
}

impl Cue {
    fn sound(self) -> &'static Sound {
        use Tone::{Bell, Voice, Wood};
        const JOIN: Sound = sound(
            "",
            "",
            &[
                note(0.0, 0.14, 392.0, 392.0, Voice),
                note(0.12, 0.4, 587.3, 587.3, Bell),
            ],
        );
        const LEAVE: Sound = sound(
            "",
            "",
            &[
                note(0.0, 0.14, 587.3, 587.3, Voice),
                note(0.12, 0.4, 392.0, 392.0, Bell),
            ],
        );
        const MUTE: Sound = sound("", "", &[note(0.0, 0.12, 330.0, 262.0, Wood)]);
        const UNMUTE: Sound = sound("", "", &[note(0.0, 0.12, 392.0, 494.0, Wood)]);
        const REACTION: Sound = sound("", "", &[note(0.0, 0.16, 880.0, 1175.0, Bell)]);
        match self {
            Self::Join => &JOIN,
            Self::Leave => &LEAVE,
            Self::Mute => &MUTE,
            Self::Unmute => &UNMUTE,
            Self::Reaction => &REACTION,
        }
    }

    /// For how long the same sound is not heard again, in seconds, so that a crowd that arrives
    /// makes one sound.
    fn rests(self) -> u64 {
        match self {
            Self::Join | Self::Leave => 7,
            Self::Mute | Self::Unmute => 0,
            Self::Reaction => 5,
        }
    }
}

impl Sound {
    pub fn find(value: &str) -> Option<&'static Self> {
        SOUNDS.iter().find(|sound| sound.value == value)
    }

    /// The samples of the sound, one channel.
    fn samples(&self) -> Vec<f32> {
        let rate = RATE as f32;
        let ends = self.notes.iter().map(|note| note.at + note.lasts);
        let length = ends.fold(0.0, f32::max);
        let mut out = vec![0.0_f32; (length * rate) as usize];
        for note in self.notes {
            let count = (note.lasts * rate) as usize;
            let mut phase = 0.0_f32;
            let start = (note.at * rate) as usize;
            for (at, sample) in out.iter_mut().skip(start).take(count).enumerate() {
                let part = at as f32 / count as f32;
                phase = (phase + (note.from + (note.to - note.from) * part) / rate).fract();
                let wave = |times: f32| (phase * times * std::f32::consts::TAU).sin();
                // A start and an end without a click.
                let edge = (part * count as f32 / 150.0).min(1.0) * ((1.0 - part) * 12.0).min(1.0);
                *sample += edge
                    * match note.tone {
                        Tone::Bell => {
                            (-5.0 * part).exp()
                                * (wave(1.0)
                                    + 0.35 * (-6.0 * part).exp() * wave(3.0)
                                    + 0.15 * (-12.0 * part).exp() * wave(5.0))
                        }
                        Tone::Wood => {
                            (-7.0 * part).exp()
                                * (wave(1.0) + 0.5 * (-20.0 * part).exp() * wave(3.0))
                        }
                        Tone::Voice => {
                            (1.0 - part * 0.6) * (wave(1.0) + 0.3 * wave(2.0) + 0.12 * wave(3.0))
                        }
                    };
            }
        }
        let loudest = out.iter().fold(0.01, |most: f32, it| most.max(it.abs()));
        for sample in &mut out {
            *sample *= LEVEL / loudest;
        }
        out
    }

    /// Plays on a thread of its own, because a sound card can be slow to open.
    pub fn play(&'static self) {
        self.play_at(1.0);
    }

    /// Plays at a part of the usual loudness.
    fn play_at(&'static self, loudness: f32) {
        if rune::is_headless() {
            return;
        }
        std::thread::spawn(move || {
            let mut samples = self.samples();
            samples.iter_mut().for_each(|sample| *sample *= loudness);
            let lasts = Duration::from_secs_f32(samples.len() as f32 / RATE as f32);
            let spec = AudioOutputSpec::new(SampleFormat::F32, RATE, 1)
                .app_name("Taut")
                .stream_name("Notification");
            // Without a sound card there is nothing to hear.
            let Ok(output) = AudioOutput::open(spec) else {
                return;
            };
            output.push_f32(&samples).ok();
            output.play();
            output.finish();
            // The output stops when it is dropped. The rest is the delay of the device.
            std::thread::sleep(lasts + Duration::from_millis(400));
        });
    }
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
pub fn call(s: &State) {
    if let Some(sound) = chosen(s, CALL).filter(|_| !mutes_huddles(s)) {
        sound.play();
    }
}

/// The sound of something that happens in the user's huddle.
pub fn huddle(s: &mut State, cue: Cue) {
    let quiet = cue == Cue::Reaction && !s.store().pref_on("huddles_reactions_play_sound", false);
    if quiet || mutes_huddles(s) {
        return;
    }
    let now = std::time::Instant::now();
    let last = s.notifier.cues.get(&cue);
    if last.is_some_and(|last| now - *last < Duration::from_secs(cue.rests())) {
        return;
    }
    s.notifier.cues.insert(cue, now);
    // Slack plays reactions softly, because people talk.
    cue.sound()
        .play_at(if cue == Cue::Reaction { 0.25 } else { 1.0 });
}

pub fn mutes(s: &State) -> bool {
    s.store().pref_on("mute_sounds", false)
}

/// The sound of a notification for this message.
pub fn notify(s: &mut State, channel: &Id, message: &Message) {
    if mutes(s) {
        return;
    }
    // Slack plays one sound for messages that follow each other.
    let place = (channel.clone(), message.thread_ts);
    let now = std::time::Instant::now();
    let last = s.notifier.heard.insert(place, now);
    if last.is_some_and(|last| now - last < Duration::from_secs(5)) {
        return;
    }
    let vip = message
        .user
        .as_ref()
        .is_some_and(|id| profile::is_vip(s, id));
    let special = vip.then(|| chosen(s, "priority_desktop_sound")).flatten();
    if let Some(sound) = special.or_else(|| chosen(s, "desktop_sound")) {
        sound.play();
    }
}

/// The sound for a message that the user sends, or sees arrive.
pub fn message(s: &State, mine: bool) {
    let setting = if mine {
        "a11y_play_sound_for_sent_dm_choice"
    } else {
        "a11y_play_sound_for_incoming_dm_choice"
    };
    if let Some(sound) = chosen(s, setting).filter(|_| !mutes(s)) {
        sound.play();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sound_is_short_and_ends_quietly() {
        for sound in &SOUNDS {
            let samples = sound.samples();
            let name = sound.name;
            assert!(samples.len() > 4_000 && samples.len() < 50_000, "{name}");
            let loudest = samples.iter().fold(0.0, |most: f32, it| most.max(it.abs()));
            assert!((loudest - LEVEL).abs() < 0.001, "{name} {loudest}");
            assert!(samples[0].abs() < 0.01, "{name}");
            assert!(samples[samples.len() - 1].abs() < 0.01, "{name}");
        }
    }
}
