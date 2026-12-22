//! A list of conversations with boxes, in a dialog.

use std::rc::Rc;

use rune::{Cursor, El, GrowthSpec, ScrollSpec, col, row, text};
use rustc_hash::FxHashSet;
use taut_slack::Id;

use crate::state::State;
use crate::{settings, sidebar, theme};

const ROW: f32 = 32.0;

/// Where the list keeps its boxes.
#[derive(Clone, Copy)]
pub struct Checklist {
    pub key: &'static str,
    pub get: fn(&State) -> &FxHashSet<Id>,
    pub of: fn(&mut State) -> &mut FxHashSet<Id>,
    /// What stands at the end of a line.
    pub note: fn(&State, &Id) -> String,
}

impl Checklist {
    /// A box for all of them.
    pub fn all(self, s: &State, ids: &Rc<[Id]>, label: &str) -> El {
        let picked = (self.get)(s);
        let on = !ids.is_empty() && ids.iter().all(|id| picked.contains(id));
        let ids = ids.clone();
        settings::option(format!("{}-all", self.key), label, "", on, false).on_press(
            move |s: &mut State| {
                let picked = (self.of)(s);
                for id in &*ids {
                    if on {
                        picked.remove(id);
                    } else {
                        picked.insert(id.clone());
                    }
                }
            },
        )
    }

    /// The lines, at most `most` points high.
    pub fn view(self, ids: &Rc<[Id]>, most: f32) -> El {
        let version = ids.len() as u64;
        let (keys, rows) = (ids.clone(), ids.clone());
        let list = col()
            .key(self.key)
            .role("list")
            .w_full()
            .growth(GrowthSpec::default())
            .virtual_rows(
                ids.len(),
                ROW,
                move |_: &State, at| format!("{}-{}", self.key, keys[at]).into(),
                move |s: &State, at| self.line(s, &rows[at]),
            )
            .virtual_rows_version(version);
        let height = (ids.len() as f32 * ROW + 18.0).min(most);
        col()
            .w_full()
            .h(height)
            .min_h(height)
            .py(8.0)
            .radius(8.0)
            .border(1.0, theme::input_edge())
            .child(
                col()
                    .key(format!("{}-scroll", self.key))
                    .w_full()
                    .h_full()
                    .min_h(0.0)
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(list),
            )
    }

    fn line(self, s: &State, id: &Id) -> El {
        let store = s.store();
        let channel = store.channel(id).cloned();
        drop(store);
        let on = (self.get)(s).contains(id);
        let name = s.channel_name(id).to_string();
        let (id, note) = (id.clone(), (self.note)(s, id));
        row()
            .key(format!("{}-{id}", self.key))
            .role("checkbox")
            .label(name.clone())
            .checked(on)
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .w_full()
            .h(ROW)
            .px(12.0)
            .gap(8.0)
            .center_y()
            .hover_fill(theme::hover())
            .on_press(move |s: &mut State| {
                let picked = (self.of)(s);
                if !picked.remove(&id) {
                    picked.insert(id.clone());
                }
            })
            .child(settings::mark(on, false, true).mr(8.0))
            .children(channel.map(|channel| sidebar::channel_mark(s, &channel, theme::text())))
            .child(
                text(name)
                    .font(theme::BODY_BOLD)
                    .color(theme::text())
                    .grow(1.0)
                    .shrink()
                    .truncate(),
            )
            .children(
                (!note.is_empty()).then(|| text(note).font(theme::LABEL).color(theme::muted())),
            )
    }
}
