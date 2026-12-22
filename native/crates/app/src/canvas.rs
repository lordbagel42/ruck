//! A canvas as a page or a tab.

use rune::{Cx, El, Tx};
use taut_slack::Id;

use crate::icons::Icon;
use crate::state::State;
use crate::ui;

pub fn open(_: &mut State, _: &Id, _: &mut Tx) {}

pub fn view(_: &State, _: &Id, _: &mut Cx<State>) -> El {
    ui::notice(
        Icon::Canvas,
        "Canvases are not ready yet",
        "This page comes in a later build.",
    )
}
