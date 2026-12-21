//! Menus for messages, people and conversations.

use rune::{Cx, El, Tx, el};
use taut_slack::{Id, Ts};

use crate::overlay::Overlay;
use crate::state::State;

/// What the open menu acts on.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Message { channel: Id, ts: Ts },
    User(Id),
    Channel(Id),
}

#[derive(Default)]
pub struct Ui {
    pub target: Option<Target>,
    /// Where the menu opens, in window points.
    pub at: [f32; 2],
}

pub fn open(s: &mut State, target: Target, at: [f32; 2], _: &mut Tx) {
    s.menus.target = Some(target);
    s.menus.at = at;
    s.overlay = Some(Overlay::Menu);
}

pub fn view(_: &State, _: &mut Cx<State>) -> El {
    el().key("menu")
}
