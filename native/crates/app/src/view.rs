//! The window: sidebar, page, side pane and what lies over them.

use rune::{Cx, El, Key, KeyEvent, Tx, col, el, row, text};
use taut_plugins::Hook;

use crate::overlay::Overlay;
use crate::state::{Page, Pane, State};
use crate::{composer, header, messages, overlay, profile, search, sidebar, sign_in, theme};

/// States for `--scene NAME --snap FILE`, reached from a loaded workspace. Use `--mock --quiet`.
pub const SCENES: &[(&str, fn(&mut State))] = &[
    ("main", |_| {}),
    ("switcher", |s| {
        s.scene = Some(|s, _| s.overlay = Some(Overlay::Switcher));
    }),
];

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let root = el().key("root").w_full().h_full().fill(theme::BG);
    if s.engine.is_none() {
        return root.child(sign_in::view(s, cx));
    }
    let mut shell = row()
        .key("shell")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(sidebar::view(s, cx))
        .child(page(s, cx));
    if let Some(pane) = &s.pane {
        shell = shell.child(match pane {
            Pane::Thread { channel, root } => messages::thread::view(s, channel, *root, cx),
            Pane::Profile(user) => profile::view(s, user, cx),
        });
    }
    let mut root = root.child(shell);
    if s.plugins.draws(Hook::WindowOverlay) {
        root = root.children(s.plugins.window_overlay::<State>());
    }
    root.children(overlay::view(s, cx))
}

fn page(s: &State, cx: &mut Cx<State>) -> El {
    let page = col()
        .key("page")
        .role("main")
        .grow(1.0)
        .shrink()
        .h_full()
        .min_h(0.0);
    match &s.page {
        Page::Empty => page
            .center()
            .child(text("Loading…").font(theme::BODY).color(theme::MUTED)),
        Page::Channel(channel) => page
            .child(header::view(s, channel, cx))
            .child(messages::view(s, channel, cx))
            .child(composer::view(s, channel, None, cx)),
        Page::Threads => page.child(messages::thread::all(s, cx)),
        Page::Search => page.child(search::view(s, cx)),
        Page::Browse => page.child(search::browse(s, cx)),
    }
}

/// Keys that nothing focused took.
pub fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let command = event.mods.cmd || event.mods.ctrl;
    match &event.key {
        Key::Text(text) if command && text == "k" => s.overlay = Some(Overlay::Switcher),
        Key::Text(text) if command && text == "," => s.overlay = Some(Overlay::Settings),
        Key::Escape if s.overlay.is_some() => s.overlay = None,
        Key::Escape if s.pane.is_some() => s.open_pane(None, tx),
        _ => return false,
    }
    true
}
