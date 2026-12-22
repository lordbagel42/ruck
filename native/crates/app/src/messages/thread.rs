//! A thread in the side pane, and the list of all threads.

use rune::{Cx, El, Tx, col};
use taut_slack::{Id, Ts};

use crate::state::State;

pub fn view(_: &State, _: &Id, _: Ts, _: &mut Cx<State>) -> El {
    col().key("thread").w(400.0).h_full()
}

/// Scrolls the open thread to a reply. It may still be loading.
pub fn show(_: &mut State, _: &Id, _: Ts, _: Ts, _: &mut Tx) {}

pub fn all(_: &State, _: &mut Cx<State>) -> El {
    col().key("threads")
}
