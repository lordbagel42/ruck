//! Voice messages: the recorder in the foot of the message box.

use std::sync::Arc;

use rune::{El, Key, KeyEvent, Tx, el, row, text};
use taut_huddle::audio::Voice;
use taut_huddle::clip::Recorder;
use taut_slack::engine::Source;

use super::{Spot, upload};
use crate::icons::Icon;
use crate::state::State;
use crate::{huddle, theme, ui};

/// Slack ends a voice message after 5 minutes, and warns 10 s before.
const LIMIT: f32 = 300.0;
const WARNING: f32 = 10.0;
/// How often the waveform moves, in seconds.
const STEP: f64 = 0.05;
/// The bars are 2 points wide, with 2 points between them.
const BAR: f32 = 4.0;

struct Recording {
    spot: Spot,
    recorder: Recorder,
}

#[derive(Default)]
pub struct Ui {
    recording: Option<Recording>,
    looked: bool,
}

impl Ui {
    pub fn is_recording(&self) -> bool {
        self.recording.is_some()
    }
}

/// What the message box shows about a voice message.
#[derive(Clone, Debug)]
pub struct Info {
    pub seconds: u32,
    pub levels: Arc<[f32]>,
}

pub fn records(s: &State, spot: &Spot) -> bool {
    let recording = s.composer.clip.recording.as_ref();
    recording.is_some_and(|recording| recording.spot == *spot)
}

pub fn start(s: &mut State, spot: &Spot, tx: &mut Tx) {
    let mut devices = huddle::devices(s);
    if let Some(fake) = &mut devices.fake {
        fake.voice = Voice::Mumble(140.0);
    }
    let mut recorder = Recorder::sound();
    recorder.start(devices);
    s.composer.clip.recording = Some(Recording {
        spot: spot.clone(),
        recorder,
    });
    tx.focus("clip-stop", false);
    tx.wake_at(tx.clock() + STEP);
}

fn cancel(s: &mut State, tx: &mut Tx) {
    if let Some(recording) = s.composer.clip.recording.take() {
        tx.focus(super::key(&recording.spot), false);
    }
}

fn finish(s: &mut State, tx: &mut Tx) {
    let Some(Recording { spot, recorder }) = s.composer.clip.recording.take() else {
        return;
    };
    if recorder.problem().is_some() {
        s.toast("Ruck cannot use your microphone".to_owned(), tx);
        return tx.focus(super::key(&spot), false);
    }
    let clip = recorder.finish();
    let info = Info {
        seconds: clip.length.as_secs() as u32,
        levels: clip.levels.into(),
    };
    let source = Source::Clip(clip.file.into());
    let files = vec![("audio_message.m4a".to_owned(), source)];
    upload::attach(s, &spot, files, tx);
    if let Some(file) = s.composer.draft_mut(&spot).files.last_mut() {
        file.clip = Some(info);
    }
}

/// Moves the waveform. Returns whether something visible changed.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    // The button for voice messages needs a microphone. The search for one uses much time of the
    // processor, so the first frame goes first.
    if !s.composer.clip.looked && s.store().booted {
        s.composer.clip.looked = true;
        huddle::look_for_devices(s);
    }
    let Some(recording) = &s.composer.clip.recording else {
        return false;
    };
    let long = recording.recorder.length().as_secs_f32() >= LIMIT;
    if long || recording.recorder.problem().is_some() {
        finish(s, tx);
        return true;
    }
    tx.wake_at(now + STEP);
    true
}

fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let escape = event.key == Key::Escape;
    if escape {
        cancel(s, tx);
    }
    escape
}

fn time(seconds: u32) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// The recorder, which takes the place of the buttons.
pub fn view(s: &State) -> Option<El> {
    let recording = s.composer.clip.recording.as_ref()?;
    let seconds = recording.recorder.length().as_secs_f32();
    let levels = recording.recorder.levels();
    // Each bar is the loudest sound of 60 ms, and the newest is at the right.
    let bars = levels
        .chunks(3)
        .map(|part| part.iter().copied().fold(0.0, f32::max));
    let bars: Vec<f32> = bars.collect();
    let spoken = text(time(seconds as u32)).font(theme::BODY);
    let color = if seconds > LIMIT - WARNING {
        theme::danger()
    } else {
        theme::text()
    };
    Some(
        row()
            .key("clip")
            .role("group")
            .label("Recording")
            .grow(1.0)
            .shrink()
            .gap(4.0)
            .center_y()
            .on_key(on_key)
            .child(
                row()
                    .grow(1.0)
                    .shrink()
                    .h(28.0)
                    .pl(7.0)
                    .pr(4.0)
                    .gap(8.0)
                    .center_y()
                    .child(text("Recording").font(theme::LABEL).color(theme::faint()))
                    .child(waveform(&bars, 28.0).grow(1.0))
                    .child(spoken.color(color)),
            )
            .child(
                ui::tile_button("clip-cancel", "Cancel recording", Icon::Close, theme::red())
                    .on_press(cancel),
            )
            .child(
                ui::tile_button("clip-stop", "Stop recording", Icon::Check, theme::SEND)
                    .on_press(finish),
            ),
    )
}

/// Bars for sound. It shows the last ones that fit.
pub fn waveform(levels: &[f32], height: f32) -> El {
    /// More than a wide window can show.
    const MOST: usize = 600;
    let levels = &levels[levels.len().saturating_sub(MOST)..];
    let bars = levels.iter().map(|level| {
        el().size(2.0, (height * level).max(2.0))
            .radius(1.0)
            .fill(theme::text())
    });
    // The row is as wide as its bars, and its start is cut off.
    let width = levels.len() as f32 * BAR;
    el().w(0.0).h(height).clip_rounded(0.0).child(
        row()
            .pin(None, Some(0.0), Some(0.0), None)
            .size(width, height)
            .gap(BAR - 2.0)
            .center_y()
            .children(bars),
    )
}

/// The waveform and the length of a voice message that waits to be sent.
pub fn card(info: &Info) -> El {
    const BARS: usize = 34;
    let part = info.levels.len().div_ceil(BARS).max(1);
    let bars = info.levels.chunks(part);
    let bars: Vec<f32> = bars
        .map(|part| part.iter().copied().fold(0.0, f32::max))
        .collect();
    row()
        .gap(10.0)
        .center_y()
        .child(waveform(&bars, 28.0).w(BARS as f32 * BAR))
        .child(
            text(time(info.seconds))
                .font(theme::LABEL)
                .color(theme::muted()),
        )
}

#[cfg(test)]
pub fn length(s: &State) -> Option<std::time::Duration> {
    let recording = s.composer.clip.recording.as_ref();
    recording.map(|recording| recording.recorder.length())
}
