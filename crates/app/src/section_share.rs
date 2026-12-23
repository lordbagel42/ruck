//! Sends a section of the sidebar to somebody.

use std::rc::Rc;

use rune::{El, Tx, text};
use rustc_hash::FxHashSet;
use serde_json::{Value, json};
use taut_slack::store::SidebarSection;
use taut_slack::{Id, body};

use crate::checklist::Checklist;
use crate::overlay::{self, Overlay};
use crate::place::{self, Place};
use crate::state::State;
use crate::switcher::Target;
use crate::ui::{self, Look};
use crate::{composer, theme};

#[derive(Default)]
pub struct Ui {
    name: String,
    emoji: String,
    to: Place,
    /// The channels that can go to somebody.
    channels: Rc<[Id]>,
    picked: FxHashSet<Id>,
    /// The section has other things too.
    left_out: bool,
    error: Option<String>,
    busy: bool,
}

const LIST: Checklist = Checklist {
    key: "share-list",
    get: |s| &s.section_share.picked,
    of: |s| &mut s.section_share.picked,
    note: |_, _| String::new(),
};

/// The channels of a section that Slack lets the user share.
fn shareable(s: &State, section: &SidebarSection) -> Vec<Id> {
    let store = s.store();
    let all = section.channels.iter().chain(&section.muted);
    let fits = |id: &&Id| {
        let channel = store.channel(id);
        channel.is_some_and(|one| !one.is_dm() && !one.is_external && !one.is_archived)
    };
    all.filter(fits).cloned().collect()
}

fn joined(ids: &[Id]) -> String {
    let ids: Vec<_> = ids.iter().map(|id| id.as_ref()).collect();
    ids.join(",")
}

pub fn copy_link(s: &mut State, section: &SidebarSection) {
    let params = vec![
        ("section_name", section.name.clone()),
        ("channels", joined(&shareable(s, section))),
        ("emoji", section.emoji.clone()),
    ];
    let method = "users.channelSections.createLink";
    s.ask(method, params, |s, result, tx| {
        let url = result.ok();
        let url = url.as_ref().and_then(|made| made["url"].as_str());
        let news = match url {
            Some(url) => {
                tx.copy(url.to_owned());
                "Section link copied"
            }
            None => "Unable to copy section link",
        };
        s.toast(news.to_owned(), tx);
    });
}

pub fn open(s: &mut State, section: &SidebarSection, tx: &mut Tx) {
    let channels = shareable(s, section);
    let near = channels.first().cloned().unwrap_or_default();
    s.section_share = Ui {
        name: section.name.clone(),
        emoji: section.emoji.clone(),
        picked: channels.iter().cloned().collect(),
        left_out: channels.len() != section.channels.len() + section.muted.len(),
        channels: channels.into(),
        ..Ui::default()
    };
    composer::start_note(s, &near);
    overlay::push(s, Overlay::ShareSection);
    tx.focus_when_shown("share-section-to", false);
}

fn leave(s: &mut State, tx: &mut Tx) {
    composer::take_note(s);
    overlay::close(s, tx);
}

fn picked(s: &State) -> Vec<Id> {
    let ui = &s.section_share;
    let picked = ui.channels.iter().filter(|id| ui.picked.contains(*id));
    picked.cloned().collect()
}

/// Asks before private channels go to somebody.
fn save(s: &mut State, tx: &mut Tx) {
    let private = {
        let store = s.store();
        let is_private = |id: &&Id| {
            let channel = store.channel(id);
            channel.is_some_and(|one| one.kind == taut_slack::model::ChannelKind::Private)
        };
        picked(s).iter().filter(is_private).count()
    };
    if private == 0 {
        send(s, tx);
        return;
    }
    let ask = overlay::Confirm {
        title: format!(
            "Are you sure you want to include {}?",
            ui::count(private, "private channel")
        ),
        text: "Recipients will have 14 days to join and see channel history, including files."
            .into(),
        ok: "Confirm and Share Section".into(),
        danger: false,
        run: Rc::new(send),
    };
    overlay::push(s, Overlay::Ask(ask, "Edit Channels".into()));
}

fn send(s: &mut State, _: &mut Tx) {
    let Some(to) = s.section_share.to.chosen.clone() else {
        return;
    };
    s.section_share.busy = true;
    s.section_share.error = None;
    match to {
        Target::Channel(channel) => post(s, &channel),
        Target::User(user) => {
            let params = vec![("users", user.to_string())];
            s.ask("conversations.open", params, |s, answer, _| {
                let channel = answer.map(|answer| answer["channel"]["id"].as_str().map(Id::new));
                match channel {
                    Ok(Some(channel)) => post(s, &channel),
                    Ok(None) => failed(s, "Slack did not open the conversation."),
                    Err(error) => failed(s, &error),
                }
            });
        }
    }
}

fn failed(s: &mut State, why: &str) {
    s.section_share.busy = false;
    s.section_share.error = Some(format!("Could not share the section. {why}"));
}

fn post(s: &mut State, channel: &Id) {
    let ids = picked(s);
    let ui = &s.section_share;
    let card = json!({"type": "channel_section", "channel_set_name": ui.name,
        "channel_ids": ids, "emoji": ui.emoji});
    let name = ui.name.clone();
    let note = composer::note(s);
    let mut blocks = match body::to_blocks(&note) {
        Value::Array(blocks) if !note.is_empty() => blocks,
        _ => Vec::new(),
    };
    blocks.push(card);
    let place = ui::place_name(s, channel);
    let params = vec![
        ("channel", channel.to_string()),
        ("text", body::to_mrkdwn(&note)),
        ("blocks", Value::from(blocks).to_string()),
    ];
    s.ask(
        "chat.postMessage",
        params,
        move |s, result, tx| match result {
            Ok(_) => {
                leave(s, tx);
                s.toast(format!("Shared {name} in {place}"), tx);
            }
            Err(error) => failed(s, &error),
        },
    );
}

pub fn view(s: &State) -> El {
    let ui = &s.section_share;
    let title = format!("Share {}", ui.name);
    let words = |words: &str| {
        text(words)
            .font(theme::BODY)
            .color(theme::text())
            .w_full()
            .wrap()
    };
    let label = |words: &str| words_bold(words);
    if ui.channels.is_empty() {
        let body = vec![
            label("This section can’t be shared"),
            words(
                "It’s likely because only apps or external channels are included and right now you can only share channels in your organization.",
            ),
        ];
        let close = ui::button("share-section-cancel", "Close", Look::Plain).on_press(leave);
        return ui::modal("share-section", &title, 520.0, body, vec![close], leave);
    }
    let count = picked(s).len();
    let mut body = vec![
        words(
            "People will be invited to join channels you share. You’ll get a chance to review any private channels before sending.",
        ),
        label("People"),
        place::view(
            s,
            &ui.to,
            "share-section-to",
            "Search for channel or person",
            |s| &mut s.section_share.to,
        ),
        label("Add a message"),
        composer::note_view(s),
        label("Channels"),
        LIST.all(s, &ui.channels, "Select all shareable channels"),
        LIST.view(&ui.channels, 180.0),
    ];
    if ui.left_out {
        body.push(
            text("Only channels in your organization can be shared. Apps and other objects will be removed.")
                .font(theme::LABEL)
                .color(theme::muted())
                .w_full()
                .wrap(),
        );
    }
    body.extend(ui.error.as_deref().map(ui::alert));
    let word = if ui.busy { "Sharing…" } else { "Share" };
    let ok = ui::button("share-section-ok", word, Look::Primary);
    let ok = if ui.busy || count == 0 || count > 100 || ui.to.chosen.is_none() {
        ui::off_button("share-section-ok", word)
    } else {
        ok.on_press(save)
    };
    ui::modal(
        "share-section",
        &title,
        520.0,
        body,
        vec![
            ui::step(Some(&format!("{count} selected"))),
            ui::button("share-section-cancel", "Cancel", Look::Plain).on_press(leave),
            ok,
        ],
        leave,
    )
}

fn words_bold(words: &str) -> El {
    text(words.to_owned())
        .font(theme::BODY_BOLD)
        .color(theme::text())
}
