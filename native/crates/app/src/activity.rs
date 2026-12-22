//! Not built yet.

use rune::{El, col};

use crate::icons::Icon;
use crate::state::State;
use crate::{sidebar, ui};

#[derive(Default)]
pub struct Ui {}

impl Ui {
    pub fn is_unread(&self) -> bool {
        false
    }
}

pub fn open(_: &mut State) {}

pub fn view(s: &State) -> El {
    col()
        .child(sidebar::title(s, "Soon").padding(16.0))
        .child(ui::notice(
            Icon::Clock,
            "Not ready yet",
            "This list comes in the next build.",
        ))
}
