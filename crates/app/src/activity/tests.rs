//! The page must follow Slack's news, and what the user does must reach Slack.

use ruck_slack::Id;
use serde_json::json;

use super::filter::{Filter, Kind};
use super::item::{Item, Place, What};
use crate::cards::Load;
use crate::state::{Page, State, Tab};
use crate::testing::Window;
use ruck_slack::Ts;

fn window() -> Window {
    let mut window = Window::new();
    window.until("the activity loads", |s| {
        s.activity.lists[0].load == Load::Done && !s.activity.lists[0].items.is_empty()
    });
    window
}

fn say(window: &Window, channel: &str, text: &str) {
    let mock = window.rt.state.mock.as_ref().unwrap();
    mock.say(channel, json!({"text": text, "user": "UADA"}));
}

fn asked(window: &Window) -> Vec<String> {
    let mock = window.rt.state.mock.as_ref().unwrap();
    let requests = mock.requests().into_iter();
    let methods = requests.filter_map(|one| Some(one["method"].as_str()?.to_owned()));
    methods.collect()
}

/// The words of the first row, once it has them.
fn first(s: &State) -> String {
    let item = &s.activity.list().items[0];
    let message = item.message.as_ref();
    message.map_or_else(String::new, |message| message.text.clone())
}

#[test]
fn news_comes_without_another_load() {
    let mut window = window();
    asked(&window);
    let before = super::count(&window.rt.state);
    say(&window, "C0002RANDOM", "one for <@U0ME>");
    window.until("it is the first row", |s| first(s) == "one for <@U0ME>");
    say(&window, "C0002RANDOM", "nothing of interest");
    say(&window, "C0002RANDOM", "two for <@U0ME>");
    window.until("the next one is on top", |s| first(s) == "two for <@U0ME>");
    assert_eq!(super::count(&window.rt.state), before + 2);
    let asked = asked(&window);
    for method in ["activity.feed", "connectInvites.list", "messages.list"] {
        assert!(!asked.iter().any(|one| one == method), "{asked:?}");
    }
}

#[test]
fn a_filter_takes_only_what_fits() {
    let mut window = window();
    window.run(|s, tx| {
        s.open_tab(Tab::Activity, tx);
        super::change_filter(s, |filter| filter.turn(&[Kind::Reactions]));
    });
    window.until("the reactions load", |s| {
        s.activity.list().load == Load::Done
    });
    let shown = window.rt.state.activity.list().items.len();
    say(&window, "C0002RANDOM", "for <@U0ME>");
    window.until("it is on the page with everything", |s| {
        let first = s.activity.lists[0].items[0].message.as_ref();
        first.is_some_and(|message| message.text == "for <@U0ME>")
    });
    assert_eq!(window.rt.state.activity.list().items.len(), shown);
}

#[test]
fn a_row_opens_beside_the_list() {
    let mut window = window();
    say(&window, "C0002RANDOM", "look at this <@U0ME>");
    window.until("it is here", |s| first(s) == "look at this <@U0ME>");
    window.run(|s, tx| s.open_tab(Tab::Activity, tx));
    assert_eq!(window.rt.state.page, Page::Blank);
    let key = window.rt.state.activity.list().items[0].key.clone();
    window.click(&format!("activity-row-{key}"));
    let s = &window.rt.state;
    let channel = s.activity.item(&key).unwrap().channel.clone();
    assert_eq!(
        (s.tab, &s.page),
        (Tab::Activity, &Page::Channel(channel.clone()))
    );
    assert!(!s.activity.item(&key).unwrap().unread);

    // Another tab and back: it is still there. The tab again shows only the list.
    window.run(|s, tx| s.open_tab(Tab::Home, tx));
    window.run(|s, tx| s.open_tab(Tab::Activity, tx));
    assert_eq!(window.rt.state.page, Page::Channel(channel));
    window.run(|s, tx| s.open_tab(Tab::Activity, tx));
    assert_eq!(window.rt.state.page, Page::Blank);

    // What the list did not open belongs to Home.
    let general = Id::new("C0001GENERAL");
    window.run(|s, tx| s.open_channel(&general, tx));
    let s = &window.rt.state;
    assert_eq!(
        (s.tab, &s.page),
        (Tab::Home, &Page::Channel(general.clone()))
    );
}

#[test]
fn the_user_clears_and_takes_it_back() {
    let mut window = window();
    window.run(|s, tx| s.open_tab(Tab::Activity, tx));
    let key = window.rt.state.activity.list().items[0].key.clone();
    let rows = super::shown(&window.rt.state).len();
    let again = |window: &mut Window| {
        window.run(|s, _| {
            s.activity.lists[0].load = Load::Never;
            super::open(s);
        });
        window.until("it loads again", |s| s.activity.lists[0].load == Load::Done);
        super::shown(&window.rt.state).contains(&key)
    };
    window.run(|s, tx| super::clear_one(s, &key, tx));
    assert_eq!(super::shown(&window.rt.state).len(), rows - 1);
    window.until("Slack knows", |_| true);
    assert!(!again(&mut window));
    window.run(|s, _| {
        super::change_filter(s, |filter| filter.cleared = true);
    });
    window.until("the cleared ones load", |s| {
        s.activity.list().load == Load::Done
    });
    assert_eq!(super::shown(&window.rt.state), std::slice::from_ref(&key));
    window.run(|s, tx| {
        super::clear_one(s, &key, tx);
        super::change_filter(s, |filter| *filter = Filter::default());
    });
    assert!(again(&mut window));
}

#[test]
fn a_mention_in_a_followed_thread_is_one_row() {
    let mut window = window();
    let thread = |item: &&super::Item| item.kind == "thread_v2";
    let items = &window.rt.state.activity.lists[0].items;
    let followed = items.iter().find(thread).unwrap();
    let (channel, root) = (followed.channel.clone(), followed.thread.unwrap());
    let reply = |window: &Window, text: &str| {
        let mock = window.rt.state.mock.as_ref().unwrap();
        let reply = json!({"text": text, "user": "UADA", "thread_ts": root.to_string()});
        mock.say(&channel, reply);
    };
    let rows = |s: &State, text: &str| {
        let items = s.activity.lists[0].items.iter();
        let said = items.filter(|item| {
            let message = item.message.as_ref();
            item.channel == channel && message.is_some_and(|message| message.text == text)
        });
        said.map(|item| item.kind.clone()).collect::<Vec<_>>()
    };

    // Slack sends both the mention and the thread.
    reply(&window, "hello <@U0ME>");
    window.until("the mention is here", |s| {
        rows(s, "hello <@U0ME>").contains(&"at_user".to_owned())
    });
    say(&window, "C0002RANDOM", "last <@U0ME>");
    window.until("all news is here", |s| first(s) == "last <@U0ME>");
    let twins = |s: &State| {
        let items = s.activity.lists[0].items.iter();
        items
            .filter(|item| item.thread == Some(root))
            .map(|item| item.kind.clone())
            .collect::<Vec<_>>()
    };
    assert!(!twins(&window.rt.state).contains(&"thread_v2".to_owned()));

    // It is also so in what loads.
    window.run(|s, _| {
        s.activity.lists[0].load = Load::Never;
        super::open(s);
    });
    window.until("it loads again", |s| s.activity.lists[0].load == Load::Done);
    assert!(!twins(&window.rt.state).contains(&"thread_v2".to_owned()));

    // A later reply without a mention brings the thread back.
    reply(&window, "and more");
    window.until("the thread is on top", |s| {
        s.activity.lists[0].items[0].kind == "thread_v2"
    });
    assert!(twins(&window.rt.state).contains(&"at_user".to_owned()));
}

#[test]
fn a_resting_pointer_does_not_keep_the_list_from_the_news() {
    let mut window = window();
    window.run(|s, tx| s.open_tab(Tab::Activity, tx));
    window.until("the invitations over the list load", |s| {
        crate::connect::to_review(s).is_some()
    });
    let rest = |window: &mut Window| (0..90).for_each(|_| window.frame());
    let offset = |window: &mut Window| {
        let result = std::rc::Rc::new(std::cell::Cell::new(None));
        let read = result.clone();
        window.run(|_, tx| {
            tx.read_scroll_offset(super::LIST, move |_: &mut State, at, _| {
                read.set(at.map(|at| at.offset[1]));
            });
        });
        result.get().unwrap()
    };
    let top = |window: &Window, key: &str| {
        let key = format!("activity-row-{key}");
        let elements = window.rt.elements().into_iter();
        let mut rows = elements.filter(|one| one.key.as_deref() == Some(&*key));
        rows.next().map(|row| row.rect[1])
    };
    let key = |s: &State, at: usize| s.activity.list().items[at].key.clone();
    let news = |window: &mut Window, words: &str| {
        say(window, "C0002RANDOM", words);
        window.until("it is the first row", |s| first(s) == words);
        rest(window);
    };
    // The reader goes down with the pointer. Then they press a key somewhere else.
    window.rt.pointer_move(700.0, 500.0);
    window.rt.wheel(700.0, 500.0, -500.0);
    rest(&mut window);
    assert!(offset(&mut window) > 40.0);
    window.press(rune::Key::Function(15));
    news(&mut window, "one for <@U0ME>");
    assert_eq!(offset(&mut window), 0.0);

    // Keys in the list keep the place of the reader.
    let held = key(&window.rt.state, 1);
    window.run(move |_, tx| tx.focus(format!("activity-row-{held}"), true));
    rest(&mut window);
    window.rt.wheel(700.0, 500.0, -500.0);
    rest(&mut window);
    window.rt.pointer_move(700.0, 5.0);
    window.frame();
    let before = offset(&mut window);
    assert!(before > 40.0);
    let seen = key(&window.rt.state, 2);
    let place = top(&window, &seen);
    assert!(place.is_some());
    news(&mut window, "two for <@U0ME>");
    assert!(offset(&mut window) + 0.5 >= before);
    assert_eq!(top(&window, &seen), place);

    // In a window that has not the focus, nobody reads the list.
    window.run(|s, tx| s.on_focus(false, tx));
    news(&mut window, "three for <@U0ME>");
    window.run(|s, tx| s.on_focus(true, tx));
    assert_eq!(offset(&mut window), 0.0);
}

#[test]
fn news_scrolls_up_unless_the_user_is_in_the_list() {
    check_news_scroll(true);
}

#[test]
fn news_scrolls_up_without_invitations() {
    check_news_scroll(false);
}

fn check_news_scroll(invitations: bool) {
    let mut window = window();
    window.run(|s, tx| s.open_tab(Tab::Activity, tx));
    window.until("the invitations over the list load", |s| {
        crate::connect::to_review(s).is_some()
    });
    // Without invitations the first row itself moves when news arrives.
    if !invitations {
        window.run(|s, _| s.directory.connect = Default::default());
    }
    let rest = |window: &mut Window| (0..90).for_each(|_| window.frame());
    let top = |window: &Window, key: &str| {
        let key = format!("activity-row-{key}");
        let elements = window.rt.elements().into_iter();
        let mut rows = elements.filter(|one| one.key.as_deref() == Some(&*key));
        rows.next().map(|row| row.rect[1])
    };
    let key = |s: &State, at: usize| s.activity.list().items[at].key.clone();
    // Just after midnight all else is from yesterday, which has a heading.
    say(&window, "C0002RANDOM", "zero for <@U0ME>");
    window.until("it is the first row", |s| first(s) == "zero for <@U0ME>");
    window.run(|_, tx| tx.scroll_to_instant(super::LIST, 0.0, 0.0));
    rest(&mut window);
    let start = top(&window, &key(&window.rt.state, 0)).unwrap();
    say(&window, "C0002RANDOM", "one for <@U0ME>");
    window.until("it is the first row", |s| first(s) == "one for <@U0ME>");
    rest(&mut window);
    assert_eq!(top(&window, &key(&window.rt.state, 0)), Some(start));

    // The reader keeps their place even when invitations are still in view.
    window.rt.pointer_move(700.0, 500.0);
    for offset in [50.0, 150.0, 500.0] {
        window.run(move |_, tx| tx.scroll_to_instant(super::LIST, 0.0, offset));
        rest(&mut window);
        let shown = (0..9).map(|at| key(&window.rt.state, at));
        let mut shown = shown.filter_map(|key| Some((top(&window, &key)?, key)));
        let (before, read) = shown.find(|(top, _)| *top > start).unwrap();
        let words = format!("news at {offset} for <@U0ME>");
        say(&window, "C0002RANDOM", &words);
        window.until("it is the first row", |s| first(s) == words);
        rest(&mut window);
        assert_eq!(top(&window, &read), Some(before), "offset {offset}");
    }

    // It is somewhere else.
    window.rt.pointer_move(700.0, 5.0);
    window.frame();
    say(&window, "C0002RANDOM", "three for <@U0ME>");
    window.until("it is the first row", |s| first(s) == "three for <@U0ME>");
    rest(&mut window);
    assert_eq!(top(&window, &key(&window.rt.state, 0)), Some(start));
}

#[test]
fn a_direct_message_without_a_channel_keeps_its_place() {
    let window = Window::new();
    let item = Item {
        key: "dm".into(),
        kind: "dm".into(),
        at: Ts::ZERO,
        what: What::Direct,
        channel: "D9".into(),
        ts: Ts::ZERO,
        thread: None,
        unread: false,
        cleared: false,
        by_app: false,
        message: None,
        root: None,
    };
    assert!(window.rt.state.store().channel("D9").is_none());
    let place = item.place(&window.rt.state);
    assert!(matches!(place, Place::Words(words) if words == "Direct message"));
}

#[test]
fn a_new_reaction_shows_on_the_bell_for_a_moment() {
    let mut window = window();
    let mock = window.rt.state.mock.as_ref().unwrap();
    let ts = mock.say("C0002RANDOM", json!({"user": "U0ME", "text": "a haiku"}));
    mock.react("C0002RANDOM", &ts, "UADA", "fire");
    window.until("the rail shows the reaction", |s| {
        super::flash(s) == Some("fire")
    });
    let keys = |window: &Window| -> Vec<String> {
        window
            .rt
            .elements()
            .into_iter()
            .filter_map(|one| one.key)
            .collect()
    };
    let shown = keys(&window);
    assert!(
        shown.iter().any(|key| key == "tab-activity-reaction-fire"),
        "the reaction replaces the bell: {shown:?}"
    );
    assert!(
        shown.iter().any(|key| key == "tab-activity"),
        "the activity tab is there: {shown:?}"
    );
    window.run(|s, tx| {
        assert!(super::tick(s, 1e12, tx), "the flash ends");
    });
    window.until("the bell comes back", |s| super::flash(s).is_none());
    let shown = keys(&window);
    assert!(
        !shown
            .iter()
            .any(|key| key.starts_with("tab-activity-reaction-")),
        "the reaction is gone: {shown:?}"
    );
    assert!(
        shown.iter().any(|key| key == "tab-activity"),
        "the activity tab is back: {shown:?}"
    );
}

#[test]
fn a_reaction_row_shows_who_reacted_when_hovered() {
    let mut window = window();
    let mock = window.rt.state.mock.as_ref().unwrap();
    mock.say(
        "C0002RANDOM",
        json!({
            "user": "U0ME",
            "text": "a message of mine",
            "reactions": [{"name": "fire", "count": 2, "users": ["UADA", "UCHIYO"]}]
        }),
    );
    window.run(|s, tx| {
        s.open_tab(Tab::Activity, tx);
        super::change_filter(s, |filter| filter.turn(&[Kind::Reactions]));
    });
    let has = |s: &State| {
        s.activity.list().items.iter().any(|item| {
            matches!(item.what, What::Reaction { .. })
                && item
                    .message
                    .as_ref()
                    .is_some_and(|message| !message.reactions.is_empty())
        })
    };
    window.until("the reactions load with their messages", |s| {
        s.activity.list().load == Load::Done && has(s)
    });
    let key = window
        .rt
        .state
        .activity
        .list()
        .items
        .iter()
        .find(|item| {
            matches!(item.what, What::Reaction { .. })
                && item
                    .message
                    .as_ref()
                    .is_some_and(|message| !message.reactions.is_empty())
        })
        .unwrap()
        .key
        .clone();
    let prefix = format!("activity-{key}-reaction-");
    let pill = window
        .rt
        .elements()
        .into_iter()
        .find(|one| {
            one.key
                .as_deref()
                .is_some_and(|key| key.starts_with(&prefix))
        })
        .expect("the reaction row has a pill");
    window.rt.pointer_move(
        pill.rect[0] + pill.rect[2] / 2.0,
        pill.rect[1] + pill.rect[3] / 2.0,
    );
    for _ in 0..30 {
        window.frame();
    }
    let hint = window
        .rt
        .elements()
        .into_iter()
        .find(|one| one.key.as_deref() == Some("reaction-hint"))
        .expect("hovering a reaction in the activity list shows who reacted");
    assert!(
        hint.rect[2] > 0.0 && hint.rect[3] > 0.0,
        "the hint is drawn"
    );
}
