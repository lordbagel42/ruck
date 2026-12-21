//! Picks an emoji for a reaction or for the message box.

use rune::{Cx, El, Tx, el};
use taut_slack::{Id, Ts};

use crate::overlay::Overlay;
use crate::state::State;

/// Where the picked emoji goes.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Target {
    #[default]
    Composer,
    Reaction {
        channel: Id,
        ts: Ts,
    },
    Status,
}

#[derive(Default)]
pub struct Ui {
    pub target: Target,
    /// The key of the button that opened it.
    pub anchor: String,
}

pub fn open(s: &mut State, target: Target, anchor: impl Into<String>, _: &mut Tx) {
    s.emoji_picker.target = target;
    s.emoji_picker.anchor = anchor.into();
    s.overlay = Some(Overlay::EmojiPicker);
}

pub fn view(_: &State, _: &mut Cx<State>) -> El {
    el().key("emoji-picker")
}
