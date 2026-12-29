use std::time::{Duration, Instant};

use serde_json::json;

use super::add_plugin::EXAMPLE;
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
    // Off and on again, so that it has the keyboard.
    window.click("platform");
    window.click("platform");
    // The keys do what dragging does.
    let command = rune::Mods {
        cmd: true,
        ctrl: true,
        ..rune::Mods::NONE
    };
    window.press_with(rune::Key::Up, command);
    window.press_with(rune::Key::Up, command);
    window.run(|s, _| s.overlay = None);
    let shown = |window: &Window| -> Vec<String> {
        let keys = window.rt.elements().into_iter().filter_map(|it| it.key);
        keys.filter(|key| key.starts_with("tab-")).collect()
    };
    let expected = ["home", "activity", "tools", "files", "later", "more"];
    assert_eq!(shown(&window), expected.map(|name| format!("tab-{name}")));
    window.until("Slack has the order", |s| {
        s.store().pref_text("tab_rail_customization_order")
            == r#"["home","dms","activity","platform","unified-files","later"]"#
    });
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
    let data = std::env::temp_dir().join(format!("ruck-new-plugin-{}", std::process::id()));
    std::fs::remove_dir_all(&data).ok();
    let mut s = State::new(Launch {
        data: Some(data.clone()),
        ..Launch::default()
    });
    let folder = s.plugins.folder().expect("a folder").to_path_buf();
    let path = plugins::write_new(&folder).expect("a new plugin");
    s.plugins.load_folder();
    s.plugins.read_all();
    let error = |s: &State| {
        let plugin = s.plugins.get("MyPlugin").expect("the new plugin");
        plugin.error().map(|error| error.to_string())
    };
    assert_eq!(error(&s), None);
    assert_eq!(s.plugins.get("MyPlugin").unwrap().meta.name, "My plugin");

    std::fs::write(&path, "import { definePlugin } from 'taut'\nnope(").unwrap();
    s.plugins.load_folder();
    s.plugins.read_all();
    assert!(error(&s).is_some());
    // The second one does not replace the first.
    let second = plugins::write_new(&folder).unwrap();
    assert_ne!(second, path);
    std::fs::remove_dir_all(&data).ok();
}

/// A web server that always answers with one plugin.
fn serve(file: std::sync::Arc<std::sync::Mutex<String>>) -> String {
    use std::io::{BufRead, BufReader, Write};
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/Deadlines.tsx", server.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut stream in server.incoming().flatten() {
            BufReader::new(&stream).read_line(&mut String::new()).ok();
            let body = file.lock().unwrap().clone();
            let head = "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length:";
            write!(stream, "{head} {}\r\n\r\n{body}", body.len()).ok();
        }
    });
    url
}

#[test]
fn a_plugin_from_the_web_runs_only_after_a_look_at_it() {
    let data = std::env::temp_dir().join(format!("ruck-web-plugin-{}", std::process::id()));
    std::fs::remove_dir_all(&data).ok();
    let mock = ruck_mock::Options {
        chatter: false,
        ..ruck_mock::Options::default()
    };
    let mut window = Window::open((1280.0, 800.0), Some(mock), Some(data.clone()));
    window.loaded();
    let file = std::sync::Arc::new(std::sync::Mutex::new(EXAMPLE.to_owned()));
    let url = serve(file.clone());

    window.run(|s, _| open(s, "Plugins"));
    window.click("plugin-add-page");
    window.click("plugin-address");
    window.write("ftp://a.example/A.tsx");
    window.click("plugin-get");
    assert!(texts(&mut window).contains("This is not an https:// address."));
    let command = rune::Mods {
        cmd: true,
        ..rune::Mods::NONE
    };
    window.click("plugin-address");
    window.press_with(rune::Key::Text("a".into()), command);
    window.write(&url);
    window.press(rune::Key::Enter);
    let review = |window: &mut Window| {
        let start = Instant::now();
        while !texts(window).contains("What it can do") {
            let late = start.elapsed() > Duration::from_secs(20);
            assert!(!late, "no review: {}", texts(window));
            std::thread::sleep(Duration::from_millis(5));
        }
        texts(window)
    };
    let shown = review(&mut window);
    for part in [
        "Add Deadlines?",
        "Sends data to dates.example",
        "Calls Slack’s reactions.add: reacts as you",
    ] {
        assert!(shown.contains(part), "{part} is not in {shown}");
    }
    let plugin = |window: &Window| {
        let plugin = window.rt.state.plugins.get("Deadlines");
        plugin.map(|plugin| (plugin.meta.description.clone(), plugin.is_running()))
    };
    assert_eq!(plugin(&window), None);
    window.click("plugin-add");
    assert_eq!(plugin(&window), Some(("Shows dates".to_owned(), true)));

    // The same file again changes nothing.
    window.click("plugin-update");
    window.until("Ruck has the answer", |s| {
        s.settings.plugins.adding.is_none()
    });
    let new = EXAMPLE
        .replace("Shows", "Sends")
        .replace("['reactions.add']", "['reactions.add', 'chat.delete']");
    *file.lock().unwrap() = new;
    window.click("plugin-update");
    let shown = review(&mut window);
    assert!(
        shown.contains("chat.delete: deletes your messages\nNEW"),
        "{shown}"
    );
    assert_eq!(shown.matches("NEW").count(), 1);
    assert_eq!(plugin(&window), Some(("Shows dates".to_owned(), true)));
    window.click("plugin-add");
    assert_eq!(plugin(&window), Some(("Sends dates".to_owned(), true)));

    window.click("plugin-remove");
    window.click("confirm-ok");
    assert_eq!(plugin(&window), None);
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

#[test]
fn the_plugins_of_the_older_taut_come_over() {
    use base64::Engine as _;
    use base64::prelude::BASE64_URL_SAFE_NO_PAD as BASE64;
    let folder = std::env::temp_dir().join(format!("ruck-older-{}", std::process::id()));
    std::fs::remove_dir_all(&folder).ok();
    let config = r##"{
      // What the user chose
      "plugins": {
        "WhoReacted": {"enabled": true, "maxAvatars": 5, "gone": 1},
        "Nicknames": {"enabled": false},
        "Oneko": {"enabled": false, "speed": 5000},
        "ThreadJump": {"enabled": true, "step": 100},
        "LastSeen": {"enabled": true, "showLastMessage": false},
        "PrivateChannel": {"enabled": true},
        "AdminBackend": {"enabled": true, "tools": ["fireEngine", "HCB https://a.test/,}",],},
        "OfficeHours": {"status": {"text": "Lunch", "emoji": ":pizza:"}},
        "Experiments": {"enabled": true},
        "NoTrack": {"enabled": true}, /* the last one */
      },
    }"##;
    let save = |plugin: &str, key: &str, text: &str| {
        let space = BASE64.encode(format!("plugin:{plugin}:storage"));
        let space = folder.join("store").join(space);
        std::fs::create_dir_all(&space).unwrap();
        std::fs::write(space.join(format!("{}.txt", BASE64.encode(key))), text).unwrap();
    };
    save("Nicknames", "nicknames", r#"{"U1": "Boss", "U2": "Cat"}"#);
    save("LastSeen", "observed", r#"{"U1": 2000, "U2": 1000}"#);
    let channels = r#"{"ts": 1, "index": {"C1": {"name": "den", "previousNames": ["pit"]}},
        "confirmed": {"C2": {"name": "lair", "ts": 5}, "C3": {"name": "C3"}}}"#;
    save("PrivateChannel", "channels", channels);
    let rules = r#"{"C1": "[{\"type\":[\"admin\"],\"user\":[\"U1\"]},null]"}"#;
    save("RestrictedChannelWarning", "ignoredChannels", rules);
    std::fs::write(folder.join("config.jsonc"), config).unwrap();
    std::fs::write(folder.join("secrets.dat"), "encrypted").unwrap();

    let start = || {
        let mock = ruck_mock::Options::default();
        let mut window = Window::open((1280.0, 800.0), Some(mock), Some(folder.clone()));
        window.loaded();
        window
    };
    let mut window = start();
    window.until("the plugins come", |s| s.prefs.older_taken);
    let shown = texts(&mut window);
    for text in [
        "Turned on: Admin Backend, Last Seen, Private Channel, Who Reacted.",
        "Turned off: Nicknames.",
        "With your settings: Admin Backend, Last Seen, Who Reacted.",
        "enter it again in: Private Channel.",
        "Not in Ruck: Experiments.",
    ] {
        assert!(shown.contains(text), "{text}\n{shown}");
    }
    let state = &window.rt.state;
    let options = json!({
        "WhoReacted": {"maxAvatars": 5},
        "LastSeen": {"searchMessages": false},
        "AdminBackend": {"tools": ["fireEngine", "HCB https://a.test/,}"]},
    });
    assert_eq!(json!(state.plugins.settings.options), options);
    let data =
        |s: &State, plugin: &str, key: &str| s.shared.storage.borrow().data[plugin][key].clone();
    assert_eq!(
        data(state, "Nicknames", "nicknames"),
        json!({"U1": "Boss", "U2": "Cat"})
    );
    let index = json!([
        ["C1", {"name": "den", "before": ["pit"]}],
        ["C2", {"name": "lair", "before": []}],
    ]);
    assert_eq!(data(state, "PrivateChannel", "index"), index);
    let seen = json!([["U2", [1000.0, 1000.0]], ["U1", [2000.0, 2000.0]]]);
    assert_eq!(data(state, "LastSeen", "cache.seen"), seen);
    let rules = json!({"C1": r#"[{"roles":["admin"],"users":["U1"]},null]"#});
    assert_eq!(data(state, "RestrictedChannelWarning", "ignored"), rules);
    let status = json!({"text": "Lunch", "emoji": "pizza"});
    assert_eq!(data(state, "OfficeHours", "status"), status);
    assert_eq!(
        std::fs::read_to_string(folder.join("config.jsonc")).unwrap(),
        config
    );

    // The user changes things here, and the next start leaves them alone.
    window.click("confirm-ok");
    window.run(|s, _| {
        s.plugins.set_enabled("WhoReacted", false);
        let mut storage = s.shared.storage.borrow_mut();
        storage.data["Nicknames"]["nicknames"] = json!({"U1": "Chief"});
        storage.dirty = true;
    });
    window.frame();
    window.run(|s, _| s.quit());
    drop(window);
    let mut window = start();
    let state = &window.rt.state;
    assert!(state.overlay.is_none() && !state.plugins.get("WhoReacted").unwrap().enabled);

    // The button does it again, and what the user saved here stays.
    window.run(|s, _| open(s, "Plugins"));
    window.click("plugin-older");
    let state = &window.rt.state;
    assert!(state.plugins.get("WhoReacted").unwrap().is_running());
    assert_eq!(
        data(state, "Nicknames", "nicknames"),
        json!({"U1": "Chief", "U2": "Cat"})
    );
    window.click("confirm-cancel");
    window.click("plugin-older");
    assert!(overlay::news(&window.rt.state).contains("already has all of it"));
    std::fs::remove_dir_all(folder).ok();
}

#[test]
fn opening_a_message_in_another_client_is_opt_in() {
    use crate::persist::OpenIn;
    let mut window = Window::new();
    window.run(|s, _| open(s, "Ruck"));
    assert_eq!(window.rt.state.prefs.open_in, OpenIn::Off);
    assert!(texts(&mut window).contains("Open a message in\n"));
    window.click("open-in");
    window.click("menu-0-2");
    assert_eq!(window.rt.state.prefs.open_in, OpenIn::Taut);
    let saved = serde_json::to_vec(&window.rt.state.prefs).unwrap();
    let prefs: crate::persist::Prefs = serde_json::from_slice(&saved).unwrap();
    assert_eq!(prefs.open_in, OpenIn::Taut);
}

#[test]
fn idle_restart_is_optional_even_with_an_update_ready() {
    let mut window = Window::new();
    window.run(|s, _| {
        s.update_ready = true;
        open(s, "Ruck");
    });
    assert!(crate::handover::watches_idle(&window.rt.state));
    window.click("restart-when-idle");
    let state = &window.rt.state;
    assert!(!crate::handover::watches_idle(state));
    assert!(crate::update::button(state).is_some());
    let saved = serde_json::to_vec(&state.prefs).unwrap();
    let prefs: crate::persist::Prefs = serde_json::from_slice(&saved).unwrap();
    assert!(!prefs.restart_when_idle);
    window.click("restart-when-idle");
    assert!(crate::handover::watches_idle(&window.rt.state));
}

#[test]
fn the_user_chooses_what_ruck_notes() {
    use ruck_slack::privacy::{Level, Share, Topic};
    let mut window = Window::new();
    window.run(|s, _| open(s, "Ruck"));
    let now = |window: &Window| window.rt.state.prefs.privacy();
    assert_eq!(now(&window).level, Level::Basic);

    window.click("privacy-clicks");
    // The menu has Never, Bug reports and Always.
    window.click("menu-0-2");
    assert_eq!(now(&window).share(Topic::Clicks), Share::Always);
    assert_eq!(now(&window).share(Topic::Keys), Share::Reports);
    assert!(texts(&mut window).contains("with your own changes"));

    window.click("privacy-traces");
    assert!(!now(&window).traces());

    window.run(|_, tx| tx.scroll_into_view("privacy-Nothing"));
    window.click("privacy-Nothing");
    assert_eq!(now(&window).share(Topic::Clicks), Share::Never);
    assert!(!texts(&mut window).contains("with your own changes"));
}
