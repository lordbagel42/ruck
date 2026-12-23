//! The page of the builder: how the workflow starts, and its steps as cards.

use std::rc::Rc;

use rune::{
    Align, Color, Cx, El, LineCap, PointerPress, Shape, Side, Tx, canvas, col, el, row, spacer,
    text,
};
use serde_json::Value;
use taut_slack::body;

use super::flow::{BRANCHES, FORM, Flow, Function, GATHER, Kind, REPEAT, Step};
use super::{
    branch, copy_step, create, delete_step, form, label, library, load, move_step, open, pick,
    plate, publish, question, repeat, runs, start, token, transfer,
};
use crate::cards::Load;
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::messages::body::Paint;
use crate::messages::when;
use crate::state::{Page, State};
use crate::ui::{self, Look};
use crate::workflows::words;
use crate::{messages, overlay, sidebar as rows, theme, times};

const WIDTH: f32 = 800.0;
const CARD: f32 = 61.0;
const GAP: f32 = 36.0;
/// How far the steps of a branch stand to the right.
const INSET: f32 = 60.0;

/// The icon of a step, by what it does.
pub fn icon(function: &str, category: &str) -> Icon {
    match function {
        "add_bookmark" => return Icon::Bookmark,
        "add_reaction" => return Icon::AddReaction,
        "add_pin" => return Icon::Pin,
        "delay" => return Icon::Clock,
        "case_step" => return Icon::AddBranch,
        REPEAT => return Icon::Repeat,
        GATHER => return Icon::Search,
        _ => {}
    }
    match category {
        "Messages" => Icon::Bubble,
        "Forms" => Icon::Form,
        "Channels" => Icon::Hash,
        "Canvas" => Icon::Canvas,
        "Lists" => Icon::CheckList,
        "User Groups" => Icon::Mention,
        "Utilities" => Icon::Tools,
        _ => Icon::Bolt,
    }
}

/// What stands for a step: the picture of its app, or its icon.
pub fn sign(s: &State, function: &Function, size: f32, color: Color) -> El {
    match &function.app {
        Some((_, Some(url))) => ui::picture(&s.pictures, url, size),
        _ => icon(&function.name, &function.category).el(size, color),
    }
}

// ---- the sidebar ----

/// The workflows that the user changed last, under the entries of the "Tools" tab.
pub fn sidebar(s: &State) -> Vec<El> {
    if s.builder.recent.is_empty() {
        return Vec::new();
    }
    let chrome = s.prefs.chrome();
    let head = row()
        .h(28.0)
        .px(14.0)
        .gap(8.0)
        .center_y()
        .child(Icon::History.el(16.0, chrome.text))
        .child(
            text("Recently edited workflows")
                .font(theme::BODY)
                .color(chrome.text),
        );
    let line = el().h(1.0).mx(14.0).my(12.0).fill(chrome.edge());
    let entries = s.builder.recent.iter().map(|(id, name)| {
        let here = matches!(&s.page, Page::Workflow(page) | Page::Runs(page) if page == id);
        let go = id.clone();
        rows::entry(s, format!("recent-{id}"), name, Icon::Run, here, false)
            .pl(22.0)
            .on_press(move |s: &mut State, tx: &mut Tx| open(s, &go, tx))
    });
    let mut out = vec![line, head];
    out.extend(entries);
    out
}

// ---- the head ----

fn status(flow: &Flow) -> String {
    if flow.published {
        let ago = times::now() - flow.published_at;
        return if ago < 60 {
            "Published < 1 minute ago".to_owned()
        } else {
            format!("Published {}", when::ago(flow.published_at))
        };
    }
    if flow.published_at > 0 {
        "Unpublished".to_owned()
    } else {
        "Never published".to_owned()
    }
}

/// The picture of the workflow.
pub fn mark(s: &State, flow: &Flow, size: f32) -> El {
    match &flow.icon {
        Some(url) => ui::picture(&s.pictures, url, size).radius(ui::corner(size)),
        None => el()
            .size(size, size)
            .radius(ui::corner(size))
            .center()
            .fill(theme::surface())
            .child(Icon::Bolt.el(size / 2.0, theme::muted())),
    }
}

fn head(s: &State, flow: &Flow) -> El {
    let ready = s.builder.trigger.is_some() && !flow.steps.is_empty() && !s.builder.busy;
    let name = if flow.published && flow.changes > 0 {
        "Publish Changes"
    } else if flow.published {
        "Publish"
    } else {
        "Finish Up"
    };
    let button = ui::small_button("workflow-finish", name, Look::Primary).radius(4.0);
    let button = button.children((flow.published && flow.changes > 0).then(|| {
        text(flow.changes.min(99).to_string())
            .font(theme::BADGE)
            .color(theme::green())
            .ml(6.0)
            .px(5.0)
            .py(2.0)
            .radius(8.0)
            .fill(theme::on_color())
    }));
    let ready = ready && (!flow.published || flow.changes > 0);
    let button = if ready {
        button.on_press(publish::start)
    } else {
        ui::off(button)
    };
    let button = match hint(s, ready && !flow.published) {
        Some(hint) => el().child(button).portal(overlay::POPUPS, hint),
        None => button,
    };
    let edit = flow.clone();
    row()
        .w_full()
        .h(57.0)
        .pl(28.0)
        .pr(16.0)
        .gap(6.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(
            row()
                .key("workflow-title")
                .role("button")
                .label("Workflow details")
                .focusable(true)
                .press_on_return()
                .cursor(rune::Cursor::Pointer)
                .grow(1.0)
                .shrink()
                .gap(8.0)
                .center_y()
                .on_press(move |s: &mut State, tx: &mut Tx| publish::details(s, &edit, tx))
                .child(mark(s, flow, 28.0).mr(6.0))
                .child(words(&flow.title, theme::TITLE, theme::body()))
                .child(words(&flow.about, theme::BODY, theme::muted())),
        )
        .child(
            text(status(flow))
                .font(theme::LABEL)
                .color(theme::muted())
                .mx(14.0),
        )
        .child(button)
        .child(
            ui::plain_button("workflow-more", "Workflow Actions")
                .size(32.0, 32.0)
                .ml(4.0)
                .hover_fill(theme::hover())
                .on_press(|s: &mut State, tx: &mut Tx| {
                    let rows = actions(s);
                    menus::show(s, rows, [0.0; 2], tx);
                    menus::beside(s, "workflow-more", Side::Bottom, Align::End);
                })
                .child(Icon::More.el(18.0, theme::text())),
        )
}

/// The menu of the whole workflow.
fn actions(s: &State) -> Vec<Row> {
    let Some(flow) = s.builder.flow.clone() else {
        return Vec::new();
    };
    let link = s.builder.trigger.as_ref().map(|one| one.url.clone());
    let link = link.filter(|link| !link.is_empty());
    let (copy, share) = (link.clone().unwrap_or_default(), link.clone());
    let mut out: Vec<Row> = Vec::new();
    if flow.published && link.is_some() {
        out.push(
            Item::new("Copy workflow link", Icon::Link, move |s, tx| {
                menus::copy(s, copy.clone(), "the link", tx);
            })
            .into(),
        );
        out.push(
            Item::new("Share workflow", Icon::Upload, move |s, tx| {
                if let Some(link) = &share {
                    publish::share(s, link, tx);
                }
            })
            .into(),
        );
    }
    let id = flow.id.clone();
    out.push(
        Item::new("Copy workflow ID", Icon::Badge, move |s, tx| {
            menus::copy(s, id.clone(), "the workflow ID", tx);
        })
        .into(),
    );
    out.push(Row::Line);
    out.push(Item::new("Permissions", Icon::Lock, publish::permissions).into());
    let id = flow.id.clone();
    out.push(
        Item::new("Activity log", Icon::History, move |s, tx| {
            runs::open(s, &id, tx)
        })
        .off(flow.published_at == 0 && !flow.published)
        .into(),
    );
    out.push(Row::Line);
    let copied = flow.clone();
    let empty = flow.steps.is_empty() || s.builder.trigger.is_none();
    out.push(
        Item::plain("Duplicate workflow", move |s, tx| {
            publish::duplicate(s, &copied, tx)
        })
        .off(empty)
        .into(),
    );
    out.push(Item::plain("Create new workflow", create).into());
    let import = || Item::plain("Import workflow", transfer::choose);
    out.push(if s.store().team.exports_workflows && !empty {
        let both = move |_: &State| {
            vec![
                import().into(),
                Item::plain("Export workflow", transfer::export).into(),
            ]
        };
        Item::more("Workflow import/export", both).into()
    } else {
        import().into()
    });
    out.push(Row::Line);
    if flow.published && flow.changes > 0 {
        let count = flow.changes;
        let label = format!("Undo {}", ui::count(count as usize, "unpublished change"));
        let undo = Item::plain(label, move |s, tx| transfer::undo(s, count, tx));
        out.push(undo.danger().into());
    }
    if flow.published {
        out.push(Item::plain("Unpublish workflow", publish::unpublish).into());
    }
    out.push(
        Item::plain("Delete workflow", publish::delete)
            .danger()
            .into(),
    );
    out
}

const SEEN_HINT: &str = "seen_wb_publish_coachmark";

/// Slack's advice below the green button, until the user closes it.
fn hint(s: &State, ready: bool) -> Option<El> {
    if !ready || s.overlay.is_some() || s.store().pref_on(SEEN_HINT, false) {
        return None;
    }
    let line = |words: &str, font| {
        text(words.to_owned())
            .font(font)
            .color(theme::on_color())
            .w_full()
            .wrap()
    };
    let ok = ui::small_button("publish-hint-ok", "", Look::Plain)
        .label("Got It")
        .fill(theme::on_color())
        .hover_fill(theme::on_color())
        .child(
            text("Got It")
                .font(theme::LABEL_BOLD)
                .color(theme::accent()),
        )
        .on_press(|s: &mut State| crate::settings::set(s, SEEN_HINT, "true"));
    let hint = col()
        .key("publish-hint")
        .role("dialog")
        .label("Ready to publish?")
        .anchored("workflow-finish", Side::Bottom, Align::End, 10.0)
        .w(300.0)
        .padding(16.0)
        .gap(8.0)
        .items_start()
        .radius(8.0)
        .fill(theme::accent())
        .shadow(4.0, 12.0, theme::shadow())
        .child(line("Ready to publish?", theme::BODY_BOLD))
        .child(line("When you’re done building your workflow, publish it to make it available to use in Slack.", theme::BODY))
        .child(ok.mt(4.0));
    Some(hint)
}

// ---- cards ----

fn plain(words: impl Into<String>) -> El {
    text(words.into())
        .font(theme::BODY_BOLD)
        .color(theme::body())
        .shrink()
        .truncate()
}

fn box_icon(icon: Icon) -> El {
    box_sign(icon.el(20.0, theme::body()))
}

fn box_sign(sign: El) -> El {
    el().size(36.0, 36.0)
        .radius(8.0)
        .center()
        .fill(theme::bg())
        .child(sign)
}

fn card() -> El {
    col()
        .w_full()
        .radius(12.0)
        .fill(theme::canvas())
        .border(1.0, theme::border())
}

/// The button of a card that shows under the pointer.
fn tool(key: String, label: &str, icon: Icon) -> El {
    ui::plain_button(key, label)
        .size(40.0, 40.0)
        .radius(12.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .hover_fill(theme::raised())
        .child(icon.el(18.0, theme::text()))
}

/// Notices the pointer over a card, to show its buttons.
fn watch(s: &State, card: El, id: &str) -> (El, bool) {
    let here = s.builder.over.as_deref() == Some(id);
    let id = id.to_owned();
    let card = card.on_hover_change(move |s: &mut State, on, _: &mut Tx| {
        if on {
            s.builder.over = Some(id.clone());
        } else if s.builder.over.as_deref() == Some(&*id) {
            s.builder.over = None;
        }
    });
    (card, here)
}

fn start_card(s: &State, flow: &Flow) -> El {
    let (icon, content) = match &s.builder.trigger {
        Some(trigger) => (start::icon(&trigger.json), start::summary(s, trigger)),
        None => (Icon::Bolt, plain("Choose an event")),
    };
    // Slack keeps the way that it starts once people have it.
    let fixed = flow.published || flow.published_at > 0;
    let open = move |s: &mut State, tx: &mut Tx| match s.builder.trigger.clone() {
        Some(trigger) => start::edit(s, &trigger, tx),
        None => library::events(s, tx),
    };
    let (card, here) = watch(s, card(), "start");
    card.key("workflow-start-card")
        .role("button")
        .label("How the workflow starts")
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .help(if fixed {
            "How the workflow starts can’t be changed after it’s been published"
        } else {
            ""
        })
        .on_press(open)
        .child(
            row()
                .w_full()
                .h(CARD)
                .pl(13.0)
                .pr(9.0)
                .gap(12.0)
                .center_y()
                .child(box_icon(icon))
                .child(content.grow(1.0).shrink())
                .children(
                    here.then(|| tool("start-edit".into(), "Edit", Icon::Edit).on_press(open)),
                ),
        )
}

struct Moved(String);

/// A place that takes a step that the user drags.
fn takes_drops(place: El, after: impl Fn(&Flow, &str) -> Option<String> + 'static) -> El {
    let after = Rc::new(move |s: &State, id: &str| {
        let flow = s.builder.flow.as_ref()?;
        after(flow, id).filter(|after| flow.moves(id, after))
    });
    let mark = after.clone();
    place
        .accepts_payload(|_: &State, payload| payload.downcast_ref::<Moved>().is_some())
        .on_payload_hover(move |s: &mut State, hover, _: &mut Tx| {
            let moved = hover.downcast_ref::<Moved>().filter(|_| hover.over());
            s.builder.drop = moved.and_then(|moved| mark(s, &moved.0));
        })
        .on_payload_drop_as(move |s: &mut State, moved: &Moved, _, _: &mut Tx| {
            s.builder.drop = None;
            if let Some(after) = after(s, &moved.0) {
                move_step(s, &moved.0, &after);
            }
        })
}

/// A place between two cards, which shows a line where a step would go, this far from its end.
fn drop_after(s: &State, place: El, after: &str, low: f32) -> El {
    let over = s.builder.drop.as_deref() == Some(after);
    let line = over.then(|| {
        el().h(2.0)
            .pin(Some(0.0), None, Some(0.0), Some(low))
            .fill(theme::link())
    });
    let after = after.to_owned();
    takes_drops(place.children(line), move |_, _| Some(after.clone()))
}

/// The space after a card, with the line that leads on. It offers a step under the pointer.
fn gap(s: &State, after: &str) -> El {
    let id = format!("gap-{after}");
    let place = el().w_full().h(GAP).child(
        el().pin(Some(31.0), Some(0.0), None, Some(0.0))
            .w(1.0)
            .fill(theme::border()),
    );
    let (place, here) = watch(s, place, &id);
    let to = after.to_owned();
    let add = here.then(|| {
        ui::plain_button(format!("add-after-{after}"), "Add step here")
            .pin(Some(21.0), Some(8.0), None, None)
            .size(20.0, 20.0)
            .radius(10.0)
            .fill(theme::accent())
            .on_press(move |s: &mut State, tx: &mut Tx| library::steps(s, &to, tx))
            .child(Icon::Plus.el(14.0, theme::on_color()))
    });
    drop_after(s, place.children(add), after, GAP / 2.0 - 1.0)
}

/// What a step does, in words.
fn sentence(s: &State, step: &Step) -> El {
    let title = step.function.title.as_str();
    let short = [
        ("send_message", "Send a message to", "channel_id"),
        ("send_dm", "Send a message to", "user_id"),
        ("reply_in_thread", "Reply in thread to", "message_context"),
        (
            "send_ephemeral_message",
            "Send an “only visible to you” message to",
            "user_id",
        ),
        ("add_reaction", "Add a reaction to", "message_context"),
        ("add_pin", "Pin", "message_context"),
        ("create_channel", "Create a channel named", "channel_name"),
        ("invite_user_to_channel", "Add people to", "channel_id"),
        ("update_channel_topic", "Update the topic of", "channel_id"),
        ("archive_channel", "Archive", "channel_id"),
        (
            "add_channel_manager",
            "Add a channel manager to",
            "channel_id",
        ),
        ("add_bookmark", "Add a bookmark to", "channel_id"),
        ("canvas_create", "Create a canvas named", "title"),
        ("share_canvas", "Share", "canvas_id"),
        ("canvas_update_content_v2", "Update", "canvas_id"),
        ("list_add_record", "Add an item to", "list_id"),
        ("update_list_record", "Update an item in", "list_id"),
        (
            "create_usergroup",
            "Create a user group named",
            "usergroup_name",
        ),
        ("add_user_to_usergroup", "Add people to", "usergroup_id"),
        (
            "remove_user_from_usergroup",
            "Remove people from",
            "usergroup_id",
        ),
        ("delay", "Delay the workflow for", "minutes_to_delay"),
    ];
    let known = short.iter().find(|(name, ..)| *name == step.function.name);
    let line = row().gap(5.0).center_y().shrink();
    let Some((_, start, input)) = known else {
        return line.child(plain(title));
    };
    let value = step.input(input);
    if value.is_null() || value == "" {
        return line.child(plain(title));
    }
    let line = line.child(plain(*start));
    if *input == "minutes_to_delay" {
        let minutes = form::as_words(value).parse().unwrap_or(0);
        let (count, unit) = form::delay(minutes);
        let unit = unit.trim_end_matches('s').to_lowercase();
        return line.child(plain(ui::count(count as usize, &unit)));
    }
    let kind = step.function.inputs.iter().find(|one| one.name == *input);
    let kind = kind.map_or("string", |one| one.kind.as_str());
    let shown = pick::words(s, kind, &form::as_words(value));
    line.child(if form::as_words(value).starts_with("{{") {
        token(&shown)
    } else {
        plate(&shown, None)
    })
}

/// What a message or a form of a step looks like.
fn preview(s: &State, flow: &Flow, step: &Step) -> Option<El> {
    if step.function.name == FORM {
        let title = form::as_words(step.input("title"));
        let lines = step.questions().map(|one| {
            row()
                .gap(6.0)
                .center_y()
                .child(question::icon(one).el(16.0, theme::body()))
                .child(words(
                    one["title"].as_str().unwrap_or_default(),
                    theme::BODY,
                    theme::body(),
                ))
        });
        return Some(
            col()
                .w_full()
                .pl(72.0)
                .pr(16.0)
                .py(26.0)
                .child(words(&title, theme::BODY_BOLD, theme::body()))
                .children(lines),
        );
    }
    if !step.function.writes() {
        return None;
    }
    let mut blocks = step.input("message").as_array().cloned()?;
    blocks.extend(
        step.input("interactive_blocks")
            .as_array()
            .cloned()
            .unwrap_or_default(),
    );
    Some(
        el().w_full()
            .px(24.0)
            .py(23.0)
            .child(message(s, flow, &Value::from(blocks))),
    )
}

/// A message as the workflow sends it.
pub fn message(s: &State, flow: &Flow, blocks: &Value) -> El {
    let content = body::parse(blocks, "");
    row()
        .w_full()
        .gap(8.0)
        .items_start()
        .child(mark(s, flow, 36.0))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .child(words(&flow.title, theme::NAME, theme::body()))
                        .child(ui::app_mark(true)),
                )
                .children(messages::body::draw(s, &content, Paint::default())),
        )
}

/// The buttons of a card, and the handle that moves it.
fn tools(step: &Step) -> Vec<El> {
    let id = step.id.clone();
    let (trash, copy, edit) = (id.clone(), id.clone(), step.clone());
    let mut out = vec![
        tool(format!("delete-{id}"), "Delete", Icon::Trash)
            .on_press(move |s: &mut State| delete_step(s, &trash)),
    ];
    if step.kind == Kind::Step {
        out.push(
            tool(format!("copy-{id}"), "Duplicate", Icon::Copy)
                .on_press(move |s: &mut State| copy_step(s, &copy)),
        );
    }
    out.push(
        tool(format!("edit-{id}"), "Edit", Icon::Edit)
            .on_press(move |s: &mut State, tx: &mut Tx| edit_step(s, &edit, tx)),
    );
    out
}

fn edit_step(s: &mut State, step: &Step, tx: &mut Tx) {
    match step.kind {
        Kind::Step => form::edit(s, step, tx),
        Kind::Case => branch::edit(s, step, tx),
        Kind::Loop => repeat::edit(s, step, tx),
        Kind::Switch => {}
    }
}

/// The menu of a card, which also moves it without a pointer.
fn step_menu(s: &State, step: &Step) -> Vec<Row> {
    let Some(flow) = &s.builder.flow else {
        return Vec::new();
    };
    let (edit, copy, trash) = (step.clone(), step.id.clone(), step.id.clone());
    let mut out: Vec<Row> =
        vec![Item::new("Edit", Icon::Edit, move |s, tx| edit_step(s, &edit, tx)).into()];
    if step.kind == Kind::Step {
        out.push(Item::new("Duplicate", Icon::Copy, move |s, _| copy_step(s, &copy)).into());
    }
    for (label, icon, up) in [
        ("Move up", Icon::ArrowUp, true),
        ("Move down", Icon::ArrowDown, false),
    ] {
        if let Some((id, after)) = flow.moved(&step.id, up) {
            out.push(Item::new(label, icon, move |s, _| move_step(s, &id, &after)).into());
        }
    }
    out.push(Row::Line);
    out.push(
        Item::new("Delete", Icon::Trash, move |s, _| delete_step(s, &trash))
            .danger()
            .into(),
    );
    out
}

/// What every card of a step has: its place, its menu and its buttons.
fn step_card(s: &State, step: &Step, name: String, line: El, below: Option<El>) -> El {
    let (edit, menu) = (step.clone(), step.clone());
    let id = step.id.clone();
    let (card, here) = watch(s, card(), &step.id);
    let handle = (here && step.kind == Kind::Step).then(|| {
        el().key(format!("grip-{id}"))
            .pin(Some(-22.0), Some(20.0), None, None)
            .size(20.0, 20.0)
            .center()
            .label("Move the step")
            .cursor(rune::Cursor::Grab)
            .drag_payload(Moved(id.clone()))
            .drag_preview_label(name.clone())
            .on_payload_drag_end(|s: &mut State, _, _: &mut Tx| s.builder.drop = None)
            .child(Icon::Grip.el(16.0, theme::muted()))
    });
    let card = card
        .key(format!("step-{id}"))
        .role("button")
        .label(name)
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .on_press(move |s: &mut State, tx: &mut Tx| edit_step(s, &edit, tx))
        .on_secondary_press(move |s: &mut State, at: PointerPress, tx: &mut Tx| {
            let rows = step_menu(s, &menu);
            menus::show(s, rows, [at.x, at.y], tx);
        })
        .child(
            line.w_full()
                .pr(9.0)
                .gap(12.0)
                .center_y()
                .children(here.then(|| row().gap(6.0).children(tools(step)))),
        )
        .children(below.map(|below| {
            el().w_full()
                .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
                .child(below)
        }))
        .children(handle);
    let on = step.id.clone();
    takes_drops(card, move |flow, id| flow.in_place_of(id, &on))
}

fn function_card(s: &State, flow: &Flow, step: &Step) -> El {
    let number = flow.number(&step.id).unwrap_or(0);
    let missing = form::is_unready(step);
    let line = row()
        .h(CARD)
        .pl(13.0)
        .child(box_sign(sign(s, &step.function, 20.0, theme::body())))
        .child(
            row()
                .grow(1.0)
                .shrink()
                .gap(5.0)
                .center_y()
                .child(plain(format!("{number}.")))
                .child(sentence(s, step)),
        );
    let warning = missing.then(|| {
        row()
            .gap(6.0)
            .px(16.0)
            .py(10.0)
            .center_y()
            .child(Icon::Warning.el(16.0, theme::danger()))
            .child(words(
                "Step requires configuration in order to run.",
                theme::LABEL,
                theme::danger(),
            ))
    });
    let below = warning.or_else(|| preview(s, flow, step));
    let name = format!("{number}. {}", step.function.title);
    step_card(s, step, name, line, below)
}

/// The text and the background of a branch's name.
pub fn colors(name: &str) -> [rune::Color; 2] {
    let of = |ink: u32, light: u32| {
        let ink = theme::hex(if theme::is_light() { light } else { ink });
        [ink, theme::alpha(ink, 0.18)]
    };
    match name {
        "tomato" | "paprika" => of(0xe8_7f_67, 0xb0_31_12),
        "sunflower" => of(0xe5_b4_3c, 0x8a_5a_00),
        "jade" => of(0x4f_c1_92, 0x00_7a_5a),
        "lagoon" => of(0x45_b5_dc, 0x12_64_a3),
        "indigo" => of(0x98_a3_f0, 0x3b_49_c5),
        _ => [theme::body(), theme::surface()],
    }
}

fn case_card(s: &State, step: &Step, at: usize) -> El {
    let letter = messages::body::letters(at as u32 + 1).to_uppercase();
    let name = if step.name.is_empty() {
        format!("Branch {letter}")
    } else {
        format!("Branch {letter}. {}", step.name)
    };
    let [ink, wash] = colors(&step.color);
    let rule = match &step.rule {
        Some(rule) => {
            let value = form::as_words(&rule.value);
            let kind = branch::kind(s, &rule.target);
            let shown = match &rule.value {
                Value::Array(all) => {
                    let names = all
                        .iter()
                        .map(|one| pick::words(s, &kind, &form::as_words(one)));
                    names.collect::<Vec<_>>().join(", ")
                }
                _ => pick::words(s, &kind, &value),
            };
            row()
                .gap(4.0)
                .center_y()
                .child(plain("If"))
                .child(token(&label(s, &rule.target)))
                .child(plate(branch::operator(&rule.operator, &kind), None))
                .child(if value.starts_with("{{") {
                    token(&shown)
                } else {
                    plain(shown)
                })
        }
        None => row().child(plain("If no other branch rules are met")),
    };
    let line = row().h(78.0).pl(34.0).child(box_icon(Icon::Branch)).child(
        col()
            .grow(1.0)
            .shrink()
            .gap(4.0)
            .items_start()
            .child(
                messages::body::line(s, &name, theme::LABEL, ink)
                    .px(4.0)
                    .radius(4.0)
                    .fill(wash),
            )
            .child(rule),
    );
    step_card(s, step, name, line, None)
}

fn add_button(key: String, label: &str, icon: Icon) -> El {
    row()
        .key(key)
        .role("button")
        .label(label.to_owned())
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .w_full()
        .h(47.0)
        .gap(6.0)
        .center()
        .radius(12.0)
        .fill(theme::canvas())
        .border(1.0, theme::border())
        .hover_fill(theme::raised())
        .child(icon.el(16.0, theme::body()))
        .child(
            text(label.to_owned())
                .font(theme::LABEL_BOLD)
                .color(theme::body()),
        )
}

/// The line that leads from a switch to a branch, and on to the next one.
fn elbow(tall: f32, turn: f32, last: bool) -> El {
    let mut path = format!("M31.500 0V{}a10 10 0 0 0 10 10H{INSET}", turn - 10.0);
    if !last {
        path.push_str(&format!("M31.500 0V{tall}"));
    }
    let shape =
        Shape::new()
            .view_box(INSET, tall)
            .stroke_svg(&path, 1.0, LineCap::Butt, theme::border());
    canvas(shape).size(INSET, tall).a11y_hidden()
}

fn switch(s: &State, flow: &Flow, step: &Step) -> Vec<El> {
    let [ink, wash] = [
        theme::hex(0xe8_91_2d),
        theme::alpha(theme::hex(0xe8_91_2d), 0.16),
    ];
    let (head, here) = watch(s, card(), &step.id);
    let all = step.id.clone();
    let trash = here.then(|| {
        tool(format!("delete-{all}"), "Delete", Icon::Trash)
            .on_press(move |s: &mut State| delete_step(s, &all))
    });
    let head = head.child(
        row()
            .h(CARD)
            .pl(13.0)
            .pr(9.0)
            .gap(12.0)
            .center_y()
            .child(
                el().size(36.0, 36.0)
                    .radius(8.0)
                    .center()
                    .fill(wash)
                    .child(Icon::Branch.el(20.0, ink)),
            )
            .child(plain("Branch workflow"))
            .child(
                text("(first matching branch will run)")
                    .font(theme::LABEL)
                    .color(theme::body())
                    .ml(-6.0),
            )
            .child(spacer())
            .children(trash),
    );
    let mut out = vec![head];
    let rules = step.steps.iter().filter(|case| case.rule.is_some()).count();
    let more = rules < BRANCHES;
    let count = step.steps.len();
    for (at, case) in step.steps.iter().enumerate() {
        let mut inner = vec![case_card(s, case, at)];
        inner.extend(steps(s, flow, &case.steps, &case.id));
        let last = at + 1 == count && !more;
        out.push(
            row()
                .w_full()
                .items_stretch()
                .child(
                    el().w(INSET)
                        .child(elbow(GAP + 39.0, GAP + 39.0 - 0.5, true))
                        .children((!last).then(|| {
                            el().pin(Some(31.0), Some(0.0), None, Some(0.0))
                                .w(1.0)
                                .fill(theme::border())
                        })),
                )
                .child(col().grow(1.0).w(0.0).pt(GAP).children(inner)),
        );
    }
    if more {
        // A new branch goes after the last one, which is the one for everything else.
        let after = step.steps.iter().rfind(|case| case.rule.is_some());
        let after = after.map_or(&step.id, |case| &case.id).clone();
        let key = format!("add-branch-{}", step.id);
        out.push(
            row()
                .w_full()
                .items_start()
                .child(elbow(GAP + 24.0, GAP + 23.5, true))
                .child(
                    el().grow(1.0).pt(GAP).child(
                        add_button(key, "Add a branch", Icon::AddBranch).on_press(
                            move |s: &mut State, tx: &mut Tx| branch::another(s, &after, tx),
                        ),
                    ),
                ),
        );
    }
    out
}

/// A blue card with what usually follows a step.
fn advice(detail: &str, buttons: Vec<El>) -> El {
    row()
        .w_full()
        .pl(13.0)
        .pr(16.0)
        .py(13.0)
        .gap(18.0)
        .items_start()
        .radius(8.0)
        .fill(theme::blue_wash())
        .border(1.0, theme::alpha(theme::link(), 0.6))
        .border_dash(4.0, 3.0)
        .child(
            el().size(36.0, 36.0)
                .mt(3.0)
                .radius(8.0)
                .center()
                .fill(theme::bg())
                .child(Icon::Bulb.el(20.0, theme::link())),
        )
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(plain("Suggested Step"))
                .child(words(detail, theme::BODY, theme::body()))
                .child(row().mt(11.0).gap(8.0).children(buttons)),
        )
}

fn suggestion(form: &Step) -> El {
    let button = |key: &'static str, label: &str, icon: Icon, name: &'static str| {
        let after = form.id.clone();
        ui::icon_text_button(key, icon, label)
            .radius(8.0)
            .on_press(move |s: &mut State, tx: &mut Tx| library::add(s, name, &after, tx))
    };
    advice(
        "Choose where you’d like to save your form responses.",
        vec![
            button("suggest-list", "List", Icon::CheckList, "list_add_record"),
            button(
                "suggest-message",
                "Channel Message",
                Icon::Bubble,
                "send_message",
            ),
            button(
                "suggest-branch",
                "Add a Branch",
                Icon::AddBranch,
                "case_step",
            ),
        ],
    )
}

fn suggest_repeat(made: &Step) -> El {
    let after = made.id.clone();
    let button = ui::small_button("suggest-repeat", "", Look::Plain)
        .label("Repeat")
        .w(80.0)
        .h(36.0)
        .radius(8.0)
        .child(Icon::Repeat.el(18.0, theme::text()))
        .on_press(move |s: &mut State, tx: &mut Tx| library::add(s, REPEAT, &after, tx));
    advice("Repeat for each item in your collection.", vec![button])
}

/// The card of a loop, with the steps that it repeats.
fn loop_card(s: &State, flow: &Flow, step: &Step) -> El {
    let orange = theme::hex(0xe8_91_2d);
    let over = pick::words(s, "collection", &step.over);
    let line = row()
        .h(CARD)
        .pl(13.0)
        .child(box_sign(Icon::Repeat.el(20.0, orange)).fill(theme::alpha(orange, 0.18)))
        .child(
            row()
                .grow(1.0)
                .shrink()
                .gap(5.0)
                .center_y()
                .child(plain("Repeat for each item in"))
                .child(if super::flow::is_token(&step.over) {
                    token(&over)
                } else {
                    plate(&over, None)
                }),
        );
    let inner = if step.steps.is_empty() {
        let after = step.id.clone();
        let add = add_button(format!("add-step-{after}"), "Add a step", Icon::Plus);
        let add = add.on_press(move |s: &mut State, tx: &mut Tx| library::steps(s, &after, tx));
        vec![el().h(20.0), add]
    } else {
        steps(s, flow, &step.steps, &step.id)
    };
    let inner = col().w_full().px(20.0).pb(20.0).children(inner);
    step_card(s, step, "Repeat".to_owned(), line, Some(inner))
}

/// A list of steps, each with the space after it, and the button that adds one. `parent` is the
/// branch that holds them.
fn steps(s: &State, flow: &Flow, list: &[Step], parent: &str) -> Vec<El> {
    let mut out = Vec::new();
    if !parent.is_empty() {
        out.push(gap(s, parent));
    }
    for step in list {
        if step.kind == Kind::Switch {
            out.extend(switch(s, flow, step));
        } else if step.kind == Kind::Loop {
            out.push(loop_card(s, flow, step));
        } else {
            out.push(function_card(s, flow, step));
            out.push(gap(s, &step.id));
        }
    }
    let last = list.last();
    if last.is_some_and(Step::ends) {
        return out;
    }
    if let Some(made) = last.filter(|last| last.function.name == GATHER)
        && flow.refuses(REPEAT, &made.id).is_none()
    {
        out.push(suggest_repeat(made));
        out.push(gap(s, &made.id));
    }
    if let Some(form) = last.filter(|last| last.function.name == FORM && parent.is_empty()) {
        out.push(suggestion(form));
        out.push(gap(s, &form.id));
    }
    let after = last.map_or(parent, |last| &last.id).to_owned();
    let button = add_button(format!("add-step-{after}"), "Add Step", Icon::Plus);
    out.push(button.on_press(move |s: &mut State, tx: &mut Tx| library::steps(s, &after, tx)));
    out
}

fn first_step(s: &State) -> El {
    let ready = s.builder.trigger.is_some();
    let ink = if ready { theme::body() } else { theme::faint() };
    let line = row()
        .key("add-steps")
        .role("button")
        .label("Add steps")
        .w_full()
        .h(CARD)
        .pl(13.0)
        .gap(16.0)
        .center_y()
        .radius(12.0)
        .border(1.0, theme::border())
        .child(if ready {
            box_icon(Icon::Plus)
        } else {
            el().size(36.0, 36.0)
                .center()
                .child(Icon::Plus.el(20.0, ink))
        })
        .child(text("Add steps").font(theme::BODY_BOLD).color(ink));
    if ready {
        line.fill(theme::canvas())
            .focusable(true)
            .press_on_return()
            .cursor(rune::Cursor::Pointer)
            .hover_fill(theme::raised())
            .on_press(|s: &mut State, tx: &mut Tx| library::steps(s, "", tx))
    } else {
        line.opacity(0.6)
    }
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let page = col().w_full().grow(1.0).min_h(0.0);
    let (Some(flow), Load::Done) = (&s.builder.flow, &s.builder.load) else {
        return page.child(waits(s));
    };
    let title = |label: &str| {
        text(label.to_owned())
            .role("heading")
            .font(theme::TITLE)
            .color(theme::body())
            .mb(16.0)
    };
    let content = if flow.steps.is_empty() {
        vec![first_step(s)]
    } else {
        steps(s, flow, &flow.steps, "")
    };
    page.child(head(s, flow)).child(
        ui::scroller("workflow-page").grow(1.0).child(
            row().w_full().justify_center().px(40.0).child(
                col()
                    .grow(1.0)
                    .max_w(WIDTH)
                    .pt(13.0)
                    .pb(60.0)
                    .child(title("Start the workflow…"))
                    .child(start_card(s, flow))
                    .child(drop_after(
                        s,
                        el().w_full().child(title("Then, do these things").mt(24.0)),
                        "",
                        5.0,
                    ))
                    .children(content),
            ),
        ),
    )
}

/// What the page shows before it has a workflow, or in place of one that Slack does not send.
pub fn waits(s: &State) -> El {
    let Load::Failed(error) = &s.builder.load else {
        return ui::loading("Loading the workflow");
    };
    let id = s.builder.id.clone();
    let again = id.clone();
    ui::notice(Icon::Bolt, "The workflow did not load", error).child(
        row()
            .mt(12.0)
            .gap(8.0)
            .child(
                ui::button("retry", "Try again", Look::Plain)
                    .on_press(move |s: &mut State| load(s, again.clone())),
            )
            .child(
                ui::button("workflow-browser", "Open in browser", Look::Plain).on_press(
                    move |s: &mut State, tx: &mut Tx| {
                        let team = s.store().team.workspace().clone();
                        let url =
                            format!("https://app.slack.com/workflow-builder/{team}/workflow/{id}");
                        s.open_url(&url, tx);
                    },
                ),
            ),
    )
}
