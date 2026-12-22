//! The message box.

mod complete;
mod draft;
pub mod link;
mod rules;
mod upload;

use std::rc::Rc;
use std::time::Instant;

use rune::{
    Block as Line, CodeBlockStyle, Cursor, Cx, El, InputCause, IntoMemoKey, Key, KeyEvent, Mark,
    PillStyle, RichStyle, ScrollSpec, TextEdit, Tx, col, el, row, spacer, text, text_input,
};
use rustc_hash::FxHashMap;
use taut_plugins::{Hook, Open, Outcome, Place, Target};
use taut_slack::body::{self, Block, Body, Inline};
use taut_slack::engine::{Cmd, Progress};
use taut_slack::model::Channel;
use taut_slack::{Id, Ts};

use crate::icons::Icon;
use crate::overlay::{self, Confirm};
use crate::state::State;
use crate::{emoji_picker, menus, theme, ui};

pub use complete::view as suggestions;
pub use upload::{attach_paths, drop_zone, rename_view};

/// How often others hear that the user types, in seconds. Slack's client uses the same rate.
const TYPING_EVERY: f64 = 3.0;

/// One message box: of a channel, of a thread, or of a message that the user edits.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Spot {
    pub channel: Id,
    pub thread: Option<Ts>,
    pub edit: Option<Ts>,
}

impl Spot {
    pub fn new(channel: &Id, thread: Option<Ts>) -> Self {
        Self {
            channel: channel.clone(),
            thread,
            edit: None,
        }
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
    /// Also show the reply in the channel.
    pub broadcast: bool,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            text: draft::blank(),
            files: Vec::new(),
            broadcast: false,
        }
    }
}

pub struct Ui {
    drafts: FxHashMap<Spot, Draft>,
    blank: TextEdit,
    /// The box that had the caret last. Plugins and the emoji picker write there.
    last: Option<Spot>,
    /// The message that the user edits.
    editing: Option<Spot>,
    /// Whether the formatting buttons are hidden.
    plain: bool,
    typed: Option<(Spot, f64)>,
    complete: complete::Ui,
    link: link::Ui,
    upload: upload::Ui,
}

impl Default for Ui {
    fn default() -> Self {
        Self {
            drafts: FxHashMap::default(),
            blank: draft::blank(),
            last: None,
            editing: None,
            plain: false,
            typed: None,
            complete: complete::Ui::default(),
            link: link::Ui::default(),
            upload: upload::Ui::default(),
        }
    }
}

impl Ui {
    fn text(&self, spot: &Spot) -> Option<&TextEdit> {
        self.drafts.get(spot).map(|draft| &draft.text)
    }

    fn draft_mut(&mut self, spot: &Spot) -> &mut Draft {
        self.drafts.entry(spot.clone()).or_default()
    }

    fn text_mut(&mut self, spot: &Spot) -> &mut TextEdit {
        &mut self.draft_mut(spot).text
    }

    /// Whether the user wrote something here that is not sent, for a mark in the sidebar.
    pub fn has_draft(&self, channel: &str) -> bool {
        self.drafts.iter().any(|(spot, draft)| {
            *spot.channel == *channel
                && spot.edit.is_none()
                && (!draft.text.text.trim().is_empty() || !draft.files.is_empty())
        })
    }
}

/// The key of a box's text field.
pub fn key(spot: &Spot) -> String {
    match (spot.thread, spot.edit) {
        (_, Some(ts)) => format!("composer-edit-{ts}"),
        (Some(root), _) => format!("composer-{root}"),
        _ => "composer".to_owned(),
    }
}

fn box_key(spot: &Spot) -> String {
    format!("{}-box", key(spot))
}

fn in_code(edit: &TextEdit) -> bool {
    edit.active_block() == Line::Code || edit.has_mark(&Mark::Code)
}

/// Another conversation opened.
pub fn opened(s: &mut State, tx: &mut Tx) {
    s.composer.complete.close();
    if let Some(channel) = s.shared.open.borrow().channel.clone() {
        s.composer.last = Some(Spot::new(&channel, None));
    }
    tx.focus("composer", false);
}

/// The box to write in when nothing says which.
fn current(s: &State) -> Option<Spot> {
    let open = s.shared.open.borrow().clone();
    let channel = open.channel?;
    let last = s.composer.last.clone();
    let shown = last.filter(|spot| {
        spot.channel == channel && (spot.thread.is_none() || spot.thread == open.thread)
    });
    Some(shown.unwrap_or_else(|| Spot::new(&channel, None)))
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
    changed(s, &spot, tx);
    tx.focus(key(&spot), false);
}

/// Puts an emoji at the caret, by its name.
pub fn insert_emoji(s: &mut State, name: &str, more: bool, tx: &mut Tx) {
    let Some(spot) = current(s) else { return };
    if let Some((id, label)) = draft::pill(s, &Inline::Emoji(name.to_owned())) {
        let edit = s.composer.text_mut(&spot);
        edit.insert_pill(id, &label);
        edit.insert(" ");
    }
    changed(s, &spot, tx);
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
    let spot = Spot {
        channel: channel.clone(),
        thread: message.thread_ts.filter(|_| message.is_reply()),
        edit: Some(ts),
    };
    let text = draft::fill(s, &message.body);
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
pub fn is_editing(s: &State, channel: &Id, ts: Ts) -> bool {
    let editing = s.composer.editing.as_ref();
    editing.is_some_and(|spot| spot.channel == *channel && spot.edit == Some(ts))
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
    let content = clean(s, draft::read(edit));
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
    let last = {
        let store = s.store();
        let timeline = match spot.thread {
            Some(root) => store.thread(&spot.channel, root),
            None => store.timeline(&spot.channel),
        };
        let mut messages = timeline
            .into_iter()
            .flat_map(|timeline| timeline.messages.iter().rev().take(200));
        messages
            .find(|message| {
                message.user.as_ref() == Some(&store.me)
                    && message.delivery == taut_slack::model::Delivery::Sent
                    && !message.is_system()
                    && !message.is_deleted()
                    && !message.ephemeral
            })
            .map(|message| message.ts)
    };
    if let Some(ts) = last {
        edit(s, &spot.channel, ts, tx);
    }
    last.is_some()
}

/// An upload got further, ended or failed.
pub fn uploaded(s: &mut State, id: u64, progress: &Progress, _: &mut Tx) {
    upload::progressed(s, id, progress);
}

/// Runs what waits for a time. Returns whether something visible changed.
pub fn tick(s: &mut State, now: f64) -> bool {
    complete::tick(s, now)
}

// ---- typing ----

/// The text changed: formats it, suggests and tells others that the user types.
fn typed(s: &mut State, spot: &Spot, tx: &mut Tx) {
    if tx.input_cause() == Some(InputCause::Typed) {
        let known = |s: &State, name: &str| {
            taut_slack::emoji::unicode(name).is_some() || s.store().emoji.contains_key(name)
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
            None => rules::format(edit),
        }
    }
    changed(s, spot, tx);
    if spot.edit.is_none() && !s.composer.text_mut(spot).text.trim().is_empty() {
        notify(s, spot, tx.clock());
    }
}

/// Call after each change to the text or the caret.
fn changed(s: &mut State, spot: &Spot, tx: &mut Tx) {
    if s.composer.last.as_ref() != Some(spot) {
        s.composer.last = Some(spot.clone());
    }
    complete::update(s, spot, tx);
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
        Format::Link => return link::open(s, spot, tx),
    }
    tx.focus(key(spot), false);
}

#[derive(Clone)]
enum Format {
    Mark(Mark),
    Line(Line),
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

fn on_key(s: &mut State, spot: &Spot, event: &KeyEvent, tx: &mut Tx) -> bool {
    if complete::on_key(s, spot, event, tx) {
        return true;
    }
    let mods = &event.mods;
    let command = mods.cmd || mods.ctrl;
    if let Some(format) = shortcut(event) {
        toggle(s, spot, format, tx);
        return true;
    }
    let edit = s.composer.text_mut(spot);
    match &event.key {
        Key::Enter if mods.shift && !command => {
            // The editor's own Return continues a list or a quote.
            let plain = KeyEvent {
                key: Key::Enter,
                mods: rune::Mods::NONE,
            };
            edit.key(&plain, None);
            changed(s, spot, tx);
            true
        }
        Key::Enter if !mods.alt && (command || !in_code_block(edit)) => {
            submit(s, spot, tx);
            true
        }
        Key::Up if !mods.shift && !command && spot.edit.is_none() && edit.text.is_empty() => {
            edit_last(s, spot, tx)
        }
        Key::Escape if spot.edit.is_some() => {
            stop_edit(s, tx);
            true
        }
        // The first line of a list or quote goes back to plain text.
        Key::Backspace
            if edit.active_block() != Line::Paragraph && edit.text.is_empty() && !command =>
        {
            edit.set_block(Line::Paragraph);
            true
        }
        Key::Command('o') if !mods.shift => {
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
    if spot.edit.is_none() {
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
        edit.break_history_group();
        edit.set_link(Some(address));
        return true;
    }
    false
}

// ---- sending ----

/// Applies the plugins' link rules to every link.
fn clean(s: &State, mut content: Body) -> Body {
    let rules = s.plugins.link_rules();
    if rules.is_empty() {
        return content;
    }
    let visit = |items: &mut Vec<Inline>| {
        for item in items {
            if let Inline::Link { url, .. } = item {
                *url = taut_plugins::rules::clean_link(url, &rules).into_owned();
            }
        }
    };
    for block in &mut content {
        match block {
            Block::Text(items) | Block::Quote(items) => visit(items),
            Block::List { items, .. } => items.iter_mut().for_each(visit),
            _ => {}
        }
    }
    content
}

fn submit(s: &mut State, spot: &Spot, tx: &mut Tx) {
    s.composer.complete.close();
    if spot.edit.is_some() {
        return save_edit(s, spot, tx);
    }
    let Some(draft) = s.composer.drafts.get(spot) else {
        return;
    };
    let content = clean(s, draft::read(&draft.text));
    if content.is_empty() && draft.files.is_empty() {
        return;
    }
    if let Some((name, rest)) = command(&draft.text.text, &content)
        && draft.files.is_empty()
    {
        return run(s, spot, name, rest, tx);
    }
    send(s, spot, content, tx);
}

/// The slash command that the text is, and what follows it.
fn command(typed: &str, content: &Body) -> Option<(String, String)> {
    let word = typed.strip_prefix('/')?.split_whitespace().next()?;
    // `/usr/bin` is a path, and `//` a comment.
    let valid = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_');
    if !word.chars().all(valid) || matches!(content.first(), Some(Block::Code(_))) {
        return None;
    }
    let text = body::to_mrkdwn(content);
    let rest = text.strip_prefix('/')?.strip_prefix(word)?;
    Some((format!("/{word}"), rest.trim_start().to_owned()))
}

fn run(s: &mut State, spot: &Spot, name: String, rest: String, tx: &mut Tx) {
    let known = {
        let store = s.store();
        store.commands.iter().any(|command| command.name == name)
    };
    match name.as_str() {
        "/me" if spot.thread.is_none() && !rest.is_empty() => {}
        "/shrug" => {
            let shrug = "¯\\_(ツ)_/¯";
            let text = format!("{rest} {shrug}");
            let content = vec![Block::Text(vec![Inline::Text(
                text.trim().to_owned(),
                body::Style::default(),
            )])];
            return send(s, spot, content, tx);
        }
        _ if known => {}
        _ => {
            let (spot, unknown) = (spot.clone(), name.clone());
            let run = Rc::new(move |s: &mut State, tx: &mut Tx| {
                let content = s.composer.text(&spot).map(draft::read);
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
    clear(s, spot);
    s.send(Cmd::Run {
        channel: spot.channel.clone(),
        thread: spot.thread,
        name,
        text: rest,
    });
}

fn clear(s: &mut State, spot: &Spot) {
    s.composer.drafts.remove(spot);
    s.composer.typed = None;
}

/// Gives the plugins their say, then sends.
fn send(s: &mut State, spot: &Spot, content: Body, tx: &mut Tx) {
    let written = body::to_mrkdwn(&content);
    match s.plugins.before_send(&spot.open(), &written) {
        Outcome::Cancel => {}
        Outcome::Taken => clear(s, spot),
        Outcome::Send(text) => {
            let content = (text == written).then_some(content);
            deliver(s, spot, text, content, tx);
        }
        Outcome::Ask { title, text, ok } => {
            let spot = spot.clone();
            let run = Rc::new(move |s: &mut State, tx: &mut Tx| {
                deliver(s, &spot, written.clone(), Some(content.clone()), tx);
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

fn deliver(s: &mut State, spot: &Spot, text: String, content: Option<Body>, tx: &mut Tx) {
    let draft = s.composer.drafts.remove(spot).unwrap_or_default();
    s.composer.typed = None;
    tx.instant();
    upload::send_message(s, spot, text, content, draft.broadcast, draft.files);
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
    let spot = Spot::new(channel, thread);
    if let Some(other) = s.plugins.composer_replace::<State>(&spot.open()) {
        return outer.pb(20.0).child(other);
    }
    let mut area = outer.gap(8.0);
    if s.plugins.draws(Hook::ComposerBanner) {
        let content = s.composer.text(&spot).map(draft::read);
        let text = body::to_mrkdwn(&content.unwrap_or_default());
        area = area.children(s.plugins.composer_banner::<State>(&spot.open(), &text));
    }
    area.children(upload::progress_view(s, &spot))
        .child(message_box(s, &spot, &known, cx))
        .child(status_line(s, &spot))
        .gap(0.0)
}

/// The box that takes the place of a message's content while the user edits it.
pub fn edit_view(s: &State, cx: &mut Cx<State>) -> El {
    let Some(spot) = &s.composer.editing else {
        return el();
    };
    let known = s.store().channel(&spot.channel).cloned();
    let known = known.unwrap_or_default();
    col()
        .w_full()
        .py(4.0)
        .child(message_box(s, spot, &known, cx))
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
                    .on_press(move |s: &mut State, _: &mut Tx| s.send(Cmd::Join(id.clone()))),
            ),
        );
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
        return "Reply…".to_owned();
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

fn message_box(s: &State, spot: &Spot, channel: &Channel, cx: &mut Cx<State>) -> El {
    let draft = s.composer.drafts.get(spot);
    let edit = draft.map_or(&s.composer.blank, |draft| &draft.text);
    let mut surface = col()
        .key(box_key(spot))
        .w_full()
        .radius(8.0)
        .fill(theme::raised())
        .border(1.0, theme::box_edge())
        .focus_ring_for(key(spot), 1.0, -1.0, theme::input_edge())
        .focus_ring_always();
    if !s.composer.plain {
        surface = surface.child(toolbar(spot, edit));
    }
    surface = surface.child(field(s, spot, channel, edit, cx));
    if let Some(draft) = draft.filter(|draft| !draft.files.is_empty()) {
        surface = surface.child(upload::files_view(s, spot, &draft.files));
    }
    if spot.thread.is_some() && spot.edit.is_none() {
        surface = surface.child(broadcast(
            s,
            spot,
            draft.is_some_and(|draft| draft.broadcast),
        ));
    }
    surface.child(footer(s, spot, draft))
}

fn field(s: &State, spot: &Spot, channel: &Channel, edit: &TextEdit, cx: &mut Cx<State>) -> El {
    let (bound, typed_at) = (spot.clone(), spot.clone());
    let (moved_at, keyed, pasted) = (spot.clone(), spot.clone(), spot.clone());
    let me = s.store().me.to_string();
    let pictures: FxHashMap<String, rune::InlineImage> = edit
        .pills()
        .filter_map(|(_, id)| {
            let name = id.strip_prefix(':')?.trim_end_matches(':');
            Some((id.to_owned(), picture(s, name)?))
        })
        .collect();
    let input = text_input(edit, theme::BODY)
        .key(key(spot))
        .label(placeholder(s, spot, channel))
        .color(theme::text())
        .placeholder(
            if spot.edit.is_some() {
                "Edit message".to_owned()
            } else {
                placeholder(s, spot, channel)
            },
            theme::faint(),
        )
        .w_full()
        .min_h(38.0)
        .px(12.0)
        .py(8.0)
        .no_focus_ring()
        .caret(theme::text(), theme::selection())
        .rich_style(RichStyle {
            code_fg: Some(theme::code()),
            code_bg: theme::surface(),
            code_block_bg: theme::surface(),
            link: theme::link(),
            quote_bar: theme::muted(),
            marker: Some(theme::text()),
        })
        .code_block_style(CodeBlockStyle::default().padding(8.0, 8.0).spacing(4.0))
        .pill_style(move |id| pill_style(id, &me))
        .pill_inline_image(move |id| pictures.get(id).cloned())
        .return_inserts_newline(true)
        .spellcheck(true)
        .on_edit_opt(move |s: &mut State| Some(s.composer.text_mut(&bound)))
        .on_input_change(move |s: &mut State, tx: &mut Tx| typed(s, &typed_at, tx))
        .on_input_selection(move |s: &mut State, tx: &mut Tx| changed(s, &moved_at, tx))
        .on_input_key(move |s: &mut State, event, tx: &mut Tx| on_key(s, &keyed, event, tx))
        .on_input_paste(move |s: &mut State, content, tx: &mut Tx| {
            on_paste(s, &pasted, content, tx)
        });
    // Slack lets the box take half of the window.
    let tallest = (cx.window_height() * 0.5).max(120.0);
    col()
        .key(format!("{}-scroll", key(spot)))
        .w_full()
        .max_h(tallest)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(input)
}

/// The picture of a custom emoji, sized for a line of text.
fn picture(s: &State, name: &str) -> Option<rune::InlineImage> {
    if taut_slack::emoji::unicode(name).is_some() {
        return None;
    }
    let url = s.store().emoji.get(name).cloned()?;
    let image = s.pictures.get(&url)?;
    Some(rune::InlineImage::new(image.pixels().clone(), 22.0, 16.0, 6.0).label(format!(":{name}:")))
}

fn pill_style(id: &str, me: &str) -> PillStyle {
    if id.starts_with(':') {
        return PillStyle::new().bg(theme::CLEAR).pad_x(0.0).margin_x(0.0);
    }
    let loud = id.starts_with('!') || id.strip_prefix('@') == Some(me);
    let (fg, bg) = if loud {
        (theme::orange(), theme::yellow_wash())
    } else {
        (theme::link(), theme::blue_wash())
    };
    PillStyle::new()
        .bg(bg)
        .fg(fg)
        .radius(3.0)
        .pad_x(2.0)
        .margin_x(0.0)
}

/// A button in the box: 28 points, with Slack's small radius.
fn tool(id: impl IntoMemoKey, label: &str, icon: Icon, on: bool) -> El {
    let button = el()
        .key(id)
        .role("button")
        .label(label)
        .help(label)
        .help_above()
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .size(28.0, 28.0)
        .center()
        .radius(4.0)
        .hover_fill(theme::hover())
        .press_fill(theme::press())
        .child(icon.el(18.0, if on { theme::text() } else { theme::muted() }));
    if on {
        button.fill(theme::surface()).checked(true)
    } else {
        button
    }
}

fn toolbar(spot: &Spot, edit: &TextEdit) -> El {
    let block = edit.active_block();
    let code = block == Line::Code;
    let line = || el().w(1.0).h(20.0).mx(4.0).fill(theme::border());
    let ctrl = |keys: &'static [&'static str]| keys;
    let button = |id: &'static str, label: &str, icon, on, keys: &[&'static str], format| {
        let spot = spot.clone();
        let format: Format = format;
        let button = tool(id, label, icon, on)
            .help_keys(keys.iter().copied())
            .on_press(move |s: &mut State, tx: &mut Tx| toggle(s, &spot, format.clone(), tx));
        // A code block holds no other format.
        if code && !matches!(format_of(id), Some(Line::Code)) {
            button.opacity(0.35)
        } else {
            button
        }
    };
    let mark = |id, label, icon, keys, mark: Mark| {
        let on = !code && edit.has_mark(&mark);
        button(id, label, icon, on, keys, Format::Mark(mark))
    };
    row()
        .w_full()
        .padding(4.0)
        .gap(1.0)
        .center_y()
        .clip_rounded(0.0)
        .child(mark(
            "bold",
            "Bold",
            Icon::Bold,
            ctrl(&["Ctrl", "B"]),
            Mark::Bold,
        ))
        .child(mark(
            "italic",
            "Italic",
            Icon::Italic,
            ctrl(&["Ctrl", "I"]),
            Mark::Italic,
        ))
        .child(mark(
            "underline",
            "Underline",
            Icon::Underline,
            ctrl(&["Ctrl", "U"]),
            Mark::Underline,
        ))
        .child(mark(
            "strike",
            "Strikethrough",
            Icon::Strike,
            ctrl(&["Ctrl", "Shift", "X"]),
            Mark::Strike,
        ))
        .child(line())
        .child(button(
            "link",
            "Link",
            Icon::Link,
            edit.active_link().is_some(),
            ctrl(&["Ctrl", "Shift", "U"]),
            Format::Link,
        ))
        .child(line())
        .child(button(
            "numbers",
            "Ordered list",
            Icon::NumberList,
            matches!(block, Line::Numbered(_)),
            ctrl(&["Ctrl", "Shift", "7"]),
            Format::Line(Line::Numbered(0)),
        ))
        .child(button(
            "bullets",
            "Bulleted list",
            Icon::BulletList,
            matches!(block, Line::Bullet(_)),
            ctrl(&["Ctrl", "Shift", "8"]),
            Format::Line(Line::Bullet(0)),
        ))
        .child(line())
        .child(button(
            "quote",
            "Blockquote",
            Icon::Quote,
            block == Line::Quote,
            ctrl(&["Ctrl", "Shift", "9"]),
            Format::Line(Line::Quote),
        ))
        .child(line())
        .child(mark(
            "code",
            "Code",
            Icon::Code,
            ctrl(&["Ctrl", "Shift", "C"]),
            Mark::Code,
        ))
        .child(button(
            "code-block",
            "Code block",
            Icon::CodeBlock,
            code,
            ctrl(&["Ctrl", "Alt", "Shift", "C"]),
            Format::Line(Line::Code),
        ))
}

fn format_of(id: &str) -> Option<Line> {
    (id == "code-block").then_some(Line::Code)
}

fn broadcast(s: &State, spot: &Spot, on: bool) -> El {
    let channel = s.store().channel(&spot.channel).cloned();
    let label = match channel {
        Some(channel) if channel.is_dm() => "Also send as direct message".to_owned(),
        _ => format!("Also send to #{}", s.channel_name(&spot.channel)),
    };
    let spot = spot.clone();
    let mut mark = el().size(16.0, 16.0).center().radius(4.0);
    mark = if on {
        mark.fill(theme::accent())
            .child(Icon::Check.el(12.0, theme::text()))
    } else {
        mark.border(1.0, theme::input_edge())
    };
    row()
        .key("broadcast")
        .role("checkbox")
        .label(label.clone())
        .checked(on)
        .focusable(true)
        .cursor(Cursor::Pointer)
        .w_fit()
        .px(12.0)
        .py(4.0)
        .gap(8.0)
        .center_y()
        .child(mark)
        .child(text(label).font(theme::LABEL).color(theme::muted()))
        .on_press(move |s: &mut State, _: &mut Tx| {
            let draft = s.composer.draft_mut(&spot);
            draft.broadcast = !draft.broadcast;
        })
}

fn footer(s: &State, spot: &Spot, draft: Option<&Draft>) -> El {
    let ready =
        draft.is_some_and(|draft| !draft.text.text.trim().is_empty() || !draft.files.is_empty());
    let mut line = row().w_full().h(40.0).pl(6.0).pr(6.0).gap(2.0).center_y();
    let at = |name: &str| format!("{}-{name}", key(spot));
    if spot.edit.is_none() {
        let picked = spot.clone();
        line = line.child(
            tool(at("attach"), "Attach", Icon::Plus, false)
                .radius(14.0)
                .fill(theme::surface())
                .on_press(move |_: &mut State, tx: &mut Tx| upload::pick(picked.clone(), tx)),
        );
    }
    let label = if s.composer.plain {
        "Show formatting"
    } else {
        "Hide formatting"
    };
    let emoji = at("emoji");
    let (anchor, faced, named) = (emoji.clone(), spot.clone(), spot.clone());
    line = line
        .child(
            tool(at("format"), label, Icon::Text, !s.composer.plain)
                .on_press(|s: &mut State, _: &mut Tx| s.composer.plain = !s.composer.plain),
        )
        .child(tool(emoji, "Emoji", Icon::Smile, false).on_press(
            move |s: &mut State, tx: &mut Tx| {
                s.composer.last = Some(faced.clone());
                emoji_picker::open(s, emoji_picker::Target::Composer, anchor.clone(), tx);
            },
        ))
        .child(
            tool(at("mention"), "Mention someone", Icon::Mention, false).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    let edit = s.composer.text_mut(&named);
                    let before = edit.text[..edit.range().0].chars().next_back();
                    let space = before.is_some_and(|c| !c.is_whitespace());
                    edit.insert(if space { " @" } else { "@" });
                    changed(s, &named, tx);
                    tx.focus(key(&named), false);
                },
            ),
        );
    let open = spot.open();
    let entries = s
        .plugins
        .entries(Place::ComposerButton, Target::Open(&open));
    for (index, entry) in entries.into_iter().enumerate() {
        let icon = entry.icon.as_deref().and_then(Icon::named);
        let open = open.clone();
        line = line.child(
            tool(
                at(&format!("plugin-{index}")),
                &entry.label,
                icon.unwrap_or(Icon::Bolt),
                entry.active,
            )
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let target = Target::Open(&open);
                s.plugins.run(&entry.plugin, &entry.item, target, tx);
            }),
        );
    }
    line = line.child(spacer());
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
    let sent = spot.clone();
    let mut send = el()
        .key(at("send"))
        .role("button")
        .label("Send now")
        .help("Send now")
        .help_above()
        .focusable(true)
        .press_on_return()
        .size(32.0, 28.0)
        .center()
        .radius(4.0)
        .child(Icon::Send.el(16.0, if ready { theme::text() } else { theme::faint() }));
    send = if ready {
        send.fill(theme::SEND)
            .hover_fill(theme::SEND_HOVER)
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State, tx: &mut Tx| submit(s, &sent, tx))
    } else {
        send.disabled(true)
    };
    line.child(send)
}

/// The line under the box: who types, and how to break a line.
fn status_line(s: &State, spot: &Spot) -> El {
    let line = row().w_full().h(24.0).px(12.0).gap(8.0).center_y();
    let people: Vec<(Id, String)> = {
        let ids: Vec<Id> = s
            .store()
            .typing(&spot.channel, spot.thread, Instant::now())
            .cloned()
            .collect();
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
    let hint = row()
        .child(small("Shift + Return".to_owned()).font(theme::SMALL_BOLD))
        .child(small(" to add a new line".to_owned()));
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
mod tests;
