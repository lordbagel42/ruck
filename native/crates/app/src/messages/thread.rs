//! A thread in the side pane, and the list of all threads.

use rune::{Cx, El, col};
use taut_slack::{Id, Ts};

use crate::state::State;

pub fn view(_: &State, _: &Id, _: Ts, _: &mut Cx<State>) -> El {
    col().key("thread").w(400.0).h_full()
}

pub fn all(_: &State, _: &mut Cx<State>) -> El {
    col().key("threads")
}
