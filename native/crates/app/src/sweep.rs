//! Leaves the channels that the user did not open for a long time.

use std::rc::Rc;

use rune::{Align, El, Side, Tx, text};
use rustc_hash::{FxHashMap, FxHashSet};
use taut_slack::Id;

use crate::checklist::Checklist;
use crate::menus::{self, Item};
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::ui::{self, Look};
use crate::{sections, settings, theme, times};

const DAY: i64 = 86_400;
/// How long a list of channels stays right.
const FRESH: i64 = 600;
const AGES: [(i64, &str); 5] = [
    (30, "30 days"),
    (45, "45 days"),
    (91, "3 months"),
    (182, "6 months"),
    (365, "12 months"),
];

#[derive(Default)]
pub struct Ui {
    /// When the user last looked at each quiet channel.
    quiet: FxHashMap<Id, i64>,
    asked: i64,
    /// The least age that shows, as a place in [`AGES`].
    age: usize,
    private: bool,
    picked: FxHashSet<Id>,
    busy: bool,
    error: Option<String>,
}

const LIST: Checklist = Checklist {
    key: "sweep",
    get: |s| &s.sweep.picked,
    of: |s| &mut s.sweep.picked,
    note: |s, id| {
        let days = s
            .sweep
            .quiet
            .get(id)
            .map_or(0, |at| (times::now() - at) / DAY);
        let months = (days / 30).clamp(1, 12) as usize;
        let over = if days > 365 { "over " } else { "" };
        format!("Last viewed {over}{} ago", ui::count(months, "month"))
    },
};

/// Asks Slack for the quiet channels. The menu that offers them changes when the answer comes.
pub fn load(s: &mut State) {
    if times::now() - s.sweep.asked < FRESH {
        return;
    }
    s.sweep.asked = times::now();
    let before = times::now() - 30 * DAY;
    let params = vec![("max_ts", format!("{before}.000000"))];
    s.ask(
        "conversations.leave.recommendations",
        params,
        |s, result, tx| {
            // Without an answer there is nothing to offer.
            let Ok(found) = result else { return };
            let list = found["results"].as_array().into_iter().flatten();
            let quiet = list.filter_map(|one| {
                let seen = &one["last_read_abs"];
                let seen = seen
                    .as_f64()
                    .or_else(|| seen.as_str()?.parse().ok())
                    .filter(|seen| *seen > 0.0)?;
                Some((Id::new(one["id"].as_str()?), seen as i64))
            });
            let quiet = quiet.collect();
            {
                let store = s.store();
                let can_leave = |id: &Id| {
                    let channel = store.channel(id);
                    channel.is_some_and(|one| {
                        one.is_member && !one.is_general && !one.is_dm() && !one.is_archived
                    })
                };
                let mut kept: FxHashMap<Id, i64> = quiet;
                kept.retain(|id, _| can_leave(id));
                drop(store);
                s.sweep.quiet = kept;
            }
            if menus::is_open(s, "sidebar-settings") {
                overlay::close(s, tx);
                sections::open_settings(s, tx);
            }
        },
    );
}

pub fn is_empty(s: &State) -> bool {
    s.sweep.quiet.is_empty()
}

pub fn open(s: &mut State, _: &mut Tx) {
    let ui = &mut s.sweep;
    ui.picked.clear();
    ui.busy = false;
    ui.error = None;
    ui.private = false;
    // The longest time that has something to leave.
    let oldest = ui.quiet.values().min().copied().unwrap_or_default();
    let age = (times::now() - oldest) / DAY;
    ui.age = AGES
        .iter()
        .rposition(|(days, _)| age > *days)
        .unwrap_or(0)
        .min(2);
    overlay::push(s, Overlay::Sweep);
}

/// The channels that fit what the user chose, the oldest first.
fn shown(s: &State) -> Rc<[Id]> {
    let ui = &s.sweep;
    let last = times::now() - AGES[ui.age].0 * DAY;
    let store = s.store();
    let mut found: Vec<_> = ui
        .quiet
        .iter()
        .filter(|(id, seen)| {
            let private = |one: &taut_slack::model::Channel| {
                one.kind == taut_slack::model::ChannelKind::Private
            };
            **seen < last && (ui.private || !store.channel(id).is_some_and(private))
        })
        .collect();
    found.sort_by_key(|(id, seen)| (**seen, (*id).clone()));
    found.into_iter().map(|(id, _)| id.clone()).collect()
}

fn leave(s: &mut State, _: &mut Tx) {
    let ids: Vec<Id> = shown(s)
        .iter()
        .filter(|id| s.sweep.picked.contains(*id))
        .cloned()
        .collect();
    if ids.is_empty() || s.sweep.busy {
        return;
    }
    s.sweep.busy = true;
    s.sweep.error = None;
    let started = times::now();
    let list: Vec<_> = ids.iter().map(Id::to_string).collect();
    let params = vec![("channels", list.join(","))];
    s.ask("conversations.bulkLeave", params, move |s, result, tx| {
        s.sweep.busy = false;
        if let Err(error) = result {
            s.sweep.error = Some(format!("Could not leave the channels. {error}"));
            return;
        }
        for id in &ids {
            s.sweep.quiet.remove(id);
        }
        overlay::close(s, tx);
        let count = ids.len();
        let plural = if count == 1 { "" } else { "s" };
        let news = format!("With {count} fewer channel{plural}, your list is looking fresh.");
        let undo = move |s: &mut State, _: &mut Tx| {
            let params = vec![("timestamp", started.to_string())];
            s.ask("conversations.bulkRejoin", params, |s, result, tx| {
                if let Err(error) = result {
                    s.toast(format!("Could not join the channels again. {error}"), tx);
                }
            });
        };
        overlay::toast_with(s, news, Some(("Undo", Rc::new(undo))), tx);
    });
}

pub fn view(s: &State) -> El {
    let ui = &s.sweep;
    let words = |words: String| {
        text(words)
            .font(theme::BODY)
            .color(theme::text())
            .w_full()
            .wrap()
    };
    let mine = {
        let store = s.store();
        store
            .channels()
            .filter(|one| one.is_member && !one.is_dm())
            .count()
    };
    let ids = shown(s);
    let picked = ids.iter().filter(|id| ui.picked.contains(*id)).count();
    let age =
        ui::select("sweep-age", AGES[ui.age].1)
            .w(160.0)
            .on_press(|s: &mut State, tx: &mut Tx| {
                let now = s.sweep.age;
                let rows = AGES.iter().enumerate().map(|(at, (_, label))| {
                    Item::plain(*label, move |s, _| s.sweep.age = at)
                        .checked(at == now)
                        .into()
                });
                menus::show(s, rows.collect(), [0.0; 2], tx);
                menus::beside(s, "sweep-age", Side::Bottom, Align::Start);
            });
    let mut body = vec![
        words(format!(
            "You’re in {}! Let’s remove some channels from your sidebar that have been collecting dust.",
            ui::count(mine, "channel")
        )),
        rune::row()
            .w_full()
            .gap(12.0)
            .center_y()
            .child(
                text("Show channels I haven’t viewed in:")
                    .font(theme::BODY_BOLD)
                    .color(theme::text())
                    .shrink()
                    .wrap(),
            )
            .child(age),
        settings::option(
            "sweep-private",
            "Include private channels",
            "",
            ui.private,
            false,
        )
        .on_press(|s: &mut State| s.sweep.private = !s.sweep.private),
    ];
    if ids.is_empty() {
        body.push(words("No channel of yours is that old.".into()).color(theme::muted()));
    } else {
        let label = format!("Select all {}", ui::count(ids.len(), "channel"));
        body.push(LIST.all(s, &ids, &label));
        body.push(LIST.view(&ids, 260.0));
    }
    body.extend(ui.error.as_deref().map(ui::alert));
    let word = if ui.busy {
        "Leaving…"
    } else {
        "Leave channels"
    };
    let ok = ui::button("sweep-ok", word, Look::Primary);
    ui::modal(
        "sweep-window",
        "Leave your less active channels",
        560.0,
        body,
        vec![
            ui::button("sweep-cancel", "Cancel", Look::Plain).on_press(overlay::close),
            if ui.busy || picked == 0 {
                ui::off_button("sweep-ok", word)
            } else {
                ok.default_button().on_press(leave)
            },
        ],
        overlay::close,
    )
}

/// Opens the window once the channels are known, for a picture of it.
pub fn scene(s: &mut State, tx: &mut Tx) {
    load(s);
    open(s, tx);
}
