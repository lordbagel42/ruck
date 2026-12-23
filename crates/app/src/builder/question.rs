//! The questions of a form: the window that changes one, and the form as people see it.

use std::rc::Rc;

use rune::{Align, El, Side, TextEdit, Tx, col, el, row, spacer, text, text_input};
use serde_json::{Value, json};
use taut_slack::model::View;

use super::flow::{Param, TYPES, is_token, read_words, short, write_words};
use super::form::{items, set_items};
use super::{
    Frame, REQUIRED, Window, check, fetch, frame, fresh_id, quiet, show, spacer_line, titled,
};
use crate::composer::draft;
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::state::State;
use crate::ui::{self, Look};
use crate::{blocks, theme};

/// The longest question and choice that Slack takes.
const LONGEST: usize = 125;
const LONGEST_CHOICE: usize = 75;

/// What kind of answer a question takes.
struct Kind {
    name: &'static str,
    icon: Icon,
    /// The hint that Slack shows in the empty field for one.
    hint: &'static str,
    /// What its choices are called, where it has some.
    choices: &'static str,
    /// A line stands before it in the menu.
    line: bool,
}

const fn kind(name: &'static str, icon: Icon, hint: &'static str) -> Kind {
    Kind {
        name,
        icon,
        hint,
        choices: "",
        line: false,
    }
}

const fn list(name: &'static str, icon: Icon, hint: &'static str, choices: &'static str) -> Kind {
    Kind {
        choices,
        ..kind(name, icon, hint)
    }
}

const FILES: usize = 14;
/// How many files a question takes that takes more than one.
const MOST_FILES: u64 = 10;
const PICTURES: &str = "Images (JPG, PNG, SVG, etc) only";

/// The kinds. The last one stands after the others, so that the numbers of those do not change.
const KINDS: [Kind; 15] = [
    kind("Short answer", Icon::Text, "Answer in one or two sentences"),
    kind(
        "Paragraph",
        Icon::TextBox,
        "Share as much detail as you can",
    ),
    kind(
        "Rich text composer",
        Icon::TextBox,
        "Share as much detail as you can",
    ),
    Kind {
        line: true,
        ..list(
            "Dropdown",
            Icon::ChoiceBox,
            "Choose one option",
            "Dropdown options",
        )
    },
    list(
        "Multiple choice",
        Icon::CheckList,
        "Choose one or more options",
        "Multiple choice options",
    ),
    list(
        "Checkboxes",
        Icon::CheckBox,
        "Choose one or more options",
        "Checkbox options",
    ),
    list(
        "Radio Buttons",
        Icon::Radio,
        "Choose one option",
        "Radio button options",
    ),
    Kind {
        line: true,
        ..kind("Slack user", Icon::Person, "Choose a person")
    },
    kind(
        "Multiple Slack users",
        Icon::People,
        "Choose one or more people",
    ),
    kind("Slack channel", Icon::Hash, "Choose a channel"),
    kind(
        "Multiple Slack channels",
        Icon::Hash,
        "Choose one or more channels",
    ),
    kind("Date", Icon::Calendar, "Choose a date"),
    kind("Date / time", Icon::Clock, "Choose a date and a time"),
    kind("Number", Icon::Digits, "Type a number"),
    Kind {
        line: true,
        ..kind("File upload", Icon::Upload, "")
    },
];

#[derive(Default)]
pub struct Ui {
    /// The question of the form that is open. `None` is a new one.
    at: Option<usize>,
    /// Slack's name for it, which the steps after the form use.
    name: String,
    title: TextEdit,
    hint: TextEdit,
    kind: usize,
    required: bool,
    choices: Vec<(String, TextEdit)>,
    /// Whether people give one file, and whether it must be a picture.
    single: bool,
    pictures: bool,
    tried: bool,
    pub first: Value,
    /// The setting of another step that the question fills, and what it holds at first: an ID, a
    /// choice, a reference or text.
    pub setting: Option<Param>,
    pub default: String,
    pub default_words: TextEdit,
}

/// Which kind a question is.
fn kind_of(question: &Value) -> usize {
    let word = |value: &Value| value.as_str().unwrap_or_default().to_owned();
    let kind = word(&question["type"]);
    let item = word(&question["items"]["type"]);
    let some = |value: &Value| value.as_array().is_some_and(|all| !all.is_empty());
    let look = question["display_type"].as_str().unwrap_or_default();
    match (short(&kind), look) {
        (_, "checkboxes") => 5,
        (_, "radio_buttons") => 6,
        ("limited_rich_text", _) => 3,
        ("array", _) => match short(&item) {
            "user_id" => 8,
            "channel_id" => 10,
            "file_id" => FILES,
            _ => 4,
        },
        ("rich_text" | "expanded_rich_text", _) => 2,
        ("user_id", _) => 7,
        ("channel_id", _) => 9,
        ("date", _) => 11,
        ("timestamp", _) => 12,
        ("number" | "integer", _) => 13,
        _ if some(&question["choices"]) || some(&question["enum"]) => 3,
        _ if question["long"] == true => 1,
        _ => 0,
    }
}

pub fn icon(question: &Value) -> Icon {
    KINDS[kind_of(question)].icon
}

pub fn kind_name(question: &Value) -> &'static str {
    KINDS[kind_of(question)].name
}

/// Words as the dropdown keeps them.
fn rich(words: &str) -> Value {
    json!([{"type": "rich_text", "elements": [{"type": "rich_text_section", "elements": [{"type": "text", "text": words}]}]}])
}

/// The question as Slack keeps it.
fn write(
    kind: usize,
    (name, title, hint): (&str, &str, &str),
    required: bool,
    choices: &[(String, String)],
    [single, pictures]: [bool; 2],
) -> Value {
    let mut out =
        json!({"name": name, "title": title, "description": hint, "is_required": required});
    let words: Vec<&str> = choices.iter().map(|(_, words)| words.as_str()).collect();
    let list = |rich_values: bool| -> Vec<Value> {
        let choices = choices.iter().map(|(id, words)| {
            let value = if rich_values {
                rich(words)
            } else {
                words.as_str().into()
            };
            json!({"value": value, "title": words, "description": words, "id": id})
        });
        choices.collect()
    };
    let of = |name: &str| format!("slack#/types/{name}");
    let of_type = match kind {
        0 | 1 | 6 => "string".to_owned(),
        2 => of("rich_text"),
        3 => of("limited_rich_text"),
        4 | 5 | 8 | 10 | FILES => "array".to_owned(),
        7 => of("user_id"),
        9 => of("channel_id"),
        11 => of("date"),
        12 => of("timestamp"),
        _ => "number".to_owned(),
    };
    out["type"] = of_type.into();
    match kind {
        1 => out["long"] = true.into(),
        3 => {
            out["enum"] = words.iter().map(|words| rich(words)).collect();
            out["choices"] = list(true).into();
        }
        4 | 5 => {
            out["items"] = json!({"type": "string", "enum": words});
            out["choices"] = list(false).into();
            if kind == 5 {
                out["display_type"] = "checkboxes".into();
            } else {
                out["maxItems"] = choices.len().into();
            }
        }
        6 => {
            out["enum"] = words.into();
            out["choices"] = list(false).into();
            out["display_type"] = "radio_buttons".into();
        }
        8 => out["items"] = json!({"type": of("user_id")}),
        10 => out["items"] = json!({"type": of("channel_id")}),
        FILES => {
            let group = if pictures { "IMAGES_ONLY" } else { "ALL" };
            out["items"] = json!({"type": of("file_id"), "allowed_filetypes_group": group});
            out["maxItems"] = (if single { 1 } else { MOST_FILES }).into();
        }
        _ => {}
    }
    out
}

/// Which kind of question fills a setting. A form cannot ask for the other ones.
pub fn asks(param: &Param) -> Option<usize> {
    Some(match (&*param.kind, &*param.item) {
        ("array", "user_id") => 8,
        ("array", "channel_id") => 10,
        ("array", _) if !param.choices.is_empty() => 4,
        ("string", _) if !param.choices.is_empty() => 3,
        ("string", _) => 0,
        ("rich_text" | "expanded_rich_text", _) => 2,
        ("user_id", _) => 7,
        ("channel_id", _) => 9,
        ("date", _) => 11,
        ("timestamp", _) => 12,
        ("number" | "integer", _) => 13,
        _ => return None,
    })
}

/// A question that fills a setting of another step.
pub fn of_setting(
    param: &Param,
    (title, hint): (&str, &str),
    required: bool,
    default: &Value,
) -> Value {
    let full = |kind: &str| match kind {
        "" | "string" | "number" | "integer" | "array" => kind.to_owned(),
        other => format!("{TYPES}{other}"),
    };
    let mut out = json!({"name": param.name, "title": title, "description": hint, "is_required": required, "type": full(&param.kind)});
    let values: Vec<&str> = param.choices.iter().map(|(value, _)| &**value).collect();
    let choices = param.choices.iter();
    let choices: Vec<Value> = choices
        .map(|(value, title)| json!({"value": value, "title": title, "description": title}))
        .collect();
    if param.kind == "array" {
        let item = if param.item.is_empty() {
            "string"
        } else {
            &param.item
        };
        out["items"] = json!({"type": full(item)});
        if !values.is_empty() {
            out["items"]["enum"] = values.into();
            out["choices"] = choices.into();
        }
    } else if !values.is_empty() {
        out["enum"] = values.into();
        out["choices"] = choices.into();
    }
    if !default.is_null() {
        out["default"] = default.clone();
    }
    out
}

/// The question fills another setting now.
pub fn set_setting(s: &mut State, param: &Param) {
    let ui = &mut s.builder.question;
    ui.kind = asks(param).unwrap_or(0);
    ui.name.clone_from(&param.name);
    ui.title = TextEdit::new(&param.title);
    ui.required = param.required;
    ui.default.clear();
    ui.default_words = TextEdit::default();
    ui.setting = Some(param.clone());
}

/// The words of the choices, with their IDs.
fn read_choices(question: &Value) -> Vec<(String, String)> {
    let known = question["choices"]
        .as_array()
        .or(question["items"]["choices"].as_array());
    let id = |one: &Value| one["id"].as_str().map_or_else(fresh_id, str::to_owned);
    if let Some(known) = known.filter(|known| !known.is_empty()) {
        let label = |one: &Value| one["title"].as_str().unwrap_or_default().to_owned();
        return known.iter().map(|one| (id(one), label(one))).collect();
    }
    let plain = question["items"]["enum"]
        .as_array()
        .or(question["enum"].as_array());
    let plain = plain.into_iter().flatten().filter_map(Value::as_str);
    plain.map(|one| (fresh_id(), one.to_owned())).collect()
}

// ---- the window ----

pub fn open(s: &mut State, at: Option<usize>, tx: &mut Tx) {
    let all = items(&mut s.builder.step.step, "fields");
    let known = at.and_then(|at| all.get(at));
    let word = |key: &str| {
        let word = known.and_then(|known| known[key].as_str());
        TextEdit::new(word.unwrap_or_default())
    };
    let choices = known.map(read_choices).unwrap_or_default();
    s.builder.question = Ui {
        at,
        name: known
            .and_then(|known| known["name"].as_str())
            .map_or_else(fresh_id, str::to_owned),
        title: word("title"),
        hint: word("description"),
        kind: known.map_or(0, kind_of),
        required: known.is_none_or(|known| known["is_required"] == true),
        single: known.is_some_and(|known| known["maxItems"] == 1),
        pictures: known
            .is_some_and(|known| known["items"]["allowed_filetypes_group"] == "IMAGES_ONLY"),
        choices: choices
            .into_iter()
            .map(|(id, words)| (id, TextEdit::new(&words)))
            .collect(),
        ..Ui::default()
    };
    if s.builder.fetch.pane.is_some() {
        let name = known.and_then(|known| known["name"].as_str());
        match name {
            Some(name) => {
                let default = known.and_then(|known| known["default"].as_str());
                let default = default.unwrap_or_default().to_owned();
                let setting = fetch::field(s, name);
                if setting.as_ref().and_then(asks) == Some(0) && !is_token(&default) {
                    let words = draft::paragraph(s, &read_words(&default));
                    s.builder.question.default_words = words;
                } else {
                    s.builder.question.default = default;
                }
                s.builder.question.setting = setting;
            }
            None => {
                if let Some(param) = fetch::free(s, "").first() {
                    set_setting(s, param);
                }
            }
        }
    }
    show(s, Window::Question, tx);
    s.builder.question.first = now(s);
    tx.focus_when_shown("question-title", false);
}

/// The question as the window shows it.
pub fn now(s: &State) -> Value {
    let ui = &s.builder.question;
    let choices = ui.choices.iter();
    let choices = choices.map(|(id, edit)| (id.clone(), edit.text.trim().to_owned()));
    let choices: Vec<_> = choices.filter(|(_, words)| !words.is_empty()).collect();
    let words = (&*ui.name, ui.title.text.trim(), ui.hint.text.trim());
    if let Some(param) = &ui.setting {
        let edit = &ui.default_words;
        let written = write_words(&draft::inlines(edit, 0..edit.text.len()));
        let default = if ui.default.is_empty() {
            &written
        } else {
            &ui.default
        };
        let default = match default.is_empty() {
            true => Value::Null,
            false => default.as_str().into(),
        };
        return of_setting(param, (words.1, words.2), ui.required, &default);
    }
    write(
        ui.kind,
        words,
        ui.required,
        &choices,
        [ui.single, ui.pictures],
    )
}

fn title_wrong(ui: &Ui) -> Option<String> {
    let count = ui.title.text.trim().chars().count();
    if count == 0 {
        return ui.tried.then(|| REQUIRED.to_owned());
    }
    (count > LONGEST).then(|| format!("A question can have at most {LONGEST} characters."))
}

fn choices_wrong(ui: &Ui) -> Option<String> {
    if KINDS[ui.kind].choices.is_empty() || ui.setting.is_some() {
        return None;
    }
    let words = ui.choices.iter().map(|(_, edit)| edit.text.trim());
    let mut words: Vec<&str> = words.filter(|words| !words.is_empty()).collect();
    if words
        .iter()
        .any(|words| words.chars().count() > LONGEST_CHOICE)
    {
        return Some(format!(
            "An option can have at most {LONGEST_CHOICE} characters."
        ));
    }
    let count = words.len();
    if count == 0 {
        return ui.tried.then(|| "An option label is required.".to_owned());
    }
    words.sort_unstable();
    words.dedup();
    (words.len() < count).then(|| "Two options are the same.".to_owned())
}

/// Keeps the question. Returns whether it is complete.
fn keep(s: &mut State) -> bool {
    s.builder.question.tried = true;
    let ui = &s.builder.question;
    if title_wrong(ui).is_some() || choices_wrong(ui).is_some() {
        return false;
    }
    let question = now(s);
    let at = s.builder.question.at;
    let mut all = items(&mut s.builder.step.step, "fields");
    match at.and_then(|at| all.get_mut(at)) {
        Some(known) => *known = question,
        None => all.push(question),
    }
    set_items(s, "fields", all);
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

fn choose_kind(s: &mut State, tx: &mut Tx) {
    let now = s.builder.question.kind;
    let mut rows: Vec<Row> = Vec::new();
    // Slack shows the one for files before the ones for people.
    let order = (0..7).chain([FILES]).chain(7..FILES);
    for (at, kind) in order.map(|at| (at, &KINDS[at])) {
        if kind.line {
            rows.push(Row::Line);
        }
        let item = Item::new(kind.name, kind.icon, move |s, tx| {
            let ui = &mut s.builder.question;
            ui.kind = at;
            if !KINDS[at].choices.is_empty() && ui.choices.is_empty() {
                add_choice(s, tx);
            }
        });
        rows.push(item.checked(at == now).into());
    }
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, "question-kind", Side::Bottom, Align::Start);
    menus::width(s, 464.0);
}

fn add_choice(s: &mut State, tx: &mut Tx) {
    let id = fresh_id();
    tx.focus_when_shown(format!("choice-{id}"), false);
    s.builder.question.choices.push((id, TextEdit::default()));
}

/// A line of text with the count of characters that are left while the user writes in it.
pub fn counted(
    s: &State,
    key: String,
    (label, hint): (&str, &str),
    edit: &TextEdit,
    longest: usize,
    wrong: bool,
    of: impl for<'a> Fn(&'a mut State) -> Option<&'a mut TextEdit> + 'static,
) -> El {
    let left = longest as i64 - edit.text.chars().count() as i64;
    let color = if left < 0 {
        theme::danger()
    } else {
        theme::muted()
    };
    let (own, shown) = (key.clone(), key.clone());
    row()
        .w_full()
        .h(36.0)
        .pr(12.0)
        .center_y()
        .radius(8.0)
        .border(
            1.0,
            if wrong {
                theme::danger()
            } else {
                theme::input_edge()
            },
        )
        .focus_within_ring(1.0, -1.0, theme::link())
        .child(ui::glow(&key))
        .child(
            text_input(edit, theme::BODY)
                .key(key)
                .label(label.to_owned())
                .single_line()
                .no_focus_ring()
                .color(theme::text())
                .placeholder(hint.to_owned(), theme::faint())
                .grow(1.0)
                .shrink()
                .h(34.0)
                .px(12.0)
                .align_y(Align::Center)
                .on_edit_opt(of)
                .on_focus_change(move |s: &mut State, on: bool, _: &mut Tx| {
                    if on {
                        s.builder.counted = Some(own.clone());
                    } else if s.builder.counted.as_ref() == Some(&own) {
                        s.builder.counted = None;
                    }
                }),
        )
        .children(
            (left < 0 || s.builder.counted.as_ref() == Some(&shown))
                .then(|| text(left.to_string()).font(theme::LABEL).color(color)),
        )
}

fn choice(s: &State, at: usize) -> El {
    let ui = &s.builder.question;
    let (id, edit) = &ui.choices[at];
    let (last, id) = (at + 1 == ui.choices.len(), id.clone());
    let key = format!("choice-more-{id}");
    let anchor = key.clone();
    let name = format!("List item {}", at + 1);
    let field = counted(
        s,
        format!("choice-{id}"),
        (&name, &name),
        edit,
        LONGEST_CHOICE,
        false,
        move |s| Some(&mut s.builder.question.choices.get_mut(at)?.1),
    );
    let count = ui.choices.len();
    let field = field.on_key_preview(move |s: &mut State, event: &rune::KeyEvent, tx: &mut Tx| {
        // Enter goes on with the next choice, as in a list.
        let more = event.key == rune::Key::Enter && last;
        if more && s.builder.question.choices[at].1.text.trim().is_empty() {
            return false;
        }
        if more {
            add_choice(s, tx);
        }
        more
    });
    row()
        .key(format!("choice-row-{id}"))
        .w_full()
        .gap(6.0)
        .center_y()
        .child(el().grow(1.0).w(0.0).child(field))
        .child(
            ui::plain_button(key, "More actions")
                .size(36.0, 36.0)
                .radius(8.0)
                .border(1.0, theme::edge())
                .hover_fill(theme::hover())
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    let turn = |change: fn(&mut Vec<(String, TextEdit)>, usize)| {
                        move |s: &mut State, _: &mut Tx| change(&mut s.builder.question.choices, at)
                    };
                    let up = turn(|all, at| all.swap(at - 1, at));
                    let down = turn(|all, at| all.swap(at, at + 1));
                    let rows = vec![
                        Item::plain("Move above", up).off(at == 0).into(),
                        Item::plain("Move below", down).off(at + 1 >= count).into(),
                        Row::Line,
                        Item::plain(
                            "Delete",
                            turn(|all, at| {
                                all.remove(at);
                            }),
                        )
                        .danger()
                        .into(),
                    ];
                    menus::show(s, rows, [0.0; 2], tx);
                    menus::beside(s, anchor.clone(), Side::Bottom, Align::End);
                    menus::width(s, 180.0);
                })
                .child(Icon::Dots.el(18.0, theme::text())),
        )
}

pub fn view(s: &State) -> El {
    let ui = &s.builder.question;
    let count = s.builder.step.step.questions().count();
    let kind = &KINDS[ui.kind];
    let (title_wrong, choices_wrong) = (title_wrong(ui), choices_wrong(ui));
    let title = counted(
        s,
        "question-title".into(),
        ("Your question", ""),
        &ui.title,
        LONGEST,
        title_wrong.is_some(),
        |s| Some(&mut s.builder.question.title),
    );
    let hint = ui::labeled_field("question-hint", "", kind.hint, &ui.hint, |s| {
        Some(&mut s.builder.question.hint)
    });
    let mut body = vec![
        titled("Your question", false, title_wrong.as_deref(), title),
        titled(
            "Question type",
            false,
            None,
            ui::picker("question-kind", kind.icon, kind.name).on_press(choose_kind),
        ),
        col()
            .w_full()
            .gap(6.0)
            .child(titled("Hint", true, None, hint))
            .child(quiet(
                "Hint text will appear below the question, just like this text.",
                theme::muted(),
            )),
        check(
            "question-required",
            "Make this required",
            ui.required,
            |s, _| {
                let ui = &mut s.builder.question;
                ui.required = !ui.required;
            },
        ),
    ];
    if let Some(param) = &ui.setting {
        body.insert(0, fetch::field_view(s));
        body.insert(2, fetch::default_view(s, param));
        let kind = ui::picker("question-kind", kind.icon, kind.name);
        let kind = kind.disabled(true).opacity(0.6);
        body[3] = titled("Question type", false, None, kind).child(fetch::kind_hint());
    }
    if !kind.choices.is_empty() && ui.setting.is_none() {
        body.push(spacer_line());
        let rows = (0..ui.choices.len()).map(|at| choice(s, at));
        let add = ui::small_button("add-choice", "", Look::Plain)
            .label("Add Option")
            .radius(8.0)
            .h(36.0)
            .gap(4.0)
            .child(Icon::Plus.el(16.0, theme::text()))
            .child(
                text("Add Option")
                    .font(theme::BODY_BOLD)
                    .color(theme::text()),
            )
            .on_press(add_choice);
        let all = col()
            .w_full()
            .items_start()
            .gap(8.0)
            .children(rows)
            .child(add);
        body.push(titled(kind.choices, false, choices_wrong.as_deref(), all));
    }
    if ui.kind == FILES {
        let pair =
            |options: [&str; 2]| options.map(|one| (one.to_owned(), one.to_owned())).to_vec();
        let (counts, kinds) = (["Single", "Multiple"], ["Any file type", PICTURES]);
        let count = super::form::choices(
            "question-files".into(),
            counts[usize::from(!ui.single)],
            pair(counts),
            false,
            move |s, one, _| s.builder.question.single = one == counts[0],
        );
        let kind = super::form::choices(
            "question-pictures".into(),
            kinds[usize::from(ui.pictures)],
            pair(kinds),
            false,
            move |s, one, _| s.builder.question.pictures = one == PICTURES,
        );
        body.push(spacer_line());
        body.push(titled(
            "How many files should they upload?",
            false,
            None,
            count,
        ));
        body.push(titled(
            "What file types should they upload?",
            false,
            None,
            kind,
        ));
    }
    let ready = title_wrong.is_none() && choices_wrong.is_none();
    let own = ui.setting.as_ref().map(|param| &*param.name);
    let last = own.is_some_and(|own| fetch::free(s, own).len() < 2);
    let empty = last || ui.title.text.trim().is_empty();
    let more = ui::button("another-question", "Add Another Question", Look::Plain);
    let ok = ui::button("builder-ok", "Done", Look::Primary);
    let foot = vec![
        if empty {
            ui::off(more).border(0.0, theme::CLEAR)
        } else {
            more.on_press(another)
        },
        spacer(),
        if ready {
            ok.default_button().on_press(done)
        } else {
            ui::off_button("builder-ok", "Done")
        },
    ];
    let name = format!("Question {}", ui.at.unwrap_or(count) + 1);
    frame(
        s,
        Frame {
            title: &name,
            about: None,
            top: None,
            back: Some(Rc::new(|s: &mut State, tx: &mut Tx| {
                show(s, Window::Step, tx)
            })),
            inner: true,
            body,
            foot,
        },
    )
}

// ---- the form ----

/// A question as an input of Block Kit, which draws it as people see it.
fn block(question: &Value) -> Value {
    let plain = |words: &str| json!({"type": "plain_text", "text": words, "emoji": true});
    let options: Vec<Value> = read_choices(question)
        .into_iter()
        .map(|(id, words)| json!({"text": plain(&words), "value": id}))
        .collect();
    let mut element = match kind_of(question) {
        0 => json!({"type": "plain_text_input"}),
        1 => json!({"type": "plain_text_input", "multiline": true}),
        2 => json!({"type": "rich_text_input"}),
        3 => json!({"type": "static_select", "options": options}),
        4 => json!({"type": "multi_static_select", "options": options}),
        5 => json!({"type": "checkboxes", "options": options}),
        6 => json!({"type": "radio_buttons", "options": options}),
        7 => json!({"type": "users_select"}),
        8 => json!({"type": "multi_users_select"}),
        9 => json!({"type": "channels_select"}),
        10 => json!({"type": "multi_channels_select"}),
        11 => json!({"type": "datepicker"}),
        12 => json!({"type": "datetimepicker"}),
        FILES => json!({"type": "file_input"}),
        _ => json!({"type": "number_input", "is_decimal_allowed": true}),
    };
    element["action_id"] = "preview".into();
    match kind_of(question) {
        3 | 4 | 7..=10 => element["placeholder"] = plain("Select an option"),
        11 => element["placeholder"] = plain("Select a date"),
        _ => {}
    }
    let mut out = json!({"type": "input", "block_id": question["name"], "element": element, "optional": question["is_required"] != true,
        "label": plain(question["title"].as_str().unwrap_or_default())});
    if let Some(hint) = question["description"]
        .as_str()
        .filter(|hint| !hint.is_empty())
    {
        out["hint"] = plain(hint);
    }
    out
}

pub fn preview(s: &State) -> El {
    let blocks: Value = s.builder.step.step.questions().map(block).collect();
    let content = taut_slack::body::parse(&blocks, "");
    let title = super::form::as_words(&super::form::now(s)["title"]["value"]);
    // No app has this window, and its fields tell nobody what the user chooses.
    let view = View {
        id: format!("{}{}", blocks::PREVIEW, s.builder.step.step.id),
        ..View::default()
    };
    let host = || Some(blocks::Host::View(&view));
    let fields = content.iter().filter_map(|block| match block {
        taut_slack::body::Block::Input {
            label,
            hint,
            optional,
            control,
        } => Some(blocks::input(s, host(), (label, hint, *optional), control)),
        _ => None,
    });
    let back = |s: &mut State, tx: &mut Tx| show(s, Window::Step, tx);
    frame(
        s,
        Frame {
            title: if title.is_empty() { "Form" } else { &title },
            about: None,
            top: None,
            back: Some(Rc::new(back)),
            inner: true,
            body: fields.collect(),
            foot: vec![
                text("This is just a preview")
                    .font(theme::BODY)
                    .color(theme::muted()),
                spacer(),
                ui::button("preview-back", "Back to Editing", Look::Plain).on_press(back),
            ],
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_keeps_its_kind_and_its_choices() {
        let choices = [
            ("1".to_owned(), "Paper".to_owned()),
            ("2".to_owned(), "Ink".to_owned()),
        ];
        for (at, kind) in KINDS.iter().enumerate() {
            let choices = if kind.choices.is_empty() {
                &[][..]
            } else {
                &choices
            };
            let out = write(at, ("n", "Title", "Hint"), true, choices, [at % 2 == 0; 2]);
            assert_eq!(kind_of(&out), at, "{}", kind.name);
            assert_eq!(read_choices(&out), choices, "{}", kind.name);
        }
    }

    #[test]
    fn a_question_for_files_is_what_slack_sends() {
        let sent = json!({"type": "array", "name": "n", "title": "Your papers", "description": "", "is_required": true,
            "items": {"type": "slack#/types/file_id", "allowed_filetypes_group": "ALL"}, "maxItems": 1});
        assert_eq!(
            write(FILES, ("n", "Your papers", ""), true, &[], [true, false]),
            sent
        );
    }

    #[test]
    fn a_dropdown_is_what_slack_sends() {
        let paper = json!([{"type": "rich_text", "elements": [{"type": "rich_text_section", "elements": [{"type": "text", "text": "Paper"}]}]}]);
        let out = write(
            3,
            ("n", "What?", ""),
            true,
            &[("1".into(), "Paper".into())],
            [false; 2],
        );
        let sent = json!({"type": "slack#/types/limited_rich_text", "name": "n", "title": "What?", "description": "", "is_required": true,
            "enum": [paper], "choices": [{"value": paper, "title": "Paper", "description": "Paper", "id": "1"}]});
        assert_eq!(out, sent);
    }
}
