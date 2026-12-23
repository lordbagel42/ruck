//! The window for a button under a message of the workflow.

use std::rc::Rc;

use rune::{Align, El, Side, TextEdit, Tx, col, el, row, spacer, text};
use serde_json::{Value, json};

use super::form::{items, set_items};
use super::{Frame, REQUIRED, Window, frame, fresh_id, page, pick, question, quiet, show, titled};
use crate::icons::Icon;
use crate::menus::{self, Item};
use crate::state::State;
use crate::ui::{self, Look};
use crate::workflows::words;
use crate::{settings, theme};

/// The most buttons that a message can have.
pub const MOST: usize = 5;
const LONGEST: usize = 30;
const SETTINGS: &str = "interactivity_configuration";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Does {
    /// Goes on with this workflow.
    #[default]
    Go,
    Run,
    Link,
}

/// A workflow that a button can run: its link and what people read about it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Workflow {
    pub url: String,
    pub name: String,
    pub about: String,
    pub icon: Option<String>,
}

impl Workflow {
    fn read(trigger: &Value) -> Option<Self> {
        let inner = &trigger["workflow"];
        let word = |key: &str| {
            let own = trigger[key].as_str().filter(|word| !word.is_empty());
            own.or(inner[key].as_str()).unwrap_or_default().to_owned()
        };
        let icons = &inner["app"]["icons"];
        let mut sizes = ["image_32", "image_36", "image_48", "image_72"].iter();
        Some(Self {
            url: trigger["shortcut_url"].as_str()?.to_owned(),
            name: word("name"),
            about: word("description"),
            icon: sizes
                .find_map(|size| icons[size].as_str())
                .map(str::to_owned),
        })
    }
}

#[derive(Default)]
pub struct Ui {
    at: Option<usize>,
    /// Slack's name for it.
    action: String,
    label: TextEdit,
    style: String,
    does: Does,
    url: TextEdit,
    /// The other workflow that it runs.
    workflow: Option<Workflow>,
    /// Whether people can press it more than once.
    again: bool,
    /// Whether all buttons go away after the first press on one.
    once: bool,
    advanced: bool,
    /// Only these people can press it, where the switch is on.
    restricted: bool,
    people: Vec<String>,
    expires: bool,
    /// Whether it stops working on a day, and not some days after a day.
    fixed: bool,
    days: TextEdit,
    /// The day that the count starts from, and the day itself.
    from: String,
    until: String,
    tried: bool,
    pub first: Value,
}

/// Whether a button leads to the next step of its workflow.
pub fn goes_on(button: &Value) -> bool {
    button["type"] == "button" && button["url"].is_null()
}

/// What a button does, for the list of buttons.
pub fn about(button: &Value) -> &'static str {
    if goes_on(button) {
        "Continue or branch workflow"
    } else if button["type"] == "workflow_button" {
        "Run another workflow"
    } else {
        "Open link"
    }
}

/// The button in the look that people see.
pub fn face(button: &Value) -> El {
    let look = match button["style"].as_str() {
        Some("primary") => Look::Primary,
        Some("danger") => Look::Danger,
        _ => Look::Plain,
    };
    let label = button["text"]["text"].as_str().unwrap_or_default();
    ui::small_button("button-face", label, look)
        .px(8.0)
        .radius(4.0)
        .inert()
}

pub fn open(s: &mut State, at: Option<usize>, tx: &mut Tx) {
    let all = items(&mut s.builder.step.step, "interactive_blocks");
    let known = at.and_then(|at| all.get(at)).cloned();
    let word = |value: Option<&Value>, other: &str| {
        let word = value.and_then(Value::as_str);
        word.unwrap_or(other).to_owned()
    };
    let known = known.as_ref();
    let action = known.and_then(|known| known["action_id"].as_str());
    let action = action.map_or_else(fresh_id, str::to_owned);
    let settings = &s.builder.step.step.input(SETTINGS)["actions"];
    let mut others = settings.as_object().into_iter().flatten();
    s.builder.question.first = Value::Null;
    let limits = settings[&action].clone();
    let expiry = &limits["expiry"];
    let time = |kind: &str| {
        let time = &expiry["timestamp"];
        let time = (expiry["type"] == kind).then(|| super::form::as_words(time));
        time.unwrap_or_default()
    };
    let people = limits["allowed_entities"]["member_ids"].as_array();
    let people = people.into_iter().flatten().map(super::form::as_words);
    let people: Vec<String> = people.collect();
    let does = match known {
        Some(known) if known["type"] == "workflow_button" => Does::Run,
        Some(known) if known["url"].is_string() => Does::Link,
        _ => Does::Go,
    };
    let runs = known.and_then(|known| known["workflow"]["trigger"]["url"].as_str());
    let runs = runs.map(|url| Workflow {
        url: url.to_owned(),
        name: word(known.map(|known| &known["text"]["text"]), ""),
        ..Workflow::default()
    });
    let days = expiry["after_days"].as_i64().unwrap_or(30);
    let since = super::form::known(s)
        .into_iter()
        .find(|var| var.kind == "timestamp");
    let since = Some(time("RELATIVE"))
        .filter(|from| !from.is_empty())
        .or(since.map(|var| var.id));
    s.builder.button = Ui {
        at,
        advanced: !people.is_empty() || expiry.is_object(),
        restricted: !people.is_empty(),
        people,
        expires: expiry.is_object(),
        fixed: expiry["type"] == "FIXED",
        days: TextEdit::new(days.to_string()),
        from: since.unwrap_or_default(),
        until: time("FIXED"),
        workflow: runs,
        label: TextEdit::new(word(known.map(|known| &known["text"]["text"]), "Continue")),
        style: word(
            known.map(|known| &known["style"]),
            if known.is_some() { "" } else { "primary" },
        ),
        does,
        url: TextEdit::new(word(known.map(|known| &known["url"]), "")),
        again: settings[&action]["is_button_multi_click"] == true,
        once: others.any(|(_, one)| one["is_mutually_exclusive"] == true),
        action,
        ..Ui::default()
    };
    show(s, Window::Button, tx);
    s.builder.button.first = now(s);
    load_workflow(s);
    tx.focus_when_shown("button-label", false);
}

/// Asks for the picture and the words of the workflow that the button runs.
fn load_workflow(s: &mut State) {
    let Some(workflow) = &s.builder.button.workflow else {
        return;
    };
    let url = workflow.url.clone();
    let id = url.split('/').find(|part| part.starts_with("Ft"));
    let params = vec![("trigger_id", id.unwrap_or_default().to_owned())];
    s.ask("workflows.triggers.info", params, move |s, result, _| {
        let found = result
            .ok()
            .and_then(|found| Workflow::read(&found["trigger"]));
        let Some(known) = &mut s.builder.button.workflow else {
            return;
        };
        if known.url != url {
            return;
        }
        match found {
            Some(found) => *known = Workflow { url, ..found },
            None => known.name.clear(),
        }
    });
}

/// Looks for workflows that the button can run. Slack does not offer the one that is open.
pub fn find(s: &mut State, query: String) {
    let params = vec![
        ("query", query.clone()),
        ("trigger_types", "shortcut".to_owned()),
        ("strict_exposure_rules", "true".to_owned()),
    ];
    s.ask(
        "search.autocomplete.triggers",
        params,
        move |s, result, _| {
            let pick = s.builder.pick.as_ref();
            if pick.is_none_or(|pick| pick.query.text.trim() != query) {
                return;
            }
            let Ok(found) = result else { return };
            let own = s.builder.trigger.as_ref().map(|one| one.url.clone());
            let list = found["triggers"].as_array().into_iter().flatten();
            let list = list.filter_map(Workflow::read);
            s.builder.workflows = list.filter(|one| Some(&one.url) != own.as_ref()).collect();
        },
    );
}

/// When the button stops working, as Slack keeps it.
fn expiry(ui: &Ui) -> Value {
    let time = |time: &str| match time.parse::<i64>() {
        Ok(secs) => secs.into(),
        Err(_) => Value::from(time),
    };
    if ui.fixed {
        return json!({"type": "FIXED", "timestamp": time(&ui.until)});
    }
    let days: i64 = ui.days.text.trim().parse().unwrap_or(0);
    json!({"type": "RELATIVE", "timestamp": time(&ui.from), "after_days": days})
}

/// The button as Slack keeps it.
fn write(ui: &Ui) -> Value {
    if ui.does == Does::Run {
        let workflow = ui.workflow.clone().unwrap_or_default();
        let name: String = workflow.name.chars().take(LONGEST).collect();
        let mut out = json!({"type": "workflow_button", "action_id": ui.action, "text": {"type": "plain_text", "text": name, "emoji": true},
            "workflow": {"trigger": {"url": workflow.url, "customizable_input_parameters": []}}});
        if !ui.style.is_empty() {
            out["style"] = ui.style.as_str().into();
        }
        return out;
    }
    let mut out = json!({"type": "button", "action_id": ui.action, "value": "button",
        "text": {"type": "plain_text", "text": ui.label.text.trim(), "emoji": true}});
    if !ui.style.is_empty() {
        out["style"] = ui.style.as_str().into();
    }
    if ui.does == Does::Link {
        out["url"] = ui.url.text.trim().into();
    }
    out
}

/// What the window holds, to see whether the user changed it.
pub fn now(s: &State) -> Value {
    let ui = &s.builder.button;
    let people = ui.restricted.then_some(&ui.people);
    let expiry = ui.expires.then(|| expiry(ui));
    json!([write(ui), ui.again, ui.once, people, expiry])
}

/// Whether the settings under "Advanced options" are complete.
fn limits_ready(ui: &Ui) -> bool {
    let counts = ui
        .days
        .text
        .trim()
        .parse::<u32>()
        .is_ok_and(|days| days > 0);
    let until = if ui.fixed { &ui.until } else { &ui.from };
    let expires = !until.is_empty() && (ui.fixed || counts);
    ui.does != Does::Go || (!(ui.restricted && ui.people.is_empty()) && (!ui.expires || expires))
}

const MISSING: &str = "Workflow missing. It may have been renamed or deleted.";
const TAKEN: &str = "Please choose a different label, this one already exists.";

/// Whether another button of the message has this label.
fn is_taken(s: &State) -> bool {
    let ui = &s.builder.button;
    let mut others = s.builder.step.step.buttons().enumerate();
    others.any(|(at, one)| Some(at) != ui.at && one["text"]["text"] == *ui.label.text.trim())
}

fn label_wrong(s: &State) -> Option<String> {
    let ui = &s.builder.button;
    if ui.does == Does::Run {
        return None;
    }
    if is_taken(s) {
        return Some(TAKEN.to_owned());
    }
    let count = ui.label.text.trim().chars().count();
    if count == 0 {
        return ui.tried.then(|| REQUIRED.to_owned());
    }
    (count > LONGEST).then(|| format!("A button can have at most {LONGEST} characters."))
}

fn url_wrong(ui: &Ui) -> Option<&'static str> {
    if ui.does != Does::Link || !ui.tried {
        return None;
    }
    let url = ui.url.text.trim();
    let good = ["https://", "http://", "slack://", "mailto:"];
    if url.is_empty() {
        Some(REQUIRED)
    } else if good.iter().any(|start| url.starts_with(start)) {
        None
    } else {
        Some("Enter a full link that starts with https://.")
    }
}

fn is_ready(s: &State) -> bool {
    let ui = &s.builder.button;
    let runs = ui.workflow.as_ref().is_some_and(|one| !one.name.is_empty());
    label_wrong(s).is_none()
        && url_wrong(ui).is_none()
        && limits_ready(ui)
        && (ui.does != Does::Run || runs)
}

fn keep(s: &mut State) -> bool {
    s.builder.button.tried = true;
    let ui = &s.builder.button;
    if !is_ready(s) {
        return false;
    }
    let people = ui.restricted.then(|| json!({ "member_ids": ui.people }));
    let expiry = ui.expires.then(|| expiry(ui));
    let (button, at) = (write(ui), ui.at);
    let (action, again, once) = (ui.action.clone(), ui.again && !ui.once, ui.once);
    let mut all = items(&mut s.builder.step.step, "interactive_blocks");
    match at.and_then(|at| all.get_mut(at)) {
        Some(known) => *known = button,
        None => all.push(button),
    }
    let mut settings = s.builder.step.step.input(SETTINGS)["actions"].clone();
    if !settings.is_object() {
        settings = json!({});
    }
    // Slack's own window writes both for each button that goes on with the workflow.
    for one in all.iter().filter(|one| goes_on(one)) {
        let id = one["action_id"].as_str().unwrap_or_default();
        settings[id]["is_mutually_exclusive"] = once.into();
        let again = if id == action {
            again
        } else {
            !once && settings[id]["is_button_multi_click"] == true
        };
        settings[id]["is_button_multi_click"] = again.into();
    }
    if let Some(own) = settings[&action].as_object_mut() {
        for (key, value) in [("allowed_entities", people), ("expiry", expiry)] {
            match value {
                Some(value) => own.insert(key.to_owned(), value),
                None => own.remove(key),
            };
        }
    }
    set_items(s, "interactive_blocks", all);
    super::form::set(s, SETTINGS, json!({ "actions": settings }));
    true
}

fn done(s: &mut State, tx: &mut Tx) {
    if keep(s) {
        show(s, Window::Step, tx);
    }
}

fn another(s: &mut State, tx: &mut Tx) {
    if keep(s) {
        open(s, None, tx);
    }
}

const STYLES: [(&str, &str); 3] = [("Default", ""), ("Green", "primary"), ("Red", "danger")];

fn sample(style: &str) -> El {
    let (fill, ink) = match style {
        "primary" => (theme::green(), theme::on_color()),
        "danger" => (theme::red(), theme::on_color()),
        _ => (theme::bg(), theme::text()),
    };
    el().h(24.0)
        .px(5.0)
        .center()
        .radius(4.0)
        .fill(fill)
        .border(
            1.0,
            if style.is_empty() {
                theme::edge()
            } else {
                fill
            },
        )
        .child(text("Aa").font(theme::SMALL_BOLD).color(ink))
}

fn menu(s: &mut State, rows: Vec<menus::Row>, key: &'static str, width: f32, tx: &mut Tx) {
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, key, Side::Bottom, Align::Start);
    menus::width(s, width);
}

/// A switch with words before it.
fn toggle(key: &'static str, title: &str, detail: &str, on: bool, turn: fn(&mut State)) -> El {
    row()
        .key(key)
        .role("switch")
        .label(title.to_owned())
        .checked(on)
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .w_full()
        .gap(12.0)
        .center_y()
        .on_press(move |s: &mut State| turn(s))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(
                    text(title.to_owned())
                        .font(theme::BODY_BOLD)
                        .color(theme::body()),
                )
                .child(
                    text(detail.to_owned())
                        .font(theme::BODY)
                        .color(theme::muted())
                        .w_full()
                        .wrap(),
                ),
        )
        .child(ui::wide_track(on))
}

/// The field for the workflow that the button runs.
fn workflow_field(s: &State) -> El {
    let ui = &s.builder.button;
    let chosen = ui.workflow.as_ref();
    let gone = chosen.is_some_and(|one| one.name.is_empty());
    let content =
        match chosen.filter(|_| !gone) {
            Some(one) => row()
                .gap(6.0)
                .center_y()
                .children(
                    one.icon
                        .as_ref()
                        .map(|icon| ui::picture(&s.pictures, icon, 20.0)),
                )
                .child(words(&one.name, theme::BODY_BOLD, theme::body()))
                .children((!one.about.is_empty()).then(|| {
                    words(&format!("· {}", one.about), theme::BODY, theme::muted()).shrink()
                })),
            None => words("Select a workflow", theme::BODY, theme::faint()),
        };
    let field = row()
        .key("button-workflow")
        .role("combobox")
        .label("Select a workflow to run")
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .w_full()
        .h(36.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .radius(8.0)
        .border(
            1.0,
            if gone {
                theme::danger()
            } else {
                theme::input_edge()
            },
        )
        .on_press(|s: &mut State, tx: &mut Tx| {
            let chosen = s.builder.button.workflow.as_ref();
            let want = pick::Want {
                kind: pick::WORKFLOW.into(),
                chosen: chosen.map(|one| one.url.clone()).into_iter().collect(),
                ..pick::Want::default()
            };
            let then = |s: &mut State, url: String, _: &mut Tx| {
                let mut known = s.builder.workflows.iter();
                s.builder.button.workflow = known.find(|one| one.url == url).cloned();
            };
            pick::open(s, "button-workflow", want, Rc::new(then), tx);
        })
        .child(content.grow(1.0).shrink())
        .child(Icon::Down.el(16.0, theme::text()));
    col()
        .w_full()
        .gap(6.0)
        .child(field)
        .children(gone.then(|| super::missing(MISSING)))
}

/// The people who can press the button, and when it stops working.
fn advanced(s: &State) -> Vec<El> {
    let ui = &s.builder.button;
    let open = ui.advanced;
    let line = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            ui::link(
                "button-advanced",
                if open {
                    "Hide advanced options"
                } else {
                    "Advanced options"
                },
            )
            .font(theme::LABEL)
            .on_press(move |s: &mut State| s.builder.button.advanced = !open),
        )
        .child(el().h(1.0).grow(1.0).fill(theme::border()));
    let mut out = vec![line];
    if !open {
        return out;
    }
    let mut people = col().w_full().gap(8.0).child(toggle(
        "button-people",
        "Restrict to specific users",
        "Only certain users can click the button",
        ui.restricted,
        |s| s.builder.button.restricted = !s.builder.button.restricted,
    ));
    if ui.restricted {
        let change =
            |s: &mut State, people: Vec<String>, _: &mut Tx| s.builder.button.people = people;
        let open = move |s: &mut State, tx: &mut Tx| {
            let want = pick::Want {
                kind: "user_id".into(),
                vars: super::form::known(s),
                chosen: s.builder.button.people.clone(),
                ..pick::Want::default()
            };
            pick::open_many(s, "button-users", want, change, tx);
        };
        let field = pick::many(
            s,
            ("button-users", "Select users"),
            "user_id",
            &ui.people,
            false,
            change,
        )
        .on_press(open);
        people = people.child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(el().grow(1.0).w(0.0).child(field))
                .child(super::form::insert_button("button-users", open)),
        );
    }
    out.push(people);
    let mut expires = col().w_full().gap(8.0).child(toggle(
        "button-expires",
        "Expires",
        "Disable button on a certain date",
        ui.expires,
        |s| s.builder.button.expires = !s.builder.button.expires,
    ));
    if ui.expires {
        expires = expires
            .child(
                settings::option(
                    "button-relative",
                    "Days after a certain date",
                    "",
                    !ui.fixed,
                    true,
                )
                .on_press(|s: &mut State| s.builder.button.fixed = false),
            )
            .children((!ui.fixed).then(|| relative(s)))
            .child(
                settings::option("button-fixed", "On a certain date", "", ui.fixed, true)
                    .on_press(|s: &mut State| s.builder.button.fixed = true),
            )
            .children(ui.fixed.then(|| {
                let set = |s: &mut State, value: Value| {
                    s.builder.button.until = super::form::as_words(&value);
                };
                let insert = |s: &mut State, tx: &mut Tx| choose_time(s, "button-until", tx);
                let field = super::form::day_field(
                    s,
                    "button-until",
                    (&ui.until, "timestamp"),
                    false,
                    set,
                    insert,
                );
                el().w_full().pl(24.0).child(field)
            }));
    }
    out.push(expires);
    out
}

/// Offers the times that the steps before this one know.
fn choose_time(s: &mut State, key: &'static str, tx: &mut Tx) {
    let from = key == "button-from";
    let button = &s.builder.button;
    let now = if from { &button.from } else { &button.until };
    let want = pick::Want {
        kind: "timestamp".into(),
        chosen: vec![now.clone()],
        vars: super::form::known(s),
        ..pick::Want::default()
    };
    let then = move |s: &mut State, id: String, _: &mut Tx| {
        let button = &mut s.builder.button;
        let time = if from {
            &mut button.from
        } else {
            &mut button.until
        };
        *time = id;
    };
    pick::open(s, key, want, Rc::new(then), tx);
}

/// How many days after which time the button stops working.
fn relative(s: &State) -> El {
    let ui = &s.builder.button;
    let days = row()
        .w(78.0)
        .h(36.0)
        .px(12.0)
        .gap(4.0)
        .center_y()
        .radius(8.0)
        .border(1.0, theme::input_edge())
        .focus_within_ring(1.0, -1.0, theme::link())
        .child(ui::glow("button-days"))
        .child(
            rune::text_input(&ui.days, theme::BODY)
                .key("button-days")
                .label("Days")
                .single_line()
                .no_focus_ring()
                .color(theme::text())
                .grow(1.0)
                .shrink()
                .h(34.0)
                .align_y(Align::Center)
                .on_edit_opt(|s: &mut State| Some(&mut s.builder.button.days)),
        )
        .child(text("Days").font(theme::BODY).color(theme::muted()));
    let from = pick::field(
        s,
        "button-from",
        "timestamp",
        &ui.from,
        "Choose a time",
        false,
    )
    .on_press(|s: &mut State, tx: &mut Tx| choose_time(s, "button-from", tx));
    row()
        .w_full()
        .pl(24.0)
        .gap(8.0)
        .center_y()
        .child(days)
        .child(text("after").font(theme::BODY).color(theme::body()))
        .child(el().grow(1.0).w(0.0).child(from))
}

pub fn view(s: &State) -> El {
    let ui = &s.builder.button;
    let step = &s.builder.step.step;
    let label_wrong = label_wrong(s);
    let label = question::counted(
        s,
        "button-label".into(),
        ("Button label", "Continue"),
        &ui.label,
        LONGEST,
        label_wrong.is_some(),
        |s| Some(&mut s.builder.button.label),
    );
    let color = ui::select("button-color", "").on_press(|s: &mut State, tx: &mut Tx| {
        let now = s.builder.button.style.clone();
        let rows = STYLES.iter().map(|(name, style)| {
            let item = Item::plain(*name, move |s, _| {
                s.builder.button.style = (*style).to_owned()
            });
            item.checked(now == *style).into()
        });
        let rows = rows.collect();
        menu(s, rows, "button-color", 160.0, tx);
    });
    let color = el()
        .w_full()
        .child(color.label("Color"))
        .child(
            sample(&ui.style)
                .inert()
                .pin(Some(12.0), Some(6.0), None, None),
        );
    let first = row()
        .w_full()
        .gap(8.0)
        .items_start()
        .child(el().grow(1.0).w(0.0).child(titled(
            "Button label",
            false,
            label_wrong.as_deref(),
            label,
        )))
        .child(el().w(84.0).child(titled("Color", false, None, color)));
    // No branch comes after a step inside a branch or a loop.
    let behaviours = [
        (Does::Go, "Continue or branch workflow"),
        (Does::Run, "Run another workflow"),
        (Does::Link, "Open link"),
    ];
    let named = behaviours.iter().find(|(does, _)| *does == ui.does);
    let behaviour = ui::select("button-does", named.map_or("", |(_, name)| name)).on_press(
        move |s: &mut State, tx: &mut Tx| {
            let now = s.builder.button.does;
            let rows = behaviours.iter().map(|(does, name)| {
                let does = *does;
                let item = Item::plain(*name, move |s, _| s.builder.button.does = does);
                item.checked(now == does).into()
            });
            let rows = rows.collect();
            menu(s, rows, "button-does", 464.0, tx);
        },
    );
    let mut body = vec![first];
    if ui.does == Does::Run {
        // The button has the name of the workflow.
        body.clear();
        body.push(titled("Behavior", false, None, behaviour));
        body.push(workflow_field(s));
    } else if ui.does == Does::Link {
        let url = ui::labeled_field("button-url", "", "https://", &ui.url, |s| {
            Some(&mut s.builder.button.url)
        });
        body.push(titled("Behavior", false, None, behaviour));
        body.push(titled("Link", false, url_wrong(ui), url));
    } else {
        let about =
            "Moves the workflow forward—each button, up to five, can route to a different branch.";
        body.push(
            col()
                .w_full()
                .gap(6.0)
                .child(titled("Behavior", false, None, behaviour))
                .child(quiet(about, theme::muted())),
        );
        let mut others = step.buttons().enumerate();
        let more = others.any(|(at, one)| Some(at) != ui.at && goes_on(one));
        if more {
            body.push(toggle(
                "button-once",
                "Mutually Exclusive",
                "Continue buttons are single click, and when one is clicked, all continue buttons disappear",
                ui.once,
                |s| s.builder.button.once = !s.builder.button.once,
            ));
        }
        if !(more && ui.once) {
            body.push(toggle(
                "button-single",
                "Single-click",
                "Button can only be clicked once",
                !ui.again,
                |s| s.builder.button.again = !s.builder.button.again,
            ));
        }
        body.extend(advanced(s));
    }
    let mut top = None;
    let words = "This is a preview of how your button looks in a message!";
    let blocks = json!([
        {"type": "rich_text", "elements": [{"type": "rich_text_section", "elements": [{"type": "text", "text": words}]}]},
        {"type": "actions", "block_id": "preview", "elements": [write(ui)]}
    ]);
    if let Some(flow) = &s.builder.flow {
        let preview = el()
            .w_full()
            .px(20.0)
            .py(14.0)
            .fill(theme::canvas())
            .border_sides([1.0, 0.0, 1.0, 0.0], theme::border())
            .inert()
            .child(page::message(s, flow, &blocks));
        top = Some(preview);
    }
    let ready = is_ready(s);
    let count = step.buttons().count() + usize::from(ui.at.is_none());
    let more = ui::button("another-button", "Add Another Button", Look::Plain);
    let ok = ui::button("builder-ok", "Done", Look::Primary);
    frame(
        s,
        Frame {
            title: if ui.at.is_some() {
                "Edit button"
            } else {
                "Add button"
            },
            about: None,
            top,
            back: Some(Rc::new(|s: &mut State, tx: &mut Tx| {
                show(s, Window::Step, tx)
            })),
            inner: true,
            body,
            foot: vec![
                if count < MOST && ready {
                    more.on_press(another)
                } else {
                    ui::off(more).border(0.0, theme::CLEAR)
                },
                spacer(),
                if ready {
                    ok.default_button().on_press(done)
                } else {
                    ui::off_button("builder-ok", "Done")
                },
            ],
        },
    )
}
