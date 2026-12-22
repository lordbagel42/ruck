//! The list of a tab, which shows beside the rail while the pointer rests on the tab.

use rune::{Align, Cursor, El, Side, Tx, col};
use taut_slack::engine::Cmd;

use crate::state::{Page, State, Tab};
use crate::{activity, later, sidebar, theme, ui};

/// How many seconds the pointer rests before the list opens.
const REST: f64 = 0.4;
/// How many seconds it has to get from the tab to the list.
const LEAVE: f64 = 0.25;

pub struct Peek {
    tab: Tab,
    key: &'static str,
    page: Page,
    opens: f64,
    open: bool,
    inside: bool,
    closes: Option<f64>,
}

/// The pointer came to a tab, or left it.
pub fn hover(s: &mut State, tab: Tab, key: &'static str, on: bool, tx: &mut Tx) {
    if !on {
        return leave(s, tx);
    }
    let wanted = s.store().pref_on("a11y_peeks_enabled_on_mouse_enter", true);
    if s.tab == tab || !wanted || s.overlay.is_some() {
        s.peek = None;
        return;
    }
    if let Some(peek) = s.peek.as_mut().filter(|peek| peek.tab == tab) {
        peek.closes = None;
        return;
    }
    // From one open list to the next one there is no wait.
    let open = s.peek.as_ref().is_some_and(|peek| peek.open);
    let opens = tx.clock() + if open { 0.0 } else { REST };
    s.peek = Some(Peek {
        tab,
        key,
        page: s.page.clone(),
        opens,
        open: false,
        inside: false,
        closes: None,
    });
    tx.wake_at(opens);
}

fn leave(s: &mut State, tx: &mut Tx) {
    match &mut s.peek {
        Some(peek) if peek.open => {
            let closes = tx.clock() + LEAVE;
            peek.closes = Some(closes);
            tx.wake_at(closes);
        }
        peek => *peek = None,
    }
}

/// Opens or closes the list when its time comes. Returns whether it did.
pub fn tick(s: &mut State, now: f64) -> bool {
    let away = s.overlay.is_some();
    let Some(peek) = &mut s.peek else {
        return false;
    };
    let gone = !peek.inside && peek.closes.is_some_and(|at| at <= now);
    if gone || away || peek.page != s.page || peek.tab == s.tab {
        let was = peek.open;
        s.peek = None;
        return was;
    }
    if peek.open || peek.opens > now {
        return false;
    }
    peek.open = true;
    match peek.tab {
        Tab::Dms => s.send(Cmd::Previews),
        Tab::Activity => activity::visit(s),
        Tab::Later => later::visit(s),
        Tab::Home | Tab::Files | Tab::Tools => {}
    }
    true
}

pub fn view(s: &State) -> Option<El> {
    let peek = s.peek.as_ref().filter(|peek| peek.open)?;
    let list = col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .radius(8.0)
        .clip_rounded(8.0)
        .fill(s.prefs.chrome().sidebar)
        .child(match peek.tab {
            Tab::Activity => activity::peek(s),
            Tab::Later => later::peek(s),
            tab => sidebar::of_tab(s, tab),
        });
    let out = ui::surface(col())
        .key("peek")
        .role("dialog")
        .label("Preview")
        .w(352.0)
        .h(510.0)
        .radius(8.0)
        .fill(theme::raised())
        .shadow(4.0, 24.0, theme::shadow())
        .on_hover_change(|s: &mut State, on, tx| {
            if let Some(peek) = &mut s.peek {
                peek.inside = on;
            }
            if !on {
                leave(s, tx);
            }
        })
        .child(list)
        .anchored(peek.key, Side::Right, Align::Start, 0.0);
    // Keeps presses on the list away from what is under it.
    Some(out.cursor(Cursor::Default).on_press(|_: &mut State| {}))
}
