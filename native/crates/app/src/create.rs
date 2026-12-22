//! The window that makes a channel.

use rune::{El, TextEdit, Tx, col, el, row, text};
use taut_slack::Id;

use crate::icons::Icon;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::ui::{self, Look};
use crate::{details, theme};

#[derive(Default)]
pub struct Ui {
    name: TextEdit,
    private: bool,
    error: Option<String>,
    busy: bool,
}

pub fn open(s: &mut State, tx: &mut Tx) {
    s.create = Ui::default();
    overlay::push(s, Overlay::CreateChannel);
    tx.focus_when_shown("channel-name", false);
}

/// The name as Slack keeps it.
fn clean(name: &str) -> String {
    let name = name.trim().trim_start_matches('#').to_lowercase();
    let plain = |c: char| {
        if c.is_whitespace() || c == '.' {
            '-'
        } else {
            c
        }
    };
    name.chars().map(plain).take(80).collect()
}

fn save(s: &mut State, _: &mut Tx) {
    let name = clean(&s.create.name.text);
    if name.is_empty() {
        s.create.error = Some("Give the channel a name.".into());
        return;
    }
    s.create.busy = true;
    s.create.error = None;
    let params = vec![("name", name), ("is_private", s.create.private.to_string())];
    s.ask("conversations.create", params, |s, result, tx| {
        s.create.busy = false;
        match result {
            Ok(made) => {
                let Some(id) = made["channel"]["id"].as_str().map(Id::new) else {
                    return;
                };
                if let Some(channel) = taut_slack::model::Channel::from_json(&made["channel"]) {
                    let event = taut_slack::engine::Event::Channel(Box::new(channel));
                    s.store_mut().apply(event, std::time::Instant::now());
                }
                overlay::close(s, tx);
                s.open_channel(&id, tx);
                details::open(s, &id, details::Tab::Members, tx);
            }
            Err(error) => {
                s.create.error = Some(match error.as_str() {
                    e if e.contains("name_taken") => "A channel has this name already.".into(),
                    e if e.contains("invalid_name") => {
                        "Use only letters, numbers, hyphens and underscores.".into()
                    }
                    e if e.contains("restricted_action") => {
                        "This workspace does not let you make channels.".into()
                    }
                    _ => error,
                });
            }
        }
    });
}

pub fn view(s: &State) -> El {
    let ui = &s.create;
    let choice = |key: &'static str, label: &str, detail: &str, private: bool| {
        let on = ui.private == private;
        let ring = el().size(16.0, 16.0).radius(8.0).center();
        let ring = if on {
            ring.fill(theme::accent())
                .child(el().size(6.0, 6.0).radius(3.0).fill(theme::on_color()))
        } else {
            ring.border(1.0, theme::input_edge())
        };
        row()
            .key(key)
            .role("radio")
            .label(label)
            .checked(on)
            .focusable(true)
            .press_on_return()
            .cursor(rune::Cursor::Pointer)
            .w_full()
            .py(4.0)
            .gap(10.0)
            .items_start()
            .on_press(move |s: &mut State| s.create.private = private)
            .child(ring.mt(3.0))
            .child(
                col()
                    .shrink()
                    .child(text(label).font(theme::BODY).color(theme::text()))
                    .child(text(detail).font(theme::LABEL).color(theme::muted()).wrap()),
            )
    };
    let team = s.store().team.name.clone();
    let error = ui.error.clone().map(|error| {
        row()
            .role("alert")
            .gap(6.0)
            .center_y()
            .child(Icon::Alert.el(16.0, theme::danger()))
            .child(
                text(error)
                    .font(theme::LABEL)
                    .color(theme::danger())
                    .shrink()
                    .wrap(),
            )
    });
    let mut body = vec![ui::labeled_field(
        "channel-name",
        "Name",
        "e.g. plan-budget",
        &ui.name,
        |s| Some(&mut s.create.name),
    )];
    body.extend(error);
    body.push(
        text("Channels are where conversations happen around a topic. Use a name that is easy to find and understand.")
            .font(theme::LABEL)
            .color(theme::muted())
            .wrap(),
    );
    body.push(
        col()
            .w_full()
            .gap(4.0)
            .child(
                text("Visibility")
                    .font(theme::BODY_BOLD)
                    .color(theme::text()),
            )
            .child(choice(
                "channel-public",
                "Public",
                &format!("Anyone in {team} can find it"),
                false,
            ))
            .child(choice(
                "channel-private",
                "Private",
                "Only people who are invited can find it",
                true,
            )),
    );
    let ok = if ui.busy { "Creating…" } else { "Create" };
    ui::modal(
        "create-channel",
        "Create a channel",
        520.0,
        body,
        vec![
            ui::button("create-cancel", "Cancel", Look::Plain).on_press(overlay::close),
            ui::button("create-save", ok, Look::Primary)
                .disabled(ui.busy)
                .default_button()
                .on_press(save),
        ],
        overlay::close,
    )
}
