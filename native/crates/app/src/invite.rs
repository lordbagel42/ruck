//! The window that invites people to the workspace by email.

use rune::{El, TextEdit, Tx, row, text};

use crate::icons::Icon;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::theme;
use crate::ui::{self, Look};

#[derive(Default)]
pub struct Ui {
    emails: TextEdit,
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
    body.extend(ui.error.clone().map(|error| {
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
    }));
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
