//! Hides what a person writes.

use rune::{Cursor, El, Tx, row, text};
use taut_slack::Id;

use crate::icons::Icon;
use crate::overlay;
use crate::state::State;
use crate::ui::{self, Look};
use crate::{settings, theme};

fn hide(s: &mut State, user: &Id, tx: &mut Tx) {
    overlay::close(s, tx);
    let name = s.user_name(user);
    let cmds = s.store_mut().set_hidden(user, true);
    for cmd in cmds {
        s.send(cmd);
    }
    s.toast(format!("You hid {name}"), tx);
}

pub fn unhide(s: &mut State, user: &Id, tx: &mut Tx) {
    let cmds = s.store_mut().set_hidden(user, false);
    for cmd in cmds {
        s.send(cmd);
    }
    let name = s.user_name(user);
    s.toast(format!("You see {name} again"), tx);
}

/// Says what happens, and asks.
pub fn view(s: &State, user: &Id) -> El {
    let name = s.store().user(user).map(|user| user.full_name().to_owned());
    let line = |icon: Icon, words: El| {
        row()
            .w_full()
            .gap(16.0)
            .center_y()
            .child(icon.el(24.0, theme::body()))
            .child(words)
    };
    let words = |words: &str| text(words).font(theme::BODY).color(theme::body());
    let later = row()
        .child(words("You can always unhide them later in "))
        .child(
            words("preferences")
                .key("hide-preferences")
                .role("link")
                .color(theme::link())
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut State, tx: &mut Tx| {
                    overlay::close(s, tx);
                    settings::open(s, "Privacy & visibility");
                }),
        )
        .child(words("."));
    let id = user.clone();
    ui::modal(
        "hide",
        &format!("Hide {}?", name.unwrap_or_default()),
        502.0,
        vec![
            line(
                Icon::PersonOff,
                words("Their messages in channels will be hidden from you, and you won’t be notified when they mention or DM you.")
                    .shrink()
                    .wrap(),
            ),
            line(Icon::Gear, later),
            line(
                Icon::BellOff,
                words("They won’t be notified that you’ve hidden them."),
            ),
        ],
        vec![
            ui::button("hide-cancel", "Cancel", Look::Plain)
                .autofocus()
                .on_press(overlay::close),
            ui::button("hide-ok", "Hide This Person", Look::Danger)
                .on_press(move |s: &mut State, tx: &mut Tx| hide(s, &id, tx)),
        ],
        overlay::close,
    )
}
