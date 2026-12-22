//! The windows of the step that repeats others, and of the one that makes a collection for it.

use std::rc::Rc;

use rune::{Align, El, Side, TextEdit, Tx, col, el, row, text};
use serde_json::{Value, json};

use super::flow::{Function, Kind, Step, TYPES, is_token, read_words, write_words};
use super::{
    Frame, Window, cancel, close, form, frame, fresh_id, heading, main_button, pick, quiet,
    save_step, show, spacer_line, vars,
};
use crate::composer::draft;
use crate::icons::Icon;
use crate::menus::{self, Item};
use crate::overlay::Run;
use crate::state::State;
use crate::ui::{self, Look};
use crate::{theme, workflows};

/// How many items a loop goes over at most.
const MOST: usize = 50;

/// What can be in a collection: its name, its type, and the setting that holds the items.
const KINDS: [(&str, &str, &str); 3] = [
    ("User", "user_id", "user_ids"),
    ("Channel", "channel_id", "channel_ids"),
    ("Text", "string", "string_values"),
];
const TEXT: usize = 2;

#[derive(Default)]
pub struct Ui {
    step: Step,
    after: Option<String>,
    back: Option<Run>,
    /// What the collection holds, once the user chose it.
    kind: Option<usize>,
    /// The items: IDs, references or text. Each has a name of its own for its field.
    items: Vec<(String, TextEdit)>,
}

// ---- repeat ----

/// Opens the window for a new loop.
pub fn begin(s: &mut State, function: &Rc<Function>, after: &str, back: Option<Run>, tx: &mut Tx) {
    let mut step = Step {
        id: fresh_id(),
        kind: Kind::Loop,
        function: function.clone(),
        inputs: json!({}),
        ..Step::default()
    };
    // The collection that the step before it made is what people want.
    let known = vars(s, after, true);
    if let Some(var) = known
        .iter()
        .find(|var| var.from == after && var.fits("collection"))
    {
        step.over.clone_from(&var.id);
        step.item = full(&var.item);
    }
    enter(s, step, Some(after.to_owned()), back, Window::Repeat, tx);
}

pub fn edit(s: &mut State, step: &Step, tx: &mut Tx) {
    enter(s, step.clone(), None, None, Window::Repeat, tx);
}

/// Slack's whole name for a type.
fn full(kind: &str) -> String {
    match kind {
        "" | "string" | "number" => "string".to_owned(),
        kind => format!("{TYPES}{kind}"),
    }
}

fn enter(
    s: &mut State,
    step: Step,
    after: Option<String>,
    back: Option<Run>,
    window: Window,
    tx: &mut Tx,
) {
    s.builder.repeat = Ui {
        step,
        after,
        back,
        ..Ui::default()
    };
    show(s, window, tx);
    s.builder.first = now(s);
}

/// The step as the window shows it, to see whether the user changed it.
pub fn now(s: &State) -> Value {
    let ui = &s.builder.repeat;
    match ui.step.kind {
        Kind::Loop => json!(ui.step.over),
        _ => gathered(ui),
    }
}

fn choose_over(s: &mut State, tx: &mut Tx) {
    let ui = &s.builder.repeat;
    let vars = match &ui.after {
        Some(after) => vars(s, after, true),
        None => vars(s, &ui.step.id, false),
    };
    let want = pick::Want {
        kind: "collection".into(),
        chosen: vec![ui.step.over.clone()],
        vars: vars.clone(),
        ..pick::Want::default()
    };
    let then = move |s: &mut State, id: String, _: &mut Tx| {
        let var = vars.iter().find(|var| var.id == id);
        let step = &mut s.builder.repeat.step;
        // A user group is a collection of people.
        step.item = full(var.map_or("user_id", |var| &var.item));
        step.over = id;
    };
    pick::open(s, "repeat-over", want, Rc::new(then), tx);
}

fn save(s: &mut State, _: &mut Tx) {
    let ui = &s.builder.repeat;
    let (mut step, after) = (ui.step.clone(), ui.after.clone());
    if step.kind != Kind::Loop {
        step.inputs = gathered(ui);
    }
    let title = step.function.title.clone();
    let new = after.is_some();
    save_step(s, &step, after.as_deref(), move |s, tx| {
        close(s, tx);
        if new {
            s.toast(format!("\"{title}\" step added"), tx);
        }
    });
}

fn hinted(label: &str, field: El, hint: &str) -> El {
    col()
        .w_full()
        .gap(6.0)
        .child(heading(label, false))
        .child(field)
        .child(quiet(hint, theme::muted()))
}

fn window(s: &State, body: Vec<El>, ready: bool) -> El {
    let ui = &s.builder.repeat;
    frame(
        s,
        Frame {
            title: &ui.step.function.title,
            about: None,
            top: None,
            back: ui.back.clone(),
            inner: false,
            body,
            foot: vec![cancel(), main_button(s, "Save", ready, save)],
        },
    )
}

pub fn view(s: &State) -> El {
    let over = &s.builder.repeat.step.over;
    let field = pick::field(
        s,
        "repeat-over",
        "collection",
        over,
        "Select a collection",
        false,
    );
    let field = hinted(
        "Repeat for each item in",
        field.on_press(choose_over),
        "Subsequent steps will be repeated for each item in the collection",
    );
    window(s, vec![field], !over.is_empty())
}

// ---- a collection ----

pub fn begin_gather(
    s: &mut State,
    function: &Rc<Function>,
    after: &str,
    back: Option<Run>,
    tx: &mut Tx,
) {
    let step = Step {
        id: fresh_id(),
        function: function.clone(),
        inputs: json!({}),
        ..Step::default()
    };
    enter(s, step, Some(after.to_owned()), back, Window::Gather, tx);
}

pub fn edit_gather(s: &mut State, step: &Step, tx: &mut Tx) {
    enter(s, step.clone(), None, None, Window::Gather, tx);
    let kind = step.input("slack_type").as_str().unwrap_or_default();
    let kind = KINDS
        .iter()
        .position(|(_, short, _)| super::flow::short(kind) == *short);
    let order = ["collection_order", kind.map_or("", |at| KINDS[at].2)];
    let items = order
        .iter()
        .find_map(|name| step.input(name).as_array().filter(|all| !all.is_empty()));
    let items: Vec<_> = items
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|one| (fresh_id(), draft::paragraph(s, &read_words(one))))
        .collect();
    let ui = &mut s.builder.repeat;
    (ui.kind, ui.items) = (kind, items);
    s.builder.first = now(s);
}

fn words(edit: &TextEdit) -> String {
    write_words(&draft::inlines(edit, 0..edit.text.len()))
}

/// The settings of the collection. A user group has a list of its own beside the people.
fn gathered(ui: &Ui) -> Value {
    let Some(kind) = ui.kind else {
        return json!({});
    };
    let items = ui.items.iter().map(|(_, edit)| words(edit));
    let items: Vec<String> = items.filter(|one| !one.is_empty()).collect();
    let (_, short, name) = KINDS[kind];
    let mut out =
        json!({"slack_type": {"value": full(short)}, "collection_order": {"value": items}});
    let (groups, rest): (Vec<_>, Vec<_>) = items
        .into_iter()
        .partition(|one| name == "user_ids" && one.starts_with('S'));
    out[name] = json!({ "value": rest });
    if !groups.is_empty() {
        out["usergroup_ids"] = json!({ "value": groups });
    }
    out
}

/// How many items the collection has. A user group counts as its members.
fn count(s: &State) -> usize {
    let ui = &s.builder.repeat;
    let store = s.store();
    let of = |(_, edit): &(String, TextEdit)| {
        let value = words(edit);
        let group = store.usergroup(&value);
        match group.filter(|_| ui.kind == Some(0)) {
            Some(group) => (group.count as usize).max(1),
            None => usize::from(!value.is_empty()),
        }
    };
    ui.items.iter().map(of).sum()
}

fn add(s: &mut State, tx: &mut Tx) {
    let id = fresh_id();
    tx.focus_when_shown(format!("item-{id}"), false);
    s.builder.repeat.items.push((id, TextEdit::default()));
}

/// The variables that fit in the collection.
fn known(s: &State) -> Vec<super::flow::Var> {
    let ui = &s.builder.repeat;
    match &ui.after {
        Some(after) => vars(s, after, true),
        None => vars(s, &ui.step.id, false),
    }
}

fn item(s: &State, at: usize, kind: usize) -> El {
    let (id, edit) = &s.builder.repeat.items[at];
    let key = format!("item-{id}");
    let find = {
        let id = id.clone();
        move |s: &mut State| {
            s.builder
                .repeat
                .items
                .iter()
                .position(|(one, _)| *one == id)
        }
    };
    let field = if kind == TEXT {
        let of = find.clone();
        let line = form::line(s, &key, "Text", "", edit, false, move |s| {
            let at = of(s)?;
            Some(&mut s.builder.repeat.items.get_mut(at)?.1)
        });
        let (to, find) = (key.clone(), find.clone());
        row()
            .w_full()
            .gap(6.0)
            .center_y()
            .child(el().grow(1.0).w(0.0).child(line))
            .child(form::insert_button(&key, move |s, tx| {
                let (vars, find) = (known(s), find.clone());
                form::insert_into(
                    s,
                    &to,
                    ("string", vars),
                    move |s| {
                        let at = find(s)?;
                        Some(&mut s.builder.repeat.items.get_mut(at)?.1)
                    },
                    tx,
                );
            }))
    } else {
        let value = words(edit);
        let of = if kind == 0 { "member" } else { "channel_id" };
        let hint = ["Select a user", "Select a channel"][kind];
        let (to, find) = (key.clone(), find.clone());
        pick::field(s, &key, of, &value, hint, false).on_press(move |s: &mut State, tx: &mut Tx| {
            let want = pick::Want {
                kind: of.into(),
                vars: known(s),
                chosen: vec![value.clone()],
                ..pick::Want::default()
            };
            let find = find.clone();
            let then = move |s: &mut State, id: String, _: &mut Tx| {
                let edit = if is_token(&id) {
                    draft::paragraph(s, &read_words(&id))
                } else {
                    TextEdit::new(id)
                };
                if let Some(at) = find(s) {
                    s.builder.repeat.items[at].1 = edit;
                }
            };
            pick::open(s, to.clone(), want, Rc::new(then), tx);
        })
    };
    let more = format!("item-more-{id}");
    let anchor = more.clone();
    row()
        .key(format!("item-row-{id}"))
        .w_full()
        .gap(4.0)
        .center_y()
        .child(el().grow(1.0).w(0.0).child(field))
        .children((s.builder.repeat.items.len() > 1).then(|| {
            ui::icon_button(more, "More actions", Icon::Dots).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    let find = find.clone();
                    let delete = move |s: &mut State, _: &mut Tx| {
                        if let Some(at) = find(s) {
                            s.builder.repeat.items.remove(at);
                        }
                    };
                    menus::show(
                        s,
                        vec![Item::plain("Delete", delete).danger().into()],
                        [0.0; 2],
                        tx,
                    );
                    menus::beside(s, anchor.clone(), Side::Bottom, Align::End);
                    menus::width(s, 160.0);
                },
            )
        }))
}

pub fn gather_view(s: &State) -> El {
    let ui = &s.builder.repeat;
    let name = ui.kind.map(|kind| KINDS[kind].0);
    let list = KINDS
        .iter()
        .map(|(name, ..)| ((*name).to_owned(), (*name).to_owned()));
    let choose = |s: &mut State, name: String, tx: &mut Tx| {
        let kind = KINDS.iter().position(|(one, ..)| *one == name);
        if s.builder.repeat.kind != kind {
            s.builder.repeat.kind = kind;
            s.builder.repeat.items.clear();
            add(s, tx);
        }
    };
    let field = match name {
        Some(name) => form::choices("gather-kind".into(), name, list.collect(), false, choose),
        None => form::choices_or(
            "gather-kind".into(),
            "",
            "Select item type",
            list.collect(),
            false,
            choose,
        ),
    };
    let mut body = vec![hinted(
        "What type of collection do you want to create?",
        field,
        "Your collection will be available as a variable to use in next steps",
    )];
    let count = count(s);
    if let Some(kind) = ui.kind {
        let left = MOST.saturating_sub(count);
        let label = format!("Add {}", KINDS[kind].0);
        let empty = ui.items.iter().any(|(_, edit)| words(edit).is_empty());
        let more = ui::small_button("gather-add", "", Look::Plain)
            .label(label.clone())
            .h(36.0)
            .radius(8.0)
            .gap(4.0)
            .child(Icon::Plus.el(16.0, theme::text()))
            .child(text(label).font(theme::BODY_BOLD).color(theme::text()));
        let more = if empty || left == 0 {
            ui::off(more).border(0.0, theme::CLEAR)
        } else {
            more.on_press(add)
        };
        let about = format!(
            "You can add up to {left} more {} to the collection ({count} of {MOST})",
            if left == 1 { "item" } else { "items" },
        );
        let head = col()
            .w_full()
            .child(heading("Collection items", false))
            .child(workflows::words(&about, theme::BODY, theme::muted()));
        let items = (0..ui.items.len()).map(|at| item(s, at, kind));
        body.push(spacer_line());
        body.push(
            col()
                .w_full()
                .items_start()
                .gap(8.0)
                .child(head)
                .children(items)
                .child(more.mt(8.0)),
        );
    }
    window(s, body, count > 0 && count <= MOST)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_groups_stand_beside_the_people() {
        let mut ui = Ui {
            kind: Some(0),
            ..Ui::default()
        };
        for id in ["U1", "S1", "", "U2"] {
            ui.items.push((id.to_owned(), TextEdit::new(id)));
        }
        assert_eq!(
            gathered(&ui),
            json!({"slack_type": {"value": "slack#/types/user_id"}, "user_ids": {"value": ["U1", "U2"]},
                "usergroup_ids": {"value": ["S1"]}, "collection_order": {"value": ["U1", "S1", "U2"]}})
        );
        // Words that start with the same letter stay words.
        ui.kind = Some(TEXT);
        assert_eq!(gathered(&ui)["string_values"]["value"][1], "S1");
    }
}
