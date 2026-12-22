//! The page must follow Slack's news, and what the user does must reach Slack.

use serde_json::json;
use taut_slack::Id;

use super::filter::{Filter, Kind};
use crate::cards::Load;
use crate::state::{Page, State, Tab};
use crate::testing::Window;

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
