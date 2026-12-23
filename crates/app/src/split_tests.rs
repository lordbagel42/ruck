//! The card that keeps a conversation beside the one that the user is in.

use rune::{Mods, PhysicalInput};
use taut_slack::Id;

use crate::state::{Page, Pane, State};
use crate::testing::Window;

const SHIP: &str = "C0003SHIP";
const CODE: &str = "C0004CODE";

fn channel(id: &str) -> Pane {
    Pane::Channel(Id::new(id))
}

fn opened(id: &str) -> Window {
    let mut window = Window::new();
    let pane = channel(id);
    window.run(|s, tx| s.open_split(pane, tx));
    let id = Id::new(id);
    window.until("the split card has messages", |s| {
        let store = s.store();
        store
            .timeline(&id)
            .is_some_and(|timeline| !timeline.messages.is_empty())
    });
    window.frame();
    window
}

/// Presses an element of the split card.
fn click(window: &mut Window, key: &str) {
    let all = window.rt.elements();
    let split = all.iter().find(|it| it.key.as_deref() == Some("split"));
    let left = split.expect("the split card is open").rect[0];
    let found = all
        .iter()
        .find(|it| it.key.as_deref() == Some(key) && it.rect[0] >= left);
    let [x, y, w, h] = found.unwrap_or_else(|| panic!("no {key} in the card")).rect;
    press(window, x + w / 2.0, y + h / 2.0);
}

fn press(window: &mut Window, x: f32, y: f32) {
    window.rt.pointer_move(x, y);
    window.rt.pointer_down(x, y);
    window.rt.pointer_up(x, y);
    window.frame();
}

fn here(s: &State) -> Option<String> {
    s.here().map(|id| id.to_string())
}

#[test]
fn a_press_with_ctrl_and_alt_opens_beside_the_page() {
    let mut window = Window::new();
    let page = window.rt.state.page.clone();
    let mods = Mods {
        ctrl: !crate::keys::MAC,
        cmd: crate::keys::MAC,
        alt: true,
        ..Mods::default()
    };
    window.rt.physical_input(PhysicalInput::Modifiers(mods));
    window.click(&format!("channel-{SHIP}"));
    window
        .rt
        .physical_input(PhysicalInput::Modifiers(Mods::default()));
    assert_eq!(window.rt.state.page, page);
    assert_eq!(window.rt.state.split, [channel(SHIP)]);
    // The next press without the keys changes the page only.
    window.click(&format!("channel-{CODE}"));
    assert_eq!(window.rt.state.page, Page::Channel(Id::new(CODE)));
    assert_eq!(window.rt.state.split, [channel(SHIP)]);
}

#[test]
fn what_opens_in_the_split_card_stays_there() {
    let mut window = opened(SHIP);
    let page = window.rt.state.page.clone();
    let root = {
        let store = window.rt.state.store();
        let ship = store.timeline(SHIP).unwrap();
        let root = ship.messages.iter().find(|one| one.reply_count > 0);
        root.expect("a thread in #ship").ts
    };
    window.run(|s, tx| s.open_thread(&Id::new(SHIP), root, tx));
    assert_eq!(window.rt.state.split.len(), 2);
    assert!(window.rt.state.pane.is_none());
    click(&mut window, "pane-back");
    assert_eq!(window.rt.state.split, [channel(SHIP)]);
    click(&mut window, "close-split");
    assert!(window.rt.state.split.is_empty());
    assert_eq!(window.rt.state.page, page);
    assert_eq!(here(&window.rt.state).as_deref(), Some("C0001GENERAL"));
}

#[test]
fn a_document_is_in_one_card_only() {
    let mut window = Window::new();
    let canvas = crate::canvas::first(&window.rt.state);
    let on_page = Page::Canvas(canvas.clone());
    let in_card = Pane::Canvas(canvas.clone());
    window.run(|s, tx| crate::canvas::open_page(s, &canvas, tx));
    assert_eq!(window.rt.state.page, on_page);
    window.run(|s, tx| s.open_split(in_card.clone(), tx));
    assert_eq!(window.rt.state.split, [in_card]);
    assert_ne!(window.rt.state.page, on_page);
    window.run(|s, tx| {
        s.enter_card(false);
        crate::canvas::open_page(s, &canvas, tx);
    });
    assert_eq!(window.rt.state.page, on_page);
    assert!(window.rt.state.split.is_empty());
}
