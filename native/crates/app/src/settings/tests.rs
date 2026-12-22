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
