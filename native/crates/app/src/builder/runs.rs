//! The activity log of a workflow: who ran it, and how that went.

use rune::{Align, El, Side, Tx, col, el, row, text};
use serde_json::{Value, json};
use taut_slack::Id;

use super::page::waits;
use crate::cards::Load;
use crate::icons::Icon;
use crate::menus::{self, Item};
use crate::messages::when;
use crate::state::{Page, State};
use crate::ui;
use crate::workflows::words;
use crate::{cards, theme};

const PAGE: &str = "50";
/// The choices of the filter, with Slack's names.
const STATUS: [(&str, &str); 6] = [
    ("Any status", ""),
    ("Complete", "SUCCESS"),
    ("In progress", "PENDING"),
    ("Workflow error", "ERROR"),
    ("Canceled", "CANCELED"),
    ("Awaiting user action", "PENDING_USER_ACTION"),
];

struct Run {
    id: String,
    status: String,
    by: Id,
    /// Unix seconds.
    at: i64,
    wrong: String,
}

#[derive(Default)]
pub struct Ui {
    /// The workflow that the list belongs to.
    of: String,
    list: Vec<Run>,
    load: Load,
    status: &'static str,
    cursor: String,
}

fn read(value: &Value) -> Option<Run> {
    let word = |key: &str| value[key].as_str().unwrap_or_default().trim().to_owned();
    let errors = value["child_execution_details"]["error_count"].as_u64();
    let last = word("last_activity");
    let at = value["last_updated"].as_i64().unwrap_or(0);
    Some(Run {
        id: value["workflow_execution_id"].as_str()?.to_owned(),
        status: word("status"),
        by: Id::new(&word("actor_id")),
        // Slack counts them in millionths of a second.
        at: if at > 100_000_000_000 {
            at / 1_000_000
        } else {
            at
        },
        wrong: match errors {
            _ if !last.is_empty() => last,
            Some(count) if count > 0 => ui::count(count as usize, "error"),
            _ => "—".to_owned(),
        },
    })
}

pub fn open(s: &mut State, id: &str, tx: &mut Tx) {
    s.builder.runs = Ui::default();
    s.go(Page::Runs(id.to_owned()), tx);
}

/// Loads the list of the page once.
pub fn tick(s: &mut State) {
    if let Page::Runs(id) = &s.page
        && s.builder.runs.of != *id
    {
        s.builder.runs.of = id.clone();
        load(s, false);
    }
}

/// Asks for the first runs, or for the ones after them.
fn load(s: &mut State, more: bool) {
    let ui = &mut s.builder.runs;
    ui.load = Load::Now;
    if !more {
        ui.list.clear();
        ui.cursor.clear();
    }
    let (of, status) = (ui.of.clone(), ui.status);
    let mut params = vec![("workflow_id", of.clone()), ("limit", PAGE.to_owned())];
    if !ui.cursor.is_empty() {
        params.push(("cursor", ui.cursor.clone()));
    }
    if !status.is_empty() {
        let filters = json!({"workflow_instance_status": status});
        params.push(("filters", filters.to_string()));
    }
    s.ask("workflows.activity.list", params, move |s, result, _| {
        let ui = &mut s.builder.runs;
        if ui.of != of || ui.status != status {
            return;
        }
        match result {
            Ok(found) => {
                let list = found["workflow_events"].as_array().into_iter().flatten();
                ui.list.extend(list.filter_map(read));
                let next = found["response_metadata"]["next_cursor"].as_str();
                ui.cursor = next.unwrap_or_default().to_owned();
                ui.load = Load::Done;
            }
            Err(error) => ui.load = Load::Failed(error),
        }
    });
}

/// The icon and the word for how a run went.
fn state(status: &str) -> (Icon, rune::Color, &'static str) {
    match status {
        "SUCCESS" | "completed" => (Icon::Check, theme::green(), "Completed"),
        "PENDING" | "started" => (Icon::History, theme::muted(), "Processing"),
        "PENDING_USER_ACTION" => (Icon::Info, theme::link(), "Awaiting user action"),
        "CANCELED" => (Icon::Close, theme::muted(), "Canceled"),
        "EXPIRED" => (Icon::Clock, theme::muted(), "Expired"),
        _ => (Icon::Warning, theme::danger(), "Failed"),
    }
}

fn cell(share: f32, content: El) -> El {
    el().grow(share).w(0.0).px(12.0).child(content)
}

fn line(s: &State, run: &Run) -> El {
    let (icon, color, label) = state(&run.status);
    let who = s.store().user(&run.by).cloned();
    let body = |label: &str| words(label, theme::BODY, theme::body());
    let hours = s.store().prefs.hours_24;
    let day = when::month_day(run.at);
    let time = when::clock(run.at, hours);
    row()
        .key(format!("run-{}", run.id))
        .role("row")
        .w_full()
        .h(44.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(cell(
            1.0,
            row()
                .gap(8.0)
                .center_y()
                .child(icon.el(18.0, color))
                .child(words(label, theme::BODY_BOLD, theme::body())),
        ))
        .child(cell(
            1.0,
            if run.by.is_empty() {
                body("—")
            } else {
                row()
                    .gap(8.0)
                    .center_y()
                    .child(ui::avatar(&s.pictures, who.as_deref(), 20.0))
                    .child(body(&s.user_name(&run.by)))
            },
        ))
        .child(cell(1.0, body(&format!("{day} at {time}"))))
        .child(cell(1.2, body(&run.wrong)))
}

fn head(s: &State) -> El {
    let name = s.builder.flow.as_ref().map(|flow| flow.title.clone());
    let id = s.builder.id.clone();
    row()
        .w_full()
        .h(57.0)
        .pl(16.0)
        .gap(12.0)
        .center_y()
        .child(
            ui::icon_button("runs-back", "Back", Icon::Left)
                .on_press(move |s: &mut State, tx: &mut Tx| super::open(s, &id, tx)),
        )
        .child(
            text("Activity Log")
                .role("heading")
                .font(theme::TITLE)
                .color(theme::body()),
        )
        .child(words(&name.unwrap_or_default(), theme::BODY, theme::body()))
}

fn bar(s: &State) -> El {
    let now = s.builder.runs.status;
    let chosen = STATUS.iter().find(|(_, status)| *status == now);
    let label = chosen.map_or(
        "Filter",
        |(label, status)| {
            if status.is_empty() { "Filter" } else { label }
        },
    );
    let filter = row()
        .key("runs-filter")
        .role("button")
        .label("Filter")
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .h(28.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(6.0)
        .hover_fill(theme::hover())
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let rows = STATUS.iter().map(|(label, status)| {
                let status = *status;
                let item = Item::plain(*label, move |s, _| {
                    s.builder.runs.status = status;
                    load(s, false);
                });
                item.checked(status == now).into()
            });
            let rows = rows.collect();
            menus::show(s, rows, [0.0; 2], tx);
            menus::beside(s, "runs-filter", Side::Bottom, Align::End);
        })
        .child(text(label).font(theme::LABEL).color(theme::body()))
        .child(Icon::Filter.el(18.0, theme::body()));
    row()
        .w_full()
        .h(44.0)
        .pl(12.0)
        .pr(8.0)
        .center_y()
        .border(1.0, theme::edge())
        .child(
            text("Workflow Runs")
                .font(theme::LABEL)
                .color(theme::body())
                .grow(1.0),
        )
        .child(filter)
}

pub fn view(s: &State) -> El {
    let page = col().w_full().grow(1.0).min_h(0.0);
    if s.builder.flow.is_none() {
        return page.child(waits(s));
    }
    let ui = &s.builder.runs;
    let title = |label: &str| words(label, theme::LABEL_BOLD, theme::body());
    let columns = row()
        .role("row")
        .w_full()
        .h(36.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(cell(1.0, title("Status")))
        .child(cell(1.0, title("Started By")))
        .child(cell(1.0, title("Last activity date")))
        .child(cell(1.2, title("Errors")));
    let detail = if ui.status.is_empty() {
        "Nobody ran this workflow yet."
    } else {
        "Try another filter."
    };
    let notice = ui.load.view(
        ui.list.is_empty(),
        Icon::History,
        "No results found.",
        detail,
    );
    let list = match notice {
        Some(notice) => cards::retry(notice, &ui.load, |s| load(s, false)),
        None => {
            let more = (!ui.cursor.is_empty()).then(|| {
                row().w_full().justify_center().py(12.0).child(
                    ui::small_button("runs-more", "Show more", ui::Look::Plain)
                        .on_press(|s: &mut State| load(s, true)),
                )
            });
            col()
                .role("table")
                .label("Activity Log")
                .w_full()
                .children(ui.list.iter().map(|run| line(s, run)))
                .children(more)
        }
    };
    page.child(head(s)).child(
        col()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .px(16.0)
            .child(bar(s))
            .child(columns)
            .child(ui::scroller("runs").grow(1.0).child(list)),
    )
}
