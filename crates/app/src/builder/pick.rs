//! The list that a field of the builder opens: variables of the workflow, people, channels, user
//! groups, lists and canvases.

use std::rc::Rc;

use rune::{Align, Cursor, El, Key, KeyEvent, Side, TextEdit, Tx, col, el, row, text, text_input};
use taut_slack::Id;
use taut_slack::engine::Cmd;

use super::flow::{Function, Var, is_token};
use super::{Window, clear, label, load_files};
use crate::icons::Icon;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::switcher::{self, Target};
use crate::{theme, ui, workflows};

const SHOWN: usize = 50;

/// What to do with the choice: a reference to a variable, or an ID.
pub type Then = Rc<dyn Fn(&mut State, String, &mut Tx)>;

pub struct Pick {
    anchor: String,
    /// The short type that the field takes. Nothing offers only variables.
    kind: String,
    vars: Vec<Var>,
    /// The answers of a question with its own choices.
    choices: Vec<String>,
    /// A choice before all others: its value, its name, and what it does.
    first: Option<(String, String, String)>,
    chosen: Vec<String>,
    /// Whether the list stays open for more.
    many: bool,
    pub query: TextEdit,
    at: usize,
    then: Then,
}

/// What a field wants.
#[derive(Default)]
pub struct Want {
    pub kind: String,
    pub vars: Vec<Var>,
    pub choices: Vec<String>,
    pub first: Option<(String, String, String)>,
    pub chosen: Vec<String>,
    pub many: bool,
}

pub fn open(s: &mut State, anchor: impl Into<String>, want: Want, then: Then, tx: &mut Tx) {
    match &*want.kind {
        "list_id" => load_files(s, "lists"),
        "canvas_id" => load_files(s, "canvases"),
        "usergroup_id" | "collection" | "member" | WORKFLOW => find(s, &want.kind, ""),
        _ => {}
    }
    s.builder.pick = Some(Pick {
        anchor: anchor.into(),
        vars: want.vars,
        choices: want.choices,
        first: want.first,
        kind: want.kind,
        chosen: want.chosen,
        many: want.many,
        query: TextEdit::default(),
        at: 0,
        then,
    });
    tx.instant();
    overlay::push(s, Overlay::Builder(Window::Pick));
    tx.focus_when_shown("builder-pick", false);
}

/// The kind of a field for a workflow. Its values are links.
pub const WORKFLOW: &str = "workflow";

/// Asks the network for people and groups that this app did not read yet.
fn find(s: &mut State, kind: &str, query: &str) {
    let query = query.trim().to_owned();
    if kind == WORKFLOW {
        return super::button::find(s, query);
    }
    if matches!(kind, "usergroup_id" | "collection" | "member") {
        s.send(Cmd::FindGroups {
            query: query.clone(),
        });
    }
    let people = matches!(kind, "user_id" | "user_context" | "member" | "entity");
    if people && !query.is_empty() {
        s.send(Cmd::FindUsers { query });
    }
}

/// The type of a value. An entity is a person or a channel.
fn of<'a>(kind: &'a str, value: &str) -> &'a str {
    match kind {
        "entity" if value.starts_with(['U', 'W']) => "user_id",
        "entity" => "channel_id",
        "member" if value.starts_with('S') => "usergroup_id",
        "member" => "user_id",
        "collection" => "usergroup_id",
        other => other,
    }
}

/// The name of a value of this type.
pub fn words(s: &State, kind: &str, value: &str) -> String {
    if is_token(value) {
        return label(s, value);
    }
    if value.contains("{{") {
        // Text with references in it.
        let words = super::flow::read_words(value);
        return crate::messages::body::plain(s, &vec![taut_slack::body::Block::Text(words)]);
    }
    match of(kind, value) {
        "user_id" | "user_context" => s.user_name(value).to_string(),
        "channel_id" => format!("#{}", s.channel_name(value)),
        "usergroup_id" => {
            let store = s.store();
            let group = store.usergroup(value);
            let name = |group: &taut_slack::model::Usergroup| match kind {
                "collection" => group.name.clone(),
                _ => format!("@{}", group.handle),
            };
            group.map_or_else(|| value.to_owned(), name)
        }
        "list_id" | "canvas_id" => {
            let known = s.builder.names.get(value);
            let name = known.map(|(_, name)| name.clone());
            name.or_else(|| s.lists.title(value).map(str::to_owned))
                .unwrap_or_else(|| "Untitled".to_owned())
        }
        "step" => {
            let mut known = s.builder.functions.iter();
            let found = known.find(|one| one.id == *value);
            found.map_or_else(String::new, |one| one.title.clone())
        }
        WORKFLOW => {
            let found = s.builder.workflows.iter().find(|one| one.url == value);
            found.map_or_else(String::new, |one| one.name.clone())
        }
        "reaction" => format!(":{value}:"),
        _ => value.to_owned(),
    }
}

/// What stands before the name of a value.
pub fn mark(s: &State, kind: &str, value: &str, color: rune::Color) -> El {
    if is_token(value) {
        return Icon::Braces.el(16.0, color);
    }
    match of(kind, value) {
        "user_id" | "user_context" => switcher::mark(s, &Target::User(Id::new(value)), color),
        "channel_id" => switcher::mark(s, &Target::Channel(Id::new(value)), color),
        "usergroup_id" => Icon::People.el(16.0, color),
        "list_id" => Icon::CheckList.el(16.0, color),
        "canvas_id" => Icon::Canvas.el(16.0, color),
        WORKFLOW => {
            let found = s.builder.workflows.iter().find(|one| one.url == value);
            let icon = found.and_then(|one| one.icon.as_ref());
            icon.map_or_else(el, |icon| crate::ui::picture(&s.pictures, icon, 20.0))
        }
        "step" => {
            let mut known = s.builder.functions.iter();
            let found = known.find(|one| one.id == *value);
            found.map_or_else(el, |one| super::page::sign(s, one, 16.0, color))
        }
        _ => el(),
    }
}

struct Line {
    heading: Option<String>,
    id: String,
    name: String,
    detail: String,
}

fn lines(s: &State, pick: &Pick) -> Vec<Line> {
    let query = pick.query.text.trim().to_lowercase();
    let flow = s.builder.flow.as_ref();
    let mut out: Vec<Line> = Vec::new();
    if let Some((id, name, detail)) = &pick.first
        && name.to_lowercase().contains(&query)
    {
        out.push(Line {
            heading: None,
            id: id.clone(),
            name: name.clone(),
            detail: detail.clone(),
        });
    }
    let fits = |one: &&String| one.to_lowercase().contains(&query);
    for (at, one) in pick.choices.iter().filter(fits).enumerate() {
        out.push(Line {
            heading: (at == 0).then(|| "Options".to_owned()),
            id: one.clone(),
            name: one.clone(),
            detail: String::new(),
        });
    }
    let mut group: Option<&str> = None;
    let fits = pick.vars.iter().filter(|var| var.fits(&pick.kind));
    for var in fits {
        if !var.title.to_lowercase().contains(&query) {
            continue;
        }
        let heading = (group != Some(&var.from)).then(|| {
            let step = flow.and_then(|flow| Some((flow.number(&var.from)?, flow.step(&var.from)?)));
            match step {
                Some((number, step)) => format!("{number} {}", step.function.title),
                None => flow.map(|flow| flow.title.clone()).unwrap_or_default(),
            }
        });
        group = Some(&var.from);
        out.push(Line {
            heading,
            id: var.id.clone(),
            name: var.title.clone(),
            detail: String::new(),
        });
    }
    if pick.kind == "step" {
        // The steps that a form can ask for, under their apps.
        let fits = |one: &&Rc<Function>| {
            let words = format!("{} {}", one.title, one.category).to_lowercase();
            one.asks && words.contains(&query)
        };
        let mut found: Vec<_> = s.builder.functions.iter().filter(fits).collect();
        found.sort_by(|a, b| (&a.category, &a.title).cmp(&(&b.category, &b.title)));
        for (at, one) in found.iter().enumerate() {
            out.push(Line {
                heading: (at == 0 || found[at - 1].category != one.category)
                    .then(|| one.category.clone()),
                id: one.id.clone(),
                name: one.title.clone(),
                detail: String::new(),
            });
        }
    }
    let targets = |found: Vec<Target>| {
        let lines = found.into_iter().take(SHOWN).map(|target| {
            let (name, detail) = switcher::label(s, &target);
            let (Target::Channel(id) | Target::User(id)) = target;
            (id.to_string(), name, detail)
        });
        lines.collect::<Vec<_>>()
    };
    let files = |wanted: &str| {
        let names = s.builder.names.iter();
        let mut names: Vec<_> = names
            .filter(|(_, (kind, name))| *kind == wanted && name.to_lowercase().contains(&query))
            .map(|(id, (_, name))| (id.clone(), name.clone(), String::new()))
            .collect();
        names.sort_unstable_by(|a, b| a.1.cmp(&b.1));
        names
    };
    let groups = || {
        let store = s.store();
        let groups = store.usergroups.iter().filter(|group| {
            group.name.to_lowercase().contains(&query) || group.handle.contains(&query)
        });
        let groups = groups.map(|group| {
            let id = group.id.to_string();
            if pick.kind == "collection" {
                return (id, group.name.clone(), String::new());
            }
            (id, format!("@{}", group.handle), group.name.clone())
        });
        groups.collect::<Vec<_>>()
    };
    let (title, found) = match &*pick.kind {
        "user_id" | "member" => {
            let found = s.store().find_users(&query, SHOWN, &Default::default());
            (
                "People",
                targets(found.into_iter().map(Target::User).collect()),
            )
        }
        "channel_id" => {
            let found = switcher::matching(s, &query, |target| match target {
                Target::Channel(id) => {
                    let store = s.store();
                    let channel = store.channel(id);
                    channel.is_some_and(|it| !it.is_dm() && !it.is_archived && it.is_member)
                }
                Target::User(_) => false,
            });
            let title = if query.is_empty() {
                "Recent channels"
            } else {
                "Channels"
            };
            (title, targets(found))
        }
        "entity" => {
            let found = switcher::matching(s, &query, |target| match target {
                Target::Channel(id) => {
                    let store = s.store();
                    let channel = store.channel(id);
                    channel.is_some_and(|it| !it.is_dm() && !it.is_archived)
                }
                Target::User(_) => true,
            });
            ("People and channels", targets(found))
        }
        "usergroup_id" | "collection" => ("User groups", groups()),
        WORKFLOW => {
            // Slack already chose them by the query.
            let found = s.builder.workflows.iter();
            let found = found.map(|one| {
                let about = match one.about.is_empty() {
                    true => String::new(),
                    false => format!("· {}", one.about),
                };
                (one.url.clone(), one.name.clone(), about)
            });
            ("", found.collect())
        }
        "list_id" => ("Lists", files("lists")),
        "canvas_id" => ("Canvases", files("canvases")),
        _ => ("", Vec::new()),
    };
    let mut all = vec![(title, found)];
    if pick.kind == "member" {
        all.push(("User groups", groups()));
    }
    for (title, found) in all {
        for (at, (id, name, detail)) in found.into_iter().enumerate() {
            out.push(Line {
                heading: (at == 0 && !title.is_empty()).then(|| title.to_owned()),
                id,
                name,
                detail,
            });
        }
    }
    out
}

fn choose(s: &mut State, id: String, tx: &mut Tx) {
    let Some(pick) = &mut s.builder.pick else {
        return;
    };
    let then = pick.then.clone();
    if pick.many {
        match pick.chosen.iter().position(|chosen| *chosen == id) {
            Some(at) => {
                pick.chosen.remove(at);
            }
            None => pick.chosen.push(id.clone()),
        }
        clear(&mut pick.query);
        pick.at = 0;
    } else {
        close(s, tx);
    }
    then(s, id, tx);
}

fn close(s: &mut State, tx: &mut Tx) {
    s.builder.pick = None;
    overlay::close(s, tx);
}

fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(pick) = &s.builder.pick else {
        return false;
    };
    let found = lines(s, pick);
    let count = found.len();
    if count == 0 {
        return event.key == Key::Enter;
    }
    let at = pick.at.min(count - 1);
    let next = match event.key {
        Key::Down => (at + 1) % count,
        Key::Up => (at + count - 1) % count,
        Key::Enter => {
            let id = found[at].id.clone();
            choose(s, id, tx);
            return true;
        }
        _ => return false,
    };
    if let Some(pick) = &mut s.builder.pick {
        pick.at = next;
    }
    tx.scroll_into_view_in("builder-choices", format!("builder-choice-{next}"));
    true
}

pub fn view(s: &State) -> El {
    let Some(pick) = &s.builder.pick else {
        return el();
    };
    let found = lines(s, pick);
    let at = pick.at.min(found.len().saturating_sub(1));
    let nothing = found.is_empty().then(|| {
        let words = if pick.kind == "step" {
            "No results found. Search for another step, or build your own form."
        } else if !pick.query.text.is_empty() {
            "No matches"
        } else if pick.kind.is_empty() || pick.kind == "message_context" {
            "The steps before this one give nothing that fits here."
        } else {
            "Nothing to choose from"
        };
        text(words)
            .font(theme::BODY)
            .color(theme::muted())
            .px(24.0)
            .py(5.0)
            .wrap()
    });
    let rows = found.into_iter().enumerate().map(|(row_at, line)| {
        let here = row_at == at;
        let on = pick.chosen.contains(&line.id);
        let ink = if here {
            theme::on_color()
        } else if on {
            theme::link()
        } else {
            theme::text()
        };
        let id = line.id.clone();
        let option = row()
            .key(format!("builder-choice-{row_at}"))
            .role("option")
            .label(line.name.clone())
            .a11y_selected(on)
            .cursor(Cursor::Pointer)
            .w_full()
            .h(28.0)
            .pl(12.0)
            .pr(20.0)
            .gap(6.0)
            .center_y()
            .fill(if here { theme::accent() } else { theme::CLEAR })
            .on_pointer_move(move |s: &mut State, _| {
                if let Some(pick) = &mut s.builder.pick {
                    pick.at = row_at;
                }
            })
            .on_press(move |s: &mut State, tx: &mut Tx| choose(s, id.clone(), tx))
            .child(el().w(14.0).children(on.then(|| Icon::Check.el(14.0, ink))))
            .child(
                el().size(20.0, 20.0)
                    .center()
                    .child(mark(s, &pick.kind, &line.id, ink)),
            )
            .child(
                // The words after the name give way first.
                text(line.name.clone())
                    .font(theme::BODY_BOLD)
                    .color(ink)
                    .max_w(300.0)
                    .truncate(),
            )
            .child(workflows::words(
                &line.detail,
                theme::BODY,
                if here { ink } else { theme::muted() },
            ));
        let heading = line.heading.map(|heading| {
            let line = (row_at > 0).then(|| el().w_full().h(1.0).my(8.0).fill(theme::border()));
            col().w_full().children(line).child(
                workflows::words(&heading, theme::BODY, theme::muted())
                    .px(24.0)
                    .py(3.0),
            )
        });
        col().w_full().children(heading).child(option)
    });
    let search = row()
        .w_full()
        .h(36.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(Icon::Search.el(16.0, theme::muted()))
        .child(
            text_input(&pick.query, theme::BODY)
                .key("builder-pick")
                .label("Search the list")
                .autofocus()
                .single_line()
                .no_focus_ring()
                .active_descendant(format!("builder-choice-{at}"))
                .color(theme::text())
                .placeholder("Search", theme::faint())
                .grow(1.0)
                .shrink()
                .h(34.0)
                .align_y(Align::Center)
                .on_edit_opt(|s: &mut State| Some(&mut s.builder.pick.as_mut()?.query))
                .on_input_change(|s: &mut State, _: &mut Tx| {
                    let Some(pick) = &mut s.builder.pick else {
                        return;
                    };
                    pick.at = 0;
                    let (kind, query) = (pick.kind.clone(), pick.query.text.clone());
                    find(s, &kind, &query);
                })
                .on_input_key(on_key),
        );
    // The button under a message stands at its right end.
    let side = if pick.kind.is_empty() && pick.first.is_none() {
        Align::End
    } else {
        Align::Start
    };
    ui::surface(col())
        .key("builder-list")
        .role("listbox")
        .label("Choices")
        .anchored_fit(pick.anchor.clone(), Side::Bottom, side, 4.0)
        .focus_return(pick.anchor.clone())
        .modal_tx(true, close)
        .w(464.0)
        .max_h(320.0)
        .min_h(0.0)
        .child(search)
        .child(
            ui::scroller("builder-choices")
                .child(col().w_full().py(8.0).children(rows).children(nothing)),
        )
}

// ---- fields ----

/// The field for one value, which opens the list.
pub fn field(s: &State, key: &str, kind: &str, value: &str, hint: &str, wrong: bool) -> El {
    let edge = if wrong {
        theme::danger()
    } else {
        theme::input_edge()
    };
    let shown = if value.is_empty() {
        workflows::words(hint, theme::BODY, theme::faint())
    } else {
        // The mark before it is the number sign of a channel.
        let words = words(s, kind, value);
        let words = words.trim_start_matches('#');
        workflows::words(words, theme::BODY_BOLD, theme::body())
    };
    row()
        .key(key.to_owned())
        .role("combobox")
        .label(if value.is_empty() {
            hint.to_owned()
        } else {
            words(s, kind, value)
        })
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .h(36.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .radius(8.0)
        .border(1.0, edge)
        .children((!value.is_empty()).then(|| mark(s, kind, value, theme::body())))
        .child(shown.grow(1.0))
        .child(Icon::Down.el(16.0, theme::text()))
}

/// The field for more than one value: each has a pill with a cross. A press beside them opens the
/// list.
pub fn many(
    s: &State,
    (key, hint): (&str, &str),
    kind: &str,
    values: &[String],
    wrong: bool,
    change: impl Fn(&mut State, Vec<String>, &mut Tx) + Clone + 'static,
) -> El {
    let pills = values.iter().enumerate().map(|(at, value)| {
        let (mut rest, change) = (values.to_vec(), change.clone());
        rest.remove(at);
        row()
            .key(format!("{key}-pill-{at}"))
            .h(26.0)
            .pl(4.0)
            .pr(2.0)
            .gap(5.0)
            .center_y()
            .radius(4.0)
            .fill(theme::link_wash())
            .child(mark(s, kind, value, theme::link()))
            .child(workflows::words(
                words(s, kind, value).trim_start_matches('#'),
                theme::BODY_BOLD,
                theme::body(),
            ))
            .child(
                ui::plain_button(format!("{key}-drop-{at}"), "Remove")
                    .size(20.0, 20.0)
                    .hover_fill(theme::hover())
                    .on_press(move |s: &mut State, tx: &mut Tx| change(s, rest.clone(), tx))
                    .child(Icon::Close.el(14.0, theme::body())),
            )
    });
    let empty = values.is_empty().then(|| {
        text(hint.to_owned())
            .font(theme::BODY)
            .color(theme::faint())
            .px(4.0)
    });
    row()
        .key(key.to_owned())
        .role("combobox")
        .label(hint.to_owned())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .min_h(36.0)
        .px(8.0)
        .py(4.0)
        .gap(6.0)
        .center_y()
        .flex_wrap()
        .radius(8.0)
        .border(
            1.0,
            if wrong {
                theme::danger()
            } else {
                theme::input_edge()
            },
        )
        .children(pills)
        .children(empty)
}

/// Opens the list for a field with more than one value. `change` gets all of them.
pub fn open_many(
    s: &mut State,
    key: &str,
    want: Want,
    change: impl Fn(&mut State, Vec<String>, &mut Tx) + 'static,
    tx: &mut Tx,
) {
    let want = Want { many: true, ..want };
    let then = move |s: &mut State, _, tx: &mut Tx| {
        let chosen = s.builder.pick.as_ref().map(|pick| pick.chosen.clone());
        change(s, chosen.unwrap_or_default(), tx);
    };
    open(s, key, want, Rc::new(then), tx);
}
