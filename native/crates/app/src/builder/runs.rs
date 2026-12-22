//! The activity log of a workflow: who ran it, and how that went.

use std::rc::Rc;

use rune::{Align, El, Side, Tx, col, el, row, text};
use serde_json::{Value, json};
use taut_slack::Id;

use super::page::waits;
use super::{Window, form, pick, titled};
use crate::cards::Load;
use crate::icons::Icon;
use crate::messages::body;
use crate::overlay::{self, Overlay};
use crate::state::{Page, State};
use crate::ui;
use crate::workflows::words;
use crate::{cards, theme, times};

const PAGE: &str = "100";
/// The choices of the filter, with Slack's names.
const STATUS: [(&str, &str); 6] = [
    ("Any status", ""),
    ("Complete", "SUCCESS"),
    ("In progress", "PENDING"),
    ("Workflow error", "ERROR"),
    ("Canceled", "CANCELED"),
    ("Awaiting user action", "PENDING_USER_ACTION"),
];

/// How many days a filter can take, and how many it takes at first.
const DAYS: i64 = 90;

/// One time that the workflow ran.
struct Run {
    id: String,
    status: String,
    by: Id,
    /// Unix seconds.
    at: i64,
    wrong: String,
    /// How often people pressed a button of it, where it has some.
    clicks: u64,
}

/// A line in the story of one run.
struct Line {
    words: Vec<Word>,
    at: i64,
    failed: bool,
}

/// A part of a line: text, or a value that has its own look.
#[derive(Debug, PartialEq)]
enum Word {
    Text(String),
    Value(String, String),
}

struct Details {
    of: String,
    load: Load,
    status: String,
    trace: String,
    lines: Vec<Line>,
}

/// Which runs the list shows.
#[derive(Clone, Default, PartialEq)]
struct Filter {
    status: &'static str,
    by: String,
    /// The first and the last day. `None` is the last 90 days.
    days: Option<(i64, i64)>,
}

impl Filter {
    fn count(&self) -> usize {
        [
            !self.status.is_empty(),
            !self.by.is_empty(),
            self.days.is_some(),
        ]
        .iter()
        .filter(|on| **on)
        .count()
    }

    /// The filter as Slack's client sends it.
    fn write(&self) -> Value {
        let mut out = json!({});
        if !self.status.is_empty() {
            out["workflow_instance_status"] = self.status.into();
        }
        if !self.by.is_empty() {
            out["user_id"] = self.by.as_str().into();
        }
        if let Some((from, to)) = self.days {
            out["from_timestamp"] = times::at(from, 0).into();
            out["to_timestamp"] = (times::at(to + 1, 0) - 1).into();
        }
        out
    }
}

#[derive(Default)]
pub struct Ui {
    /// The workflow that the list belongs to.
    of: String,
    list: Vec<Run>,
    load: Load,
    filter: Filter,
    cursor: String,
    details: Option<Details>,
}

/// Slack counts in seconds, in thousandths or in millionths of one.
fn seconds(value: &Value) -> i64 {
    let mut at = value.as_f64().unwrap_or(0.0);
    while at > 100_000_000_000.0 {
        at /= 1000.0;
    }
    at as i64
}

fn read(value: &Value) -> Option<Run> {
    let word = |key: &str| value[key].as_str().unwrap_or_default().trim().to_owned();
    let children = &value["child_execution_details"];
    let errors = children["error_count"].as_u64();
    let last = word("last_activity");
    let status = ["workflow_instance_status", "status"].map(word);
    Some(Run {
        id: value["workflow_execution_id"].as_str()?.to_owned(),
        status: status.into_iter().find(|it| !it.is_empty())?,
        by: Id::new(&word("actor_id")),
        at: seconds(&value["last_updated"]),
        wrong: match errors {
            _ if !last.is_empty() => last,
            Some(count) if count > 0 => ui::count(count as usize, "error"),
            _ => "—".to_owned(),
        },
        clicks: children["total_count"].as_u64().unwrap_or(0),
    })
}

/// Text with names in braces, and what stands for them.
fn read_line(message: &Value) -> Vec<Word> {
    let mut out = Vec::new();
    let mut rest = message["template"].as_str().unwrap_or_default();
    while let Some((before, after)) = rest.split_once('{') {
        let Some((name, after)) = after.split_once('}') else {
            break;
        };
        if !before.is_empty() {
            out.push(Word::Text(before.to_owned()));
        }
        let known = &message["variables"][name];
        let word = |key: &str| known[key].as_str().unwrap_or_default().to_owned();
        out.push(Word::Value(word("type"), word("value")));
        rest = after;
    }
    if !rest.is_empty() {
        out.push(Word::Text(rest.to_owned()));
    }
    out
}

fn read_details(of: &str, event: &Value) -> Details {
    let word = |key: &str| event[key].as_str().unwrap_or_default().to_owned();
    let start = Line {
        words: read_line(&event["trigger_message"]),
        at: seconds(&event["started"]),
        failed: false,
    };
    let steps = event["step_events"].as_array().into_iter().flatten();
    let steps = steps.map(|step| Line {
        words: read_line(&step["outcome_message"]),
        at: seconds(&step["last_updated"]),
        failed: step["step_status"] == "ERROR",
    });
    Details {
        of: of.to_owned(),
        load: Load::Done,
        status: word("workflow_status"),
        trace: word("trace_id"),
        lines: std::iter::once(start).chain(steps).collect(),
    }
}

pub fn open(s: &mut State, id: &str, tx: &mut Tx) {
    s.builder.runs = Ui::default();
    s.tab = crate::state::Tab::Tools;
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
        ui.details = None;
    }
    let (of, filter) = (ui.of.clone(), ui.filter.clone());
    let mut params = vec![
        ("workflow_id", of.clone()),
        ("limit", PAGE.to_owned()),
        ("filters", filter.write().to_string()),
    ];
    if !ui.cursor.is_empty() {
        params.push(("cursor", ui.cursor.clone()));
    }
    s.ask("workflows.activity.list", params, move |s, result, _| {
        let ui = &mut s.builder.runs;
        if ui.of != of || ui.filter != filter {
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

/// Shows what one run did, beside the list.
fn show_details(s: &mut State, run: &str) {
    let ui = &mut s.builder.runs;
    ui.details = Some(Details {
        of: run.to_owned(),
        load: Load::Now,
        status: String::new(),
        trace: String::new(),
        lines: Vec::new(),
    });
    let params = vec![
        ("workflow_id", ui.of.clone()),
        ("workflow_execution_id", run.to_owned()),
    ];
    let run = run.to_owned();
    s.ask("workflows.activity.get", params, move |s, result, _| {
        let details = &mut s.builder.runs.details;
        let Some(details) = details.as_mut().filter(|details| details.of == run) else {
            return;
        };
        match result {
            Ok(found) => *details = read_details(&run, &found["workflow_event"]),
            Err(error) => details.load = Load::Failed(error),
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

/// The mark before the word: a disc for a run that went well or waits, as Slack draws it.
fn mark(icon: Icon, color: rune::Color) -> El {
    if !matches!(icon, Icon::Check | Icon::Info) {
        return icon.el(16.0, color);
    }
    let sign = match icon {
        Icon::Check => icon.el(10.0, theme::bg()),
        _ => text("i").font(theme::SMALL_BOLD).color(theme::bg()),
    };
    let disc = el()
        .size(14.0, 14.0)
        .radius(7.0)
        .center()
        .fill(color)
        .child(sign);
    el().size(16.0, 16.0).center().child(disc)
}

/// The name of a person as the log writes it.
fn who(s: &State, id: &str) -> String {
    if *s.store().me == *id {
        "you".to_owned()
    } else {
        s.user_name(id).to_string()
    }
}

// ---- the list ----

fn cell(share: f32, content: El) -> El {
    el().grow(share).w(0.0).px(6.0).child(content)
}

/// The first two columns, whose width does not change.
fn first(content: El) -> El {
    el().w(239.0).h_full().px(12.0).center_y().child(content)
}

fn clicks(show: bool, content: El) -> Option<El> {
    show.then(|| row().w(76.0).justify_end().px(6.0).child(content))
}

fn line(s: &State, run: &Run, some: bool) -> El {
    let (icon, color, label) = state(&run.status);
    let person = s.store().user(&run.by).cloned();
    let body = |label: &str| words(label, theme::BODY, theme::body());
    let details = &s.builder.runs.details;
    let here = details.as_ref().is_some_and(|open| open.of == run.id);
    let id = run.id.clone();
    let count = match run.clicks {
        0 => "—".to_owned(),
        count => count.to_string(),
    };
    row()
        .key(format!("run-{}", run.id))
        .role("row")
        .label(format!("{label}, {}", times::name(s, run.at)))
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .w_full()
        .h(44.0)
        .center_y()
        .fill(if here {
            theme::blue_wash()
        } else {
            theme::CLEAR
        })
        .hover_fill(if here {
            theme::blue_wash()
        } else {
            theme::hover()
        })
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .on_press(move |s: &mut State| show_details(s, &id))
        .child(
            first(
                row()
                    .gap(8.0)
                    .center_y()
                    .child(mark(icon, color))
                    .child(words(label, theme::BODY_BOLD, theme::body())),
            )
            .border_sides([0.0, 1.0, 0.0, 0.0], theme::border()),
        )
        .children(clicks(some, body(&count)))
        .child(cell(
            1.2,
            if run.by.is_empty() {
                body("—")
            } else {
                row()
                    .gap(8.0)
                    .center_y()
                    .child(ui::avatar(&s.pictures, person.as_deref(), 20.0))
                    .child(body(&who(s, &run.by)))
            },
        ))
        .child(cell(1.3, body(&times::name(s, run.at))))
        .child(cell(1.0, body(&run.wrong)))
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
    let count = s.builder.runs.filter.count();
    let mark = if count == 0 {
        Icon::Sliders.el(18.0, theme::body())
    } else {
        el().w(25.0)
            .h(18.0)
            .center()
            .radius(9.0)
            .fill(theme::link_wash())
            .child(
                text(count.to_string())
                    .font(theme::LABEL_BOLD)
                    .color(theme::link()),
            )
    };
    let filter = row()
        .key("runs-filter")
        .role("button")
        .label("Filter")
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .h(28.0)
        .px(8.0)
        .gap(5.0)
        .center_y()
        .radius(6.0)
        .hover_fill(theme::hover())
        .on_press(|s: &mut State, tx: &mut Tx| {
            tx.instant();
            overlay::push(s, Overlay::Builder(Window::Filter));
        })
        .child(text("Filter").font(theme::LABEL).color(theme::body()))
        .child(mark);
    row()
        .w_full()
        .h(44.0)
        .pl(12.0)
        .pr(16.0)
        .center_y()
        .border(1.0, theme::body())
        .child(
            text("Workflow Runs")
                .font(theme::LABEL)
                .color(theme::body())
                .grow(1.0),
        )
        .child(filter)
}

// ---- the filter ----

fn turn(s: &mut State, change: impl FnOnce(&mut Filter)) {
    let mut filter = s.builder.runs.filter.clone();
    change(&mut filter);
    if filter != s.builder.runs.filter {
        s.builder.runs.filter = filter;
        load(s, false);
    }
}

/// The small window with the parts of the filter.
pub fn filter_view(s: &State) -> El {
    let filter = &s.builder.runs.filter;
    let list = STATUS
        .iter()
        .map(|(label, id)| ((*id).to_owned(), (*label).to_owned()));
    let status = form::choices(
        "filter-status".into(),
        filter.status,
        list.collect(),
        false,
        |s, id, _| {
            let known = STATUS.iter().find(|(_, status)| *status == id);
            turn(s, |filter| {
                filter.status = known.map_or("", |(_, status)| status)
            });
        },
    );
    let by = pick::field(
        s,
        "filter-by",
        "user_id",
        &filter.by,
        "Select an option…",
        false,
    )
    .on_press(|s: &mut State, tx: &mut Tx| {
        let want = pick::Want {
            kind: "user_id".into(),
            chosen: vec![s.builder.runs.filter.by.clone()],
            ..pick::Want::default()
        };
        // The same person again takes the choice back.
        let then = |s: &mut State, id: String, _: &mut Tx| {
            turn(s, |filter| {
                filter.by = if filter.by == id { String::new() } else { id }
            });
        };
        pick::open(s, "filter-by", want, Rc::new(then), tx);
    });
    let today = times::day_of(times::now());
    let (from, to) = filter.days.unwrap_or((today - DAYS, today));
    let name = |day: i64| {
        let (year, month, day) = times::date(day);
        crate::lang::open().date(month, day, Some(year), true, false)
    };
    let label = format!("{} to {}", name(from), name(to));
    let days = row()
        .key("filter-days")
        .role("button")
        .label(label.clone())
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .w_full()
        .h(36.0)
        .px(12.0)
        .gap(6.0)
        .center_y()
        .radius(8.0)
        .border(1.0, theme::input_edge())
        .hover_fill(theme::surface())
        .child(Icon::Calendar.el(16.0, theme::text()))
        .child(words(&label, theme::BODY, theme::text()))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let then = |s: &mut State, days: Vec<i64>, tx: &mut Tx| {
                let range = days.first().zip(days.last()).map(|(from, to)| (*from, *to));
                if range.is_some_and(|(from, to)| to - from > DAYS) {
                    s.toast("Date range is limited to 90 days".into(), tx);
                }
                let range = range.map(|(from, to)| (from, to.min(from + DAYS)));
                turn(s, |filter| filter.days = range);
            };
            times::days(s, "filter-days", &[from, to], true, Rc::new(then), tx);
        });
    let some = filter.count() > 0;
    let reset = row()
        .key("filter-reset")
        .role("button")
        .label("Reset")
        .child(text("Reset").font(theme::BODY).color(if some {
            theme::link()
        } else {
            theme::muted()
        }));
    let reset = if some {
        reset
            .focusable(true)
            .press_on_return()
            .cursor(rune::Cursor::Pointer)
            .on_press(|s: &mut State| turn(s, |filter| *filter = Filter::default()))
    } else {
        reset.disabled(true)
    };
    ui::surface(col())
        .key("runs-filter-window")
        .role("dialog")
        .label("Filter")
        .anchored_fit("runs-filter", Side::Bottom, Align::End, 2.0)
        .focus_return("runs-filter")
        .modal_tx(true, overlay::close)
        .w(312.0)
        .radius(12.0)
        .fill(theme::bg())
        .child(
            row()
                .w_full()
                .h(54.0)
                .px(24.0)
                .center_y()
                .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
                .child(
                    text("Filter")
                        .font(theme::BODY_BOLD)
                        .color(theme::body())
                        .grow(1.0),
                )
                .child(reset),
        )
        .child(
            col()
                .w_full()
                .pl(24.0)
                .pr(36.0)
                .pt(16.0)
                .pb(17.0)
                .gap(17.0)
                .child(titled("Status", false, None, status))
                .child(titled("Started By", false, None, by))
                .child(titled("Date Range", false, None, days)),
        )
}

// ---- the details ----

/// A value in a grey frame, with its icon.
fn chip(icon: Option<El>, name: &str) -> El {
    row()
        .h(20.0)
        .px(3.0)
        .gap(2.0)
        .center_y()
        .radius(2.0)
        .fill(theme::surface())
        .children(icon)
        .child(text(name.to_owned()).font(theme::BODY).color(theme::body()))
}

/// The words of a line. Each word is its own element, so that the line breaks between them.
fn written(s: &State, line: &Line) -> El {
    let ink = if line.failed {
        theme::danger()
    } else {
        theme::body()
    };
    let plain = |word: &str| text(word.to_owned()).font(theme::BODY).color(ink);
    let mut out = row().w_full().flex_wrap().gap(4.0).center_y();
    for word in &line.words {
        match word {
            Word::Text(words) => out = out.children(words.split_whitespace().map(plain)),
            Word::Value(kind, value) => {
                out = match &**kind {
                    "USER" => out.child(text(who(s, value)).font(theme::BODY_BOLD).color(ink)),
                    "CHANNEL" => {
                        let mark = pick::mark(s, "channel_id", value, theme::body());
                        let name = pick::words(s, "channel_id", value);
                        out.child(chip(Some(mark), name.trim_start_matches('#')))
                    }
                    "EMOJI" => out.child(body::emoji(s, value.trim_matches(':'), 18.0)),
                    "CANVAS" | "LIST" => {
                        let kind = if kind == "LIST" {
                            "list_id"
                        } else {
                            "canvas_id"
                        };
                        let mark = pick::mark(s, kind, value, theme::body());
                        out.child(chip(Some(mark), &pick::words(s, kind, value)))
                    }
                    _ => out.children(value.split_whitespace().map(plain)),
                }
            }
        }
    }
    out
}

fn step(s: &State, line: &Line, last: bool) -> El {
    let mark = if line.failed {
        Icon::Warning.el(16.0, theme::danger())
    } else {
        el().size(9.0, 9.0).radius(4.5).fill(theme::faint())
    };
    let rail = (!last).then(|| el().w(2.0).grow(1.0).fill(theme::border()));
    row()
        .w_full()
        .items_stretch()
        .gap(12.0)
        .child(
            col()
                .w(18.0)
                .items_center()
                .child(el().size(18.0, 20.0).center().child(mark))
                .children(rail),
        )
        .child(
            col()
                .grow(1.0)
                .w(0.0)
                .gap(3.0)
                .pb(24.0)
                .child(written(s, line))
                .child(
                    text(times::name(s, line.at))
                        .font(theme::LABEL)
                        .color(theme::muted()),
                ),
        )
}

fn details(s: &State, open: &Details) -> El {
    let (icon, color, label) = state(&open.status);
    let title = match open.load {
        Load::Done => row()
            .gap(8.0)
            .center_y()
            .child(mark(icon, color))
            .child(words(label, theme::BODY_BOLD, theme::body())),
        _ => row(),
    };
    let head = row()
        .w_full()
        .h(44.0)
        .pl(19.0)
        .pr(12.0)
        .center_y()
        .border_sides([1.0, 1.0, 1.0, 1.0], theme::border())
        .child(title.grow(1.0))
        .child(
            ui::icon_button("run-close", "Close", Icon::Close)
                .on_press(|s: &mut State| s.builder.runs.details = None),
        );
    let content = match &open.load {
        Load::Failed(error) => ui::notice(Icon::Offline, "This did not load", error),
        Load::Done => {
            let flow = s.builder.flow.as_ref();
            let app = flow.map(|flow| flow.app.clone()).unwrap_or_default();
            let maker = flow.and_then(|flow| flow.managers.first().map(ToString::to_string));
            let about = [
                ("App ID", app.clone()),
                ("Workflow ID", s.builder.id.clone()),
                ("Workflow Execution ID", open.of.clone()),
                ("Trace ID", open.trace.clone()),
                ("Builder user ID", maker.unwrap_or_default()),
            ];
            let url = format!(
                "https://slack.com/help/requests/new?cu_web_tags=wfb_feedback&app_id={app}&workflow_id={}&trace_id={}&workflow_execution_id={}",
                s.builder.id, open.trace, open.of
            );
            let report = ui::button("run-report", "Report issue", ui::Look::Plain)
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_url(&url, tx));
            let about = about.into_iter().map(|(label, value)| {
                let label = label
                    .split(' ')
                    .map(|word| text(word.to_owned()).font(theme::BODY_BOLD));
                let label = label.collect::<Vec<_>>();
                let last = label.len() - 1;
                let label = label.into_iter().enumerate().map(|(at, word)| {
                    let word = word.color(theme::body());
                    if at < last {
                        word
                    } else {
                        row()
                            .child(word)
                            .child(text(":").font(theme::BODY_BOLD).color(theme::body()))
                    }
                });
                row().w_full().flex_wrap().gap(4.0).children(label).child(
                    text(value)
                        .font(theme::BODY)
                        .color(theme::body())
                        .selectable(true),
                )
            });
            let count = open.lines.len();
            let lines = open.lines.iter().enumerate();
            col()
                .w_full()
                .pt(36.0)
                .pb(24.0)
                .child(
                    col()
                        .w_full()
                        .px(32.0)
                        .gap(5.0)
                        .items_start()
                        .children(about)
                        .child(report.mt(11.0)),
                )
                .child(
                    col()
                        .w_full()
                        .pl(12.0)
                        .pr(20.0)
                        .pt(32.0)
                        .children(lines.map(|(at, line)| step(s, line, at + 1 == count))),
                )
        }
        _ => ui::loading("Loading the run"),
    };
    col().w(252.0).h_full().child(head).child(
        ui::scroller("run-details")
            .grow(1.0)
            .border_sides([0.0, 1.0, 0.0, 1.0], theme::border())
            .child(content),
    )
}

pub fn view(s: &State) -> El {
    let page = col().w_full().grow(1.0).min_h(0.0);
    if s.builder.flow.is_none() {
        return page.child(waits(s));
    }
    let ui = &s.builder.runs;
    let some = ui.list.iter().any(|run| run.clicks > 0);
    let title = |label: &str| words(label, theme::LABEL_BOLD, theme::body());
    let columns = row()
        .role("row")
        .w_full()
        .h(36.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(first(title("Status")).border_sides([0.0, 1.0, 0.0, 0.0], theme::border()))
        .children(clicks(some, title("Clicks")))
        .child(cell(1.2, title("Started By")))
        .child(cell(1.3, title("Last activity date")))
        .child(cell(1.0, title("Errors")));
    let detail = if ui.filter.count() == 0 {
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
                .children(ui.list.iter().map(|run| line(s, run, some)))
                .children(more)
        }
    };
    let main = col()
        .grow(1.0)
        .w(0.0)
        .h_full()
        .child(bar(s))
        .child(columns)
        .child(crate::ui::scroller("runs").grow(1.0).child(list));
    page.child(head(s)).child(
        row()
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .px(16.0)
            .items_stretch()
            .child(main)
            // It lies over the last columns, which keep their width.
            .children(ui.details.as_ref().map(|open| {
                details(s, open)
                    .pin(None, Some(0.0), Some(16.0), Some(0.0))
                    .fill(theme::bg())
            })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_has_words_and_values() {
        let message = json!({"template": "Started by {user} from {place}.", "variables": {
            "user": {"type": "USER", "value": "U1"}, "place": {"type": "CHANNEL", "value": "C1"}}});
        let text = |words: &str| Word::Text(words.to_owned());
        let value = |kind: &str, value: &str| Word::Value(kind.to_owned(), value.to_owned());
        assert_eq!(
            read_line(&message),
            [
                text("Started by "),
                value("USER", "U1"),
                text(" from "),
                value("CHANNEL", "C1"),
                text(".")
            ]
        );
        assert_eq!(
            read_line(&json!({"template": "no {end"})),
            [text("no {end")]
        );
    }

    #[test]
    fn a_time_reads_in_each_unit() {
        for at in [
            json!(1_797_897_600),
            json!(1_797_897_600.5),
            json!(1_797_897_600_123_i64),
            json!(1_797_897_600_123_456_i64),
        ] {
            assert_eq!(seconds(&at), 1_797_897_600);
        }
    }
}
