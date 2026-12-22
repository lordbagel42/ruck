//! The Later tab: the messages that the user saved, with their reminders.

use std::sync::Arc;

use rune::{Align, El, Side, Tx, col, el, row, text};
use serde_json::Value;
use taut_slack::model::Message;
use taut_slack::{Id, Ts};

use crate::cards::{self, Line, Load};
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::state::{Page, State};
use crate::{sidebar, theme, ui};

#[derive(Default)]
pub struct Ui {
    load: Load,
    here: Tab,
    items: Vec<Saved>,
    counts: [u64; 3],
    open: Option<(Id, Ts)>,
}

struct Saved {
    channel: Id,
    ts: Ts,
    /// When to remind the user, in Unix seconds. 0 where they set none.
    due: i64,
    message: Option<Arc<Message>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Progress,
    Archived,
    Completed,
}

impl Tab {
    fn filter(self) -> &'static str {
        match self {
            Self::Progress => "saved",
            Self::Archived => "archived",
            Self::Completed => "completed",
        }
    }
}

fn saved(value: &Value) -> Option<Saved> {
    Some(Saved {
        channel: Id::new(value["item_id"].as_str()?),
        ts: Ts::parse(value["ts"].as_str()?)?,
        due: value["date_due"].as_i64().unwrap_or(0),
        message: None,
    })
}

pub fn open(s: &mut State) {
    if s.later.load != Load::Done {
        s.later.load = Load::Now;
    }
    let tab = s.later.here;
    let params = vec![("filter", tab.filter().to_owned()), ("limit", "50".into())];
    s.ask("saved.list", params, move |s, result, _| {
        if s.later.here != tab {
            return;
        }
        let found = match result {
            Ok(found) => found,
            Err(error) => {
                s.later.load = Load::Failed(error);
                return;
            }
        };
        let count = |key: &str| found["counts"][key].as_u64().unwrap_or(0);
        s.later.counts = [
            count("uncompleted_count"),
            count("archived_count"),
            count("completed_count"),
        ];
        let items = found["saved_items"].as_array().into_iter().flatten();
        s.later.items = items.filter_map(saved).collect();
        let places = s
            .later
            .items
            .iter()
            .map(|item| (item.channel.clone(), item.ts));
        let places: Vec<_> = places.collect();
        if places.is_empty() {
            s.later.load = Load::Done;
            return;
        }
        cards::fetch(s, &places, |s, found, _| {
            for item in &mut s.later.items {
                item.message = found.get(&(item.channel.clone(), item.ts)).cloned();
            }
            s.later.load = Load::Done;
        });
    });
}

fn show(s: &mut State, tab: Tab) {
    s.later.here = tab;
    s.later.items.clear();
    s.later.load = Load::Now;
    open(s);
}

/// Moves an item to another list, or changes its reminder.
fn update(s: &mut State, (channel, ts): (Id, Ts), change: (&'static str, String)) {
    if change.0 == "mark" {
        let gone = |item: &Saved| item.channel == channel && item.ts == ts;
        s.later.items.retain(|item| !gone(item));
    }
    let params = vec![
        ("item_type", "message".to_owned()),
        ("item_id", channel.to_string()),
        ("ts", ts.to_string()),
        change,
    ];
    s.ask("saved.update", params, |s, result, tx| {
        if let Err(error) = result {
            s.toast(format!("Could not change this item. {error}"), tx);
        }
        open(s);
    });
}

fn remind_rows(place: &(Id, Ts)) -> Vec<Row> {
    let now = Ts::now().secs();
    let then = rune::LocalTime::at(now * 1000);
    // Nine o'clock tomorrow, where the user is.
    let day = 86_400;
    let offset = i64::from(then.offset);
    let morning = ((now + offset).div_euclid(day) + 1) * day + 9 * 3600 - offset;
    let weekday = ((now + offset).div_euclid(day) + 3).rem_euclid(7);
    let monday = morning + (6 - weekday) * day;
    let choices = [
        ("In 20 minutes", now + 20 * 60),
        ("In 1 hour", now + 3600),
        ("In 3 hours", now + 3 * 3600),
        ("Tomorrow at 9:00", morning),
        ("Next Monday at 9:00", monday),
        ("No reminder", 0),
    ];
    let items = choices.map(|(label, due)| {
        let place = place.clone();
        Item::plain(label, move |s, _| {
            update(s, place.clone(), ("date_due", due.to_string()));
        })
        .into()
    });
    items.into()
}

fn more(s: &mut State, place: (Id, Ts), tx: &mut Tx) {
    let tab = s.later.here;
    let (due, moved, gone) = (place.clone(), place.clone(), place.clone());
    let mut rows = vec![Item::more("Remind me", move |_| remind_rows(&due)).into()];
    let (label, mark) = if tab == Tab::Archived {
        ("Move to in progress", "unarchived")
    } else {
        ("Archive", "archived")
    };
    rows.push(
        Item::plain(label, move |s, _| {
            update(s, moved.clone(), ("mark", mark.into()));
        })
        .into(),
    );
    rows.push(Row::Line);
    rows.push(
        Item::plain("Remove from Later", move |s, _| {
            let (channel, ts) = &gone;
            s.later
                .items
                .retain(|item| item.channel != *channel || item.ts != *ts);
            let cmd = s.store_mut().save_for_later(channel, *ts, false);
            s.send(cmd);
        })
        .danger()
        .into(),
    );
    let key = key(&place, "more");
    menus::show(s, rows, [0.0, 0.0], tx);
    menus::beside(s, key, Side::Bottom, Align::End);
}

fn key((channel, ts): &(Id, Ts), part: &str) -> String {
    format!("later-{channel}-{ts}-{part}")
}

pub fn view(s: &State) -> El {
    let ui = &s.later;
    let header = row()
        .w_full()
        .h(50.0)
        .pl(16.0)
        .pr(10.0)
        .center_y()
        .child(sidebar::title(s, "Later"));
    let tab = |key: &'static str, label: &str, tab: Tab, count: u64| {
        let label = if count > 0 {
            format!("{label} {count}")
        } else {
            label.to_owned()
        };
        cards::tab(s, key, None, &label, ui.here == tab).on_press(move |s: &mut State| show(s, tab))
    };
    let tabs = cards::tabs(
        s,
        [
            tab("later-progress", "In progress", Tab::Progress, ui.counts[0]),
            tab("later-archived", "Archived", Tab::Archived, 0),
            tab("later-completed", "Completed", Tab::Completed, 0),
        ],
    );
    let page = col().w_full().h_full().min_h(0.0).child(header).child(tabs);
    if ui.items.is_empty() || ui.load != Load::Done {
        let (title, detail) = match ui.here {
            Tab::Progress => (
                "Save things for later",
                "Use the bookmark on a message to keep it in this list.",
            ),
            Tab::Archived => ("Nothing is archived", "Archive what you do not need now."),
            Tab::Completed => ("Nothing is completed", "What you complete shows here."),
        };
        let notice = cards::notice(s, &ui.load, Icon::Later, title, detail);
        return page.child(cards::retry(notice, &ui.load, open));
    }
    page.child(
        ui::scroller("later-list")
            .grow(1.0)
            .children(ui.items.iter().map(|item| line(s, item))),
    )
}

/// "Due in 45 minutes" or "Overdue by 2 hours".
fn due(at: i64) -> (String, bool) {
    let left = at - Ts::now().secs();
    let span = left.abs();
    let (count, unit) = match span {
        ..3600 => ((span + 59) / 60, "minute"),
        3600..86_400 => (span / 3600, "hour"),
        _ => (span / 86_400, "day"),
    };
    let span = ui::count(count as usize, unit);
    if left < 0 {
        (format!("Overdue by {span}"), true)
    } else {
        (format!("Due in {span}"), false)
    }
}

fn line(s: &State, item: &Saved) -> El {
    let chrome = s.prefs.chrome();
    let place = (item.channel.clone(), item.ts);
    let message = item.message.as_deref();
    let mut head = vec![cards::quiet(s, cards::place(s, &item.channel))];
    if item.due > 0 {
        let (label, late) = due(item.due);
        head.push(text(label).font(theme::LABEL_BOLD).color(if late {
            theme::danger()
        } else {
            chrome.badge
        }));
    }
    let user = message.and_then(|message| message.user.clone());
    let done = s.later.here == Tab::Completed;
    let (check, dots, opened) = (place.clone(), place.clone(), place.clone());
    let button = |part: &str, label: &str, icon: Icon| {
        ui::plain_button(key(&place, part), label)
            .size(28.0, 28.0)
            .hover_fill(chrome.hover())
            .child(icon.el(16.0, chrome.strong))
    };
    let tools = row()
        .px(2.0)
        .radius(8.0)
        .fill(chrome.sidebar)
        .border(1.0, chrome.edge())
        .group_opacity(0.0, 1.0)
        .child(
            button(
                "done",
                if done {
                    "Move to in progress"
                } else {
                    "Mark as completed"
                },
                Icon::Check,
            )
            .on_press(move |s: &mut State| {
                let mark = if done { "uncompleted" } else { "completed" };
                update(s, check.clone(), ("mark", mark.into()));
            }),
        )
        .child(
            button("more", "More actions", Icon::More)
                .on_press(move |s: &mut State, tx: &mut Tx| more(s, dots.clone(), tx)),
        );
    let here = matches!(&s.page, Page::Channel(open) if *open == item.channel);
    let thread = message.and_then(|message| message.thread_ts);
    let said = cards::said(message);
    let line = Line {
        key: key(&place, "row"),
        head,
        user: user.as_ref(),
        other: None,
        root: None,
        mark: None,
        name: message.map_or_else(|| "…".to_owned(), |message| ui::author(s, message)),
        text: match message {
            Some(_) if said.is_some() => String::new(),
            Some(message) => cards::words(s, message),
            None => "This message is not available".to_owned(),
        },
        said,
        when: ui::when(item.ts),
        unread: false,
        strong: false,
        count: 0,
        selected: here && s.later.open.as_ref() == Some(&place),
        blur: crate::plugin_ui::blur_of(s, &item.channel),
    };
    line.view(s)
        .child(el().child(tools).pin(None, Some(8.0), Some(12.0), None))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let (channel, ts) = &opened;
            s.later.open = Some(opened.clone());
            match thread.filter(|root| root != ts) {
                Some(root) => s.open_reply(channel, root, *ts, tx),
                None => s.open_message(channel, *ts, tx),
            }
        })
}
