//! The window that forwards a message to another conversation.

use std::time::Instant;

use rune::{Cx, El, Tx, col, row, spacer, text};
use serde_json::json;
use taut_slack::body::{self, Block, Inline, Style};
use taut_slack::engine::{Cmd, Event};
use taut_slack::model::{Channel, Message};
use taut_slack::{Id, Ts, store};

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
    /// A person to introduce.
    contact: Option<Id>,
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
    start(
        s,
        Ui {
            link: Some((title.to_owned(), url)),
            ..Ui::default()
        },
        tx,
    );
}

/// Introduces a person to others.
pub fn open_contact(s: &mut State, user: &Id, tx: &mut Tx) {
    start(
        s,
        Ui {
            contact: Some(user.clone()),
            ..Ui::default()
        },
        tx,
    );
}

/// Opens the window for something that no conversation holds.
fn start(s: &mut State, ui: Ui, tx: &mut Tx) {
    s.composer.forward = ui;
    let store = s.store();
    let near = store.channels().find(|channel| channel.is_member);
    let near = near.map(|channel| channel.id.clone()).unwrap_or_default();
    drop(store);
    super::start_note(s, &near);
    tx.instant();
    overlay::push(s, Overlay::Forward);
}

pub fn send(s: &mut State, tx: &mut Tx) {
    let ui = &s.composer.forward;
    let Some(to) = ui.to.chosen.clone() else {
        return;
    };
    let (message, contact, link) = (ui.message.clone(), ui.contact.clone(), ui.link.clone());
    if message.is_none() && contact.is_none() && link.is_none() {
        return;
    }
    let mut content = super::take_note(s);
    if let (Some((title, url)), None) = (link, &contact) {
        content.push(Block::Text(vec![Inline::Link {
            url,
            label: Some(title),
            style: Style::default(),
        }]));
    }
    let is_message = message.is_some();
    let mut params = vec![("text", body::to_mrkdwn(&content))];
    if !content.is_empty() {
        params.push(("blocks", body::to_blocks(&content).to_string()));
    }
    if let Some(user) = &contact {
        let card = json!({"type": "contact_card", "contact_user_id": user});
        let card = json!([{"hide_color": true, "blocks": [card]}]);
        params.push(("attachments", card.to_string()));
    }
    let share = move |s: &mut State, to: &str| {
        let Some((channel, ts)) = message else {
            params.push(("channel", to.to_owned()));
            params.push(("unfurl_links", "true".to_owned()));
            return s.send(Cmd::Act {
                what: "share it",
                method: "chat.postMessage",
                params,
                refresh: None,
            });
        };
        params.extend([
            ("channel", channel.to_string()),
            ("timestamp", ts.to_string()),
            ("share_channel", to.to_owned()),
            ("client_msg_id", store::client_msg_id()),
        ]);
        let to = Id::from(to);
        // As in Slack, the user then sees the message in its new place.
        s.ask(
            "chat.shareMessage",
            params,
            move |s, shared, tx| match shared
                .map(|shared| shared["ts"].as_str().and_then(Ts::parse))
            {
                Ok(Some(ts)) => s.open_message(&to, ts, tx),
                Ok(None) => s.open_channel(&to, tx),
                Err(error) => s.toast(format!("Could not forward the message. {error}"), tx),
            },
        );
    };
    let (known, name) = match &to {
        Target::Channel(id) => (Some(id.clone()), s.channel_name(id)),
        Target::User(id) => (s.direct_with(std::slice::from_ref(id)), s.user_name(id)),
    };
    match (known, to) {
        (Some(channel), _) | (None, Target::Channel(channel)) => share(s, &channel),
        // Slack shares into a conversation, and the user has none with this person yet.
        (None, Target::User(user)) => {
            let who = vec![
                ("users", user.to_string()),
                ("return_im", "true".to_owned()),
            ];
            s.ask("conversations.open", who, |s, opened, tx| {
                match opened.map(|opened| Channel::from_json(&opened["channel"])) {
                    Ok(Some(mut channel)) => {
                        channel.is_member = true;
                        channel.is_open = true;
                        let id = channel.id.clone();
                        let event = Event::Channel(Box::new(channel));
                        s.store_mut().apply(event, Instant::now());
                        share(s, id.as_str());
                    }
                    Ok(None) => s.toast("Slack did not open the conversation".to_owned(), tx),
                    Err(error) => s.toast(format!("Could not open the conversation. {error}"), tx),
                }
            });
        }
    }
    overlay::close(s, tx);
    let done = if is_message {
        "Message forwarded to"
    } else {
        "Shared with"
    };
    s.toast(format!("{done} {name}"), tx);
}

/// A message in a window that is about it: who wrote it, the first lines, where and when.
pub fn quoted(s: &State, channel: &Id, message: &Message) -> El {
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
                ui::when(message.ts)
            ))
            .font(theme::LABEL)
            .color(theme::muted()),
        )
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let ui = &s.composer.forward;
    if let Some(user) = &ui.contact {
        return contact(s, ui, user);
    }
    let Some((channel, ts)) = &ui.message else {
        return ui
            .link
            .as_ref()
            .map_or_else(col, |(title, url)| window(ui, s, None, title, url));
    };
    let message = s.store().message(channel, *ts).cloned();
    let preview = message.as_ref();
    let preview = preview.map(|message| quoted(s, channel, message));
    let link = message.map(|message| menus::link(s, channel, Some(&message)));
    let title = "Forward this message";
    window(ui, s, preview, title, &link.unwrap_or_default())
}

fn contact(s: &State, ui: &Ui, user: &Id) -> El {
    let about = format!(
        "When you share someone’s contact info, others can message them directly — even if they’re from another company. {} will see you’ve introduced them.",
        s.user_name(user)
    );
    let about = text(about).font(theme::BODY).color(theme::body()).w_full();
    ui::modal(
        "share-contact",
        "Share contact",
        520.0,
        vec![
            about.wrap(),
            to_field(s, ui),
            super::note_view(s),
            messages::contact(s, user).w_full(),
        ],
        vec![ok_button("Share", ui)],
        leave,
    )
}

fn to_field(s: &State, ui: &Ui) -> El {
    let hint = "Search for channel or person";
    place::view(s, &ui.to, "forward-to", hint, |s| {
        &mut s.composer.forward.to
    })
}

fn ok_button(label: &str, ui: &Ui) -> El {
    let ok = ui::button("forward-ok", label, Look::Primary);
    if ui.to.chosen.is_some() {
        ok.on_press(send)
    } else {
        ui::off_button("forward-ok", label)
    }
}

fn leave(s: &mut State, tx: &mut Tx) {
    super::take_note(s);
    overlay::close(s, tx);
}

fn window(ui: &Ui, s: &State, preview: Option<El>, title: &str, link: &str) -> El {
    let (ok, title) = match ui.message {
        Some(_) => ("Forward", title.to_owned()),
        None => ("Share", format!("Share {title}")),
    };
    let link = link.to_owned();
    ui::modal(
        "forward",
        &title,
        520.0,
        [to_field(s, ui), super::note_view(s)]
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
            ok_button(ok, ui),
        ],
        leave,
    )
}
