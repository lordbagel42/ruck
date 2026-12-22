use std::time::{Duration, Instant};

use super::*;
use crate::launch::Launch;
use crate::testing::Window;

fn texts(window: &mut Window) -> String {
    window.frame();
    let texts = window.rt.elements().into_iter().filter_map(|it| it.text);
    texts.map(|text| format!("{text}\n")).collect()
}

#[test]
fn a_setting_changes_the_window_behind_it_and_stays() {
    let mut window = Window::new();
    window.run(|s, _| open(s, "Messages & media"));
    assert!(!window.rt.state.store().prefs.hours_24);
    window.click("Show times with 24-hour clock");
    window.click("display_real_names_override-1");
    window.click("messages_theme-dense");
    let prefs = window.rt.state.store().prefs;
    assert!(prefs.hours_24 && prefs.full_names && prefs.compact);
    // Slack answers with the same values.
    window.until("Slack has the settings", |s| {
        s.store().pref_text("messages_theme") == "dense" && s.store().pref_on("time24", false)
    });

    window.run(|s, _| open(s, "Navigation"));
    window.click("dms");
    window.run(|s, _| s.overlay = None);
    window.until("the author loads", |s| s.store().user("UTOMO").is_some());
    window.until("the names land", |s| s.store().user("UTOMO").is_some());
    let shown = texts(&mut window);
    assert!(shown.contains("Tomo Sato"), "{shown}");
    let (rail, _) = shown.split_once("Threads\n").unwrap();
    assert!(
        !rail.contains("DMs\n") && rail.contains("Files\n"),
        "{rail}"
    );

    window.run(|s, _| open(s, "Home"));
    window.click("sidebar_behavior-hide_read_channels");
    let state = &window.rt.state;
    let store = state.store();
    let listed = crate::sidebar::order(state);
    assert!(listed.len() > 1);
    for id in listed {
        // The open conversation stays.
        let open = state.page == crate::state::Page::Channel(id.clone());
        assert!(open || store.is_unread(store.channel(&id).unwrap()), "{id}");
    }
}

#[test]
fn an_address_for_emails_is_made_and_disabled() {
    let mut window = Window::new();
    window.run(|s, _| open(s, "Messages & media"));
    window.run(|_, tx| tx.scroll_into_view("get-address"));
    window.click("get-address");
    window.until("Slack makes an address", |s| {
        !s.settings.addresses.is_empty()
    });
    assert!(texts(&mut window).contains("k3x9@test.example.com"));
    // It is still there when the page opens again.
    window.run(|s, _| {
        s.settings.addresses.clear();
        open(s, "Messages & media");
    });
    window.until("Slack tells the address", |s| {
        !s.settings.addresses.is_empty()
    });
    window.run(|_, tx| tx.scroll_into_view("disable-address"));
    window.click("disable-address");
    window.click("confirm-ok");
    window.until("the address is gone", |s| s.settings.addresses.is_empty());
}

#[test]
fn dates_follow_the_language() {
    let mut window = Window::new();
    let friday = 1_704_456_000;
    let day = |_: &State| crate::messages::when::long_day(friday);
    assert_eq!(day(&window.rt.state), "January 5, 2024");
    window.run(|s, _| set(s, "locale", "de-DE"));
    window.frame();
    assert_eq!(day(&window.rt.state), "5. Januar 2024");
    window.run(|s, _| set(s, "locale", "en-US"));
    window.frame();
}

#[test]
fn the_simplified_layout_shows_one_part_at_a_time() {
    let mut window = Window::new();
    window.run(crate::simple::start);
    for _ in 0..3 {
        window.click("tour-next");
    }
    assert!(!texts(&mut window).contains("Welcome to Simplified"));
    window.click("tab-home");
    let shown = texts(&mut window);
    assert!(shown.contains("Browse all channels") || shown.contains("Starred"));
    assert!(!shown.contains("Activity\n"), "{shown}");
    let general = {
        let store = window.rt.state.store();
        let mut channels = store.channels();
        let general = channels.find(|channel| &*channel.name == "general");
        general.expect("a channel").id.clone()
    };
    window.click(&format!("channel-{general}"));
    let shown = texts(&mut window);
    assert!(shown.contains("#general") && !shown.contains("Starred"));
    window.click("back");
    assert!(texts(&mut window).contains("Starred"));
    window.click("back");
    assert!(texts(&mut window).contains("Activity\n"));
    window.click("exit-simple");
    assert!(!window.rt.state.prefs.simple);
}

#[test]
fn a_new_plugin_loads_and_shows_its_mistakes() {
    let data = std::env::temp_dir().join(format!("taut-new-plugin-{}", std::process::id()));
    std::fs::remove_dir_all(&data).ok();
    let mut s = State::new(Launch {
        data: Some(data.clone()),
        ..Launch::default()
    });
    let folder = s.plugins.folder().expect("a folder").to_path_buf();
    let path = plugins::write_new(&folder).expect("a new plugin");
    s.plugins.load_folder();
    let error = |s: &State| {
        let plugin = s.plugins.get("MyPlugin").expect("the new plugin");
        plugin.error().map(|error| error.to_string())
    };
    assert_eq!(error(&s), None);
    assert_eq!(s.plugins.get("MyPlugin").unwrap().meta.name, "My plugin");

    std::fs::write(&path, "import { definePlugin } from 'taut'\nnope(").unwrap();
    s.plugins.load_folder();
    assert!(error(&s).is_some());
    // The second one does not replace the first.
    let second = plugins::write_new(&folder).unwrap();
    assert_ne!(second, path);
    std::fs::remove_dir_all(&data).ok();
}

#[test]
#[ignore = "prints numbers"]
fn pages_draw_fast() {
    let mut window = Window::new();
    for page in pages::PAGES {
        window.run(|s, _| open(s, page.title));
        let start = Instant::now();
        for _ in 0..20 {
            window.rt.invalidate();
            window.frame();
        }
        let each = start.elapsed() / 20;
        println!("{}: {each:?}", page.title);
        assert!(each < Duration::from_millis(500));
    }
}

#[test]
fn the_audio_page_tries_the_devices() {
    let mut window = Window::new();
    window.run(|s, _| open(s, "Audio & video"));
    window.until("the camera shows", |s| s.huddle.looks_at().is_some());
    window.click("agc");
    assert!(window.rt.state.prefs.keeps_gain);
    window.run(|_, tx| tx.scroll_into_view("video_background_filter"));
    window.click("video_background_filter");
    assert!(crate::huddle::scenery::is_blur(&window.rt.state));
    assert!(!texts(&mut window).contains("Animations are turned off"));
    window.run(|s, _| set(s, "a11y_animations", "false"));
    assert!(texts(&mut window).contains("Animations are turned off"));

    window.run(|_, tx| tx.scroll_into_view("prefs-run-test"));
    window.click("prefs-run-test");
    window.until("the user must listen", |s| s.settings.waits_for_ears());
    window.frame();
    assert!(window.rt.state.huddle.looks_at().is_none());
    window.run(|_, tx| tx.scroll_into_view("prefs-hear-not"));
    window.click("prefs-hear-not");
    window.until("the test ends", |s| s.settings.ended_test());
    let shown = texts(&mut window);
    assert_eq!(shown.matches("Pass\n").count(), 8, "{shown}");
    assert_eq!(shown.matches("Fail\n").count(), 1, "{shown}");
    window.run(|_, tx| tx.scroll_into_view("prefs-copy-test"));
    window.click("prefs-copy-test");
    let copied = devices::copied(&window.rt.state);
    assert!(copied.contains("audio-output=Failed,\n") && copied.contains("network-tcp=Succeeded,"));

    // The camera and the microphone stop when nobody looks at the page.
    window.run(|s, _| s.overlay = None);
    window.frame();
    assert!(window.rt.state.huddle.looks_at().is_none());
}

#[test]
fn the_phone_gets_a_rule_of_its_own_and_loses_it() {
    let mut window = Window::new();
    window.run(|s, _| open(s, "Notifications"));
    let rules = |window: &Window| {
        let store = window.rt.state.store();
        [
            store.pref_text("global_desktop").to_owned(),
            store.pref_text("global_mobile").to_owned(),
        ]
    };
    let choose = |window: &mut Window, key: &str, item: &str| {
        window.run(|_, tx| tx.scroll_into_view(key));
        window.click(key);
        window.frame();
        window.click(item);
    };
    window.run(|s, _| set(s, "global_mobile", "mentions_dms"));
    window.run(|s, _| set(s, "global_desktop", "mentions_dms"));
    choose(&mut window, "global_desktop", "menu-0-0");
    assert_eq!(rules(&window), ["everything", "everything"]);

    window.run(|_, tx| tx.scroll_into_view("mobile-overrides"));
    window.click("mobile-overrides");
    window.frame();
    choose(&mut window, "global_mobile", "menu-0-1");
    assert_eq!(rules(&window), ["everything", "mentions_dms"]);
    window.click("mobile-overrides");
    assert_eq!(rules(&window), ["everything", "everything"]);
}

#[test]
fn the_words_for_a_screen_reader_move_and_come_back() {
    let mut window = Window::new();
    window.run(|s, _| open(s, "Accessibility"));
    window.run(|_, tx| tx.scroll_into_view("verbosity-alt_text"));
    window.click("verbosity-alt_text");
    window.run(|_, tx| tx.focus("verbosity-alt_text", true));
    window.press_with(rune::Key::Up, rune::Mods::CTRL);
    let order = |window: &Window| {
        let parts = crate::messages::spoken::chosen(&window.rt.state.store());
        let parts = parts.into_iter().take(3);
        parts.map(|(part, on)| (part.id(), on)).collect::<Vec<_>>()
    };
    let moved = [
        ("sender", true),
        ("alt_text", false),
        ("message_text", true),
    ];
    assert_eq!(order(&window), moved);
    window.run(|_, tx| tx.scroll_into_view("verbosity-reset"));
    window.click("verbosity-reset");
    window.click("confirm-ok");
    let usual = [("sender", true), ("message_text", true), ("alt_text", true)];
    assert_eq!(order(&window), usual);
}

#[test]
fn an_account_of_a_workflow_goes_away() {
    let mut window = Window::new();
    window.run(|s, _| open(s, "Connected accounts"));
    window.until("the accounts come", |s| s.settings.accounts.is_some());
    window.click("manage-ATICKETS");
    window.click("disconnect-Et0TICKET");
    window.click("disconnect-ok");
    window.until("the account is gone", |s| {
        s.settings.accounts.iter().flatten().count() == 1
    });
    // Its window had nothing left to show.
    let shown = texts(&mut window);
    assert!(!shown.contains("Tickets") && shown.contains("3 connected accounts"));
}
