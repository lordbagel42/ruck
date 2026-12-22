//! A thread in the side pane, and the list of all threads.

use rune::{Cursor, Cx, El, ScrollSpec, Tx, col, el, row, text};
use taut_slack::model::ThreadPreview;
use taut_slack::{Id, Ts};

use super::list;
use super::reactions::join;
use super::row::{self as message_row, Spot};
use crate::icons::Icon;
use crate::plugin_ui::{blur_of, blurred};
use crate::state::State;
use crate::{composer, menus, theme, ui};

pub fn view(s: &State, channel: &Id, root: Ts, cx: &mut Cx<State>) -> El {
    let spot = Spot {
        channel: channel.clone(),
        thread: Some(root),
    };
    col()
        .key("thread")
        .role("complementary")
        .label("Thread")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(header(s, channel, root))
        // The box follows the last reply, and stays at the end once the replies fill the pane.
        .child(
            el().w_full()
                .shrink()
                .min_h(0.0)
                .items_stretch()
                .child(list::scroller(s, &spot)),
        )
        .child(composer::view(s, channel, Some(root), cx))
}

/// Scrolls the open thread to one of its replies.
pub fn show(s: &mut State, channel: &Id, root: Ts, reply: Ts, tx: &mut Tx) {
    super::show_reply(s, channel, root, reply, tx);
}

fn header(s: &State, channel: &Id, root: Ts) -> El {
    let open = taut_plugins::Open {
        channel: Some(channel.clone()),
        thread: Some(root),
    };
    let target = menus::Target::Message {
        channel: channel.clone(),
        ts: root,
    };
    row()
        .w_full()
        .h(50.0)
        .pl(16.0)
        .pr(8.0)
        .gap(4.0)
        .items_center()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(
            text("Thread")
                .role("heading")
                .font(theme::TITLE)
                .color(theme::text())
                .grow(1.0)
                .shrink()
                .truncate(),
        )
        .children(s.plugins.thread_header::<State>(&open))
        .child(
            ui::icon_button("thread-more", "More actions", Icon::More).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    let at = tx.press_point().map_or([0.0; 2], |at| [at.x, at.y]);
                    menus::open(s, target.clone(), at, tx);
                },
            ),
        )
        .child(
            ui::icon_button("close-thread", "Close", Icon::Close)
                .on_press(|s: &mut State, tx: &mut Tx| s.open_pane(None, tx)),
        )
}

/// The line between the first message and the replies.
pub fn count_line(count: u32) -> El {
    let label = match count {
        1 => "1 reply".to_owned(),
        count => format!("{count} replies"),
    };
    row()
        .w_full()
        .h(24.0)
        .pl(16.0)
        .pr(20.0)
        .items_center()
        .gap(8.0)
        .child(text(label).font(theme::LABEL).color(theme::muted()))
        .child(el().grow(1.0).h(1.0).fill(theme::border()))
}

/// Every thread that the user follows.
pub fn all(s: &State, _: &mut Cx<State>) -> El {
    let store = s.store();
    let page = col().key("threads").w_full().grow(1.0).min_h(0.0);
    if store.threads.is_empty() {
        let (title, words) = if store.threads_loaded {
            (
                "No threads yet",
                "Threads that you take part in or follow show here.",
            )
        } else {
            ("Loading threads…", "")
        };
        return page.child(
            col()
                .w_full()
                .grow(1.0)
                .center()
                .gap(8.0)
                .child(text(title).font(theme::TITLE).color(theme::text()))
                .child(text(words).font(theme::BODY).color(theme::muted())),
        );
    }
    let mut cards = col().w_full().px(16.0).pt(16.0).pb(56.0);
    for thread in &store.threads {
        cards = cards.child(card(s, thread));
    }
    page.child(
        col()
            .key("threads-list")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .fill(theme::raised())
            .scroll(ScrollSpec::default())
            .child(cards),
    )
}

fn card(s: &State, thread: &ThreadPreview) -> El {
    let (channel, root) = (thread.channel.clone(), thread.root.ts);
    let known = s.store().channel(&channel).cloned();
    let dm = known.is_some_and(|channel| channel.is_dm());
    let mark = if dm { "" } else { "# " };
    let title = format!("{mark}{}", s.channel_name(&channel));
    let mut people: Vec<String> = Vec::new();
    let me = s.store().me.clone();
    let mut more = 0;
    for user in thread.root.user.iter().chain(&thread.root.reply_users) {
        let name = if *user == me {
            "you".to_owned()
        } else {
            s.user_name(user).to_string()
        };
        if people.contains(&name) {
            continue;
        }
        if people.len() < 4 {
            people.push(name);
        } else {
            more += 1;
        }
    }
    if more > 0 {
        people.push(format!("{more} others"));
    }
    let spot = Spot {
        channel: channel.clone(),
        thread: Some(root),
    };
    let (jump, open) = (channel.clone(), channel.clone());
    let mut messages = vec![thread.root.clone()];
    messages.extend(thread.replies.iter().cloned());
    let hidden = thread
        .root
        .reply_count
        .saturating_sub(thread.replies.len() as u32);
    let mut body = col()
        .w_full()
        .pt(4.0)
        .radius(12.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .child(message_row::view(s, &spot, &messages, 0));
    if hidden > 0 {
        body = body.child(
            text(match hidden {
                1 => "Show 1 more reply".to_owned(),
                count => format!("Show {count} more replies"),
            })
            .key("more")
            .role("button")
            .font(theme::BODY)
            .color(theme::link())
            .cursor(Cursor::Pointer)
            .pl(60.0)
            .py(4.0)
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_thread(&open, root, tx)),
        );
    }
    for at in 1..messages.len() {
        body = body.child(message_row::view(s, &spot, &messages, at));
    }
    let reply = channel.clone();
    body = body.child(
        row()
            .key("reply")
            .role("button")
            .label("Reply")
            .cursor(Cursor::Pointer)
            .mx(20.0)
            .mt(8.0)
            .mb(16.0)
            .h(42.0)
            .px(12.0)
            .items_center()
            .radius(8.0)
            .border(1.0, theme::edge())
            .hover_border(theme::input_edge())
            .child(text("Reply…").font(theme::BODY).color(theme::faint()))
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_thread(&reply, root, tx)),
    );
    let blur = blur_of(s, &channel);
    let body = blurred(body, blur.text);
    col()
        .key(format!("thread-card-{channel}-{root}"))
        .hover_group()
        .w_full()
        .mb(32.0)
        .child(
            col()
                .mx(8.0)
                .mb(12.0)
                .items_start()
                .child(
                    text(title)
                        .key("channel")
                        .role("button")
                        .font(theme::BODY_BOLD)
                        .color(theme::text())
                        .cursor(Cursor::Pointer)
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            s.open_message(&jump, root, tx);
                        }),
                )
                .child(
                    text(join(&people))
                        .font(theme::SMALL)
                        .color(theme::muted())
                        .max_w_full()
                        .truncate(),
                ),
        )
        .child(body)
}
