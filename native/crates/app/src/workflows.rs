//! Workflows: starts them, lists the ones of a channel, and draws the "Tools" pages.

use std::rc::Rc;

use rune::{Align, Cursor, Cx, El, Side, SurfaceFit, TextEdit, Tx, col, el, row, spacer, text};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Value, json};
use taut_slack::engine::Cmd;
use taut_slack::model::{Channel, User};
use taut_slack::{Id, Ts};

use crate::cards::Load;
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::messages::when;
use crate::overlay::{self, Confirm, Overlay};
use crate::state::{Page, State};
use crate::ui::{self, Look};
use crate::{blocks, channel_tabs, sidebar, theme};

const ROW: f32 = 71.0;
/// How many seconds the user must pause before Slack searches.
const PAUSE: f64 = 0.25;
/// How many of a channel's workflows the composer's menu shows.
const IN_MENU: usize = 5;
/// Slack features at most this many on a channel.
const FEATURED: usize = 15;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Workflow {
    /// The trigger that starts it. Empty where it has no link.
    id: String,
    name: String,
    about: String,
    url: String,
    icon: Option<String>,
    app: String,
    /// What the builder calls it.
    workflow: String,
    owners: Vec<Id>,
    updated: i64,
    published: bool,
}

/// What the user looks for among all workflows.
#[derive(Default)]
struct Find {
    edit: TextEdit,
    /// What the list answers.
    asked: Option<String>,
    due: Option<(String, f64)>,
    load: Load,
    list: Vec<Rc<Workflow>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    All,
    Mine,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Goal {
    #[default]
    Bookmark,
    Feature,
}

#[derive(Default)]
pub struct Ui {
    /// The channel's workflows by trigger. `None` is one that the user cannot see.
    known: FxHashMap<String, Option<Rc<Workflow>>>,
    waiting: FxHashSet<String>,
    find: Find,
    tab: Tab,
    recent: Option<Vec<Rc<Workflow>>>,
    mine: Vec<Rc<Workflow>>,
    mine_load: Load,
    /// The window that adds one to a channel.
    pick: Find,
    goal: Goal,
    chosen: Option<Rc<Workflow>>,
    /// The one whose details are open.
    open: Option<Rc<Workflow>>,
    apps: TextEdit,
}

/// Where a line is, which decides how the workflow starts and what its menu has.
#[derive(Clone, PartialEq)]
enum Spot {
    Page,
    Featured(Id),
    Bookmark(Id, String),
}

impl Workflow {
    fn read(trigger: &Value) -> Option<Self> {
        let (inner, details) = (&trigger["workflow"], &trigger["workflow_details"]);
        let words = |values: [&Value; 2]| {
            let mut found = values.into_iter().filter_map(Value::as_str);
            let found = found.find(|word| !word.is_empty());
            found.unwrap_or_default().to_owned()
        };
        let id = trigger["id"].as_str()?.to_owned();
        let url = words([&trigger["shortcut_url"], &trigger["share_url"]]);
        let icons = &inner["app"]["icons"];
        let sizes = ["image_72", "image_96", "image_192", "image_48", "image_36"];
        let icon = sizes.iter().find_map(|size| icons[size].as_str());
        let owners = details["collaborators"].as_array().into_iter().flatten();
        Some(Self {
            url: if url.is_empty() {
                format!("https://slack.com/shortcuts/{id}")
            } else {
                url
            },
            id,
            name: words([&trigger["name"], &inner["title"]]),
            about: words([&trigger["description"], &inner["description"]]),
            icon: icon.map(str::to_owned),
            app: words([&inner["app_id"], &inner["app"]["id"]]),
            workflow: words([&inner["workflow_id"], &details["id"]]),
            owners: owners.filter_map(Value::as_str).map(Id::new).collect(),
            updated: details["date_updated"].as_i64().unwrap_or(0),
            published: details["is_published"].as_bool().unwrap_or(true),
        })
    }

    /// One from the list of the user's own, which says nothing about its links.
    fn read_own(value: &Value) -> Self {
        let word = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
        let owners = value["collaborators"].as_array().into_iter().flatten();
        Self {
            name: word("title"),
            about: word("description"),
            app: word("app_id"),
            workflow: word("id"),
            owners: owners.filter_map(Value::as_str).map(Id::new).collect(),
            updated: value["date_updated"].as_i64().unwrap_or(0),
            published: value["is_published"].as_bool().unwrap_or(true),
            ..Self::default()
        }
    }

    fn key(&self) -> &str {
        if self.id.is_empty() {
            &self.workflow
        } else {
            &self.id
        }
    }

    fn mark(&self, s: &State, size: f32) -> El {
        let mark = el().size(size, size).radius(size / 3.0);
        let picture = self.icon.as_deref().and_then(|url| s.pictures.get(url));
        match picture {
            Some(picture) => mark.pixels_fit(picture.pixels(), SurfaceFit::Fill),
            None => mark
                .center()
                .fill(theme::surface())
                .child(Icon::Bolt.el(size / 2.0, theme::muted())),
        }
    }
}

/// The workflows in a list of triggers. Only the ones with a link can start here.
fn read_all(list: &Value) -> Vec<Rc<Workflow>> {
    let list = list.as_array().into_iter().flatten();
    let list = list.filter(|one| one["type"].as_str().is_none_or(|kind| kind == "shortcut"));
    list.filter_map(Workflow::read).map(Rc::new).collect()
}

// ---- starting ----

/// Whether an address starts a workflow.
fn is_link(url: &str) -> bool {
    let host = url
        .strip_prefix("https://")
        .and_then(|url| url.split('/').next());
    let of_slack = host.is_some_and(|host| host == "slack.com" || host.ends_with(".slack.com"));
    of_slack && url.contains("/shortcuts/Ft")
}

/// Starts a workflow from its link, which may be in a message. Returns false for any other
/// address.
pub fn open_link(s: &mut State, url: &str, on: Option<(Id, Ts)>, tx: &mut Tx) -> bool {
    if !is_link(url) {
        return false;
    }
    let context = match on {
        Some((channel, ts)) => {
            json!({"location": "message", "channel_id": channel.as_str(), "message_ts": ts.to_string()})
        }
        None => json!({"location": "markdown_link"}),
    };
    let id = url.split('/').find(|part| part.starts_with("Ft"));
    let known = id.and_then(|id| s.workflows.known.get(id)).cloned();
    let name = known.flatten().map(|one| one.name.clone());
    trip(s, url, name.unwrap_or_default(), context, None, tx);
    true
}

fn start(s: &mut State, one: &Workflow, spot: &Spot, tx: &mut Tx) {
    let context = match spot {
        Spot::Page => json!({"location": "markdown_link"}),
        Spot::Featured(channel) => {
            json!({"location": "bookmark", "channel_id": channel.as_str()})
        }
        Spot::Bookmark(channel, bookmark) => {
            json!({"location": "bookmark", "channel_id": channel.as_str(), "bookmark_id": bookmark})
        }
    };
    trip(s, &one.url, one.name.clone(), context, None, tx);
}

/// Tells Slack to start it. A form comes as a window of the app. Slack first says whether it needs
/// the user's consent. `agreed` holds that the user gave it, and whether the workflow has AI steps.
fn trip(s: &mut State, url: &str, name: String, context: Value, agreed: Option<bool>, tx: &mut Tx) {
    let params = vec![
        ("url", url.to_owned()),
        ("context", context.to_string()),
        ("client_token", blocks::command_token(s, tx)),
        ("run_precheck", agreed.is_none().to_string()),
    ];
    let url = url.to_owned();
    s.ask("workflows.triggers.trip", params, move |s, result, tx| {
        let error = match result {
            Ok(answer) if answer["pre_trip_info"].is_object() => {
                let info = answer["pre_trip_info"].clone();
                let id = url.split('/').find(|part| part.starts_with("Ft"));
                let (Some(id), true) = (id, name.is_empty()) else {
                    return consent(s, url, name, context, &info);
                };
                // The question names the workflow, which a bare link does not.
                let params = vec![("trigger_id", id.to_owned())];
                return s.ask("workflows.triggers.info", params, move |s, result, _| {
                    let found = result.ok();
                    let one = found.and_then(|found| Workflow::read(&found["trigger"]));
                    let name = one.map(|one| one.name).unwrap_or_default();
                    consent(s, url, name, context, &info);
                });
            }
            Ok(answer) => {
                let words = if agreed == Some(true) {
                    "You started a workflow. This workflow has an AI step and may take longer to run."
                        .to_owned()
                } else if answer["is_slow_workflow"] == true && !name.is_empty() {
                    format!("You started {name}. This workflow might take a little longer to run.")
                } else {
                    "You successfully started a workflow".to_owned()
                };
                return s.toast(words, tx);
            }
            Err(error) => error,
        };
        let words = if error.ends_with("trigger not found") {
            "This workflow no longer exists.".to_owned()
        } else if error.ends_with("access denied") {
            "You don’t have permissions to run this workflow".to_owned()
        } else {
            format!("Oops, there was an error running that workflow. {error}")
        };
        s.toast(words, tx);
    });
}

/// Asks before a workflow that reads more than usual, or that needs something first.
fn consent(s: &mut State, url: String, name: String, context: Value, info: &Value) {
    let shown = |key: &str| info[key]["is_shown"] == true;
    let accounts = info["third_party_auths"]["is_satisfied"] == false;
    let values =
        shown("missing_context_parameters") || shown("missing_customizable_input_parameters");
    let title = if name.is_empty() {
        "Start this workflow?".to_owned()
    } else {
        format!("Start {name}?")
    };
    // Slack's own window links accounts and asks for the values that the link leaves out.
    if accounts || values {
        let what = if accounts {
            "This workflow needs your account of another service. Connect it in Slack."
        } else {
            "This workflow needs more details. Slack asks for them in the browser."
        };
        let run = Rc::new(move |s: &mut State, tx: &mut Tx| {
            if tx.open_url(&url).is_err() {
                s.toast("This link cannot be opened".to_owned(), tx);
            }
        });
        return overlay::confirm(
            s,
            Confirm {
                title,
                text: what.to_owned(),
                ok: "Open in browser".into(),
                danger: false,
                run,
            },
        );
    }
    let ai = info["contains_ai_steps"] == true;
    let mut words = Vec::new();
    if ai {
        words.push("This workflow has an AI step. It may take longer to run.");
    }
    if shown("scopes_acknowledgements") {
        words.push("It can read and write in Slack for you.");
    }
    let run = Rc::new(move |s: &mut State, tx: &mut Tx| {
        let context = json!({"location": "speedbump", "wrapped_context": context});
        trip(s, &url, name.clone(), context, Some(ai), tx);
    });
    overlay::confirm(
        s,
        Confirm {
            title,
            text: words.join(" "),
            ok: "Start workflow".into(),
            danger: false,
            run,
        },
    );
}

// ---- loading ----

/// The triggers on a channel: the featured ones, then the bookmarks with their ids.
fn on_channel(s: &State, channel: &Channel) -> Vec<(String, Spot)> {
    let featured = channel.workflows.iter();
    let featured = featured.map(|id| (id.clone(), Spot::Featured(channel.id.clone())));
    let marks = channel_tabs::shortcuts(s, &channel.id).into_iter();
    let marks = marks.map(|(bookmark, id)| (id, Spot::Bookmark(channel.id.clone(), bookmark)));
    featured.chain(marks).collect()
}

/// Whether a channel has any, so that it needs a tab.
pub fn has_any(s: &State, channel: &Channel) -> bool {
    !channel.workflows.is_empty() || !channel_tabs::shortcuts(s, &channel.id).is_empty()
}

/// Loads what the open channel names, and searches once the user stops typing.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) {
    if s.engine.is_none() || !s.store().booted {
        return;
    }
    if let Page::Channel(id) = &s.page {
        let channel = s.store().channel(id).cloned();
        let mut ids: Vec<String> = channel
            .filter(|channel| has_any(s, channel))
            .map(|channel| on_channel(s, &channel))
            .unwrap_or_default()
            .into_iter()
            .map(|(id, _)| id)
            .filter(|id| !s.workflows.known.contains_key(id) && !s.workflows.waiting.contains(id))
            .collect();
        ids.sort_unstable();
        ids.dedup();
        if !ids.is_empty() {
            load(s, ids);
        }
    }
    let picks = matches!(s.overlay, Some(Overlay::AddWorkflow));
    let find: fn(&mut State) -> &mut Find = if picks {
        |s| &mut s.workflows.pick
    } else if s.page == Page::Workflows {
        |s| &mut s.workflows.find
    } else {
        return;
    };
    let ui = find(s);
    let query = ui.edit.text.trim().to_owned();
    if ui.asked.as_ref() == Some(&query) {
        return;
    }
    match &ui.due {
        Some((waiting, at)) if *waiting == query => {
            if now >= *at {
                ui.due = None;
                look(s, find, query);
            }
        }
        // The first list comes at once.
        None if ui.asked.is_none() => look(s, find, query),
        _ => {
            ui.due = Some((query, now + PAUSE));
            tx.wake_at(now + PAUSE);
        }
    }
}

fn load(s: &mut State, ids: Vec<String>) {
    s.workflows.waiting.extend(ids.iter().cloned());
    let params = vec![("trigger_ids", ids.join(","))];
    s.ask("workflows.triggers.preview", params, move |s, result, _| {
        for id in &ids {
            s.workflows.waiting.remove(id);
        }
        // After a failure the lines stay grey, and the next visit asks again.
        let Ok(found) = result else {
            s.workflows.waiting.extend(ids);
            return;
        };
        let found = read_all(&found["triggers"]);
        let known = &mut s.workflows.known;
        for id in ids {
            let one = found.iter().find(|one| one.id == id).cloned();
            known.insert(id, one);
        }
    });
}

fn look(s: &mut State, find: fn(&mut State) -> &mut Find, query: String) {
    let ui = find(s);
    ui.asked = Some(query.clone());
    ui.load = Load::Now;
    let params = vec![
        ("module", "triggers".to_owned()),
        ("query", query.clone()),
        ("count", "50".to_owned()),
        ("sort", "score".to_owned()),
        ("sort_dir", "desc".to_owned()),
    ];
    s.ask("search.modules.triggers", params, move |s, result, _| {
        let ui = find(s);
        if ui.asked.as_ref() != Some(&query) {
            return;
        }
        match result {
            Ok(found) => {
                ui.list = read_all(&found["items"]);
                ui.load = Load::Done;
            }
            Err(error) => {
                ui.list.clear();
                ui.load = Load::Failed(error);
            }
        }
    });
}

/// Opens the page with all workflows.
pub fn open(s: &mut State, tx: &mut Tx) {
    s.tab = crate::state::Tab::Tools;
    s.workflows.find.asked = None;
    s.go(Page::Workflows, tx);
    s.ask(
        "workflows.triggers.listRecentlyRunForUser",
        Vec::new(),
        |s, result, _| {
            // Without them the page still has the list.
            if let Ok(found) = result {
                s.workflows.recent = Some(read_all(&found["recently_run_triggers"]));
            }
        },
    );
    load_mine(s);
}

fn load_mine(s: &mut State) {
    s.workflows.mine_load = Load::Now;
    let params = vec![
        ("limit", "100".to_owned()),
        ("workflow_builder_only", "true".to_owned()),
    ];
    s.ask("functions.workflows.list", params, |s, result, _| {
        let own: Vec<Workflow> = match result {
            Ok(found) => {
                let own = found["workflows"].as_array().into_iter().flatten();
                own.map(Workflow::read_own).collect()
            }
            Err(error) => {
                s.workflows.mine_load = Load::Failed(error);
                return;
            }
        };
        s.workflows.mine_load = Load::Done;
        let apps: Vec<&str> = own.iter().map(|one| one.app.as_str()).collect();
        let params = vec![("app_ids", apps.join(","))];
        let some = !own.is_empty();
        s.workflows.mine = own.into_iter().map(Rc::new).collect();
        if !some {
            return;
        }
        // The links that start them.
        s.ask("workflows.triggers.list", params, |s, result, _| {
            let Ok(found) = result else { return };
            let links = read_all(&found["triggers"]);
            for one in &mut s.workflows.mine {
                let mut links = links.iter();
                if let Some(link) = links.find(|link| link.workflow == one.workflow) {
                    let full = Workflow {
                        owners: one.owners.clone(),
                        updated: one.updated,
                        published: one.published,
                        ..(**link).clone()
                    };
                    *one = Rc::new(full);
                }
            }
        });
    });
}

// ---- lines ----

fn words(label: &str, font: rune::TextStyle, color: rune::Color) -> El {
    text(label.to_owned())
        .font(font)
        .color(color)
        .shrink()
        .truncate()
}

fn card() -> El {
    col()
        .role("list")
        .w_full()
        .radius(12.0)
        .clip_rounded(12.0)
        .border(1.0, theme::border())
}

fn slot(first: bool) -> El {
    let top = if first { 0.0 } else { 1.0 };
    row()
        .role("listitem")
        .w_full()
        .h(ROW)
        .px(16.0)
        .gap(12.0)
        .center_y()
        .border_sides([top, 0.0, 0.0, 0.0], theme::border())
}

fn line(s: &State, one: &Rc<Workflow>, spot: Spot, first: bool) -> El {
    let place = match &spot {
        Spot::Page => "page",
        Spot::Featured(_) => "featured",
        Spot::Bookmark(..) => "bookmark",
    };
    let key = format!("{place}-{}", one.key());
    let more = format!("more-{key}");
    let (open, run, listed) = (one.clone(), one.clone(), one.clone());
    let (from, at, anchor) = (spot.clone(), spot, more.clone());
    let button = |key: String, label: &str, icon: Icon| {
        ui::plain_button(key, label)
            .size(32.0, 32.0)
            .radius(8.0)
            .hover_fill(theme::hover())
            .child(icon.el(18.0, theme::text()))
    };
    let play = (!one.url.is_empty()).then(|| {
        button(format!("run-{key}"), "Start workflow", Icon::Run)
            .on_press(move |s: &mut State, tx: &mut Tx| start(s, &run, &from, tx))
    });
    let about = if one.published {
        one.about.clone()
    } else {
        format!("Not published · {}", one.about)
    };
    slot(first)
        .key(key)
        .label(one.name.clone())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover_fill(theme::raised())
        .on_press(move |s: &mut State| show(s, &open))
        .child(one.mark(s, 36.0))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(words(&one.name, theme::BODY_BOLD, theme::text()))
                .child(words(&about, theme::LABEL, theme::muted())),
        )
        .child(
            row()
                .padding(3.0)
                .radius(12.0)
                .border(1.0, theme::border())
                .children(play)
                .child(button(more, "More actions", Icon::More).on_press(
                    move |s: &mut State, tx: &mut Tx| {
                        let rows = actions(s, &listed, &at);
                        menus::show(s, rows, [0.0; 2], tx);
                        menus::beside(s, anchor.clone(), Side::Bottom, Align::End);
                    },
                )),
        )
}

fn actions(s: &State, one: &Rc<Workflow>, spot: &Spot) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    let (run, from) = (one.clone(), spot.clone());
    let (open, link) = (one.clone(), one.url.clone());
    let can_start = !one.url.is_empty();
    if can_start {
        rows.push(Item::plain("Start workflow", move |s, tx| start(s, &run, &from, tx)).into());
    }
    rows.push(Item::plain("View details", move |s, _| show(s, &open)).into());
    if can_start {
        rows.push(
            Item::plain("Copy workflow link", move |s, tx| {
                menus::copy(s, link.clone(), "the link", tx);
            })
            .into(),
        );
    }
    let here = match spot {
        Spot::Page => None,
        Spot::Featured(channel) | Spot::Bookmark(channel, _) => {
            let channel = s.store().channel(channel).cloned();
            channel.map(|channel| {
                let featured = channel.workflows.contains(&one.id);
                let marks = channel_tabs::shortcuts(s, &channel.id);
                let mark = marks.into_iter().find(|(_, id)| *id == one.id);
                (channel.id.clone(), featured, mark.map(|(mark, _)| mark))
            })
        }
    };
    if let Some((channel, featured, mark)) = here {
        rows.push(Row::Line);
        let (id, at) = (one.id.clone(), channel.clone());
        rows.push(if featured {
            Item::plain("Remove from featured workflows", move |s, _| {
                feature(s, &at, &id, false);
            })
            .into()
        } else {
            Item::plain("Feature workflow", move |s, _| feature(s, &at, &id, true)).into()
        });
        let one = one.clone();
        rows.push(match mark {
            Some(mark) => Item::plain("Remove from bookmarks", move |s, _| {
                channel_tabs::remove(s, &mark);
            })
            .into(),
            None => Item::plain("Bookmark in this channel", move |s, _| bookmark(s, &one)).into(),
        });
    }
    if one.owners.contains(&s.store().me) && !one.workflow.is_empty() {
        let path = format!("workflow/{}", one.workflow);
        rows.push(Row::Line);
        rows.push(
            Item::plain("Edit workflow", move |s, tx| builder(s, &path, tx))
                .icon(Icon::External)
                .into(),
        );
    }
    rows
}

fn feature(s: &mut State, channel: &Id, id: &str, on: bool) {
    let (what, method) = if on {
        ("feature the workflow", "workflows.featured.add")
    } else {
        ("remove the workflow", "workflows.featured.remove")
    };
    s.send(Cmd::Act {
        what,
        method,
        params: vec![
            ("trigger_ids", id.to_owned()),
            ("channel_id", channel.to_string()),
        ],
        refresh: Some(channel.clone()),
    });
}

/// Puts it in the open channel's list.
fn bookmark(s: &mut State, one: &Workflow) {
    channel_tabs::bookmark(
        s,
        vec![
            ("title", one.name.clone()),
            ("type", channel_tabs::SHORTCUT.into()),
            ("link", one.url.clone()),
            ("shortcut_id", one.id.clone()),
        ],
    );
}

/// Opens Slack's builder in the browser, because Taut has none.
fn builder(s: &mut State, path: &str, tx: &mut Tx) {
    let team = s.store().team.id.clone();
    s.open_url(
        &format!("https://app.slack.com/workflow-builder/{team}/{path}"),
        tx,
    );
}

pub fn build(s: &mut State, tx: &mut Tx) {
    builder(s, "workflow/create-empty", tx);
}

/// The lines for the composer's menu.
pub fn menu_rows(s: &State) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    let channel = match &s.page {
        Page::Channel(id) => s.store().channel(id).cloned(),
        _ => None,
    };
    let Some(channel) = channel else { return rows };
    let mut seen = Vec::new();
    for (id, spot) in on_channel(s, &channel) {
        let one = s.workflows.known.get(&id).cloned().flatten();
        let Some(one) = one.filter(|_| !seen.contains(&id)) else {
            continue;
        };
        seen.push(id);
        let name = one.name.clone();
        rows.push(Item::new(name, Icon::Bolt, move |s, tx| start(s, &one, &spot, tx)).into());
        if rows.len() == IN_MENU {
            break;
        }
    }
    rows.push(Item::new("Find a workflow", Icon::Search, open).into());
    rows
}

// ---- the tab of a channel ----

fn head(title: &str, detail: &str, button: Option<El>) -> El {
    row()
        .w_full()
        .pb(15.0)
        .gap(16.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(words(title, theme::LABEL_BOLD, theme::muted()))
                .child(words(detail, theme::LABEL, theme::muted())),
        )
        .children(button)
}

/// What stands in place of an empty list.
fn invite(icon: Icon, title: &str, detail: &str, button: El) -> El {
    card().child(
        slot(true)
            .child(
                el().size(36.0, 36.0)
                    .radius(12.0)
                    .center()
                    .fill(theme::raised())
                    .child(icon.el(18.0, theme::text())),
            )
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .child(words(title, theme::BODY_BOLD, theme::text()))
                    .child(words(detail, theme::LABEL, theme::muted())),
            )
            .child(button),
    )
}

/// The workflows of a channel, under its "Workflows" tab.
pub fn channel_page(s: &State, channel: &Id) -> El {
    let Some(channel) = s.store().channel(channel).cloned() else {
        return el();
    };
    let list = |of: fn(&Spot) -> bool| {
        let all = on_channel(s, &channel);
        let rows = all.into_iter().filter(|(_, spot)| of(spot)).enumerate();
        let rows: Vec<El> = rows
            .map(|(at, (id, spot))| match s.workflows.known.get(&id) {
                Some(Some(one)) => line(s, one, spot, at == 0),
                Some(None) => hidden(at == 0),
                None => waiting(at == 0),
            })
            .collect();
        (!rows.is_empty()).then(|| card().children(rows))
    };
    let feature = |label: &str, look: Look| {
        ui::button("feature-workflow", label, look)
            .on_press(|s: &mut State, tx: &mut Tx| pick(s, Goal::Feature, tx))
    };
    let add = |label: &str, look: Look| {
        ui::button("add-workflow", label, look)
            .on_press(|s: &mut State, tx: &mut Tx| pick(s, Goal::Bookmark, tx))
    };
    let about = "Feature up to 15 workflows, so people can use them instead of sending a message.";
    let help = "Help people find and use workflows relevant to this channel.";
    let link = |key: &'static str, label: &str| ui::link(key, label).font(theme::LABEL_BOLD);
    let featured = match list(|spot| matches!(spot, Spot::Featured(_))) {
        Some(card) => {
            let more = (channel.workflows.len() < FEATURED).then(|| {
                link("feature-workflow", "Feature workflow")
                    .on_press(|s: &mut State, tx: &mut Tx| pick(s, Goal::Feature, tx))
            });
            col()
                .w_full()
                .child(head("Featured workflows", about, more))
                .child(card)
        }
        None => invite(
            Icon::Star,
            "Feature a workflow",
            about,
            feature("Feature Workflow", Look::Plain),
        ),
    };
    let marked = match list(|spot| matches!(spot, Spot::Bookmark(..))) {
        Some(card) => {
            let more = link("add-workflow", "Add workflow")
                .on_press(|s: &mut State, tx: &mut Tx| pick(s, Goal::Bookmark, tx));
            col()
                .w_full()
                .child(head("Bookmarked workflows", help, Some(more)))
                .child(card)
        }
        None => invite(
            Icon::Bookmark,
            "Bookmark a workflow",
            help,
            add("Add Workflow", Look::Plain),
        ),
    };
    let foot = row()
        .w_full()
        .justify_center()
        .gap(8.0)
        .child(
            text("Got repetitive tasks? Try workflows.")
                .font(theme::BODY)
                .color(theme::text()),
        )
        .child(ui::link("build-workflow", "Build from scratch").on_press(build));
    col()
        .w_full()
        .px(16.0)
        .pt(33.0)
        .pb(24.0)
        .gap(24.0)
        .child(featured)
        .child(marked)
        .child(foot)
}

/// A line for a workflow that Slack does not show to this user.
fn hidden(first: bool) -> El {
    slot(first)
        .child(
            el().size(36.0, 36.0)
                .radius(12.0)
                .center()
                .fill(theme::raised())
                .child(Icon::Lock.el(18.0, theme::muted())),
        )
        .child(words(
            "You don’t have access to this workflow",
            theme::BODY,
            theme::muted(),
        ))
}

fn waiting(first: bool) -> El {
    let bar = |width: f32| el().w(width).h(10.0).radius(5.0).fill(theme::raised());
    slot(first)
        .label("Loading")
        .child(el().size(36.0, 36.0).radius(12.0).fill(theme::raised()))
        .child(col().gap(9.0).child(bar(220.0)).child(bar(140.0)))
}

// ---- the window that adds one ----

pub fn add(s: &mut State, tx: &mut Tx) {
    pick(s, Goal::Bookmark, tx);
}

fn pick(s: &mut State, goal: Goal, tx: &mut Tx) {
    s.workflows.pick = Find::default();
    s.workflows.chosen = None;
    s.workflows.goal = goal;
    overlay::push(s, Overlay::AddWorkflow);
    tx.focus_when_shown("pick-workflow", false);
}

fn finish(s: &mut State, tx: &mut Tx) {
    let Some(one) = s.workflows.chosen.take() else {
        return;
    };
    overlay::close(s, tx);
    let Page::Channel(channel) = s.page.clone() else {
        return;
    };
    let id = one.id.clone();
    s.workflows.known.insert(id.clone(), Some(one.clone()));
    match s.workflows.goal {
        Goal::Bookmark => bookmark(s, &one),
        Goal::Feature => feature(s, &channel, &id, true),
    }
    channel_tabs::show(s, channel_tabs::Tab::Workflows, tx);
}

pub fn add_view(s: &State) -> El {
    let ui = &s.workflows;
    let channel = match &s.page {
        Page::Channel(id) => s.store().channel(id).cloned(),
        _ => None,
    };
    let taken: Vec<String> = channel.map_or_else(Vec::new, |channel| match ui.goal {
        Goal::Feature => channel.workflows.clone(),
        Goal::Bookmark => {
            let marks = channel_tabs::shortcuts(s, &channel.id).into_iter();
            marks.map(|(_, id)| id).collect()
        }
    });
    let found = ui.pick.list.iter().filter(|one| !taken.contains(&one.id));
    let rows: Vec<El> = found
        .map(|one| {
            let here = ui.chosen.as_ref().is_some_and(|chosen| chosen.id == one.id);
            let choose = one.clone();
            let line = row()
                .key(format!("pick-{}", one.id))
                .role("option")
                .label(one.name.clone())
                .focus_selected(here)
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .w_full()
                .h(62.0)
                .px(10.0)
                .gap(12.0)
                .center_y()
                .radius(8.0)
                .on_press(move |s: &mut State| s.workflows.chosen = Some(choose.clone()))
                .child(one.mark(s, 36.0))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .child(words(&one.name, theme::BODY, theme::text()))
                        .child(words(&one.about, theme::LABEL, theme::muted())),
                );
            if here {
                line.fill(theme::link_wash())
                    .child(Icon::Check.el(18.0, theme::link()))
            } else {
                line.hover_fill(theme::hover())
            }
        })
        .collect();
    let empty = ui.pick.load.view(
        rows.is_empty(),
        Icon::Bolt,
        "No workflows found.",
        "Try another word.",
    );
    let list = match empty {
        Some(notice) => retry(notice, &ui.pick.load, |s| s.workflows.pick.asked = None),
        None => col().role("listbox").w_full().children(rows),
    };
    let field = ui::search_field(
        &ui.pick.edit,
        "pick-workflow",
        "Search by workflow name or keyword",
        |s| &mut s.workflows.pick.edit,
    );
    let ready = ui.chosen.is_some();
    let ok = ui::button("pick-ok", "Add", Look::Primary);
    let ok = if ready {
        ok.default_button().on_press(finish)
    } else {
        ok.opacity(0.5)
    };
    let title = match ui.goal {
        Goal::Bookmark => "Add workflow",
        Goal::Feature => "Feature workflow",
    };
    ui::modal(
        "add-workflow",
        title,
        652.0,
        vec![
            // The ring of the field needs some room.
            col().w_full().pt(3.0).child(field),
            ui::scroller("pick-list").w_full().h(300.0).child(list),
        ],
        vec![
            ui::button("pick-build", "Create a Workflow", Look::Plain).on_press(build),
            spacer(),
            ui::button("pick-cancel", "Cancel", Look::Plain).on_press(overlay::close),
            ok,
        ],
        overlay::close,
    )
}

// ---- details ----

fn show(s: &mut State, one: &Rc<Workflow>) {
    s.workflows.open = Some(one.clone());
    overlay::push(s, Overlay::Workflow);
}

pub fn details_view(s: &State) -> El {
    let Some(one) = &s.workflows.open else {
        return el().key("workflow");
    };
    let line = |label: &str, value: El| {
        col()
            .w_full()
            .gap(4.0)
            .child(words(label, theme::LABEL_BOLD, theme::muted()))
            .child(value)
    };
    let mut body = vec![
        row()
            .w_full()
            .gap(16.0)
            .center_y()
            .child(one.mark(s, 72.0))
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .gap(4.0)
                    .child(words(&one.name, theme::TITLE, theme::text()))
                    .child(
                        text(if one.about.is_empty() {
                            "No description".to_owned()
                        } else {
                            one.about.clone()
                        })
                        .font(theme::BODY)
                        .color(theme::muted())
                        .w_full()
                        .wrap(),
                    ),
            ),
    ];
    if !one.owners.is_empty() {
        let people = one.owners.iter().map(|id| {
            let (user, open) = (s.store().user(id).cloned(), id.clone());
            row()
                .key(format!("owner-{id}"))
                .role("link")
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .gap(8.0)
                .center_y()
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.overlay = None;
                    s.open_profile(&open, tx);
                })
                .child(ui::avatar(&s.pictures, user.as_deref(), 24.0))
                .child(words(&s.user_name(id), theme::BODY, theme::text()))
        });
        body.push(line("Managed by", col().gap(8.0).children(people)));
    }
    if one.updated > 0 {
        let day = when::month_day(one.updated);
        body.push(line(
            "Last updated",
            words(&day, theme::BODY, theme::text()),
        ));
    }
    let (link, run) = (one.url.clone(), one.clone());
    let mut buttons = Vec::new();
    if !one.url.is_empty() {
        buttons.push(
            ui::button("workflow-copy", "Copy link", Look::Plain).on_press(
                move |s: &mut State, tx: &mut Tx| menus::copy(s, link.clone(), "the link", tx),
            ),
        );
        buttons.push(
            ui::button("workflow-start", "Start Workflow", Look::Primary)
                .default_button()
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    overlay::close(s, tx);
                    let spot = match &s.page {
                        Page::Channel(channel) => Spot::Featured(channel.clone()),
                        _ => Spot::Page,
                    };
                    start(s, &run, &spot, tx);
                }),
        );
    }
    ui::modal("workflow", "Workflow", 520.0, body, buttons, overlay::close)
}

/// The details of one, for `--scene workflow-details`.
pub fn scene(s: &mut State, tx: &mut Tx) {
    open(s, tx);
    let params = vec![("trigger_id", "Ft0BUGREPORT".to_owned())];
    s.ask("workflows.triggers.info", params, |s, result, _| {
        let found = result
            .ok()
            .and_then(|found| Workflow::read(&found["trigger"]));
        if let Some(one) = found {
            show(s, &Rc::new(one));
        }
    });
}

pub fn scene_mine(s: &mut State, tx: &mut Tx) {
    open(s, tx);
    s.workflows.tab = Tab::Mine;
}

// ---- the "Tools" pages ----

/// The list in the sidebar.
pub fn sidebar(s: &State) -> El {
    let entry = |label: &'static str, icon: Icon, page: Page| {
        sidebar::entry(s, label, label, icon, s.page == page, false)
    };
    col()
        .w_full()
        .child(
            row()
                .h(50.0)
                .px(16.0)
                .center_y()
                .child(sidebar::title(s, "Tools"))
                .child(spacer())
                .child(
                    ui::plain_button("build-workflow", "New workflow")
                        .size(28.0, 28.0)
                        .hover_fill(s.prefs.chrome().hover())
                        .on_press(build)
                        .child(Icon::Plus.el(18.0, s.prefs.chrome().text)),
                ),
        )
        .child(el().h(4.0))
        .child(entry("Workflows", Icon::Run, Page::Workflows).on_press(open))
        .child(entry("Apps", Icon::Apps, Page::Apps).on_press(open_apps))
}

fn title(label: &str, button: El) -> El {
    row()
        .w_full()
        .pr(16.0)
        .center_y()
        .child(ui::page_title(label).grow(1.0).shrink())
        .child(button)
}

/// Adds a button to the notice of a list that did not load.
fn retry(notice: El, load: &Load, again: fn(&mut State)) -> El {
    let failed = matches!(load, Load::Failed(_));
    notice.children(failed.then(|| {
        ui::button("retry", "Try again", Look::Plain)
            .mt(12.0)
            .on_press(move |s: &mut State, _: &mut Tx| again(s))
    }))
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let ui = &s.workflows;
    let tab = |key: &'static str, label: &str, tab: Tab| {
        ui::tab(key, label, ui.tab == tab).on_press(move |s: &mut State| s.workflows.tab = tab)
    };
    let query = ui.find.edit.text.trim();
    let list = |rows: &[Rc<Workflow>]| {
        let rows = rows.iter().enumerate();
        card().children(rows.map(|(at, one)| line(s, one, Spot::Page, at == 0)))
    };
    let heading = |label: &str| {
        words(label, theme::LABEL_BOLD, theme::muted())
            .role("heading")
            .mt(20.0)
            .mb(8.0)
    };
    let body = match ui.tab {
        Tab::Mine => {
            let query = query.to_lowercase();
            let fits = |one: &&Rc<Workflow>| {
                one.name.to_lowercase().contains(&query)
                    || one.about.to_lowercase().contains(&query)
            };
            let mine: Vec<_> = ui.mine.iter().filter(fits).cloned().collect();
            let empty = if query.is_empty() {
                (
                    "You manage no workflows",
                    "The ones you build show up here.",
                )
            } else {
                ("No workflows found.", "Try another word.")
            };
            let notice = ui
                .mine_load
                .view(mine.is_empty(), Icon::Bolt, empty.0, empty.1);
            let notice = notice.map(|notice| retry(notice, &ui.mine_load, load_mine));
            vec![el().h(20.0), notice.unwrap_or_else(|| list(&mine))]
        }
        Tab::All => {
            let notice = ui.find.load.view(
                ui.find.list.is_empty(),
                Icon::Bolt,
                "No workflows found.",
                "Try another word, or build a new one.",
            );
            let notice = notice
                .map(|notice| retry(notice, &ui.find.load, |s| s.workflows.find.asked = None));
            let all = notice.unwrap_or_else(|| list(&ui.find.list));
            if !query.is_empty() {
                vec![heading("Results"), all]
            } else {
                match ui.recent.as_deref() {
                    None => vec![heading("All workflows"), all],
                    Some([]) => {
                        let none = "You haven’t run any workflows recently. Try searching.";
                        vec![heading(none), all]
                    }
                    Some(recent) => vec![
                        heading("Recent workflows"),
                        list(recent),
                        heading("All workflows"),
                        all,
                    ],
                }
            }
        }
    };
    let new = ui::small_button("new-workflow", "", Look::Primary)
        .label("New workflow")
        .gap(6.0)
        .child(Icon::Plus.el(16.0, theme::on_color()))
        .child(text("New").font(theme::LABEL_BOLD).color(theme::on_color()))
        .on_press(build);
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(title("Workflows", new))
        .child(ui::tabs([
            tab("workflows-all", "Workflows", Tab::All),
            tab("workflows-mine", "Managed by you", Tab::Mine),
        ]))
        .child(col().w_full().px(16.0).pt(16.0).child(ui::search_field(
            &ui.find.edit,
            "find-workflow",
            "Search by workflow name or keyword",
            |s| &mut s.workflows.find.edit,
        )))
        .child(
            ui::scroller("workflows")
                .grow(1.0)
                .px(16.0)
                .pb(16.0)
                .children(body),
        )
}

pub fn open_apps(s: &mut State, tx: &mut Tx) {
    s.tab = crate::state::Tab::Tools;
    s.go(Page::Apps, tx);
}

/// The apps of the workspace that people can write to.
pub fn apps_view(s: &State) -> El {
    let query = s.workflows.apps.text.trim().to_lowercase();
    let mut apps: Vec<std::sync::Arc<User>> = {
        let store = s.store();
        let apps = store.users().filter(|user| user.is_bot && !user.deleted);
        let apps = apps.filter(|user| {
            user.name().to_lowercase().contains(&query)
                || user.title.to_lowercase().contains(&query)
        });
        apps.cloned().collect()
    };
    apps.sort_by_cached_key(|user| user.name().to_lowercase());
    let count = apps.len();
    let rows = apps.into_iter().enumerate().map(|(at, user)| {
        let id = user.id.clone();
        slot(at == 0)
            .key(format!("app-{id}"))
            .label(user.name().to_owned())
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .hover_fill(theme::raised())
            .on_press(move |s: &mut State, tx: &mut Tx| {
                s.message_people(std::slice::from_ref(&id), tx)
            })
            .child(ui::avatar(&s.pictures, Some(&user), 36.0))
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .child(words(user.name(), theme::BODY_BOLD, theme::text()))
                    .children(
                        (!user.title.is_empty())
                            .then(|| words(&user.title, theme::LABEL, theme::muted())),
                    ),
            )
    });
    let list = if count == 0 {
        ui::notice(Icon::Apps, "No apps found", "Try another word.")
    } else {
        card().children(rows)
    };
    let market = ui::small_button("marketplace", "Open in Slack Marketplace", Look::Plain)
        .on_press(|s: &mut State, tx: &mut Tx| {
            let domain = s.store().team.domain.clone();
            s.open_url(&format!("https://{domain}.slack.com/marketplace"), tx);
        });
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(title("Apps", market))
        .child(col().w_full().px(16.0).pt(8.0).child(ui::search_field(
            &s.workflows.apps,
            "find-app",
            "Search by app name",
            |s| &mut s.workflows.apps,
        )))
        .child(ui::scroller("apps").grow(1.0).px(16.0).py(16.0).child(list))
}
