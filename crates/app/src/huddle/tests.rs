//! The whole app in huddles with made-up people, over the media server of the test workspace.

use ruck_huddle::Voice;
use ruck_slack::Id;
use ruck_slack::huddles::{Draw, DrawKind, MOMENTS, Peer, STAYS, Whom};
use serde_json::json;

use super::video::Place;
use super::{Link, WINDOW, stage};
use crate::menus::Row;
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
    inside_of(Window::new())
}

fn inside_of(mut window: Window) -> Window {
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
fn a_pinned_person_comes_first() {
    let mut window = inside();
    for user in ["UADA", "UWREN"] {
        come(&window, user, Voice::Silence, true);
    }
    window.until("both are here", |s| count(s) == 3);
    turn(&mut window);
    let order = |window: &Window| -> Vec<String> {
        let s = &window.rt.state;
        let faces = super::window::faces(s, s.huddle.live.as_ref().unwrap(), None);
        let user = |face| match face {
            super::window::Face::Person { user, .. } => user.to_string(),
            super::window::Face::Screen(_) => "screen".to_owned(),
        };
        faces.into_iter().map(user).collect()
    };
    let last = order(&window).pop().unwrap();
    window.run(|s, tx| {
        let rows = super::window::tile_rows(s, &last.as_str().into());
        crate::menus::show(s, rows, [0.0; 2], tx);
    });
    // The last line of the menu.
    window.click("menu-0-2");
    assert_eq!(order(&window)[..2], ["U0ME".to_owned(), last.clone()]);
    window.click(&format!("huddle-pin-{last}"));
    assert_eq!(
        order(&window).pop(),
        Some(last),
        "it is not pinned any more"
    );
}

/// The texts of the toasts that show now.
fn news(s: &State) -> String {
    crate::overlay::news(s)
}

#[test]
fn a_plugin_logs_what_happens() {
    let mut window = inside();
    window.until("the plugin runs", |s| {
        let plugin = s.plugins.get("HuddleActivity");
        plugin.is_some_and(|plugin| plugin.is_running())
    });
    let channel = general(&window);
    come(&window, "UADA", Voice::Silence, false);
    come(&window, "UWREN", Voice::Silence, false);
    window.until("both are here", |s| count(s) == 3);
    let live = window.rt.state.huddle.live.as_ref().unwrap();
    let of = |user: &str| {
        let mut people = live.people.iter();
        let person = people.find(|person| *person.user == *user).unwrap();
        person.attendees[0].clone()
    };
    let (own, wren) = (live.attendee.clone(), of("UWREN"));
    let mute = |whom: &str| Peer {
        mute: Some(Whom { peer: whom.into() }),
        ..Peer::default()
    };
    let mock = window.rt.state.mock.as_ref().unwrap();
    mock.tell("UADA", MOMENTS, &mute(&wren).write());
    window.until("ada muted wren", |s| {
        let name = |id: &str| s.user_name(&Id::new(id));
        news(s).contains(&format!("{} muted {}.", name("UADA"), name("UWREN")))
    });
    let mock = window.rt.state.mock.as_ref().unwrap();
    mock.tell("UADA", MOMENTS, &mute(&own).write());
    window.until("ada muted the user", |s| news(s).contains(" muted you."));
    assert!(window.rt.state.huddle.live.as_ref().unwrap().muted);
    for (fields, says) in [
        (
            json!({"name": "Standup"}),
            "renamed the huddle to \"Standup\".",
        ),
        (
            json!({"background_id": "NIGHT_SKY"}),
            "changed the huddle theme to Night sky.",
        ),
        (
            json!({"locale": "de-DE"}),
            "changed the huddle language to German (DE).",
        ),
        (json!({"knocks": {"UWREN": "pending"}}), "asked to join."),
    ] {
        let mock = window.rt.state.mock.as_ref().unwrap();
        mock.change_huddle("UADA", &channel, &fields);
        window.until(says, |s| news(s).contains(says));
    }
    // Slack repeats the state of a sticker, and only the first one is news.
    for _ in 0..2 {
        let mock = window.rt.state.mock.as_ref().unwrap();
        let hand = Peer::sticker("R1", "UADA", Some(super::RAISED_HAND), 1);
        mock.tell("UADA", STAYS, &hand.write());
    }
    turn(&mut window);
    window.run(|_, tx| tx.resize_window(super::LARGE));
    window.click("huddle-tab-HuddleActivity");
    let log = |window: &mut Window| {
        window.rt.invalidate();
        window.frame();
        let texts = window.rt.elements().into_iter().filter_map(|it| it.text);
        texts.map(|text| format!("{text}\n")).collect::<String>()
    };
    let start = std::time::Instant::now();
    while !log(&mut window).contains("raised a hand") && start.elapsed().as_secs() < 10 {}
    let log = log(&mut window);
    assert_eq!(log.matches("raised a hand").count(), 1, "{log}");
    assert_eq!(
        log.matches("ada\nchanged the huddle theme").count(),
        1,
        "{log}"
    );
    assert!(log.contains("muted you"), "{log}");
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

fn film(window: &Window, user: &str, screen: bool, on: bool) {
    window
        .rt
        .state
        .mock
        .as_ref()
        .unwrap()
        .film(user, screen, on);
}

fn has_picture(place: Option<&std::sync::Arc<Place>>) -> bool {
    place.is_some_and(|place| place.size().is_some())
}

#[test]
fn cameras_show_on_the_tiles() {
    let mut window = inside();
    turn(&mut window);
    come(&window, "UADA", Voice::Silence, false);
    window.until("ada is here", |s| count(s) == 2);
    film(&window, "UADA", false, true);
    window.until("a picture of ada", |s| {
        let live = s.huddle.live.as_ref().unwrap();
        has_picture(live.videos.camera_of("UADA", "U0ME"))
    });
    window.click("huddle-camera");
    window.until("the user's own picture", |s| {
        let live = s.huddle.live.as_ref().unwrap();
        has_picture(live.videos.camera_of("U0ME", "U0ME"))
    });
    window.click("huddle-camera");
    film(&window, "UADA", false, false);
    window.until("no videos", |s| {
        let live = s.huddle.live.as_ref().unwrap();
        live.videos.camera.is_none() && live.videos.others.is_empty()
    });
}

#[test]
fn the_user_looks_at_their_camera_before_the_others_do() {
    let mut window = inside();
    turn(&mut window);
    window.click("huddle-video");
    window.until("a preview", |s| {
        let preview = s.huddle.preview.as_ref();
        has_picture(preview.map(|preview| &preview.place))
    });
    let live = window.rt.state.huddle.live.as_ref().unwrap();
    assert!(live.videos.camera.is_none(), "nobody else sees it");
    window.click("huddle-camera-use");
    window.until("the camera is on", |s| {
        let live = s.huddle.live.as_ref().unwrap();
        s.huddle.preview.is_none() && live.videos.camera.is_some()
    });
}

/// The box of the part whose path ends with this.
fn rect(window: &Window, key: &str) -> [f32; 4] {
    let all = window.rt.elements();
    let found = all.iter().find(|one| one.path.ends_with(key));
    found.unwrap_or_else(|| panic!("{key} does not show")).rect
}

#[test]
fn the_preferences_open_over_the_huddle() {
    let mut window = inside();
    turn(&mut window);
    window.click("huddle-audio");
    window
        .rt
        .click_by_role("menuitem", "Audio & video preferences");
    window.frame();
    assert!(crate::overlay::in_huddle(&window.rt.state));
    rect(&window, "prefs");
    window.click("dialog-close");
    assert!(window.rt.state.overlay.is_none());
}

#[test]
fn the_camera_settings_fit_in_the_small_window() {
    for (width, height) in [super::SMALL, super::LEAST] {
        let mut window = inside_of(Window::sized(width, height));
        turn(&mut window);
        // The widest button is the one that switches a running camera.
        window.click("huddle-camera");
        window.click("huddle-video");
        window.run(|s, _| {
            let preview = s.huddle.preview.as_mut().unwrap();
            preview.problem = Some(super::video::NO_CAMERA.to_owned());
        });
        window.frame();
        let [x, y, w, h] = rect(&window, "huddle-camera-panel");
        assert!(x >= 0.0 && y >= super::window::TITLE, "{x} {y}");
        assert!(x + w <= width && y + h <= height - super::TOOLBAR + 8.0);
        for part in window.rt.elements() {
            let inside = part.path.contains("huddle-camera-panel/");
            let [px, py, pw, ph] = part.rect;
            let fits = px >= x && py >= y && px + pw <= x + w + 0.5 && py + ph <= y + h + 0.5;
            assert!(!inside || fits, "{} is at {:?}", part.path, part.rect);
        }
    }
}

#[test]
fn a_bug_in_the_window_of_the_huddle_can_be_reported() {
    let (width, height) = super::LEAST;
    let mut window = inside_of(Window::sized(width, height));
    turn(&mut window);
    window.click("report-bug");
    assert!(crate::feedback::is_open(&window.rt.state));
    window.frame();
    let [x, _, w, _] = rect(&window, "feedback-guide");
    assert!(x >= 0.0 && x + w <= width, "{x} {w}");
    window.click("huddle-share");
    window.until("the user can write", |s| {
        crate::feedback::picked(s).is_some()
    });
    let name = crate::feedback::picked(&window.rt.state);
    assert!(name.unwrap().ends_with("huddle-share"));
    assert!(
        window
            .rt
            .state
            .huddle
            .live
            .as_ref()
            .unwrap()
            .videos
            .screen
            .is_none()
    );
    window.frame();
    window.write("It is broken");
    window.click("feedback-send");
    window.until("the report is out", |s| news(s).contains("sent"));
    let reports = window.rt.state.mock.as_ref().unwrap().reports();
    assert_eq!(reports.len(), 1);
    // The main window has a form of its own.
    window.click("report-bug");
    window.rt.set_window_key(None);
    window.run(|s, _| crate::overlay::moved(s, false));
    assert!(!crate::feedback::is_open(&window.rt.state));
}

#[test]
fn the_room_behind_the_user_stays_hidden() {
    use ruck_huddle::Backdrop;

    let mut window = inside();
    turn(&mut window);
    window.click("huddle-video");
    window.click("huddle-camera-scenery");
    window.click("scenery-OFFICE");
    let behind = |s: &State| super::scenery::current(s).get();
    window.until("the picture is there", move |s| {
        matches!(behind(s), Backdrop::Picture(_))
    });
    window.click("scenery-");
    assert!(matches!(behind(&window.rt.state), Backdrop::Real));
    // The user counts on a picture, also when it does not load.
    window.run(|s, _| s.prefs.scenery = "CUSTOM".into());
    let now = behind(&window.rt.state);
    assert!(matches!(now, Backdrop::Blur));
    window.until("the user hears of it", |s| {
        news(s).contains("Could not load the video background")
    });
}

#[test]
fn a_shared_screen_shows_large_until_the_user_goes_back() {
    let mut window = inside();
    turn(&mut window);
    come(&window, "UADA", Voice::Silence, false);
    window.until("ada is here", |s| count(s) == 2);
    film(&window, "UADA", true, true);
    let me: Id = "U0ME".into();
    let own = me.clone();
    window.until("a picture of the screen", move |s| {
        let live = s.huddle.live.as_ref().unwrap();
        stage::active(live, &own).is_some_and(|share| share.place.size().is_some())
    });
    window.click("huddle-zoom-in");
    window.click("huddle-to-grid");
    let live = window.rt.state.huddle.live.as_ref().unwrap();
    assert!(stage::active(live, &me).is_none());
    let stream = live.videos.shares(&me)[0].stream.unwrap();
    window.click(&format!("huddle-share-{stream}"));
    let live = window.rt.state.huddle.live.as_ref().unwrap();
    assert!(stage::active(live, &me).is_some());
    // The user's own share stands beside it, and ends with the same button.
    window.click("huddle-share");
    window.until("two screens", {
        let me = me.clone();
        move |s| s.huddle.live.as_ref().unwrap().videos.shares(&me).len() == 2
    });
    window.click("huddle-share");
    film(&window, "UADA", true, false);
    window.until("no screens", move |s| {
        s.huddle
            .live
            .as_ref()
            .unwrap()
            .videos
            .shares(&me)
            .is_empty()
    });
}

#[test]
fn audio_only_mode_turns_the_cameras_off_and_on_again() {
    let mut window = inside();
    turn(&mut window);
    come(&window, "UADA", Voice::Silence, false);
    window.until("ada is here", |s| count(s) == 2);
    film(&window, "UADA", false, true);
    window.click("huddle-camera");
    let both = |s: &State| {
        let videos = &s.huddle.live.as_ref().unwrap().videos;
        has_picture(videos.camera_of("UADA", "U0ME"))
            && has_picture(videos.camera_of("U0ME", "U0ME"))
    };
    window.until("both pictures", both);
    window.click("huddle-signal");
    window.click("huddle-audio-only");
    window.until("the call sends no video to the user", |s| {
        let live = s.huddle.live.as_ref().unwrap();
        live.videos.camera.is_none() && live.videos.watches_nobody()
    });
    let live = window.rt.state.huddle.live.as_ref().unwrap();
    assert_eq!(live.sticker.as_deref(), Some("speaker"));
    window.click("huddle-audio-only");
    window.until("both pictures again", both);
    let live = window.rt.state.huddle.live.as_ref().unwrap();
    assert!(live.sticker.is_none() && !live.videos.watches_nobody());
}

#[test]
fn the_connection_panel_measures_and_helps() {
    let mut window = inside();
    turn(&mut window);
    window.click("huddle-signal");
    window.click("huddle-section-Network");
    window.until("numbers of the network", |s| {
        s.huddle.live.as_ref().unwrap().health.is_some()
    });
    window.frame();
    let texts = |window: &mut Window| {
        window.frame();
        let texts = window.rt.elements().into_iter().filter_map(|it| it.text);
        texts.map(|text| format!("{text}\n")).collect::<String>()
    };
    assert!(texts(&mut window).contains("Latency\n"));
    window.rt.wheel(200.0, 500.0, -300.0);
    window.frame();
    window.click("huddle-help-0");
    // The old page leaves with a motion.
    for _ in 0..30 {
        window.frame();
    }
    let page = texts(&mut window);
    assert!(
        page.contains("Try a different microphone") && !page.contains("Latency\n"),
        "{page}"
    );
    window.click("huddle-help-back");
    window.click("huddle-signal");
    assert!(window.rt.state.huddle.checkup.section.is_none());
}

#[test]
fn a_gif_goes_to_everyone_and_comes_from_others() {
    let mut window = inside();
    come(&window, "UADA", Voice::Silence, true);
    window.until("ada is here", |s| count(s) == 2);
    turn(&mut window);
    window.click("huddle-emoji");
    window.click("huddle-mood-GIFs");
    window.until("the popular ones", |s| !crate::gifs::urls(s).is_empty());
    window.click("gif-search");
    window.write("cat");
    window.until("cats", |s| {
        let urls = crate::gifs::urls(s);
        !urls.is_empty() && urls.iter().all(|url| url.contains("/cat-"))
    });
    let second = crate::gifs::urls(&window.rt.state).swap_remove(1);
    window.click("gif-1");
    assert!(window.rt.state.overlay.is_none(), "the picker closes");
    let kind = ruck_slack::huddles::ReactionKind::Gif;
    let from_ada = second.replace("cat", "dog");
    let peer = Peer::react("", &from_ada, kind);
    let mock = window.rt.state.mock.as_ref().unwrap();
    mock.tell("UADA", MOMENTS, &peer.write());
    window.until("ada's film", |s| {
        let live = s.huddle.live.as_ref().unwrap();
        live.reactions.len() == 2
    });
    let live = window.rt.state.huddle.live.as_ref().unwrap();
    let shown: Vec<_> = live
        .reactions
        .iter()
        .map(|reaction| (&*reaction.user, reaction.gif, reaction.emoji.clone()))
        .collect();
    assert_eq!(shown, [("U0ME", true, second), ("UADA", true, from_ada)]);
}

#[test]
fn an_effect_flies_and_a_theme_changes_for_everyone() {
    let mut window = inside();
    turn(&mut window);
    window.click("huddle-emoji");
    window.click("huddle-mood-Effects");
    window.click("huddle-effect-tada");
    let live = window.rt.state.huddle.live.as_ref().unwrap();
    assert_eq!(live.effects.len(), 1);
    assert_eq!(live.reactions.len(), 1);
    window.run(super::themes::open);
    window.until("the themes", |s| {
        s.overlay.is_some() && !s.huddle.themes.is_empty()
    });
    window.click("huddle-theme-RED_DESERT");
    window.click("huddle-theme-save");
    let channel = general(&window);
    window.until("slack tells about the theme", move |s| {
        let store = s.store();
        let huddle = store.huddle(&channel);
        huddle.is_some_and(|huddle| huddle.theme == "RED_DESERT")
    });
}

/// The mock of the workspace in which the huddle runs, while the other one is open.
fn home(s: &State) -> &ruck_mock::Mock {
    s.sides[0].mock.as_ref().unwrap()
}

#[test]
fn a_huddle_goes_on_in_a_workspace_that_is_not_open() {
    let mut window = inside_of(Window::pair());
    let channel = general(&window);
    let me = window.rt.state.store().me.clone();
    let other = window.rt.state.places()[1].id.clone();
    window.run(|s, tx| s.open_workspace(&other, tx));
    window.until("the other workspace", |s| {
        s.store().booted && s.store().me != me && !s.sides.is_empty()
    });
    assert!(window.rt.state.huddle.live.is_some());
    home(&window.rt.state).come("UADA", &channel, Voice::Tone(300.0), false);
    window.until("ada comes and speaks", |s| {
        count(s) == 2 && s.huddle.live.as_ref().unwrap().is_speaking("UADA")
    });

    // The window knows the people of its own workspace.
    turn(&mut window);
    let labels = |window: &Window| -> Vec<String> {
        let all = window.rt.elements().into_iter();
        all.filter_map(|one| one.label).collect()
    };
    let ada = labels(&window);
    assert!(ada.iter().any(|label| label.starts_with("Ada")), "{ada:?}");
    window.click("huddle-mic");
    let live = window.rt.state.huddle.live.as_ref().unwrap();
    assert!(live.muted && live.people[0].muted && live.people[0].user == me);
    window.run(super::themes::open);
    window.until("the themes", |s| !s.huddle.themes.is_empty());
    window.click("huddle-theme-RED_DESERT");
    window.click("huddle-theme-save");
    let home_store = |s: &State, look: &dyn Fn(&ruck_slack::Store) -> bool| {
        s.sides
            .first()
            .is_some_and(|side| look(&side.store.borrow()))
    };
    window.until("slack tells about the theme", |s| {
        home_store(s, &|store| {
            let huddle = store.huddle(&channel);
            huddle.is_some_and(|huddle| huddle.theme == "RED_DESERT")
        })
    });

    window.click("huddle-leave");
    assert!(window.rt.state.huddle.live.is_none());
    window.until("the user is out", |s| {
        home_store(s, &|store| {
            let huddle = store.huddle(&channel);
            huddle.is_none_or(|huddle| !huddle.people.contains(&me))
        })
    });
    assert_eq!(
        window.rt.state.link.account, other,
        "the other one is still open"
    );
}

#[test]
fn a_huddle_ends_with_its_workspace() {
    let mut window = inside_of(Window::pair());
    let places = window.rt.state.places();
    let (home, other) = (places[0].id.clone(), places[1].id.clone());
    window.run(|s, tx| s.open_workspace(&other, tx));
    window.frame();
    assert!(window.rt.state.huddle.live.is_some());
    window.run(|s, tx| s.forget_workspace(&home, tx));
    window.until("the huddle ends", |s| s.huddle.live.is_none());
}

#[test]
fn a_line_on_a_shared_screen_goes_to_everyone_and_fades() {
    let mut window = inside();
    turn(&mut window);
    come(&window, "UADA", Voice::Silence, false);
    window.until("ada is here", |s| count(s) == 2);
    film(&window, "UADA", true, true);
    let has_size = |s: &State| {
        let live = s.huddle.live.as_ref().unwrap();
        let share = stage::active(live, &live.me);
        share.is_some_and(|share| share.place.size().is_some())
    };
    window.until("a picture of the screen", has_size);
    window.until("ada lets others draw", |s| {
        let live = s.huddle.live.as_ref().unwrap();
        let stream = live.videos.shares(&live.me)[0].stream;
        super::drawing::can(live, stream)
    });
    let drawing = |s: &State| {
        let live = s.huddle.live.as_ref().unwrap();
        live.drawing.shown()
    };

    // Without the pencil, a press makes the screen large.
    window.click("huddle-draw");
    let rect = {
        let all = window.rt.elements().into_iter();
        let mut papers = all.filter(|one| one.key.as_deref() == Some("huddle-paper"));
        papers.next().expect("the paper").rect
    };
    let [left, top, width, height] = rect;
    window.rt.pointer_move(left + 1.0, top + 1.0);
    window
        .rt
        .pointer_down(left + width * 0.25, top + height * 0.5);
    for step in 1..=20 {
        let x = left + width * (0.25 + 0.025 * step as f32);
        window.rt.pointer_move(x, top + height * 0.5);
        window.frame();
        window.frame();
    }
    window
        .rt
        .pointer_up(left + width * 0.75, top + height * 0.5);
    window.frame();
    let shown = drawing(&window.rt.state);
    assert_eq!(shown.len(), 1);
    let (user, from, to) = shown[0].clone();
    assert_eq!(&*user, "U0ME");
    let near = |at: [f64; 2], x: f64| (at[0] - x).abs() < 0.01 && (at[1] - 0.5).abs() < 0.01;
    assert!(near(from, 0.25) && near(to, 0.75), "{from:?} to {to:?}");

    // Ada draws on her own screen, and then her line goes too.
    let on = {
        let live = window.rt.state.huddle.live.as_ref().unwrap();
        let ada = live.people.iter().find(|one| &*one.user == "UADA");
        ada.unwrap().attendees[0].clone()
    };
    let mock = window.rt.state.mock.as_ref().unwrap();
    for draw in [
        Draw::curve([[0.1, 0.1], [0.2, 0.1], [0.3, 0.1], [0.4, 0.1]]),
        Draw::of(DrawKind::End),
    ] {
        let draw = Draw {
            on: on.clone(),
            ..draw
        };
        mock.tell("UADA", MOMENTS, &Peer::draws("", draw).write());
    }
    window.until("ada's line", |s| {
        drawing(s).iter().any(|(user, ..)| &**user == "UADA")
    });
    window.until("nothing is left", |s| drawing(s).is_empty());
}

#[test]
fn a_huddle_can_start_in_a_thread() {
    let mut window = Window::new();
    let channel = general(&window);
    window.run(|s, tx| s.open_channel(&channel, tx));
    let root = |s: &State| {
        let store = s.store();
        let messages = &store.timeline(&channel)?.messages;
        Some(messages.iter().find(|one| one.reply_count > 0)?.ts)
    };
    window.until("a thread", |s| root(s).is_some());
    let root = root(&window.rt.state).unwrap();
    window.run(|s, tx| super::enter_from(s, &channel, Some(root), tx));
    let thread = |s: &State| s.huddle.live.as_ref().and_then(|live| live.thread);
    window.until("slack answers", |s| thread(s).is_some());
    assert_eq!(thread(&window.rt.state), Some(root));
    window.until("the channel hears of it", |s| {
        let store = s.store();
        let newest = store.timeline(&channel).unwrap().messages.last().cloned();
        newest.is_some_and(|one| one.huddle.is_some() && one.thread_ts == Some(root))
    });
    for _ in 0..10 {
        window.frame();
    }
    let mut elements = window.rt.elements().into_iter();
    assert!(elements.any(|element| element.text.as_deref() == Some("started in a thread:")));
}

#[test]
fn the_host_removes_an_outsider_and_ends_the_huddle_for_everyone() {
    let mut window = Window::new();
    let mock = window.rt.state.mock.as_ref().unwrap();
    let place = Id::new(mock.open_outside());
    let known = |s: &State| s.store().user("U0900PIPER").is_some();
    window.until("the place", |s| {
        s.store().huddle(&place).is_some() && known(s)
    });
    assert!(
        !window
            .rt
            .state
            .store()
            .channels()
            .any(|one| one.id == place)
    );
    window.run(|s, tx| super::enter(s, &place, tx));
    window.click("confirm-ok");
    window.until("three people", |s| count(s) == 3);
    let labels = |s: &State, user: &str| {
        let rows = super::window::tile_rows(s, &Id::new(user)).into_iter();
        rows.filter_map(|row| match row {
            Row::Item(item) => Some(item.label),
            _ => None,
        })
        .collect::<Vec<_>>()
    };
    let remove = "Remove from huddle".to_owned();
    assert!(!labels(&window.rt.state, "UADA").contains(&remove));
    assert!(labels(&window.rt.state, "U0900PIPER").contains(&remove));

    window.run(|s, _| super::window::ask_to_remove(s, &Id::new("U0900PIPER")));
    window.frame();
    window.click("confirm-ok");
    window.until("piper is gone", |s| count(s) == 2);
    // Without outsiders there is nothing to end for everyone.
    window.frame();
    let shown = |window: &Window| {
        let all = window.rt.elements().into_iter();
        all.filter(|one| one.key.as_deref() == Some("bar-end"))
            .count()
    };
    assert_eq!(shown(&window), 0);

    let mock = window.rt.state.mock.as_ref().unwrap();
    mock.come("U0900PIPER", &place, Voice::Silence, true);
    window.until("piper again", |s| count(s) == 3);
    window.frame();
    assert_eq!(shown(&window), 1);
    window.click("bar-end");
    window.click("menu-0-0");
    window.until("nobody is left", |s| {
        s.huddle.live.is_none() && s.store().huddle(&place).is_none()
    });
}

#[test]
fn a_huddle_sounds_until_the_user_mutes_it() {
    use crate::sounds::Cue;
    use std::mem::discriminant;
    let mut window = inside();
    // Whether somebody joined, and whether somebody left.
    let heard = |window: &Window| {
        let cues = &window.rt.state.notifier.cues;
        [Cue::Join { own: true }, Cue::Leave { own: true }]
            .map(|cue| cues.contains_key(&discriminant(&cue)))
    };
    assert_eq!(heard(&window), [true, false]);
    window.rt.state.notifier.cues.clear();
    come(&window, "UADA", Voice::Silence, true);
    window.until("ada is here", |s| count(s) == 2);
    assert_eq!(heard(&window), [true, false], "somebody else came");
    window.run(|s, _| drop(s.store_mut().set_pref("mute_huddle_sounds", true)));
    window.click("bar-leave");
    assert_eq!(heard(&window), [true, false], "all sounds are off");
}

#[test]
fn joining_a_running_huddle_asks_first() {
    let mut window = Window::new();
    let channel = general(&window);
    window.run(|s, tx| s.open_channel(&channel, tx));
    let mock = window.rt.state.mock.as_ref().unwrap();
    mock.come("UADA", &channel, Voice::Tone(300.0), false);
    window.until("a huddle to join", |s| s.store().huddle(&channel).is_some());
    window.click("huddle");
    assert!(
        window.rt.state.huddle.live.is_none(),
        "joined without asking"
    );
    assert!(matches!(
        window.rt.state.overlay,
        Some(crate::overlay::Overlay::Confirm(_))
    ));
    window.click("confirm-cancel");
    assert!(window.rt.state.huddle.live.is_none());
    window.click("huddle");
    window.click("confirm-ok");
    window.until("the user joins", |s| {
        s.huddle
            .live
            .as_ref()
            .is_some_and(|live| live.link == Link::Good)
    });
}

#[test]
fn the_user_sees_who_is_there_before_they_go_in() {
    let mut window = Window::new();
    let channel = general(&window);
    window.run(|s, tx| {
        drop(s.store_mut().set_pref("huddles_show_join_preview", true));
        s.open_channel(&channel, tx);
    });
    window.click("huddle");
    turn(&mut window);
    window.click("lobby-cancel");
    assert!(window.rt.state.huddle.lobby.is_none());
    window.rt.set_window_key(None);
    window.rt.invalidate();
    window.frame();

    window.click("huddle");
    turn(&mut window);
    window.click("lobby-speaker");
    let menu = &window.rt.state.overlay;
    assert!(matches!(menu, Some(crate::overlay::Overlay::Menu)));
    window.press(rune::Key::Escape);
    assert!(window.rt.state.overlay.is_none());
    window.click("lobby-camera");
    window.click("lobby-mic");
    assert!(window.rt.state.huddle.live.is_none(), "joined too early");
    window.click("lobby-join");
    window.until("the user is in, muted and with the camera on", |s| {
        let live = s.huddle.live.as_ref();
        live.is_some_and(|live| {
            live.link == Link::Good && live.muted && live.videos.camera.is_some()
        })
    });
}
