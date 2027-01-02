//! Slack's keyboard shortcuts for the whole window.

use std::rc::Rc;

use ruck_plugins::Shortcut;
use ruck_slack::Id;
use rune::{Key, KeyEvent, PointerButton, Tx};

use crate::composer::Spot;
use crate::emoji_picker::{self, Target};
use crate::overlay::{self, Overlay};
use crate::state::{Page, Pane, State, Tab};
use crate::{
    chrome, desktop, details, directory, feedback, lists, log, messages, profile, search, settings,
    shortcuts, sidebar, simple, switcher, unreads,
};

pub const MAC: bool = cfg!(target_os = "macos");

/// The primary shortcut key with `key`, as this system writes it.
pub fn name(key: &str) -> String {
    match (MAC, key.strip_prefix("Shift+")) {
        (true, Some(key)) => format!("⇧⌘{key}"),
        (true, None) => format!("⌘{key}"),
        (false, _) => format!("Ctrl+{key}"),
    }
}

/// Keys that work wherever the focus is. Runs before the focused part sees them.
pub fn capture(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if s.handover.is_some() {
        return true;
    }
    s.touched = tx.clock();
    log::key(event);
    // This comes first, because the bug can be in the sign-in form or in a dialog.
    feedback::on_key(s);
    if feedback::is_open(s) {
        return false;
    }
    if event.mods.shift && event.is_command('b') && !s.in_window() {
        feedback::open(s, tx);
        return true;
    }
    if s.engine.is_none() || matches!(s.overlay, Some(Overlay::Plugin { .. })) {
        return false;
    }
    if plugin_shortcut(event).is_some_and(|pressed| s.plugins.press_shortcut(&pressed, tx)) {
        // The others are in the log already. This one wrote nothing, because a plugin took it.
        if matches!(event.key, Key::Text(_)) {
            log::pressed(event, true);
        }
        return true;
    }
    if crate::huddle::key(s, event, tx) {
        return true;
    }
    let shift = event.mods.shift;
    if !shift && event.is_command('k') {
        if matches!(s.overlay, Some(Overlay::Switcher)) {
            s.overlay = None;
        } else {
            switcher::open(s, tx);
        }
        return true;
    }
    if s.overlay.is_some() {
        return false;
    }
    if s.prefs.simple && event.mods.alt && event.key == Key::Home {
        simple::home(s, tx);
        return true;
    }
    let arrow = match event.key {
        Key::Up => Some(false),
        Key::Down => Some(true),
        _ => None,
    };
    if let Some(down) = arrow.filter(|_| event.mods.alt && !event.mods.cmd) {
        return step(s, down, shift, tx);
    }
    let history = match event.key {
        Key::Left => Some(false),
        Key::Right => Some(true),
        _ => None,
    };
    // Alt with an arrow moves the caret by a word on a Mac.
    if let Some(forward) = history.filter(|_| event.mods.alt && !shift && !MAC) {
        s.travel(forward, tx);
        return true;
    }
    // The primary key with an arrow goes through history, as in a browser, unless a field
    // is being edited: there it moves the caret to the start or end of the line. An empty
    // message box has no line to cross, so it goes through history too.
    let typing =
        tx.text_focused() && !crate::composer::empty_focus(s, tx.focused().unwrap_or_default());
    if let Some(forward) =
        history.filter(|_| event.mods.cmd && !event.mods.alt && !shift && !typing)
    {
        s.travel(forward, tx);
        return true;
    }
    if !MAC && event.key == Key::Function(11) {
        tx.toggle_full_screen();
        return true;
    }
    let Key::Command(key) = event.key else {
        return false;
    };
    if event.mods.alt {
        return false;
    }
    match (key, shift) {
        ('g', false) => switcher::open_search(s, "", tx),
        ('f', false) => {
            let channel = s.here();
            let query = channel.map_or_else(String::new, |id| search::scope(s, &id));
            switcher::open_search(s, &query, tx);
        }
        ('[', false) => s.travel(false, tx),
        (']', false) => s.travel(true, tx),
        ('n', false) => crate::compose::open(s, tx),
        (',', false) => settings::open(s, ""),
        ('+' | '=', _) => simple::zoom_by(s, 1),
        ('-', false) => simple::zoom_by(s, -1),
        ('0', false) => simple::zoom_by(s, 0),
        ('w', false) => desktop::close_by_key(s, tx),
        ('q', false) => desktop::leave(s, tx),
        ('/', false) => shortcuts::toggle(s, tx),
        ('.', false) => {
            s.enter_card(false);
            let closed = s.closed_pane.take().filter(|_| s.pane.is_none());
            s.open_pane(closed, tx);
        }
        ('h', false) => s.overlay = Some(Overlay::History),
        ('j', true) => crate::downloads::open(s, tx),
        ('n', true) => crate::menubar::new_canvas(s, tx),
        ('l', true) => directory::open(s, tx),
        ('k', true) => crate::compose::open(s, tx),
        ('m', true) => s.open_tab(Tab::Activity, tx),
        ('i', true) => details::open_here(s, details::Tab::About, tx),
        ('y', true) => profile::open_status(s, tx),
        ('t', true) => s.open_threads(tx),
        ('e', true) => directory::open_people(s, tx),
        ('a', true) => unreads::open(s, tx),
        ('s', true) => {
            // As in Slack, the message that the keyboard is at comes first.
            if !messages::press_on_stepped(s, &name("Shift+S"), tx) {
                s.overlay = Some(Overlay::Switch);
            }
        }
        ('1' | '!', true) => s.open_tab(Tab::Home, tx),
        ('2' | '@', true) => s.open_tab(Tab::Dms, tx),
        ('3' | '#', true) => s.open_tab(Tab::Activity, tx),
        ('4' | '$', true) => s.open_tab(Tab::Files, tx),
        ('5' | '%', true) => s.open_tab(Tab::Later, tx),
        ('0' | ')', true) => {
            s.enter_card(false);
            if chrome::has_more(s) {
                chrome::open_more_menu(s, tx);
            } else {
                s.open_tab(Tab::Tools, tx);
            }
        }
        ('\\' | '|', true) => return react_to_last(s, tx),
        ('d', true) => sidebar::toggle(s),
        ('1'..='9', false) if s.places().len() > 1 => {
            let at = key as usize - '1' as usize;
            let Some(id) = s.places().get(at).map(|place| place.id.clone()) else {
                return false;
            };
            s.open_workspace(&id, tx);
        }
        ('1', false) => s.open_tab(Tab::Home, tx),
        _ => return false,
    }
    true
}

/// Opens the emoji picker for the message under the pointer, else for the newest one.
fn react_to_last(s: &mut State, tx: &mut Tx) -> bool {
    let newest = || {
        let open = s.shared.open.borrow().clone();
        let (channel, thread) = (&open.channel?, open.thread);
        let store = s.store();
        let timeline = match thread {
            Some(root) => store.thread(channel, root),
            None => store.timeline(channel),
        };
        let mut messages = timeline?.messages.iter().rev();
        let message = messages.find(|one| !one.is_deleted() && !one.ephemeral)?;
        let key = Spot::new(s, channel, thread);
        Some((channel.clone(), message.ts, crate::composer::key(&key)))
    };
    let here = messages::hovered(s).zip(messages::hovered_key(s));
    let found = here.map(|((channel, ts), key)| (channel, ts, key));
    let Some((channel, ts, anchor)) = found.or_else(newest) else {
        return false;
    };
    emoji_picker::open(s, Target::Reaction { channel, ts }, anchor, tx);
    true
}

/// The key press as plugins name it.
fn plugin_shortcut(event: &KeyEvent) -> Option<Shortcut> {
    let (key, command) = match &event.key {
        Key::Command(key) => (key.to_string(), true),
        Key::Text(text) if event.mods.alt => (text.to_lowercase(), false),
        _ => return None,
    };
    Some(Shortcut {
        key,
        command,
        shift: event.mods.shift,
        alt: event.mods.alt,
    })
}

/// Keys that nothing focused took.
pub fn unhandled(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    // One letter acts on the message that the arrows went to. Any other text goes to the box.
    if s.overlay.is_none() && !event.mods.cmd && !event.mods.ctrl && !event.mods.alt {
        let key = match &event.key {
            Key::Text(text) => text.as_str(),
            Key::Delete => "Delete",
            _ => "",
        };
        if !key.is_empty() && messages::press_on_stepped(s, key, tx) {
            return true;
        }
        let writes = s.here().is_some() || matches!(s.pane, Some(Pane::Thread { .. }));
        if let Key::Text(text) = &event.key
            && writes
            && !text.trim().is_empty()
        {
            crate::composer::insert(s, text, tx);
            return true;
        }
    }
    match &event.key {
        Key::Escape if s.overlay.is_some() => s.overlay = None,
        Key::Escape if messages::glance::close(s) => {}
        Key::Escape if s.sidebar.drawer => s.sidebar.drawer = false,
        Key::Escape if event.mods.shift => {
            let unread = sidebar::unread(s);
            if unread.is_empty() {
                return true;
            }
            let run = move |s: &mut State| unread.iter().for_each(|channel| read(s, channel));
            if !s.store().pref_on("confirm_clear_all_unreads", true) {
                run(s);
                return true;
            }
            overlay::confirm(
                s,
                overlay::Confirm {
                    title: "Mark everything as read?".into(),
                    text: "This marks every message in every conversation as read.".into(),
                    ok: "Mark as read".into(),
                    danger: false,
                    run: Rc::new(move |s, _| run(s)),
                },
            );
        }
        Key::Escape if lists::history::on_escape(s, tx) => {}
        Key::Escape if s.pane.is_some() && !s.in_split => s.open_pane(None, tx),
        Key::Escape if !simple::shows_page(s) => return false,
        Key::Escape => {
            let Some(channel) = s.here() else {
                return false;
            };
            if !messages::on_escape(s) {
                read(s, &channel);
            }
        }
        _ => return false,
    }
    true
}

fn read(s: &mut State, channel: &Id) {
    let cmd = s.store_mut().mark_read(channel);
    s.send(cmd);
}

/// Opens the conversation before or after this one in the sidebar.
fn step(s: &mut State, down: bool, unread: bool, tx: &mut Tx) -> bool {
    let order = sidebar::order(s);
    let at = match &s.page {
        Page::Channel(open) => order.iter().position(|id| id == open),
        _ => None,
    };
    let count = order.len();
    let start = at.unwrap_or(if down { count.wrapping_sub(1) } else { 0 });
    let next = (1..=count)
        .map(|step| {
            let step = if down { step } else { count - step };
            &order[(start + step) % count]
        })
        .find(|id| {
            let store = s.store();
            !unread || store.channel(id).is_some_and(|c| store.is_unread(c))
        })
        .cloned();
    if let Some(next) = next {
        s.open_channel(&next, tx);
    }
    true
}
/// The side buttons of a mouse go through the history.
pub fn on_button(s: &mut State, button: PointerButton, tx: &mut Tx) -> bool {
    match button {
        PointerButton::Back => s.travel(false, tx),
        PointerButton::Forward => s.travel(true, tx),
        _ => return false,
    }
    true
}
