//! The whole app in huddles with made-up people, over the media server of the test workspace.

use taut_huddle::Voice;
use taut_slack::Id;

use super::{Link, WINDOW};
use crate::state::State;
use crate::testing::Window;

fn general(window: &Window) -> Id {
    let store = window.rt.state.store();
    let mut channels = store.channels();
    let found = channels.find(|channel| channel.name == "general");
    found.unwrap().id.clone()
}

fn come(window: &Window, user: &str, voice: Voice, muted: bool) {
    let mock = window.rt.state.mock.as_ref().unwrap();
    mock.come(user, &general(window), voice, muted);
}

fn count(s: &State) -> usize {
    s.huddle.live.as_ref().map_or(0, |live| live.people.len())
}

/// The user in the huddle of #general.
fn inside() -> Window {
    let mut window = Window::new();
    let channel = general(&window);
    window.run(|s, tx| s.open_channel(&channel, tx));
    window.click("huddle");
    window.until("the sound connects", |s| {
        s.huddle
            .live
            .as_ref()
            .is_some_and(|live| live.link == Link::Good)
    });
    window
}

/// Draws the huddle's window in place of the main one.
fn turn(window: &mut Window) {
    window.rt.set_window_key(Some(WINDOW));
    window.run(|s, _| crate::overlay::moved(s, true));
    window.rt.invalidate();
    window.frame();
}

#[test]
fn people_come_speak_and_go() {
    let mut window = inside();
    come(&window, "UADA", Voice::Tone(300.0), false);
    come(&window, "UWREN", Voice::Silence, true);
    window.until("both are here", |s| count(s) == 3);
    window.until("ada speaks", |s| {
        s.huddle.live.as_ref().unwrap().is_speaking("UADA")
    });
    let live = window.rt.state.huddle.live.as_ref().unwrap();
    assert_eq!(&*live.people[0].user, "U0ME", "the user is first");
    assert!(!live.is_speaking("UWREN"));
    let wren = live.people.iter().find(|person| *person.user == *"UWREN");
    assert!(wren.unwrap().muted);
    window.until("slack knows them", |s| {
        let store = s.store();
        let huddle = store.huddles().next().cloned();
        huddle.is_some_and(|huddle| huddle.people.len() == 3)
    });
    window.click("bar-leave");
    window.until("the user is out", |s| {
        let store = s.store();
        let mut huddles = store.huddles();
        s.huddle.live.is_none()
            && huddles.all(|huddle| huddle.people.iter().all(|user| **user != *"U0ME"))
    });
}

#[test]
fn the_buttons_of_the_window_work() {
    let mut window = inside();
    turn(&mut window);
    window.click("huddle-mic");
    let live = window.rt.state.huddle.live.as_ref().unwrap();
    assert!(live.muted && live.people[0].muted);
    window.click("huddle-hand");
    let live = window.rt.state.huddle.live.as_ref().unwrap();
    assert_eq!(live.sticker_of("U0ME"), Some("raised_hand"));
    window.click("huddle-hand");
    let live = window.rt.state.huddle.live.as_ref().unwrap();
    assert_eq!(live.sticker_of("U0ME"), None);
    window.click("huddle-more");
    window.press(rune::Key::Escape);
    window.click("huddle-leave");
    assert!(window.rt.state.huddle.live.is_none());
}

#[test]
fn a_call_from_another_person_can_be_taken_or_declined() {
    let mut window = Window::new();
    let channel = general(&window);
    come(&window, "UADA", Voice::Silence, false);
    let mock = window.rt.state.mock.as_ref().unwrap();
    mock.call("UADA", &channel);
    window.until("it rings", |s| super::ringing(s).len() == 1);
    window.click(&format!("huddle-decline-{channel}"));
    assert!(super::ringing(&window.rt.state).is_empty());
    let mock = window.rt.state.mock.as_ref().unwrap();
    mock.call("UADA", &channel);
    // The huddle that the user declined stays quiet.
    window.run(|s, _| s.huddle.ignored.clear());
    window.until("it rings again", |s| super::ringing(s).len() == 1);
    window.click(&format!("huddle-accept-{channel}"));
    window.until("ada and the user are together", |s| count(s) == 2);
    assert!(super::ringing(&window.rt.state).is_empty());
}

#[test]
fn the_thread_shows_what_the_user_writes_in_it() {
    let mut window = inside();
    turn(&mut window);
    window.until("the huddle has a thread", |s| {
        s.huddle.live.as_ref().unwrap().thread.is_some()
    });
    let root = window.rt.state.huddle.live.as_ref().unwrap().thread;
    window.frame();
    window.click(&format!("composer-{}", root.unwrap()));
    window.write("hello from here");
    window.press(rune::Key::Enter);
    let channel = general(&window);
    window.until("the message is sent", |s| {
        let store = s.store();
        let thread = store.thread(&channel, root.unwrap());
        thread.is_some_and(|thread| {
            let last = thread.messages.last().unwrap();
            thread.messages.len() == 2 && last.is_reply()
        })
    });
    window.frame();
    let mut texts = window.rt.elements().into_iter().filter_map(|it| it.text);
    assert!(texts.any(|text| text.contains("hello from here")));
}
