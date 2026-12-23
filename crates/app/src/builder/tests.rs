//! A workflow that is built with the keyboard and the pointer must run in Slack.

use rune::Key;

use super::Window as Open;
use super::flow::{Kind, Step};
use crate::cards::Load;
use crate::overlay::Overlay;
use crate::state::{Page, State};
use crate::testing::Window;

fn is_open(s: &State, window: Open) -> bool {
    matches!(s.overlay, Some(Overlay::Builder(open)) if open == window)
}

/// A new workflow that starts from a link, with the list of steps open.
fn window() -> Window {
    // High enough for all steps, because a click does not scroll.
    let mut window = Window::sized(1280.0, 1600.0);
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
    window.click("library-1");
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

/// Adds a step to a branch, which writes these words where the workflow was used.
fn message_in(window: &mut Window, branch: &str, words: &str) {
    let before = steps_in(&window.rt.state);
    window.click(&format!("add-step-{branch}"));
    settle(window);
    window.click("library-1");
    window.click("step-channel_id");
    settle(window);
    window.press(Key::Enter);
    window.run(|s, tx| crate::composer::focus_note(s, tx));
    window.write(words);
    window.click("builder-ok");
    window.until("the step of the branch is saved", |s| {
        steps_in(s) == before + 1 && s.overlay.is_none()
    });
}

fn branches(s: &State) -> Vec<&Step> {
    let flow = s.builder.flow.as_ref().unwrap();
    let switch = flow.steps.iter().find(|step| step.kind == Kind::Switch);
    switch
        .map(|switch| switch.steps.iter().collect())
        .unwrap_or_default()
}

fn steps_in(s: &State) -> usize {
    branches(s).iter().map(|case| case.steps.len()).sum()
}

/// Starts the workflow, checks these boxes in its form and sends it.
fn answer(window: &mut Window, boxes: &[usize], wanted: &str) {
    start(window);
    window.until("the form is open", |s| {
        crate::blocks::first_control(s).is_some()
    });
    settle(window);
    let key = crate::blocks::first_control(&window.rt.state).unwrap();
    for at in boxes {
        window.click(&format!("{key}/{at}"));
    }
    window.click("app-submit");
    window.until(wanted, |s| newest(s).contains(wanted));
}

#[test]
fn a_run_goes_into_the_branch_whose_rule_holds() {
    let mut window = window();
    window.click("library-2");
    settle(&mut window);
    window.write("Order");
    window.click("add-question");
    settle(&mut window);
    window.write("Which snacks?");
    window.click("question-kind");
    // "Checkboxes", after the line under the first 3.
    window.click("menu-0-6");
    settle(&mut window);
    window.write("Apples");
    window.press(Key::Enter);
    settle(&mut window);
    window.write("Nuts");
    window.press(Key::Enter);
    settle(&mut window);
    window.write("Crisps");
    window.click("builder-ok");
    window.click("builder-ok");
    window.until("the form is saved", |s| {
        steps(s) == 1 && s.overlay.is_none()
    });

    window.click("suggest-branch");
    settle(&mut window);
    window.click("branch-target");
    settle(&mut window);
    window.write("which");
    window.press(Key::Enter);
    window.click("branch-operator");
    // "contains all of"
    window.click("menu-0-4");
    window.click("branch-value");
    settle(&mut window);
    window.press(Key::Enter);
    window.write("nuts");
    window.press(Key::Enter);
    window.press(Key::Escape);
    window.click("builder-ok");
    window.until("the branch is saved", |s| {
        branches(s).len() == 1 && s.overlay.is_none()
    });
    let rule = branches(&window.rt.state)[0].rule.clone().unwrap();
    assert_eq!(rule.operator, "CONTAINS_ALL_OF");
    assert_eq!(rule.value, serde_json::json!(["Apples", "Nuts"]));
    let first = branches(&window.rt.state)[0].id.clone();
    message_in(&mut window, &first, "Go to the market");

    let flow = window.rt.state.builder.flow.as_ref().unwrap();
    let switch = flow.steps.iter().find(|step| step.kind == Kind::Switch);
    let key = format!("add-branch-{}", switch.unwrap().id);
    window.click(&key);
    settle(&mut window);
    window.click("branch-target");
    settle(&mut window);
    window.press(Key::Enter);
    window.click("builder-ok");
    window.until("the fallback is saved", |s| {
        branches(s).len() == 2 && s.overlay.is_none()
    });
    let last = branches(&window.rt.state)[1].clone();
    assert_eq!(last.rule, None);
    message_in(&mut window, &last.id, "Stay here");

    publish(&mut window, "Snacks");
    answer(&mut window, &[0, 2], "Stay here");
    answer(&mut window, &[0, 1, 2], "Go to the market");
}

/// Fills in the window for a form with one short question.
fn form(window: &mut Window, title: &str) {
    window.click("library-2");
    settle(window);
    window.write(title);
    window.click("add-question");
    settle(window);
    window.write("Why?");
    window.click("builder-ok");
    window.click("builder-ok");
}

#[test]
fn a_second_form_follows_the_first() {
    let mut window = window();
    form(&mut window, "One");
    window.until("the form is saved", |s| {
        steps(s) == 1 && s.overlay.is_none()
    });
    let flow = window.rt.state.builder.flow.as_ref().unwrap();
    let key = format!("add-step-{}", flow.steps[0].id);
    window.click(&key);
    settle(&mut window);
    form(&mut window, "Two");
    window.until("both are saved", |s| steps(s) == 2 && s.overlay.is_none());
    publish(&mut window, "Ask twice");
    start(&mut window);
    window.until("the first form is open", |s| {
        crate::blocks::first_control(s).is_some()
    });
    let first = crate::blocks::first_control(&window.rt.state);
    settle(&mut window);
    window.click(first.as_ref().unwrap());
    window.write("Because");
    window.click("app-submit");
    window.until("the next form is open", |s| {
        let now = crate::blocks::first_control(s);
        now.is_some() && now != first
    });
    settle(&mut window);
    window.click(&crate::blocks::first_control(&window.rt.state).unwrap());
    window.write("Still");
    window.click("app-submit");
    window.until("the last form is gone", |s| s.overlay.is_none());
}

#[test]
fn a_changed_window_asks_before_it_closes() {
    let mut window = window();
    window.click("library-2");
    settle(&mut window);
    window.press(Key::Escape);
    assert!(window.rt.state.overlay.is_none(), "nothing was lost");
    window.click("add-steps");
    window.click("library-2");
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

#[test]
fn a_file_brings_a_workflow_back() {
    let mut window = Window::sized(1280.0, 1600.0);
    window.run(|s, tx| super::open(s, "Wf0GOODMORNING", tx));
    window.until("the workflow is here", |s| s.builder.load == Load::Done);
    let steps = steps(&window.rt.state);
    let path = std::env::temp_dir().join(format!("taut-flow-{}.json", std::process::id()));
    let file = path.clone();
    window.run(move |s, _| {
        let params = vec![("workflow_id", s.builder.id.clone())];
        s.ask("functions.workflows.export", params, move |_, found, _| {
            std::fs::write(&file, found.unwrap().to_string()).unwrap();
        });
    });
    window.until("the file is here", |_| path.exists());
    let file = path.clone();
    window.run(move |s, tx| super::transfer::read(s, &file, tx));
    window.until("the copy is here", |s| {
        s.builder.id != "Wf0GOODMORNING" && s.builder.load == Load::Done
    });
    std::fs::remove_file(&path).ok();
    let flow = window.rt.state.builder.flow.as_ref().unwrap();
    assert_eq!(flow.title, "Say good morning");
    assert!(!flow.published);
    assert_eq!(flow.steps.len(), steps);
}

#[test]
fn a_loop_runs_its_steps_for_each_item() {
    let mut window = window();
    window.write("object");
    window.press(Key::Enter);
    settle(&mut window);
    window.click("gather-kind");
    window.click("menu-0-2");
    settle(&mut window);
    window.write("Apples");
    window.click("gather-add");
    settle(&mut window);
    window.write("Nuts");
    window.click("builder-ok");
    window.until("the collection is saved", |s| {
        steps(s) == 1 && s.overlay.is_none()
    });
    // The loop takes the collection before it by itself.
    window.click("suggest-repeat");
    window.click("builder-ok");
    window.until("the loop is saved", |s| {
        steps(s) == 2 && s.overlay.is_none()
    });
    let holder = window.rt.state.builder.flow.as_ref().unwrap().steps[1].clone();
    assert_eq!((holder.kind, holder.item.as_str()), (Kind::Loop, "string"));
    window.click(&format!("add-step-{}", holder.id));
    settle(&mut window);
    window.write("to a channel");
    window.press(Key::Enter);
    settle(&mut window);
    window.click("step-channel_id");
    settle(&mut window);
    window.press(Key::Enter);
    window.run(|s, tx| crate::composer::focus_note(s, tx));
    window.write("Buy ");
    window.click("insert-variable");
    settle(&mut window);
    window.write("current");
    window.press(Key::Enter);
    window.click("builder-ok");
    window.until("the step in the loop is saved", |s| {
        let flow = s.builder.flow.as_ref().unwrap();
        flow.steps[1].steps.len() == 1 && s.overlay.is_none()
    });
    publish(&mut window, "Shop");
    start(&mut window);
    window.until("it goes over all items", |s| newest(s) == "Buy Nuts");
}

#[test]
fn a_form_gives_its_answers_to_the_step_that_it_asks_for() {
    let mut window = window();
    window.write("collect info");
    window.press(Key::Enter);
    settle(&mut window);
    window.click("form-fetch");
    window.click("fetch-step");
    settle(&mut window);
    window.write("deployment");
    window.press(Key::Enter);
    settle(&mut window);
    window.click("builder-ok");
    settle(&mut window);
    // The form asks for two settings, and the third one stays out of it.
    window.run(|s, _| {
        let mut list = super::form::items(&mut s.builder.step.step, "fields");
        list.retain(|one| one["name"] != "user_id");
        super::form::set_items(s, "fields", list);
    });
    window.click("builder-ok");
    settle(&mut window);
    window.click("builder-ok");
    window.until("the form is saved", |s| {
        steps(s) == 1 && s.overlay.is_none()
    });
    let step = window.rt.state.builder.flow.as_ref().unwrap().steps[0].clone();
    let next = step.input("on_submit_function_config");
    let given = |name: &str| next["inputs"][name].clone();
    assert_eq!(next["function_id"], "Fn0DEPLOY1");
    assert_eq!(given("service")["value"], "{{$this.form.fields.service}}");
    assert_eq!(given("environment")["label"]["staging"], "Staging");
    assert!(given("user_id").is_null());
    // What the step gives can go into the steps after the form.
    let vars = window.rt.state.builder.flow.as_ref().unwrap();
    let vars = vars.vars(None, &step.id, true);
    assert!(vars.iter().any(|var| var.title == "Link to the deployment"));
    publish(&mut window, "Deploy");
    start(&mut window);
    window.until("the form is open", |s| {
        crate::blocks::first_control(s).is_some()
    });
    settle(&mut window);
    window.click(&crate::blocks::first_control(&window.rt.state).unwrap());
    window.write("api");
    let choice = crate::blocks::control_keys(&window.rt.state)[1].clone();
    window.click(&choice);
    settle(&mut window);
    window.write("prod");
    window.press(Key::Enter);
    settle(&mut window);
    window.click("app-submit");
    window.until("the step ran with the answers", |s| {
        newest(s).contains("deploys api to production")
    });
}

#[test]
fn a_button_can_have_limits_or_run_another_workflow() {
    let mut window = window();
    window.write("to a channel");
    window.press(Key::Enter);
    settle(&mut window);
    window.click("add-button");
    settle(&mut window);
    window.click("button-advanced");
    window.click("button-people");
    window.click("button-expires");
    settle(&mut window);
    window.click("button-users");
    settle(&mut window);
    window.write("grace");
    settle(&mut window);
    window.press(Key::Enter);
    window.press(Key::Escape);
    settle(&mut window);
    window.click("another-button");
    settle(&mut window);
    window.click("button-does");
    window.click("menu-0-1");
    settle(&mut window);
    window.click("button-workflow");
    window.until("the workflows are here", |s| {
        !s.builder.workflows.is_empty()
    });
    settle(&mut window);
    window.press(Key::Enter);
    settle(&mut window);
    window.click("builder-ok");
    let step = &window.rt.state.builder.step.step;
    let buttons: Vec<_> = step.buttons().cloned().collect();
    assert_eq!(buttons.len(), 2);
    assert_eq!(buttons[0]["text"]["text"], "Continue");
    let settings = &step.input("interactivity_configuration")["actions"];
    let limits = &settings[buttons[0]["action_id"].as_str().unwrap()];
    assert_eq!(
        limits["allowed_entities"]["member_ids"],
        serde_json::json!(["UGRACE"])
    );
    assert_eq!(limits["expiry"]["type"], "RELATIVE");
    assert_eq!(limits["expiry"]["after_days"], 30);
    let from = limits["expiry"]["timestamp"].as_str().unwrap();
    assert!(from.starts_with("{{inputs."), "{from}");
    // It has the name of the workflow and no settings, because it does not lead on.
    assert_eq!(buttons[1]["type"], "workflow_button");
    assert_eq!(buttons[1]["text"]["text"], "Report a bug");
    let url = buttons[1]["workflow"]["trigger"]["url"].as_str().unwrap();
    assert!(url.contains("Ft0BUGREPORT"), "{url}");
    assert!(settings[buttons[1]["action_id"].as_str().unwrap()].is_null());
}

#[test]
fn a_file_of_a_form_goes_to_the_next_step() {
    let mut window = window();
    window.click("library-2");
    settle(&mut window);
    window.write("Bug");
    window.click("add-question");
    settle(&mut window);
    window.write("Photo");
    window.click("question-kind");
    window.click("menu-0-9");
    settle(&mut window);
    window.click("builder-ok");
    window.click("builder-ok");
    window.until("the form is saved", |s| {
        steps(s) == 1 && s.overlay.is_none()
    });
    let form = window.rt.state.builder.flow.as_ref().unwrap().steps[0].clone();
    window.click(&format!("add-step-{}", form.id));
    settle(&mut window);
    window.write("to a channel");
    window.press(Key::Enter);
    settle(&mut window);
    window.click("step-channel_id");
    settle(&mut window);
    window.press(Key::Enter);
    window.run(|s, tx| crate::composer::focus_note(s, tx));
    window.write("See ");
    window.click("insert-variable");
    settle(&mut window);
    window.write("photo");
    window.press(Key::Enter);
    window.click("builder-ok");
    window.until("the message is saved", |s| {
        steps(s) == 2 && s.overlay.is_none()
    });
    publish(&mut window, "Bugs");
    start(&mut window);
    window.until("the form is open", |s| {
        crate::blocks::first_control(s).is_some()
    });
    settle(&mut window);
    window.click(&crate::blocks::first_control(&window.rt.state).unwrap());
    let path = std::env::temp_dir().join(format!("taut-form-{}.txt", std::process::id()));
    std::fs::write(&path, "wet").unwrap();
    window.run(|s, tx| crate::blocks::files::take_paths(s, &[&path], tx));
    let view = |s: &State| {
        let key = crate::blocks::first_control(s).unwrap_or_default();
        key.split('/').nth(1).unwrap_or_default().to_owned()
    };
    window.until("the file is in Slack", |s| {
        !crate::blocks::files::is_busy(s, &view(s))
    });
    settle(&mut window);
    window.click("app-submit");
    window.until("the message has the link", |s| {
        let words = newest(s);
        words.starts_with("See http") && words.contains("/files/")
    });
    std::fs::remove_file(path).unwrap();
}
