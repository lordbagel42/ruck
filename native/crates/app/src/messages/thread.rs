//! A thread in the side pane, and the list of all threads.

use std::sync::Arc;

use rune::{Cursor, Cx, El, ScrollSpec, Tx, col, el, row, text};
use rustc_hash::{FxHashMap, FxHashSet};
use taut_slack::model::{Message, ThreadPreview};
use taut_slack::store::Load;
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

/// The page of all threads.
#[derive(Default)]
pub struct Page {
    /// Threads that show each reply.
    unfolded: FxHashSet<(Id, Ts)>,
    /// The thread with an open box to write in.
    replying: Option<(Id, Ts)>,
    /// How far the user had read each thread when the page opened.
    lines: FxHashMap<(Id, Ts), Ts>,
    visible: FxHashSet<(Id, Ts)>,
}

impl Page {
    pub fn line(&self, spot: &Spot) -> Option<Ts> {
        let root = spot.thread?;
        self.lines.get(&(spot.channel.clone(), root)).copied()
    }

    /// Changes whenever the reader unfolds something.
    pub fn folds(&self) -> usize {
        self.unfolded.len()
    }
}

/// More threads are here. Keeps where their unread replies start.
pub fn landed(s: &mut State) {
    let lines: Vec<((Id, Ts), Ts)> = {
        let store = s.store();
        let unread = store.threads.iter().filter(|thread| thread.unread > 0);
        let line = |thread: &ThreadPreview| {
            let key = (thread.channel.clone(), thread.root.ts);
            Some((key, thread.root.last_read?))
        };
        unread.filter_map(line).collect()
    };
    for (key, line) in lines {
        s.messages.page.lines.entry(key).or_insert(line);
    }
}

/// Marks the threads that the user sees as read.
pub fn read_visible(s: &mut State) -> bool {
    if !s.window_focused || s.page != crate::state::Page::Threads {
        return false;
    }
    let seen: Vec<(Id, Ts)> = {
        let store = s.store();
        let threads = store.threads.iter().filter(|thread| thread.unread > 0);
        let keys = threads.map(|thread| (thread.channel.clone(), thread.root.ts));
        keys.filter(|key| s.messages.page.visible.contains(key))
            .collect()
    };
    for (channel, root) in &seen {
        let cmd = s.store_mut().mark_thread_read(channel, *root);
        s.send(cmd);
    }
    !seen.is_empty()
}

/// Every thread that the user follows.
pub fn all(s: &State, cx: &mut Cx<State>) -> El {
    let store = s.store();
    let page = col().key("threads").w_full().grow(1.0).min_h(0.0);
    if store.threads.is_empty() {
        return page.child(if store.threads_loaded {
            ui::notice(
                Icon::Thread,
                "No threads yet",
                "Threads that you take part in or follow show here.",
            )
        } else {
            ui::loading("Loading threads")
        });
    }
    let mut cards = col().w_full().px(16.0).pt(16.0).pb(56.0);
    for thread in &store.threads {
        cards = cards.child(card(s, thread, cx));
    }
    if store.has_older_threads() {
        cards = cards.child(ui::loading("Loading more threads").on_visible(
            |s: &mut State, on, _| {
                if on {
                    let cmd = s.store_mut().load_older_threads();
                    s.send(cmd);
                }
            },
        ));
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

/// Who wrote in a thread, such as `leo, ada and you`.
fn people(s: &State, root: &Message) -> String {
    let mut people: Vec<String> = Vec::new();
    let mut more = 0;
    for user in root.user.iter().chain(&root.reply_users) {
        let name = if *user == s.store().me {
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
    match more {
        0 => {}
        1 => people.push("1 other".to_owned()),
        more => people.push(format!("{more} others")),
    }
    join(&people)
}

fn card(s: &State, thread: &ThreadPreview, cx: &mut Cx<State>) -> El {
    let (channel, root) = (thread.channel.clone(), thread.root.ts);
    let key = (channel.clone(), root);
    let known = s.store().channel(&channel).cloned();
    let dm = known.is_some_and(|channel| channel.is_dm());
    let mark = if dm { "" } else { "# " };
    let title = format!("{mark}{}", s.channel_name(&channel));
    let spot = Spot {
        channel: channel.clone(),
        thread: Some(root),
    };
    // Once the thread itself is loaded, the card has what the user sends too.
    let store = s.store();
    let loaded = store
        .thread(&channel, root)
        .filter(|timeline| timeline.load == Load::Ready);
    let mut messages = vec![thread.root.clone()];
    match loaded {
        Some(timeline) => {
            let whole = s.messages.page.unfolded.contains(&key);
            let from = thread.replies.first().map_or(Ts::ZERO, |first| first.ts);
            let shown =
                |message: &&Arc<Message>| message.ts != root && (whole || message.ts >= from);
            messages.extend(timeline.messages.iter().filter(shown).cloned());
        }
        None => messages.extend(thread.replies.iter().cloned()),
    }
    let total = loaded.map_or(thread.root.reply_count as usize, |timeline| {
        timeline.messages.len() - 1
    });
    let hidden = total.saturating_sub(messages.len() - 1);
    let mut body = col()
        .w_full()
        .pt(4.0)
        .radius(12.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .child(message_row::view(s, &spot, &messages, 0));
    if hidden > 0 {
        let key = key.clone();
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
            .on_press(move |s: &mut State| {
                s.messages.page.unfolded.insert(key.clone());
                load(s, &key);
            }),
        );
    }
    for at in 1..messages.len() {
        body = body.child(message_row::view(s, &spot, &messages, at));
    }
    let box_at = if s.messages.page.replying.as_ref() == Some(&key) {
        composer::view(s, &channel, Some(root), cx).pt(8.0)
    } else {
        let key = key.clone();
        row()
            .key("reply")
            .role("button")
            .label("Reply")
            .focusable(true)
            .press_on_return()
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
            .on_press(move |s: &mut State, tx: &mut Tx| {
                s.messages.page.replying = Some(key.clone());
                load(s, &key);
                let spot = composer::Spot::new(&key.0, Some(key.1));
                tx.focus_when_shown(composer::key(&spot), false);
            })
    };
    // The end of the card shows the newest reply, so the user has read the thread there.
    let body = body.child(box_at.on_visible(move |s: &mut State, on, _| {
        let visible = &mut s.messages.page.visible;
        if on {
            visible.insert(key.clone());
        } else {
            visible.remove(&key);
        }
    }));
    let blur = blur_of(s, &channel);
    let body = blurred(body, blur.text);
    let jump = channel.clone();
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
                    text(people(s, &thread.root))
                        .font(theme::SMALL)
                        .color(theme::muted())
                        .max_w_full()
                        .truncate(),
                ),
        )
        .child(body)
}

fn load(s: &mut State, (channel, root): &(Id, Ts)) {
    let cmd = s.store_mut().open_thread(channel, *root);
    s.send(cmd);
}
