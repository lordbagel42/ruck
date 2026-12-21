//! The first screen, where nobody is signed in.

use rune::{Cx, El, col, text};

use crate::state::State;
use crate::theme;
use crate::ui::{Look, button};

#[derive(Default)]
pub struct Ui {
    pub error: Option<String>,
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    col()
        .key("sign-in")
        .w_full()
        .h_full()
        .center()
        .gap(16.0)
        .child(text("Taut").font(theme::TITLE).color(theme::STRONG))
        .child(
            button("test-workspace", "Open the test workspace", Look::Primary)
                .on_press(|s: &mut State| s.open_test_workspace(&taut_mock::Options::default())),
        )
        .children(
            s.sign_in
                .error
                .as_ref()
                .map(|error| text(error.clone()).font(theme::LABEL).color(theme::RED)),
        )
}
