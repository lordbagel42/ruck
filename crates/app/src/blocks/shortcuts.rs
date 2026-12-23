//! The shortcuts of apps for a message. The menu has the last ones that the user ran, and a window
//! finds the others, because a large workspace has hundreds.

use rune::{Cursor, El, Key, KeyEvent, TextEdit, Tx, col, row, text};
use taut_slack::model::AppAction;
use taut_slack::{Id, Ts};

use super::{action_rows, run_action};
use crate::composer::forward;
use crate::icons::Icon;
use crate::menus::{Item, Row};
use crate::messages;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::{theme, ui};

/// So many are in the menu, as in Slack's.
const IN_MENU: usize = 3;
/// So many of the last ones the app remembers.
const KEPT: usize = 20;

#[derive(Default)]
pub struct Ui {
    /// The message that the shortcut is for.
    on: Option<(Id, Ts)>,
    query: TextEdit,
    /// The line that the return key runs, and the words for which it was chosen.
    active: (usize, String),
}

/// The shortcuts for a message, or those for no message. The last ones that ran are first.
pub fn ordered(s: &State, on_message: bool) -> Vec<AppAction> {
    let store = s.store();
    let actions = store.app_actions.iter();
    let actions = actions.filter(|action| action.on_message == on_message);
    let mut actions: Vec<AppAction> = actions.cloned().collect();
    let place = |action: &AppAction| s.prefs.shortcuts.iter().position(|id| *id == action.id);
    actions.sort_by_key(|action| place(action).unwrap_or(usize::MAX));
    actions
}

/// The user ran one.
pub fn used(s: &mut State, id: &str) {
    let last = &mut s.prefs.shortcuts;
    last.retain(|known| known != id);
    last.insert(0, id.to_owned());
    last.truncate(KEPT);
}

/// The lines of the menu "Connect to apps".
pub fn rows(s: &State, on: &Option<(Id, Ts)>) -> Vec<Row> {
    let mut rows = action_rows(s, on);
    if rows.len() > IN_MENU {
        rows.truncate(IN_MENU);
        rows.push(Row::Line);
        let on = on.clone();
        let more = move |s: &mut State, tx: &mut Tx| open(s, on.clone(), tx);
        rows.push(Item::plain("More message shortcuts…", more).into());
    }
    rows
}

fn open(s: &mut State, on: Option<(Id, Ts)>, tx: &mut Tx) {
    s.blocks.shortcuts = Ui {
        on,
        ..Ui::default()
    };
    tx.instant();
    overlay::push(s, Overlay::Shortcuts);
    tx.focus_when_shown("shortcuts-search", false);
}

/// Those with all typed words in their name or in the name of their app.
fn found(s: &State) -> Vec<AppAction> {
    let typed = s.blocks.shortcuts.query.text.to_lowercase();
    let words: Vec<&str> = typed.split_whitespace().collect();
    let mut actions = ordered(s, true);
    actions.retain(|action| {
        let name = format!("{} {}", action.name, action.app_name).to_lowercase();
        words.iter().all(|word| name.contains(word))
    });
    actions
}

/// The place of the active line. Other words begin at the first line again.
fn active(s: &State) -> usize {
    let ui = &s.blocks.shortcuts;
    if ui.active.1 == ui.query.text {
        ui.active.0
    } else {
        0
    }
}

fn run(s: &mut State, action: &AppAction, tx: &mut Tx) {
    let on = s.blocks.shortcuts.on.take();
    overlay::close(s, tx);
    run_action(s, action, on, tx);
}

fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let (now, found) = (active(s), found(s));
    let next = match event.key {
        Key::Down => (now + 1) % found.len().max(1),
        Key::Up => now.checked_sub(1).unwrap_or(found.len().saturating_sub(1)),
        Key::Enter => {
            if let Some(action) = found.get(now) {
                run(s, action, tx);
            }
            return true;
        }
        _ => return false,
    };
    let ui = &mut s.blocks.shortcuts;
    ui.active = (next, ui.query.text.clone());
    tx.scroll_into_view(row_key(next));
    true
}

fn row_key(at: usize) -> String {
    format!("shortcut-{at}")
}

pub fn view(s: &State) -> El {
    let ui = &s.blocks.shortcuts;
    let message = ui.on.as_ref().and_then(|(channel, ts)| {
        let message = s.store().message(channel, *ts).cloned()?;
        Some(forward::quoted(s, channel, &message))
    });
    let (found, active) = (found(s), active(s));
    let lines = if found.is_empty() {
        let none = format!("No items matched “{}”", ui.query.text.trim());
        let none = text(none).font(theme::BODY).color(theme::muted());
        vec![row().w_full().py(24.0).justify_center().child(none)]
    } else {
        let lines = found.into_iter().enumerate();
        lines
            .map(|(at, action)| line(s, at, action, at == active))
            .collect()
    };
    let search = ui::search_field(
        &ui.query,
        "shortcuts-search",
        "Search message shortcuts…",
        |s| &mut s.blocks.shortcuts.query,
    );
    let mut body = Vec::from_iter(message);
    body.push(search.on_key_preview(on_key));
    body.push(
        ui::scroller("shortcuts-list")
            .role("listbox")
            .label("Message shortcuts")
            .h(320.0)
            .w_full()
            .children(lines),
    );
    ui::modal(
        "shortcuts",
        "Use a shortcut",
        480.0,
        body,
        Vec::new(),
        overlay::close,
    )
}

/// The picture of an app, or a sign for one without.
pub fn icon(s: &State, url: &str, size: f32) -> El {
    let radius = size / 4.5;
    if !url.is_empty() {
        return messages::files::square(s, url, size, radius);
    }
    row()
        .size(size, size)
        .center()
        .radius(radius)
        .fill(theme::surface())
        .child(Icon::Apps.el(size * 0.6, theme::text()))
}

fn line(s: &State, at: usize, action: AppAction, active: bool) -> El {
    let color = |normal| if active { theme::on_color() } else { normal };
    let words = |words: &str, font, ink| {
        let words = text(words.to_owned()).font(font).color(color(ink));
        words.shrink().truncate()
    };
    let line = row()
        .key(row_key(at))
        .role("option")
        .label(format!("{}, {}", action.name, action.app_name))
        .a11y_selected(active)
        .cursor(Cursor::Pointer)
        .w_full()
        .h(52.0)
        .px(8.0)
        .gap(12.0)
        .center_y()
        .radius(6.0)
        .child(icon(s, &action.icon, 36.0))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(words(&action.name, theme::BODY_BOLD, theme::text()))
                .child(words(&action.app_name, theme::LABEL, theme::muted())),
        )
        .on_press(move |s: &mut State, tx: &mut Tx| run(s, &action, tx));
    if active {
        line.fill(theme::accent())
    } else {
        line.hover_fill(theme::hover())
    }
}

/// The window, for a picture of it.
pub fn scene(s: &mut State, tx: &mut Tx) {
    let on = s.here().and_then(|id| {
        let last = s.store().timeline(&id)?.messages.last()?.ts;
        Some((id, last))
    });
    open(s, on, tx);
}
