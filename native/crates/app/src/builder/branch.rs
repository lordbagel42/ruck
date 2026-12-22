//! The window for a branch: its rule, name and colour.

use std::rc::Rc;

use rune::{Align, El, TextEdit, Tx, col, el, row};
use serde_json::{Value, json};
use taut_slack::body::{self, Inline};

use super::flow::{
    CASE, Function, Kind, Rule, SWITCH, Step, Var, is_token, read_words, write_words,
};
use super::form::{as_words, choices, insert_button, insert_into, line};
use super::{
    Frame, REQUIRED, Window, cancel, close, frame, fresh_id, main_button, missing, note, pick,
    quiet, said, save_step, show, titled, vars,
};
use crate::composer::{self, draft};
use crate::icons::Icon;
use crate::state::State;
use crate::{emoji_picker, theme, ui};

/// The choice for a branch that runs when no other one does. Slack stores it without a rule.
const FALLBACK: &str = "fallback";
/// Slack's name for each colour, the word that people read, and the colour itself.
const COLORS: [(&str, &str, u32); 6] = [
    ("gray", "Default", 0),
    ("tomato", "Red", 0xae_44_22),
    ("sunflower", "Yellow", 0xb3_82_00),
    ("jade", "Green", 0x17_7e_56),
    ("lagoon", "Blue", 0x0a_77_a7),
    ("indigo", "Indigo", 0x33_49_ab),
];
const OPERATORS: [(&str, &str); 12] = [
    ("EQUALS", "equals"),
    ("NOT_EQUALS", "is not equal to"),
    ("IS_EMPTY_OR_NULL", "is empty"),
    ("IS_NOT_EMPTY_OR_NULL", "is not empty"),
    ("CONTAINS", "contains"),
    ("DOES_NOT_CONTAIN", "does not contain"),
    ("RICH_TEXT_CONTAINS", "contains"),
    ("RICH_TEXT_DOES_NOT_CONTAIN", "does not contain"),
    ("GREATER_THAN", "is greater than"),
    ("LESS_THAN", "is less than"),
    ("GREATER_THAN_OR_EQUAL", "is greater than or equal to"),
    ("LESS_THAN_OR_EQUAL", "is less than or equal to"),
];

/// Where a new branch goes.
#[derive(Clone, Default)]
enum Place {
    /// It is there already.
    #[default]
    Known,
    /// The first one, after this step. Its switch comes with it.
    First(String),
    /// After this branch.
    After(String),
}

#[derive(Default)]
pub struct Ui {
    step: Step,
    place: Place,
    target: String,
    operator: String,
    /// The value, where the user types it.
    typed: TextEdit,
    /// The value, where the user picks it.
    picked: String,
    name: TextEdit,
    tried: bool,
}

pub fn operator(id: &str) -> &'static str {
    // Slack's names come with and without the last letter.
    let same = |known: &str| known == id || id.strip_suffix('S') == Some(known);
    let mut all = OPERATORS.iter();
    all.find(|(known, _)| same(known))
        .map_or("matches", |(_, label)| label)
}

fn variable(s: &State, target: &str) -> Option<Var> {
    let flow = s.builder.flow.as_ref()?;
    flow.var(s.builder.trigger.as_deref(), target)
}

/// The type of what a rule looks at.
pub fn kind(s: &State, target: &str) -> String {
    let Some(var) = variable(s, target) else {
        return String::new();
    };
    match &*var.kind {
        "user_context" => "user_id".to_owned(),
        "array" => var.item,
        _ => var.kind,
    }
}

/// The comparisons that fit a type.
fn operators(kind: &str) -> &'static [usize] {
    match kind {
        "rich_text" | "expanded_rich_text" => &[2, 3, 6, 7],
        "array" => &[2, 3, 4, 5],
        "string" | "" => &[0, 1, 2, 3, 4, 5],
        "number" | "integer" | "date" | "timestamp" => &[0, 1, 2, 3, 8, 9, 10, 11],
        _ => &[0, 1, 2, 3],
    }
}

fn is_test(operator: &str) -> bool {
    operator.ends_with("EMPTY_OR_NULL")
}

/// Whether the user picks the value, out of the people or channels or out of the answers.
fn picks(s: &State, target: &str) -> bool {
    let choices = variable(s, target).is_some_and(|var| !var.choices.is_empty());
    let known = [
        "user_id",
        "channel_id",
        "usergroup_id",
        "list_id",
        "canvas_id",
    ];
    choices || known.contains(&&*kind(s, target))
}

// ---- opening ----

/// Opens the window for the first branch after a step.
pub fn begin(s: &mut State, after: &str, tx: &mut Tx) {
    enter(s, new(), Place::First(after.to_owned()), tx);
}

/// Opens the window for one more branch, after another one.
pub fn another(s: &mut State, after: &str, tx: &mut Tx) {
    enter(s, new(), Place::After(after.to_owned()), tx);
}

pub fn edit(s: &mut State, step: &Step, tx: &mut Tx) {
    enter(s, step.clone(), Place::Known, tx);
}

fn function(id: &str) -> Rc<Function> {
    Rc::new(Function {
        id: id.to_owned(),
        ..Function::default()
    })
}

fn new() -> Step {
    Step {
        id: fresh_id(),
        kind: Kind::Case,
        function: function(CASE),
        color: "gray".to_owned(),
        ..Step::default()
    }
}

fn enter(s: &mut State, step: Step, place: Place, tx: &mut Tx) {
    let rule = step.rule.clone();
    let known = matches!(place, Place::Known);
    let value = rule.as_ref().map(|rule| as_words(&rule.value));
    let value = value.unwrap_or_default();
    let name = body::mrkdwn(&body::escape(&step.name));
    let name = match &name[..] {
        [body::Block::Text(items)] => items.clone(),
        _ => read_words(&step.name),
    };
    s.builder.branch = Ui {
        target: match &rule {
            Some(rule) => rule.target.clone(),
            None if known => FALLBACK.to_owned(),
            None => String::new(),
        },
        operator: rule.map(|rule| rule.operator).unwrap_or_default(),
        typed: draft::paragraph(s, &read_words(&value)),
        picked: value,
        name: draft::paragraph(s, &name),
        step,
        place,
        tried: false,
    };
    show(s, Window::Branch, tx);
    tx.focus_when_shown("branch-target", false);
    s.builder.first = now(s);
}

// ---- saving ----

fn written(s: &State) -> Step {
    let ui = &s.builder.branch;
    let mut step = ui.step.clone();
    // Slack keeps the name as text, with the codes of the emoji.
    let name = draft::inlines(&ui.name, 0..ui.name.text.len());
    let name = name.iter().map(|item| match item {
        Inline::Emoji(name) => format!(":{name}:"),
        other => write_words(std::slice::from_ref(other)),
    });
    step.name = name.collect::<Vec<_>>().concat().trim().to_owned();
    step.rule = (ui.target != FALLBACK).then(|| {
        let value = if is_test(&ui.operator) {
            Value::Null
        } else if picks(s, &ui.target) {
            ui.picked.clone().into()
        } else {
            write_words(&draft::inlines(&ui.typed, 0..ui.typed.text.len())).into()
        };
        Rule {
            target: ui.target.clone(),
            operator: ui.operator.clone(),
            value,
        }
    });
    step.inputs = match &step.rule {
        Some(rule) => json!({"target": {"value": rule.target}}),
        None => json!({}),
    };
    step
}

/// The branch as the window shows it.
pub fn now(s: &State) -> Value {
    written(s).write(false)
}

fn wrong(step: &Step) -> [Option<&'static str>; 3] {
    let Some(rule) = &step.rule else {
        return [None; 3];
    };
    let needs = |empty: bool| empty.then_some(REQUIRED);
    let no_value = !is_test(&rule.operator) && as_words(&rule.value).is_empty();
    [
        needs(rule.target.is_empty()),
        needs(rule.operator.is_empty()),
        needs(no_value),
    ]
}

fn save(s: &mut State, _: &mut Tx) {
    s.builder.branch.tried = true;
    let step = written(s);
    if wrong(&step).iter().any(Option::is_some) {
        return;
    }
    let done = |s: &mut State, tx: &mut Tx| close(s, tx);
    match s.builder.branch.place.clone() {
        Place::Known => save_step(s, &step, None, done),
        Place::After(after) => save_step(s, &step, Some(&after), done),
        Place::First(after) => {
            let switch = Step {
                id: fresh_id(),
                kind: Kind::Switch,
                function: function(SWITCH),
                inputs: json!({}),
                ..Step::default()
            };
            let (id, before) = (switch.id.clone(), after.clone());
            save_step(s, &switch, Some(&before), move |s, _| {
                // Slack's client names the step before the switch. Without one, or at the start of
                // another branch, only the switch itself says where the branch goes.
                let flow = s.builder.flow.as_ref();
                let before = flow.and_then(|flow| flow.step(&after));
                let plain = before.is_some_and(|step| step.kind == Kind::Step);
                let place = if plain { &after } else { &id };
                save_step(s, &step, Some(place), done);
            });
        }
    }
}

// ---- drawing ----

fn set_target(s: &mut State, target: String) {
    if s.builder.branch.target == target {
        return;
    }
    let of = variable(s, &target).map(|var| var.kind).unwrap_or_default();
    let ui = &mut s.builder.branch;
    ui.target = target;
    let fits = |at: &usize| OPERATORS[*at].0 == ui.operator;
    if !operators(&of).iter().any(fits) {
        ui.operator.clear();
    }
    ui.picked.clear();
    ui.typed = TextEdit::default();
}

fn known(s: &State) -> Vec<Var> {
    let ui = &s.builder.branch;
    let all = match &ui.place {
        Place::Known => vars(s, &ui.step.id, false),
        Place::First(after) => vars(s, after, true),
        // The other branch did not run.
        Place::After(after) => vars(s, after, false),
    };
    // Nothing can be said about a message or a press.
    let not = ["message_context", "interactivity", "blocks", "object"];
    let fits = |var: &Var| !not.contains(&&*var.kind);
    all.into_iter().filter(fits).collect()
}

fn target_field(s: &State, wrong: bool) -> El {
    let ui = &s.builder.branch;
    let shown = if ui.target == FALLBACK {
        ui::select("branch-target", "Fallback")
    } else {
        pick::field(s, "branch-target", "", &ui.target, "Select target", wrong)
    };
    shown.on_press(|s: &mut State, tx: &mut Tx| {
        let ui = &s.builder.branch;
        let flow = s.builder.flow.as_ref();
        let place = match &ui.place {
            Place::Known => Some(&ui.step.id),
            Place::After(after) => Some(after),
            Place::First(_) => None,
        };
        // One branch for everything else is enough.
        let others = place.and_then(|id| flow?.beside(id)).unwrap_or_default();
        let taken = others
            .iter()
            .any(|other| other.rule.is_none() && other.id != ui.step.id);
        let want = pick::Want {
            vars: known(s),
            chosen: vec![ui.target.clone()],
            first: (!taken).then(|| {
                let about = "No other branch rules are met";
                (FALLBACK.to_owned(), "Fallback".to_owned(), about.to_owned())
            }),
            ..pick::Want::default()
        };
        let then = |s: &mut State, id: String, _: &mut Tx| set_target(s, id);
        pick::open(s, "branch-target", want, Rc::new(then), tx);
    })
}

fn value_field(s: &State, wrong: bool) -> El {
    let ui = &s.builder.branch;
    let var = variable(s, &ui.target).unwrap_or_default();
    let of = kind(s, &ui.target);
    if !var.choices.is_empty() && !is_token(&ui.picked) {
        let list = var.choices.into_iter().map(|one| (one.clone(), one));
        return choices(
            "branch-value".into(),
            &ui.picked,
            list.collect(),
            wrong,
            |s, value, _| s.builder.branch.picked = value,
        );
    }
    if picks(s, &ui.target) {
        return pick::field(
            s,
            "branch-value",
            &of,
            &ui.picked,
            "Choose an option…",
            wrong,
        )
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let want = pick::Want {
                kind: of.clone(),
                vars: known(s),
                chosen: vec![s.builder.branch.picked.clone()],
                ..pick::Want::default()
            };
            let then = |s: &mut State, id: String, _: &mut Tx| s.builder.branch.picked = id;
            pick::open(s, "branch-value", want, Rc::new(then), tx);
        });
    }
    let field = line(s, "branch-value", "Value", "", &ui.typed, wrong, |s| {
        Some(&mut s.builder.branch.typed)
    });
    row()
        .w_full()
        .gap(6.0)
        .center_y()
        .child(el().grow(1.0).w(0.0).child(field))
        .child(insert_button("branch-value", move |s, tx| {
            let vars = known(s);
            let fits = (&*of, vars);
            insert_into(
                s,
                "branch-value",
                fits,
                |s| Some(&mut s.builder.branch.typed),
                tx,
            );
        }))
}

fn rule(s: &State, wrong: [Option<&'static str>; 3]) -> El {
    let ui = &s.builder.branch;
    let mut out = col()
        .w_full()
        .gap(6.0)
        .child(target_field(s, wrong[0].is_some()));
    if !ui.target.is_empty() && ui.target != FALLBACK {
        let kind = variable(s, &ui.target)
            .map(|var| var.kind)
            .unwrap_or_default();
        let list = operators(&kind).iter().map(|at| {
            let (id, label) = OPERATORS[*at];
            (id.to_owned(), label.to_owned())
        });
        // The menu knows `…_OR_EQUALS` without its last letter.
        let now = match ui.operator.strip_suffix("_OR_EQUALS") {
            Some(start) => format!("{start}_OR_EQUAL"),
            None => ui.operator.clone(),
        };
        let field = choices(
            "branch-operator".into(),
            &now,
            list.collect(),
            wrong[1].is_some(),
            |s, id, _| s.builder.branch.operator = id,
        );
        out = out.child(field);
        if !ui.operator.is_empty() && !is_test(&ui.operator) {
            out = out.child(value_field(s, wrong[2].is_some()));
        }
    }
    let first = wrong.into_iter().flatten().next();
    titled(
        "Only continue if",
        false,
        None,
        out.children(first.map(missing)),
    )
}

fn name_field(s: &State) -> El {
    let ui = &s.builder.branch;
    let input = composer::rich_input(s, &ui.name)
        .single_line()
        .key("branch-name")
        .label("Branch name")
        .placeholder("Ex: 🐛 Bug report", theme::faint())
        .no_focus_ring()
        .w_full()
        .h(38.0)
        .px(12.0)
        .align_y(Align::Center)
        .on_edit_opt(|s: &mut State| Some(&mut s.builder.branch.name));
    let emoji = ui::icon_button("branch-emoji", "Emoji", Icon::Smile).on_press(
        |s: &mut State, tx: &mut Tx| {
            let then = |s: &mut State, name: String, tx: &mut Tx| {
                if let Some((id, label)) = draft::pill(s, &Inline::Emoji(name)) {
                    s.builder.branch.name.insert_pill(id, &label);
                }
                tx.focus("branch-name", false);
            };
            let target = emoji_picker::Target::Ask(emoji_picker::Then(Rc::new(then)));
            emoji_picker::open(s, target, "branch-emoji", tx);
        },
    );
    let field = col()
        .w_full()
        .radius(8.0)
        .border(1.0, theme::input_edge())
        .focus_within_ring(2.0, -1.0, theme::link())
        .child(input)
        .child(row().w_full().px(5.0).pb(5.0).child(emoji));
    col()
        .w_full()
        .gap(6.0)
        .child(titled("Branch name", true, None, field))
        .child(quiet(
            "Name your branch, so it’s easy for you to remember",
            theme::muted(),
        ))
}

fn color_field(s: &State) -> El {
    let ui = &s.builder.branch;
    let dots = COLORS.iter().map(|(name, label, color)| {
        let on = ui.step.color == *name;
        let fill = match color {
            0 => theme::surface(),
            color => theme::hex(*color),
        };
        ui::plain_button(format!("branch-color-{name}"), label)
            .role("radio")
            .checked(on)
            .size(24.0, 24.0)
            .radius(12.0)
            .border(2.0, if on { theme::muted() } else { theme::CLEAR })
            .on_press(move |s: &mut State| s.builder.branch.step.color = (*name).to_owned())
            .child(
                el().size(18.0, 18.0)
                    .radius(9.0)
                    .fill(fill)
                    .border(1.0, theme::border()),
            )
    });
    let dots = row().role("radiogroup").gap(8.0).ml(-3.0).children(dots);
    titled("Custom color", true, None, dots)
}

pub fn view(s: &State) -> El {
    let ui = &s.builder.branch;
    let known = matches!(ui.place, Place::Known);
    let wrongs = wrong(&written(s));
    let ready = !ui.target.is_empty() && !(ui.tried && wrongs.iter().any(Option::is_some));
    let shown = if ui.tried { wrongs } else { [None; 3] };
    let about = said(
        s,
        "The workflow continues on the *first branch* where rules you define are met. You can have up to 15 custom rule branches.",
    );
    frame(
        s,
        Frame {
            title: if known { "Edit branch" } else { "Add a branch" },
            about: None,
            back: None,
            inner: false,
            body: vec![note(about), rule(s, shown), name_field(s), color_field(s)],
            foot: vec![cancel(), main_button(s, "Save", ready, save)],
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_operator_has_one_name_in_both_spellings() {
        assert_eq!(operator("LESS_THAN_OR_EQUAL"), "is less than or equal to");
        assert_eq!(operator("LESS_THAN_OR_EQUALS"), "is less than or equal to");
        assert_eq!(operator("EQUALS"), "equals");
        assert_eq!(operator("CONTAINS"), "contains");
    }

    #[test]
    fn a_rule_needs_each_part() {
        let step = |rule: Option<(&str, &str, &str)>| Step {
            rule: rule.map(|(target, operator, value)| Rule {
                target: target.into(),
                operator: operator.into(),
                value: value.into(),
            }),
            ..new()
        };
        let count = |step: &Step| wrong(step).iter().flatten().count();
        assert_eq!(count(&step(None)), 0, "the fallback has no rule");
        assert_eq!(count(&step(Some(("", "", "")))), 3);
        assert_eq!(count(&step(Some(("{{a}}", "EQUALS", "")))), 1);
        assert_eq!(count(&step(Some(("{{a}}", "IS_EMPTY_OR_NULL", "")))), 0);
    }
}
