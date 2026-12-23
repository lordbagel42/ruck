//! Measures what a key costs. Run it with
//! `cargo test --profile fast -p taut speed_of_typing -- --ignored --nocapture`.

use rune::{Ime, TextEdit};
use taut_slack::engine::Event;
use taut_slack::model::User;

use super::{Spot, draft};
use crate::messages::speed::Times;
use crate::testing::Window;

const KEYS: &str = "the quick brown fox jumps over the lazy dog, and then it sleeps ";

fn keys(window: &mut Window, what: &str, keys: &str, count: usize) {
    let keys: Vec<char> = keys.chars().collect();
    Times::of(count, |at| {
        let key = keys[at % keys.len()].to_string();
        window.rt.ime(Ime::Commit(key));
        window.rt.frame(1.0 / 120.0);
    })
    .print(what);
}

fn long() -> String {
    let line = "A *line* of the draft with <@UADA> and :rocket: in it, and `code` as well.";
    vec![line; 140].join("\n")
}

#[test]
#[ignore = "a measurement, not a check"]
fn speed_of_typing() {
    let mut window = Window::new();
    let people = (0..20_000).map(|at| User {
        id: format!("U{at:07}").as_str().into(),
        handle: format!("person{at}"),
        display_name: format!("person {at}"),
        real_name: format!("Person Number {at}"),
        ..User::default()
    });
    let people: Vec<User> = people.collect();
    window.run(|s, _| {
        s.store_mut()
            .apply(Event::Users(people), std::time::Instant::now())
    });
    let channel = window
        .rt
        .state
        .shared
        .open
        .borrow()
        .channel
        .clone()
        .unwrap();
    let spot = Spot::new(&window.rt.state, &channel, None);
    let fill = |window: &mut Window, text: &str, caret: usize| {
        window.run(|s, tx| {
            let mut edit = draft::fill(s, &taut_slack::body::mrkdwn(text));
            edit.set_caret(caret.min(edit.text.len()));
            *s.composer.text_mut(&spot) = edit;
            tx.focus("composer", false);
        });
        for _ in 0..30 {
            window.frame();
        }
        let edit: &TextEdit = window.rt.state.composer.text(&spot).unwrap();
        println!("a draft of {} bytes", edit.text.len());
    };
    fill(&mut window, "", 0);
    Times::of(300, |_| {
        window.rt.frame(1.0 / 120.0);
    })
    .print("a frame without a key");
    keys(&mut window, "type in an empty box", KEYS, 60);
    fill(&mut window, &long(), usize::MAX);
    keys(&mut window, "type at the end of a long draft", KEYS, 600);
    fill(&mut window, &long(), 20);
    keys(&mut window, "type at its start", KEYS, 600);
    fill(&mut window, "hi ", usize::MAX);
    keys(
        &mut window,
        "write a mention, 20,000 people",
        "@person 12",
        10,
    );
    fill(&mut window, "hi ", usize::MAX);
    keys(&mut window, "write an emoji", ":rock", 5);
}
