//! Reads messages in the real window: scrolling, jumping and what arrives meanwhile.

use std::sync::Arc;

use ruck_slack::body::{Block, Inline};
use ruck_slack::model::Message;
use ruck_slack::{Event, Id, Ts};
use rune::Key;
use serde_json::{Value, json};

use super::Spot;
use crate::shell_tests::texts;
use crate::state::State;
use crate::testing::Window;

/// Where the list is in a window of 1280 by 800.
const LIST: std::ops::Range<f32> = 120.0..690.0;

struct Reader {
    window: Window,
    spot: Spot,
}

impl Reader {
    fn new(channel: &str) -> Self {
        Self::on(Window::new(), channel)
    }

    fn on(window: Window, channel: &str) -> Self {
        let mut reader = Self {
            window,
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

    /// The oldest message that is loaded.
    fn oldest(&self) -> Option<Ts> {
        let store = self.window.rt.state.store();
        let messages = &super::timeline(&store, &self.spot)?.messages;
        messages.first().map(|message| message.ts)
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
        self.post(json!({"type": "message", "user": "UADA", "text": text}))
    }

    fn post(&mut self, message: Value) -> Ts {
        let mock = self.window.rt.state.mock.as_ref().unwrap();
        let before = self.newest();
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

/// Slack sends a file of a changed message as an ID only, until the client asks for it.
#[test]
fn a_file_placeholder_loads_its_full_record() {
    let mut reader = Reader::new("general");
    let channel = reader.spot.channel.clone();
    let image = {
        let store = reader.window.rt.state.store();
        let mut files = store
            .timeline(&channel)
            .unwrap()
            .messages
            .iter()
            .flat_map(|message| message.files.iter());
        files
            .find(|file| file.is_image())
            .map(|file| file.id.clone())
            .expect("a picture among the loaded messages")
    };
    let stub = json!({"id": image, "file_access": "check_file_info", "filetype": "png"});
    let ts = reader.post(json!({
        "type": "message", "user": "UADA", "text": "look", "files": [stub]
    }));
    let id = image.clone();
    reader.window.until("the file loads", |s| {
        let store = s.store();
        let file = store
            .message(&channel, ts)
            .and_then(|message| message.files.iter().find(|file| file.id == id))
            .expect("the file stays in the message");
        file.mimetype == "image/png" && !file.url_private.is_empty()
    });
    let trouble = reader
        .window
        .rt
        .state
        .store()
        .message(&channel, ts)
        .unwrap()
        .files[0]
        .trouble();
    assert_eq!(trouble, None);
    reader.rest();
    let words = texts(&reader.window);
    assert!(
        !words
            .iter()
            .any(|it| it == "This file can\u{2019}t be displayed.")
    );
}

/// Slack leaves room between words and the name of a file, and none between a person and it.
#[test]
fn a_file_without_words_stands_right_under_its_author() {
    let mut reader = Reader::new("general");
    // Slack's own places for the middle of the name, from the top of the photo.
    for (user, words, name, middle) in [
        ("UBRAM", "", "alone.png", 29.75),
        ("UCHIYO", "Look at this", "below.png", 56.25),
    ] {
        let file = json!({"id": name, "name": name, "mimetype": "image/png", "thumb_360": "x"});
        let ts = reader.post(json!({"user": user, "text": words, "files": [file]}));
        let rect = |key: String| {
            let mut all = reader.window.rt.elements().into_iter();
            all.find(|it| it.key.as_ref() == Some(&key))
                .expect(&key)
                .rect
        };
        let photo = rect(format!("photo-{}", reader.spot.key(ts)));
        let title = rect(format!("fold-{name}"));
        let found = title[1] + title[3] / 2.0 - photo[1];
        assert!(
            (found - middle).abs() < 0.6,
            "{name}: {found}, not {middle}"
        );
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
        let (count, oldest) = (reader.count(), reader.oldest());
        reader.scroll(60.0);
        if reader.count() > count {
            loads += 1;
        }
        let after = reader.top_of(ts).expect("a message does not jump away");
        let moved = after - before;
        // On a slow machine the reader comes to the top before the next page does.
        let at_top = reader.shown().iter().any(|(one, _)| Some(*one) == oldest);
        assert!(
            (moved - 60.0).abs() < 1.0 || at_top && (0.0..60.0).contains(&moved),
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
fn reading_and_writing_go_on_after_a_time_without_a_network() {
    let mut reader = Reader::new("general");
    let network = |reader: &Reader, offline: bool| {
        let mock = reader.window.rt.state.mock.as_ref().unwrap();
        mock.set_network(&json!({"offline": offline}));
    };
    let shows = |reader: &Reader, words: &str| {
        let mut all = texts(&reader.window).into_iter();
        all.any(|text| text.contains(words))
    };
    network(&reader, true);
    reader.window.until("Ruck is offline", |s| s.link.offline);
    let count = reader.count();
    while !shows(&reader, "Go online to load more messages.") {
        reader.scroll(200.0);
    }
    // Enter keeps the text, and says why.
    reader.window.click("composer");
    reader.window.write("later then");
    reader.window.press(Key::Enter);
    reader.rest();
    assert!(shows(&reader, "as soon as you’re back online"));
    assert!(shows(&reader, "so messages can’t be sent yet"));
    assert_eq!(reader.count(), count);

    // Ruck gives up on the page, and the reader rests where it would be.
    let spot = reader.spot.clone();
    reader.window.until("the page fails", |s| {
        let store = s.store();
        super::timeline(&store, &spot).unwrap().page_error.is_some()
    });

    network(&reader, false);
    reader.window.until("Ruck is online", |s| !s.link.offline);
    // The page comes by itself.
    reader.window.until("older messages load", |s| {
        super::timeline(&s.store(), &spot).unwrap().messages.len() > count
    });
    reader.window.press(Key::Enter);
    reader.window.until("the message is sent", |s| {
        let store = s.store();
        let messages = &super::timeline(&store, &spot).unwrap().messages;
        messages
            .last()
            .is_some_and(|m| m.text == "later then" && m.is_sent())
    });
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

/// Nobody knows what the user has read of a thread that they do not follow.
#[test]
fn a_thread_opens_at_its_start_and_then_where_the_reader_left_it() {
    let mut reader = Reader::new("cats");
    let root = reader.say("How do you call them?");
    let channel = reader.spot.channel.clone();
    let mock = reader.window.rt.state.mock.as_ref().unwrap();
    for at in 0..40 {
        let (user, text) = (["UADA", "UZOE"][at % 2], format!("Name {at}"));
        let root = root.to_string();
        let reply = json!({"type": "message", "user": user, "text": text, "thread_ts": root});
        mock.say(&channel, reply);
    }
    reader.rest();
    let open = |reader: &mut Reader| {
        reader.window.run(|s, tx| s.open_thread(&channel, root, tx));
        reader.spot.thread = Some(root);
        reader.window.until("the thread loads", |s| {
            let store = s.store();
            let thread = store.thread(&channel, root);
            thread.is_some_and(|thread| thread.messages.len() == 41)
        });
        reader.rest();
    };
    let close = |reader: &mut Reader| {
        reader.window.run(|s, tx| s.open_pane(None, tx));
        reader.rest();
    };
    let top = |reader: &Reader, name: &str| {
        let elements = reader.window.rt.elements().into_iter();
        let mut found = elements.filter(|element| element.text.as_deref() == Some(name));
        let top = found.next().map(|element| element.rect[1]);
        top.filter(|top| LIST.contains(top))
    };
    let wheel = |reader: &mut Reader, by: f32| {
        for _ in 0..40 {
            reader.window.rt.wheel(1100.0, 400.0, by);
            reader.window.frame();
        }
        reader.rest();
    };
    open(&mut reader);
    assert!(reader.top_of(root).is_some_and(|top| top > LIST.start));
    close(&mut reader);

    open(&mut reader);
    wheel(&mut reader, -10.0);
    let middle = top(&reader, "Name 10");
    assert!(middle.is_some() && top(&reader, "Name 0").is_none());
    close(&mut reader);
    open(&mut reader);
    assert_eq!(top(&reader, "Name 10"), middle);

    wheel(&mut reader, -100.0);
    close(&mut reader);
    open(&mut reader);
    assert!(top(&reader, "Name 39").is_some());
}

#[test]
fn a_picture_opens_with_its_thread_and_gives_the_pane_back() {
    let mut reader = Reader::new("ship");
    let channel = reader.spot.channel.clone();
    let (root, file) = {
        let store = reader.window.rt.state.store();
        let mut messages = store.timeline(&channel).unwrap().messages.iter();
        let found = messages.find(|m| m.reply_count > 0 && !m.files.is_empty());
        let message = found.expect("a picture with replies");
        (message.ts, message.files[0].id.clone())
    };
    let size = |reader: &Reader, name: &str| {
        let elements = reader.window.rt.elements().into_iter();
        let mut found = elements.filter(|it| it.label.as_deref() == Some(name));
        found.next().map(|it| it.rect[2])
    };
    let has = |reader: &Reader, key: &str| {
        let mut elements = reader.window.rt.elements().into_iter();
        elements.any(|it| it.key.as_deref() == Some(key))
    };
    reader.window.run(|s, tx| s.open_thread(&channel, root, tx));
    reader.rest();
    reader
        .window
        .run(|s, tx| super::viewer::open(s, &channel, root, &file, tx));
    reader.window.until("the thread loads", |s| {
        let store = s.store();
        let thread = store.thread(&channel, root);
        thread.is_some_and(|thread| thread.messages.len() == 5)
    });
    reader.rest();

    // A press shows more of the picture, and the next one all of it.
    assert!(!has(&reader, "zoom-fit"));
    reader.window.click_at(490.0, 400.0);
    reader.rest();
    assert!(has(&reader, "zoom-fit"));
    reader.window.click_at(490.0, 400.0);
    reader.rest();
    assert!(!has(&reader, "zoom-fit"));

    // The picture of a reply is the next one, and it is the last.
    reader.window.click("next");
    reader.rest();
    assert!(size(&reader, "Media viewer, evening.png").is_some());
    assert!(has(&reader, "previous") && !has(&reader, "next"));

    reader.window.click(&format!("composer-{root}"));
    reader.window.write("Both are good");
    reader.window.press(Key::Enter);
    reader.window.until("the reply is sent", |s| {
        let store = s.store();
        let reply = store.thread(&channel, root).unwrap().messages.last();
        reply.is_some_and(|m| m.text == "Both are good" && m.is_sent())
    });

    // The pane below has the same thread and one message box again.
    reader.window.press(Key::Escape);
    reader.rest();
    assert!(!has(&reader, "viewer"));
    let shown = texts(&reader.window);
    assert!(shown.iter().any(|text| text.contains("Both are good")));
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
    assert!(
        reader
            .window
            .rt
            .state
            .messages
            .marked(&reader.spot, old)
            .is_some()
    );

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
fn a_search_result_shows_its_message_in_the_channel_that_was_open() {
    let mut reader = Reader::new("general");
    let mock = reader.window.rt.state.mock.as_ref().unwrap();
    let channel = reader.spot.channel.clone();
    let say = |text: &str| {
        let ts = mock.say(&channel, json!({"user": "UADA", "text": text}));
        Ts::parse(&ts).unwrap()
    };
    let root = say("The start of a thread");
    let mut last = root;
    for at in 0..40 {
        last = say(&format!("Something else {at}"));
    }
    let reply = json!({"user": "UADA", "text": "A reply", "thread_ts": root});
    mock.say(&channel, reply);
    reader.window.until("the messages arrive", |s| {
        s.store().message(&channel, last).is_some()
    });
    reader.rest();
    assert!(reader.top_of(last).is_some() && reader.top_of(root).is_none());
    // The channel has all messages already, also when it opens again.
    for with_thread in [false, true] {
        reader
            .window
            .run(|s, tx| s.go(crate::state::Page::Search, tx));
        reader.rest();
        reader.window.run(|s, tx| match with_thread {
            true => s.open_start(&channel, root, tx),
            false => s.open_message(&channel, root, tx),
        });
        reader.rest();
        let y = reader.top_of(root).expect("the message shows");
        assert!((150.0..600.0).contains(&y), "in the middle, not at {y}");
        reader.window.run(|s, tx| s.open_channel(&channel, tx));
        reader
            .window
            .run(|s, tx| super::to_end(s, &super::Spot::new(s, &channel, None), tx));
        reader.rest();
    }
}

#[test]
fn a_few_messages_stand_at_the_bottom() {
    let mut window = Window::sized(1300.0, 1700.0);
    window.loaded();
    let channel: Id = "D0008DIRECT".into();
    window.run(|s, tx| s.open_channel(&channel, tx));
    window.until("the messages are here", |s| s.messages.is_at_end());
    window.frame();
    let spot = super::Spot::new(&window.rt.state, &channel, None);
    let place = |key: String| {
        let elements = window.rt.elements().into_iter();
        let mut found = elements.filter(|it| it.key.as_deref() == Some(&key));
        found.next().map(|it| it.rect).unwrap()
    };
    let list = place(super::list::viewport_key(&spot));
    let rows = place(super::list::rows_key(&spot));
    assert!(rows[3] < list[3] / 2.0, "{rows:?} in {list:?}");
    assert!(
        (rows[1] + rows[3] - list[1] - list[3]).abs() < 1.0,
        "{rows:?} in {list:?}"
    );
}

/// Says many short things in a thread of #general and gives the time of each.
fn long_thread(reader: &mut Reader, count: usize) -> Vec<Ts> {
    let mock = reader.window.rt.state.mock.as_ref().unwrap();
    let channel = &reader.spot.channel;
    let root = mock.say(channel, json!({"user": "UADA", "text": "A long thread"}));
    reader.spot.thread = Ts::parse(&root);
    (0..count)
        .map(|at| {
            let text = format!("pebble{at:03}");
            let reply = json!({"user": "UADA", "text": text, "thread_ts": root});
            Ts::parse(&mock.say(channel, reply)).unwrap()
        })
        .collect()
}

#[test]
fn a_search_result_opens_its_long_thread_at_the_reply() {
    // One is in the middle and one is near the end.
    for place in [195, 640] {
        // Many short replies fit in a high window.
        let mut reader = Reader::on(Window::sized(1300.0, 1700.0), "general");
        let replies = long_thread(&mut reader, 650);
        reader.window.rt.state.mock.as_ref().unwrap().delay(80);
        let channel = reader.spot.channel.clone();
        // The second one is in a thread that is open and has another part.
        for at in [place, 30] {
            let ctrl = rune::Mods {
                cmd: true,
                ctrl: true,
                ..rune::Mods::NONE
            };
            reader.window.press_with(rune::Key::Command('g'), ctrl);
            reader.window.write(&format!("pebble{at:03}"));
            reader.window.press(rune::Key::Enter);
            let result = format!("result-{channel}-{}", replies[at]);
            reader.window.until("the result shows", |s| {
                s.search.found() == Some(1) && s.page == crate::state::Page::Search
            });
            reader.rest();
            reader.window.click(&result);
            let spot = reader.spot.clone();
            reader.window.until("the reply loads", |s| {
                let store = s.store();
                super::timeline(&store, &spot).is_some_and(|t| t.index_of(replies[at]).is_some())
            });
            // What loads around it must not move it.
            let mut tops = Vec::new();
            for _ in 0..100 {
                reader.window.frame();
                std::thread::sleep(std::time::Duration::from_millis(5));
                tops.push(reader.top_of(replies[at]).expect("the reply shows"));
            }
            let y = tops[tops.len() - 1];
            assert!((250.0..1590.0).contains(&y), "in the middle, not at {y}");
            assert!(
                tops[1..].iter().all(|top| (top - y).abs() < 2.0),
                "{tops:?}"
            );
        }
    }
}

#[test]
fn a_thread_of_a_thousand_replies_loads_without_a_scroll() {
    let mut reader = Reader::new("general");
    let replies = long_thread(&mut reader, 1000);
    let (channel, root) = (reader.spot.channel.clone(), reader.spot.thread.unwrap());
    let middle = replies[300];
    reader
        .window
        .run(|s, tx| s.open_reply(&channel, root, middle, tx));
    reader.window.until("the reply loads", |s| {
        s.store().message(&channel, middle).is_some()
    });
    reader.window.frame();
    let y = reader.top_of(middle).expect("the reply shows");
    let spot = reader.spot.clone();
    reader.window.until("all replies load", |s| {
        let store = s.store();
        let timeline = super::timeline(&store, &spot).unwrap();
        let all = std::iter::once(root).chain(replies.iter().copied());
        timeline.messages.iter().map(|m| m.ts).eq(all)
    });
    reader.rest();
    let now = reader.top_of(middle).expect("the reply still shows");
    assert!((now - y).abs() < 2.0, "it moved from {y} to {now}");
}

#[test]
fn a_longer_thread_loads_the_rest_where_the_reader_is() {
    let mut reader = Reader::new("general");
    let replies = long_thread(&mut reader, 1500);
    let (channel, root) = (reader.spot.channel.clone(), reader.spot.thread.unwrap());
    let loaded = |reader: &Reader| {
        let store = reader.window.rt.state.store();
        super::timeline(&store, &reader.spot).map_or(0, |t| t.messages.len())
    };
    reader
        .window
        .run(|s, tx| s.open_reply(&channel, root, replies[750], tx));
    reader.window.until("the reply loads", |s| {
        s.store().message(&channel, replies[750]).is_some()
    });
    reader.rest();
    let count = loaded(&reader);
    assert!((1000..1500).contains(&count), "{count} are loaded");
    // The reader goes up to the start, and each reply is there once.
    for _ in 0..400 {
        if reader.top_of(root).is_some() && reader.top_of(replies[0]).is_some() {
            break;
        }
        reader.window.rt.wheel(1100.0, 400.0, 400.0);
        reader.window.frame();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(reader.top_of(replies[0]).is_some(), "at the start");
    // The thread says how many replies it has, as the message in the channel does.
    let words = texts(&reader.window);
    let counts = words.iter().filter(|text| *text == "1500 replies").count();
    assert_eq!(counts, 2, "{words:?}");

    reader.window.click("jump-end");
    let spot = reader.spot.clone();
    reader.window.until("the end loads", |s| {
        let store = s.store();
        !super::timeline(&store, &spot).unwrap().detached
    });
    reader.rest();
    assert!(reader.top_of(replies[1499]).is_some(), "at the end");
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
    reader.window.press(Key::Enter);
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
fn people_who_come_and_go_share_one_line() {
    let mut reader = Reader::new("cats");
    let mut step = |user: &str, subtype: &str, by: Option<&str>| {
        let text = format!("<@{user}> has joined the channel");
        let mut line = json!({"type": "message", "user": user, "subtype": subtype, "text": text});
        if let Some(by) = by {
            line["inviter"] = json!(by);
        }
        reader.post(line);
        let who = Id::new(user);
        reader
            .window
            .until("the name loads", |s| s.store().user(&who).is_some());
        reader.rest();
        let shown = texts(&reader.window);
        let mut lines = shown.iter().filter(|text| text.contains("#cats"));
        lines.next_back().cloned().unwrap_or_default()
    };
    let starts = |line: String, words: &str| assert!(line.starts_with(words), "{line}");
    let (join, leave) = ("channel_join", "channel_leave");
    let first = step("UZOE", join, Some("UADA"));
    starts(first, "zoe was added to #cats by ada.");
    step("UTOMO", join, Some("UADA"));
    let other = step("UBRAM", join, None);
    starts(
        other,
        "zoe and tomo were added to #cats by ada. Also, bram joined.",
    );
    // Who leaves again did not only join.
    let gone = step("UBRAM", leave, None);
    let words = "zoe and tomo were added to #cats by ada. Also, bram joined and left.";
    starts(gone, words);
    step("UWREN", join, Some("UADA"));
    let many = step("ULEO", join, Some("UADA"));
    let words = "zoe and 3 others were added to #cats by ada. Also, bram joined and left.";
    starts(many, words);
    // Another message ends the line.
    reader.say("Welcome!");
    let mut step = |line| {
        reader.post(line);
        texts(&reader.window)
    };
    let shown = step(json!({"type": "message", "user": "UZOE", "subtype": leave, "text": "left"}));
    assert!(shown.iter().any(|text| text.starts_with("zoe left #cats.")));
}

#[test]
fn a_message_becomes_a_to_do_and_is_done() {
    let mut reader = Reader::new("cats");
    let ts = reader.say("Feed them");
    // The middle, because the first message of a day has the date above it.
    let key = reader.spot.key(ts);
    let (_, y) = reader.window.rt.find(&key).expect("the message shows");
    let label = |reader: &Reader| {
        let shown = texts(&reader.window);
        let found = shown.iter().find(|text| text.contains(" · View to-dos"));
        found.cloned()
    };
    reader.window.rt.pointer_move(700.0, y);
    reader.rest();
    reader.window.click("todo");
    reader.rest();
    assert_eq!(label(&reader).as_deref(), Some("To-do added · View to-dos"));

    let (channel, soon) = (reader.spot.channel.clone(), Ts::now().secs() + 7200);
    reader.window.run(|s, _| {
        let cmd = s.store_mut().remind(&channel, ts, soon);
        s.send(cmd);
    });
    reader.rest();
    let due = "To-do due in 2 hours · View to-dos";
    assert_eq!(label(&reader).as_deref(), Some(due));

    reader.window.click("todo");
    reader.rest();
    assert_eq!(label(&reader), None);
    let saved = |reader: &Reader| {
        let store = reader.window.rt.state.store();
        let message = store.message(&channel, ts).unwrap();
        message.saved && message.due.is_none()
    };
    assert!(!saved(&reader));

    // The same with the keyboard, on the message that the arrows went to.
    let open = channel.clone();
    let picked = |s: &mut State, tx: &mut rune::Tx| {
        assert!(super::pick_last(s, &open, None, tx));
    };
    reader.window.run(picked);
    reader.rest();
    reader.window.press(Key::Text("a".into()));
    reader.rest();
    assert_eq!(label(&reader).as_deref(), Some("To-do added · View to-dos"));
    let mods = rune::Mods {
        cmd: true,
        ctrl: true,
        shift: true,
        ..rune::Mods::NONE
    };
    reader.window.press_with(Key::Command('s'), mods);
    reader.rest();
    assert_eq!(label(&reader), None);
    assert!(saved(&reader));
    assert!(reader.window.rt.state.overlay.is_none());
}

#[test]
fn words_in_a_thread_are_counted_while_replies_arrive() {
    let mut reader = Reader::new("cats");
    let root = reader.say("Which ink is dry?");
    let channel = reader.spot.channel.clone();
    let open = channel.clone();
    reader.window.run(|s, tx| s.open_thread(&open, root, tx));
    reader.spot.thread = Some(root);
    reader.rest();
    let reply = |reader: &mut Reader, text: &str| {
        let secs = root.to_string();
        reader.post(json!({"type": "message", "user": "UADA", "text": text, "thread_ts": secs}));
    };
    let count = |reader: &Reader| {
        let shown = texts(&reader.window);
        let found = shown
            .iter()
            .find(|text| text.contains(" of ") || *text == "No results");
        found.cloned()
    };
    reply(&mut reader, "The blue one");
    reader.window.click("thread-search");
    reader.rest();
    reader.window.write("INK");
    reader.rest();
    assert_eq!(count(&reader).as_deref(), Some("1 of 1"));

    reply(&mut reader, "Blue ink dries first");
    assert_eq!(count(&reader).as_deref(), Some("2 of 2"));
    reader.window.press(Key::Enter);
    reader.rest();
    assert_eq!(count(&reader).as_deref(), Some("1 of 2"));

    reader.window.press(Key::Escape);
    reader.rest();
    assert_eq!(count(&reader), None);
    assert!(reader.window.rt.state.pane.is_some());
}

/// Slack's messages often name a group only by its ID.
#[test]
fn a_mention_of_a_group_shows_its_handle() {
    let mut reader = Reader::new("general");
    reader.say("Good morning <!subteam^S00DESIGN>");
    let shows = |reader: &Reader, words: &str| {
        let mut elements = reader.window.rt.elements().into_iter();
        elements.any(|element| element.text.is_some_and(|text| text.contains(words)))
    };
    reader.window.until("the group loads", |s| {
        s.store()
            .usergroups
            .iter()
            .any(|group| &*group.id == "S00DESIGN")
    });
    reader.rest();
    assert!(shows(&reader, "Good morning @design"));
}

/// A group pings its members, and only them.
#[test]
fn a_mention_of_my_group_pings_me() {
    let mut reader = Reader::new("general");
    let mine = reader.say("Hello <!subteam^S00ONCALL>");
    let theirs = reader.say("Hello <!subteam^S00DESIGN>");
    reader.window.until("the groups load", |s| {
        let store = s.store();
        ["S00ONCALL", "S00DESIGN"]
            .iter()
            .all(|id| store.usergroups.iter().any(|group| &*group.id == *id))
    });
    reader.rest();
    let store = reader.window.rt.state.store();
    let channel = reader.spot.channel.clone();
    let message = |ts| store.message(&channel, ts).cloned().unwrap();
    assert!(store.in_group("S00ONCALL"));
    assert!(!store.in_group("S00DESIGN"));
    assert!(store.mentions_me(&channel, &message(mine)));
    assert!(!store.mentions_me(&channel, &message(theirs)));
}

/// Slackbot names the canvas only by its ID when somebody changes it.
#[test]
fn a_notice_about_a_canvas_leads_to_its_tab() {
    let mut reader = Reader::new("code");
    let canvas = {
        let store = reader.window.rt.state.store();
        let channel = store.channel(&reader.spot.channel).unwrap();
        channel.canvas.clone().expect("#code has a canvas")
    };
    reader.post(json!({
        "user": "USLACKBOT", "subtype": "tabbed_canvas_updated", "text": "",
        "blocks": [{"type": "rich_text", "elements": [{"type": "rich_text_section", "elements": [
            {"type": "text", "text": "Ada made updates to a canvas tab: "},
            {"type": "canvas", "file_id": canvas},
        ]}]}],
    }));
    reader.window.until("the title loads", |s| {
        crate::documents::title(s, &canvas).is_some()
    });
    reader.rest();
    // Rune keeps the direction of a chip's text apart with 2 marks.
    let words = "Ada made updates to a canvas tab: \u{2068}How we work\u{2069}";
    assert!(texts(&reader.window).iter().any(|text| text == words));
    reader.window.click(&format!("f:{canvas}"));
    assert!(crate::channel_tabs::shows(&reader.window.rt.state, &canvas));
}

#[test]
fn a_link_in_a_message_has_its_own_menu() {
    let mut reader = Reader::new("general");
    reader
        .say("<@UBRAM> see <https://example.com/first|the first> and <https://example.com/second>");
    for (link, item) in [
        ("https://example.com/first", "Copy link"),
        ("https://example.com/second", "Copy link"),
        ("u:UBRAM", "View profile"),
    ] {
        let (x, y) = reader.window.rt.find(link).expect("the link shows");
        reader.window.rt.pointer_move(x, y);
        reader.window.rt.secondary_down(x, y);
        reader.window.rt.secondary_up(x, y);
        reader.window.frame();
        let shown = texts(&reader.window);
        assert!(shown.iter().any(|text| text == item), "{link}: {shown:?}");
        assert!(
            !shown.iter().any(|text| text == "Forward message…"),
            "{link}"
        );
        reader.window.press(Key::Escape);
    }
}

/// Where the words of a message are drawn, and the path of their element.
fn drawn_words(window: &Window, words: &str) -> (String, [f32; 4]) {
    window
        .rt
        .elements()
        .into_iter()
        .find(|element| element.text.as_deref() == Some(words))
        .map(|element| (element.path, element.rect))
        .expect("the words show")
}

#[test]
fn a_press_beside_the_words_opens_the_menu_of_the_message_on_a_mac() {
    let _mac = super::text_menu::as_a_mac();
    let mut reader = Reader::new("general");
    let words = "some words, and then the side of the message";
    reader.say(words);
    let (path, [left, top, width, height]) = drawn_words(&reader.window, words);
    // Rune on a Mac picks the nearest word for such a press. It is picked here first.
    let last = words.rfind(' ').map_or(0, |at| at + 1);
    reader
        .window
        .run(move |_, tx| tx.select_text(path, last..words.len()));
    let (x, y) = (left + width - 6.0, top + height - 5.0);
    reader.window.rt.pointer_move(x, y);
    reader.window.rt.secondary_down(x, y);
    reader.window.rt.secondary_up(x, y);
    reader.window.frame();
    let shown = texts(&reader.window);
    assert!(
        shown.iter().any(|text| text == "Forward message…"),
        "{shown:?}"
    );
    assert!(reader.window.rt.text_selection().is_none());
}

#[test]
fn a_press_on_a_word_opens_the_menu_of_the_system_on_a_mac() {
    let _mac = super::text_menu::as_a_mac();
    let mut reader = Reader::new("general");
    let words = "some words, and one more";
    reader.say(words);
    let (path, [left, top, _, height]) = drawn_words(&reader.window, words);
    let last = words.len() - "more".len();
    reader
        .window
        .run(move |_, tx| tx.select_text(path, last..words.len()));
    let wide = |text: &str| rune::text::measure(text, &[], crate::theme::BODY, None).0;
    let (x, y) = (
        left + wide(&words[..last]) + wide("more") / 2.0,
        top + height / 2.0,
    );
    reader.window.rt.pointer_move(x, y);
    reader.window.rt.secondary_down(x, y);
    reader.window.rt.secondary_up(x, y);
    let menu = reader.window.rt.popup_menu().expect("the menu of the word");
    let titles: Vec<&str> = menu
        .entries()
        .iter()
        .filter_map(|entry| match entry {
            rune::PopupEntry::Item(item) => Some(item.title()),
            _ => None,
        })
        .collect();
    assert_eq!(titles.first(), Some(&"Look Up “more”"));
    assert!(
        !texts(&reader.window)
            .iter()
            .any(|text| text == "Forward message…")
    );
}

#[test]
fn a_plain_message_has_its_own_menu() {
    let mut reader = Reader::new("general");
    let ts = reader.say("ordinary message text");
    let key = reader.spot.key(ts);
    let [left, top, width, height] = reader
        .window
        .rt
        .elements()
        .into_iter()
        .find(|element| element.key.as_deref() == Some(&key))
        .expect("the message shows")
        .rect;
    let (x, y) = (left + width / 2.0, top + height / 2.0);
    reader.window.rt.pointer_move(x, y);
    reader.window.rt.secondary_down(x, y);
    reader.window.rt.secondary_up(x, y);
    reader.window.frame();
    assert!(
        texts(&reader.window)
            .iter()
            .any(|text| text == "Forward message…")
    );
}

#[test]
fn a_link_shows_its_address_in_a_card() {
    let mut reader = Reader::new("general");
    let url = "https://example.com/a/Long/address";
    reader.say(&format!("see <{url}|the page>"));
    let (x, y) = reader.window.rt.find(url).expect("the link shows");
    reader.window.rt.pointer_move(x, y);
    reader
        .window
        .until("the card", |s| s.profile.card.is_some());
    for _ in 0..40 {
        reader.window.frame();
    }
    assert!(texts(&reader.window).iter().any(|text| text == url));
    reader.window.click("link-card-copy");
    let news = crate::overlay::news(&reader.window.rt.state);
    assert_eq!(news, "Copied the link");
}

#[test]
fn a_reaction_from_the_menu_opens_at_the_pointer() {
    let mut reader = Reader::new("general");
    let ts = reader.say("a short one");
    let key = reader.spot.key(ts);
    let all = reader.window.rt.elements();
    let row = all.iter().find(|one| one.key.as_deref() == Some(&*key));
    let [left, top, _, height] = row.expect("the message shows").rect;
    // The first message of a day has a line above it.
    let (x, y) = (left + 300.0, top + height - 10.0);
    reader.window.rt.pointer_move(x, y);
    reader.window.rt.secondary_down(x, y);
    reader.window.rt.secondary_up(x, y);
    reader.window.frame();
    reader.window.press(Key::Text("r".into()));
    reader.window.frame();
    let all = reader.window.rt.elements();
    let picker = all
        .iter()
        .find(|one| one.key.as_deref() == Some("emoji-picker"));
    let [at, ..] = picker.expect("the picker is open").rect;
    assert!((at - x).abs() < 10.0, "{at} is not at {x}");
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
fn a_work_object_shows_its_fields() {
    let mut reader = Reader::new("general");
    let mock = reader.window.rt.state.mock.as_ref().unwrap();
    let before = reader.newest();
    let words = |text: &str| json!({"type": "rich_text", "block_id": "rt", "elements": [{"type": "rich_text_section", "elements": [{"type": "text", "text": text}]}]});
    let work = json!({
        "work_object_type": "external",
        "external_url": "https://example.com/tasks/1",
        "product_name": "Taskbox",
        "layouts": {"expanded": {
            "title": {"text": "Ship the preview"},
            "subtitle": {"text": "Open task"},
            "fields": {"type": "fields", "elements": [
                {"type": "field", "label": "Status", "field_type": "rich_text", "text": "In progress", "rich_text": words("In progress")},
                {"type": "field", "label": "Cover", "field_type": "image", "image": [{"type": "image", "image_url": "https://example.com/cover.png", "alt_text": "Cover", "image_width": 4, "image_height": 3}]}
            ]},
            "updated_at": 1760000000
        }}
    });
    let attachment = json!({"id": 1, "fallback": "Fallback", "title": "Fallback Title", "is_app_unfurl": true, "work_object_entity": work});
    let message =
        json!({"type": "message", "user": "UADA", "text": "A task", "attachments": [attachment]});
    mock.say(&reader.spot.channel, message);
    let spot = reader.spot.clone();
    reader.window.until("the message arrives", |s| {
        let store = s.store();
        let timeline = super::timeline(&store, &spot).unwrap();
        timeline.messages.last().is_some_and(|m| m.ts > before)
    });
    reader.rest();
    let elements = reader.window.rt.elements().into_iter();
    let shown: Vec<String> = elements.filter_map(|element| element.text).collect();
    let shown = shown.join("\n");
    assert!(shown.contains("Ship the preview"), "{shown}");
    assert!(shown.contains("Open task"), "{shown}");
    assert!(shown.contains("Status"), "{shown}");
    assert!(shown.contains("In progress"), "{shown}");
    assert!(shown.contains("Details as of"), "{shown}");
    assert!(!shown.contains("Fallback Title"), "{shown}");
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

#[test]
fn links_to_messages_say_who_and_where() {
    let mut reader = Reader::new("design");
    let shows = |reader: &Reader, words: &str| {
        let mut all = texts(&reader.window).into_iter();
        all.any(|text| text.contains(words))
    };
    for _ in 0..200 {
        if shows(&reader, "These say it better") {
            break;
        }
        reader.scroll(60.0);
        reader.rest();
    }
    let store = reader.window.rt.state.store();
    let messages = &store.timeline("C0007DESIGN").unwrap().messages;
    let parts = messages.iter().flat_map(|message| match &message.body[..] {
        [Block::Text(parts)] => parts.as_slice(),
        _ => &[],
    });
    let mut places = parts.filter_map(|part| match part {
        Inline::Message { channel, ts, .. } => Some((channel.clone(), *ts)),
        _ => None,
    });
    let place = places.find(|(channel, _)| channel.starts_with("C0404"));
    let (channel, ts) = place.expect("a link to a hidden message");
    drop(store);
    reader.window.until("the messages load", |s| {
        matches!(s.store().linked(&channel, ts), Some(None))
    });
    reader.rest();
    for words in ["ada in #general", "grace in\u{200a}", "Private message"] {
        assert!(
            shows(&reader, words),
            "{words}: {:?}",
            texts(&reader.window)
        );
    }

    // An address that the user writes goes out as such a link.
    let url = {
        let s = &reader.window.rt.state;
        let store = s.store();
        let general = store.channels().find(|channel| channel.name == "general");
        let general = general.unwrap().id.clone();
        let ts = store.newest(&general).unwrap().ts;
        let base = &s.engine.as_ref().unwrap().client().session().base_url;
        format!("{base}/archives/{general}/p{}", ts.0)
    };
    reader.window.click("composer");
    reader.window.write(&format!("see {url} "));
    reader.window.press(Key::Enter);
    reader.window.until("it is sent", |s| {
        let store = s.store();
        let sent = store
            .timeline("C0007DESIGN")
            .unwrap()
            .messages
            .last()
            .unwrap();
        sent.has(|part| matches!(part, Inline::Message { url: to, .. } if *to == url))
    });
}

#[test]
fn a_link_to_a_message_opens_it_in_a_card() {
    let mut reader = Reader::new("design");
    let find = |reader: &Reader, words: &str| {
        let mut all = reader.window.rt.elements().into_iter();
        let found = all.find(|it| it.text.as_ref().is_some_and(|text| text.contains(words)));
        found.map(|it| it.rect)
    };
    let shows = |reader: &Reader| {
        let rect = find(reader, "said it before");
        rect.is_some_and(|[_, y, ..]| (LIST.start + 200.0..LIST.end).contains(&y))
    };
    for _ in 0..200 {
        if shows(&reader) {
            break;
        }
        reader.scroll(60.0);
        reader.rest();
    }
    // The card shows what a chip and a link with its own words lead to.
    let mut seen = Vec::new();
    let [x, y, width, _] = find(&reader, "said it before").expect("the message with links");
    for step in 0..(width / 40.0) as usize {
        reader.window.rt.pointer_move(900.0, 12.0);
        (0..30).for_each(|_| reader.window.frame());
        assert!(
            find(&reader, "The hot loop now fits").is_none(),
            "it closes"
        );
        let at = x + 20.0 + 40.0 * step as f32;
        reader.window.rt.pointer_move(at, y + 11.0);
        (0..40).for_each(|_| reader.window.frame());
        seen.push(find(&reader, "The hot loop now fits").is_some());
    }
    seen.dedup();
    assert_eq!(seen, [false, true, false, true, false]);
}

/// The memory of this process that is in use, in MB.
#[cfg(target_os = "linux")]
pub(crate) fn resident() -> f64 {
    let sizes = std::fs::read_to_string("/proc/self/statm").unwrap();
    let pages: f64 = sizes.split(' ').nth(1).unwrap().parse().unwrap();
    pages * 4096.0 / 1e6
}

/// Hours of a busy workspace, while the user reads here and there. Start
/// `ruck-mock --quiet --rush 60 --port 4041` first, and run this with
/// `TAUT_MOCK_URL=http://127.0.0.1:4041 TAUT_MINUTES=5`.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "takes minutes, and needs a server"]
fn long_use() {
    use std::time::{Duration, Instant};
    let url = std::env::var("TAUT_MOCK_URL").expect("TAUT_MOCK_URL");
    let minutes = std::env::var("TAUT_MINUTES").map_or(1.0, |text| text.parse().unwrap());
    let mut reader = Reader {
        window: Window::connected(&url),
        spot: Spot {
            channel: Id::new(""),
            thread: None,
            split: false,
        },
    };
    let places = [
        "general", "code", "general", "ship", "design", "rust", "general", "random", "help",
        "music", "cats",
    ];
    let start = Instant::now();
    let (mut said, mut jumps, mut looks) = (Instant::now(), 0, 0);
    let mut frames: Vec<f64> = Vec::new();
    let mut round = 0;
    while start.elapsed() < Duration::from_secs_f64(minutes * 60.0) {
        reader.open(places[round % places.len()]);
        round += 1;
        // Half of the time the user reads older messages, else what comes.
        let away = round % 2 == 0;
        if away {
            for _ in 0..(20 + round % 7 * 25) {
                reader.scroll(60.0);
            }
            for _ in 0..60 {
                reader.window.frame();
            }
        } else {
            // The channel can open where the user left it.
            for _ in 0..100 {
                reader.scroll(-400.0);
            }
        }
        let mut place = reader.shown();
        let mut lost = 0;
        let until = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < until {
            let frame = Instant::now();
            reader.window.frame();
            frames.push(frame.elapsed().as_secs_f64() * 1e3);
            if away {
                looks += 1;
                let now = reader.shown();
                let moved = place.iter().filter_map(|(ts, was)| {
                    let (_, y) = now.iter().find(|(known, _)| known == ts)?;
                    Some(((y - was).abs(), *ts))
                });
                let least = moved.min_by(|a, b| a.0.total_cmp(&b.0));
                if let Some((by, ts)) = least.filter(|(by, _)| *by > 1.0) {
                    jumps += 1;
                    println!("round {round}: everything moved, {ts} by {by}");
                } else if least.is_none() && !place.is_empty() && !now.is_empty() {
                    jumps += 1;
                    println!("round {round}: other messages show");
                }
                place = now;
            } else {
                lost += usize::from(reader.top_of(reader.newest()).is_none());
            }
            std::thread::sleep(Duration::from_millis(8));
        }
        if lost > 0 {
            jumps += 1;
            println!("round {round}: the newest message did not show in {lost} frames");
        }
        if said.elapsed() > Duration::from_secs(15) {
            said = Instant::now();
            frames.sort_by(f64::total_cmp);
            let at = |part: f64| frames[((frames.len() - 1) as f64 * part) as usize];
            println!(
                "{:4.0} s  {:6.1} MB  frame p50 {:5.2} p99 {:5.2} max {:5.2} ms",
                start.elapsed().as_secs_f64(),
                resident(),
                at(0.5),
                at(0.99),
                at(1.0)
            );
            frames.clear();
        }
    }
    println!("{looks} looks at older messages, {jumps} times wrong, {round} channels");
    assert_eq!(jumps, 0);
}

/// Breaks a random part of a message, as an app or a newer Slack could.
fn spoil(value: &mut Value, rng: &mut Rng) {
    let odd = [
        Value::Null,
        json!(""),
        json!([]),
        json!({}),
        json!(-1),
        json!(1e300),
        json!("\u{202e}<@>:<!date^x^y|:```*_~"),
        json!([null, 1, "a", {"type": "rich_text", "elements": [[], {}]}]),
        json!("W".repeat(3_000)),
    ];
    let count = match value {
        Value::Object(map) => map.len(),
        Value::Array(items) => items.len(),
        _ => 0,
    };
    if count == 0 || rng.below(5) == 0 {
        *value = odd[rng.below(odd.len())].clone();
        return;
    }
    let at = rng.below(count);
    match value {
        Value::Object(map) => {
            let key = map.keys().nth(at).unwrap().clone();
            match rng.below(6) {
                0 => drop(map.remove(&key)),
                _ => spoil(&mut map[&key], rng),
            }
        }
        Value::Array(items) => match rng.below(6) {
            0 => drop(items.remove(at)),
            1 => items.push(items[at].clone()),
            _ => spoil(&mut items[at], rng),
        },
        _ => {}
    }
}

struct Rng(u64);

impl Rng {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % limit
    }
}

#[test]
fn no_shape_of_a_message_stops_the_app() {
    let mut reader = Reader::new("design");
    let whole: Vec<Value> = {
        let s = &reader.window.rt.state;
        let engine = s.engine.as_ref().unwrap();
        let client = engine.client().clone();
        let store = s.store();
        let named = |name: &str| {
            store
                .channels()
                .find(|c| c.name == name)
                .unwrap()
                .id
                .clone()
        };
        let load = [named("general"), named("design")].map(|id| {
            let client = client.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            engine.spawner().unwrap().spawn(async move {
                let params = [("channel", id.as_str()), ("limit", "40")];
                tx.send(client.call("conversations.history", &params).await)
                    .ok();
            });
            rx.recv().unwrap().unwrap()["messages"]
                .as_array()
                .unwrap()
                .clone()
        });
        load.concat()
    };
    let seed = std::env::var("SEED").map_or(7, |seed| seed.parse().unwrap());
    let rounds = std::env::var("ROUNDS").map_or(6, |rounds| rounds.parse().unwrap());
    let mut rng = Rng(seed);
    for round in 0..rounds {
        let (mut page, mut all) = (Vec::new(), 0);
        for at in 0..60 {
            let mut message = whole[rng.below(whole.len())].clone();
            for _ in 0..1 + rng.below(3) {
                spoil(&mut message, &mut rng);
            }
            if message.is_object() {
                message["ts"] = json!(format!("{}.{:06}", 1_700_000_000 + round * 1_000 + at, at));
                all += 1;
                page.extend(Message::from_json(&message).map(Arc::new));
            }
        }
        assert_eq!(page.len(), all, "messages must not disappear");
        let history = Event::History {
            channel: reader.spot.channel.clone(),
            messages: page,
            has_more: false,
            before: None,
            after: None,
            around: None,
        };
        reader
            .window
            .rt
            .state
            .store_mut()
            .apply(history, std::time::Instant::now());
        for _ in 0..80 {
            reader.window.rt.invalidate();
            reader.scroll(400.0);
        }
    }
}

#[test]
fn an_email_shows_its_words_and_not_its_html() {
    let mut reader = Reader::new("design");
    let id = {
        let store = reader.window.rt.state.store();
        let messages = &store.timeline(&reader.spot.channel).unwrap().messages;
        let mut files = messages.iter().flat_map(|message| &message.files);
        files.find(|file| file.is_email()).unwrap().id.clone()
    };
    let words = |reader: &Reader| texts(&reader.window).join("\n");
    let folded = words(&reader);
    assert!(folded.contains("From Paper & Ink"), "{folded}");
    assert!(!folded.contains("zine@example.com"), "{folded}");

    reader.window.click(&format!("email-{id}"));
    // The message has only the start of this email. The end is in its file.
    let mut open = String::new();
    for _ in 0..500 {
        reader.rest();
        open = words(&reader);
        if open.contains("Harbour Street 4") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    for part in [
        "zine@example.com",
        "– have a look at the page.",
        "Harbour Street 4",
    ] {
        assert!(open.contains(part), "no {part:?} in {open}");
    }
    assert!(!open.contains("<div") && !open.contains("&#"), "{open}");

    reader.window.click(&format!("email-less-{id}"));
    reader.rest();
    let folded = words(&reader);
    assert!(folded.contains("From Paper & Ink") && !folded.contains("zine@example.com"));
}

#[test]
fn a_shared_message_opens_from_its_card_and_shows_more_in_place() {
    let mut reader = Reader::new("design");
    let ts = {
        let store = reader.window.rt.state.store();
        store.newest("C0003SHIP").map(|message| message.ts)
    };
    let ts = ts.map_or("1700000000.000100".to_owned(), |ts| ts.to_string());
    let lines = "Bring these:\nmugs\nplates\nspoons\nforks\nnapkins";
    reader.post(
        json!({"type": "message", "user": "UADA", "text": "Saving this", "attachments": [{
        "id": 1, "is_msg_unfurl": true, "is_reply_unfurl": true, "channel_id": "C0003SHIP",
        "ts": ts, "author_id": "UGRACE", "text": lines}]}),
    );
    reader.rest();
    let shows = |reader: &Reader, words: &str| {
        let mut all = texts(&reader.window).into_iter();
        all.any(|text| text.contains(words))
    };
    assert!(shows(&reader, "From a thread in") && shows(&reader, "forks"));
    assert!(!shows(&reader, "napkins"));
    reader.window.click("quoted-more-1");
    reader.rest();
    assert!(shows(&reader, "napkins") && shows(&reader, "Show less"));
    assert_eq!(
        reader.window.rt.state.here().as_deref(),
        Some("C0007DESIGN")
    );
    reader.window.click("quoted-open-1");
    reader.rest();
    assert_eq!(reader.window.rt.state.here().as_deref(), Some("C0003SHIP"));
}

#[test]
fn only_the_author_can_remove_the_preview_of_a_link() {
    let mut reader = Reader::new("general");
    let channel = reader.spot.channel.clone();
    let url = "https://example.com/a-page";
    let page = json!([{"id": 1, "from_url": url, "original_url": url, "title_link": url,
        "title": "A page", "text": "What it says."}]);
    for (user, rows) in [("UADA", 1), ("U0ME", 2)] {
        let said = json!({"user": user, "text": url, "attachments": page});
        let ts = {
            let mock = reader.window.rt.state.mock.as_ref().unwrap();
            Ts::parse(&mock.say(&channel, said)).unwrap()
        };
        reader.window.until("the message shows", |s| {
            s.store().message(&channel, ts).is_some()
        });
        reader.rest();
        let card = super::glance::key(&reader.spot, ts, 1);
        let [x, y, ..] = {
            let mut elements = reader.window.rt.elements().into_iter();
            let found = elements.find(|it| it.key.as_deref() == Some(&*card));
            found.expect("the preview shows").rect
        };
        reader.window.rt.secondary_down(x + 40.0, y + 40.0);
        reader.window.rt.secondary_up(x + 40.0, y + 40.0);
        reader.window.frame();
        let words = texts(&reader.window);
        let names = ["Remove preview", "Copy link"];
        let shown = names
            .iter()
            .filter(|name| words.iter().any(|it| it == *name));
        assert_eq!(shown.count(), rows, "{user}: {words:?}");
        if user == "U0ME" {
            reader.window.press(Key::Down);
            reader.window.press(Key::Enter);
            let store = reader.window.rt.state.store();
            assert!(store.message(&channel, ts).unwrap().attachments.is_empty());
        } else {
            reader.window.press(Key::Escape);
        }
    }
}

/// Says something with a file of `owner`, and returns when it was.
fn say_file(reader: &mut Reader, owner: &str) -> Ts {
    let file = json!({"id": format!("F{owner}"), "name": "a.pdf", "title": "a.pdf",
        "filetype": "pdf", "mode": "hosted", "user": owner, "url_private": "https://files.slack.com/a"});
    let channel = reader.spot.channel.clone();
    let ts = {
        let mock = reader.window.rt.state.mock.as_ref().unwrap();
        let said = json!({"user": "U0ME", "text": "look", "files": [file]});
        Ts::parse(&mock.say(&channel, said)).unwrap()
    };
    reader.window.until("the message shows", |s| {
        s.store().message(&channel, ts).is_some()
    });
    reader.rest();
    ts
}

#[test]
fn authors_take_a_file_out_of_their_message_or_delete_it() {
    let mut reader = Reader::new("general");
    let channel = reader.spot.channel.clone();
    let ts = say_file(&mut reader, "UADA");
    reader.window.click("remove-file-FUADA");
    assert!(texts(&reader.window).iter().any(|it| it == "Remove file?"));
    reader.window.click("confirm-ok");
    reader.window.until("the file leaves the message", |s| {
        s.store().message(&channel, ts).unwrap().files.is_empty()
    });
    say_file(&mut reader, "U0ME");
    reader.window.click("remove-file-FU0ME");
    let words = texts(&reader.window);
    assert!(words.iter().any(|it| it == "Yes, Delete This File"));
}

/// Scrubbing a video that is still downloading keeps it playing.
#[test]
fn a_streamed_video_survives_scrubbing() {
    let mut reader = Reader::new("design");
    reader.window.rt.state.mock.as_ref().unwrap().trickle(1_500);
    let key = reader
        .window
        .rt
        .elements()
        .into_iter()
        .filter_map(|element| element.key)
        .find(|key| key.starts_with("video-"))
        .expect("a video shows");
    let id = Id::new(key["video-".len()..].split('-').next().unwrap());
    reader.window.click(&key);
    reader.window.until("it plays", |s| {
        s.messages.media.is_playing(&id) && s.messages.media.player(&id).is_some()
    });
    let slider = reader
        .window
        .rt
        .elements()
        .into_iter()
        .find(|element| element.role == "slider")
        .expect("the time bar shows")
        .rect;
    let (x, y) = (slider[0] + slider[2] * 0.2, slider[1] + slider[3] * 0.5);
    let to = slider[0] + slider[2] * 0.7;
    reader.window.rt.pointer_move(x, y);
    reader.window.rt.pointer_down(x, y);
    reader.window.frame();
    reader.window.rt.pointer_move(to, y);
    reader.window.frame();
    reader.window.rt.pointer_up(to, y);
    reader.window.frame();
    reader
        .window
        .rt
        .state
        .mock
        .as_ref()
        .unwrap()
        .trickle(1_000_000);
    let start = std::time::Instant::now();
    loop {
        reader.window.frame();
        let state = &reader.window.rt.state;
        let st = state.messages.media.player(&id).map(|p| p.state());
        assert!(
            !matches!(
                st,
                Some(rune::PlayerState::Failed(_)) | Some(rune::PlayerState::Ended)
            ),
            "the player stopped after scrubbing: {st:?}"
        );
        let at = state
            .messages
            .media
            .player(&id)
            .map(|p| p.time())
            .unwrap_or(0.0);
        if at > 3.0 {
            break;
        }
        assert!(
            start.elapsed() < std::time::Duration::from_secs(8),
            "it did not go on: at {at}, {st:?}"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(
        reader.window.rt.state.messages.media.has(&id),
        "the player went away after scrubbing"
    );
}

/// The controls of a narrow video stay inside it.
#[test]
fn a_narrow_video_keeps_its_controls_inside() {
    let mut reader = Reader::new("general");
    let mock = reader.window.rt.state.mock.as_ref().unwrap();
    let url = format!("{}/files/F0000PORTRAIT/portrait.mp4", mock.url());
    let file = json!({
        "id": "FPORTRAIT", "name": "clip.mp4", "title": "clip.mp4",
        "mimetype": "video/mp4", "filetype": "mp4", "mode": "hosted",
        "url_private": url, "original_w": 180, "original_h": 320,
        "thumb_video": url, "thumb_video_w": 180, "thumb_video_h": 320,
        "media_display_type": "video", "duration_ms": 15000,
    });
    let ts = reader.post(json!({"type": "message", "user": "UADA", "text": "", "files": [file]}));
    let place = format!("FPORTRAIT-{}", reader.spot.key(ts));
    reader.window.click(&format!("video-{place}"));
    let elements = reader.window.rt.elements();
    let video = elements
        .iter()
        .find(|element| element.key.as_deref() == Some(&format!("video-{place}")))
        .expect("the video shows")
        .rect;
    let (left, right) = (video[0], video[0] + video[2]);
    for name in ["volume", "speed"] {
        let key = format!("{name}-{place}");
        let found = elements
            .iter()
            .find(|element| element.key.as_deref() == Some(&key));
        if let Some(element) = found {
            let rect = element.rect;
            assert!(
                rect[0] >= left - 0.5 && rect[0] + rect[2] <= right + 0.5,
                "{key} sits at {rect:?} in the video at {video:?}"
            );
        }
    }
    let slider = elements
        .iter()
        .find(|element| {
            element.role == "slider"
                && element.rect[1] >= video[1]
                && element.rect[1] <= video[1] + video[3]
        })
        .expect("the time bar shows");
    assert!(
        slider.rect[0] >= left - 0.5 && slider.rect[0] + slider.rect[2] <= right + 0.5,
        "the time bar sits at {:?} in the video at {video:?}",
        slider.rect
    );
}

#[test]
fn a_divider_inside_rich_text_shows_as_a_line() {
    let mut reader = Reader::new("general");
    reader.post(json!({
        "type": "message",
        "user": "UADA",
        "text": "before the line\nafter the line",
        "blocks": [{
            "type": "rich_text",
            "elements": [
                {"type": "rich_text_section", "elements": [{"type": "text", "text": "before the line"}]},
                {"type": "rich_text_divider"},
                {"type": "rich_text_section", "elements": [{"type": "text", "text": "after the line"}]},
            ],
        }],
    }));
    let words = texts(&reader.window);
    assert!(
        words.iter().any(|it| it.contains("before the line")),
        "{words:?}"
    );
    assert!(
        words.iter().any(|it| it.contains("after the line")),
        "{words:?}"
    );
    assert!(
        !words.iter().any(|it| it.contains("fully displayed")),
        "{words:?}"
    );
}

#[test]
fn a_raw_emoji_in_a_message_names_itself_on_hover() {
    let mut reader = Reader::new("general");
    reader.say("hello 🚀 there");
    reader.rest();
    let el = reader
        .window
        .rt
        .elements()
        .into_iter()
        .find(|e| e.text.as_deref().is_some_and(|t| t.starts_with("hello")))
        .expect("message text");
    let [x, y, w, h] = el.rect;
    let mut seen = Vec::new();
    for i in 0..30 {
        reader
            .window
            .rt
            .pointer_move(x + w * (i as f32 + 0.5) / 30.0, y + h * 0.5);
        reader.window.frame();
        reader.window.rt.frame(2.0);
        if let Some((tip, _)) = reader.window.rt.help_tooltip() {
            seen.push(tip.to_owned());
        }
    }
    assert!(
        seen.iter().any(|tip| tip == ":rocket:"),
        "hover names the emoji: {seen:?}"
    );
}

#[test]
fn an_app_that_posts_as_a_person_keeps_the_persons_picture() {
    let mut reader = Reader::new("general");
    let ts = reader.post(json!({
        "type": "message", "user": "UADA", "bot_id": "BRELAY", "app_id": "ARELAY",
        "bot_profile": {"id": "BRELAY", "name": "Relay App", "app_id": "ARELAY",
            "icons": {"image_72": "http://127.0.0.1:1/relay.png"}},
        "text": "An app sent this for a person"
    }));
    let channel = reader.spot.channel.clone();
    let state = &reader.window.rt.state;
    let look = {
        let store = state.store();
        let message = store.message(&channel, ts).expect("the app's message");
        super::look::get(state, &channel, message)
    };
    assert_eq!(look.name.as_ref(), "ada");
    assert!(
        matches!(&look.face, super::look::Face::User(user) if &**user == "UADA"),
        "a person's face, not the app's logo"
    );
    let badge = look.decoration.badge.as_ref().expect("an app badge");
    assert_eq!(badge.label, "Relay App");
}
