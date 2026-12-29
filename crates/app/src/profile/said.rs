//! How people say their names: the words, and a short recording.

use std::path::PathBuf;
use std::sync::mpsc;

use ruck_huddle::audio::Voice;
use ruck_huddle::clip::{Clip, Recorder};
use ruck_huddle::listen;
use ruck_slack::engine::Source;
use ruck_slack::model::File;
use ruck_slack::{Id, Ts};
use rune::{Cursor, El, FileDialogOptions, Key, KeyEvent, Tx, el, row, text};
use serde_json::{Value, json};

use super::people::People;
use crate::composer::{clip, upload};
use crate::icons::Icon;
use crate::messages::{Spot, media};
use crate::overlay::Overlay;
use crate::state::State;
use crate::{huddle, theme, ui};

/// Slack ends the recording of a name after 10 s, and warns 5 s before.
const LIMIT: f32 = 10.0;
const WARNING: f32 = 5.0;
/// The most that a file of the user can have, in seconds. Slack itself has no limit.
const LONGEST: u32 = 300;
/// How often the waveform moves, in seconds.
const STEP: f64 = 0.05;

/// The part of a profile under the name. A workspace can leave out each element.
#[derive(Clone, Debug, Default)]
pub struct Said {
    section: String,
    /// The id of the element with the title.
    title: Option<String>,
    /// The id of the element with the words. `None` where the user cannot change it.
    words_id: Option<String>,
    pub words: String,
    sound_id: Option<String>,
    /// The recording that Slack has.
    pub file: Option<Id>,
    /// The same, once its details are here.
    pub sound: Option<File>,
}

impl Said {
    fn from_json(section: &Value) -> Self {
        let elements = || section["profileElements"].as_array().into_iter().flatten();
        let find = |key: &str| elements().find(|element| element["elementKey"] == key);
        let id = |element: Option<&Value>| Some(element?["elementId"].as_str()?.to_owned());
        let words = find("Name Pronunciation");
        Self {
            section: section["sectionId"].as_str().unwrap_or_default().to_owned(),
            title: id(find("title")),
            words_id: id(words.filter(|element| element["permissions"]["ui"] == true)),
            words: words
                .and_then(|element| element["text"].as_str())
                .map(|text| ruck_slack::body::calm(text.to_owned()))
                .unwrap_or_default(),
            sound_id: id(find("Name Recording")),
            file: elements()
                .find_map(|element| element["fileId"].as_str())
                .map(Id::new),
            sound: None,
        }
    }

    pub fn has_title(&self) -> bool {
        self.title.is_some()
    }

    pub fn takes_words(&self) -> bool {
        self.words_id.is_some()
    }

    pub fn takes_sound(&self) -> bool {
        self.sound_id.is_some()
    }

    /// What Slack must store for a new title, new words and another recording.
    pub fn change(
        &self,
        title: &str,
        words: &str,
        sound: Option<&Id>,
    ) -> Vec<(&'static str, String)> {
        let line = |id: &Option<String>, line: &str| {
            Some(json!({"element_id": id.as_ref()?, "text": {"text": line}}))
        };
        let sound_id = self.sound_id.as_ref().map(|id| {
            let file = sound.map(|file| json!({"fileId": file}));
            json!({"element_id": id, "file": file})
        });
        let elements = [
            line(&self.title, title),
            line(&self.words_id, words),
            sound_id,
        ];
        let elements: Vec<Value> = elements.into_iter().flatten().collect();
        vec![
            ("section", self.section.clone()),
            ("elements", Value::Array(elements).to_string()),
        ]
    }
}

pub fn load(s: &mut State, user: &Id) {
    let id = user.clone();
    let params = vec![("user", user.to_string())];
    s.ask("users.profile.getSections", params, move |s, result, _| {
        let Ok(answer) = result else { return };
        let sections = &answer["result"]["data"]["user"]["profileSections"];
        let sections = || sections.as_array().into_iter().flatten();
        let find = |kind: &str| sections().find(|section| section["type"] == kind);
        s.profile.about_section = find("ADDITIONAL_INFO")
            .and_then(|section| section["sectionId"].as_str())
            .map(str::to_owned);
        if let Some(people) = find("PEOPLE").and_then(People::from_json) {
            s.profile.people.insert(id.clone(), people);
        } else {
            s.profile.people.remove(&id);
        }
        let Some(header) = find("HEADER") else {
            return;
        };
        let mut said = Said::from_json(header);
        // The old one stays until the new one is known.
        said.sound = s.profile.said.get(&id).and_then(|said| said.sound.clone());
        said.sound = said
            .sound
            .filter(|sound| said.file.as_ref() == Some(&sound.id));
        let missing = said.file.clone().filter(|_| said.sound.is_none());
        s.profile.said.insert(id.clone(), said);
        if let Some(file) = missing {
            fetch(s, file.as_str(), move |s, file| {
                if let Some(said) = s.profile.said.get_mut(&id) {
                    said.sound = Some(file);
                }
            });
        }
    });
}

fn fetch(s: &mut State, file: &str, then: impl FnOnce(&mut State, File) + 'static) {
    let params = vec![("file", file.to_owned())];
    s.ask("files.info", params, move |s, result, _| {
        if let Some(file) = result
            .ok()
            .and_then(|mut answer| serde_json::from_value::<File>(answer["file"].take()).ok())
        {
            then(s, file);
        }
    });
}

/// The player needs a place, and a profile is not in a conversation.
fn play(s: &mut State, file: &File) {
    let nowhere = Spot::new(s, &Id::default(), None);
    media::toggle(s, &nowhere, Ts::default(), file);
}

/// The small speaker beside a name.
pub fn button(s: &State, file: &File) -> El {
    let on = s.messages.media.is_playing(&file.id);
    let file = file.clone();
    ui::icon_button("name-sound", "Play name pronunciation", Icon::Volume)
        .checked(on)
        .children(on.then(|| {
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .radius(6.0)
                .fill(theme::hover())
        }))
        .on_press(move |s: &mut State| play(s, &file))
}

/// The recording in the window that changes the profile.
#[derive(Default)]
pub struct Take {
    pub(super) recorder: Option<Recorder>,
    /// A file of the user that becomes a recording on another thread.
    reading: Option<mpsc::Receiver<Result<Clip, String>>>,
    /// What the user recorded here.
    pub new: Option<clip::Info>,
    /// The upload that runs.
    upload: Option<u64>,
    /// The user recorded or removed something here, so `file` counts and not what Slack has.
    pub changed: bool,
    pub file: Option<File>,
}

impl Take {
    fn removed() -> Self {
        Self {
            changed: true,
            ..Self::default()
        }
    }

    pub fn is_busy(&self) -> bool {
        self.upload.is_some() || self.reading.is_some()
    }
}

fn start(s: &mut State, tx: &mut Tx) {
    let mut devices = huddle::devices(s);
    if let Some(fake) = &mut devices.fake {
        fake.voice = Voice::Mumble(140.0);
    }
    let mut recorder = Recorder::sound();
    recorder.start(devices);
    s.profile.edit.take.recorder = Some(recorder);
    tx.focus("name-stop", false);
    tx.wake_at(tx.clock() + STEP);
}

fn cancel(s: &mut State, tx: &mut Tx) {
    s.profile.edit.take.recorder = None;
    tx.focus("name-record", false);
}

fn finish(s: &mut State, tx: &mut Tx) {
    let Some(recorder) = s.profile.edit.take.recorder.take() else {
        return;
    };
    if recorder.problem().is_some() {
        return s.toast("Ruck cannot use your microphone".to_owned(), tx);
    }
    send(s, recorder.finish());
}

fn send(s: &mut State, clip: Clip) {
    s.profile.edit.take.new = Some(clip::Info {
        seconds: clip.length.as_secs() as u32,
        levels: clip.levels.into(),
    });
    let source = Source::Name(clip.file.into());
    let files = vec![("audio_name_pronunciation.m4a".to_owned(), source)];
    let upload = upload::alone(s, files, |s, result, tx| match result {
        Ok(files) => {
            let Some(id) = files.into_iter().next() else {
                return;
            };
            fetch(s, id.as_str(), |s, file| {
                let take = &mut s.profile.edit.take;
                if take.upload.take().is_some() {
                    take.changed = true;
                    take.file = Some(file);
                }
            });
        }
        Err(error) => {
            s.profile.edit.take = Take::default();
            s.toast(format!("Could not send the recording: {error}"), tx);
        }
    });
    s.profile.edit.take.upload = Some(upload);
}

fn pick(_: &mut State, tx: &mut Tx) {
    let options = FileDialogOptions {
        title: "Choose an audio file".into(),
        ..FileDialogOptions::default()
    };
    tx.open_files(options, |s: &mut State, answer, tx| match answer {
        Ok(paths) => {
            if let Some(path) = paths.and_then(|paths| paths.into_iter().next()) {
                read(s, path);
            }
        }
        Err(error) => s.toast(format!("The file picker did not open: {error}"), tx),
    });
}

pub(super) fn read(s: &mut State, path: PathBuf) {
    let (give, take) = mpsc::channel();
    let waker = s.waker.clone();
    std::thread::spawn(move || {
        give.send(listen::read(&path, LONGEST)).ok();
        if let Some(waker) = waker {
            waker();
        }
    });
    s.profile.edit.take.reading = Some(take);
}

/// Moves the waveform, and takes a file that was read. Returns whether something visible changed.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let reading = s.profile.edit.take.reading.as_ref();
    if let Some(result) = reading.and_then(|reading| reading.try_recv().ok()) {
        s.profile.edit.take.reading = None;
        match result {
            Ok(clip) => send(s, clip),
            Err(problem) => s.toast(problem, tx),
        }
        return true;
    }
    let Some(recorder) = &s.profile.edit.take.recorder else {
        return false;
    };
    if !matches!(s.overlay, Some(Overlay::Profile)) {
        s.profile.edit.take.recorder = None;
        return true;
    }
    if recorder.length().as_secs_f32() >= LIMIT || recorder.problem().is_some() {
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

/// The button that records, the recorder, or the recording.
pub fn field(s: &State) -> El {
    let take = &s.profile.edit.take;
    if let Some(recorder) = &take.recorder {
        return recorder_view(recorder);
    }
    let file = if take.changed || take.is_busy() {
        take.file.clone()
    } else {
        let said = s.profile.said.get(&s.store().me);
        said.and_then(|said| said.sound.clone())
    };
    if take.reading.is_some() {
        return text("Reading the file…")
            .font(theme::BODY)
            .color(theme::muted())
            .h(36.0);
    }
    if file.is_none() && take.new.is_none() {
        return row()
            .gap(8.0)
            .child(
                ui::icon_text_button("name-record", Icon::Mic, "Record Audio Clip").on_press(start),
            )
            .child(
                ui::icon_text_button("name-upload", Icon::Upload, "Upload audio").on_press(pick),
            );
    }
    let on = file
        .as_ref()
        .is_some_and(|file| s.messages.media.is_playing(&file.id));
    let button = el()
        .key("name-play")
        .role("button")
        .label(if on { "Pause" } else { "Play" })
        .size(34.0, 34.0)
        .center()
        .radius(17.0)
        .fill(media::PLAYED)
        .child(if on { Icon::Pause } else { Icon::Play }.el(18.0, theme::white(1.0)));
    let sound = match (&take.new, &file) {
        (Some(info), _) => clip::card(info),
        (None, Some(file)) => clip::card(&clip::Info {
            seconds: (file.duration_ms / 1000) as u32,
            levels: file
                .audio_wave_samples
                .iter()
                .map(|loud| loud / 100.0)
                .collect(),
        }),
        (None, None) => el(),
    };
    let button = match file {
        Some(file) => button
            .cursor(Cursor::Pointer)
            .hover_brightness(1.1)
            .on_press(move |s: &mut State| play(s, &file)),
        None => button.opacity(0.5),
    };
    row()
        .key("name-sound-card")
        .w_full()
        .h(60.0)
        .px(12.0)
        .gap(12.0)
        .center_y()
        .radius(12.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .child(button)
        .child(sound)
        .child(rune::spacer())
        .child(if take.is_busy() {
            text("Sending…").font(theme::LABEL).color(theme::muted())
        } else {
            ui::icon_button("name-remove", "Remove recording", Icon::Close)
                .on_press(|s: &mut State| s.profile.edit.take = Take::removed())
        })
}

fn recorder_view(recorder: &Recorder) -> El {
    let seconds = recorder.length().as_secs_f32();
    let levels = recorder.levels();
    let bars = levels
        .chunks(3)
        .map(|part| part.iter().copied().fold(0.0, f32::max));
    let bars: Vec<f32> = bars.collect();
    let color = if seconds > LIMIT - WARNING {
        theme::danger()
    } else {
        theme::text()
    };
    let strip = row()
        .h(36.0)
        .w(211.0)
        .pl(12.0)
        .pr(16.0)
        .gap(16.0)
        .center_y()
        .radius(4.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .child(clip::waveform(&bars, 32.0).grow(1.0))
        .child(
            text(format!("0:{:02}", seconds as u32))
                .font(theme::LABEL_BOLD)
                .color(color),
        );
    row()
        .key("name-recorder")
        .role("group")
        .label("Recording")
        .gap(12.0)
        .center_y()
        .on_key(on_key)
        .child(
            ui::tile_button(
                "name-cancel",
                "Cancel recording",
                Icon::Close,
                theme::surface(),
            )
            .size(36.0, 36.0)
            .on_press(cancel),
        )
        .child(strip)
        .child(
            ui::tile_button("name-stop", "Stop recording", Icon::Check, theme::link())
                .size(36.0, 36.0)
                .on_press(finish),
        )
}

/// The link on the user's own profile where nothing is known.
pub fn add_link() -> El {
    ui::link("name-add", "+ Add name pronunciation")
        .on_press(|s: &mut State, tx: &mut Tx| super::edit::open_at(s, "name_pronunciation", tx))
}

#[test]
fn marks_in_name_pronunciation_stay_near_the_line() {
    let said = Said::from_json(&json!({"profileElements": [{
        "elementKey": "Name Pronunciation",
        "text": format!("A{}be\u{301}", "\u{302}".repeat(200))
    }]}));
    assert_eq!(said.words, "A\u{302}\u{302}\u{302}be\u{301}");
}
