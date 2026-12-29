//! Ways through the app that people use all day, with the keyboard and the mouse.

use ruck_mock::{ME, Mock, Options};
use ruck_slack::Id;
use ruck_slack::model::Message;
use ruck_slack::store::Load;
use rune::{A11yAuditRule, Key, Mods};

use crate::channel_tabs::{self, Tab};
use crate::composer;
use crate::composer::Spot;
use crate::overlay::Overlay;
use crate::state::{Page, Pane, State};
use crate::testing::Window;

const CTRL: Mods = Mods {
    cmd: true,
    ctrl: true,
    ..Mods::NONE
};

fn key(letter: char) -> Key {
    Key::Command(letter)
}

/// The name of the open conversation.
fn here(s: &State) -> String {
    match &s.page {
        Page::Channel(id) => s.channel_name(id).to_string(),
        page => format!("{page:?}"),
    }
}

pub(crate) fn texts(window: &Window) -> Vec<String> {
    let elements = window.rt.elements().into_iter();
    elements.filter_map(|it| it.text).collect()
}

#[test]
fn the_switcher_jumps_and_comes_back() {
    let mut window = Window::new();
    let start = here(&window.rt.state);
    window.press_with(key('k'), CTRL);
    window.write("gamd");
    window.press(Key::Enter);
    assert_eq!(here(&window.rt.state), "gamedev");
    // An empty switcher leads to the conversation before this one.
    window.press_with(key('k'), CTRL);
    window.press(Key::Enter);
    assert_eq!(here(&window.rt.state), start);
    window.press_with(key('['), CTRL);
    assert_eq!(here(&window.rt.state), "gamedev");
    window.press_with(key(']'), CTRL);
    assert_eq!(here(&window.rt.state), start);
}

#[test]
fn the_switcher_opens_a_channel_in_home() {
    let mut window = Window::new();
    use crate::state::Tab;
    for tab in [Tab::Dms, Tab::Activity] {
        window.run(move |s, tx| s.open_tab(tab, tx));
        window.press_with(key('k'), CTRL);
        window.write("gamd");
        window.press(Key::Enter);
        assert_eq!(here(&window.rt.state), "gamedev");
        assert_eq!(window.rt.state.tab, Tab::Home, "from {tab:?}");
    }
}

#[test]
fn the_switcher_opens_a_direct_message_in_its_tab() {
    let mut window = Window::new();
    use crate::state::Tab;
    window.until("the names are here", |s| {
        s.store().users().any(|user| user.handle == "ada")
    });
    let start = window.rt.state.page.clone();
    let direct = window.rt.state.direct_with(&["UADA".into()]).unwrap();
    for tab in [Tab::Home, Tab::Dms, Tab::Activity] {
        window.run(move |s, tx| s.open_tab(tab, tx));
        window.press_with(key('k'), CTRL);
        window.write("ada");
        window.press(Key::Enter);
        assert_eq!(window.rt.state.page, Page::Channel(direct.clone()));
        assert_eq!(window.rt.state.tab, Tab::Dms, "from {tab:?}");
    }
    window.run(|s, tx| s.open_tab(Tab::Home, tx));
    assert_eq!(window.rt.state.page, start);
}

#[test]
fn the_switcher_puts_people_you_talk_to_first() {
    let mut window = Window::new();
    window.until("the names are here", |s| {
        s.store().users().any(|user| user.handle == "ada")
    });
    window.run(|s, _| {
        let at = std::time::Instant::now();
        let mut store = s.store_mut();
        let raw = |id: &str, handle: &str, name: &str| {
            serde_json::json!({
                "id": id, "name": handle, "real_name": name,
                "profile": {"real_name": name, "display_name": name},
            })
        };
        let friend =
            ruck_slack::model::User::from_json(&raw("U0FRIEND", "beaexample", "Bea Example"))
                .unwrap();
        let other = ruck_slack::model::User::from_json(&raw("U0OTHER", "bea", "Bea")).unwrap();
        store.apply(ruck_slack::engine::Event::Users(vec![friend, other]), at);
        let talk = ruck_slack::model::Channel::from_json(&serde_json::json!({
            "id": "D0FRIEND", "is_im": true, "user": "U0FRIEND", "is_member": true,
            "is_open": true, "latest": "1798399211.659479",
        }))
        .unwrap();
        store.apply(ruck_slack::engine::Event::Channel(Box::new(talk)), at);
    });
    window.press_with(key('k'), CTRL);
    window.write("bea");
    window.press(Key::Enter);
    assert_eq!(here(&window.rt.state), "Bea Example");
    // A name with a space is found as well.
    window.press_with(key('k'), CTRL);
    window.write("bea example");
    window.press(Key::Enter);
    assert_eq!(here(&window.rt.state), "Bea Example");
}

#[test]
fn the_search_takes_filters_as_the_user_types_them() {
    let mut window = Window::new();
    let place = here(&window.rt.state);
    window.until("the names are here", |s| {
        s.store().users().any(|user| user.handle == "ada")
    });
    let general = window.rt.state.page.clone();
    window.press_with(key('g'), CTRL);
    window.click("search-filters");
    // A press adds the filter, and another one takes it out.
    window.click("search-quick-0");
    window.click("search-quick-1");
    window.click("search-quick-1");
    window.write("rust from:");
    window.write("ada");
    window.press(Key::Enter);
    window.write("has:li");
    // The return key takes the value of the filter first, and then searches.
    window.press(Key::Enter);
    assert_eq!(window.rt.state.page, general);
    window.press(Key::Enter);
    assert_eq!(
        window.rt.state.search.query(),
        format!("in:#{place} rust from:@ada has:link")
    );
    // The filters come back whole, and one press of a key takes a whole one out.
    window.press_with(key('g'), CTRL);
    window.run(|s, tx| crate::switcher::open_search(s, "rust from:@ada has:link", tx));
    window.press(Key::Backspace);
    window.press(Key::Backspace);
    window.press(Key::Enter);
    assert_eq!(window.rt.state.search.query(), "rust from:@ada");
    // The menu begins a filter, and a press on a value under the field ends it.
    window.run(|s, tx| crate::switcher::open_search(s, "from:@ada ", tx));
    window.click("search-add");
    window.run(|s, tx| crate::menus::pick(s, "Message is", tx));
    window.click("switcher-1");
    window.write("pens");
    window.press(Key::Enter);
    let query = window.rt.state.search.query();
    assert_eq!(query, "from:@ada is:thread pens");
    window.press_with(key('g'), CTRL);
    window.click("search-feedback");
    assert!(crate::feedback::is_open(&window.rt.state));
}

#[test]
fn the_picker_starts_with_the_emoji_of_all_clients() {
    let mut window = Window::new();
    let first = |s: &State| crate::emoji_picker::frequent(&s.store(), 5);
    let known = ["+1", "tada", "eyes", "heart", "blob-yay"];
    window.until("Slack's counts are here", |s| first(s) == known);
}

#[test]
fn a_new_message_goes_to_the_people_in_the_line() {
    let mut window = Window::new();
    window.press_with(key('n'), CTRL);
    assert_eq!(window.rt.state.page, Page::Compose);
    for name in ["mina", "kavya"] {
        window.write(name);
        window.until("Slack finds the person", |s| {
            let store = s.store();
            store.users().any(|user| user.name() == name)
        });
        window.press(Key::Enter);
    }
    window.until("the conversation opens", |s| {
        s.store().channels().any(|channel| {
            let has = |name: &str| {
                let store = s.store();
                let mut people = channel.people.iter();
                people.any(|id| store.user(id).is_some_and(|user| user.name() == name))
            };
            channel.people.len() == 3 && has("mina") && has("kavya")
        })
    });
    // Backspace in an empty line takes the last person out.
    window.press(Key::Backspace);
    assert_eq!(window.rt.state.compose.to.people().len(), 1);
    window.until("the message box", |s| s.compose.is_ready());
    window.frame();
    let channel = window.rt.state.direct_with(&["UMINA".into()]).unwrap();
    let field = composer::key(&Spot::new(&window.rt.state, &channel, None));
    window.run(|_, tx| tx.focus(field, false));
    window.write("Is the zine ready?");
    window.press(Key::Enter);
    // The page ends where the message went.
    window.until("the conversation", |s| {
        s.page == Page::Channel(channel.clone())
    });
}

#[test]
fn a_channel_begins_and_ends() {
    let mut window = Window::new();
    window.run(crate::create::open);
    window.write("Plan B");
    window.press(Key::Enter);
    window.frame();
    window.press(Key::Enter);
    window.until("the channel", |s| here(s) == "plan-b");
    let Page::Channel(id) = window.rt.state.page.clone() else {
        unreachable!()
    };
    window.run(|s, tx| crate::details::open(s, &id, crate::details::Tab::Settings, tx));
    window.until("the settings", |s| s.admin.knows().1);
    window.frame();
    window.run(|_, tx| tx.scroll_into_view("archive"));
    // The list scrolls when it draws next.
    window.frame();
    window.click("archive");
    window.click("confirm-ok");
    window.until("the archive", |s| {
        s.store()
            .channel(&id)
            .is_some_and(|channel| channel.is_archived)
    });
    window.frame();
    assert!(!crate::sidebar::order(&window.rt.state).contains(&id));
}

#[test]
fn a_folder_keeps_links_out_of_the_tabs() {
    let mut window = Window::new();
    let Page::Channel(channel) = window.rt.state.page.clone() else {
        panic!("no channel is open");
    };
    window.click("add-tab");
    // Files, Link, Workflow, Folder.
    for _ in 0..4 {
        window.press(Key::Down);
    }
    window.press(Key::Enter);
    window.write("Papers");
    window.press(Key::Enter);
    let in_folder = |s: &State| matches!(channel_tabs::here(s, &channel), Tab::Folder(_));
    window.until("the folder", in_folder);
    window.click("folder-add");
    window.write("example.com/paper");
    window.press(Key::Enter);
    let shown = |window: &Window, text: &str| texts(window).iter().any(|it| it == text);
    for _ in 0..200 {
        window.rt.invalidate();
        window.frame();
        if shown(&window, "https://example.com/paper") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(shown(&window, "https://example.com/paper"));
    // The link has no tab of its own.
    window.click("channel-tab-messages");
    assert!(shown(&window, "Papers"));
    assert!(!shown(&window, "https://example.com/paper"));
}

#[test]
fn a_search_narrows_down_and_opens_a_message() {
    let mut window = Window::new();
    window.press_with(key('g'), CTRL);
    window.write("shader");
    window.press(Key::Enter);
    assert_eq!(window.rt.state.page, Page::Search);
    let shown = |window: &Window, text: &str| texts(window).iter().any(|it| it.contains(text));
    window.until("results", |s| s.search.found() > Some(0));
    window.click("filter-from");
    window.press(Key::Enter);
    assert_eq!(window.rt.state.search.query(), "shader from:me");
    window.until("the answer", |s| s.search.found().is_some());
    // The menu is still open on the same line.
    window.press(Key::Enter);
    assert_eq!(window.rt.state.search.query(), "shader");
    // The field finds people who wrote none of the results.
    window.write("kav");
    wait_for_text(&mut window, "kavya");
    window.press(Key::Enter);
    assert_eq!(window.rt.state.search.query(), "shader from:@kavya");
    window.press(Key::Enter);
    window.press(Key::Escape);
    window.until("results", |s| s.search.found() > Some(0));
    window.frame();
    assert!(shown(&window, "rosa"));
}

#[test]
fn a_search_result_names_a_person_by_display_name_not_username() {
    let mut window = Window::new();
    let message = serde_json::json!({"user": "UUMA", "text": "quixotic zephyr"});
    window
        .rt
        .state
        .mock
        .as_ref()
        .unwrap()
        .say("C0007DESIGN", message);
    window.press_with(key('g'), CTRL);
    window.write("quixotic");
    window.press(Key::Enter);
    window.until("results", |s| s.search.found() > Some(0));
    wait_for_text(&mut window, "Uma Joshi");
    let shown = texts(&window);
    assert!(!shown.iter().any(|it| it == "uma"), "{shown:?}");
}

/// Draws until a text shows, for names that Slack has to look up.
fn wait_for_text(window: &mut Window, text: &str) {
    for _ in 0..500 {
        window.rt.invalidate();
        window.frame();
        if texts(window).iter().any(|it| it == text) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("{text} does not show: {:?}", texts(window));
}

fn tick(window: &mut Window, label: &str) {
    wait_for_text(window, label);
    window.rt.click_by_role("menuitemcheckbox", label);
    window.frame();
}

#[test]
fn a_search_menu_stays_open_for_more_than_one_person() {
    let mut window = Window::new();
    window.press_with(key('g'), CTRL);
    window.write("the");
    window.press(Key::Enter);
    window.until("results", |s| s.search.found() > Some(0));
    let all = window.rt.state.search.found();
    window.click("filter-from");
    tick(&mut window, "ada");
    window.until("one person", |s| {
        s.search.found().is_some_and(|n| Some(n) < all)
    });
    let one = window.rt.state.search.found();
    // The menu is still there. A second person means either of them.
    tick(&mut window, "leo");
    window.until("two people", |s| s.search.found() > one);
    assert!(window.rt.state.search.found() < all);
    window.press(Key::Escape);
    window.click("filter-reset");
    window.until("everyone", |s| s.search.found() == all);
}

#[test]
fn search_results_turn_pages_by_number() {
    let mut window = Window::new();
    window.press_with(key('g'), CTRL);
    window.write("the");
    window.press(Key::Enter);
    window.until("results", |s| s.search.found() > Some(0));
    window.frame();
    let keys = |window: &Window| -> Vec<String> {
        let elements = window.rt.elements().into_iter();
        elements.filter_map(|it| it.key).collect()
    };
    let keys_now = keys(&window);
    assert!(keys_now.iter().any(|key| key == "page-2"));
    assert!(!keys_now.iter().any(|key| key == "more"));
    let first: Vec<_> = window
        .rt
        .state
        .search
        .hits
        .iter()
        .map(|hit| (hit.channel.clone(), hit.message.ts))
        .collect();
    assert_eq!(first.len(), 40);
    window.click("page-2");
    let start = first.first().cloned();
    window.until("the second page", |s| {
        s.search
            .hits
            .first()
            .map(|hit| (hit.channel.clone(), hit.message.ts))
            != start
    });
    let second: Vec<_> = window
        .rt
        .state
        .search
        .hits
        .iter()
        .map(|hit| (hit.channel.clone(), hit.message.ts))
        .collect();
    assert_eq!(second.len(), 40);
    assert!(first.iter().all(|hit| !second.contains(hit)));
    window.frame();
    let keys_now = keys(&window);
    assert!(keys_now.iter().any(|key| key == "page-prev"));
    assert!(keys_now.iter().any(|key| key == "page-next"));
}

#[test]
fn a_result_has_the_reactions_of_its_message() {
    let mut window = Window::new();
    window.press_with(key('g'), CTRL);
    window.write("sky shader is done");
    window.press(Key::Enter);
    window.until("results", |s| s.search.found() > Some(0));
    window.frame();
    let find = |window: &Window, name: &str| {
        let mut elements = window.rt.elements().into_iter();
        let end = format!("reacted with :{name}:");
        elements.find(|it| it.label.as_ref().is_some_and(|label| label.ends_with(&end)))
    };
    assert!(find(&window, "fire").is_some());
    let heart = find(&window, "heart").expect("each emoji shows");
    assert!(!heart.label.unwrap().starts_with("You"));
    window.click(&heart.key.unwrap());
    let heart = find(&window, "heart").unwrap();
    assert!(heart.label.unwrap().starts_with("You"));
    assert_eq!(window.rt.state.page, Page::Search);
}

#[test]
fn an_app_message_works_in_results_and_pins() {
    let mut window = Window::new();
    window.press_with(key('g'), CTRL);
    window.write("weekly release");
    window.press(Key::Enter);
    wait_for_text(&mut window, "Choose a place");
    let keys = |window: &Window, part: &str| -> Vec<String> {
        let elements = window.rt.elements().into_iter();
        let keys = elements.filter_map(|it| it.key);
        keys.filter(|key| key.contains(part)).collect()
    };
    let more = keys(&window, "whole-").remove(0);
    window.click(&more);
    // Its list opens here, without the conversation.
    let place = keys(&window, "app/").remove(0);
    window.click(&place);
    wait_for_text(&mut window, "Production");
    window.press(Key::Escape);
    assert_eq!(window.rt.state.page, Page::Search);

    let app = ruck_slack::Id::new("D0009DIRECT");
    window.run(|s, tx| s.open_channel(&app, tx));
    let ts = |s: &State| Some(s.store().newest(&ruck_slack::Id::new("D0009DIRECT"))?.ts);
    window.until("the message", |s| ts(s).is_some());
    window.run(|s, _| {
        let params = vec![
            ("channel", app.to_string()),
            ("timestamp", ts(s).unwrap().to_string()),
        ];
        s.ask("pins.add", params, |s, result, tx| {
            result.unwrap();
            crate::channel_tabs::show(s, crate::channel_tabs::Tab::Pins, tx);
        });
    });
    wait_for_text(&mut window, "Choose a place");
    wait_for_text(&mut window, "9:30 AM");
}

#[test]
fn a_user_signs_in_on_the_phone_and_out_here() {
    let mut window = Window::new();
    window.run(crate::mobile::open);
    window.until("the code", crate::mobile::is_ready);
    window.click("dialog-close");
    window.run(crate::chrome::open_account_menu);
    let label = "Sign out of Test Workspace";
    wait_for_text(&mut window, label);
    window.rt.click_by_role("menuitem", label);
    window.frame();
    window.click("confirm-ok");
    window.until("the workspace is gone", |s| s.workspaces.active.is_none());
}

#[test]
fn files_come_by_kind_owner_and_name() {
    let mut window = Window::new();
    window.run(|s, tx| s.open_tab(crate::state::Tab::Files, tx));
    let wait = |window: &mut Window, what: &str, holds: &dyn Fn(&[String]) -> bool| {
        for _ in 0..500 {
            window.rt.invalidate();
            window.frame();
            if holds(&texts(window)) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("waited for {what}: {:?}", texts(window));
    };
    let has = |texts: &[String], name: &str| texts.iter().any(|text| text == name);
    wait(&mut window, "files", &|texts| has(texts, "zine-layout.pdf"));
    // Pictures are not among the usual kinds.
    assert!(!has(&texts(&window), "loading.gif"));
    window.click("files-kinds");
    tick(&mut window, "Images");
    wait(&mut window, "pictures", &|texts| has(texts, "loading.gif"));
    window.press(Key::Escape);
    window.click("find-file");
    window.write("zine");
    wait(&mut window, "the name", &|texts| {
        has(texts, "zine-layout.pdf") && !has(texts, "loading.gif")
    });
    window.click("files-mine");
    wait(&mut window, "no file of the user", &|texts| {
        has(texts, "No files found")
    });
}

#[test]
fn a_channel_is_joined_and_left_from_the_directory() {
    let mut window = Window::new();
    window.press_with(
        key('l'),
        Mods {
            shift: true,
            ..CTRL
        },
    );
    assert_eq!(window.rt.state.page, Page::Browse);
    let member = |s: &State| {
        let store = s.store();
        let mut channels = store.channels();
        let books = channels.find(|channel| channel.name == "books");
        books.map(|channel| channel.is_member)
    };
    window.until("every channel", |s| member(s) == Some(false));
    window.write("books");
    window.until("one channel", |s| {
        s.channels_shown() == Some(vec!["books".into()])
    });
    window.frame();
    window.click("act");
    window.until("joined", |s| member(s) == Some(true));
    window.click("act");
    window.until("left", |s| member(s) == Some(false));
}

#[test]
fn a_narrow_window_shows_a_tabs_list_over_the_page() {
    let mut window = Window::sized(700.0, 800.0);
    assert!(!texts(&window).iter().any(|text| text == "Channels"));
    window.click("show-sidebar");
    assert!(texts(&window).iter().any(|text| text == "Channels"));
    window.press(Key::Escape);
    window.click("tab-later");
    window.until("the to-dos load", |s| !crate::later::is_loading(s));
    assert!(texts(&window).iter().any(|text| text == "In progress"));
}

#[test]
fn a_workspace_that_is_not_open_stays_connected() {
    let mut window = Window::pair();
    let marks = |s: &State, at: usize| s.places()[at].marks;
    window.until("the counts of the other one", |s| marks(s, 1).unread);
    assert_eq!(marks(&window.rt.state, 1).mentions, 2);
    window.write("half a thought");
    let start = here(&window.rt.state);
    let direct = |s: &State| s.store().channel("D0001DIRECT").unwrap().mentions;
    let waiting = direct(&window.rt.state);

    window.press_with(key('2'), CTRL);
    window.until("the other one", |s| here(s) == "garden");
    let side = |s: &State| {
        let store = s.sides[0].store.borrow();
        store.connected && store.booted
    };
    assert!(side(&window.rt.state));
    let before = marks(&window.rt.state, 0).mentions;
    let mock = window.rt.state.sides[0].mock.as_ref().unwrap();
    let message = serde_json::json!({"user": "UADA", "text": "are you there?"});
    mock.say("D0001DIRECT", message);
    window.until("the mention", |s| marks(s, 0).mentions == before + 1);

    window.press_with(key('1'), CTRL);
    assert_eq!(here(&window.rt.state), start);
    window.frame();
    assert!(texts(&window).iter().any(|text| text == "half a thought"));
    // The new message was there before the user came back.
    assert_eq!(direct(&window.rt.state), waiting + 1);
}

/// What the next start finds: the session, the settings, and the workspace before Slack answers.
#[test]
fn the_app_comes_back_as_it_was() {
    let data = std::env::temp_dir().join(format!("ruck-comes-back-{}", std::process::id()));
    std::fs::remove_dir_all(&data).ok();
    let quiet = Options {
        chatter: false,
        ..Options::default()
    };
    let mock = Mock::start(&quiet).unwrap();
    let size = (1280.0, 800.0);
    let mut window = Window::open(size, None, Some(data.clone()));
    window.frame();
    window.click("use-cookie");
    let fields = [("address", mock.url()), ("cookie", Mock::cookie(ME))];
    for (field, value) in fields {
        window.click(field);
        // A secret field takes no input method, only plain keys.
        for letter in value.chars() {
            window.press(Key::Text(letter.into()));
        }
    }
    window.press(Key::Enter);
    window.loaded();
    window.press_with(key('k'), CTRL);
    window.write("rust");
    window.press(Key::Enter);
    window.run(|s, _| s.prefs.sidebar_width = 333.0);
    window.until("the messages", |s| {
        let store = s.store();
        let Page::Channel(open) = &s.page else {
            return false;
        };
        store
            .timeline(open)
            .is_some_and(|timeline| !timeline.messages.is_empty())
    });
    window.run(|s, tx| s.open_profile(&Id::new("UADA"), tx));
    let thread = {
        let store = window.rt.state.store();
        let Page::Channel(channel) = &window.rt.state.page else {
            unreachable!()
        };
        let first = &store.timeline(channel).unwrap().messages[0];
        (channel.clone(), first.ts)
    };
    let (channel, root) = thread.clone();
    window.run(move |s, tx| s.open_thread(&channel, root, tx));
    window.run(|s, _| s.quit());
    drop(window);
    // Slack cannot be reached now.
    drop(mock);

    let mut window = Window::open(size, None, Some(data.clone()));
    window.until("the copy", |s| here(s) == "rust");
    assert!(!window.rt.state.store().booted);
    assert_eq!(window.rt.state.prefs.sidebar_width, 333.0);
    assert!(texts(&window).iter().any(|text| text == "gamedev"));
    let (channel, root) = thread;
    assert_eq!(window.rt.state.pane, Some(Pane::Thread { channel, root }));
    for pane in [Some(Pane::Profile("UADA".into())), None] {
        window.run(|s, tx| s.travel(false, tx));
        assert_eq!(
            (here(&window.rt.state), &window.rt.state.pane),
            ("rust".into(), &pane)
        );
    }
    window.run(|s, tx| s.travel(false, tx));
    assert_eq!(here(&window.rt.state), "general");
    assert!(window.rt.state.can_travel(true));
    drop(window);
    std::fs::remove_dir_all(&data).ok();
}

/// Hack Club lets people have more than one account in its workspace.
#[test]
fn two_accounts_of_one_workspace_stay_apart() {
    let data = std::env::temp_dir().join(format!("ruck-two-accounts-{}", std::process::id()));
    std::fs::remove_dir_all(&data).ok();
    std::fs::create_dir_all(&data).unwrap();
    let mock = Mock::start(&Options {
        chatter: false,
        ..Options::default()
    });
    let mock = mock.unwrap();
    let session = |user: &str| ruck_slack::client::Session {
        base_url: mock.url(),
        token: Mock::token(user),
        cookie: Mock::cookie(user),
        ..Default::default()
    };
    // Ruck did not save who the user is before it knew more than one.
    let saved = serde_json::json!({"list": [
        {"id": "T0MOCK0001", "name": "Test Workspace", "icon": null, "session": session(ME)},
    ]});
    std::fs::write(data.join("workspaces.json"), saved.to_string()).unwrap();
    let size = (1280.0, 800.0);
    let mut window = Window::open(size, None, Some(data.clone()));
    window.loaded();
    window.run(|s, tx| {
        s.set_aside(tx);
        s.connect(session("UADA"), true);
    });
    window.loaded();
    let both = |s: &State| {
        let known = s.places().into_iter().map(|place| {
            let person = place.person.unwrap_or_default();
            (place.id.to_string(), person, place.open)
        });
        known.collect::<Vec<_>>()
    };
    let place = |id: &str, person: &str, open| (id.to_owned(), person.to_owned(), open);
    let me = window.rt.state.sides[0].store.borrow().me.to_string();
    assert_eq!(me, ME);
    let expected = |second: bool| {
        [
            place("T0MOCK0001", "you", !second),
            place("T0MOCK0001-UADA", "ada", second),
        ]
    };
    assert_eq!(both(&window.rt.state), expected(true));

    window.click("me");
    let mut elements = window.rt.elements().into_iter();
    let item = elements.find(|it| it.label.as_deref() == Some("Switch to you"));
    window.click(&item.unwrap().key.unwrap());
    window.until("the first account", |s| *s.store().me == *ME);
    // The other one says something, and only this one gets a notification count.
    let message = serde_json::json!({"user": "UADA", "text": "are you there?"});
    let direct = |s: &State| s.store().channel("D0001DIRECT").unwrap().mentions;
    let before = direct(&window.rt.state);
    mock.say("D0001DIRECT", message);
    window.until("the mention", |s| direct(s) == before + 1);
    window.run(|s, _| s.quit());
    drop(window);

    let mut window = Window::open(size, None, Some(data.clone()));
    window.loaded();
    window.until("the other account", |s| {
        s.sides.len() == 1 && s.sides[0].store.borrow().booted
    });
    assert_eq!(both(&window.rt.state), expected(false));
    // Without the first one, the second one stays.
    window.run(|s, tx| s.forget_workspace(&"T0MOCK0001".into(), tx));
    window.until("the second account", |s| *s.store().me == *"UADA");
    assert_eq!(both(&window.rt.state), [place("T0MOCK0001-UADA", "", true)]);
    drop(window);
    std::fs::remove_dir_all(&data).ok();
}

/// Signing out of one account of a workspace leaves the other one signed in.
#[test]
fn signing_out_of_one_account_leaves_the_other() {
    let data = std::env::temp_dir().join(format!("ruck-sign-out-account-{}", std::process::id()));
    std::fs::remove_dir_all(&data).ok();
    std::fs::create_dir_all(&data).unwrap();
    let mock = Mock::start(&Options {
        chatter: false,
        ..Options::default()
    });
    let mock = mock.unwrap();
    let session = |user: &str| ruck_slack::client::Session {
        base_url: mock.url(),
        token: Mock::token(user),
        cookie: Mock::cookie(user),
        ..Default::default()
    };
    let saved = serde_json::json!({"list": [
        {"id": "T0MOCK0001", "name": "Test Workspace", "icon": null, "session": session(ME), "user": ME},
    ]});
    std::fs::write(data.join("workspaces.json"), saved.to_string()).unwrap();
    let size = (1280.0, 800.0);
    let mut window = Window::open(size, None, Some(data.clone()));
    window.loaded();
    window.run(|s, tx| {
        s.set_aside(tx);
        s.connect(session("UADA"), true);
    });
    window.loaded();
    window.until("both accounts", |s| {
        s.workspaces.list.len() == 2 && s.places().len() == 2
    });
    assert_eq!(*window.rt.state.store().me, *"UADA");
    window.run(crate::chrome::open_account_menu);
    window.rt.click_by_role("menuitem", "Sign out of ada");
    window.frame();
    let Overlay::Confirm(confirm) = window.rt.state.overlay.as_ref().unwrap() else {
        panic!("the window asks first");
    };
    assert_eq!(confirm.title, "Sign out of ada?");
    assert!(
        confirm
            .text
            .contains("Your other account in Test Workspace stays signed in."),
        "{}",
        confirm.text
    );
    window.click("confirm-ok");
    window.until("the first account is back", |s| {
        *s.store().me == *ME && s.store().booted
    });
    assert_eq!(window.rt.state.places().len(), 1);
    let ids: Vec<_> = window
        .rt
        .state
        .workspaces
        .list
        .iter()
        .map(|one| one.id.to_string())
        .collect();
    assert_eq!(ids, ["T0MOCK0001"]);
    drop(window);
    std::fs::remove_dir_all(&data).ok();
}

#[test]
fn a_moderator_stops_the_replies_to_a_thread() {
    let mock = Mock::start(&Options {
        chatter: false,
        ..Options::default()
    });
    let mock = mock.unwrap();
    let open = |user: &str| {
        let mut window = Window::with_session(ruck_slack::client::Session {
            base_url: mock.url(),
            token: Mock::token(user),
            cookie: Mock::cookie(user),
            ..Default::default()
        });
        window.run(|s, tx| s.open_channel(&"C0001GENERAL".into(), tx));
        window.until("the messages", |s| {
            let store = s.store();
            let known = store.timeline("C0001GENERAL");
            known.is_some_and(|known| known.messages.len() > 5)
        });
        window
    };
    let (mut admin, mut other) = (open("UESME"), open(ME));
    for window in [&mut admin, &mut other] {
        window.run(crate::messages::scenes::thread);
        window.until("the rights", |s| s.store().moderates.is_some());
    }
    admin.until("the rights of the admin", |s| {
        s.store().moderates.is_some_and(|may| may.lock && may.hide)
    });
    let has = |window: &Window, key: &str| {
        let keys = window.rt.elements().into_iter();
        keys.filter_map(|it| it.key).any(|known| known == key)
    };
    assert!(has(&admin, "thread-moderation"));
    assert!(!has(&other, "thread-moderation"));

    let locked = |s: &State| {
        let Some(crate::state::Pane::Thread { channel, root }) = &s.pane else {
            return false;
        };
        s.store()
            .message(channel, *root)
            .is_some_and(|it| it.locked)
    };
    admin.click("thread-moderation");
    admin.press(Key::Down);
    admin.press(Key::Enter);
    admin.click("confirm-ok");
    let note = "Replies and reactions have been turned off for this thread.";
    for window in [&mut admin, &mut other] {
        window.until("the lock", locked);
        assert!(texts(window).iter().any(|text| text == note));
    }
}

#[test]
fn a_message_opens_in_another_client_only_when_the_user_chose_one() {
    use crate::menus::{self, Target};
    use crate::persist::OpenIn;
    let mut window = Window::new();
    let channel = Id::new("C0001GENERAL");
    window.run(|s, tx| s.open_channel(&channel, tx));
    window.until("the messages", |s| {
        s.store()
            .timeline("C0001GENERAL")
            .is_some_and(|known| !known.messages.is_empty())
    });
    let ts = window
        .rt
        .state
        .store()
        .timeline("C0001GENERAL")
        .unwrap()
        .messages[0]
        .ts;
    let menu = |window: &mut Window| {
        let channel = channel.clone();
        window.run(move |s, tx| {
            menus::open(s, Target::Message { channel, ts }, [400.0, 300.0], tx);
        });
        window.frame();
        let shown = texts(window);
        window.press(Key::Escape);
        shown
    };
    assert!(!menu(&mut window).iter().any(|text| text == "Open in Slack"));
    for (client, label) in [
        (OpenIn::Slack, "Open in Slack"),
        (OpenIn::Taut, "Open in Taut"),
        (OpenIn::Slick, "Open in Slick"),
    ] {
        window.run(|s, _| s.prefs.open_in = client);
        let shown = menu(&mut window);
        assert!(shown.iter().any(|text| text == label), "{shown:?}");
    }
}

#[test]
fn a_workspace_admin_can_delete_another_persons_message() {
    let mock = Mock::start(&Options {
        chatter: false,
        ..Options::default()
    })
    .unwrap();
    let open = |user: &str| {
        let mut window = Window::with_session(ruck_slack::client::Session {
            base_url: mock.url(),
            token: Mock::token(user),
            cookie: Mock::cookie(user),
            ..Default::default()
        });
        window.run(|s, tx| s.open_channel(&"C0001GENERAL".into(), tx));
        window.until("the messages", |s| {
            s.store().timeline("C0001GENERAL").is_some_and(|known| {
                known
                    .messages
                    .iter()
                    .any(|message| message.user.as_ref().is_some_and(|user| **user == *"UADA"))
            })
        });
        window
    };
    let menu = |window: &mut Window| {
        let ts = {
            let store = window.rt.state.store();
            let timeline = store.timeline("C0001GENERAL").unwrap();
            let message = timeline
                .messages
                .iter()
                .find(|message| message.user.as_ref().is_some_and(|user| **user == *"UADA"))
                .unwrap();
            message.ts
        };
        let channel = Id::new("C0001GENERAL");
        window.run(|s, tx| {
            crate::menus::open(
                s,
                crate::menus::Target::Message { channel, ts },
                [400.0, 300.0],
                tx,
            );
        });
        window.frame();
        let shown = texts(window);
        window.press(Key::Escape);
        shown
    };
    let mut admin = open("UESME");
    let mut other = open(ME);
    assert!(
        menu(&mut admin)
            .iter()
            .any(|text| text == "Delete message…")
    );
    assert!(
        !menu(&mut other)
            .iter()
            .any(|text| text == "Delete message…")
    );
}

#[test]
fn a_person_can_delete_a_message_only_they_see() {
    let mut window = Window::new();
    let channel = Id::new("C0001GENERAL");
    window.run(|s, tx| s.open_channel(&channel, tx));
    window.until("the messages", |s| {
        s.store()
            .timeline(&channel)
            .is_some_and(|known| known.messages.iter().any(|message| message.ephemeral))
    });
    let ts = {
        let store = window.rt.state.store();
        let timeline = store.timeline(&channel).unwrap();
        timeline
            .messages
            .iter()
            .find(|message| message.ephemeral)
            .unwrap()
            .ts
    };
    window.run(|s, tx| {
        crate::menus::open(
            s,
            crate::menus::Target::Message {
                channel: channel.clone(),
                ts,
            },
            [400.0, 300.0],
            tx,
        );
        crate::menus::pick(s, "Delete message…", tx);
    });
    window.click("confirm-ok");
    window.until("the message is gone", |s| {
        s.store().message(&channel, ts).is_none()
    });
}

/// The newest message of a conversation.
fn newest(s: &State, channel: &str) -> String {
    let store = s.store();
    let messages = store.timeline(channel).map(|timeline| &timeline.messages);
    let last = messages.and_then(|messages| messages.last());
    last.map_or_else(String::new, |message| message.text.clone())
}

#[test]
fn a_workflow_shows_its_form_and_posts_the_answers() {
    let mut window = Window::new();
    let ship = ruck_slack::Id::new("C0003SHIP");
    window.run(|s, tx| s.open_channel(&ship, tx));
    window.until("the tab with workflows", |s| {
        s.tabs().has_shortcuts() && s.store().channel(&ship).is_some()
    });
    window.click("channel-tab-workflows");
    window.until("the names of the workflows", |s| {
        crate::workflows::menu_rows(s).len() == 4
    });
    window.frame();
    window.click("run-featured-Ft0BUGREPORT");
    window.until("the form", |s| matches!(s.overlay, Some(Overlay::App)));
    window.frame();
    window.click("app/V000001/title/value");
    window.write("The door squeaks");
    window.click("app/V000001/place/value");
    window.write("door");
    window.press(Key::Enter);
    window.click("app-submit");
    window.until("the workflow's message", |s| {
        s.overlay.is_none() && newest(s, &ship).contains("The door squeaks\nSeen in: The door")
    });
}

#[test]
fn a_workflow_that_reads_more_asks_first() {
    let mut window = Window::new();
    let link = "https://slack.com/shortcuts/Ft0SUMMARY00/0123456789abcdef";
    let help = ruck_slack::Id::new("C0017HELP");
    let on = Some((help.clone(), ruck_slack::Ts::default()));
    window.run(|s, tx| {
        s.open_channel(&help, tx);
        assert!(crate::workflows::open_link(s, link, on, tx));
    });
    window.until("the question", |s| {
        matches!(s.overlay, Some(Overlay::Confirm(_)))
    });
    window.frame();
    window.click("confirm-ok");
    window.until("the summary", |s| {
        newest(s, &help).starts_with("This week:")
    });
}

#[test]
fn an_invitation_from_another_company_opens_its_channel() {
    let mut window = Window::new();
    window.run(crate::directory::open_invitations);
    window.until("the invitations", |s| {
        s.directory.connect.waiting() == ["robot-arm", ""]
    });
    window.frame();
    // One is for a channel and one is to write to each other.
    window.click("invite-I0ROBOTARM/accept");
    window.until("the channel", |s| {
        s.directory.connect.waiting() == [""]
            && s.store()
                .channel("C9ROBOTARM")
                .is_some_and(|it| it.is_member)
    });
    window.frame();
    window.click("invite-I0ROBOTARM/go");
    assert_eq!(here(&window.rt.state), "robot-arm");
    window.run(crate::directory::open_invitations);
    window.rt.wheel(800.0, 500.0, -2000.0);
    for _ in 0..60 {
        window.frame();
    }
    window.click("invite-I0IRIS/ignore");
    window.click("confirm-ok");
    window.until("no invitation", |s| {
        s.directory.connect.waiting().is_empty()
    });
}

#[test]
fn the_activity_tab_asks_about_invitations_and_names_the_people_of_threads() {
    let mut window = Window::new();
    window.run(|s, tx| s.open_tab(crate::state::Tab::Activity, tx));
    window.until("the invitations", |s| {
        s.directory.connect.waiting() == ["robot-arm", ""]
    });
    let shown = |window: &Window, part: &str| texts(window).iter().any(|it| it.contains(part));
    for _ in 0..200 {
        window.rt.invalidate();
        window.frame();
        if shown(&window, "+") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(shown(&window, "Invitations to review"));
    // A thread names one of its people and counts the others.
    assert!(shown(&window, "+"));
    window.click("review-I0ROBOTARM/accept");
    window.until("the channel", |s| s.directory.connect.waiting() == [""]);
}

#[test]
fn the_directory_narrows_down_people_and_channels() {
    let mut window = Window::new();
    window.run(crate::directory::open_people);
    window.until("the people", |s| s.people_shown().0 == 12);
    window.frame();
    // Slack closes the advice once, for good.
    window.click("directory-advice-close");
    // It fades.
    for _ in 0..60 {
        window.frame();
    }
    assert!(
        !texts(&window)
            .iter()
            .any(|it| it == "Invite your team to Slack")
    );
    window.click("directory-title");
    window.write("emb");
    tick(&mut window, "Embedded");
    window.press(Key::Escape);
    window.until("the people of one title", |s| s.people_shown() == (1, true));
    assert!(texts(&window).iter().any(|it| it == "dmitri"));

    window.run(crate::directory::open);
    let shows = |s: &State, name: &str| {
        let shown = s.channels_shown();
        shown.is_some_and(|names| names.iter().any(|it| it == name))
    };
    window.until("the channels", |s| shows(s, "books") && shows(s, "design"));
    window.click("directory-show");
    window.press(Key::Down);
    window.press(Key::Down);
    window.press(Key::Down);
    window.press(Key::Enter);
    window.until("the other channels", |s| {
        shows(s, "books") && !shows(s, "design")
    });
    window.run(|_, tx| tx.focus("directory-field", false));
    window.write("a11");
    window.until("one channel", |s| {
        s.channels_shown() == Some(vec!["a11y".into()])
    });
}

#[test]
fn the_end_of_the_people_loads_more_of_them() {
    let mut window = Window::new();
    window.run(crate::directory::open_people);
    window.until("the first page", |s| s.people_shown().0 == 12);
    assert!(!window.rt.state.people_shown().1);
    for _ in 0..200 {
        window.rt.wheel(800.0, 500.0, -2000.0);
        window.rt.invalidate();
        window.frame();
        if window.rt.state.people_shown().1 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let (count, done) = window.rt.state.people_shown();
    assert!(done);
    let store = window.rt.state.store();
    let all = store.users().filter(|user| !user.deleted).count();
    assert!(count > 12 && count == all, "{count} of {all}");
}

#[test]
fn a_search_finds_the_people_of_another_company() {
    let mut window = Window::new();
    window.run(crate::directory::open_external);
    window.until("the companies", |s| s.directory.connect.companies() == 2);
    window.frame();
    let outside = |window: &Window| {
        let elements = window.rt.elements().into_iter();
        let keys = elements.filter_map(|it| it.key);
        keys.filter(|key| key.starts_with("outside-")).count()
    };
    assert_eq!(outside(&window), 0);
    window.write("robin");
    for _ in 0..200 {
        window.rt.invalidate();
        window.frame();
        if outside(&window) == 1 {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("Robin is not found");
}

#[test]
fn a_channel_can_keep_broadcasts_quiet() {
    let mut window = Window::new();
    let code = "C0004CODE";
    let mentions = |s: &State| s.store().channel(code).unwrap().mentions;
    let say = |window: &Window, text: &str| {
        let message = serde_json::json!({"user": "UADA", "text": text});
        window.rt.state.mock.as_ref().unwrap().say(code, message);
    };
    let before = mentions(&window.rt.state);
    say(&window, "<!here> lunch");
    window.until("the first call", |s| mentions(s) == before + 1);

    window.run(|s, _| s.overlay = Some(Overlay::Notifications(code.into(), false)));
    window.click("notify-broadcast");
    window.click("notify-mobile");
    window.until("the changes", |s| {
        let store = s.store();
        *store.channel_pref(code, "suppress_at_channel") == true
            && store.push_level(code, "mobile") == "nothing"
            && store.push_level(code, "desktop") == "mentions_dms"
    });
    say(&window, "<!channel> dessert");
    say(&window, &format!("<@{ME}> yours is here"));
    window.until("the mention", |s| mentions(s) > before + 1);
    assert_eq!(mentions(&window.rt.state), before + 2);
}

#[test]
fn member_actions_confirm_before_changing_roles_or_membership() {
    use crate::details;
    let mut window = Window::new();
    let code = Id::new("C0004CODE");
    window.run(|s, tx| details::open(s, &code, details::Tab::Members, tx));
    window.until("members and managers", |s| {
        s.admin.knows().0 == 1 && s.store().members(&code).is_some()
    });
    assert!(window.rt.find("member-menu-U0ME").is_none());
    let key = window
        .rt
        .elements()
        .into_iter()
        .find_map(|e| {
            let key = e.key?;
            key.starts_with("member-menu-").then_some(key)
        })
        .unwrap();
    let id = Id::new(key.trim_start_matches("member-menu-"));
    for count in [2, 1] {
        window.click(&key);
        window.click("menu-0-0");
        assert!(matches!(window.rt.state.overlay, Some(Overlay::Confirm(_))));
        window.click("confirm-ok");
        window.until("manager change", |s| s.admin.knows().0 == count);
    }
    window.click(&key);
    window.click("menu-0-1");
    window.click("confirm-cancel");
    assert!(
        window
            .rt
            .state
            .mock
            .as_ref()
            .unwrap()
            .members(&code)
            .contains(&id.to_string())
    );
    window.click(&key);
    window.click("menu-0-1");
    window.click("confirm-ok");
    window.until("member removed", |s| {
        s.store()
            .members(&code)
            .is_some_and(|ids| !ids.contains(&id))
    });
    window.click(ME);
    assert!(matches!(window.rt.state.pane, Some(Pane::Profile(..))));
}

#[test]
fn a_channels_rules_change_from_its_details() {
    use crate::channel_admin::{self, Window as Rules};
    use crate::details;
    let mut window = Window::new();
    let ship = ruck_slack::Id::new("C0003SHIP");
    window.run(|s, tx| {
        s.open_channel(&ship, tx);
        details::open(s, &ship, details::Tab::About, tx);
    });
    window.until("the managers", |s| s.admin.knows() == (2, true));

    let mock = window.rt.state.mock.as_ref().unwrap();
    let mut members = mock.members(&ship).into_iter();
    let new = |id: &String| !["UADA", "UESME", ME].contains(&id.as_str());
    let new = ruck_slack::Id::new(&members.find(new).unwrap());
    window.run(|s, _| drop(s.user_name(&new)));
    window.until("the person", |s| s.store().user(&new).is_some());
    let name = window.rt.state.user_name(&new).to_string();
    // One of the managers goes, and another one comes.
    window.run(|s, tx| channel_admin::open(s, Rules::Managers, tx));
    window.click("channel-managers-drop-0");
    window.write(&name);
    window.press(Key::Enter);
    window.click("managers-save");
    window.until("Slack's answer", |s| {
        matches!(s.overlay, Some(Overlay::Details))
    });
    assert_eq!(window.rt.state.admin.knows().0, 2);

    window.run(|s, tx| channel_admin::open(s, Rules::Posting, tx));
    window.click("post-Some");
    window.write(&name);
    window.press(Key::Enter);
    window.click("allow-broadcasts");
    window.click("posting-save");
    window.until("the new rule", |s| {
        let store = s.store();
        let limit = store.channel(&ship).and_then(|one| one.posting.clone());
        limit.is_some_and(|limit| {
            // The user can still write.
            limit.roles == ["admin"] && limit.users == [new.clone(), ME.into()]
        })
    });

    window.run(|s, tx| channel_admin::open(s, Rules::Email, tx));
    window.click("get-email");
    let shown = |window: &Window, text: &str| texts(window).iter().any(|it| it.contains(text));
    window.until("the address", |s| s.admin.has_email());
    window.frame();
    assert!(shown(&window, "@ruck-mock.slack"));
}

/// The conversations of the section with this name.
fn section(s: &State, name: &str) -> Vec<String> {
    let sections = s.store().sidebar();
    let section = sections.into_iter().find(|section| section.name == name);
    let ids = section.into_iter().flat_map(|section| section.channels);
    ids.map(|id| s.channel_name(&id).to_string()).collect()
}

#[test]
fn the_sidebar_moves_what_the_user_picked() {
    let mut window = Window::new();
    let names = |all: &[&str]| all.iter().map(ToString::to_string).collect::<Vec<_>>();
    window.until("the apps", |s| {
        section(s, "Apps") == names(&["Slackbot", "deploy_bot"])
    });
    let page = window.rt.state.page.clone();
    // The keys pass "Leave inactive channels" by until it has something to offer.
    window.run(|s, _| crate::sweep::load(s));
    window.until("there are inactive channels", |s| {
        !crate::sweep::is_empty(s)
    });
    window.run(crate::sections::open_settings);
    // Filter, Leave, Edit.
    for _ in 0..3 {
        window.press(Key::Down);
    }
    window.press(Key::Enter);
    window.frame();
    for name in ["cats", "design"] {
        let id = {
            let store = window.rt.state.store();
            store
                .channels()
                .find(|one| one.name == name)
                .unwrap()
                .id
                .clone()
        };
        window.click(&format!("channel-{id}"));
    }
    window.click("sidebar-move");
    // Starred, Making.
    window.press(Key::Down);
    window.press(Key::Down);
    window.press(Key::Enter);
    window.click("sidebar-done");
    assert_eq!(window.rt.state.page, page, "a pick opened a channel");
    let made = section(&window.rt.state, "Making");
    assert!(made.contains(&"cats".into()) && made.contains(&"design".into()));

    // The window of the section takes one out again.
    let id = {
        let sections = window.rt.state.store().sidebar();
        let own = sections.into_iter().find(|one| one.name == "Making");
        own.unwrap().id
    };
    window.run(|s, tx| crate::sections::manage(s, &id, tx));
    window.write("cats");
    window.click("section-list-all");
    window.click("section-save");
    let made = section(&window.rt.state, "Making");
    assert!(!made.contains(&"cats".into()) && made.contains(&"design".into()));
    assert!(section(&window.rt.state, "Channels").contains(&"cats".into()));
}

#[test]
fn quiet_channels_go_and_come_back() {
    let mut window = Window::new();
    window.run(crate::sweep::scene);
    window.until("the quiet channels", |s| !crate::sweep::is_empty(s));
    // It starts with the time that has something to leave.
    window.run(|s, tx| {
        crate::overlay::close(s, tx);
        crate::sweep::open(s, tx);
    });
    window.click("sweep-all");
    window.click("sweep-ok");
    let has = |s: &State| section(s, "Channels").contains(&"team-2".into());
    window.until("the channels are gone", |s| !has(s));
    window.until("the toast", |s| !crate::overlay::news(s).is_empty());
    window.frame();
    window.click("toast-button");
    window.until("the channels are back", |s| has(s));
}

#[test]
fn a_shared_section_shows_its_channels() {
    let mut window = Window::new();
    let own = {
        let sections = window.rt.state.store().sidebar();
        sections
            .into_iter()
            .find(|one| one.name == "Making")
            .unwrap()
    };
    window.run(|s, tx| crate::section_share::open(s, &own, tx));
    window.write("random");
    window.press(Key::Enter);
    window.write("For you");
    window.click(&format!("share-list-{}", own.channels[0]));
    window.click("share-section-ok");
    let random = ruck_slack::Id::new("C0002RANDOM");
    window.run(|s, tx| s.open_channel(&random, tx));
    let shared = |s: &State| {
        let store = s.store();
        let messages = store.timeline(&random).map(|timeline| &timeline.messages);
        messages.into_iter().flatten().any(|message| {
            message.body.iter().any(|block| {
                // One channel is cleared, and another one belongs to two companies.
                matches!(block, ruck_slack::body::Block::Section { name, channels, .. }
                    if name == "Making" && channels.len() == own.channels.len() - 2)
            })
        })
    };
    window.until("the section", shared);
}

#[test]
fn an_invitation_names_channels_and_the_kind_of_guest() {
    let mut window = Window::new();
    window.run(crate::invite::open);
    window.write("ellis@example.com");
    window.click("invite-guests");
    window.click("invite-as");
    window.press(Key::Down);
    window.press(Key::Down);
    window.press(Key::Enter);
    window.run(|_, tx| tx.focus("invite-channels", false));
    window.write("random");
    window.press(Key::Enter);
    window.click("invite-send");
    window.until("the answer", |s| s.overlay.is_none());
    let mock = window.rt.state.mock.as_ref().unwrap();
    let sent = mock.invited();
    assert!(sent["invites"].contains("ultra_restricted"));
    assert_eq!(sent["channels"], "C0002RANDOM");

    window.run(|s, tx| crate::invite::scene(s, true, tx));
    window.until("the link", crate::invite::has_link);
}

#[test]
fn each_tab_comes_back_to_its_own_page() {
    let mut window = Window::new();
    let shift = Mods {
        shift: true,
        ..CTRL
    };
    let home = window.rt.state.page.clone();
    window.press_with(key('2'), shift);
    assert_eq!(window.rt.state.tab, crate::state::Tab::Dms);
    // Nobody picked a conversation yet.
    assert_eq!(window.rt.state.page, Page::Blank);
    let direct = window.rt.state.direct_with(&["UCHIYO".into()]).unwrap();
    window.run(|s, tx| s.open_channel(&direct, tx));
    window.press_with(key('1'), shift);
    assert_eq!(window.rt.state.page, home);
    window.press_with(key('2'), shift);
    assert_eq!(window.rt.state.page, Page::Channel(direct.clone()));
    // The threads are in the list of the first tab.
    window.press_with(key('t'), shift);
    assert_eq!(window.rt.state.page, Page::Threads);
    assert_eq!(window.rt.state.tab, crate::state::Tab::Home);
    window.press_with(key('2'), shift);
    assert_eq!(window.rt.state.page, Page::Channel(direct));
}

#[test]
fn an_app_is_no_person_to_talk_with() {
    let mut window = Window::new();
    let shows = |window: &Window, key: &str| {
        let mut elements = window.rt.elements().into_iter();
        elements.any(|it| it.key.is_some_and(|it| it == key))
    };
    let direct = |window: &Window, user: &str| {
        let state = &window.rt.state;
        state.direct_with(&[user.into()]).unwrap()
    };
    let (person, app) = (direct(&window, "UADA"), direct(&window, "UDEPLOY"));
    window.run(|s, tx| s.open_channel(&person, tx));
    window.frame();
    assert!(shows(&window, "huddle"));
    window.run(|s, tx| s.open_channel(&app, tx));
    window.until("the names", |s| {
        let store = s.store();
        store.user("UDEPLOY").is_some() && store.user("UADA").is_some()
    });
    window.frame();
    assert!(!shows(&window, "huddle"));
    window.run(|s, tx| s.open_channel(&person, tx));
    window.run(|s, tx| s.open_tab(crate::state::Tab::Dms, tx));
    window.frame();
    // The sidebar with the apps is not beside this list.
    let says = |text: &str| {
        let mut elements = window.rt.elements().into_iter();
        elements.any(|it| it.text.as_deref() == Some(text))
    };
    assert!(says("ada") && !says("deploy_bot"));
}

#[test]
fn a_thread_stays_in_the_tab_where_it_was_opened() {
    use crate::state::Tab;
    let mut window = Window::new();
    window.loaded();
    window.run(|s, tx| s.open_thread(&"C0001GENERAL".into(), ruck_slack::Ts(1), tx));
    assert!(window.rt.state.side_pane().is_some());
    window.run(|s, tx| s.open_tab(Tab::Dms, tx));
    assert!(window.rt.state.side_pane().is_none());
    // Each row says what the last message was, also in conversations that nobody opened.
    window.until("the last messages", |s| {
        let store = s.store();
        let direct: Vec<_> = store.channels().filter(|channel| channel.is_dm()).collect();
        direct.len() > 1 && direct.iter().all(|it| store.newest(&it.id).is_some())
    });
    window.run(|s, tx| s.open_tab(Tab::Home, tx));
    assert!(window.rt.state.side_pane().is_some());
}

#[test]
fn an_app_profile_shows_what_the_app_can_do() {
    let mut window = Window::new();
    window.run(|s, tx| s.open_profile(&"UDEPLOY".into(), tx));
    wait_for_text(&mut window, "Permissions");
    let shown = texts(&window);
    for want in [
        "App",
        "Add to Channel",
        "Actions Deploy Bot can take",
        "Information Deploy Bot can view",
        "Full permissions, security and compliance",
    ] {
        assert!(shown.iter().any(|it| it == want), "no {want}: {shown:?}");
    }
    assert!(!shown.iter().any(|it| it == "Message"));
}

#[test]
fn the_org_chart_moves_to_another_person() {
    let mut window = Window::new();
    let has = |window: &Window, key: &str| {
        let mut elements = window.rt.elements().into_iter();
        elements.any(|it| !it.exiting && it.key.as_deref() == Some(key))
    };
    window.run(|s, tx| s.open_profile(&"ULEO".into(), tx));
    wait_for_text(&mut window, "See 2 more direct reports");
    window.run(|_, tx| tx.scroll_into_view("profile-org-chart"));
    window.frame();
    window.click("profile-org-chart");
    // Ada is above Leo, Esmé is beside him, and Dmitri works for him.
    let wait = |window: &mut Window, key: &str| {
        let start = std::time::Instant::now();
        while !has(window, key) {
            assert!(start.elapsed().as_secs() < 20, "no {key}");
            window.rt.invalidate();
            window.frame();
        }
    };
    for person in ["org-UADA", "org-UESME", "org-UDMITRI"] {
        wait(&mut window, person);
    }
    // He is in no channel that this window has open.
    wait_for_text(&mut window, "Jonas Berg");
    assert!(!has(&window, "org-UQUINN"));
    window.click("org-UESME");
    wait(&mut window, "org-UQUINN");
    assert_eq!(
        window.rt.state.pane,
        Some(crate::state::Pane::Profile("UESME".into()))
    );
}

#[test]
fn the_profile_about_me_shows_only_the_fields_of_its_section() {
    let mut window = Window::new();
    window.run(|s, tx| s.open_profile(&"UROSA".into(), tx));
    // The sections come with the people around the person.
    wait_for_text(&mut window, "Organization");
    wait_for_text(&mut window, "Shaders, water and skies");
    let texts = texts(&window);
    // The workspace keeps this field in another section of the profile.
    assert!(!texts.iter().any(|text| text == "Office"), "{texts:?}");
}

#[test]
fn the_profile_people_section_shows_the_manager() {
    let mut window = Window::new();
    let has = |window: &Window, key: &str| {
        let mut elements = window.rt.elements().into_iter();
        elements.any(|it| !it.exiting && it.key.as_deref() == Some(key))
    };
    window.run(|s, tx| s.open_profile(&"UROSA".into(), tx));
    wait_for_text(&mut window, "Manager");
    assert!(has(&window, "profile-person-UCHIYO"));
}

/// Links that the browser or a second start of Ruck hands over.
#[test]
fn a_link_from_outside_opens_its_place() {
    let mut window = Window::pair();
    let arrive = |window: &mut Window, url: &str| {
        let url = url.to_owned();
        window.run(move |s, tx| crate::desktop::on_link(s, &url, tx));
    };
    window.until("both workspaces", |s| {
        let store = s.store();
        let general = store.timeline("C0001GENERAL");
        s.side_marks().unread && general.is_some_and(|t| !t.messages.is_empty())
    });
    let (newest, garden) = {
        let s = &window.rt.state;
        let store = s.store();
        let newest = store.timeline("C0001GENERAL").unwrap().messages.last();
        let there = s.sides[0].store.borrow();
        let garden = there.channels().find(|channel| channel.name == "garden");
        (newest.unwrap().ts, garden.unwrap().id.clone())
    };
    arrive(
        &mut window,
        "https://test-workspace.slack.com/archives/C0003SHIP",
    );
    window.until("the channel", |s| here(s) == "ship");
    let message = format!("slack://channel?team=T0MOCK0001&id=C0001GENERAL&message={newest}");
    arrive(&mut window, &message);
    window.until("the message", |s| here(s) == "general");

    arrive(
        &mut window,
        &format!("slack://channel?team=T0MOCK0002&id={garden}"),
    );
    window.until("the other workspace", |s| here(s) == "garden");
    arrive(&mut window, "slack://user?team=T0MOCK0001&id=UADA");
    window.until("the direct message", |s| {
        s.store().channel(&s.last_channel().unwrap()).unwrap().user == Some("UADA".into())
    });

    // Nothing changes where the user cannot go.
    arrive(&mut window, "slack://channel?team=T0NOBODY&id=C0003SHIP");
    let news = crate::overlay::news(&window.rt.state);
    assert!(news.contains("not signed in"), "{news}");
}

/// The edge moves with the pane, so its own place says nothing about how far the pointer went.
#[test]
fn a_pane_edge_stays_under_the_pointer() {
    let mut window = Window::new();
    window.loaded();
    window.run(|s, tx| s.open_pane(Some(crate::state::Pane::Shortcuts), tx));
    window.rt.frame(1.0);
    let edge = |window: &Window| window.rt.presented("pane-edge").unwrap().0;
    let [x, y, w, h] = edge(&window);
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    window.rt.pointer_down(x, y);
    for step in 1..=10 {
        window.rt.pointer_move(x - 12.0 * step as f32, y);
        window.frame();
    }
    window.rt.pointer_up(x - 120.0, y);
    window.frame();
    let [now, _, w, _] = edge(&window);
    assert!((now + w / 2.0 - (x - 120.0)).abs() <= 1.0);
}

#[test]
fn focus_mode_is_quiet_until_it_ends() {
    let mut window = Window::new();
    let json = serde_json::json!({
        "user": "UADA", "text": format!("<@{ME}> look"), "ts": "1999999999.000100",
    });
    let mention = Message::from_json(&json).unwrap();
    let wanted = |s: &State| crate::notify::refused(s, &"C0004CODE".into(), &mention).is_none();
    let ends = crate::focus::ends;
    assert!(wanted(&window.rt.state));
    let numbers = |window: &Window| texts(window).iter().filter(|it| *it == "2").count();
    window.until("the counts", |s| {
        s.store().channels().any(|channel| channel.mentions == 2)
    });
    let before = numbers(&window);

    window.click("focus-mode");
    window.until("no end", |s| ends(s) == 9_999_999_999);
    assert!(!wanted(&window.rt.state));
    // The numbers are dots now.
    window.frame();
    let quiet = numbers(&window);
    assert!(quiet < before);
    // Only the people that the user picked get through.
    window.run(|s, _| drop(s.store_mut().set_pref("vip_users", "UADA")));
    assert!(!wanted(&window.rt.state));
    window.click("focus-vips");
    assert!(wanted(&window.rt.state));

    window.click("focus-length");
    wait_for_text(&mut window, "1 hour");
    window.rt.click_by_role("menuitem", "1 hour");
    window.until("an end", |s| {
        let left = ends(s) - crate::times::now();
        (3590..=3600).contains(&left)
    });
    window.click("focus-mode");
    window.until("the end", |s| ends(s) == 0);
    window.frame();
    assert!(numbers(&window) > quiet);
}

#[test]
fn the_field_over_the_sidebar_finds_a_conversation() {
    let mut window = Window::new();
    let shown = |window: &Window, id: &str| {
        let key = format!("channel-{id}");
        let elements = window.rt.elements();
        elements.iter().any(|it| it.key.as_deref() == Some(&key))
    };
    window.click("find-conversation");
    window.write("GAME");
    window.frame();
    assert!(!shown(&window, "C0004CODE"));
    window.press(Key::Enter);
    assert_eq!(here(&window.rt.state), "gamedev");
    window.frame();
    assert!(shown(&window, "C0004CODE"));
    window.click("find-conversation");
    window.write("no such name");
    wait_for_text(&mut window, "No conversations to show…");
    window.press(Key::Escape);
    window.frame();
    assert!(shown(&window, "C0004CODE"));
}

#[test]
fn unread_threads_show_under_their_channel() {
    let mut window = Window::new();
    let code = "C0004CODE";
    let rows = |window: &Window, prefix: &str| {
        let elements = window.rt.elements().into_iter();
        let keys = elements.filter_map(|it| it.key);
        let mut keys: Vec<String> = keys.filter(|key| key.starts_with(prefix)).collect();
        keys.retain(|key| !key.ends_with("-read"));
        keys.sort();
        keys.dedup();
        keys
    };
    let wait = |window: &mut Window, prefix: &str, count: usize| {
        for _ in 0..500 {
            window.rt.invalidate();
            window.frame();
            if rows(window, prefix).len() == count {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("not {count} of {prefix}: {:?}", rows(window, prefix));
    };
    // What waited before the start.
    wait(&mut window, "thread-C0001GENERAL-", 1);
    let waited = rows(&window, "thread-C0001GENERAL-").remove(0);
    window.click(&waited);
    let page = window.rt.state.page.clone();
    assert!(matches!(page, Page::Thread { .. }), "{page:?}");
    // It stays while it is open, also after it is read.
    window.until("it is read", |s| {
        s.store().unread_threads.of("C0001GENERAL").is_empty()
    });
    wait(&mut window, "thread-C0001GENERAL-", 1);
    window.run(|s, tx| s.open_channel(&code.into(), tx));
    wait(&mut window, "thread-C0001GENERAL-", 0);

    // Replies that name the user, in 4 threads.
    let mentions = |s: &State| s.store().channel("C0007DESIGN").unwrap().mentions;
    let before = mentions(&window.rt.state);
    let mock = window.rt.state.mock.as_ref().unwrap();
    for text in ["one", "two", "three", "four"] {
        let root = serde_json::json!({"user": "UADA", "text": text});
        let root = mock.say("C0007DESIGN", root);
        let text = format!("<@{ME}> see this");
        let reply = serde_json::json!({"user": "UADA", "text": text, "thread_ts": root});
        mock.say("C0007DESIGN", reply);
    }
    wait(&mut window, "threads-C0007DESIGN", 1);
    wait(&mut window, "thread-C0007DESIGN-", 2);
    // The thread has the badge, not the channel.
    assert_eq!(mentions(&window.rt.state), before);
    window.click("threads-C0007DESIGN");
    wait(&mut window, "thread-C0007DESIGN-", 4);
    let first = rows(&window, "thread-C0007DESIGN-").remove(0);
    window.click(&format!("{first}-read"));
    // The others fit without the last line.
    wait(&mut window, "thread-C0007DESIGN-", 3);
    assert!(rows(&window, "threads-C0007DESIGN").is_empty());
}

/// Every view that a scene shows, for a screen reader. It takes minutes, so run it by name.
#[test]
#[ignore = "takes minutes"]
fn every_control_and_picture_has_a_name() {
    let mut nameless = Vec::new();
    for (name, set) in crate::view::SCENES {
        // It listens to a microphone until the user stops it.
        if *name == "huddle-health-devices" {
            continue;
        }
        let mut window = Window::new();
        window.run(|s, tx| {
            set(s);
            if let Some(scene) = s.scene.take() {
                scene(s, tx);
            }
        });
        for _ in 0..8 {
            window.rt.invalidate();
            window.frame();
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
        let rules = [A11yAuditRule::UnnamedControl, A11yAuditRule::UnnamedImage];
        let found = window.rt.a11y_audit().into_iter();
        let found = found.filter(|issue| rules.contains(&issue.rule));
        nameless.extend(found.map(|issue| format!("{name}: {} {:?}", issue.role, issue.key)));
    }
    assert!(nameless.is_empty(), "{}", nameless.join("\n"));
}

/// Slack fades nothing where Rune fades everything, so the first frame shows all of a change.
#[test]
fn what_changes_shows_at_once() {
    let mut window = Window::new();
    window.loaded();
    window.until("the messages", |s| {
        let Page::Channel(open) = &s.page else {
            return false;
        };
        let store = s.store();
        store.timeline(open).is_some_and(|t| !t.messages.is_empty())
    });
    window.rt.frame(1.0);
    let toolbar = |window: &Window| {
        let elements = window.rt.elements().into_iter();
        let mut keys = elements.filter_map(|element| element.key);
        keys.find(|key| key.ends_with("tools"))
    };
    for y in [400.0, 500.0] {
        window.rt.pointer_move(700.0, y);
        window.frame();
        window.frame();
        let key = toolbar(&window).expect("a message under the pointer has its buttons");
        let (_, opacity) = window.rt.presented(&key).unwrap();
        assert_eq!(opacity, 1.0);
    }
}

#[test]
fn a_click_on_more_unreads_acknowledges_them() {
    let mut window = Window::sized(1280.0, 420.0);
    let settle = |window: &mut Window| {
        for _ in 0..120 {
            window.rt.invalidate();
            window.frame();
        }
    };
    let say = |window: &mut Window, id: &Id, text: &str| {
        let before = window.rt.state.store().channel(id).unwrap().latest;
        let mock = window.rt.state.mock.as_ref().unwrap();
        mock.say(id, serde_json::json!({ "user": "UADA", "text": text }));
        window.until("the message", |s| {
            s.store().channel(id).unwrap().latest > before
        });
        settle(window);
    };
    let scroll_to = |window: &mut Window, id: &Id| {
        let row = format!("channel-{id}");
        window.run(|_, tx| tx.scroll_center_in("sidebar", row));
        settle(window);
    };
    let pills =
        |window: &Window| ["unread-above", "unread-below"].map(|key| window.rt.find(key).is_some());
    let state = &window.rt.state;
    let mut public = crate::sidebar::order(state);
    public.retain(|id| {
        // An open conversation is never unread.
        state.page != Page::Channel(id.clone()) && !state.store().channel(id).unwrap().is_dm()
    });
    let [first, second, .., last] = public.as_slice() else {
        panic!("too few channels");
    };
    let middle = &public[public.len() / 2];
    for id in [first, second, last] {
        say(&mut window, id, "news");
    }
    scroll_to(&mut window, middle);
    assert_eq!(pills(&window), [true, true]);

    // One click goes past all that is above, and it stays away there and back in the middle.
    window.click("unread-above");
    settle(&mut window);
    assert!(!pills(&window)[0]);
    assert!(window.rt.find(&format!("channel-{first}")).is_some());
    scroll_to(&mut window, middle);
    assert_eq!(pills(&window), [false, true]);
    window.click("unread-below");
    settle(&mut window);
    scroll_to(&mut window, middle);
    assert_eq!(pills(&window), [false, false]);

    // More of the same is not new, but a mention is.
    say(&mut window, first, "more news");
    assert_eq!(pills(&window), [false, false]);
    say(&mut window, first, "<@U0ME> look");
    assert_eq!(pills(&window), [true, false]);
    window.click("unread-above");
    settle(&mut window);
    scroll_to(&mut window, middle);
    assert_eq!(pills(&window), [false, false]);

    // What was read since then can be unread again.
    let read = window
        .rt
        .state
        .store_mut()
        .mark_channel_read(first)
        .is_some();
    assert!(read);
    settle(&mut window);
    say(&mut window, first, "news again");
    assert_eq!(pills(&window), [true, false]);
    window.click("unread-above");
    settle(&mut window);

    // The line of a thread goes away with a click too.
    scroll_to(&mut window, middle);
    let mock = window.rt.state.mock.as_ref().unwrap();
    let root = mock.say(
        last,
        serde_json::json!({ "user": "UADA", "text": "a thread" }),
    );
    let text = format!("<@{ME}> see this");
    mock.say(
        last,
        serde_json::json!({ "user": "UADA", "text": text, "thread_ts": root }),
    );
    window.until("the thread", |s| {
        !s.store().unread_threads.of(last).is_empty()
    });
    settle(&mut window);
    assert_eq!(pills(&window), [false, true]);
    window.click("unread-below");
    settle(&mut window);
    scroll_to(&mut window, middle);
    assert_eq!(pills(&window), [false, false]);
}

#[test]
fn a_dragged_channel_goes_to_the_section_under_it() {
    let mut window = Window::new();
    let center = |window: &Window, key: &str| {
        let all = window.rt.elements();
        let found = all.iter().find(|it| it.key.as_deref() == Some(key));
        let [x, y, w, h] = found.unwrap_or_else(|| panic!("no {key}")).rect;
        [x + w / 2.0, y + h / 2.0]
    };
    let section = |window: &Window, channel: &str| {
        let all = window.rt.state.store().sidebar();
        let holds = |id: &Id| **id == *channel;
        let at = all.iter().find(|one| one.channels.iter().any(holds));
        at.expect("the channel is in the sidebar").name.clone()
    };
    let page = window.rt.state.page.clone();
    assert_ne!(section(&window, "C0003SHIP"), section(&window, "C0004CODE"));
    // Any line of the section takes it, not only the name.
    let [from, to] = ["C0003SHIP", "C0004CODE"].map(|id| center(&window, &format!("channel-{id}")));
    window.rt.pointer_move(from[0], from[1]);
    window.rt.pointer_down(from[0], from[1]);
    window.rt.pointer_move(from[0], from[1] + 12.0);
    window.frame();
    window.rt.pointer_move(to[0], to[1]);
    window.frame();
    assert_eq!(section(&window, "C0003SHIP"), "Starred");
    window.rt.pointer_up(to[0], to[1]);
    window.frame();
    assert_eq!(section(&window, "C0003SHIP"), section(&window, "C0004CODE"));
    assert_eq!(window.rt.state.page, page);
    assert!(window.rt.state.sidebar.over.is_none());
}

/// A menu that opens from a row near the end of the window moves up only as far as it needs.
#[test]
fn a_menu_beside_a_menu_stays_at_its_row() {
    use crate::menus::{self, Item, Row};
    let mut window = Window::sized(1200.0, 800.0);
    // Zoom rounds the heights, so that nobody knows them exactly.
    window.run(|s, _| s.prefs.zoom = 1);
    for (rows, detail) in [(4, false), (15, false), (18, false), (9, true), (60, true)] {
        let more = move |_: &State| {
            let item = move |at: usize| {
                let item = Item::plain(format!("Row {at}"), |_, _| {});
                let item = if detail { item.detail("An app") } else { item };
                item.into()
            };
            let mut all: Vec<Row> = (0..rows).map(item).collect();
            all.push(Row::Line);
            all.push(item(rows));
            all
        };
        window.run(move |s, tx| {
            let first = vec![
                Item::plain("One", |_, _| {}).into(),
                Item::more("Two", more).into(),
            ];
            menus::show(s, first, [300.0, 650.0], tx);
            menus::pick(s, "Two", tx);
        });
        window.frame();
        window.frame();
        let place = |key: &str| {
            let mut elements = window.rt.elements().into_iter();
            elements
                .find(|it| it.key.as_deref() == Some(key))
                .unwrap()
                .rect
        };
        let ([_, row, ..], [_, top, _, high]) = (place("menu-0-1"), place("menu-1"));
        assert!(top < row + 28.0, "{rows} rows: from {top}, for {row}");
        assert!(
            top + high > row,
            "{rows} rows: to {}, for {row}",
            top + high
        );
        assert!(
            top >= 0.0 && top + high <= 800.0,
            "{rows} rows: {top} {high}"
        );
        window.run(crate::overlay::close);
    }
}

/// A pointer that crosses the rows of a menu on its way to a submenu keeps that submenu open.
#[test]
fn crossing_a_menu_toward_its_submenu_keeps_it_open() {
    use crate::menus::{self, Item, Row};
    use std::cell::Cell;
    use std::rc::Rc;
    let mut window = Window::sized(1200.0, 800.0);
    window.run(|s, _| s.prefs.zoom = 1);
    let ran = Rc::new(Cell::new(false));
    let item_flag = ran.clone();
    window.run(move |s, tx| {
        let click = item_flag.clone();
        let submenu = move |_: &State| -> Vec<Row> {
            let click = click.clone();
            (0..6)
                .map(|at| {
                    let click = click.clone();
                    Item::plain(format!("Sub {at}"), move |_, _| click.set(true)).into()
                })
                .collect()
        };
        let first: Vec<Row> = vec![
            Item::plain("One", |_, _| {}).into(),
            Item::more("More", submenu).into(),
            Item::plain("Three", |_, _| {}).into(),
            Item::plain("Four", |_, _| {}).into(),
        ];
        menus::show(s, first, [200.0, 100.0], tx);
    });
    let rect = |window: &Window, key: &str| {
        window
            .rt
            .elements()
            .into_iter()
            .find(|it| !it.exiting && it.key.as_deref() == Some(key))
            .unwrap_or_else(|| panic!("no {key}"))
            .rect
    };
    window.frame();
    let parent = rect(&window, "menu-0-1");
    let start = [parent[0] + parent[2] * 0.2, parent[1] + parent[3] * 0.5];
    window.rt.pointer_move(start[0], start[1]);
    window.frame();
    window.frame();
    let sub = rect(&window, "menu-1");
    assert!(sub[0] >= parent[0] + parent[2] - 1.0, "{sub:?} {parent:?}");
    let end = [sub[0] + sub[2] * 0.4, sub[1] + sub[3] * 0.6];
    let mut crossed = false;
    for step in 1..=10 {
        let t = step as f32 / 10.0;
        let x = start[0] + (end[0] - start[0]) * t;
        let y = start[1] + (end[1] - start[1]) * t;
        for key in ["menu-0-2", "menu-0-3"] {
            let r = rect(&window, key);
            if (r[0]..=r[0] + r[2]).contains(&x) && (r[1]..=r[1] + r[3]).contains(&y) {
                crossed = true;
            }
        }
        window.rt.pointer_move(x, y);
        window.frame();
        assert!(
            window.rt.find("menu-1").is_some(),
            "the submenu closed on step {step}"
        );
    }
    assert!(crossed, "the path must cross the rows of the parent menu");
    // Coming back out of the submenu to another row closes it.
    let one = rect(&window, "menu-0-0");
    window
        .rt
        .pointer_move(one[0] + one[2] * 0.5, one[1] + one[3] * 0.5);
    window.frame();
    assert!(window.rt.find("menu-1").is_none());
    // The submenu's own item takes a press and runs.
    window.rt.pointer_move(start[0], start[1]);
    window.frame();
    window.frame();
    assert!(window.rt.find("menu-1").is_some());
    let item = rect(&window, "menu-1-2");
    window.click_at(item[0] + item[2] * 0.5, item[1] + item[3] * 0.5);
    assert!(ran.get());
}

/// The menu has a few shortcuts of apps. A window finds the others and remembers what ran.
#[test]
fn a_shortcut_of_an_app_is_found_by_its_app_and_comes_first_after_it_ran() {
    use crate::blocks::shortcuts;
    let mut window = Window::new();
    window.loaded();
    window.until("the shortcuts are here", |s| {
        !s.store().app_actions.is_empty()
    });
    let names = |window: &Window| -> Vec<String> {
        let actions = shortcuts::ordered(&window.rt.state, true).into_iter();
        actions.map(|action| action.name).collect()
    };
    assert_eq!(names(&window)[0], "Make a task");
    window.run(shortcuts::scene);
    window.frame();
    window.write("owl reply");
    window.press(rune::Key::Enter);
    assert!(!matches!(
        window.rt.state.overlay,
        Some(crate::overlay::Overlay::Shortcuts)
    ));
    assert_eq!(names(&window)[0], "Reply anonymously");
}

/// A result with replies shows who wrote them, which the search does not say, and opens the thread.
#[test]
fn a_found_message_with_replies_opens_its_thread() {
    let mut window = Window::new();
    window.loaded();
    window.run(|s, tx| crate::search::open(s, "is:thread", tx));
    window.until("the search has an answer", |s| !s.search.hits.is_empty());
    let (channel, ts) = {
        let hits = &window.rt.state.search.hits;
        let mut hits = hits.iter().filter(|hit| hit.message.reply_count > 0);
        let hit = hits.next().expect("a message with replies");
        assert!(hit.message.reply_users.is_empty());
        (hit.channel.clone(), hit.message.ts)
    };
    let place = channel.clone();
    window.until("the people who replied are here", move |s| {
        let known = s.store().linked(&place, ts).flatten();
        known.is_some_and(|message| !message.reply_users.is_empty())
    });
    window.click(&format!("result-{channel}-{ts}"));
    let state = &window.rt.state;
    assert_eq!(state.page, Page::Channel(channel.clone()));
    assert_eq!(state.pane, Some(Pane::Thread { channel, root: ts }));
}

#[test]
fn a_notification_loads_its_conversation_before_the_click() {
    let mut window = Window::new();
    let channel: Id = "C0006HARDWARE".into();
    assert!(window.rt.state.store().timeline(&channel).is_none());
    let say = |window: &Window, message: serde_json::Value| {
        let mock = window.rt.state.mock.as_ref().unwrap();
        ruck_slack::Ts::parse(&mock.say("C0006HARDWARE", message)).unwrap()
    };
    let asked = |window: &Window| {
        let mock = window.rt.state.mock.as_ref().unwrap();
        let mut requests = mock.requests();
        let pages = ["conversations.history", "conversations.replies"];
        // The page before the first one loads ahead of the reader, as always.
        let ahead = |it: &serde_json::Value| {
            it["params"]["latest"].is_string() && it["params"]["inclusive"].is_null()
        };
        requests.retain(|it| pages.contains(&it["method"].as_str().unwrap()) && !ahead(it));
        requests
    };
    let has = |s: &State, root, ts| {
        let store = s.store();
        let thread = store.thread(&channel, root);
        thread.is_some_and(|it| it.load == Load::Ready && it.get(ts).is_some())
    };
    let old = say(
        &window,
        serde_json::json!({"user": "UADA", "text": "an old thread"}),
    );
    window.until("the old message", |s| {
        s.store().channel(&channel).unwrap().latest == old
    });
    assert!(window.rt.state.store().timeline(&channel).is_none());

    let text = format!("<@{ME}> a new thread");
    let root = say(&window, serde_json::json!({"user": "UADA", "text": text}));
    let text = format!("<@{ME}> an answer");
    let answer = say(
        &window,
        serde_json::json!({"user": "UADA", "text": text, "thread_ts": old.to_string()}),
    );
    window.until("both threads and the channel", |s| {
        let ready =
            |it: &ruck_slack::store::Timeline| it.load == Load::Ready && it.messages.len() > 2;
        s.store().timeline(&channel).is_some_and(ready) && has(s, old, answer) && has(s, root, root)
    });
    let later = say(
        &window,
        serde_json::json!({"user": "UADA", "text": "more", "thread_ts": root.to_string()}),
    );
    window.until("the reply", |s| has(s, root, later));

    asked(&window);
    window.run(|s, tx| s.open_message(&channel, root, tx));
    window.run(|s, tx| s.open_thread(&channel, root, tx));
    wait_for_text(&mut window, "more");
    window.run(|s, tx| s.open_reply(&channel, old, answer, tx));
    wait_for_text(&mut window, "an old thread");
    assert_eq!(asked(&window), Vec::<serde_json::Value>::new());
}

/// The menu of a section opens at its button, not at the corner of the window.
#[test]
fn a_section_menu_opens_at_its_button() {
    let mut window = Window::new();
    window.frame();
    let button = window
        .rt
        .elements()
        .into_iter()
        .find(|it| it.key.as_deref() == Some("section-more"))
        .expect("a section has a menu button");
    let [bx, by, bw, bh] = button.rect;
    window.click_at(bx + bw / 2.0, by + bh / 2.0);
    window.frame();
    let menu = window
        .rt
        .elements()
        .into_iter()
        .find(|it| it.key.as_deref() == Some("menu"))
        .expect("the section menu opens");
    let [mx, my, ..] = menu.rect;
    assert!(
        (mx - bx).abs() < 200.0 && (my - (by + bh)).abs() < 30.0,
        "menu at {mx},{my} for button at {bx},{by},{bw},{bh}"
    );
}

#[test]
fn a_new_channel_prompts_to_add_people_and_suggests_them() {
    let mut window = Window::new();
    window.run(crate::create::open);
    window.write("people-to-add");
    window.click("create-save");
    window.click("create-save");
    window.until("the add-people dialog", |s| {
        matches!(s.overlay, Some(Overlay::AddPeople))
    });
    window.frame();
    window.write("ada");
    window.frame();
    // The suggestion shows inside the dialog, not clipped by its scrolling body.
    window.click("add-people-to-0");
    assert_eq!(window.rt.state.invite.people.to.len(), 1);
}
