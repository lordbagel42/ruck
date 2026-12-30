//! The messages of a conversation, its threads and what they contain.

mod apps;
mod attachments;
pub mod body;
pub mod code;
pub mod dates;
mod email;
pub mod files;
mod film;
mod find;
pub mod glance;
mod links;
pub mod list;
mod look;
pub mod media;
pub mod moderation;
pub mod reactions;
pub mod row;
pub mod scenes;
pub mod source;
#[cfg(test)]
pub(crate) mod speed;
pub mod spoken;
#[cfg(test)]
pub(crate) mod tests;
mod text_menu;
pub mod thread;
pub mod viewer;
pub mod when;
mod work_object;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use ruck_slack::engine::{Event, Todo};
use ruck_slack::model::{Delivery, Message};
use ruck_slack::store::{Load, Timeline};
use ruck_slack::{Id, Part, Store, Ts, otel};
use rune::{Tween, Tx};
use rustc_hash::{FxHashMap, FxHashSet};

pub use apps::contact;
pub use list::view;
pub use reactions::hint;
pub use row::Spot;

use crate::state::{Page, Pane, State, Tab};
use crate::{cards, documents};

/// How long the light on a message that the user jumped to grows and fades, as in Slack.
const GLOW_SECS: [f64; 2] = [0.6, 2.4];
/// How long a message that the user took back glows red before it goes, as in Slack.
const UNSEND_SECS: f64 = 0.5;
/// How far below the top the first new message opens.
const NEW_FROM_TOP: f32 = 80.0;
/// About how many messages fit in a list.
const SHOWN: usize = 8;

/// The key of the message at the top of a list, and where it is. None is the end.
type Place = Option<(String, f32)>;

#[derive(Default)]
pub struct Ui {
    /// What reads words of a message aloud.
    voice: Option<std::process::Child>,
    /// A right-click beside the words of a message on a Mac, where Slack shows the menu of the
    /// message. The menu of words is built with the state as it is, so it can only leave it here
    /// for the next poll.
    beside_words: RefCell<Option<(crate::menus::Target, [f32; 2])>>,
    /// The message at which the channel (`None`) or the thread that opens now begins. Rune scrolls
    /// to an end after all else in a frame, so a list that begins there does not jump any more.
    pub jump: Option<(Option<Ts>, Ts)>,
    /// The lists that are open: of the page, of the side pane and of the split card.
    open: Vec<Reading>,
    /// The reader's place in each conversation and thread they left.
    places: FxHashMap<(Id, Option<Ts>), Place>,
    hovered: Option<(Spot, Ts)>,
    /// When an arrow key last went to a message. Then `hovered` is not where the pointer is.
    stepped: Option<f64>,
    hint: Option<reactions::Hint>,
    glance: Option<glance::Glance>,
    /// The pointer left the message for a menu that it opened.
    hover_held: bool,
    marked: Option<Marked>,
    /// The message that the user just took back, while its red light shows.
    unsent: Option<Unsent>,
    looks: RefCell<look::Cache>,
    lexer: RefCell<rune_highlights::Highlighter>,
    rules: RefCell<Rc<look::Rules>>,
    /// Files that the reader folded away.
    folded: FxHashSet<Id>,
    /// Snippets that show every line.
    unfolded: FxHashSet<Id>,
    emails: email::Ui,
    /// Messages whose link previews the reader asked for.
    released: FxHashSet<(Id, Ts)>,
    /// Shared messages that show all of their text, by the message that holds them.
    opened: FxHashSet<(Id, Ts, u32)>,
    /// Messages of hidden people that the reader looks at anyway.
    unveiled: FxHashSet<(Id, Ts)>,
    pictures_seen: u64,
    minute: Option<i64>,
    pub viewer: viewer::Ui,
    pub media: media::Ui,
    page: thread::Page,
    find: find::Find,
    pub source: source::Ui,
}

/// Where to scroll once the messages are there.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Goal {
    /// The last place, the first new message or the end.
    Open,
    Message {
        ts: Ts,
        mark: bool,
    },
    End,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Side {
    Above,
    Below,
}

/// A message that the user jumped to, under a light.
struct Marked {
    spot: Spot,
    ts: Ts,
    fades: bool,
    /// The end of this part of the light.
    until: f64,
    glow: Tween<f32>,
}

impl Marked {
    fn new(spot: Spot, ts: Ts, fades: bool, now: f64) -> Self {
        let secs = GLOW_SECS[usize::from(fades)];
        let [from, to] = if fades { [1.0, 0.0] } else { [0.0, 1.0] };
        Self {
            spot,
            ts,
            fades,
            until: now + secs,
            glow: Tween::linear(from, to, Duration::from_secs_f64(secs)),
        }
    }
}

/// A message that the user took back with undo. It stays for a moment under a red light, and then
/// the delete that Slack sent takes effect.
struct Unsent {
    channel: Id,
    ts: Ts,
    /// Whether Slack has answered the delete, which waits for the light to go.
    deleted: bool,
    /// The end of the light.
    until: f64,
    wash: Tween<f32>,
}

impl Unsent {
    fn new(channel: Id, ts: Ts, now: f64) -> Self {
        let secs = UNSEND_SECS;
        Self {
            channel,
            ts,
            deleted: false,
            until: now + secs,
            wash: Tween::linear(1.0, 0.0, Duration::from_secs_f64(secs)),
        }
    }
}

/// The reader's place in one open list.
struct Reading {
    spot: Spot,
    goal: Option<Goal>,
    at_bottom: bool,
    /// Something is above the first row that shows.
    under: bool,
    /// More than a screen above the end.
    far: bool,
    /// Near the oldest and the newest message that are loaded.
    near: [bool; 2],
    /// The newest message that was read before these. The "New" line comes after it.
    new_line: Option<Ts>,
    /// Where the "New" line is while the reader has not reached it.
    new_side: Option<Side>,
    /// The day that floats over the list, as its first visible message.
    day: Option<Ts>,
    /// The newest message that this client marked as read.
    read: Ts,
    /// The newest own message, to notice the next one.
    sent: Ts,
}

impl Reading {
    fn new(spot: Spot, goal: Goal) -> Self {
        Self {
            spot,
            goal: Some(goal),
            at_bottom: false,
            under: false,
            far: false,
            near: [false; 2],
            new_line: None,
            new_side: None,
            day: None,
            read: Ts::ZERO,
            sent: Ts::now(),
        }
    }
}

impl Ui {
    /// Whether each list shows its newest message.
    pub fn is_at_end(&self) -> bool {
        self.open.iter().all(|it| it.at_bottom && it.goal.is_none())
    }

    fn reading(&self, spot: &Spot) -> Option<&Reading> {
        self.open.iter().find(|reading| reading.spot == *spot)
    }

    fn reading_mut(&mut self, spot: &Spot) -> Option<&mut Reading> {
        self.open.iter_mut().find(|reading| reading.spot == *spot)
    }

    fn is_hovered(&self, spot: &Spot, ts: Ts) -> bool {
        matches!(&self.hovered, Some((place, at)) if *at == ts && place == spot)
    }

    /// Whether the arrow keys went to this message.
    fn is_stepped(&self, spot: &Spot, ts: Ts) -> bool {
        self.stepped.is_some() && self.is_hovered(spot, ts)
    }

    fn marked(&self, spot: &Spot, ts: Ts) -> Option<&Marked> {
        let marked = self.marked.as_ref();
        marked.filter(|marked| marked.ts == ts && marked.spot == *spot)
    }

    /// The red light on a message that the user just took back.
    pub fn unsent(&self, channel: &Id, ts: Ts) -> Option<&Tween<f32>> {
        let unsent = self.unsent.as_ref()?;
        (unsent.channel == *channel && unsent.ts == ts).then_some(&unsent.wash)
    }

    fn new_line(&self, spot: &Spot) -> Option<Ts> {
        match self.reading(spot) {
            Some(reading) => reading.new_line,
            None => self.page.line(spot),
        }
    }

    /// Changes whenever the reader folds something.
    fn folds(&self) -> [usize; 7] {
        let page = self.page.folds();
        [
            self.folded.len(),
            self.unfolded.len(),
            self.emails.version(),
            self.released.len(),
            self.opened.len(),
            self.unveiled.len(),
            page,
        ]
    }
}

/// The message under the pointer.
pub fn hovered(s: &State) -> Option<(Id, Ts)> {
    let (spot, ts) = s.messages.hovered.as_ref()?;
    Some((spot.channel.clone(), *ts))
}

/// Moves the keyboard to the newest message of a conversation or a thread.
pub fn pick_last(s: &mut State, channel: &Id, thread: Option<Ts>, tx: &mut Tx) -> bool {
    let spot = Spot::new(s, channel, thread);
    s.messages.hovered = None;
    let picked = step(s, &spot, false, tx);
    if picked {
        tx.focus(list::viewport_key(&spot), false);
    }
    picked
}

/// Takes the message before or after the one that the user is at, as if the pointer were there.
fn step(s: &mut State, spot: &Spot, down: bool, tx: &mut Tx) -> bool {
    let next = {
        let store = s.store();
        let Some(timeline) = timeline(&store, spot) else {
            return false;
        };
        let messages = &timeline.messages;
        let at = s.messages.hovered.as_ref().and_then(|(place, ts)| {
            let here = place == spot;
            messages
                .iter()
                .position(|message| here && message.ts == *ts)
        });
        let next = match (at, down) {
            (None, _) => messages.len().checked_sub(1),
            (Some(at), true) => Some(at + 1),
            (Some(at), false) => at.checked_sub(1),
        };
        next.and_then(|at| messages.get(at)).map(|next| next.ts)
    };
    let Some(ts) = next else {
        return false;
    };
    s.messages.hovered = Some((spot.clone(), ts));
    s.messages.stepped = Some(tx.clock());
    s.messages.hover_held = false;
    tx.scroll_into_view_in(list::viewport_key(spot), spot.key(ts));
    true
}

/// The arrows walk through the messages. After the newest one comes the message box. The Tab key
/// goes to the links of the message that the arrows went to, and not through those of all.
fn on_list_key(s: &mut State, spot: &Spot, event: &rune::KeyEvent, tx: &mut Tx) -> bool {
    let mods = &event.mods;
    let list = list::viewport_key(spot);
    let on_list = tx.focused() == Some(&*list);
    if event.key == rune::Key::Tab && !mods.ctrl && !mods.alt && !mods.cmd {
        match (mods.shift, on_list) {
            (true, false) => tx.focus(list, false),
            (false, true) => match stepped(s) {
                Some((_, ts)) => tx.focus_next_in(spot.key(ts), true),
                None => crate::composer::focus_new(s, &spot.channel, spot.thread, tx),
            },
            _ => return false,
        }
        return true;
    }
    if mods.cmd || mods.ctrl || mods.alt || mods.shift {
        return false;
    }
    let down = match event.key {
        rune::Key::Up => false,
        rune::Key::Down => true,
        _ => return false,
    };
    if !on_list {
        // The list has the focus, and names the message for a screen reader.
        tx.focus(list, false);
    }
    if !step(s, spot, down, tx) && down {
        s.messages.hovered = None;
        s.messages.stepped = None;
        crate::composer::focus_new(s, &spot.channel, spot.thread, tx);
    }
    true
}

/// The message that the arrow keys went to.
pub fn stepped(s: &State) -> Option<(Id, Ts)> {
    s.messages.stepped.and_then(|_| hovered(s))
}

/// Does what this key means for the message that the arrow keys went to.
pub fn press_on_stepped(s: &mut State, key: &str, tx: &mut Tx) -> bool {
    let Some((channel, ts)) = stepped(s) else {
        return false;
    };
    let done = crate::menus::message_key(s, &channel, ts, key, tx);
    if done {
        // The rows can move under a pointer that rests.
        s.messages.stepped = s.messages.stepped.map(|_| tx.clock());
    }
    done
}

/// The element of the message under the pointer, to put a menu beside.
pub fn hovered_key(s: &State) -> Option<String> {
    let (spot, ts) = s.messages.hovered.as_ref()?;
    Some(spot.more_key(*ts))
}

fn timeline<'a>(store: &'a Store, spot: &Spot) -> Option<&'a Timeline> {
    match spot.thread {
        Some(root) => store.thread(&spot.channel, root),
        None => store.timeline(&spot.channel),
    }
}

/// Folds or unfolds the files of every message that is loaded there.
pub fn fold_all(s: &mut State, spot: &Spot, folded: bool) {
    let (ids, shows) = {
        let store = s.store();
        let messages = timeline(&store, spot).map(|timeline| &timeline.messages[..]);
        let first = |message: &Arc<Message>| message.files.first().map(|file| file.id.clone());
        let ids = messages.unwrap_or_default().iter().filter_map(first);
        (Vec::from_iter(ids), store.prefs.show_files)
    };
    for id in ids {
        if folded == shows {
            s.messages.folded.insert(id);
        } else {
            s.messages.folded.remove(&id);
        }
    }
}

/// Whether the messages around a time are loaded.
fn covers(timeline: &Timeline, thread: Option<Ts>, ts: Ts) -> bool {
    if let Some(root) = thread {
        return timeline.covers(root, ts);
    }
    let (Some(first), Some(last)) = (timeline.messages.first(), timeline.messages.last()) else {
        return false;
    };
    (first.ts <= ts || !timeline.has_more) && (ts <= last.ts || !timeline.detached)
}

/// Whether a jump waits for the part of a thread that has its goal.
fn seeks(s: &State, spot: &Spot, timeline: &Timeline) -> bool {
    let goal = s.messages.reading(spot).and_then(|reading| reading.goal);
    let Some(Goal::Message { ts, .. }) = goal.filter(|_| spot.thread.is_some()) else {
        return false;
    };
    timeline.load == Load::Loading
        || timeline.load == Load::Ready && !covers(timeline, spot.thread, ts)
}

fn hover(s: &mut State, spot: &Spot, ts: Ts, on: bool, now: f64) {
    let ui = &mut s.messages;
    // The list scrolls under a pointer that rests while the arrows walk through it.
    if ui.stepped.is_some_and(|stepped| now - stepped < 0.4) {
        return;
    }
    ui.stepped = None;
    if on {
        ui.hovered = Some((spot.clone(), ts));
        ui.hover_held = false;
    } else if ui.is_hovered(spot, ts) {
        // A menu hangs on the buttons, so they stay while it is open.
        if crate::overlay::covers_messages(s) {
            s.messages.hover_held = true;
        } else {
            s.messages.hovered = None;
        }
    }
}

// ---- opening and leaving ----

/// The reader goes. Remembers their place in the conversation or the thread.
fn leave(s: &mut State, reading: &Reading, tx: &mut Tx) {
    let place = (reading.spot.channel.clone(), reading.spot.thread);
    if reading.goal.is_some() {
        return;
    }
    if reading.at_bottom {
        s.messages.places.insert(place, None);
        return;
    }
    let (list, prefix) = (list::rows_key(&reading.spot), reading.spot.prefix());
    tx.read_anchor(list, move |s: &mut State, anchor, _| {
        if let Some((key, at)) = anchor {
            let key = key.strip_prefix(prefix).unwrap_or(&key).to_owned();
            s.messages.places.insert(place, Some((key, at)));
        }
    });
}

/// The conversations and threads that a page and its side pane show.
pub fn shown(page: &Page, pane: Option<&Pane>) -> impl Iterator<Item = (Id, Option<Ts>)> + use<> {
    let page = match page {
        Page::Channel(channel) => Some((channel.clone(), None)),
        Page::Thread { channel, root } => Some((channel.clone(), Some(*root))),
        _ => None,
    };
    let pane = match pane {
        Some(Pane::Channel(channel)) => Some((channel.clone(), None)),
        Some(Pane::Thread { channel, root }) => Some((channel.clone(), Some(*root))),
        _ => None,
    };
    [page, pane].into_iter().flatten()
}

/// The window shows another page or pane now.
pub fn opened(s: &mut State, tx: &mut Tx) {
    let main = shown(&s.page, s.pane.as_ref()).map(|place| (place, false));
    let split = shown(&Page::Empty, s.split.last()).map(|place| (place, true));
    let viewed = viewer::thread(s).map(|(channel, root)| ((channel, Some(root)), false));
    let mut shown: Vec<Spot> = main
        .chain(split)
        .map(|((channel, thread), split)| Spot {
            channel,
            thread,
            split,
        })
        .filter(|spot| spot.thread.is_none() || !viewer::takes(s, spot))
        .collect();
    if let Some(((channel, thread), split)) = viewed {
        shown.push(Spot {
            channel,
            thread,
            split,
        });
    }
    // The other windows have `Store::held`.
    if !s.in_window() {
        s.store_mut().shown = shown.iter().map(|spot| spot.channel.clone()).collect();
    }
    if s.page != Page::Threads {
        s.messages.page = thread::Page::default();
    }
    let films = s.messages.viewer.is_shown();
    media::leave(s, |spot| films || shown.contains(spot));
    let open = std::mem::take(&mut s.messages.open);
    for reading in open {
        if shown.contains(&reading.spot) {
            s.messages.open.push(reading);
        } else {
            leave(s, &reading, tx);
        }
    }
    for spot in shown {
        if s.messages.reading(&spot).is_some() {
            continue;
        }
        let goal = match s.messages.jump {
            Some((thread, ts)) if spot.thread == thread => Goal::Message { ts, mark: true },
            _ => Goal::Open,
        };
        let mut reading = Reading::new(spot.clone(), goal);
        reading.new_line = last_read(s, &spot);
        s.messages.open.push(reading);
        aim(s, &spot, tx);
    }
}

/// The newest message that the user has read, where something came after it.
fn last_read(s: &State, spot: &Spot) -> Option<Ts> {
    let store = s.store();
    let read = match spot.thread {
        Some(root) => store.message(&spot.channel, root)?.last_read?,
        None => {
            let channel = store.channel(&spot.channel)?;
            if !channel.has_unreads && channel.mentions == 0 {
                return None;
            }
            channel.last_read
        }
    };
    (!read.is_zero()).then_some(read)
}

/// The part of a thread that its goal needs and that is not loaded.
fn missing(s: &State, spot: &Spot) -> Option<Part> {
    let reading = s.messages.reading(spot)?;
    let (goal, root) = (reading.goal?, spot.thread?);
    let store = s.store();
    let timeline = timeline(&store, spot).filter(|timeline| timeline.load == Load::Ready)?;
    let part = match goal {
        Goal::Message { ts, .. } => Part::Around(ts),
        Goal::End => Part::End,
        Goal::Open => match place_in(s, spot) {
            Some(part) => part,
            None if reading.new_line.is_some() => store.next_part(&spot.channel, root),
            None => Part::Start,
        },
    };
    (!timeline.has_part(root, part)).then_some(part)
}

/// Whether a list shows already, so what it has must stay.
pub fn is_open(s: &State, spot: &Spot) -> bool {
    s.messages.reading(spot).is_some()
}

/// The part of a thread where the reader left it.
pub fn place_in(s: &State, spot: &Spot) -> Option<Part> {
    let place = (spot.channel.clone(), spot.thread);
    Some(match s.messages.places.get(&place)? {
        // Only the first row is no message.
        Some((key, _)) => Ts::parse(key).map_or(Part::Start, Part::Around),
        None => Part::End,
    })
}

/// Scrolls to the goal of a list once its messages are there.
fn aim(s: &mut State, spot: &Spot, tx: &mut Tx) {
    let Some(reading) = s.messages.reading(spot) else {
        return;
    };
    let (Some(goal), line) = (reading.goal, reading.new_line) else {
        return;
    };
    if let Some((root, part)) = spot.thread.zip(missing(s, spot)) {
        let cmd = s.store_mut().open_thread_at(&spot.channel, root, part);
        s.send(cmd);
        return;
    }
    let viewport = list::viewport_key(spot);
    let mut mark = None;
    let day = {
        let store = s.store();
        let Some(timeline) = timeline(&store, spot) else {
            return;
        };
        let messages = &timeline.messages;
        if timeline.load != Load::Ready || messages.is_empty() {
            return;
        }
        if let Goal::Message { ts, .. } = goal
            && !covers(timeline, spot.thread, ts)
        {
            return;
        }
        let last = messages.len() - 1;
        let top = match goal {
            Goal::End => {
                tx.scroll_to_bottom_instant(viewport);
                last.saturating_sub(SHOWN)
            }
            Goal::Message { ts, mark: marks } => {
                let at = timeline
                    .index_of(ts)
                    .unwrap_or_else(|| messages.partition_point(|m| m.ts < ts))
                    .min(last);
                tx.instant();
                tx.scroll_center_in_instant(viewport, spot.key(messages[at].ts));
                mark = marks.then_some(messages[at].ts);
                at.saturating_sub(SHOWN / 2)
            }
            Goal::Open => {
                let place = (spot.channel.clone(), spot.thread);
                let place = s.messages.places.get(&place);
                let first_new = line.and_then(|line| {
                    let me = &store.me;
                    messages
                        .iter()
                        .position(|m| m.ts > line && m.user.as_ref() != Some(me))
                });
                if let Some(Some((key, at))) = place {
                    tx.scroll_key_to(format!("{}{key}", spot.prefix()), *at);
                    let top = Ts::parse(key).and_then(|ts| timeline.index_of(ts));
                    top.unwrap_or_default()
                } else if let Some(first) = first_new
                    && (store.prefs.start_at_oldest || spot.thread.is_some())
                {
                    tx.scroll_key_to(spot.key(messages[first].ts), NEW_FROM_TOP);
                    first.saturating_sub(1)
                } else if line.is_none() && place.is_none() && spot.thread.is_some() {
                    // Nobody knows what the user has read of a thread that they do not follow.
                    tx.scroll_key_to(spot.key(messages[0].ts), list::THREAD_TOP);
                    0
                } else {
                    tx.scroll_to_bottom_instant(viewport);
                    last.saturating_sub(SHOWN)
                }
            }
        };
        messages[top].ts
    };
    otel::event("list goes to", |span| {
        span.set("channel", &spot.channel)
            .debug("thread", &spot.thread)
            .debug("goal", &goal);
    });
    let above = line.map(|_| Side::Above);
    if let Some(ts) = mark {
        let marked = Marked::new(spot.clone(), ts, false, tx.clock());
        tx.wake_at(marked.until);
        s.messages.marked = Some(marked);
    }
    if let Some(reading) = s.messages.reading_mut(spot) {
        reading.goal = None;
        // A guess. The list knows it after the layout, and another day builds the window again.
        reading.day = Some(day);
        // The list says when it shows the line. It starts at the end, so the line is above.
        reading.new_side = above;
    }
}

fn seek(s: &mut State, spot: &Spot, goal: Goal, tx: &mut Tx) {
    if let Some(reading) = s.messages.reading_mut(spot) {
        reading.goal = Some(goal);
        aim(s, spot, tx);
    }
}

/// Scrolls to a message and marks it for a moment. It may still be loading.
pub fn show(s: &mut State, channel: &Id, ts: Ts, tx: &mut Tx) {
    let spot = Spot::new(s, channel, None);
    seek(s, &spot, Goal::Message { ts, mark: true }, tx);
}

/// Scrolls to a reply in the open thread and marks it.
pub fn show_reply(s: &mut State, channel: &Id, root: Ts, ts: Ts, tx: &mut Tx) {
    let spot = Spot::new(s, channel, Some(root));
    seek(s, &spot, Goal::Message { ts, mark: true }, tx);
}

/// Lights a message that the user just took back, as Slack does before it goes.
pub fn unsent(s: &mut State, channel: &Id, ts: Ts, now: f64, tx: &mut Tx) {
    if let Some(before) = s.messages.unsent.take()
        && before.deleted
    {
        let event = Event::Deleted {
            channel: before.channel,
            ts: before.ts,
        };
        s.apply(event, tx);
    }
    s.messages.unsent = Some(Unsent::new(channel.clone(), ts, now));
}

/// Holds the delete of a message that is under the red light, until the light goes.
pub fn holds(s: &mut State, channel: &Id, ts: Ts) -> bool {
    let Some(unsent) = &mut s.messages.unsent else {
        return false;
    };
    if unsent.channel != *channel || unsent.ts != ts {
        return false;
    }
    unsent.deleted = true;
    true
}

/// Scrolls to the newest message, loading it first where the user had jumped back.
fn to_end(s: &mut State, spot: &Spot, tx: &mut Tx) {
    let detached = timeline(&s.store(), spot).is_some_and(|timeline| timeline.detached);
    if !detached {
        tx.scroll_to_bottom(list::viewport_key(spot));
        return;
    }
    if let Some(reading) = s.messages.reading_mut(spot) {
        reading.goal = Some(Goal::End);
    }
    let cmd = match spot.thread {
        Some(root) => s.store_mut().open_thread_at(&spot.channel, root, Part::End),
        None => s.store_mut().open(&spot.channel),
    };
    s.send(cmd);
}

// ---- changes ----

/// The lists that show this conversation or this thread.
fn spots(s: &State, channel: &Id, thread: Option<Ts>) -> Vec<Spot> {
    let open = s.messages.open.iter().map(|reading| &reading.spot);
    open.filter(|spot| spot.channel == *channel && spot.thread == thread)
        .cloned()
        .collect()
}

/// Something arrived and is in the store now.
/// Whether [`landed`] does something with an event.
pub fn follows(event: &Event) -> bool {
    matches!(
        event,
        Event::Threads { .. }
            | Event::History { .. }
            | Event::HistoryFailed { .. }
            | Event::Thread { .. }
            | Event::Message { .. }
    )
}

pub fn landed(s: &mut State, event: &Event, tx: &mut Tx) {
    match event {
        Event::Threads { .. } => thread::landed(s),
        Event::History { channel, .. } => {
            for spot in spots(s, channel, None) {
                // The rows tell again where the reader is in the longer list.
                if let Some(reading) = s.messages.reading_mut(&spot) {
                    reading.near = [false; 2];
                }
                aim(s, &spot, tx);
            }
        }
        Event::HistoryFailed { channel, .. } => {
            for spot in spots(s, channel, None) {
                if let Some(reading) = s.messages.reading_mut(&spot) {
                    reading.goal = None;
                }
            }
        }
        Event::Thread { channel, root, .. } => {
            for spot in spots(s, channel, Some(*root)) {
                // The root says how far the user has read, and it may only be known now.
                let line = last_read(s, &spot);
                if let Some(reading) = s.messages.reading_mut(&spot)
                    && reading.new_line.is_none()
                    && reading.read.is_zero()
                {
                    reading.new_line = line;
                }
                // The rows tell again where the reader is in the longer list.
                if let Some(reading) = s.messages.reading_mut(&spot) {
                    reading.near = [false; 2];
                }
                aim(s, &spot, tx);
            }
        }
        Event::Message { channel, message } => {
            let mut open = s.messages.open.iter();
            if open.all(|reading| reading.spot.channel != *channel || reading.at_bottom) {
                s.store_mut().limit_followed(channel);
            }
            if message.user.as_ref() == Some(&s.store().me) {
                return;
            }
            let focused = s.window_focused;
            let threads = [None, message.thread_ts];
            for spot in threads
                .into_iter()
                .flat_map(|thread| spots(s, channel, thread))
                .collect::<Vec<_>>()
            {
                let read = {
                    let store = s.store();
                    match spot.thread {
                        None => store.channel(channel).map(|channel| channel.last_read),
                        Some(root) => store.message(channel, root).and_then(|root| root.last_read),
                    }
                };
                if let Some(reading) = s.messages.reading_mut(&spot)
                    && !(focused && reading.at_bottom)
                    && let Some(read) = read
                    && reading.new_line.is_none_or(|line| read > line)
                {
                    reading.new_line = Some(read);
                    reading.new_side = Some(Side::Below);
                }
            }
        }
        _ => {}
    }
}

/// Runs before each frame that follows a change. Returns whether something here changed.
/// Loads the messages that links on the screen name.
pub fn load_linked(s: &mut State) {
    let places = s.store_mut().take_wanted_links();
    if places.is_empty() {
        return;
    }
    cards::fetch(s, &places.clone(), move |s, mut found, _| {
        let linked = places.into_iter().map(|place| {
            let message = found.remove(&place);
            (place, message.filter(|message| !message.is_deleted()))
        });
        s.store_mut().keep_linked(linked);
    });
}

pub fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    // Some times say how long ago they were.
    let minute = Ts::now().secs() / 60;
    let mut changed = s.messages.minute.replace(minute) != Some(minute);
    // Each poll must ask for the same moment. Those that differ all wake the app, each minute anew.
    tx.wake_at_unix((minute + 1) * 60_000);
    // Rune gives the nearest word to a press beside the words. Slack shows the menu of the message
    // there, and no word of its own.
    if let Some((target, at)) = s.messages.beside_words.take() {
        tx.clear_text_selection();
        crate::menus::open(s, target, at, tx);
        changed = true;
    }
    if let Some(marked) = s.messages.marked.take_if(|marked| now >= marked.until) {
        changed = true;
        if !marked.fades {
            s.messages.marked = Some(Marked::new(marked.spot, marked.ts, true, now));
        }
    }
    if let Some(marked) = &s.messages.marked {
        tx.wake_at(marked.until);
    }
    if let Some(unsent) = &s.messages.unsent {
        tx.wake_at(unsent.until);
        if now >= unsent.until {
            let unsent = s.messages.unsent.take().expect("just seen");
            changed = true;
            if unsent.deleted {
                let event = Event::Deleted {
                    channel: unsent.channel,
                    ts: unsent.ts,
                };
                s.apply(event, tx);
            }
        }
    }
    if s.messages.hover_held && !crate::overlay::covers_messages(s) {
        s.messages.hover_held = false;
        s.messages.hovered = None;
        changed = true;
    }
    if let Some(hint) = &mut s.messages.hint {
        changed |= hint.tick(now, tx);
    }
    load_linked(s);
    documents::load_titles(s);
    changed |= media::poll(s, tx);
    changed |= thread::read_visible(s);
    changed |= source::poll(s);
    changed |= find::poll(s);
    changed |= email::poll(s);
    let pictures = s.pictures.changes();
    if pictures != s.messages.pictures_seen {
        s.messages.pictures_seen = pictures;
        changed = true;
    }
    let spots: Vec<Spot> = s
        .messages
        .open
        .iter()
        .map(|reading| reading.spot.clone())
        .collect();
    for spot in &spots {
        changed |= follow_own(s, spot, tx);
        changed |= read(s, spot);
        list::load_more(s, spot);
    }
    changed
}

/// Goes to the end when the user sends something.
fn follow_own(s: &mut State, spot: &Spot, tx: &mut Tx) -> bool {
    let newest = {
        let store = s.store();
        timeline(&store, spot).and_then(|timeline| timeline.own)
    };
    let Some(newest) = newest else { return false };
    let Some(reading) = s.messages.reading_mut(spot) else {
        return false;
    };
    if newest <= reading.sent {
        return false;
    }
    reading.sent = newest;
    reading.new_line = None;
    to_end(s, spot, tx);
    true
}

/// Marks what the user sees as read.
fn read(s: &mut State, spot: &Spot) -> bool {
    let Some(reading) = s.messages.reading(spot) else {
        return false;
    };
    let (known, line) = (reading.read, reading.new_line);
    let at_once = spot.thread.is_some() || s.store().prefs.read_at_once;
    let seen = s.window_focused
        && reading.at_bottom
        && reading.goal.is_none()
        && (at_once || reading.new_side.is_none());
    if spot.thread.is_none() && !known.is_zero() {
        let last_read = s
            .store()
            .channel(&spot.channel)
            .map_or(known, |channel| channel.last_read);
        // The user marked it as unread, so it stays that way until something new arrives.
        if last_read < known {
            if line == Some(last_read) {
                return false;
            }
            if let Some(reading) = s.messages.reading_mut(spot) {
                reading.new_line = Some(last_read);
            }
            return true;
        }
    }
    let newest = {
        let store = s.store();
        timeline(&store, spot)
            .filter(|timeline| timeline.load == Load::Ready && !timeline.detached)
            .and_then(|timeline| {
                let sent = |message: &&Arc<Message>| message.delivery == Delivery::Sent;
                timeline.messages.iter().rev().find(sent)
            })
            .map(|message| message.ts)
    };
    let Some(newest) = newest.filter(|newest| seen && *newest > known) else {
        return false;
    };
    let cmd = match spot.thread {
        Some(root) => s.store_mut().mark_thread_read(&spot.channel, root),
        None => s.store_mut().mark_read(&spot.channel),
    };
    if let Some(reading) = s.messages.reading_mut(spot) {
        reading.read = newest;
    }
    let changed = cmd.is_some();
    s.send(cmd);
    changed
}

/// Marks the open channel as read and removes the "New" line.
fn mark_read(s: &mut State, spot: &Spot) {
    let cmd = s.store_mut().mark_read(&spot.channel);
    s.send(cmd);
    if let Some(reading) = s.messages.reading_mut(spot) {
        reading.new_line = None;
        reading.new_side = None;
    }
}

/// Escape marks the open channel as read, as in Slack. Returns whether it did.
pub fn on_escape(s: &mut State) -> bool {
    let split = s.is_split();
    let mut open = s.messages.open.iter();
    let here = open.find(|reading| reading.spot.thread.is_none() && reading.spot.split == split);
    let Some(reading) = here else {
        return false;
    };
    if reading.new_line.is_none() {
        return false;
    }
    let spot = reading.spot.clone();
    mark_read(s, &spot);
    true
}

/// Begins a to-do for a message, or completes the one that it has.
pub fn turn_todo(s: &mut State, channel: &Id, ts: Ts, tx: &mut Tx) {
    let open = {
        let store = s.store();
        let message = store.message(channel, ts);
        message.is_some_and(|message| message.due.is_some())
    };
    let (change, news) = if open {
        (Todo::Complete, "To-do marked complete")
    } else {
        (Todo::Add(Ts::now().secs()), "To-do added")
    };
    let cmd = s.store_mut().set_todo(channel, ts, change);
    s.send(cmd);
    let view: crate::overlay::Run = Rc::new(|s, tx| s.open_tab(Tab::Later, tx));
    crate::overlay::toast_with(s, news.to_owned(), Some(("View to-dos", view)), tx);
}
