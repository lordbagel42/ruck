//! What the user does on the page must reach Slack, and what Slack says must reach the page.

use rune::Key;
use serde_json::Value;

use super::item::{Item, Kept, What};
use super::{Change, change, part, picks};
use crate::cards::Load;
use crate::composer;
use crate::state::{Page, Pane, State, Tab};
use crate::testing::Window;

fn window() -> Window {
    let mut window = Window::new();
    window.run(|s, tx| s.open_tab(Tab::Later, tx));
    window.until("the to-dos load", |s| {
        s.later.feeds[0].load == Load::Done && !words(s, Kept::Todo).contains(&String::new())
    });
    // The first call starts the record.
    window.rt.state.mock.as_ref().unwrap().requests();
    window
}

/// What the rows of a part say, from top to bottom.
fn words(s: &State, kept: Kept) -> Vec<String> {
    let items = part(s, kept).into_iter();
    let words = items.map(|item| match &item.what {
        What::Message(message) => message
            .as_ref()
            .map_or_else(String::new, |m| m.text.clone()),
        What::Note(words) => crate::messages::body::plain(s, words),
        What::Record => "an item of a list".into(),
        What::File(file) => file.as_ref().map_or_else(String::new, |f| f.label().into()),
    });
    words.collect()
}

fn note(s: &State, words: &str) -> Item {
    let says = |item: &&Item| matches!(&item.what, What::Note(note) if crate::messages::body::plain(s, note) == words);
    s.later.items.iter().find(says).expect(words).clone()
}

fn asked(window: &Window, method: &str) -> Vec<Value> {
    let mock = window.rt.state.mock.as_ref().unwrap();
    let requests = mock.requests().into_iter();
    requests.filter(|one| one["method"] == method).collect()
}

#[test]
fn a_new_note_reaches_slack() {
    let mut window = window();
    window.click("todo-add");
    window.write("Buy *new* pens");
    window.click("todo-save-new");
    window.until("it is in the list", |s| {
        words(s, Kept::Todo).contains(&"Buy new pens".to_owned())
    });
    // The box is ready for the next one.
    assert_eq!(window.rt.state.pane, Some(Pane::Todo(None)));
    assert!(composer::note(&window.rt.state).is_empty());
    let sent = asked(&window, "saved.add");
    let sent = &sent[0]["params"];
    assert_eq!(sent["item_type"], "reminder");
    assert_eq!(sent["todo_state"], "to_do");
    let said = sent["description"].to_string();
    assert!(said.contains(r#""style":{"bold":true}"#), "{said}");
    // It has no reminder.
    assert_eq!(note(&window.rt.state, "Buy new pens").reminds(), None);

    window.write("Call the printer");
    window.click("todo-new-reminder");
    window.press(Key::Down);
    window.press(Key::Down);
    window.press(Key::Enter);
    window.click("todo-save-new");
    window.until("the other one is there", |s| {
        words(s, Kept::Todo).contains(&"Call the printer".to_owned())
    });
    let due = note(&window.rt.state, "Call the printer").reminds();
    let left = due.unwrap() - crate::times::now();
    assert!((3500..=3600).contains(&left), "{left}");
}

#[test]
fn a_note_changes_only_with_save() {
    let mut window = window();
    let key = note(&window.rt.state, "Water the plants in the office").key();
    let edit = |window: &mut Window, more: &str| {
        let key = key.clone();
        window.run(move |s, tx| super::note::edit(s, &key, tx));
        window.frame();
        window.press(Key::End);
        window.write(more);
    };
    edit(&mut window, " and mine");
    window.press(Key::Escape);
    assert!(!composer::has_note(&window.rt.state));
    note(&window.rt.state, "Water the plants in the office");
    assert!(asked(&window, "saved.update").is_empty());

    edit(&mut window, " today");
    window.click("todo-save");
    window.until("Slack has it", |s| {
        let mock = s.mock.as_ref().unwrap();
        let mut requests = mock.requests().into_iter();
        requests.any(|one| one["method"] == "saved.update")
    });
    note(&window.rt.state, "Water the plants in the office today");
    // The box ends with the pane that it is in.
    edit(&mut window, " or not");
    window.run(|s, tx| s.open_pane(None, tx));
    window.frame();
    assert!(!composer::has_note(&window.rt.state));
}

#[test]
fn the_number_on_the_tab_follows_what_the_user_does() {
    let mut window = window();
    let late = super::count(&window.rt.state);
    let item = part(&window.rt.state, Kept::Todo)[0].clone();
    assert!(late > 0 && item.is_late());
    let act = |window: &mut Window, wanted: Change| {
        let key = item.key();
        window.run(move |s, tx| change(s, &key, wanted, tx));
    };
    act(&mut window, Change::Complete);
    assert!(part(&window.rt.state, Kept::Done)[0].id == item.id);
    assert_eq!(super::count(&window.rt.state), late - 1);
    window.until("Slack counts the same", |s| {
        let mock = s.mock.as_ref().unwrap();
        let mut requests = mock.requests().into_iter();
        requests.any(|one| one["method"] == "saved.update") && super::count(s) == late - 1
    });
    act(&mut window, Change::Reopen);
    // It comes back without its reminder.
    let back = window.rt.state.later.item(&item.key()).unwrap();
    assert_eq!((back.kept, back.reminds()), (Kept::Todo, None));
    act(&mut window, Change::Clear);
    assert!(window.rt.state.later.item(&item.key()).is_none());
    window.until("Slack forgot it", |s| {
        let (channel, ts) = item.place().unwrap();
        let message = s.store().message(&channel, ts).cloned();
        message.is_none_or(|message| !message.saved && message.due.is_none())
    });
}

#[test]
fn filters_show_what_they_say() {
    let mut window = window();
    let shown = |s: &State| {
        let todos = part(s, Kept::Todo);
        let late = todos.iter().filter(|item| item.is_late()).count();
        let none = todos.iter().filter(|item| item.reminds().is_none()).count();
        let done = part(s, Kept::Done).len();
        [late, todos.len() - late - none, none, done]
    };
    let all = shown(&window.rt.state);
    assert!(!all.contains(&0), "{all:?}");
    let [late, later, none, done] = all;
    let cases = [
        ([true, false, false, false, false], [late, later, none, 0]),
        ([false, true, false, false, false], [0, 0, 0, done]),
        ([false, false, true, false, false], [late, 0, 0, 0]),
        ([true, true, false, true, false], [0, later, 0, done]),
        ([false, false, true, false, true], [late, 0, none, 0]),
        ([true; 5], all),
        ([false; 5], all),
    ];
    for (ticks, wanted) in cases {
        window.run(move |s, _| super::pick(s, ticks));
        // The answer to an earlier change can come between.
        window.until("it shows", |s| shown(s) == wanted);
        // The menu reads the same from Slack's settings after a new start.
        window.run(|s, _| s.later.picks = None);
        let again = picks(&window.rt.state);
        if ticks != [true; 5] {
            window.run(move |s, _| super::pick(s, again));
            window.until("it shows the same", |s| shown(s) == wanted);
        }
    }
}

#[test]
fn rows_open_beside_the_list_and_saved_ones_in_home() {
    let mut window = window();
    let priya = |s: &State| {
        let items = part(s, Kept::Todo).into_iter();
        let mut items = items.zip(words(s, Kept::Todo));
        let found = items.find(|(_, words)| words.starts_with("does this look aligned"));
        found.unwrap().0.clone()
    };
    let item = priya(&window.rt.state);
    window.click(&format!("todo-row-{}", item.key()));
    let s = &window.rt.state;
    assert_eq!(
        (s.tab, &s.page),
        (Tab::Later, &Page::Channel(item.id.clone()))
    );
    window.run(super::open_saved);
    window.until("the saved items load", |s| {
        let saved = part(s, Kept::Saved);
        !saved.is_empty()
            && !saved
                .iter()
                .any(|item| matches!(item.what, What::Message(None)))
    });
    let s = &window.rt.state;
    assert_eq!((s.tab, &s.page), (Tab::Home, &Page::Saved));
    assert!(part(s, Kept::Saved).iter().all(|item| !item.gone));
}

#[test]
fn news_of_another_device_shows() {
    let mut window = window();
    let item = part(&window.rt.state, Kept::Todo)[0].clone();
    let count = super::count(&window.rt.state);
    let mut saved = serde_json::json!({
        "item_type": item.kind, "item_id": item.id, "ts": item.ts, "date_created": item.created,
        "date_due": 0, "date_completed": 0, "todo_state": "saved",
    });
    let tell = |window: &mut Window, kind: &str, saved: &Value| {
        let value = serde_json::json!({
            "type": kind, "saved": saved, "counts": {"uncompleted_overdue_count": 0},
        });
        let kind = kind.to_owned();
        window.run(move |s, _| super::landed(s, &taut_slack::Event::Other { kind, value }));
    };
    assert!(count > 0);
    tell(&mut window, "saved_updated", &saved);
    let kept = |window: &Window| {
        window
            .rt
            .state
            .later
            .item(&item.key())
            .map(|item| item.kept)
    };
    assert_eq!(kept(&window), Some(Kept::Saved));
    assert_eq!(super::count(&window.rt.state), 0);
    saved["todo_state"] = "completed".into();
    tell(&mut window, "saved_updated", &saved);
    assert_eq!(kept(&window), Some(Kept::Done));
    tell(&mut window, "saved_deleted", &saved);
    assert_eq!(kept(&window), None);
}

#[test]
fn a_list_that_was_on_its_way_does_not_undo_news() {
    let mut window = window();
    let items = part(&window.rt.state, Kept::Todo);
    let [gone, done] = [0, 1].map(|at| items[at].clone());
    let new = "1999999999.000100";
    let news = [
        ("saved_deleted", &gone, &*gone.ts, "to_do"),
        ("saved_updated", &done, &*done.ts, "completed"),
        ("saved_added", &gone, new, "to_do"),
    ];
    let news = news.map(|(kind, item, ts, state)| {
        let value = serde_json::json!({"type": kind, "saved": {
            "item_type": item.kind, "item_id": item.id, "ts": ts, "date_created": item.created,
            "date_due": item.due, "date_completed": 0, "todo_state": state,
        }});
        let kind = kind.to_owned();
        taut_slack::Event::Other { kind, value }
    });
    // Between two frames, so that the answer cannot come before the news.
    window.run(|s, _| {
        super::open(s);
        for event in &news {
            super::landed(s, event);
        }
    });
    window.until("the list is here", |s| !s.later.feeds[0].busy);
    let later = &window.rt.state.later;
    assert!(later.item(&gone.key()).is_none());
    assert_eq!(later.item(&done.key()).unwrap().kept, Kept::Done);
    assert!(later.items.iter().any(|item| item.ts == new));
}
