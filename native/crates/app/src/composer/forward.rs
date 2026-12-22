//! The window that forwards a message to another conversation.

use rune::{Cx, El, Tx, col, row, spacer, text};
use taut_slack::body::{self, Block, Inline, Style};
use taut_slack::engine::Cmd;
use taut_slack::{Id, Ts};

use crate::overlay::{self, Overlay};
use crate::place::{self, Place};
use crate::state::State;
use crate::switcher::Target;
use crate::ui::{self, Look};
use crate::{menus, messages, theme};

#[derive(Default)]
pub struct Ui {
    message: Option<(Id, Ts)>,
    /// Something else with an address: what it is called, and where it is.
    link: Option<(String, String)>,
    to: Place,
}

pub fn open(s: &mut State, channel: &Id, ts: Ts, tx: &mut Tx) {
    s.composer.forward = Ui {
        message: Some((channel.clone(), ts)),
        ..Ui::default()
    };
    super::start_note(s, channel);
    tx.instant();
    overlay::push(s, Overlay::Forward);
}

/// Shares something that has an address, such as an item of a list.
pub fn open_link(s: &mut State, title: &str, url: String, tx: &mut Tx) {
    s.composer.forward = Ui {
        link: Some((title.to_owned(), url)),
        ..Ui::default()
    };
    let store = s.store();
    let near = store.channels().find(|channel| channel.is_member);
    let near = near.map(|channel| channel.id.clone()).unwrap_or_default();
    drop(store);
    super::start_note(s, &near);
    tx.instant();
    overlay::push(s, Overlay::Forward);
}

fn send(s: &mut State, tx: &mut Tx) {
    let ui = &s.composer.forward;
    let Some(to) = ui.to.chosen.clone() else {
        return;
    };
    let link = match (&ui.message, &ui.link) {
        (Some((channel, ts)), _) => {
            let message = s.store().message(channel, *ts).cloned();
            // Slack shows the message under a link to it. The link itself has a space for its text.
            (menus::link(s, channel, message.as_deref()), " ".to_owned())
        }
        (None, Some((title, url))) => (url.clone(), title.clone()),
        (None, None) => return,
    };
    let is_message = ui.message.is_some();
    let mut content = super::take_note(s);
    content.push(Block::Text(vec![Inline::Link {
        url: link.0,
        label: Some(link.1),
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
    let done = if is_message {
        "Message forwarded to"
    } else {
        "Shared with"
    };
    s.toast(format!("{done} {name}"), tx);
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let ui = &s.composer.forward;
    let Some((channel, ts)) = &ui.message else {
        return ui
            .link
            .as_ref()
            .map_or_else(col, |(title, url)| window(ui, s, None, title, url));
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
    let link = message.map(|message| menus::link(s, channel, Some(&message)));
    let title = "Forward this message";
    window(ui, s, preview, title, &link.unwrap_or_default())
}

fn window(ui: &Ui, s: &State, preview: Option<El>, title: &str, link: &str) -> El {
    let ready = ui.to.chosen.is_some();
    let (ok, title) = match ui.message {
        Some(_) => ("Forward", title.to_owned()),
        None => ("Share", format!("Share {title}")),
    };
    let mut ok = ui::button("forward-ok", ok, Look::Primary);
    let link = link.to_owned();
    ok = if ready {
        ok.on_press(send)
    } else {
        ok.disabled(true).opacity(0.4)
    };
    ui::modal(
        "forward",
        &title,
        520.0,
        vec![
            place::view(
                s,
                &ui.to,
                "forward-to",
                "Search for channel or person",
                |s| &mut s.composer.forward.to,
            ),
            super::note_view(s),
        ]
        .into_iter()
        .chain(preview)
        .collect(),
        vec![
            ui::button("forward-link", "Copy Link", Look::Plain).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    tx.copy(link.clone());
                    s.toast("Copied the link".to_owned(), tx);
                },
            ),
            spacer(),
            ok,
        ],
        |s: &mut State, tx: &mut Tx| {
            super::take_note(s);
            overlay::close(s, tx);
        },
    )
}
