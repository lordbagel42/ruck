//! Not built yet.

use rune::{Cx, El, Tx};

use crate::icons::Icon;
use crate::state::{Page, State};
use crate::ui;

#[derive(Default)]
pub struct Ui {}

pub fn open(s: &mut State, tx: &mut Tx) {
    s.go(Page::Unreads, tx);
}

pub fn view(_: &State, _: &mut Cx<State>) -> El {
    ui::notice(
        Icon::Clock,
        "Not ready yet",
        "This page comes in the next build.",
    )
}
