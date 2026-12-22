//! Slack's keyboard shortcuts for the whole window.

use std::rc::Rc;

use rune::{Key, KeyEvent, Tx};
use taut_plugins::Shortcut;
use taut_slack::Id;

use crate::overlay::{self, Overlay};
use crate::state::{Page, State, Tab};
use crate::{directory, menus, messages, search, settings, sidebar, simple, switcher};

const MAC: bool = cfg!(target_os = "macos");

/// The primary shortcut key with `key`, as this system writes it.
pub fn name(key: &str) -> String {
    match (MAC, key.strip_prefix("Shift+")) {
        (true, Some(key)) => format!("⇧⌘{key}"),
        (true, None) => format!("⌘{key}"),
        (false, _) => format!("Ctrl+{key}"),
    }
}

fn alt(key: &str) -> String {
    match (MAC, key.strip_prefix("Shift+")) {
        (true, Some(key)) => format!("⌥⇧{key}"),
        (true, None) => format!("⌥{key}"),
        (false, _) => format!("Alt+{key}"),
    }
}

/// The shortcuts that the help window lists.
pub fn list() -> Vec<(&'static str, Vec<(&'static str, String)>)> {
    vec![
        (
            "Navigation",
            vec![
                ("Jump to a conversation", name("K")),
                ("Search", name("G")),
                ("Search the open conversation", name("F")),
                ("Back in history", name("[")),
                ("Forward in history", name("]")),
                ("Previous channel or DM", alt("↑")),
                ("Next channel or DM", alt("↓")),
                ("Previous unread channel or DM", alt("Shift+↑")),
                ("Next unread channel or DM", alt("Shift+↓")),
                ("Browse channels", name("Shift+L")),
                ("Open direct messages", name("Shift+K")),
                ("Open threads", name("Shift+T")),
                ("Switch workspace", name("1–9")),
            ],
        ),
        (
            "Window",
            vec![
                ("New message", name("N")),
                ("Show or hide the sidebar", name("Shift+D")),
                ("Show or hide the right pane", name(".")),
                ("Channel details", name("Shift+I")),
                ("Set your status", name("Shift+Y")),
                ("Preferences", name(",")),
                ("Zoom in", name("+")),
                ("Zoom out", name("-")),
                ("Usual size", name("0")),
                ("Back to main, in Simplified layout", alt("Home")),
                ("Keyboard shortcuts", name("/")),
            ],
        ),
        (
            "Huddles",
            vec![
                ("Start, join or leave a huddle", name("Shift+H")),
                ("Mute or unmute", name("Shift+Space")),
            ],
        ),
        (
            "Messages",
            vec![
                ("Mark the channel as read", "Esc".to_owned()),
                ("Mark everything as read", "Shift+Esc".to_owned()),
                ("Edit your last message", "↑".to_owned()),
                ("Upload a file", name("U")),
            ],
        ),
    ]
}

/// Keys that work wherever the focus is. Runs before the focused part sees them.
pub fn capture(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if s.engine.is_none() || matches!(s.overlay, Some(Overlay::Plugin { .. })) {
        return false;
    }
    if plugin_shortcut(event).is_some_and(|pressed| s.plugins.press_shortcut(&pressed, tx)) {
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
    let Key::Command(key) = event.key else {
        return false;
    };
    if event.mods.alt {
        return false;
    }
    match (key, shift) {
        ('g', false) => switcher::open_search(s, "", tx),
        ('f', false) => {
            let query = match &s.page {
                Page::Channel(channel) => search::scope(s, channel),
                _ => String::new(),
            };
            switcher::open_search(s, &query, tx);
        }
        ('[', false) if s.prefs.simple => simple::back(s, tx),
        ('[', false) => s.travel(false, tx),
        (']', false) => s.travel(true, tx),
        ('n', false) => crate::compose::open(s, tx),
        (',', false) => settings::open(s, ""),
        ('+' | '=', _) => simple::zoom_by(s, 1),
        ('-', false) => simple::zoom_by(s, -1),
        ('0', false) => simple::zoom_by(s, 0),
        ('/', false) => s.overlay = Some(Overlay::Shortcuts),
        ('.', false) if s.pane.is_some() => s.open_pane(None, tx),
        ('l', true) => directory::open(s, tx),
        ('t', true) => s.open_threads(tx),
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
    // One letter acts on the message under the pointer, as in Slack.
    if s.overlay.is_none() && !event.mods.cmd && !event.mods.ctrl && !event.mods.alt {
        let key = match &event.key {
            Key::Text(text) => text.as_str(),
            Key::Delete => "Delete",
            _ => "",
        };
        if !key.is_empty()
            && let Some((channel, ts)) = messages::hovered(s)
            && menus::message_key(s, &channel, ts, key, tx)
        {
            return true;
        }
    }
    match &event.key {
        Key::Escape if s.overlay.is_some() => s.overlay = None,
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
        Key::Escape if s.pane.is_some() => s.open_pane(None, tx),
        Key::Escape if !simple::shows_page(s) => return false,
        Key::Escape => {
            let Page::Channel(channel) = s.page.clone() else {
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
