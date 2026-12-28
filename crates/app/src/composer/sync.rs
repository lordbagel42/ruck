//! Keeps what the user did not send in Slack, so that it is on all of the user's devices.
//!
//! A conversation can have many drafts. One is in the message box, and [`Draft::saved`] says which.

use ruck_slack::body::Body;
use ruck_slack::engine::{Cmd, Event};
use ruck_slack::model::{self, Extras};
use rune::{Align, Side, Tx};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{Draft, Spot, key};
use crate::menus::{self, Item, Row};
use crate::messages::body;
use crate::state::State;

/// How long the user must rest before Slack gets the draft, in seconds.
const REST: f64 = 3.0;
/// How long to wait for the answer to a new draft before another try, in seconds.
const PATIENCE: f64 = 15.0;

/// What to do with a new draft once Slack gave it a name.
enum Fate {
    Keep,
    /// It stays in Slack with these words, but not in the box.
    Stash(Body, Extras),
    /// The user sent it in the meantime.
    Drop,
}

#[derive(Default)]
pub struct Ui {
    /// New drafts that Slack did not name yet, and when to stop the wait.
    saving: FxHashMap<Spot, (Fate, f64)>,
    dropped: FxHashSet<String>,
    /// Drafts that the user took out of the box, until Slack says so, too.
    stashed: FxHashSet<String>,
}

/// The text of a box changed.
pub fn touch(s: &mut State, spot: &Spot, tx: &mut Tx) {
    if !spot.is_new() {
        return;
    }
    let now = tx.clock();
    let draft = s.composer.draft_mut(spot);
    draft.touched = now;
    if draft.due.is_none() {
        draft.due = Some(now + REST);
        tx.wake_at(now + REST);
    }
}

/// Saves the drafts that rest long enough.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) {
    let mut ready = Vec::new();
    for (spot, draft) in &mut s.composer.drafts {
        if draft.due.is_some_and(|due| due <= now) {
            let due = draft.touched + REST;
            if due > now {
                draft.due = Some(due);
                tx.wake_at(due);
            } else {
                ready.push(spot.clone());
            }
        }
    }
    for spot in ready {
        save(s, &spot, now, tx);
    }
}

/// The user goes somewhere else: nothing waits any longer.
pub fn flush(s: &mut State, tx: &mut Tx) {
    let waiting = s.composer.drafts.iter();
    let waiting: Vec<Spot> = waiting
        .filter(|(_, draft)| draft.due.is_some())
        .map(|(spot, _)| spot.clone())
        .collect();
    for spot in waiting {
        save(s, &spot, tx.clock(), tx);
    }
}

fn save(s: &mut State, spot: &Spot, now: f64, tx: &mut Tx) {
    let Some(draft) = s.composer.drafts.get(spot) else {
        return;
    };
    // A plugin can keep the text of a box on this computer.
    let (body, extras) = if s.plugins.allow_draft(&spot.open()) {
        (super::read(s, &draft.text), draft.extras.clone())
    } else {
        Default::default()
    };
    let Some(draft) = s.composer.drafts.get_mut(spot) else {
        return;
    };
    draft.due = None;
    if body.is_empty() && extras.is_empty() {
        if let Some(saved) = draft.saved.take() {
            remove(s, saved);
        }
        return;
    }
    if draft.saved.as_ref().is_some_and(|saved| {
        // Slack may write the same text in another way, so this compares what people read.
        saved.body == body && saved.broadcast == draft.broadcast && saved.extras.is_like(&extras)
    }) {
        return;
    }
    if draft.saved.is_none() {
        let waits = s.composer.sync.saving.get(spot);
        if let Some((_, until)) = waits.filter(|(_, until)| *until > now) {
            draft.due = Some(*until);
            return tx.wake_at(*until);
        }
        let entry = (Fate::Keep, now + PATIENCE);
        s.composer.sync.saving.insert(spot.clone(), entry);
    }
    let cmd = Cmd::SaveDraft(Box::new(model::Draft {
        channel: spot.channel.clone(),
        thread: spot.thread,
        broadcast: draft.broadcast,
        body,
        extras,
        loose: false,
        ..draft.saved.clone().unwrap_or_default()
    }));
    s.send(cmd);
}

/// The text of a box is sent or gone, so Slack must forget its draft.
pub fn finished(s: &mut State, spot: &Spot, draft: &mut Draft) {
    match draft.saved.take() {
        Some(saved) => remove(s, saved),
        None => {
            if let Some((fate, _)) = s.composer.sync.saving.get_mut(spot) {
                *fate = Fate::Drop;
            }
        }
    }
}

/// Deletes a draft, or a message that waits for its time.
pub fn remove(s: &mut State, draft: model::Draft) {
    s.composer.sync.dropped.insert(draft.id.clone());
    s.store_mut().drafts.retain(|known| known.id != draft.id);
    s.send(Cmd::DropDraft(Box::new(draft)));
}

/// The connection is back. What the user wrote without one goes to Slack now.
pub fn resume(s: &mut State, tx: &mut Tx) {
    let now = tx.clock();
    let boxes = s.composer.drafts.iter_mut();
    for (_, draft) in boxes.filter(|(spot, draft)| spot.is_new() && !draft.text.text.is_empty()) {
        // This does nothing for a draft that Slack has already.
        draft.due.get_or_insert(now + REST);
    }
    tx.wake_at(now + REST);
}

/// Slack told about drafts. The store has them already.
pub fn landed(s: &mut State, event: &Event) {
    match event {
        Event::Boot(_) | Event::BootAgain(_) => s.send(Cmd::Drafts),
        Event::Sent {
            channel,
            thread,
            client_msg_id,
            result,
        } => {
            // A message that the user took back before Slack confirmed it.
            if !s.composer.unsending.remove(client_msg_id) {
                return;
            }
            match result {
                Ok(message) => s.send(Cmd::Delete {
                    channel: channel.clone(),
                    ts: message.ts,
                }),
                // It never reached Slack, and the text is already back in the box.
                Err(_) => s
                    .store_mut()
                    .forget_pending(channel, *thread, client_msg_id),
            }
        }
        Event::Drafts(_) => {
            let drafts = s.store().drafts.clone();
            for draft in drafts {
                take(s, &draft);
            }
        }
        Event::Draft(draft) => take(s, draft),
        Event::DraftBack(draft) => {
            s.composer.sync.dropped.remove(&draft.id);
            take(s, draft);
        }
        Event::DraftGone(id) => leave(s, id),
        _ => {}
    }
}

/// Another device sent, deleted or put away a draft. What the user writes here now stays.
fn leave(s: &mut State, id: &str) {
    let mut boxes = s.composer.drafts.iter();
    let here = boxes.find(|(_, draft)| {
        let saved = draft.saved.as_ref();
        saved.is_some_and(|saved| saved.id == id)
    });
    let Some(spot) = here.map(|(spot, _)| spot.clone()) else {
        return;
    };
    let draft = s.composer.draft_mut(&spot);
    draft.saved = None;
    if draft.due.is_none() && !draft.carries() {
        s.composer.drafts.remove(&spot);
    }
}

fn take(s: &mut State, draft: &model::Draft) {
    if s.composer.sync.dropped.contains(&draft.id) {
        s.store_mut().drafts.retain(|known| known.id != draft.id);
        return;
    }
    if draft.loose || draft.at > 0 {
        s.composer.sync.stashed.remove(&draft.id);
        return leave(s, &draft.id);
    }
    if draft.channel.is_empty() || s.composer.sync.stashed.contains(&draft.id) {
        return;
    }
    let spot = Spot::new(s, &draft.channel, draft.thread);
    let here = s.composer.drafts.get(&spot);
    let fate = match here {
        Some(here) if here.saved.is_some() => None,
        _ => s.composer.sync.saving.remove(&spot),
    };
    match fate.map(|(fate, _)| fate) {
        Some(Fate::Drop) => return remove(s, draft.clone()),
        Some(Fate::Stash(body, extras)) => {
            return put_away(
                s,
                model::Draft {
                    body,
                    extras,
                    ..draft.clone()
                },
            );
        }
        Some(Fate::Keep) => {
            if let Some(here) = s.composer.drafts.get_mut(&spot) {
                here.saved = Some(draft.clone());
            }
            return;
        }
        None => {}
    }
    let here = s.composer.drafts.get(&spot);
    if here
        .and_then(|here| here.saved.as_ref())
        .is_some_and(|saved| saved.id != draft.id)
    {
        return;
    }
    let busy = here.is_some_and(|here| here.due.is_some());
    let differs = here.is_none_or(|here| {
        !here.extras.is_like(&draft.extras) || super::read(s, &here.text) != draft.body
    });
    if busy && differs && here.is_some_and(|here| here.saved.is_none()) {
        // The user writes something else here, and to save that as this draft would erase its words.
        return;
    }
    if !busy && differs {
        put(s, &spot, draft);
    }
    s.composer.draft_mut(&spot).saved = Some(draft.clone());
}

/// Puts a draft in its box.
fn put(s: &mut State, spot: &Spot, draft: &model::Draft) {
    let text = super::filled(s, &draft.body);
    let here = s.composer.draft_mut(spot);
    here.text = text;
    here.broadcast = draft.broadcast;
    here.extras = draft.extras.clone();
    here.due = None;
    here.saved = Some(draft.clone());
    super::extras::learn(s, &draft.extras);
}

/// Opens the conversation of a draft, with the draft in the box.
pub fn show(s: &mut State, draft: &model::Draft, tx: &mut Tx) {
    let spot = Spot::new(s, &draft.channel, draft.thread);
    swap(s, &spot, Some(draft));
    match draft.thread {
        Some(root) => s.open_thread(&draft.channel, root, tx),
        None => s.open_channel(&draft.channel, tx),
    }
    tx.focus_when_shown(key(&spot), false);
}

/// Takes what is in the box out of it, and puts another draft there.
fn swap(s: &mut State, spot: &Spot, next: Option<&model::Draft>) {
    let id = |draft: &Draft| draft.saved.as_ref().map(|saved| saved.id.clone());
    let here = s.composer.drafts.get(spot).and_then(id);
    if next.is_some_and(|next| here.as_ref() == Some(&next.id)) {
        return;
    }
    if let Some(old) = s.composer.drafts.remove(spot) {
        let (body, extras) = (super::read(s, &old.text), old.extras);
        let waits = s.composer.sync.saving.get_mut(spot);
        if body.is_empty() && extras.is_empty() {
            if let Some(saved) = old.saved {
                remove(s, saved);
            } else if let Some((fate, _)) = waits {
                *fate = Fate::Drop;
            }
        } else if let (None, Some((fate, _))) = (&old.saved, waits) {
            *fate = Fate::Stash(body, extras);
        } else {
            let old = model::Draft {
                channel: spot.channel.clone(),
                thread: spot.thread,
                broadcast: old.broadcast,
                body,
                extras,
                ..old.saved.unwrap_or_default()
            };
            put_away(s, old);
        }
    }
    if let Some(next) = next {
        s.composer.sync.stashed.remove(&next.id);
        let next = model::Draft {
            loose: false,
            ..next.clone()
        };
        put(s, spot, &next);
        s.send(Cmd::SaveDraft(Box::new(next)));
    }
}

/// Keeps a draft in Slack beside the message box.
fn put_away(s: &mut State, draft: model::Draft) {
    let draft = model::Draft {
        loose: true,
        ..draft
    };
    if !draft.id.is_empty() {
        s.composer.sync.stashed.insert(draft.id.clone());
        let mut store = s.store_mut();
        store.drafts.retain(|known| known.id != draft.id);
        store.drafts.insert(0, draft.clone());
    }
    s.send(Cmd::SaveDraft(Box::new(draft)));
}

/// The menu of the button with the pencil: the drafts of this conversation.
pub fn menu(s: &mut State, spot: &Spot, anchor: String, tx: &mut Tx) {
    let (here, body, extras): (Option<String>, Body, Extras) = match s.composer.drafts.get(spot) {
        Some(draft) => (
            draft.saved.as_ref().map(|saved| saved.id.clone()),
            super::read(s, &draft.text),
            draft.extras.clone(),
        ),
        None => Default::default(),
    };
    let store = s.store();
    let direct = store
        .channel(&spot.channel)
        .is_some_and(|channel| channel.is_dm());
    let others: Vec<model::Draft> = store
        .drafts
        .iter()
        .filter(|draft| draft.at == 0 && draft.channel == spot.channel)
        .filter(|draft| draft.thread == spot.thread && here.as_ref() != Some(&draft.id))
        .cloned()
        .collect();
    drop(store);
    let line = |s: &State, body: &Body, extras: &Extras| match body::plain(s, body) {
        words if words.is_empty() => super::extras::summary(extras),
        words => words.replace('\n', " "),
    };
    let writes = !body.is_empty() || !extras.is_empty();
    let mut rows = vec![Row::Heading(
        match (spot.thread, direct) {
            (Some(_), _) => "Drafts in this thread",
            (None, true) => "Drafts in this conversation",
            (None, false) => "Drafts in this channel",
        }
        .to_owned(),
    )];
    if writes {
        let same = spot.clone();
        rows.push(
            Item::plain(line(s, &body, &extras), move |_, tx| {
                tx.focus(key(&same), false)
            })
            .checked(true)
            .into(),
        );
    }
    for other in others {
        let spot = spot.clone();
        let label = line(s, &other.body, &other.extras);
        rows.push(
            Item::plain(label, move |s, tx| {
                swap(s, &spot, Some(&other));
                tx.focus(key(&spot), false);
            })
            .into(),
        );
    }
    if writes {
        let spot = spot.clone();
        rows.push(Row::Line);
        rows.push(
            Item::plain("Save as draft", move |s, tx| {
                swap(s, &spot, None);
                tx.focus(key(&spot), false);
            })
            .into(),
        );
    }
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, anchor, Side::Top, Align::End);
    menus::width(s, 300.0);
}

/// Deletes a draft, and empties the box that has it.
pub fn discard(s: &mut State, draft: model::Draft) {
    let saved = |here: &Draft| {
        here.saved
            .as_ref()
            .is_some_and(|saved| saved.id == draft.id)
    };
    s.composer.drafts.retain(|_, here| !saved(here));
    remove(s, draft);
}
