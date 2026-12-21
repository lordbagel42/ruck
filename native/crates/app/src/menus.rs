//! Menus for messages, people and conversations.

use rune::{Cx, El, el};

use crate::state::State;

#[derive(Default)]
pub struct Ui {}

pub fn view(_: &State, _: &mut Cx<State>) -> El {
    el().key("menus")
}
