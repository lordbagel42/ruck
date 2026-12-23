//! What stands over the lists: the titles, the filters, the order, and the menus that clean up.

use rune::{Align, El, Side, Tx, col, row, spacer, text};

use super::item::Kept;
use super::{HIDES, Picks, SHOWS_OPEN, SORT, bulk, bulk_after, note, part, pick, picked, picks};
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::state::{Pane, State};
use crate::{theme, times, ui};

const FILTER: &str = "todo-filter";
const ORDER: &str = "todo-sort";
const CLEAN: &str = "todo-clean";
const CLEAN_SAVED: &str = "saved-clean";
const DAY: i64 = 86_400;

/// An icon with a caret, which opens a menu.
fn opener(s: &State, key: &str, label: &str, icon: Icon) -> El {
    let button = ui::plain_button(key.to_owned(), label)
        .size(54.0, 28.0)
        .gap(6.0)
        .radius(8.0)
        .border(1.0, theme::border())
        .hover_fill(theme::hover())
        .child(icon.el(16.0, theme::body()))
        .child(Icon::Down.el(14.0, theme::body()));
    if menus::is_open(s, key) {
        button.fill(theme::hover())
    } else {
        button
    }
}

pub fn title(s: &State) -> El {
    let adding = s.pane == Some(Pane::Todo(None));
    let ink = if adding {
        theme::faint()
    } else {
        theme::text()
    };
    let add = row()
        .key("todo-add")
        .role("button")
        .label("Add To-do")
        .h(28.0)
        .px(12.0)
        .gap(6.0)
        .center()
        .radius(4.0)
        .child(Icon::AddTodo.el(16.0, ink))
        .child(text("Add To-do").font(theme::LABEL_BOLD).color(ink));
    let add = if adding {
        add.disabled(true).fill(theme::surface())
    } else {
        add.border(1.0, theme::edge())
            .focusable(true)
            .press_on_return()
            .cursor(rune::Cursor::Pointer)
            .hover_fill(theme::hover())
            .on_press(note::start)
    };
    row()
        .w_full()
        .h(50.0)
        .pl(20.0)
        .pr(8.0)
        .gap(8.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(
            text("To-dos")
                .role("heading")
                .font(theme::TITLE)
                .color(theme::text()),
        )
        .child(spacer())
        .child(add)
        .child(opener(s, CLEAN, "Clean up", Icon::Broom).on_press(clean_menu))
}

pub fn bar(s: &State) -> El {
    let count = picked(s);
    let ink = if count > 0 {
        theme::link()
    } else {
        theme::body()
    };
    let opened = menus::is_open(s, FILTER);
    let filter = ui::plain_button(FILTER, "Filter")
        .role("button")
        .h(32.0)
        .px(12.0)
        .gap(6.0)
        .radius(8.0)
        .border(1.0, if count > 0 { ink } else { theme::border() })
        .child(Icon::Filter.el(16.0, ink))
        .child(text("Filter").font(theme::LABEL_BOLD).color(ink))
        .children((count > 0).then(|| {
            text(format!("({count})"))
                .font(theme::LABEL_BOLD)
                .color(ink)
        }))
        .child(if opened { Icon::Up } else { Icon::Down }.el(14.0, ink))
        .on_press(|s: &mut State, tx: &mut Tx| {
            menus::show_ticks(s, filter_rows, FILTER, Align::Start, tx);
            menus::width(s, 260.0);
        });
    let filter = if count > 0 {
        filter.fill(theme::blue_wash())
    } else {
        filter.hover_fill(theme::hover())
    };
    row()
        .w_full()
        .h(64.0)
        .px(16.0)
        .center_y()
        .child(filter)
        .child(spacer())
        .child(opener(s, ORDER, "Sort", Icon::Sort).on_press(sort_menu))
}

fn filter_rows(s: &State) -> Vec<Row> {
    let now = picks(s);
    let line = |label: &str, at: usize| {
        let turn = move |s: &mut State, _: &mut Tx| {
            let mut next = picks(s);
            next[at] ^= true;
            pick(s, next);
        };
        Item::plain(label, turn).tick(now[at])
    };
    let all = !now.contains(&false);
    // What is done has no reminder.
    let only_done = now[1] && !now[0];
    vec![
        Row::View(|_| {
            text("Filter by")
                .font(theme::BODY_BOLD)
                .color(theme::text())
                .px(24.0)
                .py(4.0)
        }),
        Item::plain("Select all", move |s, _| {
            pick(s, if all { Picks::default() } else { [true; 5] });
        })
        .tick(all)
        .into(),
        Row::Line,
        Row::Heading("Status".into()),
        line("In-progress", 0).into(),
        line("Completed", 1).into(),
        Row::Line,
        Row::Heading("Reminders".into()),
        line("Overdue to-dos", 2).off(only_done).into(),
        line("Upcoming reminders", 3).off(only_done).into(),
        line("No reminder scheduled", 4).off(only_done).into(),
    ]
}

fn sort_menu(s: &mut State, tx: &mut Tx) {
    let now = s.store().pref_text(SORT).to_owned();
    let line = |label: &str, order: &'static str| {
        let usual = now.is_empty() && order == "date_due";
        Item::plain(label, move |s, _| super::sort_by(s, order)).checked(now == order || usual)
    };
    let rows = vec![
        Row::Heading("Sort by".into()),
        line("Due date", "date_due").into(),
        line("Earliest date created", "earliest_date_created").into(),
        line("Latest date created", "latest_date_created").into(),
    ];
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, ORDER, Side::Bottom, Align::End);
    menus::width(s, 224.0);
}

/// A change of many items at Slack, with the question before it and what it says after.
struct Sweep {
    label: &'static str,
    ask: [&'static str; 3],
    method: &'static str,
    params: &'static [(&'static str, &'static str)],
    done: &'static str,
}

const COMPLETE: [Sweep; 3] = [
    Sweep {
        label: "All",
        ask: [
            "Complete all to-dos?",
            "All to-do items will be marked as completed. This can\u{2019}t be undone.",
            "Complete all",
        ],
        method: "saved.markCompleted",
        params: &[("filter", "none")],
        done: "",
    },
    Sweep {
        label: "Only overdue",
        ask: [
            "Complete all overdue to-dos?",
            "All overdue to-do items will be marked as completed. This can\u{2019}t be undone.",
            "Complete all",
        ],
        method: "saved.markCompleted",
        params: &[("filter", "todo_overdue_all")],
        done: "",
    },
    Sweep {
        label: "Only overdue by 30+ days",
        ask: [
            "Complete to-dos overdue 30+ days?",
            "All to-do items overdue by 30+ days will be marked as completed. This can\u{2019}t be undone.",
            "Complete all",
        ],
        method: "saved.markCompleted",
        params: &[("filter", "todo_overdue")],
        done: "",
    },
];

const CLEAR: [Sweep; 3] = [
    Sweep {
        label: "All",
        ask: [
            "Clear all to-dos?",
            "All to-do items, including completed ones, will be removed from your to-do list. This can\u{2019}t be undone.",
            "Clear all",
        ],
        method: "saved.bulkDelete",
        params: &[("delete_all", "true"), ("filter", "todo_with_completed")],
        done: "All to-dos cleared",
    },
    Sweep {
        label: "Only in-progress",
        ask: [
            "Clear all in-progress to-dos?",
            "All in-progress to-do items will be removed from your to-do list. This can\u{2019}t be undone.",
            "Clear all",
        ],
        method: "saved.bulkDelete",
        params: &[("delete_all", "true"), ("filter", "todo")],
        done: "In-progress to-dos cleared",
    },
    Sweep {
        label: "Only completed",
        ask: [
            "Clear all completed to-dos?",
            "All completed to-do items will be removed from your to-do list. This can\u{2019}t be undone.",
            "Clear all",
        ],
        method: "saved.bulkDelete",
        params: &[("delete_all", "true"), ("filter", "completed")],
        done: "Completed to-dos cleared",
    },
];

impl Sweep {
    fn run(&self, s: &mut State) {
        let params = self.params.iter();
        let params = params.map(|(name, value)| (*name, (*value).to_owned()));
        bulk(s, self.method, params.collect(), self.done);
    }

    fn row(&'static self, danger: bool, off: bool) -> Row {
        Item::plain(self.label, move |s, _| {
            bulk_after(s, self.ask, danger, |s| self.run(s));
        })
        .off(off)
        .into()
    }
}

fn clean_menu(s: &mut State, tx: &mut Tx) {
    let old = times::now() - 30 * DAY;
    let items = &s.later.items;
    let open = items.iter().filter(|item| item.kept == Kept::Todo);
    let is_old = |item: &&super::Item| item.reminds().is_some_and(|due| due < old);
    // What is not loaded yet can be old too.
    let known = s.later.feeds[0].next.is_none();
    let (some, late, long) = (
        s.later.counts.open > 0 || open.clone().next().is_some(),
        s.later.counts.late > 0,
        !known || open.clone().any(|item| is_old(&item)),
    );
    let done = s.later.counts.done > 0 || items.iter().any(|item| item.kept == Kept::Done);
    let rows = vec![
        Row::Heading("Clean up".into()),
        Item::more("Complete to-dos", move |_| {
            let off = [!some, !late, !late || !long];
            let rows = COMPLETE.iter().zip(off);
            rows.map(|(sweep, off)| sweep.row(false, off)).collect()
        })
        .into(),
        Item::more("Clear to-dos", move |_| {
            let off = [!some && !done, !some, !done];
            let rows = CLEAR.iter().zip(off);
            rows.map(|(sweep, off)| sweep.row(true, off)).collect()
        })
        .into(),
        Item::plain("Remove deleted messages", |s, _| {
            let params = vec![
                ("delete_all", "true".to_owned()),
                ("filter", "todo_deleted_messages".into()),
            ];
            let done = "To-dos for deleted messages removed";
            bulk(s, "saved.bulkDelete", params, done);
        })
        .into(),
    ];
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, CLEAN, Side::Bottom, Align::End);
    menus::width(s, 256.0);
}

/// The title of the list that shows while the pointer rests on the tab of the rail.
pub fn peek_title(s: &State) -> El {
    let here = part(s, Kept::Todo).len();
    let count = match (s.store().pref_on(SHOWS_OPEN, true), hides(s)) {
        (true, false) => here.max(s.later.counts.open),
        _ => here,
    };
    row()
        .w_full()
        .h(44.0)
        .px(16.0)
        .gap(8.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(text("To-dos").font(theme::BODY_BOLD).color(theme::text()))
        .children((count > 0).then(|| {
            text(format!("{count} in progress"))
                .font(theme::LABEL)
                .color(theme::muted())
        }))
}

fn hides(s: &State) -> bool {
    let store = s.store();
    HIDES.iter().any(|name| store.pref_on(name, false))
}

/// The page under Home with what the user saved.
pub fn saved_page(s: &State) -> El {
    let title = row()
        .w_full()
        .h(49.0)
        .pl(16.0)
        .pr(16.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(
            text("Saved")
                .role("heading")
                .font(theme::TITLE)
                .color(theme::text()),
        )
        .child(spacer())
        .child(opener(s, CLEAN_SAVED, "Clean up", Icon::Broom).on_press(clean_saved_menu));
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(title)
        .child(super::row::saved(s))
}

fn clean_saved_menu(s: &mut State, tx: &mut Tx) {
    let none = part(s, Kept::Saved).is_empty();
    let rows = vec![
        Row::Heading("Clean up".into()),
        Item::more("Move saved items to to-dos", |_| {
            let days = [
                ("Last 3 days", 3),
                ("Last 7 days", 7),
                ("Last 15 days", 15),
                ("All saved items", 0),
            ];
            let row = |(label, days): (&str, i64)| {
                let run = move |s: &mut State, _: &mut Tx| {
                    let mut params = vec![("direction", "to_todo".to_owned())];
                    if days > 0 {
                        params.push(("timestamp", (times::now() - days * DAY).to_string()));
                    }
                    let done = "Saved items moved to to-dos";
                    bulk(s, "saved.bulkUpdate", params, done);
                };
                Item::plain(label, run).into()
            };
            days.map(row).into()
        })
        .off(none)
        .into(),
        Item::plain("Remove all saved items", |s, _| {
            let ask = [
                "Remove all saved items?",
                "This action can\u{2019}t be undone. All of your saved items will be permanently removed.",
                "Remove all",
            ];
            bulk_after(s, ask, true, |s| {
                let params = vec![
                    ("delete_all", "true".to_owned()),
                    ("filter", "saved_with_archived".into()),
                ];
                bulk(s, "saved.bulkDelete", params, "All saved items removed");
            });
        })
        .danger()
        .off(none)
        .into(),
    ];
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, CLEAN_SAVED, Side::Bottom, Align::End);
    menus::width(s, 256.0);
}
