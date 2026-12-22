//! The small window that makes or changes a field of a list.

use std::cell::Cell as Counter;
use std::rc::Rc;

use rune::{
    Align, Cursor, El, Key, KeyEvent, PayloadHoverPhase, Side, TextEdit, Tx, col, el, row, text,
};
use serde_json::{Value, json};
use taut_slack::lists::{Choice, Column, Kind};
use taut_slack::{Id, Ts};

use super::{Open, cells, finish, load, pick, refresh, send, send_then};
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::messages::body;
use crate::overlay::{self, Confirm, Overlay};
use crate::state::State;
use crate::{emoji_picker, theme, ui};

const WIDTH: f32 = 270.0;

/// Where a new field goes: beside a field that is there, or at the end.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Place {
    #[default]
    End,
    Before(String),
    After(String),
}

pub struct Field {
    list: Id,
    /// `None` makes a new one.
    column: Option<String>,
    place: Place,
    /// The key of what the window hangs on.
    anchor: String,
    name: TextEdit,
    /// Empty until the user picks one, and for a kind that only Slack makes.
    kind: &'static str,
    many: bool,
    names: bool,
    range: bool,
    date_format: String,
    precision: usize,
    choices: Vec<(Choice, TextEdit)>,
    /// The words for one more option.
    more: TextEdit,
    default: Vec<String>,
    currency: String,
    max: u32,
    emoji: String,
    /// The option that somebody drags goes before this one.
    over: Option<usize>,
    /// Asks whether to change the kind of a field that has values.
    asks: bool,
}

/// The kinds of fields that a person can add, with Slack's names.
const KINDS: &[(&str, &str, Icon)] = &[
    ("text", "Text", Icon::TextBox),
    ("number", "Number", Icon::Digits),
    ("select", "Select", Icon::ChoiceBox),
    ("date", "Date", Icon::Calendar),
    ("user", "People", Icon::People),
    ("attachment", "Files", Icon::Files),
    ("checkbox", "Checkbox", Icon::CheckBox),
    ("email", "Email", Icon::Mail),
    ("phone", "Phone", Icon::Phone),
    ("link", "Link", Icon::Link),
    ("channel", "Channel", Icon::Hash),
    ("message", "Message", Icon::Message),
    ("rating", "Rating", Icon::Star),
    ("vote", "Vote", Icon::Up),
    ("currency", "Currency", Icon::Digits),
    ("created_by", "Created by", Icon::Person),
    ("last_edited_by", "Last edited by", Icon::Person),
    ("created_time", "Created time", Icon::Clock),
    ("last_edited_time", "Last edited time", Icon::Clock),
];

const CURRENCIES: &[&str] = &[
    "AUD", "BRL", "CAD", "CHF", "CLP", "EUR", "GBP", "IDR", "INR", "JPY", "MXN", "THB", "USD",
    "ZAR",
];

const DATES: &[(&str, &str)] = &[
    ("default", "System (default)"),
    ("DD/MM/YYYY", "dd/mm/yyyy"),
    ("MM/DD/YYYY", "mm/dd/yyyy"),
    ("YYYY/MM/DD", "yyyy/mm/dd"),
    ("MMMM DD, YYYY", "Month dd, yyyy"),
    ("DD MMMM YYYY", "dd Month yyyy"),
];

const DECIMALS: &[&str] = &["None", ".0", ".00", ".000", ".0000", ".00000"];

/// An ID for a new label, as Slack's client makes them.
pub fn fresh_choice() -> String {
    thread_local! {
        static COUNT: Counter<u64> = const { Counter::new(0) };
    }
    let count = COUNT.get();
    COUNT.set(count + 1);
    let mut seed = Ts::now()
        .0
        .wrapping_add(count.wrapping_mul(0x9e37_79b9_7f4a_7c15))
        .wrapping_mul(0xbf58_476d_1ce4_e5b9);
    seed ^= seed >> 31;
    let letters = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let tail = (0..8).map(|_| {
        let letter = letters[(seed % 36) as usize];
        seed /= 36;
        char::from(letter)
    });
    format!("Opt{}", tail.collect::<String>())
}

/// A key for a new field, as Slack's client makes them.
pub fn fresh_column() -> String {
    fresh_choice().replacen("Opt", "Col", 1)
}

/// The options of a column with its choices as they are now.
pub fn options(column: &Column) -> Value {
    let mut options = match &column.options {
        Value::Object(_) => column.options.clone(),
        _ => json!({}),
    };
    if column.kind == Kind::Select {
        let choices = column.choices.iter();
        options["choices"] = choices
            .map(|choice| json!({"value": choice.id, "label": choice.label, "color": choice.color}))
            .collect();
    }
    options
}

/// Changes one option of a field, such as whether it tells people.
pub fn set_option(s: &mut State, id: &Id, column: &str, name: &str, value: Value) {
    let known = s.lists.lists.get_mut(id);
    let Some(known) = known.and_then(|open| {
        let mut columns = open.list.columns.iter_mut();
        columns.find(|known| known.id == column)
    }) else {
        return;
    };
    let mut options = options(known);
    options[name] = value;
    if name == "notify_users" {
        known.notify = options[name] != false;
    }
    known.options = options.clone();
    let params = vec![
        ("list_id", id.to_string()),
        ("key", known.key.clone()),
        ("options", options.to_string()),
    ];
    refresh(s, id);
    send(s, id, "lists.columns.update", params, "change the field");
}

/// Changes the options of a field with choices.
pub fn change_choices(s: &mut State, id: &Id, column: &str, change: impl FnOnce(&mut Vec<Choice>)) {
    let known = s.lists.lists.get_mut(id);
    let Some(known) = known.and_then(|open| {
        let mut columns = open.list.columns.iter_mut();
        columns.find(|known| known.id == column)
    }) else {
        return;
    };
    change(&mut known.choices);
    let options = options(known);
    known.options = options.clone();
    let params = vec![
        ("list_id", id.to_string()),
        ("key", known.key.clone()),
        ("options", options.to_string()),
    ];
    refresh(s, id);
    send(s, id, "lists.columns.update", params, "change the field");
}

impl Field {
    fn new(list: &Id, anchor: &str) -> Self {
        Self {
            list: list.clone(),
            column: None,
            place: Place::End,
            anchor: anchor.to_owned(),
            name: TextEdit::default(),
            kind: "",
            many: false,
            names: true,
            range: false,
            date_format: "default".into(),
            precision: 0,
            choices: Vec::new(),
            more: TextEdit::default(),
            default: Vec::new(),
            currency: "USD".into(),
            max: 5,
            emoji: "star".into(),
            over: None,
            asks: false,
        }
    }

    fn pick_kind(&mut self, kind: &'static str) {
        self.kind = kind;
        self.many = kind == "user";
        self.default.clear();
        self.emoji = if kind == "vote" {
            "sparkling_heart"
        } else {
            "star"
        }
        .to_owned();
        if kind != "select" {
            self.choices.clear();
        }
    }

    /// The options as Slack wants them, on top of the ones that this window does not know.
    fn options(&self, known: Option<&Column>) -> Value {
        let mut out = known.map_or_else(|| json!({}), options);
        let one_of = |many: bool, [one, more]: [&str; 2]| json!(if many { more } else { one });
        match self.kind {
            "select" => {
                out["format"] = one_of(self.many, ["single_select", "multi_select"]);
                let choices = self.choices.iter();
                out["choices"] = choices
                    .filter(|(_, label)| !label.text.trim().is_empty())
                    .map(|(choice, label)| {
                        json!({"value": choice.id, "label": label.text.trim(), "color": choice.color})
                    })
                    .collect();
            }
            "user" | "channel" => {
                out["format"] = one_of(self.many, ["single_entity", "multi_entity"]);
                if self.kind == "user" {
                    out["show_member_name"] = json!(self.names);
                    if known.is_none() {
                        out["notify_users"] = json!(true);
                    }
                }
            }
            "date" => {
                out["format"] = one_of(self.range, ["single", "range"]);
                out["date_format"] = json!(self.date_format);
            }
            "number" => out["precision"] = json!(self.precision),
            "currency" => out["currency"] = json!(self.currency),
            "rating" => {
                out["max"] = json!(self.max);
                out["emoji"] = json!(format!(":{}:", self.emoji));
            }
            "vote" => out["emoji"] = json!(format!(":{}:", self.emoji)),
            _ => {}
        }
        if let Some(name) = default_name(self.kind) {
            let had = known.is_some_and(|column| column.options.get("default_value").is_some());
            if had || !self.default.is_empty() {
                out["default_value"] = json!(self.default.join("|"));
                out["default_value_typed"] = json!({name: self.default});
            }
        }
        out
    }
}

/// How Slack calls the values that a new item starts with. Not every kind has them.
fn default_name(kind: &str) -> Option<&'static str> {
    match kind {
        "select" => Some("select"),
        "user" => Some("user"),
        "channel" => Some("channel"),
        _ => None,
    }
}

/// The cells that a new item starts with.
pub fn defaults(open: &Open) -> Vec<(Column, Vec<String>)> {
    let columns = open.list.columns.iter();
    let found = columns.filter_map(|column| {
        let name = default_name(&column.kind_name)?;
        let typed = &column.options["default_value_typed"][name];
        let values: Vec<String> = match typed.as_array() {
            Some(values) => {
                let values = values.iter().filter_map(Value::as_str);
                values.map(str::to_owned).collect()
            }
            None => {
                let joined = column.options["default_value"].as_str()?;
                let values = joined.split('|').filter(|value| !value.is_empty());
                values.map(str::to_owned).collect()
            }
        };
        (!values.is_empty()).then(|| (column.clone(), values))
    });
    found.collect()
}

/// Opens the window for a new field.
pub fn add(s: &mut State, id: &Id, place: Place, anchor: &str, tx: &mut Tx) {
    finish(s, tx);
    let mut field = Field::new(id, anchor);
    field.place = place;
    show(s, field, tx);
}

pub fn edit(s: &mut State, id: &Id, column: &str, anchor: &str, tx: &mut Tx) {
    finish(s, tx);
    let Some(known) = s.lists.column(id, column) else {
        return;
    };
    let choices = known.choices.iter();
    // Slack's own fields have kinds that nobody can pick.
    let known_kind = match known.kind_name.as_str() {
        "rich_text" => "text",
        "multi_select" => "select",
        "todo_assignee" | "assignee" => "user",
        "todo_due_date" | "due_date" => "date",
        kind => kind,
    };
    let kind = KINDS.iter().find(|(kind, ..)| *kind == known_kind);
    let field = Field {
        column: Some(known.id.clone()),
        name: TextEdit::new(known.name.clone()),
        kind: kind.map_or("", |(kind, ..)| kind),
        many: known.many,
        names: known.names,
        range: known.range,
        date_format: match known.date_format.as_str() {
            "" => "default".into(),
            format => format.to_owned(),
        },
        precision: known.precision,
        choices: choices
            .map(|choice| (choice.clone(), TextEdit::new(choice.label.clone())))
            .collect(),
        currency: known.currency.clone(),
        max: known.max,
        emoji: known.emoji.clone(),
        default: s
            .lists
            .lists
            .get(id)
            .map(defaults)
            .into_iter()
            .flatten()
            .find(|(column, _)| column.id == known.id)
            .map(|(_, values)| values)
            .unwrap_or_default(),
        ..Field::new(id, anchor)
    };
    show(s, field, tx);
}

fn show(s: &mut State, field: Field, tx: &mut Tx) {
    s.lists.field = Some(field);
    tx.instant();
    overlay::push(s, Overlay::ListField);
    tx.focus_when_shown("list-field-name", false);
}

/// The emoji of a rating or a vote.
pub fn set_emoji(s: &mut State, name: String) {
    if let Some(field) = &mut s.lists.field {
        field.emoji = name;
    }
}

/// The kinds that a field turned into another one can come from or become. Slack fills the others.
fn can_turn(column: &Column) -> bool {
    !column.is_primary && !column.kind.is_fixed() && !column.kind_name.contains("todo")
}

/// Saves what the window holds, after a question where values could go.
fn save(s: &mut State, tx: &mut Tx) {
    add_choice(s, tx);
    let Some(field) = &mut s.lists.field else {
        return;
    };
    let known = field.column.clone();
    let known = known.and_then(|column| s.lists.lists.get(&field.list)?.list.column(&column));
    let is_same = known.is_none_or(|known| {
        field.kind.is_empty()
            || known.kind_name == field.kind
            || matches!(
                (known.kind, field.kind),
                (Kind::Text, "text") | (Kind::Select, "select") | (Kind::User, "user")
            )
            || (known.kind == Kind::Date && field.kind == "date")
    });
    if is_same {
        store(s, false, false, tx);
    } else {
        field.asks = true;
    }
}

fn store(s: &mut State, turns: bool, makes_new: bool, tx: &mut Tx) {
    let Some(mut field) = s.lists.field.take() else {
        return;
    };
    overlay::close(s, tx);
    let id = field.list.clone();
    let mut known = field.column.take();
    if makes_new {
        field.place = known.take().map_or(Place::End, Place::After);
    }
    let known = known.and_then(|column| s.lists.column(&id, &column).cloned());
    if known.is_none() && field.kind.is_empty() {
        return;
    }
    let mut name = field.name.text.trim().to_owned();
    if name.is_empty() {
        name = match &known {
            Some(known) => known.name.clone(),
            None => {
                let kind = KINDS.iter().find(|(kind, ..)| *kind == field.kind);
                kind.map_or("", |(_, name, _)| name).to_owned()
            }
        };
    }
    let kept = known.as_ref().filter(|_| !turns);
    let options = field.options(kept);
    let mut params = vec![
        ("list_id", id.to_string()),
        ("name", name),
        ("options", options.to_string()),
    ];
    let list = id.clone();
    let landed = move |s: &mut State, result: Result<Value, String>, tx: &mut Tx| {
        match result {
            Err(error) => s.toast(format!("Could not save the field. {error}"), tx),
            Ok(_) if turns => s.toast("Field type updated.".to_owned(), tx),
            Ok(_) => {}
        }
        load(s, &list);
    };
    match known {
        Some(column) => {
            params.push(("key", column.key));
            if turns {
                params.push(("type", field.kind.to_owned()));
            }
            params.push(("backfill_missing_cells_with_default", "true".into()));
            send_then(s, &id, "lists.columns.update", params, landed);
        }
        None => {
            params.push(("type", field.kind.to_owned()));
            let view = s.lists.lists.get(&id).and_then(Open::view);
            params.extend(view.map(|view| ("view_id", view.id.clone())));
            let columns = s.lists.lists.get(&id).map(|open| &open.columns);
            let at = |name: &str| {
                let mut columns = columns?.iter();
                columns.position(|field| field.column.id == name)
            };
            let place = match &field.place {
                Place::End => None,
                Place::Before(name) => at(name),
                Place::After(name) => at(name).map(|at| at + 1),
            };
            // Nothing goes before the first field.
            params.extend(place.map(|place| ("position", place.max(1).to_string())));
            send_then(s, &id, "lists.columns.create", params, landed);
        }
    }
}

pub fn delete(s: &mut State, id: &Id, column: &str) {
    let Some(column) = s.lists.column(id, column).cloned() else {
        return;
    };
    let id = id.clone();
    overlay::confirm(
        s,
        Confirm {
            title: "Delete field?".into(),
            text: format!(
                "Every item loses its value in “{}”. You cannot take it back.",
                column.name
            ),
            ok: "Delete".into(),
            danger: true,
            run: Rc::new(move |s, _| {
                if let Some(open) = s.lists.lists.get_mut(&id) {
                    open.list.columns.retain(|known| known.id != column.id);
                    refresh(s, &id);
                }
                let params = vec![("list_id", id.to_string()), ("key", column.key.clone())];
                send(s, &id, "lists.columns.delete", params, "delete the field");
            }),
        },
    );
}

// ---- view ----

fn label(words: &'static str) -> El {
    text(words).font(theme::BODY).color(theme::text())
}

/// A row with words at the left and something at the right.
fn line(words: &'static str, right: El) -> El {
    row()
        .w_full()
        .min_h(28.0)
        .gap(8.0)
        .center_y()
        .child(label(words).grow(1.0).shrink())
        .child(right)
}

fn turn(key: &'static str, words: &'static str, on: bool, set: fn(&mut Field, bool)) -> El {
    line(words, ui::track(on))
        .key(key)
        .role("switch")
        .label(words)
        .checked(on)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State| {
            if let Some(field) = &mut s.lists.field {
                set(field, !on);
            }
        })
}

/// A field that opens a menu of a few choices.
fn choose(
    key: &'static str,
    shown: &str,
    names: Vec<(String, bool)>,
    set: fn(&mut Field, usize),
) -> El {
    ui::select(key, shown).on_press(move |s: &mut State, tx: &mut Tx| {
        let rows = names.iter().enumerate().map(|(at, (name, on))| {
            Item::plain(name.clone(), move |s, _| {
                if let Some(field) = &mut s.lists.field {
                    set(field, at);
                }
            })
            .checked(*on)
            .into()
        });
        let rows = rows.collect();
        menus::show(s, rows, [0.0; 2], tx);
        menus::beside(s, key, Side::Bottom, Align::Start);
        menus::width(s, WIDTH - 32.0);
    })
}

fn kind_field(field: &Field, known: Option<&Column>) -> El {
    let kind = KINDS.iter().find(|(kind, ..)| *kind == field.kind);
    let shown = match (kind, known) {
        (Some((_, name, icon)), _) => ui::picker("list-field-kind", *icon, name),
        (None, Some(column)) => {
            ui::picker("list-field-kind", cells::icon(column.kind), &column.name)
        }
        (None, None) => ui::select("list-field-kind", "Select an option"),
    };
    if !known.is_none_or(can_turn) {
        return shown.disabled(true).opacity(0.5);
    }
    let now = field.kind;
    shown.on_press(move |s: &mut State, tx: &mut Tx| {
        let rows = KINDS.iter().map(|(kind, label, icon)| {
            Item::new(*label, *icon, move |s, tx| {
                if let Some(field) = &mut s.lists.field {
                    field.pick_kind(kind);
                    if *kind == "select" {
                        tx.focus_when_shown("list-choice-more", false);
                    }
                }
            })
            .checked(*kind == now)
            .into()
        });
        let rows: Vec<Row> = rows.collect();
        menus::show(s, rows, [0.0; 2], tx);
        menus::beside(s, "list-field-kind", Side::Bottom, Align::Start);
        menus::width(s, WIDTH - 32.0);
    })
}

/// What the kind of the field can be told.
fn about(s: &State, field: &Field, known: Option<&Column>) -> Vec<El> {
    let mut out = Vec::new();
    let emoji = |name: &str| {
        ui::plain_button("list-field-emoji", "Emoji")
            .size(36.0, 36.0)
            .center()
            .radius(8.0)
            .border(1.0, theme::input_edge())
            .hover_fill(theme::hover())
            .child(body::emoji(s, name, 20.0))
            .on_press(|s: &mut State, tx: &mut Tx| {
                emoji_picker::open(s, emoji_picker::Target::Field, "list-field-emoji", tx);
            })
    };
    match field.kind {
        "select" => {
            out.push(turn(
                "list-field-many",
                "Allow multiple selections",
                field.many,
                |field, on| field.many = on,
            ));
            out.push(col().w_full().gap(4.0).children(choices(field)));
        }
        "user" | "channel" => {
            out.push(turn(
                "list-field-many",
                "Allow multiple selections",
                field.many,
                |field, on| field.many = on,
            ));
            if field.kind == "user" {
                out.push(turn(
                    "list-field-names",
                    "Show names",
                    field.names,
                    |field, on| field.names = on,
                ));
            }
        }
        "date" => {
            if !known.is_some_and(|known| known.kind_name.contains("due_date")) {
                out.push(turn(
                    "list-field-range",
                    "Include end date",
                    field.range,
                    |field, on| field.range = on,
                ));
            }
            let shown = DATES
                .iter()
                .find(|(format, _)| *format == field.date_format);
            let names = DATES
                .iter()
                .map(|(format, name)| ((*name).to_owned(), *format == field.date_format));
            out.push(label("Date format"));
            out.push(choose(
                "list-field-date",
                shown.map_or("System (default)", |(_, name)| name),
                names.collect(),
                |field, at| field.date_format = DATES[at].0.to_owned(),
            ));
        }
        "number" => {
            let names = DECIMALS.iter().enumerate();
            let names = names.map(|(at, name)| ((*name).to_owned(), at == field.precision));
            out.push(label("Decimals"));
            out.push(choose(
                "list-field-decimals",
                DECIMALS[field.precision.min(DECIMALS.len() - 1)],
                names.collect(),
                |field, at| field.precision = at,
            ));
        }
        "currency" => {
            let names = CURRENCIES.iter();
            let names = names.map(|name| ((*name).to_owned(), *name == field.currency));
            out.push(label("Currency"));
            out.push(choose(
                "list-field-currency",
                &field.currency,
                names.collect(),
                |field, at| field.currency = CURRENCIES[at].to_owned(),
            ));
        }
        "rating" => {
            out.push(label("Emoji"));
            out.push(emoji(&field.emoji));
            out.push(label("Quantity"));
            let names = (1..=10).map(|count| (count.to_string(), count == field.max));
            out.push(
                choose(
                    "list-field-max",
                    &field.max.to_string(),
                    names.collect(),
                    |field, at| field.max = at as u32 + 1,
                )
                .w(72.0),
            );
        }
        "vote" => {
            out.push(label("Emoji"));
            out.push(emoji(&field.emoji));
        }
        _ => {}
    }
    if default_name(field.kind).is_some() {
        out.push(label("Default"));
        out.push(default_field(s, field));
    }
    out
}

fn default_field(s: &State, field: &Field) -> El {
    let shown: Vec<El> = match field.kind {
        "select" => field
            .choices
            .iter()
            .filter(|(choice, _)| field.default.contains(&choice.id))
            .map(|(choice, label)| cells::choice(&label.text, &choice.color))
            .collect(),
        "user" => {
            let people = field.default.iter();
            people
                .map(|user| cells::person(s, &Id::new(user), true))
                .collect()
        }
        _ => {
            let channels = field.default.iter();
            channels
                .map(|channel| {
                    text(format!("#{}", s.channel_name(channel)))
                        .font(theme::BODY)
                        .color(theme::link())
                })
                .collect()
        }
    };
    let place = row()
        .key("list-field-default")
        .role("combobox")
        .label("Default")
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .min_h(36.0)
        .px(8.0)
        .py(4.0)
        .gap(4.0)
        .flex_wrap()
        .center_y()
        .radius(8.0)
        .border(1.0, theme::input_edge())
        .hover_fill(theme::surface())
        .children(shown);
    if field.kind == "select" {
        let choices = field.choices.iter();
        let names: Vec<(String, String, bool)> = choices
            .map(|(choice, label)| {
                let on = field.default.contains(&choice.id);
                (choice.id.clone(), label.text.clone(), on)
            })
            .collect();
        return place.on_press(move |s: &mut State, tx: &mut Tx| {
            let rows = names.iter().map(|(id, name, on)| {
                let (id, on) = (id.clone(), *on);
                Item::plain(name.clone(), move |s, _| {
                    let Some(field) = &mut s.lists.field else {
                        return;
                    };
                    if on {
                        field.default.retain(|known| *known != id);
                        return;
                    }
                    if !field.many {
                        field.default.clear();
                    }
                    field.default.push(id.clone());
                })
                .checked(on)
                .into()
            });
            let rows = rows.collect();
            menus::show(s, rows, [0.0; 2], tx);
            menus::beside(s, "list-field-default", Side::Bottom, Align::Start);
            menus::width(s, WIDTH - 32.0);
        });
    }
    let kind = if field.kind == "user" {
        Kind::User
    } else {
        Kind::Channel
    };
    place.on_press(move |s: &mut State, tx: &mut Tx| {
        let Some(field) = &s.lists.field else { return };
        let (list, many, chosen) = (field.list.clone(), field.many, field.default.clone());
        let then = |s: &mut State, chosen: Vec<String>, _: &mut Tx| {
            if let Some(field) = &mut s.lists.field {
                field.default = chosen;
            }
        };
        let near = "list-field-default".to_owned();
        pick::open(s, &list, ("", kind, many), near, chosen, Rc::new(then), tx);
    })
}

/// An option on its way to another place.
#[derive(Clone, Debug)]
struct DraggedChoice(usize);

fn choices(field: &Field) -> Vec<El> {
    let mut out: Vec<El> = Vec::new();
    for (at, (choice, label)) in field.choices.iter().enumerate() {
        let colors = cells::colors(&choice.color);
        let key = format!("list-choice-color-{at}");
        let (anchor, now) = (key.clone(), choice.color.clone());
        let color = ui::plain_button(key, "Colour")
            .size(24.0, 24.0)
            .center()
            .radius(4.0)
            .hover_fill(theme::hover())
            .child(
                el().size(16.0, 16.0)
                    .radius(4.0)
                    .fill(colors.fill)
                    .border(1.0, colors.edge),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let rows = cells::PALETTE.iter().map(|(color, name)| {
                    Item::plain(*name, move |s, _| {
                        let field = s.lists.field.as_mut();
                        let choice = field.and_then(|field| field.choices.get_mut(at));
                        if let Some((choice, _)) = choice {
                            choice.color = (*color).to_owned();
                        }
                    })
                    .checked(*color == now)
                    .into()
                });
                let rows = rows.collect();
                menus::show(s, rows, [0.0; 2], tx);
                menus::beside(s, anchor.clone(), Side::Bottom, Align::Start);
                menus::width(s, 200.0);
            });
        let grip = el()
            .key(format!("list-choice-grip-{at}"))
            .role("button")
            .label("Move the option")
            .cursor(Cursor::Grab)
            .size(14.0, 24.0)
            .center()
            .child(Icon::Grip.el(14.0, theme::muted()))
            .drag_payload(DraggedChoice(at))
            .drag_preview_label(label.text.clone())
            .on_payload_drag_end(|s: &mut State, _, _: &mut Tx| {
                if let Some(field) = &mut s.lists.field {
                    field.over = None;
                }
            });
        let mark = (field.over == Some(at)).then(|| {
            el().h(2.0)
                .fill(theme::link())
                .pin(Some(0.0), Some(-3.0), Some(0.0), None)
        });
        let input = rune::text_input(label, theme::BODY)
            .key(format!("list-choice-{at}"))
            .label("Option")
            .single_line()
            .no_focus_ring()
            .color(colors.text)
            .grow(1.0)
            .shrink()
            .on_edit_opt(move |s: &mut State| {
                let field = s.lists.field.as_mut()?;
                field.choices.get_mut(at).map(|(_, label)| label)
            });
        out.push(
            row()
                .w_full()
                .h(30.0)
                .gap(2.0)
                .center_y()
                .hover_group()
                .accepts_payload(|_: &State, payload| {
                    payload.downcast_ref::<DraggedChoice>().is_some()
                })
                .on_payload_hover(move |s: &mut State, hover, _: &mut Tx| {
                    if let Some(field) = &mut s.lists.field {
                        let is_here = hover.phase() != PayloadHoverPhase::Leave;
                        field.over = is_here.then_some(at);
                    }
                })
                .on_payload_drop_as(move |s: &mut State, from: &DraggedChoice, _, _: &mut Tx| {
                    let Some(field) = &mut s.lists.field else {
                        return;
                    };
                    field.over = None;
                    if from.0 < field.choices.len() {
                        let moved = field.choices.remove(from.0);
                        let to = if from.0 < at { at - 1 } else { at };
                        field.choices.insert(to, moved);
                    }
                })
                .child(grip)
                .child(
                    row()
                        .grow(1.0)
                        .shrink()
                        .h(26.0)
                        .px(8.0)
                        .center_y()
                        .radius(4.0)
                        .fill(colors.fill)
                        .child(input),
                )
                .child(color)
                .child(
                    ui::icon_button(format!("list-choice-gone-{at}"), "Remove", Icon::Close)
                        .size(24.0, 24.0)
                        .on_press(move |s: &mut State| {
                            if let Some(field) = &mut s.lists.field {
                                let (gone, _) = field.choices.remove(at);
                                field.default.retain(|id| *id != gone.id);
                            }
                        }),
                )
                .children(mark),
        );
    }
    out.push(
        ui::labeled_field(
            "list-choice-more",
            "",
            "Type and enter to add",
            &field.more,
            |s| s.lists.field.as_mut().map(|field| &mut field.more),
        )
        .mt(4.0)
        .on_key(|s: &mut State, event: &KeyEvent, tx: &mut Tx| {
            let adds = event.key == Key::Enter
                && s.lists
                    .field
                    .as_ref()
                    .is_some_and(|field| !field.more.text.trim().is_empty());
            if adds {
                add_choice(s, tx);
            }
            adds
        }),
    );
    out
}

/// Makes an option of the words in the last field.
fn add_choice(s: &mut State, _: &mut Tx) {
    let Some(field) = &mut s.lists.field else {
        return;
    };
    let label = std::mem::take(&mut field.more).text.trim().to_owned();
    if label.is_empty() || field.kind != "select" {
        return;
    }
    let at = field.choices.len();
    let color = cells::PALETTE[at % cells::PALETTE.len()].0.to_owned();
    let choice = Choice {
        id: fresh_choice(),
        label: label.clone(),
        color,
    };
    field.choices.push((choice, TextEdit::new(label)));
}

/// Asks before a field turns into one of another kind.
fn question() -> El {
    let button = |key: &'static str, label: &str, look, turns: bool, makes_new: bool| {
        ui::button(key, label, look)
            .on_press(move |s: &mut State, tx: &mut Tx| store(s, turns, makes_new, tx))
    };
    ui::modal(
        "list-convert",
        "Convert field to different type?",
        520.0,
        vec![
            text("This may clear item data. To ensure you don’t lose any data, you can create a new field instead.")
                .font(theme::BODY)
                .color(theme::text())
                .wrap(),
        ],
        vec![
            button("list-convert-new", "Create New Field", ui::Look::Plain, false, true),
            rune::spacer(),
            ui::button("list-convert-cancel", "Cancel", ui::Look::Plain).on_press(back),
            button("list-convert-ok", "Convert", ui::Look::Primary, true, false),
        ],
        back,
    )
}

fn back(s: &mut State, _: &mut Tx) {
    if let Some(field) = &mut s.lists.field {
        field.asks = false;
    }
}

pub fn view(s: &State) -> El {
    let Some(field) = &s.lists.field else {
        return el();
    };
    if field.asks {
        return question();
    }
    let known = field.column.as_deref();
    let known = known.and_then(|column| s.lists.column(&field.list, column));
    let about = about(s, field, known);
    let ready = known.is_some() || !field.kind.is_empty();
    let save_button = ui::small_button("list-field-save", "Save", ui::Look::Primary);
    let save_button = if ready {
        save_button.default_button().on_press(save)
    } else {
        save_button.disabled(true).opacity(0.4)
    };
    ui::surface(col())
        .key("list-field")
        .role("dialog")
        .label(if known.is_some() {
            "Edit field"
        } else {
            "Add a new field"
        })
        .w(WIDTH)
        .min_h(0.0)
        .max_h(600.0)
        .anchored_fit(field.anchor.clone(), Side::Bottom, Align::Start, 2.0)
        .modal_tx(true, overlay::close)
        .child(
            ui::scroller("list-field-body")
                .child(
                    col()
                        .w_full()
                        .px(16.0)
                        .pt(12.0)
                        .pb(16.0)
                        .gap(8.0)
                        .child(ui::labeled_field(
                            "list-field-name",
                            "",
                            "Field name (optional)",
                            &field.name,
                            |s| s.lists.field.as_mut().map(|field| &mut field.name),
                        ))
                        .child(label("Field type").mt(4.0))
                        .child(kind_field(field, known)),
                )
                .children((!about.is_empty()).then(|| {
                    col()
                        .w_full()
                        .px(16.0)
                        .py(16.0)
                        .gap(8.0)
                        .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
                        .children(about)
                })),
        )
        .child(
            row()
                .w_full()
                .px(16.0)
                .pb(12.0)
                .pt(4.0)
                .gap(8.0)
                .justify_end()
                .child(
                    ui::small_button("list-field-cancel", "Cancel", ui::Look::Plain)
                        .on_press(overlay::close),
                )
                .child(save_button),
        )
}
