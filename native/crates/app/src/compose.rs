//! The page that starts a message to people of the user's choice.

use rune::{Cx, El, Tx};

use crate::state::State;
use crate::switcher;

#[derive(Default)]
pub struct Ui {}

pub fn open(s: &mut State, tx: &mut Tx) {
    switcher::open_people(s, tx);
}

pub fn view(_: &State, page: El, _: &mut Cx<State>) -> El {
    page
}
