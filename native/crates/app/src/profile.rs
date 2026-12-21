//! A person's profile in the side pane.

use rune::{Cx, El, col};
use taut_slack::Id;

use crate::state::State;

#[derive(Default)]
pub struct Ui {}

pub fn view(_: &State, _: &Id, _: &mut Cx<State>) -> El {
    col().key("profile").w(380.0).h_full()
}
