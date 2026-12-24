//! The scrolling list of a channel or a thread, and what floats over it.

use std::ops::Range;

use rune::{Cursor, Cx, El, GrowthSpec, ScrollSpec, Tx, VisibleRows, col, el, row, text};
use taut_slack::model::ChannelKind;
use taut_slack::store::{Load, Timeline};
use taut_slack::{Cmd, Id, Ts};

use super::row::{Spot, is_empty_tombstone};
use super::thread::count_line;
use super::{Side, timeline, to_end, when};
use crate::icons::Icon;
use crate::state::State;
use crate::{canvas, lists, overlay, theme, ui};

/// The free height over the first message of a thread.
pub const THREAD_TOP: f32 = 12.0;
/// Loads the next page when this few messages are left above what shows.
const AHEAD: usize = 60;
/// A guess for messages that were not laid out yet.
const ROW_HEIGHT: f32 = 60.0;
/// How much of the window's height is laid out above and below what shows. Each row there costs
/// time in every frame.
const OVERSCAN: f32 = 0.3;
/// Pictures of this many messages on each side load before the reader gets to them.
const PICTURES_AHEAD: usize = 20;

pub fn viewport_key(spot: &Spot) -> String {
    let card = if spot.split { "split-" } else { "" };
    match spot.thread {
        Some(root) => format!("{card}thread-{}-{root}", spot.channel),
        None => format!("{card}messages-{}", spot.channel),
    }
}

/// The key of the rows inside the viewport, for reading the place.
pub fn rows_key(spot: &Spot) -> String {
    format!("rows-{}", viewport_key(spot))
}

pub fn view(s: &State, channel: &Id, _: &mut Cx<State>) -> El {
    let spot = Spot::new(s, channel, None);
    el().w_full()
        .grow(1.0)
        .min_h(0.0)
        .items_stretch()
        .child(scroller(s, &spot))
        .children(new_banner(s, &spot).or_else(|| day_pill(s, &spot)))
        .children(jump_button(s, &spot))
}

/// The list itself. Row 0 is what stands above the first message.
pub fn scroller(s: &State, spot: &Spot) -> El {
    let store = s.store();
    let Some(timeline) = timeline(&store, spot) else {
        return waiting();
    };
    match (&timeline.load, timeline.messages.is_empty()) {
        _ if !s.link.offline && super::seeks(s, spot, timeline) => return waiting(),
        (Load::Ready, _) | (_, false) => {}
        _ if s.link.offline => return no_connection(),
        (Load::Failed(error), _) => return failed(spot, &error.to_string()),
        _ => return waiting(),
    }
    let (count, version) = (timeline.messages.len() + 1, timeline.version);
    let more = (timeline.has_more, timeline.detached, s.link.offline);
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
        .pb(if spot.thread.is_some() { 12.0 } else { 16.0 })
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
                        let root = rows.thread.filter(|_| at == 0);
                        let item = root.and_then(|root| {
                            lists::talk_head(s, &rows.channel, root)
                                .or_else(|| canvas::comments::head(s, &rows.channel, root))
                        });
                        let row = item
                            .unwrap_or_else(|| super::row::view(s, &rows, &timeline.messages, at));
                        if let Some(root) = rows.thread.filter(|_| at == 0) {
                            let replies = timeline.reply_total(root) as u32;
                            let gap = timeline.has_more.then(|| gap(s, &rows));
                            let line = (replies > 0).then(|| count_line(replies));
                            return col().w_full().child(row).children(line).children(gap);
                        }
                        row
                    }
                    Some(_) => el(),
                }
            },
        )
        .virtual_rows_version((version, more))
        .virtual_overscan(OVERSCAN, OVERSCAN / 5.0)
        .on_visible_rows_detail(move |s: &mut State, rows| visible(s, &seen, &rows));
    // A list that does not reach the newest message must not follow what loads at its end.
    let follow = !timeline.detached;
    // The message that the arrow keys went to, for a screen reader.
    let stepped = super::stepped(s).filter(|(channel, _)| *channel == spot.channel);
    let stepped = stepped.map_or_else(String::new, |(_, ts)| spot.key(ts));
    let place = col().key(viewport_key(spot));
    let place = if spot.thread.is_some() {
        place.shrink()
    } else {
        place.grow(1.0)
    };
    place
        .role("list")
        .label("Messages")
        .active_descendant(stepped)
        .focusable(true)
        .no_focus_ring()
        .on_key({
            let spot = spot.clone();
            move |s: &mut State, event: &rune::KeyEvent, tx: &mut Tx| {
                super::on_list_key(s, &spot, event, tx)
            }
        })
        .w_full()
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
        .on_far_from_bottom(1500.0, move |s: &mut State, on| {
            if let Some(reading) = s.messages.reading_mut(&far) {
                reading.far = on;
            }
        })
        // A few messages stand above the message box, not at the top.
        .children(spot.thread.is_none().then(|| el().key("room").grow(1.0)))
        .child(list)
}

/// Loads the page that the reader is near, and the rest of a thread. Rows tell where the reader is
/// only when they move, so a page that failed is asked for again from here once the network is back.
pub fn load_more(s: &mut State, spot: &Spot) {
    let Some(reading) = s.messages.reading(spot) else {
        return;
    };
    let [older, newer] = reading.near;
    // What the reader opened the thread for comes first.
    if let Some(root) = spot.thread.filter(|_| reading.goal.is_none()) {
        let pages = s.store_mut().fill_replies(&spot.channel, root);
        for page in pages {
            s.send(page);
        }
    }
    if older {
        let cmd = load_older(s, spot);
        s.send(cmd);
    }
    if newer {
        let cmd = match spot.thread {
            Some(root) => s.store_mut().load_replies(&spot.channel, root, true),
            None => s.store_mut().load_newer(&spot.channel),
        };
        s.send(cmd);
    }
}

fn load_older(s: &State, spot: &Spot) -> Option<Cmd> {
    match spot.thread {
        Some(root) => s.store_mut().load_replies(&spot.channel, root, false),
        None => s.store_mut().load_older(&spot.channel),
    }
}

/// Loads pages before the reader gets to them. Returns whether the window changes.
fn visible(s: &mut State, spot: &Spot, rows: &VisibleRows) -> bool {
    let range = rows.overlapping.clone();
    let count = timeline(&s.store(), spot).map_or(0, |timeline| timeline.messages.len());
    if let Some(reading) = s.messages.reading_mut(spot)
        && (spot.thread.is_none() || reading.goal.is_none())
    {
        reading.near = [range.start < AHEAD, range.end + AHEAD / 2 > count];
    }
    load_more(s, spot);
    load_pictures(s, spot, &range);
    let line = s.messages.new_line(spot);
    let (side, day) = {
        let store = s.store();
        let Some(timeline) = timeline(&store, spot) else {
            return false;
        };
        let messages = &timeline.messages;
        let side = line.and_then(|line| {
            let first_new = messages.partition_point(|m| m.ts <= line) + 1;
            if first_new > messages.len() {
                None
            } else if first_new < range.start {
                Some(Side::Above)
            } else {
                (first_new >= range.end).then_some(Side::Below)
            }
        });
        // The first message says its day itself while all of it shows.
        let top = range.start.saturating_sub(1);
        let whole = rows.fully_visible.start == range.start;
        let day_of = |at: usize| messages.get(at).map(|message| when::day(message.ts.secs()));
        let says_day = range.start < 2 || day_of(top) != day_of(top - 1);
        let day = messages.get(top).map(|message| message.ts);
        (side, day.filter(|_| !(whole && says_day)))
    };
    let Some(reading) = s.messages.reading_mut(spot) else {
        return false;
    };
    // Once the reader has seen the line, nothing has to lead there.
    let side = reading.new_side.and(side);
    let same_day = match (day, reading.day) {
        (Some(a), Some(b)) => when::day(a.secs()) == when::day(b.secs()),
        (a, b) => a.is_none() && b.is_none(),
    };
    let under = range.start > 0;
    let line = spot.thread.is_some() && under != reading.under;
    let changed = side != reading.new_side || !same_day || line;
    reading.under = under;
    reading.new_side = side;
    reading.day = day;
    changed
}

fn load_pictures(s: &State, spot: &Spot, rows: &Range<usize>) {
    let store = s.store();
    let Some(timeline) = timeline(&store, spot).filter(|_| store.prefs.show_files) else {
        return;
    };
    let end = (rows.end + PICTURES_AHEAD).min(timeline.messages.len());
    let near = rows.start.saturating_sub(PICTURES_AHEAD).min(end)..end;
    let files = timeline.messages[near].iter().flat_map(|m| &m.files);
    for file in files.filter(|file| file.is_image()) {
        s.pictures.get(file.picture_url());
    }
}

/// The day of the first message, while the line of that day is above.
fn day_pill(s: &State, spot: &Spot) -> Option<El> {
    let ts = s.messages.reading(spot)?.day?;
    let day = when::divider(ts.secs(), when::today());
    Some(over(
        "over-day",
        super::row::day_button(spot, ts, &day).key("day-top"),
    ))
}

/// Puts something over the top of the list, in the middle.
fn over(key: &'static str, child: El) -> El {
    row()
        .key(key)
        .pin(Some(0.0), Some(6.0), Some(0.0), None)
        .justify_center()
        .child(child)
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

/// In place of messages that nobody can load now.
fn no_connection() -> El {
    let title = row()
        .gap(6.0)
        .center_y()
        .child(Icon::Offline.el(28.0, theme::text()))
        .child(
            text("No connection")
                .font(theme::INTRO)
                .color(theme::text()),
        );
    let caption = text("Go online to get the latest messages.")
        .font(theme::LABEL)
        .color(theme::text());
    col()
        .key("offline-page")
        .w_full()
        .grow(1.0)
        .center()
        .gap(8.0)
        .child(title)
        .child(caption)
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
        return el().h(THREAD_TOP);
    }
    if has_more {
        return gap(s, spot);
    }
    intro(s, &spot.channel)
}

/// In place of messages that are not loaded: older ones load, or why they do not.
fn gap(s: &State, spot: &Spot) -> El {
    if s.link.offline {
        return row()
            .w_full()
            .h(48.0)
            .gap(4.0)
            .center()
            .child(Icon::Offline.el(14.0, theme::text()))
            .child(
                overlay::offline_words("Go online to load more messages.")
                    .font(theme::LABEL)
                    .color(theme::text()),
            );
    }
    let broken = timeline(&s.store(), spot).is_some_and(|timeline| timeline.page_error.is_some());
    if broken {
        let spot = spot.clone();
        let again = ui::link("older-again", "Try again").on_press(move |s: &mut State| {
            s.store_mut().forgive_page(&spot.channel, spot.thread);
            let older = load_older(s, &spot);
            s.send(older);
        });
        return row()
            .w_full()
            .h(48.0)
            .gap(4.0)
            .center()
            .child(
                text("Older messages did not load.")
                    .font(theme::LABEL)
                    .color(theme::text()),
            )
            .child(again);
    }
    el().w_full().h(48.0).center().child(
        text("Loading history…")
            .font(theme::LABEL)
            .color(theme::faint()),
    )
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
            .filter(|m| m.user.as_ref() != Some(&store.me) && !is_empty_tombstone(m))
            .count()
    })
}

/// Leads to the first new message while it does not show.
fn new_banner(s: &State, spot: &Spot) -> Option<El> {
    let reading = s.messages.reading(spot)?;
    let (line, side) = (reading.new_line?, reading.new_side?);
    let count = count_new(s, spot, line);
    if count == 0 {
        return None;
    }
    let what = match (spot.thread.is_some(), count) {
        (true, 1) => "reply",
        (true, _) => "replies",
        (false, 1) => "message",
        (false, _) => "messages",
    };
    let more = timeline(&s.store(), spot)
        .is_some_and(|t| t.detached || !super::covers(t, spot.thread, line));
    let more = if more { "+" } else { "" };
    let (jump, done) = (spot.clone(), spot.clone());
    let arrow = match side {
        Side::Above => Icon::ArrowUp,
        Side::Below => Icon::ArrowDown,
    };
    let white = theme::white(1.0);
    let banner = row()
        .key("new-banner")
        .h(28.0)
        .mt(1.0)
        .radius(14.0)
        .fill(theme::pill())
        .shadow(4.0, 12.0, theme::shadow())
        .items_center()
        .child(
            row()
                .key("jump-new")
                .role("button")
                .cursor(Cursor::Pointer)
                .h_full()
                .pl(12.0)
                .pr(12.0)
                .gap(4.0)
                .items_center()
                .child(arrow.el(13.0, white))
                .child(
                    text(format!("{count}{more} new {what}"))
                        .font(theme::LABEL_BOLD)
                        .color(white),
                )
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    let gone = |t: &Timeline| !super::covers(t, jump.thread, line);
                    if jump.thread.is_some() && timeline(&s.store(), &jump).is_some_and(gone) {
                        let goal = super::Goal::Message {
                            ts: line,
                            mark: false,
                        };
                        return super::seek(s, &jump, goal, tx);
                    }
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
            row()
                .key("mark-read")
                .role("button")
                .label("Mark as read")
                .help("Mark as read")
                .cursor(Cursor::Pointer)
                .h_full()
                .pl(4.0)
                .pr(8.0)
                .items_center()
                .child(Icon::Close.el(13.0, white))
                .on_press(move |s: &mut State| super::mark_read(s, &done)),
        );
    Some(over("over-new", banner))
}

pub fn jump_button(s: &State, spot: &Spot) -> Option<El> {
    let reading = s.messages.reading(spot)?;
    let detached = timeline(&s.store(), spot).is_some_and(|timeline| timeline.detached);
    // In Slack, a thread has no such button. Here it leads to replies that are not loaded.
    let far = reading.far && spot.thread.is_none();
    if !far && !detached {
        return None;
    }
    let label = "Latest messages";
    let target = spot.clone();
    let button = row()
        .key("jump-end")
        .role("button")
        .cursor(Cursor::Pointer)
        .h(28.0)
        .pl(10.0)
        .pr(14.0)
        .gap(6.0)
        .items_center()
        .radius(14.0)
        .fill(theme::raised())
        .border(1.0, theme::border())
        .shadow(4.0, 12.0, theme::shadow())
        .child(Icon::ArrowDown.el(14.0, theme::text()))
        .child(text(label).font(theme::LABEL_BOLD).color(theme::text()))
        .on_press(move |s: &mut State, tx: &mut Tx| to_end(s, &target, tx));
    Some(
        row()
            .key("over-end")
            .pin(Some(16.0), None, Some(16.0), Some(8.0))
            .justify_center()
            .child(button),
    )
}

/// Loads and shows what was said around a time.
pub fn jump_to_time(s: &mut State, channel: &Id, ts: Ts, tx: &mut Tx) {
    let spot = Spot::new(s, channel, None);
    let known = timeline(&s.store(), &spot).is_some_and(|t| super::covers(t, None, ts));
    if !known {
        let cmd = s.store_mut().open_at(channel, ts);
        s.send(cmd);
    }
    super::seek(s, &spot, super::Goal::Message { ts, mark: false }, tx);
}
