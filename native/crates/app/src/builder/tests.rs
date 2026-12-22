//! A workflow that is built with the keyboard and the pointer must run in Slack.

use rune::Key;

use super::Window as Open;
use crate::cards::Load;
use crate::overlay::Overlay;
use crate::state::{Page, State};
use crate::testing::Window;

fn is_open(s: &State, window: Open) -> bool {
    matches!(s.overlay, Some(Overlay::Builder(open)) if open == window)
}

/// A new workflow that starts from a link, with the list of steps open.
fn window() -> Window {
    let mut window = Window::new();
    window.run(super::create);
    window.until("the workflow is here", |s| {
        s.builder.load == Load::Done
            && s.builder.functions.len() > 5
            && !s.builder.starts.is_empty()
    });
    window.click("workflow-start-card");
    window.click("library-0");
    window.click("builder-ok");
    window.until("it has a start", |s| {
        s.builder.trigger.is_some() && s.overlay.is_none()
    });
    window.click("add-steps");
    window
}

fn settle(window: &mut Window) {
    for _ in 0..5 {
        window.frame();
    }
}

fn steps(s: &State) -> usize {
    s.builder.flow.as_ref().map_or(0, |flow| flow.steps.len())
}

fn publish(window: &mut Window, name: &str) {
    window.click("workflow-finish");
    window.until("the permissions are here", |s| {
        s.builder.finish.loaded == [true; 2]
    });
    settle(window);
    window.write(name);
    window.click("builder-ok");
    window.until("it is published", |s| is_open(s, Open::Published));
    window.click("builder-ok");
}

/// Starts it in #general from its link.
fn start(window: &mut Window) {
    window.run(|s, tx| {
        let url = s.builder.trigger.as_ref().unwrap().url.clone();
        let general = s
            .store()
            .channels()
            .find(|it| it.name == "general")
            .unwrap()
            .id
            .clone();
        s.open_channel(&general, tx);
        assert!(crate::workflows::open_link(
            s,
            &url,
            Some((general, taut_slack::Ts::now())),
            tx
        ));
    });
}

fn newest(s: &State) -> String {
    let store = s.store();
    let general = store
        .channels()
        .find(|it| it.name == "general")
        .unwrap()
        .id
        .clone();
    let last = store.timeline(&general).and_then(|all| all.messages.last());
    last.map(|last| crate::messages::body::plain(s, &last.body))
        .unwrap_or_default()
}

#[test]
fn a_new_workflow_writes_a_message() {
    let mut window = window();
    // "Send a message to a channel", to the channel where somebody starts it.
    window.click("library-0");
    window.click("step-channel_id");
    settle(&mut window);
    window.press(Key::Enter);
    window.run(|s, tx| crate::composer::focus_note(s, tx));
    window.write("Hello ");
    window.click("insert-variable");
    settle(&mut window);
    window.write("person");
    window.press(Key::Enter);
    settle(&mut window);
    window.write("& all");
    window.click("builder-ok");
    window.until("the step is saved", |s| {
        steps(s) == 1 && s.overlay.is_none()
    });
    publish(&mut window, "Greet");
    assert_eq!(
        window.rt.state.builder.flow.as_ref().unwrap().title,
        "Greet"
    );
    start(&mut window);
    window.until("it writes", |s| newest(s).contains("& all"));
    let me = {
        let s = &window.rt.state;
        let me = s.store().me.clone();
        s.user_name(&me)
    };
    assert_eq!(newest(&window.rt.state), format!("Hello @{me} & all"));
}

#[test]
fn a_changed_window_asks_before_it_closes() {
    let mut window = window();
    window.click("library-1");
    settle(&mut window);
    window.press(Key::Escape);
    assert!(window.rt.state.overlay.is_none(), "nothing was lost");
    window.click("add-steps");
    window.click("library-1");
    settle(&mut window);
    window.write("Order");
    window.press(Key::Escape);
    assert!(is_open(&window.rt.state, Open::Step));
    window.click("keep-editing");
    window.press(Key::Escape);
    window.click("discard");
    assert!(window.rt.state.overlay.is_none());
    assert_eq!(steps(&window.rt.state), 0);
}

#[test]
fn a_deleted_workflow_leaves_its_page() {
    let mut window = window();
    window.press(Key::Escape);
    window.run(super::publish::delete);
    window.click("confirm-ok");
    window.until("the page is gone", |s| s.page == Page::Workflows);
    assert!(window.rt.state.builder.recent.is_empty());
}
