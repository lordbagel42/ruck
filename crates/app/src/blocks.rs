//! What apps let the user do: the buttons, lists and fields of Block Kit, the windows that apps
//! open, and their shortcuts and workflows.

use std::rc::Rc;

use ruck_slack::body::{self as content, Block, Body, Control};
use ruck_slack::engine::Event;
use ruck_slack::model::{AppAction, Message, View};
use ruck_slack::{Id, Ts};
use rune::{
    Align, Cursor, Cx, El, Key, KeyEvent, Side, TextEdit, Tx, auto_grow, col, el, row, text,
    text_input,
};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Value, json};

use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::messages::body::{self, Paint, run};
use crate::overlay::{self, Confirm, Overlay, Run};
use crate::state::State;
use crate::switcher::{self, Target};
use crate::ui::{self, Look};
use crate::{settings, theme, times, workflows};

pub mod files;
pub mod shortcuts;

pub use files::view as files_view;

/// The ID of a window that only shows how a form looks starts with this.
pub const PREVIEW: &str = "preview-";

/// How many seconds an app has to answer with a window. Later ones are for nobody.
const PATIENCE: f64 = 30.0;
const SHOWN: usize = 50;

/// What a control is in.
#[derive(Clone, Copy)]
pub enum Host<'a> {
    Message(&'a Id, &'a Message),
    View(&'a View),
}

/// The same for the handlers, which outlive the drawing.
#[derive(Clone)]
enum Owner {
    Message {
        channel: Id,
        ts: Ts,
        thread: Option<Ts>,
        bot: String,
        hidden: bool,
    },
    View {
        id: String,
        bot: String,
    },
}

impl Owner {
    fn new(host: Host) -> Self {
        match host {
            Host::Message(channel, message) => Self::Message {
                channel: channel.clone(),
                ts: message.ts,
                thread: message.thread_ts,
                bot: message.bot_id.as_deref().unwrap_or_default().to_owned(),
                hidden: message.ephemeral,
            },
            Host::View(view) => Self::View {
                id: view.id.clone(),
                bot: view.bot_id.clone(),
            },
        }
    }

    fn key(&self, control: &Control) -> String {
        let (block, action) = (&control.block, control.action());
        match self {
            Self::Message { channel, ts, .. } => format!("app/{channel}/{ts}/{block}/{action}"),
            Self::View { id, .. } => format!("app/{id}/{block}/{action}"),
        }
    }

    fn bot(&self) -> &str {
        match self {
            Self::Message { bot, .. } | Self::View { bot, .. } => bot,
        }
    }

    /// What an older app hears about its button or list in an attachment.
    fn legacy(&self, legacy: &Value, action: &Value) -> Value {
        let mut done = legacy["action"].clone();
        if done["type"] == "select" {
            let chosen = [
                &action["selected_option"]["value"],
                &action["selected_user"],
                &action["selected_channel"],
                &action["selected_conversation"],
            ];
            let chosen = chosen.into_iter().find(|value| value.is_string());
            done["selected_options"] = json!([{ "value": chosen }]);
        }
        let on = self.container();
        json!({
            "actions": [done], "attachment_id": legacy["attachment_id"],
            "callback_id": legacy["callback_id"], "channel_id": on["channel_id"],
            "message_ts": on["message_ts"], "thread_ts": on["thread_ts"],
            "is_ephemeral": on["is_ephemeral"], "prompt_app_install": false,
        })
    }

    /// How Slack names it.
    fn container(&self) -> Value {
        match self {
            Self::Message {
                channel,
                ts,
                thread,
                hidden,
                ..
            } => {
                let mut out = json!({
                    "type": "message", "message_ts": ts.to_string(), "channel_id": channel.as_str(), "is_ephemeral": hidden,
                });
                if let Some(thread) = thread {
                    out["thread_ts"] = thread.to_string().into();
                }
                out
            }
            Self::View { id, .. } => json!({"type": "view", "view_id": id}),
        }
    }

    fn body(&self, s: &State) -> Body {
        match self {
            Self::Message { channel, ts, .. } => {
                let store = s.store();
                let message = store.message(channel, *ts);
                message.map(|message| message.body.clone())
            }
            Self::View { id, .. } => s.blocks.known.get(id).map(|view| view.body.clone()),
        }
        .unwrap_or_default()
    }
}

/// The list that hangs on a control.
struct List {
    owner: Owner,
    control: Control,
    query: TextEdit,
    at: usize,
    /// What the app found, for a list that it fills in.
    found: Vec<Value>,
    loads: bool,
}

#[derive(Default)]
pub struct Ui {
    /// What the user chose, by the key of the control.
    values: FxHashMap<String, Value>,
    edits: FxHashMap<String, TextEdit>,
    /// What is wrong with a field, by its window and block.
    errors: FxHashMap<(String, String), String>,
    /// The files of the fields that take some, by the key of the control.
    files: FxHashMap<String, Vec<files::Held>>,
    file_errors: FxHashMap<String, String>,
    ask: Option<files::Ask>,
    busy: FxHashSet<String>,
    /// The tokens of the user's last actions and when they end.
    tokens: Vec<(String, f64)>,
    /// The windows that are open, the last one on top.
    open: Vec<String>,
    /// Every window and home that Slack sent.
    known: FxHashMap<String, View>,
    list: Option<List>,
    shortcuts: shortcuts::Ui,
    /// Grows on every change, so that a drawn message notices.
    pub version: u64,
}

// ---- values ----

/// What a control holds before the user touches it, as Slack writes it.
fn initial(control: &Control) -> Value {
    let mut out = json!({"type": control.kind()});
    let names = [
        ("initial_option", "selected_option"),
        ("initial_options", "selected_options"),
        ("initial_user", "selected_user"),
        ("initial_users", "selected_users"),
        ("initial_conversation", "selected_conversation"),
        ("initial_conversations", "selected_conversations"),
        ("initial_channel", "selected_channel"),
        ("initial_channels", "selected_channels"),
        ("initial_date", "selected_date"),
        ("initial_time", "selected_time"),
        ("initial_date_time", "selected_date_time"),
        ("initial_value", "value"),
    ];
    for (from, to) in names {
        if !control.json[from].is_null() {
            out[to] = control.json[from].clone();
        }
    }
    out
}

fn is_text(kind: &str) -> bool {
    kind.ends_with("_input") && kind != "file_input"
}

fn value(s: &State, owner: &Owner, control: &Control) -> Value {
    let key = owner.key(control);
    if is_text(control.kind()) {
        let mut out = initial(control);
        if let Some(edit) = s.blocks.edits.get(&key) {
            out["value"] = match edit.text.trim() {
                "" => Value::Null,
                _ => edit.text.as_str().into(),
            };
        }
        if control.kind() == "rich_text_input" {
            let words = out["value"].take();
            let words = content::mrkdwn(words.as_str().unwrap_or_default());
            out["rich_text_value"] = content::to_blocks(&words)[0].clone();
        }
        return out;
    }
    if control.kind() == "file_input" {
        return files::value(s, &key);
    }
    let known = s.blocks.values.get(&key).cloned();
    known.unwrap_or_else(|| initial(control))
}

fn controls(content: &Body) -> impl Iterator<Item = &Control> {
    content.iter().flat_map(|block| match block {
        Block::Controls(controls) => controls.iter().collect::<Vec<_>>(),
        Block::Aside { control, .. } | Block::Input { control, .. } => vec![control],
        _ => Vec::new(),
    })
}

/// Everything that the user filled in, by block and action.
fn values(s: &State, owner: &Owner) -> Value {
    let mut out = json!({});
    for control in controls(&owner.body(s)) {
        if !matches!(control.kind(), "button" | "workflow_button" | "overflow") {
            out[&control.block][control.action()] = value(s, owner, control);
        }
    }
    json!({ "values": out })
}

fn is_empty(value: &Value) -> bool {
    let fields = value.as_object().into_iter().flatten();
    fields
        .filter(|(name, _)| *name != "type")
        .all(|(_, value)| match value {
            Value::Null => true,
            Value::Array(all) => all.is_empty(),
            Value::String(text) => text.is_empty(),
            _ => false,
        })
}

// ---- actions ----

fn token(s: &mut State, tx: &Tx) -> String {
    let now = tx.clock();
    s.blocks.tokens.retain(|(_, until)| *until > now);
    let mut number = tx.unix_ms();
    let token = loop {
        let token = format!("web-{number}");
        if s.blocks.tokens.iter().all(|(known, _)| *known != token) {
            break token;
        }
        number += 1;
    };
    s.blocks.tokens.push((token.clone(), now + PATIENCE));
    token
}

/// A token for a slash command, so that the window it opens finds the user.
pub fn command_token(s: &mut State, tx: &Tx) -> String {
    token(s, tx)
}

/// Tells the app what the user did.
fn send(s: &mut State, owner: &Owner, control: &Control, mut action: Value, tx: &mut Tx) {
    if control.quiet || control.action().is_empty() {
        return;
    }
    action["action_id"] = control.action().into();
    action["block_id"] = control.block.as_str().into();
    action["type"] = control.kind().into();
    let key = owner.key(control);
    s.blocks.busy.insert(key.clone());
    s.blocks.version += 1;
    let team = s.store().team.workspace().to_string();
    let mut params = vec![
        ("service_id", owner.bot().to_owned()),
        ("client_token", token(s, tx)),
    ];
    let legacy = &control.json["legacy"];
    let method = if legacy.is_object() {
        params.push(("payload", owner.legacy(legacy, &action).to_string()));
        "chat.attachmentAction"
    } else {
        params.push(("service_team_id", team));
        params.push(("actions", json!([action]).to_string()));
        params.push(("container", owner.container().to_string()));
        params.push(("state", values(s, owner).to_string()));
        "blocks.actions"
    };
    s.ask(method, params, move |s, result, tx| {
        s.blocks.busy.remove(&key);
        s.blocks.version += 1;
        if let Err(error) = result {
            s.toast(format!("The app did not answer: {error}"), tx);
        }
    });
}

/// Asks first, where the app wants that.
fn after_confirm(s: &mut State, control: &Control, tx: &mut Tx, then: Run) {
    let ask = &control.json["confirm"];
    if !ask.is_object() {
        return then(s, tx);
    }
    let or = |key: &str, other: &str| {
        let label = content::label(&ask[key]);
        if label.is_empty() {
            other.to_owned()
        } else {
            label
        }
    };
    let confirm = Confirm {
        title: or("title", "Are you sure?"),
        text: content::plain_text(&[Block::Text(content::text_object(&ask["text"]))], |item| {
            body::name(s, item)
        }),
        ok: or("confirm", "Yes"),
        danger: ask["style"] == "danger",
        run: then,
    };
    let cancel = or("deny", "No");
    tx.instant();
    overlay::push(s, Overlay::Ask(confirm, cancel));
}

/// Keeps a choice and tells the app.
fn choose(s: &mut State, owner: &Owner, control: &Control, chosen: Value, tx: &mut Tx) {
    let run = {
        let (owner, control) = (owner.clone(), control.clone());
        Rc::new(move |s: &mut State, tx: &mut Tx| {
            let key = owner.key(&control);
            let mut value = json!({"type": control.kind()});
            for (name, part) in chosen.as_object().into_iter().flatten() {
                value[name] = part.clone();
            }
            s.blocks.values.insert(key, value.clone());
            s.blocks.version += 1;
            if let Owner::View { id, .. } = &owner {
                let field = (id.clone(), control.block.clone());
                s.blocks.errors.remove(&field);
            }
            send(s, &owner, &control, value, tx);
        })
    };
    after_confirm(s, control, tx, run);
}

/// Runs a shortcut of an app, on a message or on nothing.
pub fn run_action(s: &mut State, action: &AppAction, on: Option<(Id, Ts)>, tx: &mut Tx) {
    shortcuts::used(s, &action.id);
    let channel = on.as_ref().map(|(channel, _)| channel.clone());
    let channel = channel.or_else(|| s.shared.open.borrow().channel.clone());
    let mut context = json!({});
    if let Some(channel) = channel {
        context["channel_id"] = channel.as_str().into();
    }
    if let Some((_, ts)) = on {
        context["message_ts"] = ts.to_string().into();
    }
    let team = s.store().team.workspace().to_string();
    let params = vec![
        ("action_id", action.id.clone()),
        ("app_id", action.app_id.clone()),
        ("team_id", team),
        ("context", context.to_string()),
        ("client_token", token(s, tx)),
    ];
    let name = action.app_name.clone();
    s.ask("apps.actions.v2.execute", params, move |s, result, tx| {
        if let Err(error) = result {
            s.toast(format!("{name} did not answer: {error}"), tx);
        }
    });
}

/// The lines of a menu with the shortcuts of apps.
pub fn action_rows(s: &State, on: &Option<(Id, Ts)>) -> Vec<Row> {
    let actions = shortcuts::ordered(s, on.is_some()).into_iter();
    actions
        .map(|run| {
            let (name, app, on) = (run.name.clone(), run.app_name.clone(), on.clone());
            let picture = run.icon.clone();
            let item = Item::plain(name, move |s, tx| run_action(s, &run, on.clone(), tx));
            item.app(&picture).detail(app).into()
        })
        .collect()
}

// ---- windows ----

/// Slack sent a window or a home.
pub fn landed(s: &mut State, event: &Event, tx: &mut Tx) {
    let Event::View {
        token,
        over,
        id,
        view,
    } = event
    else {
        return;
    };
    let now = tx.clock();
    let mine = token.as_ref().is_some_and(|token| {
        let mut tokens = s.blocks.tokens.iter();
        tokens.any(|(known, until)| known == token && *until > now)
    });
    match view {
        Some(view) => show(s, (**view).clone(), over.as_deref(), mine, tx),
        None if mine || s.blocks.known.contains_key(id) => {
            let over = over.clone();
            load(s, id, move |s, view, tx| {
                show(s, view, over.as_deref(), mine, tx);
            });
        }
        None => {}
    }
}

fn load(s: &mut State, id: &str, then: impl FnOnce(&mut State, View, &mut Tx) + 'static) {
    let params = vec![("view_id", id.to_owned())];
    s.ask("views.get", params, move |s, result, tx| {
        let view = result
            .ok()
            .and_then(|found| View::from_json(&found["view"]));
        if let Some(view) = view {
            then(s, view, tx);
        }
    });
}

fn show(s: &mut State, view: View, over: Option<&str>, mine: bool, tx: &mut Tx) {
    s.blocks.version += 1;
    let (id, window) = (view.id.clone(), view.kind == "modal");
    s.blocks.known.insert(id.clone(), view);
    if !mine || !window || s.blocks.open.contains(&id) {
        return;
    }
    // The next form of a workflow can come before the answer about the one that the user sent.
    let sent = |id: &String| s.blocks.busy.contains(id);
    if over.is_none() && s.blocks.open.last().is_some_and(sent) {
        for id in std::mem::take(&mut s.blocks.open) {
            forget(s, &id);
        }
        s.blocks.open.push(id);
        return;
    }
    // A window from an old action must not cover the one that the user works in.
    let top = s.blocks.open.last().map(String::as_str);
    if top.is_some() && top != over {
        return;
    }
    if top.is_none() {
        overlay::push(s, Overlay::App);
    }
    tx.instant();
    s.blocks.open.push(id);
}

fn forget(s: &mut State, id: &str) {
    let start = format!("app/{id}/");
    let ui = &mut s.blocks;
    ui.known.remove(id);
    ui.values.retain(|key, _| !key.starts_with(&start));
    ui.edits.retain(|key, _| !key.starts_with(&start));
    ui.files.retain(|key, _| !key.starts_with(&start));
    ui.file_errors.retain(|key, _| !key.starts_with(&start));
    ui.errors.retain(|(view, _), _| view != id);
}

/// Closes every window of the app.
fn close_all(s: &mut State, tx: &mut Tx) {
    for id in std::mem::take(&mut s.blocks.open) {
        forget(s, &id);
    }
    overlay::close(s, tx);
}

fn close_top(s: &mut State, tx: &mut Tx) {
    if let Some(id) = s.blocks.open.pop() {
        forget(s, &id);
    }
    if s.blocks.open.is_empty() {
        overlay::close(s, tx);
    }
}

/// The user closes the window on top.
fn close(s: &mut State, tx: &mut Tx) {
    let top = s.blocks.open.last();
    let Some(view) = top.and_then(|id| s.blocks.known.get(id)).cloned() else {
        return close_all(s, tx);
    };
    if view.tell_close {
        let params = vec![
            ("view_id", view.id.clone()),
            ("root_view_id", view.root.clone()),
            ("client_token", token(s, tx)),
        ];
        s.ask("views.close", params, |_, _, _| {});
    }
    if view.clears {
        close_all(s, tx);
    } else {
        close_top(s, tx);
    }
}

/// The keys of the controls that the user fills in, in the window on top.
#[cfg(test)]
pub fn control_keys(s: &State) -> Vec<String> {
    let top = s.blocks.open.last();
    let Some(view) = top.and_then(|id| s.blocks.known.get(id)) else {
        return Vec::new();
    };
    let owner = Owner::new(Host::View(view));
    let keys = view.body.iter().filter_map(|block| match block {
        Block::Input { control, .. } => Some(owner.key(control)),
        _ => None,
    });
    keys.collect()
}

#[cfg(test)]
pub fn first_control(s: &State) -> Option<String> {
    control_keys(s).into_iter().next()
}

fn submit(s: &mut State, tx: &mut Tx) {
    let top = s.blocks.open.last();
    let Some(view) = top.and_then(|id| s.blocks.known.get(id)).cloned() else {
        return;
    };
    if s.blocks.busy.contains(&view.id) || files::is_busy(s, &view.id) {
        return;
    }
    let owner = Owner::new(Host::View(&view));
    s.blocks.errors.retain(|(id, _), _| *id != view.id);
    for block in &view.body {
        if let Block::Input {
            optional: false,
            control,
            ..
        } = block
            && is_empty(&value(s, &owner, control))
        {
            s.blocks.errors.insert(
                (view.id.clone(), control.block.clone()),
                "Please complete this required field.".into(),
            );
        }
    }
    if s.blocks.errors.keys().any(|(id, _)| *id == view.id) {
        return;
    }
    s.blocks.busy.insert(view.id.clone());
    let params = vec![
        ("client_token", token(s, tx)),
        ("view_id", view.id.clone()),
        ("state", values(s, &owner).to_string()),
    ];
    s.ask("views.submit", params, move |s, result, tx| {
        s.blocks.busy.remove(&view.id);
        // The user closed it before the answer came.
        if s.blocks.open.last() != Some(&view.id) {
            return;
        }
        match result {
            Ok(answer) => submitted(s, &view, &answer, tx),
            Err(error) => s.toast(format!("The app did not answer: {error}"), tx),
        }
    });
}

fn wrong(s: &mut State, view: &str, errors: &Value) {
    for (block, error) in errors.as_object().into_iter().flatten() {
        let error = error.as_str().unwrap_or("This is not right.").to_owned();
        s.blocks
            .errors
            .insert((view.to_owned(), block.clone()), error);
    }
}

fn submitted(s: &mut State, view: &View, answer: &Value, tx: &mut Tx) {
    let next = View::from_json(&answer["view"]);
    if answer["errors"].is_object() {
        return wrong(s, &view.id, &answer["errors"]);
    }
    match (answer["response_action"].as_str(), next) {
        (Some("clear"), _) => close_all(s, tx),
        (Some("update"), Some(next)) => {
            s.blocks.open.pop();
            s.blocks.open.push(next.id.clone());
            if next.id != view.id {
                forget(s, &view.id);
            }
            s.blocks.known.insert(next.id.clone(), next);
        }
        (Some("push"), Some(next)) => {
            s.blocks.open.push(next.id.clone());
            s.blocks.known.insert(next.id.clone(), next);
        }
        _ => close_top(s, tx),
    }
}

pub fn window(s: &State, cx: &mut Cx<State>) -> El {
    let top = s.blocks.open.last();
    let Some(view) = top.and_then(|id| s.blocks.known.get(id)) else {
        return el();
    };
    let _ = cx;
    let busy = s.blocks.busy.contains(&view.id);
    let waits = files::is_busy(s, &view.id);
    let mut buttons = vec![
        ui::button(
            "app-close",
            view.close.as_deref().unwrap_or("Cancel"),
            Look::Plain,
        )
        .on_press(close),
    ];
    if let Some(label) = &view.submit {
        let label = if busy { "Sending…" } else { label };
        let button = ui::button("app-submit", label, Look::Primary).default_button();
        buttons.push(if busy || waits {
            button.disabled(true).opacity(0.5)
        } else {
            button.on_press(submit)
        });
    }
    let title = if view.title.is_empty() {
        "App"
    } else {
        &view.title
    };
    ui::modal(
        "app-window",
        title,
        520.0,
        vec![col().w_full().gap(12.0).children(content(s, view))],
        buttons,
        close,
    )
}

fn content(s: &State, view: &View) -> Vec<El> {
    let paint = Paint {
        host: Some(Host::View(view)),
        jumbo: false,
        ..Paint::default()
    };
    body::draw(s, &view.body, paint)
}

/// Asks for the home of the app that a conversation is with.
pub fn load_home(s: &mut State, channel: &Id, then: impl FnOnce(&mut State, String) + 'static) {
    let params = vec![
        ("channel", channel.to_string()),
        ("return_app_home", "true".to_owned()),
    ];
    s.ask("conversations.info", params, move |s, result, _| {
        let Ok(found) = result else { return };
        let id = found["home_view_id"].as_str();
        let id = id.or(found["channel"]["home_view_id"].as_str());
        let on = found["home_tab_enabled"] == true || found["channel"]["home_tab_enabled"] == true;
        if let Some(id) = id.filter(|_| on) {
            let id = id.to_owned();
            load(s, &id.clone(), |s, view, tx| show(s, view, None, false, tx));
            then(s, id);
        }
    });
}

/// Tells the app that the user looks at one of its tabs, so that it can fill in its home.
pub fn looked(s: &mut State, channel: &Id, tab: &str) {
    let params = vec![
        ("id", channel.to_string()),
        ("type", tab.to_owned()),
        ("service_team_id", s.store().team.workspace().to_string()),
    ];
    s.ask("apps.home.dispatchOpenEvent", params, |_, _, _| {});
}

pub fn home(s: &State, id: &str) -> El {
    match s.blocks.known.get(id) {
        Some(view) => col()
            .w_full()
            .max_w(760.0)
            .self_center()
            .px(20.0)
            .py(16.0)
            .children(content(s, view)),
        None => ui::loading("Loading the app"),
    }
}

// ---- controls ----

fn frame(key: String, label: &str, large: bool) -> El {
    row()
        .key(key)
        .role("combobox")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .min_h(if large { 36.0 } else { 28.0 })
        .px(if large { 12.0 } else { 9.0 })
        .gap(6.0)
        .center_y()
        .radius(8.0)
        .fill(theme::bg())
        .border(1.0, theme::input_edge())
        .hover_fill(theme::raised())
}

/// Draws a control. `large` is for a field of a window, which takes the whole width.
pub fn control(s: &State, host: Option<Host>, control: &Control, large: bool) -> El {
    let Some(host) = host else {
        return button(s, None, control);
    };
    let owner = Rc::new(Owner::new(host));
    match control.kind() {
        "button" | "workflow_button" => button(s, Some(&owner), control),
        "overflow" => overflow(s, &owner, control),
        "datepicker" => date(s, &owner, control, large),
        "timepicker" | "datetimepicker" => clock(s, &owner, control, large),
        "checkboxes" | "radio_buttons" => marks(s, &owner, control),
        "file_input" => files::field(s, &owner, control),
        kind if is_text(kind) => field(s, &owner, control, ""),
        _ => select(s, &owner, control, large),
    }
}

fn button(s: &State, owner: Option<&Rc<Owner>>, control: &Control) -> El {
    let look = match control.json["style"].as_str() {
        Some("primary") => Look::Primary,
        Some("danger") => Look::Danger,
        _ => Look::Plain,
    };
    let key = owner.map_or_else(
        || format!("app/{}/{}", control.block, control.action()),
        |owner| owner.key(control),
    );
    let busy = s.blocks.busy.contains(&key);
    let label = control.label();
    let ink = match look {
        Look::Plain => theme::text(),
        Look::Primary | Look::Danger => theme::on_color(),
    };
    let out = ui::small_face(key, &label, look).px(8.0);
    let out = if busy {
        out.child(ui::spinner(14.0, ink))
    } else {
        out.child(body::line(s, &label, theme::LABEL_BOLD, ink))
    };
    let out = match control.url() {
        Some(url) => out.help(url.to_owned()),
        None => out,
    };
    if busy {
        return out;
    }
    let (owner, control) = (owner.cloned(), control.clone());
    out.on_press(move |s: &mut State, tx: &mut Tx| {
        let (owner, pressed) = (owner.clone(), control.clone());
        let run: Run = Rc::new(move |s, tx| {
            if let Some(url) = pressed.url() {
                let on = match owner.as_deref() {
                    Some(Owner::Message { channel, ts, .. }) => Some((channel.clone(), *ts)),
                    _ => None,
                };
                if !workflows::open_link(s, url, on, tx) {
                    s.open_url(url, tx);
                }
            }
            if let Some(owner) = &owner {
                let mut action = json!({});
                for part in ["text", "value", "style"] {
                    if !pressed.json[part].is_null() {
                        action[part] = pressed.json[part].clone();
                    }
                }
                send(s, owner, &pressed, action, tx);
            }
        });
        after_confirm(s, &control, tx, run);
    })
}

fn overflow(_: &State, owner: &Rc<Owner>, control: &Control) -> El {
    let key = owner.key(control);
    let (owner, control) = (owner.clone(), control.clone());
    ui::small_button(key.clone(), "", Look::Plain)
        .label("More options")
        .min_w(29.0)
        .w(29.0)
        .px(0.0)
        .radius(4.0)
        .child(Icon::Dots.el(16.0, theme::text()))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let options = control.json["options"].as_array().into_iter().flatten();
            let rows = options.map(|option| {
                let (owner, control, option) = (owner.clone(), control.clone(), option.clone());
                Item::plain(content::label(&option["text"]), move |s, tx| {
                    if let Some(url) = option["url"].as_str() {
                        s.open_url(url, tx);
                    }
                    let (owner, chosen) = (owner.clone(), option.clone());
                    let pressed = control.clone();
                    let run: Run = Rc::new(move |s, tx| {
                        let action = json!({"selected_option": chosen});
                        send(s, &owner, &pressed, action, tx);
                    });
                    after_confirm(s, &control, tx, run);
                })
                .into()
            });
            menus::show(s, rows.collect(), [0.0; 2], tx);
            menus::beside(s, key.clone(), Side::Bottom, Align::End);
        })
}

/// The words of what is chosen in a list.
fn chosen(s: &State, value: &Value) -> Vec<String> {
    let all = |many: &str, one: &str| -> Vec<Value> {
        let many = value[many].as_array().cloned().unwrap_or_default();
        let one = Some(value[one].clone()).filter(|one| !one.is_null());
        many.into_iter().chain(one).collect()
    };
    let id = |value: &Value| Id::new(value.as_str().unwrap_or_default());
    let mut out: Vec<String> = Vec::new();
    for option in all("selected_options", "selected_option") {
        out.push(content::label(&option["text"]));
    }
    for user in all("selected_users", "selected_user") {
        out.push(s.user_name(&id(&user)).to_string());
    }
    for place in all("selected_conversations", "selected_conversation") {
        out.push(ui::place_name(s, &id(&place)));
    }
    for place in all("selected_channels", "selected_channel") {
        out.push(ui::place_name(s, &id(&place)));
    }
    out
}

fn select(s: &State, owner: &Rc<Owner>, control: &Control, large: bool) -> El {
    let names = chosen(s, &value(s, owner, control));
    let hint = content::label(&control.json["placeholder"]);
    let font = if large { theme::BODY } else { theme::LABEL };
    let key = owner.key(control);
    let busy = s.blocks.busy.contains(&key);
    let mut out = frame(key.clone(), &hint, large);
    out = if large { out.w_full() } else { out.w(190.0) };
    out = if names.is_empty() {
        out.child(
            text(hint)
                .font(font)
                .color(theme::faint())
                .grow(1.0)
                .shrink()
                .truncate(),
        )
    } else if control.kind().starts_with("multi_") {
        out.child(
            row()
                .grow(1.0)
                .shrink()
                .flex_wrap()
                .gap(4.0)
                .py(4.0)
                .children(names.into_iter().map(|name| {
                    text(name)
                        .font(font)
                        .color(theme::text())
                        .px(6.0)
                        .radius(4.0)
                        .fill(theme::link_wash())
                })),
        )
    } else {
        out.child(
            text(names.join(", "))
                .font(font)
                .color(theme::text())
                .grow(1.0)
                .shrink()
                .truncate(),
        )
    };
    let (owner, control) = (owner.clone(), control.clone());
    out.child(Icon::Down.el(16.0, theme::text()))
        .opacity(if busy { 0.5 } else { 1.0 })
        .on_press(move |s: &mut State, tx: &mut Tx| {
            s.blocks.list = Some(List {
                owner: (*owner).clone(),
                control: control.clone(),
                query: TextEdit::default(),
                at: 0,
                found: Vec::new(),
                loads: false,
            });
            suggest(s);
            tx.instant();
            overlay::push(s, Overlay::AppList);
        })
}

fn date(s: &State, owner: &Rc<Owner>, control: &Control, large: bool) -> El {
    let value = value(s, owner, control);
    let day = value["selected_date"].as_str().and_then(read_day);
    let shown = day.map(|day| {
        let (year, month, day) = times::date(day);
        format!("{month:02}/{day:02}/{year}")
    });
    let key = owner.key(control);
    let (owner, picked) = (owner.clone(), control.clone());
    picker(control, &key, Icon::Calendar, shown, large)
        .w(if large { 220.0 } else { 217.5 })
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let start = day.unwrap_or_else(|| times::day_of(times::now()));
            let (owner, control) = (owner.clone(), picked.clone());
            let then = Rc::new(move |s: &mut State, day: i64, tx: &mut Tx| {
                let (year, month, day) = times::date(day);
                let date = format!("{year}-{month:02}-{day:02}");
                choose(s, &owner, &control, json!({"selected_date": date}), tx);
            });
            times::calendar(s, &key, start, then, tx);
        })
}

/// `2026-12-24` as a day counted from 1970.
pub fn read_day(date: &str) -> Option<i64> {
    let mut parts = date.splitn(3, '-');
    let year = parts.next()?.parse().ok()?;
    let month = parts
        .next()?
        .parse()
        .ok()
        .filter(|month| (1..=12).contains(month))?;
    Some(times::day(year, month, parts.next()?.parse().ok()?))
}

/// `09:30` as minutes since midnight.
fn read_minute(time: &str) -> Option<i64> {
    let (hour, minute) = time.split_once(':')?;
    Some(hour.parse::<i64>().ok()? * 60 + minute.parse::<i64>().ok()?)
}

fn clock(s: &State, owner: &Rc<Owner>, control: &Control, large: bool) -> El {
    let value = value(s, owner, control);
    let key = owner.key(control);
    let (owner, picked) = (owner.clone(), control.clone());
    if control.kind() == "datetimepicker" {
        let at = value["selected_date_time"].as_i64();
        let shown = at.map(|at| times::name(s, at));
        return picker(control, &key, Icon::Calendar, shown, large)
            .w(if large { 280.0 } else { 240.0 })
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let (owner, control) = (owner.clone(), picked.clone());
                let then = Rc::new(move |s: &mut State, at: i64, tx: &mut Tx| {
                    choose(s, &owner, &control, json!({"selected_date_time": at}), tx);
                });
                times::ask(s, "Choose a time", "Choose", then, tx);
            });
    }
    let minute = value["selected_time"].as_str().and_then(read_minute);
    let shown = minute.map(|minute| times::clock(s, minute));
    picker(control, &key, Icon::Clock, shown, large)
        .w(if large { 220.0 } else { 190.0 })
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let (owner, control) = (owner.clone(), picked.clone());
            let then = Rc::new(move |s: &mut State, minute: i64, tx: &mut Tx| {
                let time = format!("{:02}:{:02}", minute / 60, minute % 60);
                choose(s, &owner, &control, json!({"selected_time": time}), tx);
            });
            times::clocks(s, &key, minute.unwrap_or(9 * 60), then, tx);
        })
}

fn picker(control: &Control, key: &str, icon: Icon, shown: Option<String>, large: bool) -> El {
    let hint = content::label(&control.json["placeholder"]);
    let color = if shown.is_some() {
        theme::text()
    } else {
        theme::faint()
    };
    frame(key.to_owned(), &hint, large)
        .child(icon.el(14.0, theme::text()))
        .child(
            text(shown.unwrap_or(hint))
                .font(if large { theme::BODY } else { theme::LABEL })
                .color(color)
                .grow(1.0)
                .shrink()
                .truncate(),
        )
        .child(Icon::Down.el(16.0, theme::text()))
}

/// Boxes to check, or circles to pick one of.
fn marks(s: &State, owner: &Rc<Owner>, control: &Control) -> El {
    let radio = control.kind() == "radio_buttons";
    let now = value(s, owner, control);
    let known = now["selected_options"].as_array().cloned();
    let on: Vec<Value> = if radio {
        vec![now["selected_option"].clone()]
    } else {
        known.unwrap_or_default()
    };
    let key = owner.key(control);
    let paint = |color, style| Paint {
        color,
        style,
        jumbo: false,
        ..Paint::default()
    };
    let options = control.json["options"].as_array().into_iter().flatten();
    let rows = options.enumerate().map(|(at, option)| {
        let is_on = on.iter().any(|on| on["value"] == option["value"]);
        let words = content::text_object(&option["text"]);
        let note = content::text_object(&option["description"]);
        let mut label = col()
            .shrink()
            .child(run(s, &words, paint(theme::body(), theme::BODY)));
        if !note.is_empty() {
            label = label.child(run(s, &note, paint(theme::time(), theme::BODY)));
        }
        let (owner, control, option) = (owner.clone(), control.clone(), option.clone());
        let on = on.clone();
        row()
            .key(format!("{key}/{at}"))
            .role(if radio { "radio" } else { "checkbox" })
            .label(content::label(&option["text"]))
            .checked(is_on)
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .gap(if radio { 11.0 } else { 9.0 })
            .items_start()
            .child(el().h(22.5).center().child(if radio {
                settings::mark(is_on, true, true)
            } else {
                check(is_on)
            }))
            .child(label)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let chosen = if radio {
                    json!({"selected_option": option})
                } else {
                    let mut all = on.clone();
                    all.retain(|on| on["value"] != option["value"]);
                    if !is_on {
                        all.push(option.clone());
                    }
                    json!({ "selected_options": all })
                };
                choose(s, &owner, &control, chosen, tx);
            })
    });
    col()
        .role(if radio { "radiogroup" } else { "group" })
        .items_start()
        .gap(7.5)
        .children(rows)
}

fn check(on: bool) -> El {
    let shape = el().size(14.0, 14.0).center().radius(3.0);
    if on {
        shape
            .fill(theme::accent())
            .child(Icon::Check.el(12.0, theme::on_color()))
    } else {
        shape.border(1.0, theme::input_edge())
    }
}

/// A text field. Without a title, its hint is its name.
fn field(s: &State, owner: &Rc<Owner>, control: &Control, title: &str) -> El {
    let key = owner.key(control);
    let start = control.json["initial_value"].as_str().unwrap_or_default();
    let fresh;
    let edit = match s.blocks.edits.get(&key) {
        Some(edit) => edit,
        None => {
            fresh = TextEdit::new(start);
            &fresh
        }
    };
    let hint = content::label(&control.json["placeholder"]);
    let many = control.json["multiline"] == true || control.kind() == "rich_text_input";
    let (at, start) = (key.clone(), start.to_owned());
    let (owner, sent) = (owner.clone(), control.clone());
    let out = text_input(edit, theme::BODY)
        .key(key)
        .label(match title {
            "" => hint.clone(),
            title => title.to_owned(),
        })
        .color(theme::text())
        .placeholder(hint, theme::faint())
        .w_full()
        .px(12.0)
        .radius(8.0)
        .border(1.0, theme::input_edge())
        .focus_ring(2.0, -1.0, theme::link())
        .focus_ring_always()
        .on_edit_opt(move |s: &mut State| {
            let edits = s.blocks.edits.entry(at.clone());
            Some(edits.or_insert_with(|| TextEdit::new(start.as_str())))
        })
        .on_input_change(move |s: &mut State, _: &mut Tx| {
            if let Owner::View { id, .. } = &*owner {
                let field = (id.clone(), sent.block.clone());
                s.blocks.errors.remove(&field);
            }
        });
    let out = match control.json["max_length"].as_u64() {
        Some(most) => out.max_len(most as usize),
        None => out,
    };
    if many {
        auto_grow(out.py(7.0), 4, 12)
    } else {
        out.single_line().h(36.0).align_y(Align::Center)
    }
}

/// A field with its label, its hint and what is wrong with it.
pub fn input(
    s: &State,
    host: Option<Host>,
    (title, hint, optional): (&str, &str, bool),
    part: &Control,
) -> El {
    let error = match host {
        Some(Host::View(view)) => {
            let field = (view.id.clone(), part.block.clone());
            s.blocks.errors.get(&field)
        }
        _ => None,
    };
    let quiet = |words: &str, color| {
        text(words.to_owned())
            .font(theme::LABEL)
            .color(color)
            .w_full()
            .wrap()
    };
    let label = row()
        .gap(4.0)
        .items_end()
        .child(
            text(title.to_owned())
                .font(theme::BODY_BOLD)
                .color(theme::text())
                .shrink()
                .wrap(),
        )
        .children(optional.then(|| text("(optional)").font(theme::BODY).color(theme::faint())));
    let field = match host {
        Some(host) if is_text(part.kind()) => field(s, &Rc::new(Owner::new(host)), part, title),
        _ => control(s, host, part, true),
    };
    col()
        .role("group")
        .label(title.to_owned())
        .w_full()
        .gap(6.0)
        .pb(8.0)
        .child(label)
        .child(field)
        .children(error.map(|error| quiet(error, theme::danger()).role("alert")))
        .children((!hint.is_empty()).then(|| quiet(hint, theme::muted())))
}

// ---- list ----

struct Choice {
    heading: Option<String>,
    label: String,
    detail: String,
    place: Option<Target>,
    value: Value,
}

/// Asks the app for what fits the typed text.
fn suggest(s: &mut State) {
    let Some(list) = &mut s.blocks.list else {
        return;
    };
    if !list.control.kind().ends_with("external_select") {
        return;
    }
    let query = list.query.text.clone();
    let least = list.control.json["min_query_length"].as_u64().unwrap_or(3);
    if (query.chars().count() as u64) < least {
        list.found.clear();
        return;
    }
    list.loads = true;
    let params = vec![
        ("service_id", list.owner.bot().to_owned()),
        ("action_id", list.control.action().to_owned()),
        ("block_id", list.control.block.clone()),
        ("container", list.owner.container().to_string()),
        ("value", query.clone()),
    ];
    s.ask("blocks.suggestions", params, move |s, result, _| {
        let Some(list) = &mut s.blocks.list else {
            return;
        };
        if list.query.text != query {
            return;
        }
        list.loads = false;
        let answer = result.unwrap_or_default();
        list.found = match answer["option_groups"].as_array() {
            Some(groups) => groups.clone(),
            None => vec![json!({"options": answer["options"]})],
        };
    });
}

/// The rows of the open list.
fn choices(s: &State, list: &List) -> Vec<Choice> {
    let json = &list.control.json;
    let query = list.query.text.trim().to_lowercase();
    let kind = list.control.kind().trim_start_matches("multi_");
    let (one, many) = match kind {
        "users_select" => ("selected_user", "selected_users"),
        "conversations_select" => ("selected_conversation", "selected_conversations"),
        "channels_select" => ("selected_channel", "selected_channels"),
        _ => ("selected_option", "selected_options"),
    };
    let name = if list.control.kind().starts_with("multi_") {
        many
    } else {
        one
    };
    if one == "selected_option" {
        let single = [json!({"options": json["options"]})];
        let groups = match (kind, json["option_groups"].as_array()) {
            ("external_select", _) => list.found.as_slice(),
            (_, Some(groups)) => groups.as_slice(),
            _ => &single,
        };
        let mut out = Vec::new();
        for group in groups {
            let mut heading = Some(content::label(&group["label"])).filter(|it| !it.is_empty());
            for option in group["options"].as_array().into_iter().flatten() {
                let label = content::label(&option["text"]);
                // The app already filtered its own list.
                if kind == "static_select" && !label.to_lowercase().contains(&query) {
                    continue;
                }
                out.push(Choice {
                    heading: heading.take(),
                    label,
                    detail: content::label(&option["description"]),
                    place: None,
                    value: json!({ name: option }),
                });
            }
        }
        return out;
    }
    let targets: Vec<Target> = if one == "selected_user" {
        let found = s.store().find_users(&query, SHOWN, &Default::default());
        found.into_iter().map(Target::User).collect()
    } else {
        let include = json["filter"]["include"].as_array();
        let mut found = switcher::matching(s, &query, |target| {
            let Target::Channel(id) = target else {
                return false;
            };
            let store = s.store();
            let Some(channel) = store.channel(id) else {
                return false;
            };
            use ruck_slack::model::ChannelKind;
            let kind = match channel.kind {
                ChannelKind::Public => "public",
                ChannelKind::Private => "private",
                ChannelKind::Im => "im",
                ChannelKind::Mpim => "mpim",
            };
            if one == "selected_channel" {
                return kind == "public";
            }
            include.is_none_or(|include| include.iter().any(|it| it == kind))
        });
        found.truncate(SHOWN);
        found
    };
    targets
        .into_iter()
        .map(|target| {
            let (label, detail) = switcher::label(s, &target);
            let (Target::Channel(id) | Target::User(id)) = &target;
            Choice {
                heading: None,
                label,
                detail,
                value: json!({ name: id.as_str() }),
                place: Some(target),
            }
        })
        .collect()
}

/// Whether a choice is a part of a value.
fn holds(value: &Value, choice: &Value) -> bool {
    let mut parts = choice.as_object().into_iter().flatten();
    parts.any(|(name, part)| {
        let same = |known: &Value| match part.is_object() {
            true => known["value"] == part["value"],
            false => known == part,
        };
        match &value[name] {
            Value::Array(all) => all.iter().any(same),
            Value::Null => false,
            known => same(known),
        }
    })
}

fn pick(s: &mut State, at: usize, tx: &mut Tx) {
    let Some(list) = &s.blocks.list else {
        return;
    };
    let Some(choice) = choices(s, list).into_iter().nth(at) else {
        return;
    };
    let (owner, control) = (list.owner.clone(), list.control.clone());
    if !control.kind().starts_with("multi_") {
        s.blocks.list = None;
        overlay::close(s, tx);
        return choose(s, &owner, &control, choice.value, tx);
    }
    let now = value(s, &owner, &control);
    let mut parts = choice.value.as_object().into_iter().flatten();
    let Some((name, part)) = parts.next() else {
        return;
    };
    let mut all = now[name].as_array().cloned().unwrap_or_default();
    if holds(&now, &choice.value) {
        all.retain(|known| !holds(&json!({ name: [known] }), &choice.value));
    } else {
        let most = control.json["max_selected_items"]
            .as_u64()
            .unwrap_or(u64::MAX);
        if all.len() as u64 >= most {
            return s.toast(format!("You can choose up to {most}"), tx);
        }
        all.push(part.clone());
    }
    choose(s, &owner, &control, json!({ name: all }), tx);
}

fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(list) = &s.blocks.list else {
        return false;
    };
    let count = choices(s, list).len();
    let at = list.at;
    let next = match event.key {
        _ if count == 0 => return false,
        Key::Down => (at + 1) % count,
        Key::Up => (at + count - 1) % count,
        Key::Enter => {
            pick(s, at, tx);
            return true;
        }
        _ => return false,
    };
    if let Some(list) = &mut s.blocks.list {
        list.at = next;
    }
    tx.scroll_into_view(format!("app-choice-{next}"));
    true
}

pub fn list_view(s: &State, cx: &Cx<State>) -> El {
    let Some(list) = &s.blocks.list else {
        return el();
    };
    let key = list.owner.key(&list.control);
    let now = value(s, &list.owner, &list.control);
    let choices = choices(s, list);
    let nothing = choices.is_empty().then(|| {
        let external = list.control.kind().ends_with("external_select");
        let words = if list.loads {
            "Looking…"
        } else if external && list.query.text.is_empty() {
            "Type to search"
        } else {
            "No matches"
        };
        text(words)
            .font(theme::LABEL)
            .color(theme::muted())
            .px(20.0)
            .py(5.0)
    });
    let rows = choices.into_iter().enumerate().map(|(at, choice)| {
        let active = at == list.at;
        let on = holds(&now, &choice.value);
        let (color, faint) = match (active, on) {
            (true, _) => (theme::on_color(), theme::on_color()),
            (false, true) => (theme::link(), theme::muted()),
            (false, false) => (theme::text(), theme::muted()),
        };
        let mut line = row()
            .key(format!("app-choice-{at}"))
            .role("option")
            .label(choice.label.clone())
            .a11y_selected(on)
            .cursor(Cursor::Pointer)
            .w_full()
            .h(28.0)
            .px(20.0)
            .gap(8.0)
            .center_y()
            .on_pointer_move(move |s: &mut State, _| {
                if let Some(list) = &mut s.blocks.list {
                    list.at = at;
                }
            })
            .on_press(move |s: &mut State, tx: &mut Tx| pick(s, at, tx));
        if active {
            line = line.fill(theme::selected());
        }
        line = line
            .children(
                choice
                    .place
                    .as_ref()
                    .map(|place| switcher::mark(s, place, color)),
            )
            .child(text(choice.label).font(theme::BODY).color(color).truncate())
            .child(
                text(choice.detail)
                    .font(theme::LABEL)
                    .color(faint)
                    .grow(1.0)
                    .shrink()
                    .truncate(),
            )
            .children(on.then(|| Icon::Check.el(16.0, color)));
        let heading = choice.heading.map(|heading| {
            text(heading)
                .font(theme::LABEL_BOLD)
                .color(theme::muted())
                .px(20.0)
                .pt(6.0)
                .pb(2.0)
        });
        col().w_full().children(heading).child(line)
    });
    let search = row()
        .w_full()
        .h(36.0)
        .px(12.0)
        .gap(6.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(Icon::Search.el(16.0, theme::muted()))
        .child(
            text_input(&list.query, theme::BODY)
                .key("app-list-query")
                .label("Search the list")
                .autofocus()
                .single_line()
                .no_focus_ring()
                .active_descendant(format!("app-choice-{}", list.at))
                .color(theme::text())
                .placeholder("Search", theme::faint())
                .grow(1.0)
                .shrink()
                .h(34.0)
                .align_y(Align::Center)
                .on_edit_opt(|s: &mut State| Some(&mut s.blocks.list.as_mut()?.query))
                .on_input_change(|s: &mut State, _: &mut Tx| {
                    if let Some(list) = &mut s.blocks.list {
                        list.at = 0;
                    }
                    suggest(s);
                })
                .on_input_key(on_key),
        );
    let surface = ui::surface(col())
        .key("app-list")
        .role("listbox")
        .label("Choices");
    ui::beside(s, cx, surface, &key, Side::Bottom, Align::Start, 4.0)
        .focus_return(key)
        .modal_tx(true, |s: &mut State, tx: &mut Tx| {
            s.blocks.list = None;
            overlay::close(s, tx);
        })
        .w(if matches!(list.owner, Owner::View { .. }) {
            472.0
        } else {
            300.0
        })
        .max_h(320.0)
        .min_h(0.0)
        .child(search)
        .child(
            ui::scroller("app-choices")
                .child(col().w_full().py(8.0).children(rows).children(nothing)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(json: Value) -> Control {
        let block = json!({"type": "actions", "block_id": "b", "elements": [json]});
        match content::parse(&json!([block]), "").remove(0) {
            Block::Controls(mut all) => all.remove(0),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_pressed_button_shows_a_spinner() {
        let mut window = crate::testing::Window::new();
        let control = part(
            json!({"type": "button", "action_id": "go", "text": {"type": "plain_text", "text": "Deploy"}, "style": "primary"}),
        );
        let owner = Rc::new(Owner::View {
            id: "V1".into(),
            bot: "B1".into(),
        });
        fn wants(el: &El) -> bool {
            el.role_name() == "status" || el.children.iter().any(wants)
        }
        let s = &window.rt.state;
        assert!(!wants(&button(s, Some(&owner), &control)));
        window.rt.state.blocks.busy.insert(owner.key(&control));
        let s = &window.rt.state;
        assert!(wants(&button(s, Some(&owner), &control)));
    }

    #[test]
    fn a_control_starts_with_what_the_app_chose() {
        let date =
            part(json!({"type": "datepicker", "action_id": "a", "initial_date": "2026-12-24"}));
        let start = initial(&date);
        assert_eq!(
            start,
            json!({"type": "datepicker", "selected_date": "2026-12-24"})
        );
        assert!(!is_empty(&start));
        let empty = part(json!({"type": "multi_users_select", "action_id": "a"}));
        assert!(is_empty(&initial(&empty)));
        assert!(is_empty(
            &json!({"type": "plain_text_input", "value": null})
        ));
        assert!(is_empty(
            &json!({"type": "checkboxes", "selected_options": []})
        ));
    }

    #[test]
    fn a_choice_is_found_in_a_value() {
        let one = |value: &str| json!({"selected_option": {"value": value}});
        assert!(holds(&one("a"), &one("a")));
        assert!(!holds(&one("a"), &one("b")));
        let many = json!({"selected_users": ["U1", "U2"]});
        assert!(holds(&many, &json!({"selected_users": "U2"})));
        assert!(!holds(&many, &json!({"selected_users": "U3"})));
    }

    #[test]
    fn days_and_times_of_apps() {
        assert_eq!(read_day("1970-01-02"), Some(1));
        assert_eq!(read_day("2026-13-02"), None);
        assert_eq!(read_minute("09:30"), Some(570));
        assert_eq!(read_minute("soon"), None);
    }
}
