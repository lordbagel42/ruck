//! The windows that invite people: to the workspace by email, and to a channel.

use rune::{El, TextEdit, Tx, row, text};
use taut_slack::Id;
use taut_slack::engine::Cmd;

use crate::icons::Icon;
use crate::overlay::{self, Overlay};
use crate::picker::{Picker, Spec};
use crate::state::State;
use crate::switcher::Target;
use crate::theme;
use crate::ui::{self, Look};

#[derive(Default)]
pub struct Ui {
    emails: TextEdit,
    channel: Id,
    /// Whether the people come into the channel's huddle, not into the channel.
    huddle: bool,
    pub people: Picker,
    error: Option<String>,
    busy: bool,
}

pub fn open(s: &mut State, tx: &mut Tx) {
    s.invite = Ui::default();
    overlay::push(s, Overlay::Invite);
    tx.focus_when_shown("invite-emails", false);
}

fn save(s: &mut State, _: &mut Tx) {
    let typed = s.invite.emails.text.clone();
    let emails: Vec<_> = typed
        .split([',', ';', ' ', '\n'])
        .filter(|part| !part.is_empty())
        .collect();
    if let Some(wrong) = emails.iter().find(|email| !email.contains('@')) {
        s.invite.error = Some(format!("“{wrong}” is not an email address."));
        return;
    }
    if emails.is_empty() || s.invite.busy {
        return;
    }
    let count = emails.len();
    let invites: Vec<_> = emails
        .iter()
        .map(|email| serde_json::json!({"email": email, "type": "regular", "mode": "manual"}))
        .collect();
    s.invite.busy = true;
    s.invite.error = None;
    let params = vec![
        ("invites", serde_json::Value::from(invites).to_string()),
        ("source", "invite_modal".into()),
    ];
    s.ask("users.admin.inviteBulk", params, move |s, result, tx| {
        s.invite.busy = false;
        // Slack answers for each address.
        let refused = result.as_ref().ok().and_then(|answer| {
            let mut each = answer["invites"].as_array()?.iter();
            let bad = each.find(|one| one["ok"] == false)?;
            let why = bad["error"].as_str().unwrap_or("no reason given");
            Some(format!("{}: {}", bad["email"].as_str()?, plain(why)))
        });
        match (result.err().map(|error| plain(&error)), refused) {
            (None, None) => {
                overlay::close(s, tx);
                let people = if count == 1 { "person" } else { "people" };
                s.toast(format!("Invited {count} {people}"), tx);
            }
            (error, refused) => s.invite.error = error.or(refused),
        }
    });
}

fn plain(error: &str) -> String {
    let known = [
        ("no_perms", "You may not invite people to this workspace."),
        (
            "not_allowed",
            "You may not invite people to this workspace.",
        ),
        ("already_in_team", "This person is a member already."),
        ("already_invited", "This person has an invitation already."),
        ("invalid_email", "This is not an email address."),
        (
            "already_in_channel",
            "This person is in the channel already.",
        ),
        ("cant_invite", "You may not add people to this channel."),
        (
            "user_is_ultra_restricted",
            "This guest can be in one channel only.",
        ),
        (
            "inviter_email_not_verified",
            "Confirm your own email address in Slack first.",
        ),
    ];
    let found = known.iter().find(|(code, _)| error.contains(code));
    found.map_or_else(|| error.to_owned(), |(_, text)| (*text).to_owned())
}

pub fn view(s: &State) -> El {
    let ui = &s.invite;
    let mut body = vec![ui::labeled_field(
        "invite-emails",
        "To:",
        "name@example.com, other@example.com",
        &ui.emails,
        |s| Some(&mut s.invite.emails),
    )];
    body.extend(alert(ui));
    let ok = if ui.busy { "Sending…" } else { "Send" };
    ui::modal(
        "invite",
        &format!("Invite people to {}", s.store().team.name),
        520.0,
        body,
        vec![
            ui::button("invite-cancel", "Cancel", Look::Plain).on_press(overlay::close),
            ui::button("invite-send", ok, Look::Primary)
                .disabled(ui.busy || ui.emails.text.trim().is_empty())
                .default_button()
                .on_press(save),
        ],
        overlay::close,
    )
}

fn alert(ui: &Ui) -> Option<El> {
    let error = ui.error.clone()?;
    Some(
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
            ),
    )
}

// ---- to a channel ----

const PEOPLE: Spec = Spec {
    key: "add-people-to",
    label: "People to add",
    get: |s| &s.invite.people,
    of: |s| &mut s.invite.people,
    allow: |s, target| match target {
        Target::User(user) => {
            let store = s.store();
            let members = store.members(&s.invite.channel);
            !members.is_some_and(|members| members.contains(user))
        }
        Target::Channel(_) => false,
    },
    changed: |s, _| s.invite.error = None,
};

/// Opens the window that adds people to a channel.
pub fn open_people(s: &mut State, channel: &Id, tx: &mut Tx) {
    s.invite = Ui {
        channel: channel.clone(),
        ..Ui::default()
    };
    if s.store().members(channel).is_none() {
        s.send(Cmd::Members(channel.clone()));
    }
    overlay::push(s, Overlay::AddPeople);
    tx.focus_when_shown(PEOPLE.key, false);
}

/// Opens the window that asks people into the user's huddle.
pub fn open_huddle(s: &mut State, channel: &Id, tx: &mut Tx) {
    open_people(s, channel, tx);
    s.invite.huddle = true;
}

fn add(s: &mut State, tx: &mut Tx) {
    let people = s.invite.people.people();
    if people.is_empty() || s.invite.busy {
        return;
    }
    if s.invite.huddle {
        overlay::close(s, tx);
        for user in &people {
            crate::huddle::invite(s, user);
        }
        return;
    }
    s.invite.busy = true;
    let channel = s.invite.channel.clone();
    let users: Vec<_> = people.iter().map(Id::to_string).collect();
    let params = vec![("channel", channel.to_string()), ("users", users.join(","))];
    s.ask("conversations.invite", params, move |s, result, tx| {
        s.invite.busy = false;
        match result {
            Ok(_) => {
                overlay::close(s, tx);
                s.send(Cmd::Members(channel.clone()));
                s.send(Cmd::ChannelInfo(channel));
            }
            Err(error) => s.invite.error = Some(plain(&error)),
        }
    });
}

pub fn people_view(s: &State) -> El {
    let ui = &s.invite;
    let field = PEOPLE
        .line(
            s,
            if ui.people.to.is_empty() {
                "Name or email"
            } else {
                ""
            },
        )
        .min_h(40.0)
        .px(10.0)
        .py(4.0)
        .radius(8.0)
        .border(1.0, theme::input_edge())
        .focus_within_ring(2.0, 0.0, theme::link());
    let mut body = vec![field];
    body.extend(PEOPLE.list(s, 472.0));
    body.extend(alert(ui));
    let ok = match (ui.huddle, ui.busy) {
        (true, _) => "Invite",
        (false, true) => "Adding…",
        (false, false) => "Add",
    };
    ui::modal(
        "add-people",
        &if ui.huddle {
            "Invite people to the huddle".to_owned()
        } else {
            format!("Add people to {}", ui::place_name(s, &ui.channel))
        },
        520.0,
        body,
        vec![
            ui::button("add-cancel", "Cancel", Look::Plain).on_press(overlay::close),
            ui::button("add-ok", ok, Look::Primary)
                .disabled(ui.busy || ui.people.to.is_empty())
                .default_button()
                .on_press(add),
        ],
        overlay::close,
    )
}
