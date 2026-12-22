//! Reads messages in the real window: scrolling, jumping and what arrives meanwhile.

use serde_json::json;
use taut_slack::{Id, Ts};

use super::Spot;
use crate::testing::Window;

/// Where the list is in a window of 1280 by 800.
const LIST: std::ops::Range<f32> = 120.0..690.0;

struct Reader {
    window: Window,
    spot: Spot,
}

impl Reader {
    fn new(channel: &str) -> Self {
        let mut reader = Self {
            window: Window::new(),
            spot: Spot {
                channel: Id::new(""),
                thread: None,
                split: false,
            },
        };
        reader.open(channel);
        reader
    }

    fn open(&mut self, name: &str) {
        let id = {
            let store = self.window.rt.state.store();
            let found = store.channels().find(|channel| *channel.name == *name);
            found.map(|channel| channel.id.clone()).expect(name)
        };
        self.spot.channel = id.clone();
        self.window.run(|s, tx| s.open_channel(&id, tx));
        self.window.until("the channel shows", |s| {
            let store = s.store();
            store
                .timeline(&id)
                .is_some_and(|t| !t.messages.is_empty() && !t.stale)
        });
        self.rest();
    }

    fn rest(&mut self) {
        for _ in 0..30 {
            self.window.frame();
        }
    }

    /// The messages that show whole, from top to bottom, with the top of each.
    fn shown(&self) -> Vec<(Ts, f32)> {
        let mut out: Vec<(Ts, f32)> = Vec::new();
        for element in self.window.rt.elements() {
            let [_, y, _, height] = element.rect;
            let ts = element.key.and_then(|key| Ts::parse(&key));
            if let Some(ts) = ts.filter(|_| y >= LIST.start && y + height <= LIST.end + 20.0) {
                out.push((ts, y));
            }
        }
        out.sort_by(|a, b| a.1.total_cmp(&b.1));
        out
    }

    fn top_of(&self, ts: Ts) -> Option<f32> {
        let key = self.spot.key(ts);
        let elements = self.window.rt.elements().into_iter();
        let mut found = elements.filter(|element| element.key.as_deref() == Some(&*key));
        found.next().map(|element| element.rect[1])
    }

    /// The newest message there is.
    fn newest(&self) -> Ts {
        let store = self.window.rt.state.store();
        let timeline = super::timeline(&store, &self.spot).unwrap();
        timeline.messages.last().unwrap().ts
    }

    fn count(&self) -> usize {
        let store = self.window.rt.state.store();
        super::timeline(&store, &self.spot).unwrap().messages.len()
    }

    fn scroll(&mut self, by: f32) {
        self.window.rt.wheel(700.0, 400.0, by);
        self.window.frame();
    }

    fn say(&mut self, text: &str) -> Ts {
        let mock = self.window.rt.state.mock.as_ref().unwrap();
        let before = self.newest();
        let message = json!({"type": "message", "user": "UADA", "text": text});
        mock.say(&self.spot.channel, message);
        let spot = self.spot.clone();
        self.window.until("the message arrives", |s| {
            let store = s.store();
            let timeline = super::timeline(&store, &spot).unwrap();
            timeline.messages.last().is_some_and(|m| m.ts > before)
        });
        self.rest();
        self.newest()
    }
}

#[test]
fn older_messages_load_above_without_moving_what_shows() {
    let mut reader = Reader::new("general");
    let first = reader.count();
    let mut loads = 0;
    for _ in 0..400 {
        let shown = reader.shown();
        let Some(&(ts, before)) = shown.first() else {
            // One message is taller than the window.
            reader.scroll(60.0);
            continue;
        };
        let count = reader.count();
        reader.scroll(60.0);
        if reader.count() > count {
            loads += 1;
        }
        let after = reader.top_of(ts).expect("a message does not jump away");
        assert!(
            (after - before - 60.0).abs() < 1.0,
            "{ts} went from {before} to {after} with {count} messages"
        );
        std::thread::sleep(std::time::Duration::from_millis(2));
        if loads > 2 {
            break;
        }
    }
    assert!(loads > 0 && reader.count() > first, "older messages load");
}

#[test]
fn a_new_message_shows_only_to_a_reader_at_the_end() {
    let mut reader = Reader::new("general");
    let new = reader.say("At the end");
    assert!(reader.top_of(new).is_some(), "the list follows");

    for _ in 0..10 {
        reader.scroll(60.0);
    }
    reader.rest();
    let before = reader.shown();
    let new = reader.say("While somebody reads above");
    assert_eq!(reader.top_of(new), None);
    assert_eq!(reader.shown(), before, "nothing moves");
}

#[test]
fn a_channel_opens_where_the_reader_left_it() {
    let mut reader = Reader::new("general");
    for _ in 0..30 {
        reader.scroll(60.0);
    }
    reader.rest();
    let before = reader.shown();
    reader.open("code");
    assert!(reader.top_of(reader.newest()).is_some(), "at the end");
    reader.open("general");
    assert_eq!(reader.shown(), before);
}

#[test]
fn a_jump_to_an_old_message_leads_back_to_the_newest() {
    let mut reader = Reader::new("general");
    let newest = reader.newest();
    // Hundreds of messages back, where nothing is loaded.
    let old = {
        let mock = reader.window.rt.state.mock.as_ref().unwrap();
        mock.oldest(&reader.spot.channel, 200)
    };
    let old: Ts = Ts::parse(&old).unwrap();
    let channel = reader.spot.channel.clone();
    reader.window.run(|s, tx| s.open_message(&channel, old, tx));
    reader.window.until("the old message loads", |s| {
        s.store().message(&channel, old).is_some()
    });
    let y = reader.top_of(old).expect("the old message shows");
    assert!((250.0..500.0).contains(&y), "in the middle, not at {y}");
    assert!(reader.window.rt.state.messages.is_marked(&reader.spot, old));

    reader.window.click("jump-end");
    let spot = reader.spot.clone();
    reader.window.until("the newest messages load", |s| {
        let store = s.store();
        !super::timeline(&store, &spot).unwrap().detached
    });
    reader.rest();
    assert!(reader.top_of(newest).is_some(), "back at the end");
}

#[test]
fn sending_from_old_messages_goes_to_the_end() {
    let mut reader = Reader::new("general");
    let old = {
        let mock = reader.window.rt.state.mock.as_ref().unwrap();
        mock.oldest(&reader.spot.channel, 200)
    };
    let old: Ts = Ts::parse(&old).unwrap();
    let channel = reader.spot.channel.clone();
    reader.window.run(|s, tx| s.open_message(&channel, old, tx));
    reader.window.until("the old message loads", |s| {
        s.store().message(&channel, old).is_some()
    });
    reader.window.click("composer");
    reader.window.write("Back again");
    reader.window.press(rune::Key::Enter);
    let spot = reader.spot.clone();
    reader.window.until("the message shows", |s| {
        let store = s.store();
        let timeline = super::timeline(&store, &spot).unwrap();
        let last = timeline.messages.last().unwrap();
        !timeline.detached && last.text == "Back again" && last.delivery == super::Delivery::Sent
    });
    reader.rest();
    assert!(reader.top_of(reader.newest()).is_some(), "at the end");
}

#[test]
fn messages_are_read_when_the_newest_one_shows() {
    let mut reader = Reader::new("code");
    let has_read = |reader: &Reader| {
        let mock = reader.window.rt.state.mock.as_ref().unwrap();
        mock.has_read("U0ME", &reader.spot.channel)
    };
    let wait = |reader: &mut Reader| {
        for _ in 0..40 {
            reader.window.rt.invalidate();
            reader.window.frame();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    wait(&mut reader);
    assert!(has_read(&reader));

    for _ in 0..20 {
        reader.scroll(60.0);
    }
    reader.say("Not seen yet");
    wait(&mut reader);
    assert!(!has_read(&reader), "it is below what shows");
    for _ in 0..40 {
        reader.scroll(-60.0);
    }
    wait(&mut reader);
    assert!(has_read(&reader), "the reader got to it");
}

#[test]
fn messages_of_a_hidden_person_wait_for_a_press() {
    let mut reader = Reader::new("general");
    let ts = reader.say("Nobody <@U0ME> asked");
    let cmds = {
        let state = &mut reader.window.rt.state;
        state.store_mut().set_hidden(&Id::new("UADA"), true)
    };
    reader
        .window
        .run(|s, _| cmds.into_iter().for_each(|cmd| s.send(cmd)));
    reader.rest();
    let texts = |reader: &Reader| {
        let elements = reader.window.rt.elements().into_iter();
        let texts: Vec<String> = elements.filter_map(|element| element.text).collect();
        texts.join("\n")
    };
    let shown = texts(&reader);
    assert!(shown.contains("Someone you hid mentioned you"), "{shown}");
    assert!(!shown.contains("asked"), "{shown}");

    let link = format!("veil-{}", reader.spot.key(ts));
    reader.window.click(&link);
    reader.rest();
    let shown = texts(&reader);
    assert!(shown.contains("Name hidden") && shown.contains("asked"));
    reader.window.click(&link);
    reader.rest();
    assert!(!texts(&reader).contains("asked"));
}

#[test]
fn the_large_card_of_a_link_opens_after_a_rest_and_stays_under_the_pointer() {
    let mut reader = Reader::new("general");
    let page = "https://blog.example.org/pens";
    let mock = reader.window.rt.state.mock.as_ref().unwrap();
    let before = reader.newest();
    let preview = |id: u32, text: &str| json!({"id": id, "from_url": page, "original_url": page, "title": format!("Title {id}"), "text": text});
    let message = json!({"type": "message", "user": "UADA", "text": page,
        "attachments": [preview(1, "Words of the page"), preview(2, "")]});
    mock.say(&reader.spot.channel, message);
    let spot = reader.spot.clone();
    reader.window.until("the message arrives", |s| {
        let store = s.store();
        let timeline = super::timeline(&store, &spot).unwrap();
        timeline.messages.last().is_some_and(|m| m.ts > before)
    });
    reader.rest();
    let ts = reader.newest();
    let middle = |reader: &Reader, key: &str| {
        let elements = reader.window.rt.elements().into_iter();
        let mut found = elements.filter(|element| element.key.as_deref() == Some(key));
        let [x, y, width, height] = found.next()?.rect;
        Some((x + width / 2.0, y + height / 2.0))
    };
    let at = |reader: &mut Reader, (x, y): (f32, f32), secs: f32| {
        reader.window.rt.pointer_move(x, y);
        for _ in 0..(secs * 60.0) as u32 {
            reader.window.frame();
        }
        middle(reader, "glance")
    };
    let link = middle(&reader, &super::glance::key(&spot, ts, 1)).expect("the link has a card");
    let bare = middle(&reader, &super::glance::key(&spot, ts, 2)).expect("so has the other one");
    let away = (900.0, 12.0);
    assert!(at(&mut reader, link, 0.2).is_none(), "it opened at once");
    let card = at(&mut reader, link, 0.3).expect("it opens after a rest");
    assert!(at(&mut reader, card, 1.0).is_some(), "it stays");
    assert!(at(&mut reader, away, 0.5).is_none(), "it closes");
    assert!(
        at(&mut reader, bare, 1.0).is_none(),
        "there is no more to say"
    );
}
