//! States of the message views for snapshots. See `view::SCENES`.

use std::sync::Arc;

use ruck_slack::engine::Todo;
use ruck_slack::model::Message;
use ruck_slack::{Event, Id, Ts};
use rune::Tx;

use super::{Spot, dates, glance, viewer};
use crate::composer;
use crate::state::{Pane, State};

/// The newest message of the open channel that fits.
fn find(s: &State, fits: impl Fn(&Message) -> bool) -> Option<(Id, Arc<Message>)> {
    let channel = s.shared.open.borrow().channel.clone()?;
    let store = s.store();
    let messages = &store.timeline(&channel)?.messages;
    let found = messages.iter().rev().find(|message| fits(message))?.clone();
    Some((channel, found))
}

pub fn thread(s: &mut State, tx: &mut Tx) {
    if let Some((channel, root)) = find(s, |message| message.reply_count > 0) {
        s.open_thread(&channel, root.ts, tx);
    }
}

/// The Up key went to the newest message.
pub fn picked(s: &mut State, tx: &mut Tx) {
    if let Some(channel) = s.here() {
        super::pick_last(s, &channel, None, tx);
    }
}

/// The newest thread of a private channel, beside the message that began it.
pub fn private_thread(s: &mut State, tx: &mut Tx) {
    let id = {
        let store = s.store();
        let found = store.channels().find(|channel| channel.name == "team-1");
        found.map(|channel| channel.id.clone())
    };
    if let Some(id) = id {
        s.open_channel(&id, tx);
        s.settle(tx);
        thread(s, tx);
    }
}

/// The menu of a moderator.
pub fn moderation(s: &mut State, tx: &mut Tx) {
    s.store_mut().moderates = Some(ruck_slack::store::Moderates {
        lock: true,
        hide: true,
    });
    thread(s, tx);
    if let Some(Pane::Thread { channel, root }) = s.pane.clone() {
        super::moderation::open(s, &channel, root, tx);
    }
}

pub fn paused_thread(s: &mut State, tx: &mut Tx) {
    thread(s, tx);
    if let Some(Pane::Thread { channel, root: ts }) = s.pane.clone() {
        let news = Event::Locked {
            channel,
            ts,
            locked: true,
        };
        s.store_mut().apply(news, std::time::Instant::now());
    }
}

pub fn picture(s: &mut State, tx: &mut Tx) {
    let images = |message: &Message| message.files.iter().filter(|file| file.is_image()).count();
    if let Some((channel, message)) = find(s, |message| images(message) > 1) {
        viewer::open(s, &channel, message.ts, &message.files[0].id, tx);
    }
}

/// The viewer with a thread that has two pictures beside it.
pub fn picture_thread(s: &mut State, tx: &mut Tx) {
    let fits = |message: &Message| message.reply_count > 0 && !message.files.is_empty();
    let found = {
        let store = s.store();
        let mut rooms = store.channels().filter(|channel| channel.is_member);
        rooms
            .find(|channel| channel.name == "ship")
            .map(|channel| channel.id.clone())
    };
    let Some(ship) = found else { return };
    s.open_channel(&ship, tx);
    s.settle(tx);
    if let Some((channel, message)) = find(s, fits) {
        viewer::open(s, &channel, message.ts, &message.files[0].id, tx);
    }
}

/// The viewer with a video.
pub fn picture_video(s: &mut State, tx: &mut Tx) {
    design(s, tx);
    s.settle(tx);
    let film = |message: &Message| message.files.iter().any(|file| file.is_video());
    if let Some((channel, message)) = find(s, film) {
        let file = message.files.iter().find(|file| file.is_video());
        viewer::open(s, &channel, message.ts, &file.unwrap().id, tx);
    }
}

/// The newest clip playing in its message.
pub fn video(s: &mut State, tx: &mut Tx) {
    design(s, tx);
    s.settle(tx);
    let film = |message: &Message| message.files.iter().any(|file| file.is_video());
    if let Some((channel, message)) = find(s, film)
        && let Some(file) = message.files.iter().find(|file| file.is_video())
    {
        let spot = Spot::new(s, &channel, None);
        super::media::toggle(s, &spot, message.ts, file);
    }
}

pub fn text_file(s: &mut State, tx: &mut Tx) {
    if let Some((_, message)) = find(s, |message| message.files.iter().any(|f| f.is_snippet())) {
        super::source::open(s, &message.files[0], tx);
    }
}

pub fn dates(s: &mut State, tx: &mut Tx) {
    let today = super::when::today();
    let first = |message: &Message| super::when::day(message.ts.secs()) == today;
    let found = {
        let channel = s.shared.open.borrow().channel.clone();
        let store = s.store();
        channel
            .and_then(|channel| store.timeline(&channel))
            .and_then(|timeline| timeline.messages.iter().find(|m| first(m)).map(|m| m.ts))
    };
    if let Some(ts) = found {
        dates::open(s, ts, tx);
    }
}

pub fn edit(s: &mut State, tx: &mut Tx) {
    let me = s.store().me.clone();
    if let Some((channel, message)) = find(s, |message| message.user.as_ref() == Some(&me)) {
        composer::edit(s, &channel, message.ts, tx);
    }
}

/// The channel that ends with the rarer parts of messages.
pub fn design(s: &mut State, tx: &mut Tx) {
    let id = s
        .store()
        .channels()
        .find(|channel| channel.name == "design")
        .map(|channel| channel.id.clone());
    if let Some(id) = id {
        s.open_channel(&id, tx);
    }
}

/// An app's Work Object preview.
pub fn work(s: &mut State, tx: &mut Tx) {
    let id = s
        .store()
        .channels()
        .find(|channel| channel.name == "design")
        .map(|channel| channel.id.clone());
    let Some(id) = id else { return };
    s.open_channel(&id, tx);
    let found = find(s, |message| {
        message
            .attachments
            .iter()
            .any(|one| one.work_object.is_some())
    });
    if let Some((_, message)) = found {
        super::list::jump_to_time(s, &id, message.ts, tx);
    }
}

/// Two hidden people. The message of the second one shows anyway.
pub fn hidden(s: &mut State, _: &mut Tx) {
    for user in ["UADA", "UQUINN"] {
        let cmds = s.store_mut().set_hidden(&user.into(), true);
        cmds.into_iter().for_each(|cmd| s.send(cmd));
    }
    let shown = find(s, |message| message.user.as_deref() == Some("UQUINN"));
    let shown = shown.map(|(channel, message)| (channel, message.ts));
    s.messages.unveiled.extend(shown);
}

/// The larger card over the preview of a link.
pub fn link(s: &mut State, _: &mut Tx) {
    let has = |message: &Message| message.attachments.iter().any(glance::is_worth_it);
    let found = find(s, |message| has(message) && message.text.contains("pens"));
    if let Some((channel, message)) = found {
        glance::open(s, &Spot::new(s, &channel, None), &message);
    }
}

/// The small grey lines about people and changes of a channel.
pub fn lines(s: &mut State, tx: &mut Tx) {
    let id = s
        .store()
        .channels()
        .find(|channel| channel.name == "music")
        .map(|channel| channel.id.clone());
    if let Some(id) = id {
        s.open_channel(&id, tx);
        // The test workspace has them 3 days before its start.
        let start = Ts::now().secs() - 3 * 86_400 - 600;
        if let Some(start) = Ts::parse(&format!("{start}.000000")) {
            super::list::jump_to_time(s, &id, start, tx);
        }
    }
}

/// Messages that are to-dos, in each state, with the buttons over one of them.
pub fn todos(s: &mut State, tx: &mut Tx) {
    let Some((channel, _)) = find(s, |_| true) else {
        return;
    };
    let last: Vec<Ts> = {
        let store = s.store();
        let timeline = store.timeline(&channel);
        let messages = timeline
            .into_iter()
            .flat_map(|timeline| timeline.messages.iter().rev());
        messages.take(4).map(|message| message.ts).collect()
    };
    let now = Ts::now().secs();
    let turn = |ts: Ts, change: Todo| {
        let cmd = s.store_mut().set_todo(&channel, ts, change);
        s.send(cmd);
    };
    let [fresh, waits, late, kept] = last[..] else {
        return;
    };
    turn(fresh, Todo::Add(now));
    turn(late, Todo::Add(now - 6000));
    for (ts, at) in [(waits, now + 7200), (late, now - 5700)] {
        let cmd = s.store_mut().remind(&channel, ts, at);
        s.send(cmd);
    }
    let cmd = s.store_mut().save_for_later(&channel, kept, true);
    s.send(cmd);
    let spot = Spot::new(s, &channel, None);
    super::hover(s, &spot, fresh, true, tx.clock());
}

/// The words of a thread that the reader looks for.
pub fn thread_find(s: &mut State, tx: &mut Tx) {
    thread(s, tx);
    super::find::scene(s, "the", tx);
}
