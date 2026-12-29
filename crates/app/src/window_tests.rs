//! Tests of the windows beside the main one.

use ruck_slack::{Id, Ts};
use rune::{Mods, PhysicalInput, Runtime, Tx};

use crate::state::{Page, Pane, State};
use crate::testing::Window;
use crate::windows;

const GENERAL: &str = "C0001GENERAL";
const SHIP: &str = "C0003SHIP";
const FIRST: &str = "window-1";

/// A click with the key that opens a new window.
fn command_click(window: &mut Window, key: &str) {
    let mods = Mods {
        ctrl: !crate::keys::MAC,
        cmd: crate::keys::MAC,
        ..Mods::default()
    };
    window.rt.physical_input(PhysicalInput::Modifiers(mods));
    window.click(key);
    let none = PhysicalInput::Modifiers(Mods::default());
    window.rt.physical_input(none);
}

/// Runs something with another window, and draws it.
fn there<R>(window: &mut Window, run: impl FnOnce(&mut Runtime<State>) -> R) -> R {
    let out = window.rt.with_window(FIRST, |rt| {
        let out = run(rt);
        rt.invalidate();
        rt.frame(1.0 / 60.0);
        out
    });
    window.frame();
    out.expect("the window is open")
}

fn ask<R>(window: &mut Window, run: impl FnOnce(&State) -> R) -> R {
    let mut out = None;
    there(window, |rt| {
        rt.update(|s: &mut State, _: &mut Tx| out = Some(run(s)))
    });
    out.expect("it ran")
}

fn until(window: &mut Window, what: &str, holds: impl Fn(&State) -> bool) {
    // As long as `Window::until` waits.
    let start = std::time::Instant::now();
    while start.elapsed().as_secs() < 20 {
        if ask(window, &holds) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("waited until {what}");
}

fn ship() -> Page {
    Page::Channel(Id::new(SHIP))
}

#[test]
fn a_click_with_the_command_key_opens_one_window() {
    let mut window = Window::new();
    let page = window.rt.state.page.clone();
    command_click(&mut window, &format!("channel-{SHIP}"));
    assert_eq!(windows::keys(&window.rt.state), [FIRST]);
    until(&mut window, "it shows the channel", |s| s.page == ship());
    assert_eq!(window.rt.state.page, page);
    assert_eq!(window.rt.state.here().as_deref(), Some(GENERAL));
    command_click(&mut window, &format!("channel-{SHIP}"));
    assert_eq!(windows::keys(&window.rt.state).len(), 1);
    // The keys of the app are no clicks.
    window.press_with(
        rune::Key::Command('t'),
        Mods {
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
    );
    assert_eq!(window.rt.state.page, Page::Threads);
    assert_eq!(windows::keys(&window.rt.state).len(), 1);
}

#[test]
fn what_opens_in_a_window_stays_there() {
    let mut window = Window::new();
    let page = window.rt.state.page.clone();
    window.run(|s, tx| s.open_window(Pane::Channel(Id::new(SHIP)), None, tx));
    until(&mut window, "the messages are there", |s| {
        let store = s.store();
        let messages = store.timeline(SHIP).map_or(0, |one| one.messages.len());
        s.page == ship() && messages > 3
    });
    let root = ask(&mut window, |s| {
        let store = s.store();
        let ship = store.timeline(SHIP).unwrap();
        let root = ship.messages.iter().find(|one| one.reply_count > 0);
        root.expect("a thread in #ship").ts
    });
    there(&mut window, |rt| {
        rt.update(|s, tx| s.open_thread(&Id::new(SHIP), root, tx));
    });
    let thread = Pane::Thread {
        channel: Id::new(SHIP),
        root,
    };
    assert!(ask(&mut window, |s| s.pane == Some(thread)));
    assert_eq!(window.rt.state.page, page);
    assert!(window.rt.state.pane.is_none());
    // An overlay belongs to its window too.
    there(&mut window, |rt| {
        rt.update(crate::switcher::open);
    });
    assert!(ask(&mut window, |s| s.overlay.is_some()));
    assert!(window.rt.state.overlay.is_none());
    // The way back goes through the pages of this window.
    there(&mut window, |rt| {
        rt.update(|s, tx| {
            s.overlay = None;
            s.open_channel(&Id::new(GENERAL), tx);
            s.travel(false, tx);
        });
    });
    assert!(ask(&mut window, |s| s.page == ship()));
}

#[test]
fn a_thread_fills_its_window_and_reads_new_replies() {
    let mut window = Window::new();
    window.run(|s, tx| s.open_channel(&Id::new(SHIP), tx));
    let find = |s: &State| {
        let store = s.store();
        let mut messages = store.timeline(SHIP)?.messages.iter();
        messages.find(|one| one.reply_count > 0).map(|one| one.ts)
    };
    window.until("a thread is there", |s| find(s).is_some());
    let root = find(&window.rt.state).unwrap();
    window.run(|s, tx| s.open_channel(&Id::new(GENERAL), tx));
    let pane = Pane::Thread {
        channel: Id::new(SHIP),
        root,
    };
    window.run(|s, tx| s.open_window(pane, None, tx));
    let page = Page::Thread {
        channel: Id::new(SHIP),
        root,
    };
    until(&mut window, "the replies are there", |s| {
        let store = s.store();
        let thread = store.thread(&Id::new(SHIP), root);
        s.page == page && thread.is_some_and(|one| one.messages.len() > 1)
    });
    let (page_key, close) = there(&mut window, |rt| {
        (
            rt.find("thread-more").is_some(),
            rt.find("close-thread").is_some(),
        )
    });
    assert!(page_key && !close, "a thread alone has no way to close it");
    let sees = |s: &State| s.is_watched(&Id::new(SHIP), Some(root));
    window.rt.with_window(FIRST, |rt| rt.window_focus(false));
    window.frame();
    assert!(!sees(&window.rt.state));
    window.rt.with_window(FIRST, |rt| rt.window_focus(true));
    window.frame();
    assert!(sees(&window.rt.state));
    assert!(!window.rt.state.is_watched(&Id::new(SHIP), Some(Ts::now())));
}

#[test]
fn a_private_channel_learns_its_member_count() {
    let mut window = Window::new();
    let channel = Id::new("C0018TEAM1");
    window.until("the private channel loads", |s| {
        s.store().channel(&channel).is_some()
    });
    window.run(|s, tx| s.open_channel(&channel, tx));
    window.until("the member count", |s| {
        s.store()
            .channel(&channel)
            .and_then(|c| c.members)
            .is_some()
    });
    let count = window
        .rt
        .state
        .store()
        .channel(&channel)
        .unwrap()
        .members
        .unwrap();
    assert!(count > 1, "the private channel has {count} members");
}

#[test]
fn a_window_keeps_its_workspace() {
    let mut window = Window::pair();
    window.run(|s, tx| s.open_window(Pane::Channel(Id::new(SHIP)), None, tx));
    let count = |s: &State| s.store().timeline(SHIP).map_or(0, |one| one.messages.len());
    until(&mut window, "it shows the messages", |s| {
        s.page == ship() && count(s) > 3
    });
    let (team, other) = {
        let s = &window.rt.state;
        let other = s.places().into_iter().find(|place| !place.open).unwrap();
        (s.store().team.id.clone(), other.id)
    };
    window.run(|s, tx| s.open_workspace(&other, tx));
    assert_eq!(window.rt.state.store().team.id, other);
    let (there_team, before) = ask(&mut window, |s| (s.store().team.id.clone(), count(s)));
    assert_eq!(there_team, team);
    assert!(before > 3, "the messages stay");
    there(&mut window, |rt| {
        rt.update(|s, _| s.send_text(Id::new(SHIP), None, "from the window".into()));
    });
    until(&mut window, "slack has the message", |s| {
        let store = s.store();
        let ship = store.timeline(SHIP).unwrap();
        let last = ship.messages.last().unwrap();
        last.delivery == ruck_slack::model::Delivery::Sent && last.text == "from the window"
    });
    assert_eq!(window.rt.state.store().team.id, other);
}
