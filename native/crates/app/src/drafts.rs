//! Not built yet.

use rune::{Cx, El, Tx};

use crate::icons::Icon;
use crate::state::{Page, State};
use crate::ui;

#[derive(Default)]
pub struct Ui {}

impl Ui {
    pub fn count(&self) -> usize {
        0
    }
}

pub fn open(s: &mut State, tx: &mut Tx) {
    s.go(Page::Drafts, tx);
}

pub fn view(_: &State, _: &mut Cx<State>) -> El {
    ui::notice(
        Icon::Clock,
        "Not ready yet",
        "This page comes in the next build.",
    )
}
