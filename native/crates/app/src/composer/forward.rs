//! The window that forwards a message to another conversation.

use rune::{Cx, El, TextEdit, Tx, col, row, spacer, text};
use taut_slack::body::{self, Block, Inline, Style};
use taut_slack::engine::Cmd;
use taut_slack::{Id, Ts};

use super::draft;
use crate::overlay::{self, Overlay};
use crate::place::{self, Place};
use crate::state::State;
use crate::switcher::Target;
use crate::ui::{self, Look};
use crate::{menus, messages, theme};

#[derive(Default)]
pub struct Ui {
    message: Option<(Id, Ts)>,
    to: Place,
    note: TextEdit,
}

pub fn open(s: &mut State, channel: &Id, ts: Ts, tx: &mut Tx) {
    s.composer.forward = Ui {
        message: Some((channel.clone(), ts)),
        note: draft::blank(),
        ..Ui::default()
    };
    tx.instant();
    overlay::push(s, Overlay::Forward);
}

fn send(s: &mut State, tx: &mut Tx) {
    let ui = &s.composer.forward;
    let (Some((channel, ts)), Some(to)) = (ui.message.clone(), ui.to.chosen.clone()) else {
        return;
    };
    let mut content = draft::read(&ui.note);
    let message = s.store().message(&channel, ts).cloned();
    // Slack shows the message under a link to it. The link itself has a space for its text.
    content.push(Block::Text(vec![Inline::Link {
        url: menus::link(s, &channel, message.as_deref()),
        label: Some(" ".to_owned()),
        style: Style::default(),
    }]));
    let (to, name) = match to {
        Target::Channel(id) => (id.clone(), s.channel_name(&id)),
        Target::User(id) => (id.clone(), s.user_name(&id)),
    };
    s.send(Cmd::Act {
        what: "forward the message",
        method: "chat.postMessage",
        params: vec![
            ("channel", to.to_string()),
            ("text", body::to_mrkdwn(&content)),
            ("blocks", body::to_blocks(&content).to_string()),
            ("unfurl_links", "true".to_owned()),
        ],
        refresh: None,
    });
    overlay::close(s, tx);
    s.toast(format!("Message forwarded to {name}"), tx);
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let ui = &s.composer.forward;
    let Some((channel, ts)) = &ui.message else {
        return col();
    };
    let message = s.store().message(channel, *ts).cloned();
    let preview = message.as_ref().map(|message| {
        let name = ui::author(s, message);
        let words = messages::body::plain(s, &message.body);
        let user = message.user.as_ref();
        let user = user.and_then(|id| s.store().user(id).cloned());
        col()
            .w_full()
            .padding(12.0)
            .gap(4.0)
            .radius(8.0)
            .border(1.0, theme::border())
            .child(
                row()
                    .gap(8.0)
                    .center_y()
                    .child(ui::avatar(&s.pictures, user.as_deref(), 20.0))
                    .child(text(name).font(theme::NAME).color(theme::text())),
            )
            .child(
                text(words)
                    .font(theme::BODY)
                    .color(theme::body())
                    .w_full()
                    .wrap()
                    .max_lines(4),
            )
            .child(
                text(format!(
                    "Posted in {} | {}",
                    ui::place_name(s, channel),
                    ui::when(*ts)
                ))
                .font(theme::LABEL)
                .color(theme::muted()),
            )
    });
    let note = super::rich_input(s, &ui.note)
        .key("forward-note")
        .label("Add a message")
        .placeholder("Add a message, if you’d like.", theme::faint())
        .w_full()
        .min_h(76.0)
        .max_h(160.0)
        .px(12.0)
        .py(8.0)
        .radius(8.0)
        .fill(theme::raised())
        .border(1.0, theme::input_edge())
        .on_edit_opt(|s: &mut State| Some(&mut s.composer.forward.note));
    let link = message.map(|message| menus::link(s, channel, Some(&message)));
    let ready = ui.to.chosen.is_some();
    let mut ok = ui::button("forward-ok", "Forward", Look::Primary);
    ok = if ready {
        ok.on_press(send)
    } else {
        ok.disabled(true).opacity(0.4)
    };
    ui::modal(
        "forward",
        "Forward this message",
        520.0,
        vec![
            place::view(
                s,
                &ui.to,
                "forward-to",
                "Search for channel or person",
                |s| &mut s.composer.forward.to,
            ),
            note,
        ]
        .into_iter()
        .chain(preview)
        .collect(),
        vec![
            ui::button("forward-link", "Copy Link", Look::Plain).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    tx.copy(link.clone().unwrap_or_default());
                    s.toast("Copied the link".to_owned(), tx);
                },
            ),
            spacer(),
            ok,
        ],
        overlay::close,
    )
}
