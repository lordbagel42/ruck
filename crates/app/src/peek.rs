//! The list of a tab, which shows beside the rail while the pointer rests on the tab.

use rune::{Align, Cursor, El, Side, Tx, col, el, row, spacer, text};
use taut_slack::engine::Cmd;

use crate::state::{Page, State, Tab};
use crate::{activity, dms, later, sidebar, theme, ui};

/// How many seconds the pointer rests before the list opens.
const REST: f64 = 0.4;
/// How many seconds it has to get from the tab to the list.
const LEAVE: f64 = 0.25;

pub struct Peek {
    tab: Tab,
    page: Page,
    opens: f64,
    open: bool,
    inside: bool,
    closes: Option<f64>,
}

/// The pointer came to a tab, or left it.
pub fn hover(s: &mut State, tab: Tab, on: bool, tx: &mut Tx) {
    if !on {
        return leave(s, tx);
    }
    let wanted = s.store().pref_on("a11y_peeks_enabled_on_mouse_enter", true);
    // As in Slack, Home has none.
    if tab == Tab::Home || s.tab == tab || !wanted || s.overlay.is_some() {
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

/// What the list hangs on, inside the button of its tab. The list starts above the button.
pub fn anchor(s: &State, tab: Tab) -> Option<El> {
    s.peek
        .as_ref()
        .filter(|peek| peek.open && peek.tab == tab)?;
    let place = el().key("peek-anchor").w_full().h(1.0);
    Some(place.pin(Some(0.0), Some(-52.0), None, None))
}

/// The line over the list. `beside` stands at the title, and what it offers goes to the end.
pub fn head(title: &str, beside: Option<El>) -> El {
    row()
        .w_full()
        .h(44.0)
        .pl(16.0)
        .pr(12.0)
        .gap(8.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(text(title).font(theme::NAME).color(theme::body()))
        .children(beside)
        .child(spacer())
}

pub fn view(s: &State) -> Option<El> {
    let peek = s.peek.as_ref().filter(|peek| peek.open)?;
    let list = col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .radius(11.0)
        .clip_rounded(11.0);
    let list = match peek.tab {
        Tab::Activity => list.child(activity::peek(s)),
        Tab::Dms => list.child(dms::peek(s)),
        tab => list
            .fill(s.prefs.chrome().sidebar)
            .child(if tab == Tab::Later {
                later::peek(s)
            } else {
                sidebar::of_tab(s, tab)
            }),
    };
    let out = ui::surface(col())
        .key("peek")
        .role("dialog")
        .label("Preview")
        .w(362.0)
        .h_frac(0.65)
        // For the outline.
        .px(1.0)
        .py(1.0)
        .radius(12.0)
        .fill(theme::raised())
        .border(1.0, theme::border())
        .shadow(18.0, 48.0, theme::shadow())
        .on_hover_change(|s: &mut State, on, tx| {
            if let Some(peek) = &mut s.peek {
                peek.inside = on;
            }
            if !on {
                leave(s, tx);
            }
        })
        .child(list)
        .anchored("peek-anchor", Side::Right, Align::Start, 5.0)
        .anchored_margin(10.0);
    // Keeps presses on the list away from what is under it.
    Some(out.cursor(Cursor::Default).on_press(|_: &mut State| {}))
}
