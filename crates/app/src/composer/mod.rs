//! The message box.

mod actions;
pub mod clip;
pub mod complete;
pub mod draft;
pub mod extras;
pub mod film;
pub mod forward;
pub mod link;
pub mod markup;
pub mod preview;
pub mod rules;
pub mod snippet;
pub mod sync;
pub mod upload;

use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use ruck_plugins::{Entry, Hook, Open, Outcome, Outgoing, Place, Target};
use ruck_slack::body::{self, Block, Body, Inline, Style};
use ruck_slack::engine::{Cmd, Progress};
use ruck_slack::model::{Channel, Delivery, Extras, Message};
use ruck_slack::{Id, Store, Ts};
use rune::{
    Align, Block as Line, CodeBlockStyle, Cursor, Cx, El, InputCause, IntoMemoKey, Key, KeyEvent,
    Mark, PillStyle, RichStyle, ScrollSpec, Side, TextEdit, Tx, col, el, row, spacer, text,
    text_input,
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::icons::Icon;
use crate::menus::{self, Item};
use crate::overlay::{self, Confirm, Never, Overlay};
use crate::state::{Page, Pane, State};
use crate::{
    blocks, cards, emoji_picker, huddle, messages, routes, sections, settings, spelling, theme,
    times, ui,
};

pub use complete::view as suggestions;
use upload::Attached;
pub use upload::{attach_paths, drop_zone, rename_view};

/// How far the box grows in place of a message.
const TALLEST_EDIT: f32 = 320.0;
/// How often others hear that the user types, in seconds. Slack's client uses the same rate.
const TYPING_EVERY: f64 = 3.0;

/// One message box: of a channel, of a thread, or of a message that the user edits.
///
/// The same box in the main card and in the split card has the same text, so `split` does not count
/// when two are compared.
#[derive(Clone, Debug)]
pub struct Spot {
    pub channel: Id,
    pub thread: Option<Ts>,
    pub edit: Option<Ts>,
    /// The words that go with something in a dialog, such as a forwarded message.
    note: bool,
    split: bool,
}

impl Spot {
    fn text(&self) -> (&Id, Option<Ts>, Option<Ts>, bool) {
        (&self.channel, self.thread, self.edit, self.note)
    }
}

impl PartialEq for Spot {
    fn eq(&self, other: &Self) -> bool {
        self.text() == other.text()
    }
}

impl Eq for Spot {}

impl Hash for Spot {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.text().hash(state);
    }
}

impl Spot {
    /// The box in the card that this is about.
    pub fn new(s: &State, channel: &Id, thread: Option<Ts>) -> Self {
        Self {
            channel: channel.clone(),
            thread,
            edit: None,
            note: false,
            split: s.is_split(),
        }
    }

    fn note(channel: &Id) -> Self {
        Self {
            channel: channel.clone(),
            thread: None,
            edit: None,
            note: true,
            split: false,
        }
    }

    /// Whether the text becomes a new message, which has a draft and which others can see coming.
    fn is_new(&self) -> bool {
        self.edit.is_none() && !self.note
    }

    fn open(&self) -> Open {
        Open {
            channel: Some(self.channel.clone()),
            thread: self.thread,
        }
    }
}

/// What the user wrote in one box and did not send.
pub struct Draft {
    pub text: TextEdit,
    pub files: Vec<upload::Attached>,
    extras: Extras,
    /// Also show the reply in the channel.
    pub broadcast: bool,
    /// The addresses that the text links to.
    links: Vec<String>,
    /// The ones among them that get no preview.
    without_preview: Vec<String>,
    /// The copy that Slack has.
    saved: Option<ruck_slack::model::Draft>,
    /// When to look whether Slack needs a new copy.
    due: Option<f64>,
    /// When the text changed last.
    touched: f64,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            text: draft::blank(),
            files: Vec::new(),
            extras: Extras::default(),
            broadcast: false,
            links: Vec::new(),
            without_preview: Vec::new(),
            saved: None,
            due: None,
            touched: 0.0,
        }
    }
}

impl Draft {
    fn has_files(&self) -> bool {
        !self.files.is_empty() || !self.extras.files.is_empty()
    }

    /// Whether it says something without any text.
    fn carries(&self) -> bool {
        !self.files.is_empty() || !self.extras.is_empty()
    }

    fn outgoing(&self) -> Outgoing {
        Outgoing {
            files: self.files.len() + self.extras.files.len(),
            broadcast: self.broadcast,
            ..Outgoing::default()
        }
    }
}

pub struct Ui {
    drafts: FxHashMap<Spot, Draft>,
    /// The files of Slack that are in message boxes.
    known: FxHashMap<Id, ruck_slack::model::File>,
    blank: TextEdit,
    /// The box that had the caret last. Plugins and the emoji picker write there.
    last: Option<Spot>,
    /// The message that the user edits.
    editing: Option<Spot>,
    /// Where the user just sent something that a key can take back.
    unsend: Option<Spot>,
    /// Messages that the user took back while Slack had not confirmed them. They are deleted when
    /// Slack answers.
    unsending: FxHashSet<String>,
    typed: Option<(Spot, f64)>,
    clip: clip::Ui,
    film: film::Ui,
    complete: complete::Ui,
    forward: forward::Ui,
    link: link::Ui,
    pub snippet: snippet::Ui,
    note: Option<Spot>,
    /// What the empty box of a note says, where it is part of something else than a message.
    note_hint: Option<&'static str>,
    /// The buttons at the end of the box of a note, where it stands on a page.
    note_end: Option<fn(&State) -> El>,
    /// The note of the page, while a dialog has the box.
    held: Option<Held>,
    preview: preview::Ui,
    upload: upload::Ui,
    sync: sync::Ui,
}

/// Whether a new process would lose something that the user makes or sends. Slack keeps the drafts.
pub fn is_busy(s: &State) -> bool {
    let ui = &s.composer;
    let is_lost = |draft: &Draft| {
        let words = !draft.text.text.trim().is_empty();
        !draft.files.is_empty() || draft.due.is_some() || words && draft.saved.is_none()
    };
    ui.editing.is_some()
        || ui.clip.is_recording()
        || ui.upload.is_sending()
        || ui.drafts.values().any(is_lost)
}

/// Whether the user is in the middle of a message.
pub fn is_writing(s: &State) -> bool {
    let ui = &s.composer;
    let draft = ui.last.as_ref().and_then(|spot| ui.drafts.get(spot));
    draft.is_some_and(|draft| !draft.text.text.trim().is_empty())
}

/// A note that waits until the user is done with another one.
struct Held {
    spot: Spot,
    draft: Draft,
    hint: Option<&'static str>,
    end: Option<fn(&State) -> El>,
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            drafts: FxHashMap::default(),
            known: FxHashMap::default(),
            blank: draft::blank(),
            last: None,
            editing: None,
            unsend: None,
            unsending: FxHashSet::default(),
            typed: None,
            clip: clip::Ui::default(),
            film: film::Ui::default(),
            complete: complete::Ui::default(),
            forward: forward::Ui::default(),
            link: link::Ui::default(),
            snippet: snippet::Ui::default(),
            note: None,
            note_hint: None,
            note_end: None,
            held: None,
            preview: preview::Ui::default(),
            upload: upload::Ui::default(),
            sync: sync::Ui::default(),
        }
    }
}

impl Ui {
    /// How many suggestions show.
    #[cfg(test)]
    pub fn complete_choices(&self) -> usize {
        self.complete.count()
    }

    pub(crate) fn text(&self, spot: &Spot) -> Option<&TextEdit> {
        self.drafts.get(spot).map(|draft| &draft.text)
    }

    fn draft_mut(&mut self, spot: &Spot) -> &mut Draft {
        self.drafts.entry(spot.clone()).or_default()
    }

    fn text_mut(&mut self, spot: &Spot) -> &mut TextEdit {
        &mut self.draft_mut(spot).text
    }

    /// A number for a picture on this machine that no other picture has.
    pub fn next_file(&mut self) -> u64 {
        self.upload.next()
    }

    /// Whether the user wrote a message here that is not sent, for a mark in the sidebar. As in
    /// Slack, a reply in a thread does not count.
    pub fn has_draft(&self, channel: &str) -> bool {
        self.drafts.iter().any(|(spot, draft)| {
            *spot.channel == *channel
                && spot.is_new()
                && spot.thread.is_none()
                && (!draft.text.text.trim().is_empty() || draft.carries())
        })
    }
}

/// The key of a box's text field.
pub fn key(spot: &Spot) -> String {
    if spot.note {
        return "composer-note".to_owned();
    }
    let card = if spot.split { "split-" } else { "" };
    match (spot.thread, spot.edit) {
        (_, Some(ts)) => format!("{card}composer-edit-{ts}"),
        (Some(root), _) => format!("{card}composer-{root}"),
        _ => format!("{card}composer"),
    }
}

fn box_key(spot: &Spot) -> String {
    format!("{}-box", key(spot))
}

/// The bytes of the line that has the caret.
fn line_of(edit: &TextEdit) -> std::ops::Range<usize> {
    let text = &edit.text;
    let from = text[..edit.focus].rfind('\n').map_or(0, |at| at + 1);
    let to = text[edit.focus..].find('\n');
    from..to.map_or(text.len(), |at| edit.focus + at)
}

fn in_code(edit: &TextEdit) -> bool {
    edit.active_block() == Line::Code || edit.has_mark(&Mark::Code)
}

/// Another conversation opened.
pub fn opened(s: &mut State, tx: &mut Tx) {
    s.composer.unsend = None;
    s.composer.complete.close();
    sync::flush(s, tx);
    let open = s.shared.open.borrow().channel.clone();
    let spot = Spot::new(s, &open.unwrap_or_default(), None);
    tx.focus_when_shown(key(&spot), false);
    if !spot.channel.is_empty() {
        s.composer.last = Some(spot);
    }
}

/// A thread opened, and the user can write a reply at once.
pub fn thread_opened(s: &mut State, channel: &Id, root: Ts, tx: &mut Tx) {
    let spot = Spot::new(s, channel, Some(root));
    tx.focus(key(&spot), false);
    s.composer.last = Some(spot);
}

/// Whether the keyboard is in a message box with nothing written in it.
pub(crate) fn empty_focus(s: &State, focused: &str) -> bool {
    let Some(spot) = current(s) else {
        return false;
    };
    key(&spot) == focused
        && s.composer
            .text(&spot)
            .is_none_or(|edit| edit.text.is_empty())
}

/// The box to write in when nothing says which.
pub(crate) fn current(s: &State) -> Option<Spot> {
    if let Some(note) = &s.composer.note {
        return Some(note.clone());
    }
    let open = s.shared.open.borrow().clone();
    let channel = open.channel?;
    let last = s.composer.last.clone();
    let shown = last.filter(|spot| {
        spot.channel == channel && (spot.thread.is_none() || spot.thread == open.thread)
    });
    let thread = shown.and_then(|spot| spot.thread);
    Some(Spot::new(s, &channel, thread))
}

/// Empties the box of [`note_view`]. `channel` says whose members the suggestions show first.
pub fn start_note(s: &mut State, channel: &Id) {
    let ui = &mut s.composer;
    if let (Some(spot), Some(_)) = (ui.note.clone(), ui.note_end) {
        ui.held = Some(Held {
            draft: ui.drafts.remove(&spot).unwrap_or_default(),
            hint: ui.note_hint.take(),
            end: ui.note_end.take(),
            spot,
        });
    }
    end_note(s);
    s.composer.note = Some(Spot::note(channel));
    s.composer.note_hint = None;
}

/// The same with words in it, for what a workflow writes.
pub fn start_words(s: &mut State, hint: &'static str, words: &Body) {
    let near = {
        let store = s.store();
        let near = store.channels().find(|channel| channel.is_member);
        near.map(|channel| channel.id.clone()).unwrap_or_default()
    };
    start_note(s, &near);
    s.composer.note_hint = Some(hint);
    let edit = filled(s, words);
    if let Some(note) = s.composer.note.clone() {
        *s.composer.text_mut(&note) = edit;
    }
}

/// Puts a pill at the caret of the box of [`note_view`].
pub fn insert_pill(s: &mut State, item: &Inline, tx: &mut Tx) {
    let Some((id, label)) = draft::pill(s, item) else {
        return;
    };
    let Some(spot) = s.composer.note.clone() else {
        return;
    };
    let edit = s.composer.text_mut(&spot);
    edit.insert_pill(id, &label);
    edit.insert(" ");
    edited(s, &spot, tx);
    tx.focus(key(&spot), false);
}

/// The same for a page, with buttons at the end of the box.
pub fn start_page_note(
    s: &mut State,
    hint: &'static str,
    words: &Body,
    end: fn(&State) -> El,
    tx: &mut Tx,
) {
    s.composer.note_end = None;
    start_words(s, hint, words);
    s.composer.note_end = Some(end);
    if let Some(note) = &s.composer.note {
        tx.focus_when_shown(key(note), false);
    }
}

/// Ends the note of a page, also while a dialog has the box.
pub fn end_page_note(s: &mut State) {
    s.composer.held = None;
    if s.composer.note_end.take().is_some() {
        end_note(s);
    }
}

/// Ends the box of [`note_view`], and gives what the user wrote there.
pub fn take_note(s: &mut State) -> Body {
    // The note of a page stays until the page ends it.
    if s.composer.note_end.is_some() {
        return Body::new();
    }
    let out = end_note(s);
    if let Some(held) = s.composer.held.take() {
        let ui = &mut s.composer;
        ui.drafts.insert(held.spot.clone(), held.draft);
        (ui.note, ui.note_hint, ui.note_end) = (Some(held.spot), held.hint, held.end);
    }
    out
}

fn end_note(s: &mut State) -> Body {
    s.composer.complete.close();
    let Some(spot) = s.composer.note.take() else {
        return Body::new();
    };
    let draft = s.composer.drafts.remove(&spot).unwrap_or_default();
    written(s, &draft.text)
}

/// What the user wrote in the box of [`note_view`] until now.
pub fn note(s: &State) -> Body {
    let spot = s.composer.note.as_ref();
    let draft = spot.and_then(|spot| s.composer.drafts.get(spot));
    draft.map_or_else(Body::new, |draft| written(s, &draft.text))
}

pub fn has_note(s: &State) -> bool {
    s.composer.note.is_some()
}

/// Puts the keyboard into the box for a new message.
pub fn focus_new(s: &State, channel: &Id, thread: Option<Ts>, tx: &mut Tx) {
    tx.focus(key(&Spot::new(s, channel, thread)), false);
}

pub fn focus_note(s: &State, tx: &mut Tx) {
    if let Some(note) = &s.composer.note {
        tx.focus(key(note), false);
    }
}

/// The box in a dialog for the words that go with something.
pub fn note_view(s: &State) -> El {
    let spot = s.composer.note.as_ref();
    let channel = spot.and_then(|spot| s.store().channel(&spot.channel).cloned());
    match (spot, channel) {
        (Some(spot), Some(channel)) => message_box(s, spot, &channel, 160.0),
        _ => el(),
    }
}

/// Puts text at the caret.
pub fn insert(s: &mut State, text: &str, tx: &mut Tx) {
    let Some(spot) = current(s) else { return };
    let content = body::mrkdwn(&body::escape(text));
    let only = match &content[..] {
        [Block::Text(items)] => match &items[..] {
            [item @ Inline::Emoji(_)] => draft::pill(s, item),
            _ => None,
        },
        _ => None,
    };
    let edit = s.composer.text_mut(&spot);
    match only {
        Some((id, label)) => edit.insert_pill(id, &label),
        None => edit.insert(text),
    }
    edited(s, &spot, tx);
    tx.focus(key(&spot), false);
}

/// Gives a box this text in Slack's markup, unless the user wrote something else there.
pub fn fill(s: &mut State, open: Open, text: &str) {
    let Some(channel) = open.channel else { return };
    let spot = Spot::new(s, &channel, open.thread);
    let used = s
        .composer
        .text(&spot)
        .is_some_and(|edit| !edit.text.is_empty());
    if !used {
        let edit = filled(s, &body::mrkdwn(text));
        *s.composer.text_mut(&spot) = edit;
    }
}

pub fn empty(s: &mut State, open: Open) {
    if let Some(channel) = open.channel {
        let spot = Spot::new(s, &channel, open.thread);
        clear(s, &spot);
    }
}

/// Puts an emoji at the caret, by its name.
pub fn insert_emoji(s: &mut State, name: &str, more: bool, tx: &mut Tx) {
    let Some(spot) = current(s) else { return };
    if let Some((id, label)) = draft::pill(s, &Inline::Emoji(name.to_owned())) {
        let edit = s.composer.text_mut(&spot);
        edit.insert_pill(id, &label);
        edit.insert(" ");
    }
    edited(s, &spot, tx);
    // The picker keeps the keyboard while the user picks more.
    if !more {
        tx.focus(key(&spot), false);
    }
}

/// Starts to edit one of the user's own messages.
pub fn edit(s: &mut State, channel: &Id, ts: Ts, tx: &mut Tx) {
    let Some(message) = s.store().message(channel, ts).cloned() else {
        return;
    };
    if let Some(open) = s.composer.editing.take() {
        s.composer.drafts.remove(&open);
    }
    let thread = message.thread_ts.filter(|_| message.is_reply());
    let spot = Spot {
        edit: Some(ts),
        ..Spot::new(s, channel, thread)
    };
    let text = filled(s, &message.body);
    let draft = Draft {
        text,
        ..Draft::default()
    };
    tx.instant();
    tx.focus_when_shown(key(&spot), false);
    s.composer.drafts.insert(spot.clone(), draft);
    s.composer.editing = Some(spot);
}

/// Whether the box of [`edit_view`] takes the place of a message's content now.
pub fn is_editing(s: &State, at: &messages::Spot, ts: Ts) -> bool {
    let editing = s.composer.editing.as_ref();
    editing.is_some_and(|spot| {
        spot.edit == Some(ts)
            && spot.channel == at.channel
            && spot.thread.is_some() == at.thread.is_some()
            && spot.split == at.split
    })
}

fn stop_edit(s: &mut State, tx: &mut Tx) {
    if let Some(spot) = s.composer.editing.take() {
        tx.instant();
        s.composer.drafts.remove(&spot);
        s.composer.complete.close();
        tx.focus(key(&Spot { edit: None, ..spot }), false);
    }
}

fn save_edit(s: &mut State, spot: &Spot, tx: &mut Tx) {
    let (Some(ts), Some(edit)) = (spot.edit, s.composer.text(spot)) else {
        return;
    };
    let content = written(s, edit);
    let before = s.store().message(&spot.channel, ts).cloned();
    let files = before
        .as_ref()
        .is_some_and(|message| !message.files.is_empty());
    if content.is_empty() && !files {
        return menus::confirm_delete(s, &spot.channel, ts);
    }
    stop_edit(s, tx);
    if before.is_some_and(|before| before.body == content) {
        return;
    }
    let text = body::to_mrkdwn(&content);
    let cmd = s
        .store_mut()
        .edit_message(&spot.channel, ts, text, Some(content));
    s.send(cmd);
}

/// Edits the user's newest message here.
fn edit_last(s: &mut State, spot: &Spot, tx: &mut Tx) -> bool {
    let last = last_own(s, spot, false).map(|message| message.ts);
    if let Some(ts) = last {
        edit(s, &spot.channel, ts, tx);
    }
    last.is_some()
}

/// Asks, then takes back what the user just sent and puts it in the box again.
fn unsend(s: &mut State, spot: &Spot, tx: &mut Tx) -> bool {
    if s.composer.unsend.as_ref() != Some(spot) {
        return false;
    }
    let Some(message) = last_own(s, spot, true).filter(|message| message.files.is_empty()) else {
        return false;
    };
    let Some(id) = message.client_msg_id.clone() else {
        return false;
    };
    let place = spot.clone();
    let run: overlay::Run = Rc::new(move |s, tx| {
        s.composer.unsend = None;
        let Some(message) = s.store().sent_by_id(&place.channel, place.thread, &id) else {
            return;
        };
        let text = filled(s, &message.body);
        s.composer.drafts.entry(place.clone()).or_default().text = text;
        match message.delivery {
            // Slack knows the message's timestamp only once it answers, so the delete waits for
            // that answer.
            Delivery::Sending => {
                s.composer.unsending.insert(id.clone());
            }
            // It never reached anybody, and the text is already back in the box.
            Delivery::Failed => {
                s.store_mut()
                    .forget_pending(&place.channel, place.thread, &id);
            }
            Delivery::Sent => {
                crate::messages::unsent(s, &place.channel, message.ts, tx.clock(), tx);
                s.send(Cmd::Delete {
                    channel: place.channel.clone(),
                    ts: message.ts,
                });
            }
        }
        tx.focus(key(&place), false);
    });
    let asks = s
        .store()
        .pref_on("should_show_unsend_message_confirmation", true);
    if !asks {
        run(s, tx);
        return true;
    }
    let ask = Confirm {
        title: "Unsend message".into(),
        text: "After sending a message, you have a few moments to cancel it. This will delete your original message and drop it back in the composer for you.".into(),
        ok: "Unsend".into(),
        danger: true,
        run,
    };
    let never = Never {
        label: "Don’t show me this again",
        cancel: "Cancel",
        pref: "should_show_unsend_message_confirmation",
        value: "false",
    };
    overlay::push(s, Overlay::Prompt(ask, never));
    true
}

/// The user's newest message here. With `sending`, also one that Slack has not confirmed yet.
fn last_own(s: &State, spot: &Spot, sending: bool) -> Option<Arc<Message>> {
    let store = s.store();
    let timeline = match spot.thread {
        Some(root) => store.thread(&spot.channel, root),
        None => store.timeline(&spot.channel),
    };
    let mut messages = timeline?.messages.iter().rev().take(200);
    let last = messages.find(|message| {
        message.user.as_ref() == Some(&store.me)
            && (message.delivery == ruck_slack::model::Delivery::Sent
                || sending && message.delivery == ruck_slack::model::Delivery::Sending)
            && !message.is_system()
            && !message.is_deleted()
            && !message.ephemeral
    });
    last.cloned()
}

/// An upload got further, ended or failed.
pub fn uploaded(s: &mut State, id: u64, progress: &Progress, tx: &mut Tx) {
    upload::progressed(s, id, progress, tx);
}

/// Runs what waits for a time. Returns whether something visible changed.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    sync::tick(s, now, tx);
    preview::tick(s, now) | complete::tick(s, now) | clip::tick(s, now, tx) | film::tick(s, now, tx)
}

// ---- typing ----

/// The text changed: formats it, suggests and tells others that the user types.
fn typed(s: &mut State, spot: &Spot, tx: &mut Tx) {
    s.composer.unsend = None;
    // Many Linux desktops send every character through an input method.
    let typed = [Some(InputCause::Typed), Some(InputCause::ImeCommit)];
    let emoticons = converts_emoticons(s);
    let markdown = s.plugins.flag("composer.markdown");
    let (plain, signs) = {
        let store = s.store();
        let plain = markup::is_on(s);
        (plain, !store.pref_on("disable_smart_symbols", false))
    };
    let pasted = !plain && tx.input_cause() == Some(InputCause::Paste);
    if pasted {
        rules::pasted(s.composer.text_mut(spot));
    }
    if typed.contains(&tx.input_cause()) {
        let known = |s: &State, name: &str| {
            ruck_slack::emoji::unicode(name).is_some() || s.store().custom_emoji(name).is_some()
        };
        let name = s.composer.text(spot).and_then(rules::shortcode);
        let emoji = name.filter(|(_, name)| known(s, name));
        let pill =
            emoji.and_then(|(range, name)| Some((range, draft::pill(s, &Inline::Emoji(name))?)));
        let edit = s.composer.text_mut(spot);
        match pill {
            Some((range, (id, label))) => {
                edit.break_history_group();
                edit.replace_with_pill(range, id, &label);
            }
            // The signs stay as the user writes them.
            None if plain => {}
            None => {
                rules::format(edit, markdown);
                if signs {
                    rules::symbols(edit);
                }
                if emoticons && edit.text[..edit.focus].ends_with([' ', '\n']) {
                    emoticon(s, spot);
                }
            }
        }
    }
    if !plain {
        rules::addresses(s.composer.text_mut(spot));
    }
    edited(s, spot, tx);
    if spot.is_new() && !s.composer.text_mut(spot).text.trim().is_empty() {
        notify(s, spot, tx.clock());
    }
}

fn converts_emoticons(s: &State) -> bool {
    let store = s.store();
    store.pref_on("convert_emoticons", true) && !store.prefs.plain_emoji && !markup::is_on(s)
}

/// Makes an emoji of the emoticon before the caret.
fn emoticon(s: &mut State, spot: &Spot) {
    let found = s.composer.text(spot).and_then(rules::emoticon);
    let Some((range, name)) = found else {
        return;
    };
    let Some((id, label)) = draft::pill(s, &Inline::Emoji(name.to_owned())) else {
        return;
    };
    let edit = s.composer.text_mut(spot);
    let after = edit.text[range.end..edit.focus].to_owned();
    edit.break_history_group();
    edit.undo_group(|edit| {
        edit.set_caret(range.end);
        edit.replace_with_pill(range, id, &label);
        if !after.is_empty() {
            edit.set_caret(edit.focus + after.len());
        }
    });
}

/// Call after each change to the text.
fn edited(s: &mut State, spot: &Spot, tx: &mut Tx) {
    sync::touch(s, spot, tx);
    preview::touch(s, spot, tx);
    changed(s, spot, tx);
}

/// Call after each move of the caret.
fn changed(s: &mut State, spot: &Spot, tx: &mut Tx) {
    if s.composer.last.as_ref() != Some(spot) {
        s.composer.last = Some(spot.clone());
    }
    complete::update(s, &complete::Field::Box(spot.clone()), tx);
}

fn notify(s: &mut State, spot: &Spot, now: f64) {
    let last = s.composer.typed.as_ref();
    if last.is_some_and(|(at, when)| at == spot && now - when < TYPING_EVERY) {
        return;
    }
    // A command is not a message that others wait for.
    if s.composer.text_mut(spot).text.starts_with('/') {
        return;
    }
    s.composer.typed = Some((spot.clone(), now));
    if s.plugins.allow_typing(&spot.open()) {
        s.send(Cmd::Typing {
            channel: spot.channel.clone(),
            thread: spot.thread,
        });
    }
}

fn toggle(s: &mut State, spot: &Spot, format: Format, tx: &mut Tx) {
    let edit = s.composer.text_mut(spot);
    match format {
        Format::Mark(mark) => edit.toggle_mark(mark),
        Format::Line(line) => edit.toggle_block(line),
        Format::Rule => {
            rules::divider(edit);
            edited(s, spot, tx);
        }
        Format::Link => return link::open(s, spot, tx),
    }
    tx.focus(key(spot), false);
}

#[derive(Clone)]
enum Format {
    Mark(Mark),
    Line(Line),
    /// A line across the message.
    Rule,
    Link,
}

/// Slack's formatting shortcuts.
fn shortcut(event: &KeyEvent) -> Option<Format> {
    let Key::Command(typed) = event.key else {
        return None;
    };
    let mods = &event.mods;
    Some(match (typed.to_ascii_lowercase(), mods.shift, mods.alt) {
        ('b', false, false) => Format::Mark(Mark::Bold),
        ('i', false, false) => Format::Mark(Mark::Italic),
        ('u', false, false) => Format::Mark(Mark::Underline),
        ('x', true, false) => Format::Mark(Mark::Strike),
        ('c', true, false) => Format::Mark(Mark::Code),
        ('c', true, true) => Format::Line(Line::Code),
        ('u', true, false) => Format::Link,
        ('7' | '&', true, false) => Format::Line(Line::Numbered(0)),
        ('8' | '*', true, false) => Format::Line(Line::Bullet(0)),
        ('9' | '(', true, false) => Format::Line(Line::Quote),
        _ => return None,
    })
}

/// What the Up key does here: 1 goes to the messages, 2 does so only from an empty box, and 3 edits
/// the last message. Slack keeps what the user picked on the device and never sends it. Until the
/// user picks, an older setting of the account decides.
pub fn up_key(store: &Store) -> i64 {
    let picked = match store.pref("composer_up_arrow_shortcut") {
        serde_json::Value::String(text) => text.parse().ok(),
        number => number.as_i64(),
    };
    let to_list = store.pref_on("up_to_browse_kb_shortcut", false);
    picked.unwrap_or(if to_list { 1 } else { 3 })
}

fn on_key(s: &mut State, spot: &Spot, event: &KeyEvent, tx: &mut Tx) -> bool {
    if complete::on_key(s, &complete::Field::Box(spot.clone()), event, tx) {
        return true;
    }
    let mods = &event.mods;
    let command = mods.cmd || mods.ctrl;
    if event.key == Key::Enter && command && mods.shift && spot.is_new() {
        snippet::open(s, spot, tx);
        return true;
    }
    if let Some(format) = shortcut(event) {
        toggle(s, spot, format, tx);
        return true;
    }
    let (new_line, code_lines, up_does) = {
        let store = s.store();
        (
            store.pref_on("msg_input_send_btn", false),
            store.pref_on("enter_is_special_in_tbt", false),
            up_key(&store),
        )
    };
    let on_page = spot.note && s.composer.note_end.is_some();
    let edit = s.composer.text_mut(spot);
    // Whether Return writes a line here. Shift with it then does the other thing.
    let in_code = in_code_block(edit) && (code_lines || spot.edit.is_some());
    let writes = !command && (new_line || spot.note || in_code != mods.shift);
    let up_edits = !matches!(up_does, 1 | 2);
    match &event.key {
        Key::Up
            if !up_edits
                && !mods.shift
                && !command
                && spot.is_new()
                && (edit.text.is_empty() || up_does == 1 && edit.range() == (0, 0)) =>
        {
            messages::pick_last(s, &spot.channel, spot.thread, tx)
        }
        Key::Enter if writes => {
            // The editor's own Return continues a list or a quote.
            let plain = KeyEvent {
                key: Key::Enter,
                mods: rune::Mods::NONE,
            };
            edit.key(&plain, None);
            edited(s, spot, tx);
            true
        }
        Key::Enter if !mods.alt && !spot.note => {
            submit(s, spot, tx);
            true
        }
        Key::Enter
            if command
                && !mods.alt
                && !mods.shift
                && matches!(s.overlay, Some(Overlay::Forward)) =>
        {
            forward::send(s, tx);
            true
        }
        Key::Up
            if !mods.shift && spot.is_new() && edit.text.is_empty() && (command || up_edits) =>
        {
            edit_last(s, spot, tx)
        }
        Key::Escape if on_page => {
            crate::later::stop_writing(s, tx);
            true
        }
        Key::Escape if spot.edit.is_some() => {
            stop_edit(s, tx);
            true
        }
        // It does the same as elsewhere, but the box keeps the keyboard.
        Key::Escape => {
            crate::keys::unhandled(s, event, tx);
            true
        }
        // The first line of a list or quote goes back to plain text.
        Key::Backspace
            if edit.active_block() != Line::Paragraph && edit.text.is_empty() && !command =>
        {
            edit.set_block(Line::Paragraph);
            true
        }
        Key::Command('z') if !mods.shift && spot.is_new() && edit.text.is_empty() => {
            unsend(s, spot, tx)
        }
        Key::Command('o') if !mods.shift && !spot.note => {
            upload::pick(spot.clone(), tx);
            true
        }
        _ => false,
    }
}

fn in_code_block(edit: &TextEdit) -> bool {
    edit.active_block() == Line::Code
}

fn on_paste(s: &mut State, spot: &Spot, content: &rune::ClipboardContent, tx: &mut Tx) -> bool {
    if spot.is_new() {
        if !content.files().is_empty() {
            attach_paths(s, spot, content.files(), tx);
            return true;
        }
        if let Some(image) = content.image()
            && content.text().trim().is_empty()
        {
            upload::attach_picture(s, spot, image.png(), tx);
            return true;
        }
    }
    // An address that lands on selected text makes that text a link.
    let edit = s.composer.text_mut(spot);
    let address = content.text().trim();
    if body::address_end(address) == Some(address.len())
        && edit.anchor != edit.focus
        && !in_code(edit)
        && !edit.selected().contains('\n')
    {
        let url = body::address_url(address);
        let (_, end) = edit.range();
        edit.break_history_group();
        edit.set_link(Some(&url));
        edit.set_caret(end);
        edit.remove_mark(&Mark::Link(url));
        edited(s, spot, tx);
        return true;
    }
    if !in_code(edit) && !markup::is_on(s) {
        return paste_message(s, spot, address, tx);
    }
    false
}

/// Puts a link to a message in as who wrote it and where. The address shows until that is loaded.
fn paste_message(s: &mut State, spot: &Spot, url: &str, tx: &mut Tx) -> bool {
    let Some(link) = routes::own_message(s, url, Style::default()) else {
        return false;
    };
    if let Some((id, label)) = draft::pill(s, &link) {
        s.composer.text_mut(spot).insert_pill(id, &label);
        edited(s, spot, tx);
        return true;
    }
    let Inline::Message { channel, ts, .. } = &link else {
        return false;
    };
    let (spot, url, places) = (spot.clone(), url.to_owned(), [(channel.clone(), *ts)]);
    cards::fetch(s, &places.clone(), move |s, mut found, tx| {
        let [place] = places;
        let message = found.remove(&place);
        s.store_mut().keep_linked(std::iter::once((place, message)));
        let Some((id, label)) = draft::pill(s, &link) else {
            return;
        };
        let edit = s.composer.text_mut(&spot);
        let Some(at) = edit.text.find(&url) else {
            return;
        };
        // The caret stays with the words that the user wrote in the meantime.
        let (end, caret) = (at + url.len(), edit.focus);
        if edit.text[end..].starts_with(|c: char| !c.is_whitespace()) {
            return;
        }
        edit.undo_group(|edit| {
            edit.replace_with_pill(at..end, id, &label);
            match caret {
                _ if caret >= end => edit.set_caret(caret - url.len() + label.len()),
                _ if caret <= at => edit.set_caret(caret),
                _ => {}
            }
        });
        edited(s, &spot, tx);
    });
    false
}

// ---- sending ----

/// Applies the plugins' link rules to every link, and finds the links to messages.
fn clean(s: &State, mut content: Body) -> Body {
    let rules = s.plugins.link_rules();
    let visit = |items: &mut Vec<Inline>| {
        for item in items {
            let Inline::Link { url, label, style } = item else {
                continue;
            };
            if !rules.is_empty() {
                *url = ruck_plugins::rules::clean_link(url, &rules).into_owned();
            }
            if label.is_none()
                && let Some(link) = routes::own_message(s, url, *style)
            {
                *item = link;
            }
        }
    };
    for block in &mut content {
        match block {
            Block::Text(items) | Block::Quote(items) | Block::Heading { items, .. } => visit(items),
            Block::List { items, .. } => items.iter_mut().for_each(visit),
            _ => {}
        }
    }
    content
}

/// What the user wrote, ready to send.
fn written(s: &State, edit: &TextEdit) -> Body {
    clean(s, read(s, edit))
}

/// What is in a box.
fn read(s: &State, edit: &TextEdit) -> Body {
    let content = draft::read(edit);
    if markup::is_on(s) {
        return markup::read(&content);
    }
    content
}

/// A box with this content.
fn filled(s: &State, content: &[Block]) -> TextEdit {
    if markup::is_on(s) {
        return draft::fill(s, &markup::show(content));
    }
    draft::fill(s, content)
}

fn submit(s: &mut State, spot: &Spot, tx: &mut Tx) {
    s.composer.complete.close();
    if s.link.offline {
        let when = "You’ll be able to send messages as soon as you’re back online.";
        return overlay::offline_toast(s, when.into(), tx);
    }
    if spot.edit.is_some() {
        return save_edit(s, spot, tx);
    }
    if converts_emoticons(s) {
        emoticon(s, spot);
    }
    let Some(draft) = s.composer.drafts.get(spot) else {
        return;
    };
    let content = written(s, &draft.text);
    if content.is_empty() && !draft.carries() {
        return;
    }
    if let Some((name, rest)) = command(&draft.text.text, &content)
        && !draft.carries()
    {
        return run(s, spot, name, rest, tx);
    }
    send(s, spot, content, tx);
}

/// The slash command that the text is, and what follows it.
fn command(typed: &str, content: &Body) -> Option<(String, Body)> {
    let word = typed.strip_prefix('/')?.split_whitespace().next()?;
    // `/usr/bin` is a path, and `//` a comment.
    let valid = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_');
    if !word.chars().all(valid) {
        return None;
    }
    let mut rest = content.clone();
    let Some(Block::Text(line)) = rest.first_mut() else {
        return None;
    };
    let Some(Inline::Text(text, _)) = line.first_mut() else {
        return None;
    };
    *text = text
        .strip_prefix('/')?
        .strip_prefix(word)?
        .trim_start()
        .to_owned();
    if text.is_empty() {
        line.remove(0);
    }
    if line.is_empty() {
        rest.remove(0);
    }
    Some((format!("/{word}"), rest))
}

fn run(s: &mut State, spot: &Spot, name: String, rest: Body, tx: &mut Tx) {
    let known = {
        let store = s.store();
        // Slack answers for itself until the list is here.
        store.commands.is_empty()
            || actions::is_known(s, &name)
            || store.commands.iter().any(|command| command.name == name)
    };
    match name.as_str() {
        "/me" if spot.thread.is_none() && !rest.is_empty() => {}
        _ if known => {}
        _ => {
            let (spot, unknown) = (spot.clone(), name.clone());
            let run = Rc::new(move |s: &mut State, tx: &mut Tx| {
                let content = s.composer.text(&spot).map(|edit| read(s, edit));
                send(s, &spot, content.unwrap_or_default(), tx);
            });
            return overlay::confirm(
                s,
                Confirm {
                    title: "Send this as a message?".into(),
                    text: format!("{unknown} is not a command. Slack can send it as text."),
                    ok: "Send message".into(),
                    danger: false,
                    run,
                },
            );
        }
    }
    let more = Outgoing {
        command: true,
        ..Outgoing::default()
    };
    let typed = format!("{name} {}", body::to_mrkdwn(&rest));
    if s.plugins.before_send(&spot.open(), more, &typed) == Outcome::Cancel {
        return;
    }
    clear(s, spot);
    if actions::run_command(s, spot, &name, &rest, tx) {
        return;
    }
    let token = blocks::command_token(s, tx);
    s.send(Cmd::Run {
        channel: spot.channel.clone(),
        thread: spot.thread,
        name,
        content: rest,
        token,
    });
}

/// Keeps the message in Slack, which sends it at a time in Unix seconds.
pub(crate) fn schedule(s: &mut State, spot: &Spot, at: i64, tx: &mut Tx) {
    let Some(draft) = s.composer.drafts.get(spot) else {
        return;
    };
    let content = written(s, &draft.text);
    let text = body::to_mrkdwn(&content);
    let more = Outgoing {
        scheduled: true,
        ..draft.outgoing()
    };
    match s.plugins.before_send(&spot.open(), more, &text) {
        Outcome::Send(sent) => {
            let content = if sent == text {
                content
            } else {
                body::mrkdwn(&sent)
            };
            let planned = ruck_slack::model::Draft {
                channel: spot.channel.clone(),
                thread: spot.thread,
                broadcast: draft.broadcast,
                body: content,
                at,
                extras: draft.extras.clone(),
                ..Default::default()
            };
            plan(s, spot, planned);
        }
        Outcome::Taken => clear(s, spot),
        Outcome::Cancel | Outcome::Ask { .. } => {}
    }
    tx.focus(key(spot), false);
}

/// Gives Slack the message of a box for later. The files that are new must be there before it.
fn plan(s: &mut State, spot: &Spot, mut planned: ruck_slack::model::Draft) {
    let mut draft = s.composer.drafts.remove(spot).unwrap_or_default();
    sync::finished(s, spot, &mut draft);
    s.composer.typed = None;
    if draft.files.is_empty() {
        return s.send(Cmd::SaveDraft(Box::new(planned)));
    }
    let files = draft.files.iter().map(Attached::parts).collect();
    let spot = spot.clone();
    upload::store_files(s, files, move |s, stored, tx| match stored {
        Ok(ids) => {
            let ids = ids.into_iter().map(|id| (id, String::new()));
            planned.extras.files.splice(0..0, ids);
            s.send(Cmd::SaveDraft(Box::new(planned)));
        }
        Err(error) => {
            s.toast(format!("Could not schedule the message. {error}"), tx);
            // It goes back into the box, if the user wrote nothing new there.
            let now = s.composer.drafts.get(&spot);
            if now.is_none_or(|now| now.text.text.is_empty() && !now.carries()) {
                s.composer.drafts.insert(spot, draft);
            }
        }
    });
}

fn clear(s: &mut State, spot: &Spot) {
    let mut draft = s.composer.drafts.remove(spot).unwrap_or_default();
    sync::finished(s, spot, &mut draft);
    s.composer.typed = None;
}

/// Sends what waited on the page of drafts.
pub fn send_draft(s: &mut State, draft: &ruck_slack::model::Draft, tx: &mut Tx) {
    let spot = Spot::new(s, &draft.channel, draft.thread);
    let written = body::to_mrkdwn(&draft.body);
    let more = Outgoing {
        files: draft.extras.files.len(),
        broadcast: draft.broadcast,
        ..Outgoing::default()
    };
    let (text, content) = match s.plugins.before_send(&spot.open(), more, &written) {
        Outcome::Cancel | Outcome::Taken => return,
        Outcome::Send(text) if text != written => (text, None),
        Outcome::Send(_) | Outcome::Ask { .. } => (written, Some(draft.body.clone())),
    };
    tx.instant();
    let draft = Draft {
        broadcast: draft.broadcast,
        extras: draft.extras.clone(),
        ..Draft::default()
    };
    upload::send_message(s, &spot, text, content, draft);
}

/// Gives the plugins their say, then sends.
fn send(s: &mut State, spot: &Spot, content: Body, tx: &mut Tx) {
    let content = draft::with_emoji(s, content);
    let written = body::to_mrkdwn(&content);
    let more = s.composer.drafts.get(spot).map(Draft::outgoing);
    match s
        .plugins
        .before_send(&spot.open(), more.unwrap_or_default(), &written)
    {
        Outcome::Cancel => {}
        Outcome::Taken => clear(s, spot),
        Outcome::Send(text) => {
            let content = (text == written).then_some(content);
            ask_first(s, spot, text, content, tx);
        }
        Outcome::Ask { title, text, ok } => {
            let spot = spot.clone();
            let run = Rc::new(move |s: &mut State, tx: &mut Tx| {
                ask_first(s, &spot, written.clone(), Some(content.clone()), tx);
            });
            overlay::confirm(
                s,
                Confirm {
                    title,
                    text,
                    ok,
                    danger: false,
                    run,
                },
            );
        }
    }
}

/// Asks what the user wants to know before pictures and files go out.
fn ask_first(s: &mut State, spot: &Spot, text: String, content: Option<Body>, tx: &mut Tx) {
    let draft = s.composer.drafts.get(spot);
    let has_files = draft.is_some_and(Draft::has_files);
    let files = draft.map_or(&[][..], |draft| &draft.files);
    let bare = |file: &&Attached| file.is_picture() && file.description.is_empty();
    let bare = files.iter().filter(bare).count();
    let (reminds, warns) = {
        let store = s.store();
        let outside = store
            .channel(&spot.channel)
            .is_some_and(|one| one.is_external);
        let warns = !store.pref_on("hide_sc_files_sharing_speed_bump", false);
        (
            bare > 0 && store.pref_on("a11y_show_alt_text_reminders", false),
            outside && warns && has_files,
        )
    };
    let place = spot.clone();
    let go: overlay::Run =
        Rc::new(move |s, tx| deliver(s, &place, text.clone(), content.clone(), tx));
    let external = move |s: &mut State, go: overlay::Run| {
        let ask = Confirm {
            title: "Share outside your organization?".into(),
            text: "People from other organizations are in this conversation. They can see and download what you share.".into(),
            ok: "Send".into(),
            danger: false,
            run: go,
        };
        let never = Never {
            label: "Don’t show this again",
            cancel: "Cancel",
            pref: "hide_sc_files_sharing_speed_bump",
            value: "true",
        };
        overlay::push(s, Overlay::Prompt(ask, never));
    };
    if !reminds {
        return if warns { external(s, go) } else { go(s, tx) };
    }
    let what = if bare == 1 {
        "picture has"
    } else {
        "pictures have"
    };
    let ask = Confirm {
        title: "Add image descriptions?".into(),
        text: format!(
            "{bare} {what} no description (alt text). People who cannot see a picture need one. Click a picture to add it."
        ),
        ok: "Send Anyway".into(),
        danger: false,
        run: Rc::new(move |s, tx| {
            if warns {
                external(s, go.clone())
            } else {
                go(s, tx)
            }
        }),
    };
    overlay::push(s, Overlay::Ask(ask, "Go Back".into()));
}

fn deliver(s: &mut State, spot: &Spot, text: String, content: Option<Body>, tx: &mut Tx) {
    let mut draft = s.composer.drafts.remove(spot).unwrap_or_default();
    sync::finished(s, spot, &mut draft);
    s.composer.typed = None;
    s.composer.unsend = Some(spot.clone());
    tx.instant();
    upload::send_message(s, spot, text, content, draft);
    tx.focus(key(spot), false);
}

// ---- view ----

/// The message box of a conversation, or of a thread in it.
pub fn view(s: &State, channel: &Id, thread: Option<Ts>, cx: &mut Cx<State>) -> El {
    let outer = col()
        .key(if thread.is_some() {
            "reply-area"
        } else {
            "write-area"
        })
        .w_full()
        .px(if thread.is_some() { 16.0 } else { 20.0 });
    let known = s.store().channel(channel).cloned();
    let Some(known) = known else { return outer };
    if let Some(note) = closed(s, &known, thread) {
        return outer.pb(20.0).child(note);
    }
    let spot = Spot::new(s, channel, thread);
    if let Some(other) = s.plugins.composer_replace::<State>(&spot.open()) {
        return outer.pb(20.0).child(other);
    }
    let mut area = outer.gap(8.0);
    if thread.is_none() {
        area = area.children(sections::offer(s, channel));
    }
    if s.plugins.draws(Hook::ComposerBanner) {
        let content = s.composer.text(&spot).map(|edit| read(s, edit));
        let text = body::to_mrkdwn(&content.unwrap_or_default());
        let banners = s.plugins.composer_banner::<State>(&spot.open(), &text);
        area = area.children(
            banners
                .into_iter()
                .map(|banner| col().w_full().pb(8.0).child(banner)),
        );
    }
    area.children(upload::progress_view(s, &spot))
        .children(scheduled_note(s, &spot))
        .children(outside_note(s, channel))
        // Slack lets the box take half of the window.
        .child(message_box(
            s,
            &spot,
            &known,
            (cx.window_height() * 0.5).max(120.0),
        ))
        .child(status_line(s, &spot))
        .gap(0.0)
}

/// The strip over the box while people without an account are in the huddle here.
fn outside_note(s: &State, channel: &Id) -> Option<El> {
    let count = {
        let store = s.store();
        let huddle = store.huddle(channel)?;
        let outside = |user: &&Id| store.user(user).is_some_and(|user| user.is_outsider);
        huddle.people.iter().filter(outside).count()
    };
    let who = match count {
        0 => return None,
        1 => "1 person here isn’t".to_owned(),
        _ => format!("{count} people here aren’t"),
    };
    let help = "https://slack.com/help/articles/57307932204819";
    let line = format!(
        "{who} in your workspace. Remember to not share any private information. [Learn more]({help})"
    );
    Some(
        row()
            .key("outside-note")
            .role("note")
            .w_full()
            // It ends under the round corners of the box.
            .mb(-8.0)
            .px(12.0)
            .pt(12.0)
            .pb(20.0)
            .gap(12.0)
            .items_start()
            .radius(8.0)
            .fill(theme::warning_wash())
            .child(Icon::Outsider.el(18.0, theme::muted()))
            .child(
                settings::styled(&line, theme::body(), theme::LABEL)
                    .grow(1.0)
                    .shrink(),
            ),
    )
}

/// The strip over the box that says when Slack sends what waits here.
fn scheduled_note(s: &State, spot: &Spot) -> Option<El> {
    let (count, at) = {
        let store = s.store();
        let waiting = store.drafts.iter().filter(|draft| {
            draft.at > 0 && draft.channel == spot.channel && draft.thread == spot.thread
        });
        let times: Vec<i64> = waiting.map(|draft| draft.at).collect();
        (times.len(), times.into_iter().min()?)
    };
    let line = if count > 1 {
        format!("You have {count} scheduled messages.")
    } else {
        format!("Your message will be sent {}.", times::on(s, at))
    };
    let link = text("See all scheduled messages")
        .key(format!("{}-scheduled", key(spot)))
        .role("link")
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .font(theme::LABEL_BOLD)
        .color(theme::link())
        .on_press(crate::drafts::open_scheduled);
    Some(
        row()
            .w_full()
            // It ends under the round corners of the box.
            .h(50.0)
            .mb(-8.0)
            .pb(8.0)
            .px(12.0)
            .gap(12.0)
            .center_y()
            .radius(8.0)
            .fill(theme::raised())
            .child(Icon::Schedule.el(18.0, theme::muted()))
            .child(
                row()
                    .shrink()
                    .gap(4.0)
                    .child(text(line).font(theme::LABEL).color(theme::body()))
                    .child(link),
            ),
    )
}

/// The box that takes the place of a message's content while the user edits it.
pub fn edit_view(s: &State) -> El {
    let Some(spot) = &s.composer.editing else {
        return el();
    };
    let known = s.store().channel(&spot.channel).cloned();
    let known = known.unwrap_or_default();
    col()
        .w_full()
        .pb(8.0)
        .child(message_box(s, spot, &known, TALLEST_EDIT))
}

/// What shows in place of the box where the user cannot write.
fn closed(s: &State, channel: &Channel, thread: Option<Ts>) -> Option<El> {
    let name = format!("#{}", s.channel_name(&channel.id));
    let note = |line: String| {
        row()
            .w_full()
            .min_h(56.0)
            .px(16.0)
            .py(12.0)
            .gap(12.0)
            .center()
            .radius(8.0)
            .fill(theme::raised())
            .child(
                text(line)
                    .font(theme::BODY)
                    .color(theme::text())
                    .shrink()
                    .wrap(),
            )
    };
    if channel.is_archived {
        return Some(note(format!("{name} is archived. Nobody can write here.")));
    }
    if !channel.is_member && !channel.is_dm() {
        let id = channel.id.clone();
        return Some(
            note(format!("You are looking at {name}")).child(
                ui::button("join", "Join channel", ui::Look::Primary)
                    .on_press(move |s: &mut State, _: &mut Tx| sections::join(s, &id)),
            ),
        );
    }
    let locked = |root| {
        let store = s.store();
        store.message(&channel.id, root).is_some_and(|it| it.locked)
    };
    if thread.is_some_and(locked) {
        let line = "Replies and reactions have been turned off for this thread.";
        return Some(note(line.to_owned()));
    }
    if channel.is_read_only {
        return Some(note(format!("Only some people can write in {name}.")));
    }
    if channel.is_thread_only && thread.is_none() {
        return Some(note(format!(
            "Only some people can start a conversation in {name}. You can reply in threads."
        )));
    }
    None
}

fn placeholder(s: &State, spot: &Spot, channel: &Channel) -> String {
    if spot.thread.is_some() {
        return "Reply to thread…".to_owned();
    }
    let name = s.channel_name(&channel.id);
    if channel.is_dm() {
        if channel.user.as_ref() == Some(&s.store().me) {
            return "Jot something down".to_owned();
        }
        format!("Message {name}")
    } else {
        format!("Message #{name}")
    }
}

/// The placeholder inside the box. The lock of a private channel is a picture over it.
fn hint(s: &State, spot: &Spot, channel: &Channel) -> String {
    let words = placeholder(s, spot, channel);
    if has_lock(spot, channel) {
        // The spaces are as wide as the lock.
        words.replacen(" #", " \u{2003}\u{2009}", 1)
    } else {
        words
    }
}

fn has_lock(spot: &Spot, channel: &Channel) -> bool {
    spot.thread.is_none()
        && spot.edit.is_none()
        && !spot.note
        && channel.kind == ruck_slack::model::ChannelKind::Private
}

fn message_box(s: &State, spot: &Spot, channel: &Channel, tallest: f32) -> El {
    let draft = s.composer.drafts.get(spot);
    let edit = draft.map_or(&s.composer.blank, |draft| &draft.text);
    let mut surface = col()
        .key(box_key(spot))
        .w_full()
        .radius(if spot.edit.is_some() { 4.0 } else { 8.0 })
        .fill(theme::raised())
        .border(1.0, theme::box_edge())
        .focus_ring_for(key(spot), 1.0, -1.0, theme::input_edge())
        .focus_ring_always();
    if shows_format(s) {
        surface = surface.child(toolbar(s, spot, edit));
    }
    let field = field(s, spot, channel, edit, tallest);
    // A plugin can put the buttons beside the text.
    let slim = spot.is_new() && s.plugins.flag("composer.slim");
    let mut buttons = Some(footer(s, spot, draft, slim));
    surface = surface.child(if slim {
        let field = el().w(0.0).grow(1.0).child(field);
        row()
            .key("slim")
            .w_full()
            .items_end()
            .child(field)
            .children(buttons.take())
    } else {
        field
    });
    if let Some(draft) = draft.filter(|draft| draft.carries()) {
        surface = surface.child(upload::files_view(s, spot, draft));
    }
    surface = surface.children(preview::view(s, spot));
    if spot.thread.is_some()
        && spot.edit.is_none()
        && !channel.is_hidden
        && broadcast_place(s) == "checkbox"
    {
        surface = surface.child(broadcast(
            s,
            spot,
            draft.is_some_and(|draft| draft.broadcast),
        ));
    }
    surface.children(buttons)
}

/// Where the choice to send a reply to the channel too is. Plugins can move or hide it.
fn broadcast_place(s: &State) -> String {
    let answer = s.plugins.setting("composer.broadcast");
    let answer = answer.and_then(|answer| answer.as_str().map(str::to_owned));
    answer.unwrap_or_else(|| "checkbox".to_owned())
}

/// Slack's name for the setting that shows the formatting buttons. It is off for a new user.
const FORMAT_PREF: &str = "msg_input_sticky_composer";

fn shows_format(s: &State) -> bool {
    let store = s.store();
    store.pref_on(FORMAT_PREF, false) && !markup::is_on(s)
}

/// Shows or hides the formatting buttons. Slack keeps the choice.
fn toggle_format(s: &mut State, _: &mut Tx) {
    let on = shows_format(s);
    let cmd = s.store_mut().set_pref(FORMAT_PREF, !on);
    s.send(cmd);
}

/// A field for text with the formats, mentions and emoji of a message. Add `on_edit` to it.
pub fn rich_input(s: &State, edit: &TextEdit) -> El {
    let me = s.store().me.to_string();
    let pictures: FxHashMap<String, rune::InlineImage> = edit
        .pills()
        .filter_map(|(_, id)| {
            let name = id.strip_prefix(':')?.trim_end_matches(':');
            Some((id.to_owned(), picture(s, name)?))
        })
        .collect();
    let mut input = text_input(edit, theme::BODY);
    // Each setter here lays out the styles of the whole draft again. A field without its text
    // only keeps the setting, and the last setter then does that work once for all of them.
    let mut words = input.text.take();
    if let Some(words) = &mut words {
        words.color = theme::body();
    }
    input = input
        .rich_style(RichStyle {
            code_fg: Some(theme::code()),
            code_bg: theme::surface(),
            code_block_bg: theme::surface(),
            link: theme::link(),
            quote_bar: theme::edge(),
            marker: Some(theme::body()),
        })
        .code_block_style(CodeBlockStyle::default().padding(8.0, 8.0).spacing(4.0));
    if !pictures.is_empty() {
        input = input.pill_inline_image(move |id| pictures.get(id).cloned());
    }
    input.text = words;
    input
        .pill_style(move |id| pill_style(id, &me))
        .no_focus_ring()
        .caret(theme::text(), theme::selection())
        .return_inserts_newline(true)
}

/// Whether both cards show this box. They then share its text and its caret.
fn is_in_both(s: &State, spot: &Spot) -> bool {
    match (s.split.last(), &s.pane) {
        (Some(Pane::Channel(id)), _) if spot.thread.is_none() => {
            *id == spot.channel && s.page == Page::Channel(id.clone())
        }
        (Some(split @ Pane::Thread { root, .. }), Some(pane)) => {
            split == pane && spot.thread == Some(*root)
        }
        _ => false,
    }
}

fn field(s: &State, spot: &Spot, channel: &Channel, edit: &TextEdit, tallest: f32) -> El {
    let (bound, typed_at) = (spot.clone(), spot.clone());
    let (moved_at, keyed, pasted) = (spot.clone(), spot.clone(), spot.clone());
    // Where both cards show this box, only the one that the user is in has the caret.
    let other = (edit.focused && spot.split != s.in_split).then(|| {
        let mut other = edit.clone();
        other.focused = false;
        other
    });
    let edit = other.as_ref().unwrap_or(edit);
    let input = rich_input(s, edit)
        .key(key(spot))
        .label(placeholder(s, spot, channel))
        .placeholder(
            if spot.edit.is_some() {
                "Edit message".to_owned()
            } else if spot.note {
                let hint = s.composer.note_hint;
                hint.unwrap_or("Add a message, if you’d like.").to_owned()
            } else {
                hint(s, spot, channel)
            },
            theme::faint(),
        )
        .w_full()
        .min_h(if spot.note && s.composer.note_hint.is_none() {
            76.0
        } else {
            39.5
        })
        .px(13.0)
        .pt(9.0)
        .pb(8.0)
        .on_input_change(move |s: &mut State, tx: &mut Tx| typed(s, &typed_at, tx))
        .on_input_selection(move |s: &mut State, tx: &mut Tx| changed(s, &moved_at, tx))
        .on_input_key(move |s: &mut State, event, tx: &mut Tx| on_key(s, &keyed, event, tx))
        .on_input_paste(move |s: &mut State, content, tx: &mut Tx| {
            on_paste(s, &pasted, content, tx)
        })
        .active_descendant(complete::chosen(s, spot).unwrap_or_default());
    let input = spelling::field(s, input, edit, move |s: &mut State| {
        // When the caret goes to the same box in the other card, this one must not take it
        // away again.
        let theirs = bound.split != s.in_split && is_in_both(s, &bound);
        (!theirs).then(|| s.composer.text_mut(&bound))
    });
    col()
        .key(format!("{}-scroll", key(spot)))
        .w_full()
        .max_h(tallest)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(input)
        .children((edit.text.is_empty() && has_lock(spot, channel)).then(|| {
            Icon::Lock
                .el(13.0, theme::faint())
                .pin(Some(75.0), Some(13.5), None, None)
                .inert()
        }))
}

/// The picture of a custom emoji, sized for a line of text.
pub fn picture(s: &State, name: &str) -> Option<rune::InlineImage> {
    if ruck_slack::emoji::unicode(name).is_some() {
        return None;
    }
    let url = s.store().custom_emoji(name).cloned()?;
    let image = s.pictures.emoji(&url)?;
    Some(rune::InlineImage::new(image.pixels().clone(), 22.0, 16.0, 6.0).label(format!(":{name}:")))
}

pub fn pill_style(id: &str, me: &str) -> PillStyle {
    if id.starts_with(':') {
        return PillStyle::new().bg(theme::CLEAR).pad_x(0.0).margin_x(0.0);
    }
    if id.starts_with('{') {
        return PillStyle::new()
            .bg(theme::link_wash())
            .fg(theme::link())
            .radius(3.0)
            .pad_x(4.0)
            .margin_x(0.0);
    }
    let loud = id.starts_with('!') || id.strip_prefix('@') == Some(me);
    let (fg, bg) = if loud {
        (theme::orange(), theme::mention_wash())
    } else {
        (theme::link(), theme::link_wash())
    };
    let style = PillStyle::new()
        .bg(bg)
        .fg(fg)
        .radius(3.0)
        .pad_x(2.0)
        .margin_x(0.0);
    if id.starts_with("http") {
        style.icon(&messages::body::MESSAGE)
    } else {
        style
    }
}

/// A button in the box: 28 points, with Slack's small radius.
pub fn tool(id: impl IntoMemoKey, label: &str, icon: Icon, on: bool) -> El {
    let button = face(id, label)
        .size(28.0, 28.0)
        .child(icon.el(18.0, if on { theme::text() } else { theme::muted() }));
    if on {
        button.fill(theme::surface()).checked(true)
    } else {
        button
    }
}

fn face(id: impl IntoMemoKey, label: &str) -> El {
    el().key(id)
        .role("button")
        .label(label)
        .help(label)
        .help_above()
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .center()
        .radius(4.0)
        .hover_fill(theme::hover())
        .press_fill(theme::press())
}

/// One button of the formatting row.
struct Tool {
    id: &'static str,
    label: &'static str,
    icon: Icon,
    keys: &'static [&'static str],
    format: Format,
}

const TOOLS: [&[Tool]; 3] = [
    &[
        Tool {
            id: "bold",
            label: "Bold",
            icon: Icon::Bold,
            keys: &["Ctrl", "B"],
            format: Format::Mark(Mark::Bold),
        },
        Tool {
            id: "italic",
            label: "Italic",
            icon: Icon::Italic,
            keys: &["Ctrl", "I"],
            format: Format::Mark(Mark::Italic),
        },
        Tool {
            id: "underline",
            label: "Underline",
            icon: Icon::Underline,
            keys: &["Ctrl", "U"],
            format: Format::Mark(Mark::Underline),
        },
        Tool {
            id: "strike",
            label: "Strikethrough",
            icon: Icon::Strike,
            keys: &["Ctrl", "Shift", "X"],
            format: Format::Mark(Mark::Strike),
        },
    ],
    &[
        Tool {
            id: "link",
            label: "Link",
            icon: Icon::Link,
            keys: &["Ctrl", "Shift", "U"],
            format: Format::Link,
        },
        Tool {
            id: "numbers",
            label: "Ordered list",
            icon: Icon::NumberList,
            keys: &["Ctrl", "Shift", "7"],
            format: Format::Line(Line::Numbered(0)),
        },
        Tool {
            id: "bullets",
            label: "Bulleted list",
            icon: Icon::BulletList,
            keys: &["Ctrl", "Shift", "8"],
            format: Format::Line(Line::Bullet(0)),
        },
    ],
    &[
        Tool {
            id: "quote",
            label: "Blockquote",
            icon: Icon::Quote,
            keys: &["Ctrl", "Shift", "9"],
            format: Format::Line(Line::Quote),
        },
        Tool {
            id: "code",
            label: "Code",
            icon: Icon::Code,
            keys: &["Ctrl", "Shift", "C"],
            format: Format::Mark(Mark::Code),
        },
        Tool {
            id: "code-block",
            label: "Code block",
            icon: Icon::CodeBlock,
            keys: &["Ctrl", "Alt", "Shift", "C"],
            format: Format::Line(Line::Code),
        },
        Tool {
            id: "divider",
            label: "Divider",
            icon: Icon::Divider,
            keys: &[],
            format: Format::Rule,
        },
    ],
];

fn toolbar(s: &State, spot: &Spot, edit: &TextEdit) -> El {
    let block = edit.active_block();
    let code = block == Line::Code;
    let button = |tool: &'static Tool| {
        let on = match &tool.format {
            Format::Mark(mark) => !code && edit.has_mark(mark),
            Format::Line(Line::Numbered(_)) => matches!(block, Line::Numbered(_)),
            Format::Line(Line::Bullet(_)) => matches!(block, Line::Bullet(_)),
            Format::Line(line) => block == *line,
            Format::Link => edit.active_link().is_some(),
            Format::Rule => false,
        };
        let spot = spot.clone();
        let mut face = self::tool(tool.id, tool.label, tool.icon, on)
            .on_press(move |s: &mut State, tx: &mut Tx| toggle(s, &spot, tool.format.clone(), tx));
        if !tool.keys.is_empty() {
            face = face.help_keys(tool.keys.iter().copied());
        }
        // A code block holds no other format.
        if code && tool.id != "code-block" {
            face = face.opacity(0.35);
        }
        face
    };
    let mut bar = row()
        .w_full()
        .h(38.0)
        .pt(5.0)
        .px(5.0)
        .gap(4.0)
        .center_y()
        .clip_rounded(0.0);
    for (at, group) in TOOLS.iter().enumerate() {
        if at > 0 {
            bar = bar.child(el().w(1.0).h(20.0).mx(3.0).fill(theme::border()));
        }
        bar = bar.children(group.iter().map(button));
        if at == 0 {
            bar = bar.child(headings(s, spot, block));
        }
    }
    bar
}

/// The button that opens the kinds of paragraph.
fn headings(s: &State, spot: &Spot, block: Line) -> El {
    let anchor = format!("{}-paragraph", key(spot));
    let icon = match block {
        Line::Heading(level) => Icon::Heading(level),
        _ => Icon::Paragraph,
    };
    let open = menus::is_open(s, &anchor);
    let (spot, at) = (spot.clone(), anchor.clone());
    let mut button = face(anchor, "Paragraph")
        .size(38.0, 28.0)
        .child(
            row()
                .center_y()
                .child(icon.el(18.0, theme::muted()))
                .child(Icon::Down.el(14.0, theme::muted())),
        )
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let now = s.composer.text(&spot).map(TextEdit::active_block);
            let kinds = [
                ("Paragraph", Icon::Paragraph, Line::Paragraph),
                ("Big heading", Icon::Heading(1), Line::Heading(1)),
                ("Medium heading", Icon::Heading(2), Line::Heading(2)),
                ("Small heading", Icon::Heading(3), Line::Heading(3)),
            ];
            let rows = kinds.map(|(label, icon, line)| {
                let spot = spot.clone();
                let on = now.unwrap_or_default() == line;
                Item::new(label, icon, move |s, tx| {
                    s.composer.text_mut(&spot).set_block(line);
                    edited(s, &spot, tx);
                    tx.focus(key(&spot), false);
                })
                .checked(on)
                .into()
            });
            menus::show(s, rows.into(), [0.0; 2], tx);
            menus::beside(s, at.clone(), Side::Top, Align::Start);
            menus::width(s, 250.0);
        });
    if open {
        button = button.fill(theme::surface());
    }
    button
}

fn broadcast_label(s: &State, spot: &Spot) -> String {
    let channel = s.store().channel(&spot.channel).cloned();
    match channel {
        Some(channel) if channel.is_dm() => "Also send as direct message".to_owned(),
        _ => format!("Also send to #{}", s.channel_name(&spot.channel)),
    }
}

fn broadcast(s: &State, spot: &Spot, on: bool) -> El {
    let label = broadcast_label(s, spot);
    let channel = s.store().channel(&spot.channel).cloned();
    let place = channel.filter(|channel| !channel.is_dm()).map(|channel| {
        let private = channel.kind == ruck_slack::model::ChannelKind::Private;
        let icon = if private {
            Icon::LockFilled
        } else {
            Icon::HashBold
        };
        let name = text(s.channel_name(&spot.channel).to_string());
        row()
            .gap(2.0)
            .center_y()
            .shrink()
            .child(icon.el(12.0, theme::muted()))
            .child(
                name.font(theme::SMALL_BOLD)
                    .color(theme::muted())
                    .shrink()
                    .truncate(),
            )
    });
    let words = if place.is_some() {
        "Also send to"
    } else {
        "Also send as direct message"
    };
    let spot = spot.clone();
    row()
        .key("broadcast")
        .role("checkbox")
        .label(label)
        .checked(on)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w_fit()
        .max_w_full()
        .h(24.0)
        .pt(5.0)
        .px(13.5)
        .center_y()
        .child(ui::check_mark(13.0, Some(on)))
        .child(
            text(words)
                .ml(12.0)
                .mr(5.0)
                .font(theme::SMALL)
                .color(theme::muted()),
        )
        .children(place)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let draft = s.composer.draft_mut(&spot);
            draft.broadcast = !draft.broadcast;
            sync::touch(s, &spot, tx);
        })
}

fn footer(s: &State, spot: &Spot, draft: Option<&Draft>, slim: bool) -> El {
    let hidden = s.plugins.setting("composer.hidden");
    let shows = |name: &str| {
        let mut hidden = hidden.iter().flat_map(ruck_plugins::rules::list);
        !hidden.any(|item| item.as_str() == Some(name))
    };
    let written = draft.is_some_and(|draft| !draft.text.text.trim().is_empty());
    let full = written || draft.is_some_and(Draft::carries);
    let ready = full && !s.link.offline;
    let mut line = row().h(41.0).px(7.0).pb(3.0).gap(4.0).center_y();
    line = if slim {
        line.h(39.5).pb(0.0)
    } else {
        line.w_full()
    };
    if clip::records(s, spot) {
        return line.children(clip::view(s));
    }
    let at = |name: &str| format!("{}-{name}", key(spot));
    if spot.is_new() {
        line = line.child(plus(s, spot).mr(-2.0));
    }
    let shown = shows_format(s);
    let label = if shown {
        "Hide formatting"
    } else {
        "Show formatting"
    };
    let color = if shown { theme::text() } else { theme::muted() };
    let format = face(at("format"), label)
        .size(28.0, 28.0)
        .child(Icon::Text.el(20.0, color))
        .children(shown.then(|| {
            el().pin(Some(4.0), None, Some(4.0), Some(3.5))
                .h(1.0)
                .fill(theme::text())
        }))
        .checked(shown)
        .on_press(toggle_format);
    let emoji = at("emoji");
    let (anchor, faced, named) = (emoji.clone(), spot.clone(), spot.clone());
    let emoji_open = emoji_picker::is_open(s, &emoji);
    let plain = markup::is_on(s);
    let emoji = tool(emoji, "Emoji", Icon::Smile, emoji_open).on_press(
        move |s: &mut State, tx: &mut Tx| {
            s.composer.last = Some(faced.clone());
            emoji_picker::open(s, emoji_picker::Target::Composer, anchor.clone(), tx);
        },
    );
    line = line
        .children((!plain && shows("formatting")).then_some(format))
        .children(shows("emoji").then_some(emoji));
    if spot.edit.is_none() && !(spot.note && s.composer.note_hint.is_some()) {
        let mention = tool(at("mention"), "Mention someone", Icon::Mention, false).on_press(
            move |s: &mut State, tx: &mut Tx| {
                let edit = s.composer.text_mut(&named);
                let before = edit.text[..edit.range().0].chars().next_back();
                let space = before.is_some_and(|c| !c.is_whitespace());
                edit.insert(if space { " @" } else { "@" });
                edited(s, &named, tx);
                tx.focus(key(&named), false);
            },
        );
        line = line.children(shows("mention").then_some(mention));
    }
    if spot.note {
        let end = s.composer.note_end.map(|end| end(s));
        return line.child(rune::spacer()).children(end);
    }
    if spot.edit.is_none() {
        let slashed = spot.clone();
        let command = move |s: &mut State, tx: &mut Tx| {
            s.composer.text_mut(&slashed).insert("/");
            edited(s, &slashed, tx);
            tx.focus(key(&slashed), false);
        };
        let mut slash = tool(at("slash"), "Shortcuts", Icon::Slash, false);
        // A command must be the whole message.
        slash = if written {
            slash.opacity(0.3).disabled(true)
        } else {
            slash.on_press(command.clone())
        };
        let (spoken, seen) = (spot.clone(), spot.clone());
        let team = &s.store().team;
        let hears = huddle::has_microphone(s);
        let speaks = !team.no_audio_clips && shows("audio") && hears;
        let films = !team.no_video_clips && shows("audio") && hears && huddle::has_camera(s);
        // As in Slack, a menu holds what has no room.
        let narrow = is_narrow(s, spot);
        if narrow && (films || speaks || shows("slash")) {
            let (anchor, seen, spoken) = (at("more"), spot.clone(), spot.clone());
            let slash = shows("slash");
            let more = tool(anchor.clone(), "More actions", Icon::Dots, false);
            line = line.child(more.on_press(move |s: &mut State, tx: &mut Tx| {
                let mut rows: Vec<menus::Row> = Vec::new();
                if films {
                    let seen = seen.clone();
                    let film = move |s: &mut State, tx: &mut Tx| film::open(s, &seen, tx);
                    rows.push(Item::new("Record video clip", Icon::Video, film).into());
                }
                if speaks {
                    let spoken = spoken.clone();
                    let speak = move |s: &mut State, tx: &mut Tx| clip::start(s, &spoken, tx);
                    rows.push(Item::new("Record audio clip", Icon::Mic, speak).into());
                }
                if slash {
                    let item = Item::new("Shortcuts", Icon::Slash, command.clone());
                    rows.push(item.off(written).into());
                }
                menus::show(s, rows, [0.0; 2], tx);
                menus::beside(s, anchor.clone(), Side::Top, Align::Start);
            }));
        }
        let (films, speaks) = (films && !narrow, speaks && !narrow);
        let video = films.then(|| {
            tool(at("video"), "Record video clip", Icon::Video, false)
                .on_press(move |s: &mut State, tx: &mut Tx| film::open(s, &seen, tx))
        });
        let audio = speaks.then(|| {
            tool(at("audio"), "Record audio clip", Icon::Mic, false)
                .on_press(move |s: &mut State, tx: &mut Tx| clip::start(s, &spoken, tx))
        });
        let rule = || el().w(1.0).h(20.0).ml(2.0).mr(4.0).fill(theme::border());
        let records = video.is_some() || audio.is_some();
        line = line
            .children(records.then(rule))
            .children(video)
            .children(audio);
        if shows("slash") && !narrow {
            line = line.child(rule().ml(4.0)).child(slash);
        }
    }
    if spot.thread.is_some() && spot.edit.is_none() && broadcast_place(s) == "button" {
        let on = draft.is_some_and(|draft| draft.broadcast);
        let sent = spot.clone();
        let button = tool(
            at("broadcast"),
            &broadcast_label(s, spot),
            Icon::Megaphone,
            on,
        );
        line = line.child(button.on_press(move |s: &mut State, _: &mut Tx| {
            let draft = s.composer.draft_mut(&sent);
            draft.broadcast = !draft.broadcast;
        }));
    }
    line = line.children((!slim).then(spacer));
    if spot.edit.is_some() {
        let saved = spot.clone();
        return line
            .h(44.0)
            .gap(8.0)
            .child(ui::small_button("edit-cancel", "Cancel", ui::Look::Plain).on_press(stop_edit))
            .child(
                ui::small_button("edit-save", "Save", ui::Look::Primary)
                    .on_press(move |s: &mut State, tx: &mut Tx| save_edit(s, &saved, tx)),
            );
    }
    line.children(full.then(|| {
        let (anchor, spot) = (at("drafts"), spot.clone());
        let open = menus::is_open(s, &anchor);
        let button = face(anchor.clone(), "Manage drafts")
            .size(34.0, 28.0)
            .mr(4.0)
            .child(Icon::Edit.el(18.0, theme::muted()))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                sync::menu(s, &spot, anchor.clone(), tx);
            });
        if open {
            button.fill(theme::surface())
        } else {
            button
        }
    }))
    .child(send_buttons(spot, ready))
    .children(plugin_buttons(s, spot))
}

/// Whether the box has no room for each tool.
fn is_narrow(s: &State, spot: &Spot) -> bool {
    let place = messages::Spot {
        channel: spot.channel.clone(),
        thread: spot.thread,
        split: spot.split,
    };
    let width = place.width(s);
    // The width is 0 before the first frame.
    width > 0.0 && width < 420.0
}

/// What plugins add, after everything of Slack.
fn plugin_buttons(s: &State, spot: &Spot) -> Vec<El> {
    let target = spot.open();
    let entries = s
        .plugins
        .entries(Place::ComposerButton, Target::Open(&target));
    let button = |(index, entry): (usize, Entry)| {
        let icon = entry.icon.as_deref().and_then(Icon::named);
        let icon = icon.unwrap_or(Icon::Bolt);
        let (at, target) = (format!("{}-plugin-{index}", key(spot)), target.clone());
        tool(at.clone(), &entry.label, icon, entry.active).on_press(
            move |s: &mut State, tx: &mut Tx| {
                crate::plugin_ui::press(s, &at, &entry, Target::Open(&target), tx);
            },
        )
    };
    entries.into_iter().enumerate().map(button).collect()
}

/// The round button that adds something to the message.
fn plus(s: &State, spot: &Spot) -> El {
    let anchor = format!("{}-attach", key(spot));
    let open = menus::is_open(s, &anchor);
    let (spot, at) = (spot.clone(), anchor.clone());
    let icon = if open { Icon::Close } else { Icon::Plus };
    face(anchor, "Attach")
        .size(28.0, 28.0)
        .radius(14.0)
        .fill(if open {
            theme::surface_strong()
        } else {
            theme::surface()
        })
        .child(icon.el(20.0, theme::muted()))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let picked = spot.clone();
            let written = spot.clone();
            let mut rows = extras::rows(s, &spot, &at);
            rows.extend([
                Item::new("Text snippet", Icon::Snippet, move |s, tx| {
                    snippet::open(s, &written, tx);
                })
                .keys("Ctrl+Shift+Enter")
                .into(),
                Item::new("Upload from your computer", Icon::Laptop, move |_, tx| {
                    upload::pick(picked.clone(), tx);
                })
                .keys(crate::keys::name("O"))
                .into(),
            ]);
            let mut actions = blocks::action_rows(s, &None);
            if spot.thread.is_none() && !actions.is_empty() {
                actions.truncate(5);
                rows.push(menus::Row::Line);
                rows.push(menus::Row::Heading("Shortcuts".to_owned()));
                rows.extend(actions);
            }
            if spot.thread.is_none() {
                let workflows = crate::workflows::menu_rows(s);
                if !workflows.is_empty() {
                    rows.push(menus::Row::Line);
                    rows.push(menus::Row::Heading("Workflows".to_owned()));
                    rows.extend(workflows);
                }
            }
            menus::show(s, rows, [0.0; 2], tx);
            menus::beside(s, at.clone(), Side::Top, Align::Start);
            menus::shift(s, -24.0);
            menus::width(s, 360.0);
        })
}

/// The button that sends, and beside it the one that sends later.
fn send_buttons(spot: &Spot, ready: bool) -> El {
    let group = format!("{}-send-group", key(spot));
    let color = if ready {
        theme::on_color()
    } else {
        theme::text()
    };
    let part = |name: &str, label: &str, icon: Icon, width: f32| {
        let part = face(format!("{}-{name}", key(spot)), label)
            .size(width, 28.0)
            .child(icon.el(16.0, color));
        if ready {
            part.hover_fill(theme::SEND_HOVER)
        } else {
            part.disabled(true)
        }
    };
    let mut send = part("send", "Send now", Icon::SendNow, 31.0);
    let mut later = part("later", "Schedule for later", Icon::Down, 28.0);
    let mut buttons = row().key(group.clone()).h(28.0).radius(4.0).center_y();
    if ready {
        let (sent, planned) = (spot.clone(), spot.clone());
        send = send.on_press(move |s: &mut State, tx: &mut Tx| submit(s, &sent, tx));
        later = later.on_press(move |s: &mut State, tx: &mut Tx| {
            let mut rows = vec![menus::Row::Heading("Schedule message".to_owned())];
            for (label, at) in times::schedule(s) {
                let spot = planned.clone();
                rows.push(Item::plain(label, move |s, tx| schedule(s, &spot, at, tx)).into());
            }
            let spot = planned.clone();
            rows.push(menus::Row::Line);
            rows.push(
                Item::plain("Custom time", move |s, tx| {
                    let spot = spot.clone();
                    let then = Rc::new(move |s: &mut State, at, tx: &mut Tx| {
                        schedule(s, &spot, at, tx);
                    });
                    times::ask(s, "Schedule message", "Schedule Message", then, tx);
                })
                .into(),
            );
            menus::show(s, rows, [0.0; 2], tx);
            menus::beside(s, group.clone(), Side::Top, Align::End);
            menus::width(s, 260.0);
        });
        buttons = buttons.fill(theme::SEND);
    } else {
        buttons = buttons.opacity(0.3);
    }
    let line = el().w(1.0).h(20.0);
    let line = if ready {
        line.fill(theme::white(0.4))
    } else {
        line
    };
    buttons.child(send).child(line).child(later)
}

/// The line under the box: who types, and how to break a line.
fn status_line(s: &State, spot: &Spot) -> El {
    let line = row().w_full().h(24.0).pl(12.0).pr(8.0).gap(8.0).center_y();
    if s.link.offline {
        let long = s
            .composer
            .text(spot)
            .is_some_and(|edit| edit.text.chars().nth(2).is_some());
        let words = if long {
            "Slack is trying to connect, so messages can’t be sent yet."
        } else {
            "Slack is trying to connect."
        };
        let words = text(words).font(theme::SMALL).color(theme::muted());
        let icon = Icon::Offline.el(12.0, theme::muted());
        return line
            .gap(4.0)
            .role("status")
            .key("offline")
            .child(words.shrink().truncate())
            .child(icon);
    }
    let people: Vec<(Id, String)> = {
        let store = s.store();
        let shown = store.pref_on("show_typing", true);
        let ids = store.typing(&spot.channel, spot.thread, Instant::now());
        let ids: Vec<Id> = ids.filter(|_| shown).cloned().collect();
        drop(store);
        let named = ids.into_iter().map(|id| {
            let name = s.user_name(&id).to_string();
            (id, name)
        });
        named.collect()
    };
    let small = |line: String| text(line).font(theme::SMALL).color(theme::muted());
    let who = (!people.is_empty()).then(|| {
        let view = s.plugins.typing_view::<State>(&people);
        view.unwrap_or_else(|| {
            let names: Vec<String> = people.iter().map(|(_, name)| name.clone()).collect();
            let line = s.plugins.typing_text(&names);
            let line = line.unwrap_or_else(|| typing_text(&names));
            small(line).role("status").shrink().truncate()
        })
    });
    let writing = s
        .composer
        .text(spot)
        .is_some_and(|edit| !edit.text.is_empty());
    let new_line = s.store().pref_on("msg_input_send_btn", false);
    let key = if new_line { "Return" } else { "Shift + Return" };
    let hint = row()
        .child(small(key.to_owned()).font(theme::HINT_BOLD))
        .child(small(" to add a new line".to_owned()).font(theme::HINT));
    line.children(who)
        .child(spacer())
        .children(writing.then_some(hint))
}

fn typing_text(names: &[String]) -> String {
    match names {
        [one] => format!("{one} is typing"),
        [one, two] => format!("{one} and {two} are typing"),
        [one, two, three] => format!("{one}, {two} and {three} are typing"),
        _ => "Several people are typing".to_owned(),
    }
}

#[cfg(test)]
mod speed;
#[cfg(test)]
mod tests;
