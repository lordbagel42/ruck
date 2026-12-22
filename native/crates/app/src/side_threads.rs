//! The unread threads that show under their conversation in the sidebar.

use std::sync::Arc;

use rune::{Color, Cursor, El, LineCap, PointerPress, Shape, Tx, canvas, el, memo, row, text};
use rustc_hash::FxHashSet;
use taut_slack::engine::Event;
use taut_slack::unread_threads::UnreadThread;
use taut_slack::{Id, Ts};

use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::messages::body;
use crate::plugin_ui::{blur_of, blurred};
use crate::sidebar::{ROW, Spot};
use crate::state::{Page, Pane, State};
use crate::{cards, composer, theme, ui};

const MENTIONS: [&str; 5] = [
    "at_user",
    "at_user_group",
    "at_channel",
    "at_everyone",
    "keyword",
];
/// Slack's own client asks for this many conversations at a time.
const BATCH: usize = 16;
/// A conversation with more threads shows 2 of them, and a line for the others.
const MOST: usize = 3;

#[derive(Default)]
pub struct Ui {
    /// The conversations that show all their threads.
    pub all: FxHashSet<Id>,
    /// The open thread and where its line is, so that it stays there once it is read.
    pub open: Option<(Id, Ts, usize)>,
}

/// Something arrived and is in the store.
pub fn landed(s: &mut State, event: &Event) {
    match event {
        Event::Boot(_) | Event::BootAgain(_) | Event::ThreadsState(_) => load(s),
        Event::Message { message, .. } if message.is_reply() => fill(s),
        _ => {}
    }
}

/// Asks for the threads of the conversations where Slack counts others.
pub fn load(s: &mut State) {
    let mut stale = s.store_mut().unread_threads.take_stale();
    stale.sort_unstable();
    stale.dedup();
    for channels in stale.chunks(BATCH) {
        ask(s, channels.to_vec());
    }
}

fn ask(s: &mut State, channels: Vec<Id>) {
    let ids: Vec<&str> = channels.iter().map(|id| &**id).collect();
    let params = vec![
        ("channel_ids", ids.join(",")),
        ("types", format!("{},thread_v2,dm", MENTIONS.join(","))),
        ("unread_only", "true".into()),
        ("mode", "chrono_unreads".into()),
        ("limit", "50".into()),
    ];
    s.ask("activity.feed", params, move |s, result, _| {
        let Ok(found) = result else {
            return;
        };
        let items = found["items"].as_array().into_iter().flatten();
        let threads = unread(items);
        let mut store = s.store_mut();
        store.unread_threads.set(&channels, threads);
        store.sidebar_version += 1;
        drop(store);
        fill(s);
    });
}

/// The threads in Slack's list of news, which has the newest first.
fn unread<'a>(items: impl Iterator<Item = &'a serde_json::Value>) -> Vec<(Id, UnreadThread)> {
    let mut out: Vec<(Id, UnreadThread)> = Vec::new();
    for item in items.filter(|item| item["is_unread"] != false) {
        let news = &item["item"];
        let kind = news["type"].as_str().unwrap_or_default();
        let mention = MENTIONS.contains(&kind);
        let place = match kind {
            "thread_v2" => &news["bundle_info"]["payload"]["thread_entry"],
            _ if mention => &news["message"],
            _ => continue,
        };
        let channel = place["channel_id"].as_str().or(place["channel"].as_str());
        let ts = |name: &str| Ts::parse(place[name].as_str()?);
        let latest = ts("latest_ts").or_else(|| ts("ts"));
        let (Some(channel), Some(root), Some(latest)) = (channel, ts("thread_ts"), latest) else {
            continue;
        };
        let known = out
            .iter_mut()
            .find(|(id, thread)| **id == *channel && thread.root == root);
        if let Some((_, thread)) = known {
            thread.mentions += u32::from(mention);
            thread.latest = thread.latest.max(latest);
        } else {
            let thread = UnreadThread {
                root,
                latest,
                mentions: u32::from(mention),
                message: None,
            };
            out.push((Id::new(channel), thread));
        }
    }
    out
}

/// Loads the first messages, which name the threads.
fn fill(s: &mut State) {
    let missing = s.store().unread_threads.missing();
    let mut wanted = Vec::new();
    for (channel, root) in missing {
        let known = s.store().message(&channel, root).cloned();
        match known {
            Some(message) => s.store_mut().unread_threads.fill(&channel, message),
            None => wanted.push((channel, root)),
        }
    }
    if wanted.is_empty() {
        return;
    }
    cards::fetch(s, &wanted, |s, found, _| {
        let mut store = s.store_mut();
        for ((channel, _), message) in found {
            store.unread_threads.fill(&channel, message);
        }
        store.sidebar_version += 1;
    });
}

/// One line under a conversation.
#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Thread {
        root: Ts,
        last: bool,
    },
    /// Shows the other threads, or hides them again.
    More {
        all: bool,
    },
}

/// The lines under a conversation.
pub fn lines(s: &State, channel: &Id) -> Vec<Line> {
    let store = s.store();
    let mut roots: Vec<Ts> = store
        .unread_threads
        .of(channel)
        .iter()
        .map(|one| one.root)
        .collect();
    let open = match &s.page {
        Page::Thread { channel: at, root } if at == channel => Some(*root),
        _ => None,
    };
    if let Some(root) = open {
        let mut held = s.sidebar.threads.borrow_mut();
        match roots.iter().position(|one| *one == root) {
            Some(at) => held.open = Some((channel.clone(), root, at)),
            None => {
                if let Some((id, known, at)) = &held.open
                    && (id, *known) == (channel, root)
                {
                    roots.insert((*at).min(roots.len()), root);
                }
            }
        }
    }
    let count = roots.len();
    let all = s.sidebar.threads.borrow().all.contains(channel);
    if count > MOST && !all {
        let rest = roots.split_off(MOST - 1);
        roots.extend(open.filter(|root| rest.contains(root)));
    }
    let more = count > MOST && (all || roots.len() < count);
    let last = roots.len();
    let threads = roots
        .into_iter()
        .enumerate()
        .map(|(at, root)| Line::Thread {
            root,
            last: at + 1 == last && !more,
        });
    let mut lines: Vec<Line> = threads.collect();
    lines.extend(more.then_some(Line::More { all }));
    lines
}

pub fn key(channel: &Id, line: &Line) -> String {
    match line {
        Line::Thread { root, .. } => format!("thread-{channel}-{root}"),
        Line::More { .. } => format!("threads-{channel}"),
    }
}

/// The line from the conversation to its thread.
fn branch(last: bool, color: Color) -> El {
    let path = if last {
        "M12 0V10Q12 14 16 14H17"
    } else {
        "M12 0V28M12.500 14H17"
    };
    let shape = Shape::new().view_box(28.0, 28.0);
    canvas(shape.stroke_svg(path, 1.0, LineCap::Round, color))
        .size(28.0, 28.0)
        .a11y_hidden()
}

fn shell(s: &State, key: String, last: bool, selected: bool) -> El {
    let chrome = s.prefs.chrome();
    let plate = el()
        .pin(Some(20.0), Some(0.0), Some(0.0), Some(0.0))
        .radius(6.0);
    let plate = if selected {
        plate.fill(chrome.selected)
    } else {
        plate.fill(chrome.hover()).group_opacity(0.0, 1.0)
    };
    row()
        .key(key)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover_group()
        .h(ROW)
        .ml(28.0)
        .mr(8.0)
        .pr(6.0)
        .center_y()
        .radius(6.0)
        .child(plate)
        .child(branch(last, theme::alpha(chrome.text, 0.3)).mr(4.0))
}

pub fn draw(s: &State, channel: &Id, line: &Line, spot: Option<Spot>) -> El {
    match line {
        Line::Thread { root, last } => thread(s, channel, *root, *last, spot),
        Line::More { all } => dress(s, more(s, channel, *all), spot),
    }
}

/// See [`Spot::dress`]. The mark of the section is as wide as at the conversations.
fn dress(s: &State, line: El, spot: Option<Spot>) -> El {
    match spot {
        Some(spot) if spot.over => spot.dress(s, line.ml(8.0).pl(20.0)),
        Some(spot) => spot.dress(s, line),
        None => line,
    }
}

fn more(s: &State, channel: &Id, all: bool) -> El {
    let label = if all { "Show less" } else { "Show all" };
    let id = channel.clone();
    shell(s, key(channel, &Line::More { all }), true, false)
        .role("button")
        .label(label)
        .description("More unread threads")
        .on_press(move |s: &mut State| {
            let threads = s.sidebar.threads.get_mut();
            if !threads.all.remove(&id) {
                threads.all.insert(id.clone());
            }
            s.store_mut().sidebar_version += 1;
        })
        .child(
            text(label)
                .font(theme::CAPTION)
                .color(s.prefs.chrome().text),
        )
}

fn thread(s: &State, channel: &Id, root: Ts, last: bool, spot: Option<Spot>) -> El {
    let (first, known) = {
        let store = s.store();
        let known = store.unread_threads.get(channel, root).cloned();
        (store.message(channel, root).cloned(), known)
    };
    let selected = matches!(&s.page, Page::Thread { channel: at, root: open } if (at, *open) == (channel, root));
    let mentions = known.as_ref().map_or(0, |known| known.mentions);
    let facts = (
        s.look(),
        (selected, last, known.is_some(), mentions),
        first.as_ref().map(|first| first.revision),
        s.prefs.sidebar_theme.clone(),
        spot.clone(),
    );
    let key = key(channel, &Line::Thread { root, last });
    memo(key.clone(), facts, || {
        let chrome = s.prefs.chrome();
        // Also in focus mode, as in Slack.
        let font = if known.is_some() {
            theme::NAME
        } else {
            theme::BODY
        };
        let color = match (selected, known.is_some()) {
            (true, _) => chrome.on_selected,
            (_, true) => chrome.strong,
            _ => chrome.text,
        };
        let blur = if selected {
            0.0
        } else {
            blur_of(s, channel).name
        };
        let words = first.as_ref().map(|first| cards::words(s, first));
        let name = match &first {
            None => el()
                .grow(1.0)
                .child(el().w_frac(0.7).h(8.0).radius(4.0).fill(chrome.hover())),
            Some(first) => {
                let rich = !first.body.is_empty();
                let paint = body::Paint {
                    style: font,
                    color,
                    jumbo: false,
                    ..body::Paint::default()
                };
                let words = if rich {
                    chrome.draw(|| body::preview(s, "", &first.body, paint))
                } else {
                    text(words.clone().unwrap_or_default())
                        .font(font)
                        .color(color)
                };
                let words = words.max_lines(1).grow(1.0).shrink();
                blurred(words, blur).grow(1.0).shrink()
            }
        };
        let spoken = words.unwrap_or_else(|| "Loading".to_owned());
        let spoken = match mentions {
            0 => format!("Unread thread: {spoken}"),
            count => format!(
                "Unread thread: {spoken}, {}",
                ui::count(count as usize, "mention")
            ),
        };
        let (open, menu, mark) = (channel.clone(), channel.clone(), channel.clone());
        let line = shell(s, key.clone(), last, selected)
            .role("link")
            .label(spoken)
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_thread_page(&open, root, tx))
            .on_secondary_press(move |s: &mut State, at: PointerPress, tx: &mut Tx| {
                open_menu(s, &menu, root, [at.x, at.y], tx);
            })
            .child(name);
        if known.is_none() {
            return dress(s, line, spot);
        }
        let read = ui::plain_button(format!("{key}-read"), "Mark as read")
            .size(20.0, 20.0)
            .radius(2.0)
            .center()
            .help("Mark as read")
            .focus_group_item(false)
            .on_press(move |s: &mut State| mark_read(s, &mark, root))
            .child(Icon::MarkRead.el(16.0, color));
        let end = el()
            .ml(6.0)
            .h(20.0)
            .min_w(20.0)
            .center()
            .children((mentions > 0).then(|| ui::badge(s, mentions).group_opacity(1.0, 0.0)))
            .child(
                read.pin(None, Some(0.0), Some(0.0), None)
                    .group_opacity(0.0, 0.8),
            );
        dress(s, line.child(end), spot)
    })
}

fn mark_read(s: &mut State, channel: &Id, root: Ts) {
    let cmd = s.store_mut().mark_unread_thread_read(channel, root);
    s.send(cmd);
    crate::activity::read_thread(s, channel, root);
}

fn open_menu(s: &mut State, channel: &Id, root: Ts, at: [f32; 2], tx: &mut Tx) {
    let first = s.store().message(channel, root).cloned();
    // Slack counts the threads that the user follows.
    let on = first.is_none_or(|first: Arc<_>| first.subscribed);
    let (label, icon) = if on {
        ("Unsubscribe from thread", Icon::BellOff)
    } else {
        ("Follow thread", Icon::Bell)
    };
    let pane = Pane::Thread {
        channel: channel.clone(),
        root,
    };
    let (marked, followed) = (channel.clone(), channel.clone());
    let rows = vec![
        Item::new("Mark as read", Icon::MarkRead, move |s, _| {
            mark_read(s, &marked, root);
        })
        .into(),
        Item::new(label, icon, move |s, _| {
            let cmd = s.store_mut().follow(&followed, root, !on);
            s.send(cmd);
        })
        .into(),
        Row::Line,
        menus::split_row(pane.clone(), false),
        menus::window_row(pane, None),
        Row::Line,
        Item::new("View all threads", Icon::Thread, |s, tx| s.open_threads(tx)).into(),
    ];
    menus::show(s, rows, at, tx);
}

impl State {
    /// Opens a thread in place of the page, as its line in the sidebar does.
    pub fn open_thread_page(&mut self, channel: &Id, root: Ts, tx: &mut Tx) {
        let pane = Pane::Thread {
            channel: channel.clone(),
            root,
        };
        if self.window_by_keys(pane, None, tx) {
            return;
        }
        let cmd = self.store_mut().open_thread(channel, root);
        self.send(cmd);
        let page = Page::Thread {
            channel: channel.clone(),
            root,
        };
        self.go(page, tx);
        composer::thread_opened(self, channel, root, tx);
    }
}

/// Some unread threads, and one of them open.
pub fn scene(s: &mut State, tx: &mut Tx) {
    let Page::Channel(channel) = s.page.clone() else {
        return;
    };
    let roots: Vec<(Ts, Ts)> = {
        let store = s.store();
        let messages = store.timeline(&channel).map(|timeline| &timeline.messages);
        let messages = messages.into_iter().flatten();
        let roots = messages.filter_map(|one| Some((one.ts, one.latest_reply?)));
        roots.take(5).collect()
    };
    for (root, latest) in &roots {
        drop(s.store_mut().mark_thread_unread(&channel, *root, *latest));
    }
    if let Some((root, _)) = roots.last() {
        s.open_thread_page(&channel, *root, tx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_thread_shows_once_with_its_mentions() {
        let place = |channel: &str, root: &str, ts: &str| json!({"channel": channel, "thread_ts": root, "ts": ts});
        let mention =
            |place| json!({"is_unread": true, "item": {"type": "at_user", "message": place}});
        let entry = json!({"channel_id": "C1", "thread_ts": "1.0", "latest_ts": "9.0"});
        let items = [
            json!({"is_unread": true, "item": {"type": "thread_v2", "bundle_info": {"payload": {"thread_entry": entry}}}}),
            mention(place("C1", "1.0", "8.0")),
            mention(place("C2", "1.0", "7.0")),
            mention(place("C1", "1.0", "6.0")),
            // A mention outside of a thread belongs to its conversation.
            mention(json!({"channel": "C1", "ts": "5.0"})),
        ];
        let found = unread(items.iter());
        let found: Vec<_> = found
            .iter()
            .map(|(id, thread)| (&**id, thread.latest.to_string(), thread.mentions))
            .collect();
        assert_eq!(
            found,
            [
                ("C1", "9.000000".to_owned(), 2),
                ("C2", "7.000000".to_owned(), 1)
            ]
        );
    }
}
