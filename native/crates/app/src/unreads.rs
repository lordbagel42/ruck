//! The page with every unread message, by conversation.

use std::sync::Arc;

use rune::{Cursor, Cx, El, Tx, col, el, row, text};
use taut_slack::Id;
use taut_slack::engine::Cmd;
use taut_slack::model::Message;

use crate::icons::Icon;
use crate::messages::row::{self as messages_row, Spot};
use crate::state::{Page, State};
use crate::ui::{self, Look};
use crate::{sidebar, theme};

/// How many conversations show before the user asks for more.
const STEP: usize = 10;
/// How many messages of one conversation show.
const MOST: usize = 20;

#[derive(Default)]
pub struct Ui {
    /// The conversations in the order they had when the page opened, so that nothing moves.
    list: Vec<Id>,
    shown: usize,
    closed: Vec<Id>,
}

pub fn open(s: &mut State, tx: &mut Tx) {
    s.unreads = Ui {
        list: sidebar::order(s)
            .into_iter()
            .filter(|id| {
                let store = s.store();
                store.channel(id).is_some_and(|one| store.is_unread(one))
            })
            .collect(),
        shown: STEP,
        closed: Vec::new(),
    };
    load(s, 0);
    s.go(Page::Unreads, tx);
}

fn load(s: &mut State, from: usize) {
    let some = s.unreads.list.iter().take(s.unreads.shown).skip(from);
    let some: Vec<Id> = some.cloned().collect();
    for channel in some {
        let known = s
            .store()
            .timeline(&channel)
            .is_some_and(|timeline| !timeline.messages.is_empty() && !timeline.stale);
        if !known {
            let before = None;
            s.send(Cmd::History { channel, before });
        }
    }
}

fn read(s: &mut State, id: &Id) {
    let cmd = s.store_mut().mark_channel_read(id);
    s.send(cmd);
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let ui = &s.unreads;
    let left: Vec<&Id> = ui
        .list
        .iter()
        .filter(|id| {
            let store = s.store();
            store.channel(id).is_some_and(|one| store.is_unread(one))
        })
        .collect();
    let title = row()
        .w_full()
        .h(50.0)
        .px(20.0)
        .gap(8.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(
            text("All unreads")
                .role("heading")
                .font(theme::TITLE)
                .color(theme::text())
                .grow(1.0),
        )
        .children((!left.is_empty()).then(|| {
            ui::small_button("read-all", "Mark all as read", Look::Plain).on_press(
                |s: &mut State| {
                    for id in s.unreads.list.clone() {
                        read(s, &id);
                    }
                },
            )
        }));
    let page = col().w_full().grow(1.0).min_h(0.0).child(title);
    if left.is_empty() {
        return page.child(ui::notice(
            Icon::Check,
            "You are all caught up",
            "New messages show here when they come.",
        ));
    }
    let more = left.len().saturating_sub(ui.shown);
    page.child(
        ui::scroller("unreads")
            .grow(1.0)
            .pb(24.0)
            .children(left.iter().take(ui.shown).map(|id| group(s, id)))
            .children((more > 0).then(|| {
                row().w_full().justify_center().py(16.0).child(
                    ui::button("more-unreads", &format!("Show {more} more"), Look::Plain).on_press(
                        |s: &mut State| {
                            let from = s.unreads.shown;
                            s.unreads.shown += STEP;
                            load(s, from);
                        },
                    ),
                )
            })),
    )
}

fn group(s: &State, id: &Id) -> El {
    let store = s.store();
    let Some(channel) = store.channel(id).cloned() else {
        return el();
    };
    let me = store.me.clone();
    let messages: Option<Vec<Arc<Message>>> = store.timeline(id).map(|timeline| {
        let new = timeline
            .messages
            .iter()
            .filter(|message| message.ts > channel.last_read && message.user.as_ref() != Some(&me));
        new.cloned().collect()
    });
    drop(store);
    let closed = s.unreads.closed.contains(id);
    let count = messages.as_ref().map_or(0, Vec::len);
    let (fold, go, done) = (id.clone(), id.clone(), id.clone());
    let head = row()
        .key(format!("unread-{id}"))
        .w_full()
        .h(44.0)
        .px(12.0)
        .gap(6.0)
        .center_y()
        .fill(theme::canvas())
        .border_sides([1.0, 0.0, 1.0, 0.0], theme::border())
        .child(
            ui::icon_button(
                format!("fold-{id}"),
                if closed { "Expand" } else { "Collapse" },
                if closed {
                    Icon::CaretRight
                } else {
                    Icon::CaretDown
                },
            )
            .on_press(move |s: &mut State| {
                let list = &mut s.unreads.closed;
                match list.iter().position(|one| *one == fold) {
                    Some(at) => {
                        list.remove(at);
                    }
                    None => list.push(fold.clone()),
                }
            }),
        )
        .child(sidebar::channel_mark(s, &channel, theme::text()))
        .child(
            text(s.channel_name(id).to_string())
                .key(format!("unread-name-{id}"))
                .role("link")
                .font(theme::NAME)
                .color(theme::text())
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .shrink()
                .truncate()
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_channel(&go, tx)),
        )
        .child(
            text(if count > 0 {
                ui::count(count, "new message")
            } else {
                String::new()
            })
            .font(theme::LABEL)
            .color(theme::muted()),
        )
        .child(rune::spacer())
        .child(
            ui::small_button(format!("read-{id}"), "Mark as read", Look::Plain)
                .on_press(move |s: &mut State| read(s, &done)),
        );
    let group = col().w_full().child(head);
    if closed {
        return group;
    }
    let Some(messages) = messages else {
        return group.child(ui::loading("Loading messages"));
    };
    let spot = Spot {
        channel: id.clone(),
        thread: None,
    };
    let skipped = messages.len().saturating_sub(MOST);
    let rows = (skipped..messages.len()).map(|at| messages_row::view(s, &spot, &messages, at));
    group.child(col().w_full().py(8.0).children(rows))
}
