//! The window for a button under a message of the workflow.

use std::rc::Rc;

use rune::{Align, El, Side, TextEdit, Tx, col, el, row, spacer, text};
use serde_json::{Value, json};

use super::form::{items, set_items};
use super::{Frame, REQUIRED, Window, frame, fresh_id, page, question, quiet, show, titled};
use crate::menus::{self, Item};
use crate::state::State;
use crate::theme;
use crate::ui::{self, Look};

/// The most buttons that a message can have.
pub const MOST: usize = 5;
const LONGEST: usize = 30;
const SETTINGS: &str = "interactivity_configuration";

#[derive(Default)]
pub struct Ui {
    at: Option<usize>,
    /// Slack's name for it.
    action: String,
    label: TextEdit,
    style: String,
    /// Whether it opens a link and does not go on with the workflow.
    link: bool,
    url: TextEdit,
    /// Whether people can press it more than once.
    again: bool,
    /// Whether all buttons go away after the first press on one.
    once: bool,
    tried: bool,
    pub first: Value,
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
    s.builder.button = Ui {
        at,
        label: TextEdit::new(word(known.map(|known| &known["text"]["text"]), "Continue")),
        style: word(
            known.map(|known| &known["style"]),
            if known.is_some() { "" } else { "primary" },
        ),
        link: known.is_some_and(|known| known["url"].is_string()),
        url: TextEdit::new(word(known.map(|known| &known["url"]), "")),
        again: settings[&action]["is_button_multi_click"] == true,
        once: others.any(|(_, one)| one["is_mutually_exclusive"] == true),
        action,
        ..Ui::default()
    };
    show(s, Window::Button, tx);
    s.builder.button.first = now(s);
    tx.focus_when_shown("button-label", false);
}

/// The button as Slack keeps it.
fn write(ui: &Ui) -> Value {
    let mut out = json!({"type": "button", "action_id": ui.action, "value": "button",
        "text": {"type": "plain_text", "text": ui.label.text.trim(), "emoji": true}});
    if !ui.style.is_empty() {
        out["style"] = ui.style.as_str().into();
    }
    if ui.link {
        out["url"] = ui.url.text.trim().into();
    }
    out
}

/// What the window holds, to see whether the user changed it.
pub fn now(s: &State) -> Value {
    let ui = &s.builder.button;
    json!([write(ui), ui.link, ui.again, ui.once])
}

fn label_wrong(ui: &Ui) -> Option<String> {
    let count = ui.label.text.trim().chars().count();
    if count == 0 {
        return ui.tried.then(|| REQUIRED.to_owned());
    }
    (count > LONGEST).then(|| format!("A button can have at most {LONGEST} characters."))
}

fn url_wrong(ui: &Ui) -> Option<&'static str> {
    if !ui.link || !ui.tried {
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

fn keep(s: &mut State) -> bool {
    s.builder.button.tried = true;
    let ui = &s.builder.button;
    if label_wrong(ui).is_some() || url_wrong(ui).is_some() {
        return false;
    }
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
    for one in all.iter().filter(|one| one["url"].is_null()) {
        let id = one["action_id"].as_str().unwrap_or_default();
        settings[id]["is_mutually_exclusive"] = once.into();
        let again = if id == action {
            again
        } else {
            !once && settings[id]["is_button_multi_click"] == true
        };
        settings[id]["is_button_multi_click"] = again.into();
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

pub fn view(s: &State) -> El {
    let ui = &s.builder.button;
    let step = &s.builder.step.step;
    let label_wrong = label_wrong(ui);
    let label = question::counted(
        "button-label".into(),
        "Button label",
        "Continue",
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
    let behaviours = [("Continue or branch workflow", false), ("Open link", true)];
    let behaviour = ui::select("button-does", behaviours[usize::from(ui.link)].0).on_press(
        move |s: &mut State, tx: &mut Tx| {
            let now = s.builder.button.link;
            let rows = behaviours.iter().map(|(name, link)| {
                let link = *link;
                let item = Item::plain(*name, move |s, _| s.builder.button.link = link);
                item.checked(now == link).into()
            });
            let rows = rows.collect();
            menu(s, rows, "button-does", 464.0, tx);
        },
    );
    let mut body = vec![first];
    if ui.link {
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
        let more = others.any(|(at, one)| Some(at) != ui.at && one["url"].is_null());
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
    }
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
            .radius(8.0)
            .fill(theme::canvas())
            .border(1.0, theme::border())
            .inert()
            .child(page::message(s, flow, &blocks));
        body.insert(0, preview);
    }
    let ready = label_wrong.is_none() && url_wrong(ui).is_none();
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
            back: Some(Rc::new(|s: &mut State, tx: &mut Tx| {
                show(s, Window::Step, tx)
            })),
            inner: true,
            body,
            foot: vec![
                if count < MOST {
                    more.on_press(another)
                } else {
                    ui::off(more)
                },
                spacer(),
                if ready {
                    ok.default_button().on_press(done)
                } else {
                    ui::off(ok)
                },
            ],
        },
    )
}
