//! Picks an emoji for a reaction or for the message box.

use rune::{Cx, El, el};

use crate::state::State;

#[derive(Default)]
pub struct Ui {}

pub fn view(_: &State, _: &mut Cx<State>) -> El {
    el().key("emoji_picker")
}
