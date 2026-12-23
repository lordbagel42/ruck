//! One message with its author, content and marks, and the lines between messages.

use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use rune::{Cursor, El, Link, LinkPaint, Span, Tx, col, el, memo, rich, row, text};
use rustc_hash::FxHasher;
use taut_plugins::{Hook, Place, Tag};
use taut_slack::body::{Block, Inline, MOST_MARKS, is_mark};
use taut_slack::model::{ChannelKind, Delivery, Message};
use taut_slack::{Id, Ts};

use super::body::{self, Paint, Word};
use super::look::{self, Look};
use super::{attachments, files, reactions, when};
use crate::blocks::Host;
use crate::icons::Icon;
use crate::state::{Pane, State};
use crate::{composer, emoji_picker, menus, profile, theme, ui};

/// Messages by one author within this many seconds share their name and picture.
const GROUP: i64 = 5 * 60;
const GUTTER: f32 = 36.0;
/// The room at both sides of a row.
const EDGE: f32 = 16.0;
pub const HIDDEN: &str = "You’re hiding messages from this person.";
const QUICK: [&str; 3] = ["white_check_mark", "eyes", "raised_hands"];

/// Where a message shows. One message can be in the channel, in the thread pane and in the split
/// card at once.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Spot {
    pub channel: Id,
    pub thread: Option<Ts>,
    pub split: bool,
}

impl Spot {
    /// The conversation or the thread in the card that this is about.
    pub fn new(s: &State, channel: &Id, thread: Option<Ts>) -> Self {
        Self {
            channel: channel.clone(),
            thread,
            split: s.is_split(),
        }
    }

    /// Whether the thread of this message is open beside its channel.
    fn shows_thread(&self, s: &State, ts: Ts) -> bool {
        let open = |pane: Option<&Pane>| matches!(pane, Some(Pane::Thread { channel, root }) if *root == ts && *channel == self.channel);
        self.thread.is_none() && !self.split && (open(s.pane.as_ref()) || open(s.split.last()))
    }

    /// How wide the place of this conversation is.
    pub fn width(&self, s: &State) -> f32 {
        if super::viewer::shows(s, self) {
            return super::viewer::side_width(s);
        }
        let side = !self.split
            && self.thread.is_some_and(
                |open| matches!(&s.pane, Some(Pane::Thread { root, .. }) if *root == open),
            );
        let place = if self.split {
            1
        } else if side {
            2
        } else {
            0
        };
        s.card_width[place].get()
    }

    /// Whether the cards of links have no room for their words. The limit is Slack's.
    pub fn is_narrow(&self, s: &State) -> bool {
        self.width(s) - 2.0 * EDGE - GUTTER - 8.0 <= 475.0
    }

    /// Starts every key, because keys are unique in the window.
    pub fn prefix(&self) -> &'static str {
        match (self.thread.is_some(), self.split) {
            (false, false) => "",
            (true, false) => "t",
            (false, true) => "s",
            (true, true) => "st",
        }
    }

    /// The button that opens the menu of a message.
    pub fn more_key(&self, ts: Ts) -> String {
        format!("{}more-{ts}", self.prefix())
    }

    pub fn key(&self, ts: Ts) -> String {
        format!("{}{ts}", self.prefix())
    }
}

/// What the row before a message decides about it.
struct Above {
    /// Repeats no name and picture.
    joined: bool,
    day: Option<String>,
    /// The same day floats over the list, in the place of the one here.
    floats: bool,
    new: bool,
    /// Who came and went here, where this message says so. The messages after it that say the
    /// same share its row.
    moves: Vec<Move>,
}

/// Draws the message at `at`, or takes the drawing of the last time.
pub fn view(s: &State, spot: &Spot, messages: &[Arc<Message>], at: usize) -> El {
    let message = &messages[at];
    let look = look::get(s, &spot.channel, message);
    if look.decoration.hidden || is_empty_tombstone(message) {
        return el().h(0.0);
    }
    let mut above = above(s, spot, messages, at, &look);
    if traffic(message).is_some() {
        let quiet = above.day.is_none() && !above.new;
        if quiet && at > 0 && traffic(&messages[at - 1]).is_some() {
            return el().h(0.0);
        }
        above.moves = moves(s, spot, messages, at);
    }
    let ui = &s.messages;
    let mut hash = FxHasher::default();
    message.revision.hash(&mut hash);
    s.look().hash(&mut hash);
    (above.joined, &above.day, above.floats).hash(&mut hash);
    (above.new, &above.moves).hash(&mut hash);
    let hovered = ui.is_hovered(spot, message.ts);
    (hovered, hovered && crate::overlay::covers_messages(s)).hash(&mut hash);
    ui.is_stepped(spot, message.ts).hash(&mut hash);
    ui.is_marked(spot, message.ts).hash(&mut hash);
    spot.shows_thread(s, message.ts).hash(&mut hash);
    ui.folds().hash(&mut hash);
    ui.media.version(spot, message.ts).hash(&mut hash);
    s.pictures.changes().hash(&mut hash);
    let huddle = message.huddle.as_ref();
    huddle
        .map(|_| crate::huddle::is_in(s, &spot.channel))
        .hash(&mut hash);
    s.blocks.version.hash(&mut hash);
    let marks = ui.find.marks(spot, message.ts);
    marks
        .map(|(words, color)| (words, color.a.to_bits()))
        .hash(&mut hash);
    let cards = !message.attachments.is_empty();
    (cards && spot.is_narrow(s)).hash(&mut hash);
    if let Some(latest) = message.latest_reply {
        when::ago(latest.secs()).hash(&mut hash);
    }
    if spot.thread.is_some() {
        when::age(message.ts.secs()).hash(&mut hash);
    }
    if message.due.is_some() {
        due(message).hash(&mut hash);
    }
    if composer::is_editing(s, spot, message.ts) {
        return build(s, spot, message, &look, &above);
    }
    memo(spot.key(message.ts), hash.finish(), || {
        build(s, spot, message, &look, &above)
    })
}

/// A deleted message only shows where it holds a thread.
pub fn is_empty_tombstone(message: &Message) -> bool {
    message.is_deleted() && message.reply_count == 0
}

fn above(s: &State, spot: &Spot, messages: &[Arc<Message>], at: usize, look: &Look) -> Above {
    let message = &messages[at];
    let secs = message.ts.secs();
    let mut before = messages[..at]
        .iter()
        .rev()
        .map(|message| (message, look::get(s, &spot.channel, message)))
        .filter(|(_, look)| !look.decoration.hidden);
    let before = before.next();
    let new = s.messages.new_line(spot).is_some_and(|read| {
        message.ts > read && before.as_ref().is_none_or(|(before, _)| before.ts <= read)
    });
    let day = match &before {
        _ if spot.thread.is_some() => None,
        Some((before, _)) if when::day(before.ts.secs()) == when::day(secs) => None,
        _ => Some(when::divider(secs, when::today())),
    };
    let in_channel = spot.thread.is_none();
    let plain = |message: &Message| {
        let own = message.is_system() || message.huddle.is_some();
        !own && !message.is_deleted()
            && !message.is_broadcast()
            && !(in_channel && message.reply_count > 0)
    };
    let joined = !new
        && day.is_none()
        && before.is_some_and(|(before, other)| {
            other.same_author(look)
                && secs - before.ts.secs() < GROUP
                && plain(before)
                && plain(message)
                && !message.ephemeral
                && Some(before.ts) != spot.thread
        });
    let floating = s.messages.reading(spot).filter(|r| r.new_side.is_none());
    let floats = day.is_some()
        && floating
            .and_then(|reading| reading.day)
            .is_some_and(|ts| when::day(ts.secs()) == when::day(secs));
    Above {
        joined,
        day,
        floats,
        new,
        moves: Vec::new(),
    }
}

/// `Some(true)` for somebody who joined the conversation, and `Some(false)` for somebody who left.
fn traffic(message: &Message) -> Option<bool> {
    match message.subtype.as_deref()? {
        "channel_join" | "group_join" => Some(true),
        "channel_leave" | "group_leave" => Some(false),
        _ => None,
    }
}

/// What a person did in a conversation, over a row of messages about it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Did {
    Join,
    Leave,
    JoinAndLeave,
    Rejoin,
}

#[derive(PartialEq, Eq, Hash)]
struct Move {
    did: Did,
    /// Who brought them.
    by: Option<Id>,
    who: Vec<Id>,
}

/// Who came and went in the messages from `at` on, until another message, day or "New" line.
fn moves(s: &State, spot: &Spot, messages: &[Arc<Message>], at: usize) -> Vec<Move> {
    let day = when::day(messages[at].ts.secs());
    let line = s.messages.new_line(spot);
    let together = messages[at..].iter().take_while(|message| {
        traffic(message).is_some()
            && when::day(message.ts.secs()) == day
            && line.is_none_or(|line| messages[at].ts > line || message.ts <= line)
    });
    // Each person's first and last step.
    let mut people: Vec<(&Id, bool, bool, Option<&Id>)> = Vec::new();
    for message in together {
        let (Some(user), Some(joined)) = (&message.user, traffic(message)) else {
            continue;
        };
        let by = message.inviter.as_ref();
        match people.iter_mut().find(|person| person.0 == user) {
            Some(person) => (person.2, person.3) = (joined, by),
            None => people.push((user, joined, joined, by)),
        }
    }
    let mut out: Vec<Move> = Vec::new();
    for (user, first, last, by) in people {
        let did = match (first, last) {
            (true, true) => Did::Join,
            (false, false) => Did::Leave,
            (true, false) => Did::JoinAndLeave,
            (false, true) => Did::Rejoin,
        };
        let by = by.filter(|by| last && *by != user);
        match out
            .iter_mut()
            .find(|one| one.did == did && one.by.as_ref() == by)
        {
            Some(one) => one.who.push(user.clone()),
            None => out.push(Move {
                did,
                by: by.cloned(),
                who: vec![user.clone()],
            }),
        }
    }
    out
}

/// `Ada and Leo were added to #general by Kai. Also, Mina left.`
fn moves_words<'a>(s: &State, spot: &Spot, moves: &'a [Move]) -> Vec<Word<'a>> {
    let store = s.store();
    let dm = store
        .channel(&spot.channel)
        .is_some_and(|channel| channel.is_dm());
    let place = if dm {
        "the conversation".to_owned()
    } else {
        format!("#{}", s.channel_name(&spot.channel))
    };
    let person = |user: &'a Id| Word::Person(user, s.user_name(user).to_string());
    let text = |words: &str| Word::Text(words.to_owned());
    let mut out = Vec::new();
    for (at, Move { did, by, who }) in moves.iter().enumerate() {
        match at {
            0 => {}
            1 => out.push(text(" Also, ")),
            _ => out.push(text(" ")),
        }
        out.push(person(&who[0]));
        match &who[1..] {
            [] => {}
            [second] => out.extend([text(" and "), person(second)]),
            [second, third] => {
                out.extend([text(", "), person(second), text(", and "), person(third)]);
            }
            others => {
                let names: Vec<_> = others.iter().map(|user| s.user_name(user)).collect();
                let count = format!("{} others", others.len());
                out.extend([text(" and "), Word::Others(count, names.join(", "))]);
            }
        }
        // Only the first sentence tells the place, and who brought them.
        let by = by.as_ref().filter(|_| at == 0);
        let verb = match (did, by) {
            (Did::Join, Some(_)) if who.len() == 1 => " was added to",
            (Did::Join, Some(_)) => " were added to",
            (Did::Join, None) => " joined",
            (Did::Leave, _) => " left",
            (Did::JoinAndLeave, _) => " joined and left",
            (Did::Rejoin, _) => " rejoined",
        };
        out.push(text(verb));
        if at == 0 {
            out.push(Word::Text(format!(" {place}")));
        }
        if let Some(by) = by {
            out.push(text(if *did == Did::Rejoin {
                " by invitation from "
            } else {
                " by "
            }));
            out.push(person(by));
        }
        out.push(text("."));
    }
    out
}

/// The mark of a small grey line that tells what happened to the conversation. Other lines of
/// Slack itself look like messages of the person who caused them.
fn notice(message: &Message) -> Option<Icon> {
    let subtype = message.subtype.as_deref()?;
    let of_channel = subtype
        .strip_prefix("channel_")
        .or(subtype.strip_prefix("group_"));
    match of_channel.unwrap_or(subtype) {
        "archive" | "unarchive" => Some(Icon::Archive),
        "join"
        | "leave"
        | "topic"
        | "purpose"
        | "name"
        | "convert_to_private"
        | "convert_to_public"
        | "posting_permissions"
        | "folder_item_added"
        | "folders_organized"
        | "retention_threshold" => Some(Icon::Hash),
        _ => None,
    }
}

/// What such a line says, after the name of the person.
fn notice_view(s: &State, spot: &Spot, message: &Message, look: &Look, moves: &[Move]) -> El {
    let time = (!s.store().prefs.compact).then(|| message.ts.secs());
    if !moves.is_empty() {
        return body::notice(s, &moves_words(s, spot, moves), time);
    }
    let mut words = Vec::new();
    if let Some(user) = &look.user {
        words.push(Word::Person(user, look.name.to_string()));
        words.push(Word::Text(" ".to_owned()));
    }
    let content = look.body.as_ref().unwrap_or(&message.body);
    for block in content {
        let Block::Text(items) = block else { continue };
        // The archive lines tell the name of the channel.
        if let [Inline::Text(text, _)] = &items[..]
            && let Some((before, after)) = text.split_once("this channel")
            && notice(message) == Some(Icon::Archive)
        {
            let name = s.channel_name(&spot.channel);
            words.push(Word::Text(format!("{before}#{name}{after}")));
        } else {
            words.push(Word::Items(items));
        }
    }
    body::notice(s, &words, time)
}

fn build(s: &State, spot: &Spot, message: &Arc<Message>, look: &Rc<Look>, above: &Above) -> El {
    let row = bubble(s, spot, message, look, above);
    if above.day.is_none() && !above.new {
        return row;
    }
    let mut out = col().w_full();
    match &above.day {
        Some(day) => out = out.child(day_divider(spot, message.ts, day, above)),
        None => out = out.child(new_line()),
    }
    out.child(row)
}

/// The line between two days. It takes the colour of the "New" line where both fall together.
fn day_divider(spot: &Spot, ts: Ts, day: &str, above: &Above) -> El {
    let color = if above.new {
        theme::new_line()
    } else {
        theme::border()
    };
    let pill = day_button(spot, ts, day).opacity(if above.floats { 0.0 } else { 1.0 });
    let mut out = col()
        .w_full()
        .h(49.0)
        .pt(13.0)
        .items_center()
        .child(
            el().pin(Some(0.0), Some(28.0), Some(0.0), None)
                .h(1.0)
                .fill(color),
        )
        .child(pill);
    if above.new {
        out = out.child(
            el().pin(None, Some(19.0), Some(15.0), None)
                .px(4.0)
                .fill(theme::bg())
                .child(new_label()),
        );
    }
    out
}

/// The name of a day. It opens a menu that jumps to another one.
pub fn day_button(spot: &Spot, ts: Ts, day: &str) -> El {
    row()
        .key(super::dates::day_key(spot.split, ts))
        .role("button")
        .label(format!("{day}. Jump to a date"))
        .cursor(Cursor::Pointer)
        .h(30.0)
        .pl(17.0)
        .pr(9.0)
        .gap(4.0)
        .items_center()
        .radius(15.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .shadow(1.0, 2.0, theme::shadow())
        .hover_fill(theme::raised())
        .child(
            text(day.to_owned())
                .font(theme::LABEL_BOLD)
                .color(theme::text()),
        )
        .child(Icon::Down.el(12.0, theme::text()))
        .on_press(move |s: &mut State, tx: &mut Tx| super::dates::open(s, ts, tx))
}

fn new_label() -> El {
    text("New").font(theme::LABEL_BOLD).color(theme::new_line())
}

fn new_line() -> El {
    el().w_full()
        .h(0.0)
        .role("separator")
        .label("New messages")
        .child(
            row()
                .pin(Some(0.0), Some(-9.0), Some(15.0), None)
                .h(18.0)
                .items_center()
                .child(el().grow(1.0).h(1.0).fill(theme::new_line()))
                .child(el().px(4.0).child(new_label())),
        )
}

fn bubble(s: &State, spot: &Spot, message: &Arc<Message>, look: &Rc<Look>, above: &Above) -> El {
    // Slack's compact messages begin with the time and have no photo.
    let compact = s.store().prefs.compact;
    let joined = above.joined && !compact;
    let hovered = s.messages.is_hovered(spot, message.ts);
    let stepped = s.messages.is_stepped(spot, message.ts);
    let veiled = is_veiled(s, spot, message, look);
    let mut card = crate::huddle::card(s, &spot.channel, message, GUTTER);
    if veiled {
        card = None;
    }
    let gutter = el().w(if compact { 58.0 } else { GUTTER }).mr(8.0);
    let small = notice(message).filter(|_| !compact);
    let gutter = if joined || compact || small.is_some() {
        gutter
    } else {
        gutter.py(8.0)
    };
    let gutter = if message.is_deleted() {
        gutter.child(
            el().size(GUTTER, GUTTER)
                .center()
                .radius(8.0)
                .fill(theme::white(0.13))
                .child(Icon::Trash.el(18.0, theme::time())),
        )
    } else if let Some(icon) = small {
        gutter
            .pt(10.0)
            .pl(10.0)
            .child(icon.el(16.0, theme::muted()))
    } else if let Some(card) = card.as_mut().filter(|_| !compact) {
        gutter.child(std::mem::replace(&mut card.mark, el()))
    } else if !joined && !compact {
        let avatar = look.avatar(s, GUTTER);
        gutter.child(match look.user.clone() {
            Some(user) => {
                let key = format!("photo-{}", spot.key(message.ts));
                let (person, photo) = (user.clone(), key.clone());
                avatar
                    .key(key)
                    .role("button")
                    .label(look.name.to_string())
                    .cursor(Cursor::Pointer)
                    .on_hover_change(move |s: &mut State, on, tx| {
                        profile::hover_avatar(s, &person, &photo, on, tx);
                    })
                    .on_press(move |s: &mut State, tx: &mut Tx| s.open_profile(&user, tx))
            }
            None => avatar,
        })
    } else if hovered || compact {
        let time = when::clock(message.ts.secs(), s.store().prefs.hours_24);
        let time = if compact {
            time
        } else {
            time.split(' ').next().unwrap_or("").to_owned()
        };
        gutter.child(
            text(time)
                .font(theme::SMALL)
                .color(theme::time())
                .w_full()
                .pt(if compact { 5.0 } else { 7.5 })
                .align(rune::Align::End)
                .help(when::full(message.ts.secs(), s.store().prefs.hours_24)),
        )
    } else {
        gutter
    };

    let edits = composer::is_editing(s, spot, message.ts);
    let space = if compact { 1.5 } else { 4.0 };
    let mut content = col().grow(1.0).shrink().min_w(0.0).py(space);
    if edits {
        content = content.pt(8.0);
    }
    if small.is_some() {
        content = content.py(8.0);
    }
    let named =
        !joined && !message.is_deleted() && !edits && small.is_none() && above.moves.is_empty();
    if let Some(card) = &mut card {
        let title = std::mem::replace(&mut card.title, el());
        let away = message.is_broadcast() && spot.thread.is_none();
        let words = if away {
            Some(preamble(s, spot, message, "started in a thread:"))
        } else {
            card.words.take()
        };
        content = content
            .child(title.child(time(s, message, spot.thread.is_some())))
            .children(words)
            .children(extras(s, spot, message));
    } else if veiled {
        content = content.children(veil(s, spot, message));
    } else if compact {
        content = content.child(
            row()
                .key("compact")
                .w_full()
                .gap(8.0)
                .items_start()
                .children(named.then(|| head(s, spot, look, |_| true)))
                .child(col().grow(1.0).shrink().min_w(0.0).children(contents(
                    s,
                    spot,
                    message,
                    look,
                    &above.moves,
                ))),
        );
    } else {
        content = content
            .children(named.then(|| timed_head(s, spot, message, look)))
            .children(contents(s, spot, message, look, &above.moves));
    }
    if look.veiled {
        content = content.child(veil_link(spot, message.ts, veiled));
    }

    let mut line = row()
        .w_full()
        .items_start()
        .child(gutter)
        .child(super::text_menu::on(content));
    if look.decoration.dim {
        line = line.opacity(0.4);
    }
    let (labels, tint) = labels(s, spot, message, look.decoration.note.as_deref());
    let tint = card.and_then(|card| card.tint).or(tint);
    let target = menus::Target::Message {
        channel: spot.channel.clone(),
        ts: message.ts,
    };
    let (place, ts) = (spot.clone(), message.ts);
    let channel = spot.channel.clone();
    let mut out = col()
        .w_full()
        .role("listitem")
        .label(super::spoken::say(s, &spot.channel, message))
        .px(EDGE)
        .hover_fill(theme::surface())
        .children(labels)
        .child(line)
        .on_hover_change(move |s: &mut State, on, tx: &mut Tx| {
            super::hover(s, &place, ts, on, tx.clock());
        })
        .on_secondary_press(move |s: &mut State, at, tx| {
            menus::open(s, target.clone(), [at.x, at.y], tx);
        })
        .on_press_with(rune::Mods::ALT, move |s: &mut State, tx: &mut Tx| {
            menus::message_key(s, &channel, ts, "U", tx);
        });
    if edits {
        out = out.fill(theme::edit_wash());
    } else if s.messages.is_marked(spot, message.ts) {
        out = out.fill(theme::mention_wash());
    } else if spot.shows_thread(s, message.ts) {
        out = out
            .fill(theme::yellow_wash())
            .hover_fill(theme::yellow_wash());
    } else if let Some(tint) = tint {
        out = out.fill(tint);
    } else if stepped || hovered && crate::overlay::covers_messages(s) {
        // The pointer is elsewhere, or the menu on the buttons covers the page.
        out = out.fill(theme::surface());
    }
    if stepped {
        out = out.child(focus_frame(spot));
    }
    let menu_only = s.prefs.simple && !s.prefs.simple_hover;
    if menu_only && !message.is_deleted() && message.delivery == Delivery::Sent {
        out = out.child(actions_button(spot, message.ts));
    } else if hovered
        && !veiled
        && !edits
        && message.delivery == Delivery::Sent
        && !message.is_deleted()
    {
        out = out.child(toolbar(s, spot, message));
    }
    out
}

/// The line and the soft light around the message that the arrow keys went to, while the list has
/// the keyboard.
fn focus_frame(spot: &Spot) -> El {
    let ring = |inset: f32, width, offset, color| {
        el().pin(Some(inset), Some(inset), Some(inset), Some(inset))
            .radius(8.0)
            .focus_ring_for(super::list::viewport_key(spot), width, offset, color)
            .focus_ring_always()
    };
    ring(4.0, 4.0, 1.0, theme::alpha(theme::link(), 0.3)).child(ring(0.0, 1.0, 0.0, theme::link()))
}

/// Whether the row only says that the reader hides the author.
fn is_veiled(s: &State, spot: &Spot, message: &Message, look: &Look) -> bool {
    let key = (spot.channel.clone(), message.ts);
    look.veiled && !message.is_deleted() && !s.messages.unveiled.contains(&key)
}

/// What stands for a message of somebody that the reader hides.
fn veil(s: &State, spot: &Spot, message: &Message) -> [El; 2] {
    let title = text("This message is hidden")
        .font(theme::NAME)
        .color(theme::text());
    let me = &s.store().me;
    let named = message.has(|part| matches!(part, Inline::User(user, _) if user == me));
    let (words, bold) = if named {
        let words = "Someone you hid mentioned you in this message.";
        (words, "Someone you hid ".len()..)
    } else {
        (HIDDEN, HIDDEN.len()..)
    };
    let end = if named {
        bold.start + "mentioned you".len()
    } else {
        bold.start
    };
    let words = rich(words, vec![Span::new(bold.start, end).weight(700.0)])
        .font(theme::BODY)
        .color(theme::muted())
        .w_full()
        .wrap();
    let title = row().h(22.5).gap(4.0).items_center().child(title);
    [title.child(time(s, message, spot.thread.is_some())), words]
}

/// Shows a message of a hidden person, or hides it again.
fn veil_link(spot: &Spot, ts: Ts, veiled: bool) -> El {
    let (label, icon) = if veiled {
        ("Show anyway", Icon::Right)
    } else {
        ("Hide message", Icon::Down)
    };
    let key = (spot.channel.clone(), ts);
    row()
        .key(format!("veil-{}", spot.key(ts)))
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .self_start()
        .mb(4.0)
        .gap(2.0)
        .items_center()
        .child(text(label).font(theme::BODY).color(theme::link()))
        .child(icon.el(20.0, theme::link()))
        .on_press(move |s: &mut State| {
            let shown = &mut s.messages.unveiled;
            if !shown.remove(&key) {
                shown.insert(key.clone());
            }
        })
}

/// Lines above the name, such as who pinned the message, and the colour they give the row.
fn labels(
    s: &State,
    spot: &Spot,
    message: &Message,
    note: Option<&str>,
) -> (Vec<El>, Option<rune::Color>) {
    const TODOS: &str = "View to-dos";
    let mut out = Vec::new();
    let mut tint = None;
    let line = |icon: Icon, color, words: El| {
        row()
            .w_full()
            .h(19.5)
            .pl(4.0)
            .pt(4.0)
            .items_center()
            .child(
                row()
                    .w(GUTTER)
                    .mr(8.0)
                    .justify_end()
                    .child(icon.el(13.0, color)),
            )
            .child(words)
    };
    if message.due.is_some() || message.saved {
        tint = Some(theme::link_wash());
        let color = theme::highlight();
        let (icon, label) = if message.due.is_some() {
            (
                Icon::CheckCircleFilled,
                format!("{} · {TODOS}", due(message)),
            )
        } else {
            (Icon::LaterFilled, "Saved for later".to_owned())
        };
        let end = label.len();
        let mut words = rich(label, Vec::new())
            .font(theme::LABEL_BOLD)
            .color(color)
            .shrink()
            .truncate();
        if message.due.is_some() {
            let link = Link::new(end - TODOS.len()..end, "todos");
            words = words
                .link(link.hover(LinkPaint::new().underline(color)))
                .on_link(|s: &mut State, _, tx| s.open_tab(crate::state::Tab::Later, tx));
        }
        out.push(line(icon, color, words));
    }
    // The end of a label can be bold.
    let mut add = |icon: Icon, color, label: String, bold: usize| {
        let spans = vec![Span::new(label.len() - bold, label.len()).weight(700.0)];
        let words = rich(label, spans)
            .font(theme::LABEL)
            .color(theme::time())
            .shrink()
            .truncate();
        out.push(line(icon, color, words));
    };
    if let Some(user) = &message.pinned_by {
        tint = Some(theme::pinned());
        let name = if *user == s.store().me {
            "you".into()
        } else {
            s.user_name(user)
        };
        let (label, bold) = if user.is_empty() {
            ("Pinned".to_owned(), 0)
        } else {
            (format!("Pinned by {name}"), name.len())
        };
        add(Icon::Pin, theme::code(), label, bold);
    }
    if message.ephemeral {
        tint = Some(theme::surface());
        add(
            Icon::Eye,
            theme::time(),
            "Only visible to you".to_owned(),
            0,
        );
    }
    if spot.thread.is_some() && message.is_broadcast() {
        let store = s.store();
        let kind = store.channel(&spot.channel).map(|channel| channel.kind);
        let label = match kind {
            Some(ChannelKind::Im) => "Also sent as direct message",
            Some(ChannelKind::Mpim) => "Also sent to the group",
            _ => "Also sent to the channel",
        };
        tint = Some(theme::pinned());
        add(Icon::Thread, theme::link(), label.to_owned(), 0);
    }
    // What a plugin says about the message, in the look of Slack's label for custom responses.
    if let Some(note) = note {
        tint = Some(theme::custom_wash());
        add(Icon::Edit, theme::highlight(), note.to_owned(), 0);
    }
    (out, tint)
}

/// When a to-do is due, as the line over its message tells it.
fn due(message: &Message) -> String {
    let now = Ts::now().secs();
    match message.due {
        // A new to-do is due at the moment when the user adds it, which tells nothing.
        Some(due) if message.kept_at.map_or(due <= now, |kept| kept == due) => {
            "To-do added".to_owned()
        }
        Some(due) if due > now => format!("To-do due in {}", when::span(due - now)),
        Some(due) => format!("To-do overdue by {}", when::span(now - due)),
        None => String::new(),
    }
}

/// The author's name and marks.
fn head(s: &State, spot: &Spot, look: &Look, shows: fn(&Tag) -> bool) -> El {
    let name = look.name.to_string();
    let end = name.len();
    let mut span = Span::new(0, end);
    if let Some(color) = &look.decoration.underline {
        span = span.underline(theme::color(color).unwrap_or(theme::muted()));
    }
    let mut label = rich(name, vec![span])
        .font(theme::NAME)
        .color(theme::text())
        .shrink()
        .truncate()
        .selectable(true)
        .copy_breaks(2, 0)
        .key("name");
    if let Some(user) = &look.user {
        let hover = LinkPaint::new().underline(theme::text());
        label = label
            .link(Link::new(0..end, format!("u:{user}")).hover(hover))
            .on_link(|s: &mut State, id, tx| body::follow(s, id, tx))
            .on_link_hover(profile::hover_link)
            .on_link_secondary(|s: &mut State, id, at, tx| body::link_menu(s, id, None, at, tx));
    }
    let mut line = row().h(22.5).gap(4.0).items_center().child(label);
    // In a direct message, everybody knows who writes.
    if let Some(user) = look
        .user
        .as_ref()
        .filter(|_| !spot.channel.starts_with('D'))
    {
        line = line.children(profile::vip_mark(s, user, theme::text(), theme::bg()));
    }
    if look.is_app {
        line = line.child(ui::app_mark(look.is_workflow));
    }
    if let Some((emoji, words)) = &look.status {
        let help = if words.is_empty() {
            format!(":{emoji}:")
        } else {
            words.clone()
        };
        line = line.child(body::emoji(s, emoji, 16.0).help(help));
    }
    let tags = look.tags.iter().filter(|tag| shows(tag));
    line.children(tags.map(look::tag))
}

/// The line over a message: the author and the time.
fn timed_head(s: &State, spot: &Spot, message: &Message, look: &Look) -> El {
    let in_thread = spot.thread.is_some();
    let late = look.tags.iter().filter(|tag| tag.after_time);
    let late = late.map(|tag| {
        // The time in a thread is words, which need a mark between them and more words.
        let dot = in_thread.then(|| text("•").font(theme::SMALL).color(theme::time()));
        let gap = if in_thread { 0.0 } else { 2.0 };
        row()
            .ml(gap)
            .mt(1.0)
            .gap(4.0)
            .children(dot)
            .child(look::tag(tag))
    });
    head(s, spot, look, |tag| !tag.after_time)
        .w_full()
        .child(time(s, message, in_thread))
        .children(late)
}

fn time(s: &State, message: &Message, in_thread: bool) -> El {
    let hours_24 = s.store().prefs.hours_24;
    let secs = message.ts.secs();
    text(if in_thread {
        when::long(secs, hours_24)
    } else {
        when::clock(secs, hours_24)
    })
    .font(theme::SMALL)
    .color(theme::time())
    .key("time")
    .ml(3.7)
    .mt(1.0)
    .help(when::full(secs, hours_24))
}

fn contents(s: &State, spot: &Spot, message: &Message, look: &Look, moves: &[Move]) -> Vec<El> {
    if composer::is_editing(s, spot, message.ts) {
        return vec![composer::edit_view(s)];
    }
    let mut out = Vec::new();
    if message.is_deleted() {
        out.push(
            text("This message was deleted.")
                .font(theme::BODY)
                .color(theme::muted())
                .h(GUTTER)
                .align_y(rune::Align::Center),
        );
    }
    if spot.thread.is_none() && message.is_broadcast() {
        out.push(preamble(s, spot, message, "replied to a thread:"));
    }
    let sending = message.delivery != Delivery::Sent;
    let quiet = message.is_system() || sending;
    let paint = Paint {
        color: if quiet { theme::muted() } else { theme::body() },
        edited: message.edited.is_some(),
        host: Some(Host::Message(&spot.channel, message)),
        find: s.messages.find.marks(spot, message.ts),
        ..Paint::default()
    };
    let mut content = look.body.as_ref().unwrap_or(&message.body);
    let short;
    if look.decoration.hide_footer
        && let Some((Block::Context { .. }, rest)) = content.split_last()
    {
        short = rest.to_vec();
        content = &short;
    }
    let small = !moves.is_empty() || (notice(message).is_some() && !s.store().prefs.compact);
    let has_words = !message.is_deleted() && (!content.is_empty() || paint.edited);
    if small {
        out.push(notice_view(s, spot, message, look, moves));
    } else if has_words {
        let blocks = body::draw(s, content, paint);
        if is_tall(&message.text) {
            // The marks go a little over the text, and not over other messages.
            let within = col().w_full().padding(4.0).mx(-4.0).my(-4.0);
            out.push(within.clip_rounded(0.0).children(blocks));
        } else {
            out.extend(blocks);
        }
    }
    out.extend(files::view(s, spot, message, has_words));
    let held = look.decoration.hold_previews.as_deref();
    out.extend(attachments::view(s, spot, message, held));
    if s.plugins.draws(Hook::MessageFooter) {
        out.extend(s.plugins.message_footer::<State>(&spot.channel, message));
    }
    if message.delivery == Delivery::Failed {
        out.push(failed(spot, message.ts));
    }
    out.extend(extras(s, spot, message));
    out
}

/// Whether letters have so many marks over and under them that they cover other lines.
fn is_tall(words: &str) -> bool {
    if words.is_ascii() {
        return false;
    }
    let mut marks = 0;
    words.chars().any(|letter| {
        marks = if is_mark(letter) { marks + 1 } else { 0 };
        marks > MOST_MARKS
    })
}

/// The files and previews of a message, for a card outside its conversation.
pub fn attached(s: &State, channel: &Id, message: &Message) -> Vec<El> {
    let spot = Spot::new(s, channel, None);
    let mut out = files::view(s, &spot, message, true);
    out.extend(attachments::view(s, &spot, message, None));
    out
}

/// What others added to a message: reactions and replies.
fn extras(s: &State, spot: &Spot, message: &Message) -> Vec<El> {
    let mut out = Vec::new();
    if !message.reactions.is_empty() {
        out.push(reactions::view(s, spot.prefix(), &spot.channel, message));
    }
    if spot.thread.is_none() && message.reply_count > 0 && !message.is_reply() {
        out.push(replies(s, spot, message));
    }
    out
}

/// `replied to a thread: …`, above a reply that is also in the channel.
fn preamble(s: &State, spot: &Spot, message: &Message, does: &'static str) -> El {
    let root = message.thread_ts.unwrap_or(message.ts);
    let known = s.store().message(&spot.channel, root).cloned();
    let title = known
        .map(|root| body::plain(s, &root.body).replace('\n', " "))
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| "View the thread".to_owned());
    let channel = spot.channel.clone();
    let ts = message.ts;
    row()
        .w_full()
        .gap(4.0)
        .child(text(does).font(theme::BODY).color(theme::muted()))
        .child(
            text(title)
                .key("root")
                .role("link")
                .font(theme::BODY_BOLD)
                .color(theme::link())
                .cursor(Cursor::Pointer)
                .shrink()
                .truncate()
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_reply(&channel, root, ts, tx)),
        )
}

fn failed(spot: &Spot, ts: Ts) -> El {
    let link = |key: &'static str, label: &'static str| {
        text(label)
            .key(key)
            .role("button")
            .focusable(true)
            .press_on_return()
            .font(theme::LABEL_BOLD)
            .color(theme::link())
            .cursor(Cursor::Pointer)
    };
    let (retry, discard) = (spot.channel.clone(), spot.channel.clone());
    row()
        .w_full()
        .gap(8.0)
        .pb(4.0)
        .items_center()
        .child(Icon::Alert.el(16.0, theme::danger()))
        .child(
            text("This message was not sent.")
                .font(theme::LABEL)
                .color(theme::danger()),
        )
        .child(link("retry", "Try again").on_press(move |s: &mut State| {
            let cmd = s.store_mut().retry(&retry, ts);
            s.send(cmd);
        }))
        .child(link("discard", "Discard").on_press(move |s: &mut State| {
            s.store_mut().discard(&discard, ts);
        }))
}

/// Who replied, how often and when, under the first message of a thread.
fn replies(s: &State, spot: &Spot, message: &Message) -> El {
    let count = message.reply_count;
    /// How many faces fit. The last one tells how many more people replied.
    const FACES: usize = 5;
    let mut faces = row().gap(4.0);
    let more = message.reply_users.len().saturating_sub(FACES);
    for (at, user) in message.reply_users.iter().take(FACES).enumerate() {
        let user = s.store().user(user).cloned();
        let face = ui::avatar(&s.pictures, user.as_deref(), 24.0);
        faces = faces.child(if more > 0 && at + 1 == FACES {
            let label = if more > 9 {
                "9+".to_owned()
            } else {
                format!("+{more}")
            };
            face.child(
                el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                    .center()
                    .radius(5.33)
                    .fill(theme::scrim())
                    .child(text(label).font(theme::BODY_BOLD).color(theme::white(1.0))),
            )
        } else {
            face
        });
    }
    let last = message
        .latest_reply
        .map(|ts| when::last_reply(ts.secs(), count, s.store().prefs.hours_24))
        .unwrap_or_default();
    let words = if count == 1 { "reply" } else { "replies" };
    let unread = message.subscribed
        && message
            .last_read
            .is_some_and(|read| message.latest_reply.is_some_and(|latest| read < latest));
    let unread = unread.then(|| {
        row()
            .ml(8.0)
            .gap(4.0)
            .items_center()
            .child(el().size(8.0, 8.0).radius(4.0).fill(theme::danger()))
            .child(text("Unread").font(theme::LABEL).color(theme::muted()))
    });
    let (channel, root) = (spot.channel.clone(), message.ts);
    row()
        .key(format!("replies-{root}"))
        .role("button")
        .label(format!("{count} {words}. {last}"))
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover_group()
        .w_full()
        .max_w(600.0)
        .h(34.0)
        .ml(-5.0)
        .pl(5.0)
        .pr(4.0)
        .items_center()
        .radius(6.0)
        .border(1.0, theme::white(0.0))
        .hover_border(theme::border())
        .hover_fill(theme::bg())
        .child(faces)
        .child(
            text(format!("{count} {words}"))
                .font(theme::LABEL_BOLD)
                .color(theme::link())
                .ml(7.0),
        )
        .children(unread)
        .child(
            el().ml(8.0).grow(1.0).shrink().child(
                text(last)
                    .font(theme::LABEL)
                    .color(theme::edited())
                    .w_full()
                    .truncate()
                    .group_opacity(0.0, 1.0),
            ),
        )
        .child(
            Icon::Right
                .el(18.0, theme::edited())
                .group_opacity(0.0, 1.0),
        )
        .on_press(move |s: &mut State, tx: &mut Tx| s.open_thread(&channel, root, tx))
}

/// The reactions that one press gives. The user picks them in Slack's settings.
fn quick(s: &State) -> Vec<String> {
    let store = s.store();
    let shown = store.pref("user_customized_quick_reactions_display_feature");
    if shown.is_null() || shown == 0 || shown == "0" {
        return Vec::new();
    }
    if store.pref_on(
        "user_customized_quick_reactions_use_frequently_used_emoji",
        false,
    ) {
        return crate::emoji_picker::frequent(&store, 3);
    }
    let keys = [
        "user_customized_quick_reactions_emoji_1",
        "user_customized_quick_reactions_emoji_2",
        "user_customized_quick_reactions_emoji_3",
    ];
    let chosen = keys.into_iter().zip(QUICK).map(|(key, usual)| {
        let name = store.pref(key).as_str().filter(|name| !name.is_empty());
        name.unwrap_or(usual).trim_matches(':').to_owned()
    });
    chosen.collect()
}

/// The buttons over a hovered message.
/// The one button for every action, in the simplified layout.
fn actions_button(spot: &Spot, ts: Ts) -> El {
    let key = spot.more_key(ts);
    let target = menus::Target::Message {
        channel: spot.channel.clone(),
        ts,
    };
    let anchor = key.clone();
    ui::plain_button(key, "Message actions")
        .pin(None, Some(8.0), Some(16.0), None)
        .size(28.0, 28.0)
        .radius(8.0)
        .fill(theme::bg())
        .hover_fill(theme::raised())
        .border(1.0, theme::border())
        .child(Icon::More.el(18.0, theme::time()))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            menus::open(s, target.clone(), [0.0; 2], tx);
            menus::beside(s, anchor.clone(), rune::Side::Bottom, rune::Align::End);
        })
}

fn toolbar(s: &State, spot: &Spot, message: &Arc<Message>) -> El {
    let (prefix, ts) = (spot.prefix(), message.ts);
    // A line of Slack itself has nothing to answer or to forward.
    let small = notice(message).is_some();
    // Nothing is above the first message of a thread, where the buttons could go.
    let top = if spot.thread == Some(ts) { 4.0 } else { -17.0 };
    let mut bar = row()
        .key(format!("{prefix}tools"))
        .role("toolbar")
        .label("Message actions")
        .pin(None, Some(top), Some(16.0), None)
        .padding(5.0)
        .radius(12.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .shadow(1.0, 2.0, theme::shadow())
        .cursor(Cursor::Default);
    for name in quick(s) {
        let channel = spot.channel.clone();
        bar = bar.child(
            tool(format!("quick-{name}"), &format!("React with :{name}:"))
                .w(30.0)
                .child(body::emoji(s, &name, 18.0))
                .on_press(move |s: &mut State| s.react(&channel, ts, &name)),
        );
    }
    let anchor = format!("{prefix}react-{ts}");
    let (channel, key) = (spot.channel.clone(), anchor.clone());
    bar = bar.child(
        tool(anchor, "Find another reaction")
            .child(Icon::AddReaction.el(18.0, theme::time()))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let target = emoji_picker::Target::Reaction {
                    channel: channel.clone(),
                    ts,
                };
                emoji_picker::open(s, target, key.clone(), tx);
            }),
    );
    if spot.thread.is_none() && !message.ephemeral && !small {
        let (channel, root) = (spot.channel.clone(), message.thread_ts.unwrap_or(ts));
        bar = bar.child(
            tool("reply".into(), "Reply in thread")
                .child(Icon::Reply.el(18.0, theme::time()))
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.open_thread(&channel, root, tx);
                }),
        );
    }
    if !message.ephemeral && !small {
        let channel = spot.channel.clone();
        bar = bar.child(
            tool("forward".into(), "Forward message…")
                .child(Icon::Forward.el(18.0, theme::time()))
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    composer::forward::open(s, &channel, ts, tx);
                }),
        );
    }
    if !message.ephemeral && !small {
        let (label, icon) = if message.due.is_some() {
            (
                "Complete to-do",
                Icon::CheckCircleFilled.el(24.0, theme::active()),
            )
        } else {
            ("Add to-do", Icon::AddTodo.el(18.0, theme::time()))
        };
        let (channel, listed) = (spot.channel.clone(), spot.channel.clone());
        bar = bar
            .child(
                tool("todo".into(), label).child(icon).on_press(
                    move |s: &mut State, tx: &mut Tx| super::turn_todo(s, &channel, ts, tx),
                ),
            )
            .child(
                tool("to-list".into(), "Add to list…")
                    .child(Icon::ToList.el(18.0, theme::time()))
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        crate::lists::keep::open(s, &listed, ts, tx);
                    }),
            );
    }
    let target = taut_plugins::Target::Message(&spot.channel, message);
    for entry in s.plugins.entries(Place::MessageAction, target) {
        // An entry without an icon is only in the menu.
        let Some(icon) = &entry.icon else { continue };
        let face = match Icon::named(icon) {
            Some(icon) if entry.active => icon.el(18.0, theme::link()),
            Some(icon) => icon.el(18.0, theme::time()),
            None => body::emoji(s, icon.trim_matches(':'), 18.0),
        };
        let (channel, message) = (spot.channel.clone(), message.clone());
        let key = format!("plugin-{}-{}", entry.plugin, entry.label);
        bar = bar.child(tool(key.clone(), &entry.label).child(face).on_press(
            move |s: &mut State, tx: &mut Tx| {
                let target = taut_plugins::Target::Message(&channel, &message);
                crate::plugin_ui::press(s, &key, &entry, target, tx);
            },
        ));
    }
    let anchor = spot.more_key(ts);
    let (channel, key) = (spot.channel.clone(), anchor.clone());
    bar.child(
        tool(anchor, "More actions")
            .child(Icon::More.el(18.0, theme::time()))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                menus::more_actions(s, &channel, ts, key.clone(), tx);
            }),
    )
}

pub fn tool(key: String, label: &str) -> El {
    el().key(key)
        .role("button")
        .label(label)
        .help(label)
        .focusable(true)
        .keyboard_focus_only()
        .press_on_return()
        .cursor(Cursor::Pointer)
        .size(32.0, 32.0)
        .center()
        .radius(8.0)
        .hover_fill(theme::hover())
        .press_fill(theme::press())
}
