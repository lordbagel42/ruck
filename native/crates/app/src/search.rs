//! Message search and the list of all channels.

use rune::{Cx, El, col};
use taut_slack::engine::Event;

use crate::state::State;

#[derive(Default)]
pub struct Ui {}

/// A search answer arrived.
pub fn landed(_: &mut State, _: &Event) {}

pub fn view(_: &State, _: &mut Cx<State>) -> El {
    col().key("search")
}

pub fn browse(_: &State, _: &mut Cx<State>) -> El {
    col().key("browse")
}
