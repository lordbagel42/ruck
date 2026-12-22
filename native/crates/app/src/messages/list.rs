//! The scrolling list of a channel or a thread, and what floats over it.

use rune::{Cursor, Cx, El, GrowthSpec, ScrollSpec, Tx, col, el, row, text};
use taut_slack::engine::Cmd;
use taut_slack::model::ChannelKind;
use taut_slack::store::Load;
use taut_slack::{Id, Ts};

use super::row::Spot;
use super::thread::count_line;
use super::{timeline, to_end, when};
use crate::icons::Icon;
use crate::state::State;
use crate::{theme, ui};

/// Loads the next page when this few messages are left above what shows.
const AHEAD: usize = 60;
/// A guess for messages that were not laid out yet.
const ROW_HEIGHT: f32 = 60.0;

pub fn viewport_key(spot: &Spot) -> String {
    match spot.thread {
        Some(root) => format!("thread-{}-{root}", spot.channel),
        None => format!("messages-{}", spot.channel),
    }
}

/// The key of the rows inside the viewport, for reading the place.
pub fn rows_key(spot: &Spot) -> String {
    format!("rows-{}", viewport_key(spot))
}

pub fn view(s: &State, channel: &Id, cx: &mut Cx<State>) -> El {
    s.messages.hours_24.set(cx.uses_24_hour_time());
    let spot = Spot {
        channel: channel.clone(),
        thread: None,
    };
    el().w_full()
        .grow(1.0)
        .min_h(0.0)
        .items_stretch()
        .child(scroller(s, &spot))
        .children(new_banner(s, &spot))
        .children(jump_button(s, &spot))
}

/// The list itself. Row 0 is what stands above the first message.
pub fn scroller(s: &State, spot: &Spot) -> El {
    let store = s.store();
    let Some(timeline) = timeline(&store, spot) else {
        return waiting();
    };
    match (&timeline.load, timeline.messages.is_empty()) {
        (Load::Failed(error), true) => return failed(spot, &error.to_string()),
        (Load::Ready, _) | (_, false) => {}
        _ => return waiting(),
    }
    let (count, version) = (timeline.messages.len() + 1, timeline.version);
    let more = (timeline.has_more, timeline.detached);
    let (keys, rows, seen, end, far) = (
        spot.clone(),
        spot.clone(),
        spot.clone(),
        spot.clone(),
        spot.clone(),
    );
    let list = col()
        .key(rows_key(spot))
        .w_full()
        .pb(if spot.thread.is_some() { 0.0 } else { 16.0 })
        .growth(GrowthSpec::default())
        .virtual_rows_key_with(
            count,
            ROW_HEIGHT,
            move |s: &State, at, out| {
                let Some(at) = at.checked_sub(1) else {
                    return out("lead");
                };
                let store = s.store();
                let message = super::timeline(&store, &keys).and_then(|t| t.messages.get(at));
                out(&message.map_or_else(|| format!("gone-{at}"), |m| keys.key(m.ts)));
            },
            move |s: &State, at| {
                let store = s.store();
                let Some(timeline) = super::timeline(&store, &rows) else {
                    return el();
                };
                match at.checked_sub(1) {
                    None => lead(s, &rows, timeline.has_more).no_scroll_anchor(),
                    Some(at) if at < timeline.messages.len() => {
                        let row = super::row::view(s, &rows, &timeline.messages, at);
                        let replies = timeline.messages.len() as u32 - 1;
                        if at == 0 && rows.thread.is_some() && replies > 0 {
                            return col().w_full().child(row).child(count_line(replies));
                        }
                        row
                    }
                    Some(_) => el(),
                }
            },
        )
        .virtual_rows_version((version, more))
        .on_visible_rows(move |s: &mut State, range| visible(s, &seen, range));
    // A list that does not reach the newest message must not follow what loads at its end.
    let follow = !timeline.detached;
    col()
        .key(viewport_key(spot))
        .role("list")
        .label("Messages")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: follow,
        })
        .selection_group(true)
        .on_at_bottom_if(move |s: &mut State, on| {
            if let Some(reading) = s.messages.reading_mut(&end) {
                reading.at_bottom = on;
            }
            on
        })
        .on_far_from_bottom(120.0, move |s: &mut State, on| {
            if let Some(reading) = s.messages.reading_mut(&far) {
                reading.far = on;
            }
        })
        .child(list)
}

/// Loads pages before the reader gets to them. Returns whether the window changes.
fn visible(s: &mut State, spot: &Spot, range: std::ops::Range<usize>) -> bool {
    if spot.thread.is_none() {
        let older = (range.start < AHEAD)
            .then(|| s.store_mut().load_older(&spot.channel))
            .flatten();
        s.send(older);
        let count = timeline(&s.store(), spot).map_or(0, |timeline| timeline.messages.len());
        if range.end + AHEAD / 2 > count {
            let newer = s.store_mut().load_newer(&spot.channel);
            s.send(newer);
        }
    }
    let Some(line) = s.messages.new_line(spot) else {
        return false;
    };
    let above = {
        let store = s.store();
        timeline(&store, spot).is_some_and(|timeline| {
            let first_new = timeline.messages.partition_point(|m| m.ts <= line) + 1;
            first_new < range.start && first_new <= timeline.messages.len()
        })
    };
    let reading = s.messages.reading_mut(spot);
    reading.is_some_and(|reading| std::mem::replace(&mut reading.new_above, above) != above)
}

/// Grey bars in place of messages that load.
fn waiting() -> El {
    let bar = |width: f32, height: f32| el().w(width).h(height).radius(4.0).fill(theme::surface());
    let mut out = col()
        .key("waiting")
        .label("Loading messages")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(20.0)
        .gap(20.0)
        .justify_end()
        .clip_soft(0.0);
    for (name, first, second) in [
        (120.0, 420.0, 0.0),
        (90.0, 510.0, 280.0),
        (140.0, 300.0, 0.0),
        (110.0, 470.0, 360.0),
        (96.0, 380.0, 0.0),
    ] {
        let mut lines = col()
            .gap(8.0)
            .child(bar(name, 14.0))
            .child(bar(first, 12.0));
        if second > 0.0 {
            lines = lines.child(bar(second, 12.0));
        }
        out = out.child(
            row()
                .gap(8.0)
                .child(bar(36.0, 36.0).radius(8.0))
                .child(lines),
        );
    }
    out
}

fn failed(spot: &Spot, error: &str) -> El {
    let spot = spot.clone();
    col()
        .key("failed")
        .w_full()
        .grow(1.0)
        .center()
        .gap(12.0)
        .child(
            text("These messages did not load.")
                .font(theme::BODY_BOLD)
                .color(theme::text()),
        )
        .child(
            text(error.to_owned())
                .font(theme::LABEL)
                .color(theme::muted()),
        )
        .child(
            ui::button("again", "Try again", ui::Look::Plain).on_press(move |s: &mut State| {
                let cmd = match spot.thread {
                    Some(root) => s.store_mut().open_thread(&spot.channel, root),
                    None => s.store_mut().open(&spot.channel),
                };
                s.send(cmd);
            }),
        )
}

/// The row above the oldest message: older ones load, or this is where it began.
fn lead(s: &State, spot: &Spot, has_more: bool) -> El {
    if spot.thread.is_some() {
        return el().h(4.0);
    }
    if has_more {
        return el().w_full().h(48.0).center().child(
            text("Loading older messages…")
                .font(theme::LABEL)
                .color(theme::faint()),
        );
    }
    intro(s, &spot.channel)
}

/// Where a conversation starts.
fn intro(s: &State, id: &Id) -> El {
    let Some(channel) = s.store().channel(id).cloned() else {
        return el();
    };
    let name = s.channel_name(id);
    let mut out = col().w_full().pt(48.0).px(20.0).pb(16.0).items_start();
    let title = |title: String| {
        text(title)
            .font(theme::INTRO)
            .color(theme::text())
            .w_full()
            .wrap()
            .mb(8.0)
    };
    let words = |words: String| {
        text(words)
            .font(theme::BODY)
            .color(theme::muted())
            .w_full()
            .wrap()
    };
    if channel.is_dm() {
        let people = match &channel.user {
            Some(user) => vec![user.clone()],
            None => channel.people.clone(),
        };
        let me = s.store().me.clone();
        let mut faces = row().flex_wrap().gap(8.0).mb(16.0);
        for id in people.iter().filter(|id| people.len() == 1 || **id != me) {
            let user = s.store().user(id).cloned();
            let target = id.clone();
            faces = faces.child(
                ui::avatar(&s.pictures, user.as_deref(), 72.0)
                    .key(format!("intro-{id}"))
                    .role("button")
                    .label(s.user_name(id).to_string())
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut State, tx: &mut Tx| s.open_profile(&target, tx)),
            );
        }
        out = out.child(faces).child(title(name.to_string()));
        let line = match &channel.user {
            Some(user) if *user == me => {
                "This is your space. Draft messages, list your to-dos, or keep links and files at hand.".to_owned()
            }
            Some(_) => format!("This conversation is just between {name} and you."),
            None => format!("This is the very beginning of your conversation with {name}."),
        };
        return out.child(words(line));
    }
    let private = channel.kind == ChannelKind::Private;
    let mark = if private { "🔒 " } else { "#" };
    out = out.child(title(format!("{mark}{name}")));
    let when = when::divider(channel.created, when::today()).to_lowercase();
    let when = if when.contains(',') {
        format!("on {}", when::divider(channel.created, when::today()))
    } else {
        when
    };
    let line = match channel.creator.clone().filter(|_| channel.created > 0) {
        Some(creator) => format!(
            "{} created this channel {when}. This is the very beginning of the {name} channel.",
            s.user_name(&creator)
        ),
        None => format!("This is the very beginning of the {name} channel."),
    };
    out = out.child(words(line));
    if !channel.purpose.is_empty() {
        out = out.child(words(channel.purpose.clone()).mt(8.0));
    }
    out
}

fn count_new(s: &State, spot: &Spot, line: Ts) -> usize {
    let store = s.store();
    timeline(&store, spot).map_or(0, |timeline| {
        let from = timeline.messages.partition_point(|m| m.ts <= line);
        timeline.messages[from..]
            .iter()
            .filter(|m| m.user.as_ref() != Some(&store.me))
            .count()
    })
}

/// `5 new messages since 9:41 AM`, while the first of them is above what shows.
fn new_banner(s: &State, spot: &Spot) -> Option<El> {
    let reading = s.messages.reading(spot)?;
    let line = reading.new_line.filter(|_| reading.new_above)?;
    let count = count_new(s, spot, line);
    if count == 0 {
        return None;
    }
    let plural = if count == 1 { "" } else { "s" };
    let more = timeline(&s.store(), spot)
        .is_some_and(|t| t.has_more && t.messages.first().is_some_and(|m| m.ts > line));
    let more = if more { "+" } else { "" };
    let since = when::short(line.secs(), s.messages.hours_24.get());
    let since = since.strip_prefix("Today at ").unwrap_or(&since).to_owned();
    let (jump, done) = (spot.clone(), spot.clone());
    let banner = row()
        .key("new-banner")
        .h(28.0)
        .radius(14.0)
        .fill(theme::accent())
        .shadow(4.0, 12.0, theme::shadow())
        .items_center()
        .child(
            text(format!("{count}{more} new message{plural} since {since}"))
                .font(theme::LABEL_BOLD)
                .color(theme::white(1.0))
                .key("jump-new")
                .role("button")
                .cursor(Cursor::Pointer)
                .px(12.0)
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    let store = s.store();
                    let first = timeline(&store, &jump)
                        .and_then(|t| t.messages.get(t.messages.partition_point(|m| m.ts <= line)))
                        .map(|message| message.ts);
                    if let Some(first) = first {
                        tx.scroll_key_to(jump.key(first), super::NEW_FROM_TOP);
                    }
                }),
        )
        .child(
            text("Mark as read (Esc)")
                .font(theme::LABEL_BOLD)
                .color(theme::white(1.0))
                .key("mark-read")
                .role("button")
                .cursor(Cursor::Pointer)
                .px(12.0)
                .on_press(move |s: &mut State| super::mark_read(s, &done)),
        );
    Some(
        row()
            .pin(Some(16.0), Some(14.0), Some(16.0), None)
            .justify_center()
            .child(banner),
    )
}

fn jump_button(s: &State, spot: &Spot) -> Option<El> {
    let reading = s.messages.reading(spot)?;
    let detached = timeline(&s.store(), spot).is_some_and(|timeline| timeline.detached);
    if !reading.far && !detached {
        return None;
    }
    let fresh = reading.new_line.map_or(0, |line| count_new(s, spot, line));
    let label = match fresh {
        0 => "Latest messages".to_owned(),
        1 => "1 new message".to_owned(),
        count => format!("{count} new messages"),
    };
    let target = spot.clone();
    let button = row()
        .key("jump-end")
        .role("button")
        .label(label.clone())
        .cursor(Cursor::Pointer)
        .h(28.0)
        .pl(10.0)
        .pr(14.0)
        .gap(6.0)
        .items_center()
        .radius(14.0)
        .fill(if fresh > 0 {
            theme::accent()
        } else {
            theme::raised()
        })
        .border(1.0, theme::border())
        .shadow(4.0, 12.0, theme::shadow())
        .child(Icon::ArrowDown.el(14.0, theme::text()))
        .child(text(label).font(theme::LABEL_BOLD).color(theme::text()))
        .on_press(move |s: &mut State, tx: &mut Tx| to_end(s, &target, tx));
    Some(
        row()
            .pin(Some(16.0), None, Some(16.0), Some(8.0))
            .justify_center()
            .child(button),
    )
}

/// Loads and shows what was said around a time.
pub fn jump_to_time(s: &mut State, channel: &Id, ts: Ts, tx: &mut Tx) {
    let spot = Spot {
        channel: channel.clone(),
        thread: None,
    };
    let known = {
        let store = s.store();
        timeline(&store, &spot).is_some_and(|timeline| {
            let first = timeline.messages.first();
            first.is_some_and(|first| first.ts <= ts || !timeline.has_more)
        })
    };
    if !known {
        s.send(Cmd::HistoryAround {
            channel: channel.clone(),
            ts,
        });
    }
    let goal = super::Goal::Message { ts, mark: false };
    if known {
        super::seek(s, &spot, goal, tx);
    } else if let Some(reading) = s.messages.reading_mut(&spot) {
        reading.goal = Some(goal);
    }
}
