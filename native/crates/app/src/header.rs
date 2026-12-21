//! The bar over a conversation.

use rune::{Cx, El, row, text};
use taut_slack::Id;

use crate::state::State;
use crate::theme;

pub fn view(s: &State, channel: &Id, _: &mut Cx<State>) -> El {
    row()
        .key("header")
        .w_full()
        .h(50.0)
        .px(20.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::BORDER)
        .child(
            text(s.channel_name(channel).to_string())
                .role("heading")
                .font(theme::TITLE)
                .color(theme::STRONG),
        )
}
