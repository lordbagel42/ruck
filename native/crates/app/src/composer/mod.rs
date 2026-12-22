//! The message box.

use rune::{Cx, El, TextEdit, Tx, col, text_input};
use taut_slack::{Id, Ts, body};

use crate::state::State;
use crate::theme;

#[derive(Default)]
pub struct Ui {
    pub text: TextEdit,
}

/// Another conversation opened.
pub fn opened(_: &mut State, tx: &mut Tx) {
    tx.focus("composer", false);
}

/// Puts text at the caret.
pub fn insert(s: &mut State, text: &str, _: &mut Tx) {
    s.composer.text.insert(text);
}

/// Starts to edit one of the user's own messages.
pub fn edit(_: &mut State, _: &Id, _: Ts, _: &mut Tx) {}

/// The message box of a conversation, or of a thread in it.
pub fn view(s: &State, channel: &Id, thread: Option<Ts>, _: &mut Cx<State>) -> El {
    let target = channel.clone();
    col().w_full().px(20.0).pb(20.0).child(
        text_input(&s.composer.text, theme::BODY)
            .key("composer")
            .label("Message")
            .color(theme::text())
            .placeholder(
                format!("Message {}", s.channel_name(channel)),
                theme::muted(),
            )
            .w_full()
            .h(42.0)
            .px(12.0)
            .radius(8.0)
            .border(1.0, theme::border())
            .on_edit(|s: &mut State| &mut s.composer.text)
            .on_submit(move |s: &mut State, _: &mut Tx| {
                let text = body::escape(s.composer.text.text.trim());
                if !text.is_empty() {
                    s.composer.text.replace_text("");
                    s.send_text(target.clone(), thread, text);
                }
            }),
    )
}
