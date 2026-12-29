//! A line that takes people and channels as pills, with suggestions under it.

use ruck_slack::Id;
use rune::{Align, Cursor, El, Key, KeyEvent, Side, TextEdit, Tx, row, text, text_input};

use crate::icons::Icon;
use crate::state::State;
use crate::switcher::{self, Target};
use crate::{theme, ui};

const SHOWN: usize = 30;

#[derive(Default)]
pub struct Picker {
    pub find: TextEdit,
    pub to: Vec<Target>,
    at: usize,
}

impl Picker {
    pub fn people(&self) -> Vec<Id> {
        let users = self.to.iter().filter_map(|target| match target {
            Target::User(user) => Some(user.clone()),
            Target::Channel(_) => None,
        });
        users.collect()
    }
}

/// Where a picker lives and what it takes.
#[derive(Clone, Copy)]
pub struct Spec {
    /// The key of the text field.
    pub key: &'static str,
    pub label: &'static str,
    pub get: fn(&State) -> &Picker,
    pub of: fn(&mut State) -> &mut Picker,
    pub allow: fn(&State, &Target) -> bool,
    pub changed: fn(&mut State, &mut Tx),
}

impl Spec {
    fn found(self, s: &State) -> Vec<Target> {
        let picker = (self.get)(s);
        let query = picker.find.text.trim().trim_start_matches(['#', '@']);
        let mut found = switcher::matching(s, &query.to_lowercase(), |target| {
            !picker.to.contains(target) && (self.allow)(s, target)
        });
        found.truncate(SHOWN);
        found
    }

    fn row_key(self, at: usize) -> String {
        format!("{}-{at}", self.key)
    }

    fn choose(self, s: &mut State, target: Target, tx: &mut Tx) {
        let picker = (self.of)(s);
        picker.find = TextEdit::default();
        picker.at = 0;
        picker.to.push(target);
        (self.changed)(s, tx);
        tx.focus(self.key, false);
    }

    fn on_key(self, s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
        let picker = (self.of)(s);
        if picker.find.text.is_empty() {
            if event.key == Key::Backspace && picker.to.pop().is_some() {
                (self.changed)(s, tx);
                return true;
            }
            return false;
        }
        let at = picker.at;
        let found = self.found(s);
        if found.is_empty() {
            // Nobody has this name. The key must not send the form.
            return event.key == Key::Enter;
        }
        let at = at.min(found.len() - 1);
        let next = match event.key {
            Key::Down => (at + 1) % found.len(),
            Key::Up => (at + found.len() - 1) % found.len(),
            Key::Enter | Key::Tab => {
                self.choose(s, found[at].clone(), tx);
                return true;
            }
            Key::Escape => {
                (self.of)(s).find = TextEdit::default();
                return true;
            }
            _ => return false,
        };
        (self.of)(s).at = next;
        tx.scroll_into_view(self.row_key(next));
        true
    }

    /// The pills and the field after them.
    pub fn line(self, s: &State, hint: &str) -> El {
        let picker = (self.get)(s);
        let pills = picker.to.iter().enumerate().map(|(at, target)| {
            let (name, _) = switcher::label(s, target);
            row()
                .key(format!("{}-pill-{at}", self.key))
                .h(28.0)
                .pl(4.0)
                .pr(2.0)
                .gap(6.0)
                .center_y()
                .radius(6.0)
                .fill(theme::link_wash())
                .child(switcher::mark(s, target, theme::link()))
                .child(text(name).font(theme::BODY_BOLD).color(theme::link()))
                .child(
                    ui::plain_button(format!("{}-drop-{at}", self.key), "Remove")
                        .size(20.0, 20.0)
                        .hover_fill(theme::hover())
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            (self.of)(s).to.remove(at);
                            (self.changed)(s, tx);
                            tx.focus(self.key, false);
                        })
                        .child(Icon::Close.el(14.0, theme::link())),
                )
        });
        row()
            .key(format!("{}-line", self.key))
            .w_full()
            .gap(6.0)
            .center_y()
            .flex_wrap()
            // The field would take the return key for itself.
            .on_key_preview(move |s: &mut State, event: &KeyEvent, tx: &mut Tx| {
                self.on_key(s, event, tx)
            })
            .children(pills)
            .child(
                text_input(&picker.find, theme::BODY)
                    .key(self.key)
                    .label(self.label)
                    .single_line()
                    .placeholder(hint, theme::faint())
                    .color(theme::text())
                    .grow(1.0)
                    .min_w(180.0)
                    .h(30.0)
                    .align_y(Align::Center)
                    .no_focus_ring()
                    .active_descendant(self.row_key(picker.at))
                    .on_edit(move |s: &mut State| {
                        let picker = (self.of)(s);
                        picker.at = 0;
                        &mut picker.find
                    }),
            )
    }

    /// The same in a box, for a dialog.
    pub fn field(self, s: &State, hint: &str) -> El {
        self.line(s, hint)
            .min_h(40.0)
            .px(10.0)
            .py(4.0)
            .radius(8.0)
            .border(1.0, theme::input_edge())
            .focus_within_ring(1.0, -1.0, theme::link())
            .child(ui::glow(self.key))
    }

    /// The field in a dialog, with its suggestions in the popup layer so that the dialog's
    /// scrolling body does not clip them.
    pub fn field_in_modal(self, s: &State, hint: &str, width: f32) -> El {
        let field = self.field(s, hint);
        match self.list(s, width) {
            Some(list) => field.portal(crate::overlay::POPUPS, list),
            None => field,
        }
    }

    /// The suggestions, while the user types.
    pub fn list(self, s: &State, width: f32) -> Option<El> {
        let picker = (self.get)(s);
        if picker.find.text.trim().is_empty() {
            return None;
        }
        let found = self.found(s);
        let at = picker.at.min(found.len().saturating_sub(1));
        let list = ui::surface(rune::col())
            .key(format!("{}-list", self.key))
            .anchored(
                format!("{}-line", self.key),
                Side::Bottom,
                Align::Start,
                8.0,
            )
            .w(width)
            .max_h(320.0)
            .min_h(0.0)
            .py(8.0);
        if found.is_empty() {
            let none = text("Nobody and nothing has this name")
                .font(theme::BODY)
                .color(theme::muted())
                .px(20.0)
                .py(6.0);
            return Some(list.child(none));
        }
        let rows = found.into_iter().enumerate();
        Some(
            list.child(
                ui::scroller(format!("{}-scroll", self.key))
                    .role("listbox")
                    .children(rows.map(|(row, target)| self.suggestion(s, row, target, row == at))),
            ),
        )
    }

    fn suggestion(self, s: &State, at: usize, target: Target, here: bool) -> El {
        let (name, detail) = switcher::label(s, &target);
        let (color, faint) = if here {
            (theme::on_color(), theme::on_color())
        } else {
            (theme::text(), theme::muted())
        };
        let mark = switcher::mark(s, &target, color);
        let line = row()
            .key(self.row_key(at))
            .role("option")
            .label(name.clone())
            .cursor(Cursor::Pointer)
            .w_full()
            .h(36.0)
            .px(20.0)
            .gap(8.0)
            .center_y()
            .on_hover(move |s: &mut State| (self.of)(s).at = at)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                self.choose(s, target.clone(), tx);
            })
            .child(mark)
            .child(text(name).font(theme::BODY_BOLD).color(color))
            .child(
                text(detail)
                    .font(theme::BODY)
                    .color(faint)
                    .shrink()
                    .truncate(),
            );
        if here {
            line.fill(theme::selected())
        } else {
            line
        }
    }
}
