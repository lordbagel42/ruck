//! The address that turns emails into messages.

use std::rc::Rc;

use rune::{Cursor, Cx, El, Tx, col, el, row, text};
use serde_json::Value;

use super::words;
use crate::overlay::{self, Confirm};
use crate::state::State;
use crate::theme;
use crate::ui::{self, Look};

#[derive(Clone, PartialEq)]
pub struct Address {
    id: String,
    email: String,
}

fn read(value: &Value) -> Option<Address> {
    let id = &value["token_id"];
    Some(Address {
        id: id.as_str().map_or_else(|| id.to_string(), str::to_owned),
        email: value["email_address"].as_str()?.to_owned(),
    })
}

/// Asks Slack which addresses there are. It says `no_emailtoken` where there is none.
pub fn load(s: &mut State) {
    let before = s.settings.addresses.clone();
    s.ask("users.emailtoken.get", Vec::new(), move |s, answer, _| {
        // The user made or deleted one in the meantime, which this answer does not know.
        if s.settings.addresses != before {
            return;
        }
        let list = answer.ok().and_then(|answer| {
            let list = answer["email_forwarding_addresses"].as_array()?;
            Some(list.iter().filter_map(read).collect())
        });
        s.settings.addresses = list.unwrap_or_default();
    });
}

fn create(s: &mut State, _: &mut Tx) {
    s.ask(
        "users.emailtoken.create",
        Vec::new(),
        |s, answer, tx| match answer.as_ref().map(read) {
            Ok(Some(address)) => s.settings.addresses = vec![address],
            _ => s.toast("Slack gave no address. Try again later.".into(), tx),
        },
    );
}

fn ask_delete(s: &mut State, address: &Address) {
    let id = address.id.clone();
    let confirm = Confirm {
        title: "This address will be permanently deleted".into(),
        text: format!(
            "The address {} will no longer work. If you’d like, you can always request a new forwarding address.",
            address.email
        ),
        ok: "Disable Address".into(),
        danger: true,
        run: Rc::new(move |s, _| {
            let params = vec![("email_token_id", id.clone())];
            let id = id.clone();
            s.ask("users.emailtoken.delete", params, move |s, answer, tx| {
                if answer.is_ok() {
                    s.settings.addresses.retain(|address| address.id != id);
                } else {
                    s.toast("The address is not deleted. Try again later.".into(), tx);
                }
            });
        }),
    };
    overlay::confirm(s, confirm);
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    if s.settings.addresses.is_empty() {
        return ui::button("get-address", "Get a Forwarding Address", Look::Plain)
            .w_fit()
            .on_press(create);
    }
    let line = |address: &Address| {
        let (copied, gone) = (address.email.clone(), address.clone());
        col()
            .w_full()
            .gap(8.0)
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(
                        el().grow(1.0)
                            .shrink()
                            .h(36.0)
                            .px(12.0)
                            .center_y()
                            .radius(8.0)
                            .border(1.0, theme::input_edge())
                            .child(
                                text(address.email.clone())
                                    .font(theme::BODY)
                                    .color(theme::text())
                                    .selectable(true)
                                    .truncate(),
                            ),
                    )
                    .child(
                        ui::button("copy-address", "Copy", Look::Plain)
                            .help("Copy email address")
                            .on_press(move |s: &mut State, tx: &mut Tx| {
                                tx.copy(format!("Send to Slack <{copied}>"));
                                s.toast("Copied!".into(), tx);
                            }),
                    ),
            )
            .child(
                el().key("disable-address")
                    .role("button")
                    .label("Disable this address")
                    .focusable(true)
                    .press_on_return()
                    .cursor(Cursor::Pointer)
                    .w_fit()
                    .on_press(move |s: &mut State| ask_delete(s, &gone))
                    .child(words("Disable this address", theme::link(), false)),
            )
    };
    col()
        .w_full()
        .gap(16.0)
        .children(s.settings.addresses.iter().map(line))
}
