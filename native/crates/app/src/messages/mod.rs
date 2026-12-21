//! The messages of a conversation.

pub mod thread;

use std::borrow::Cow;

use rune::{Cx, El, GrowthSpec, ScrollSpec, Tx, col, row, text};
use taut_slack::engine::Event;
use taut_slack::{Id, Ts, body};

use crate::state::State;
use crate::{theme, ui};

#[derive(Default)]
pub struct Ui {}

/// Something arrived and is in the store now.
pub fn landed(_: &mut State, _: &Event, _: &mut Tx) {}

/// Scrolls to a message and marks it for a moment. It may still be loading.
pub fn show(_: &mut State, _: &Id, _: Ts, _: &mut Tx) {}

pub fn view(s: &State, channel: &Id, _: &mut Cx<State>) -> El {
    let (count, version) = s.store().timeline(channel).map_or((0, 0), |timeline| {
        (timeline.messages.len(), timeline.version)
    });
    let (keys, rows) = (channel.clone(), channel.clone());
    col()
        .key(format!("messages-{channel}"))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec { stick_bottom: true })
        .child(
            col()
                .key("list")
                .w_full()
                .growth(GrowthSpec::default())
                .virtual_rows(
                    count,
                    64.0,
                    move |s: &State, at| {
                        let store = s.store();
                        let ts = store
                            .timeline(&keys)
                            .map(|timeline| timeline.messages[at].ts);
                        Cow::Owned(ts.unwrap_or_default().to_string())
                    },
                    move |s: &State, at| message(s, &rows, at),
                )
                .virtual_rows_version(version),
        )
}

fn message(s: &State, channel: &Id, at: usize) -> El {
    let message = s
        .store()
        .timeline(channel)
        .and_then(|timeline| timeline.messages.get(at).cloned());
    let Some(message) = message else { return row() };
    let id = message.user.clone().unwrap_or_default();
    let user = s.store().user(&id).cloned();
    let content = body::plain_text(&message.body, |_| "@".to_owned());
    row()
        .w_full()
        .px(20.0)
        .py(8.0)
        .gap(8.0)
        .hover_fill(theme::RAISED)
        .child(ui::avatar(&s.pictures, user.as_deref(), 36.0))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(
                    text(s.user_name(&id).to_string())
                        .font(theme::BODY_BOLD)
                        .color(theme::STRONG),
                )
                .child(
                    text(content)
                        .font(theme::BODY)
                        .color(theme::TEXT)
                        .w_full()
                        .wrap(),
                ),
        )
}
