//! The windows that invite people: to the workspace by email, and to a channel.

use rune::{Align, El, Side, TextEdit, Tx, row, text, text_input};
use serde_json::Value;
use taut_slack::Id;
use taut_slack::engine::Cmd;

use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::overlay::{self, Overlay};
use crate::picker::{Picker, Spec};
use crate::state::State;
use crate::switcher::Target;
use crate::ui::{self, Look};
use crate::{settings, theme, times};

const DAY: i64 = 86_400;
/// How long a guest stays, in days. 0 is for ever.
const STAYS: [(i64, &str); 4] = [
    (0, "No limit"),
    (7, "7 days"),
    (30, "30 days"),
    (60, "60 days"),
];
/// How long a link works, in days. Slack has no link that works for ever.
const WORKS: [(i64, &str); 4] = [
    (1, "1 day"),
    (7, "7 days"),
    (30, "30 days"),
    (1825, "Never expires"),
];

#[derive(Default)]
pub struct Ui {
    emails: TextEdit,
    message: TextEdit,
    /// The channels that the new people come into.
    channels: Picker,
    /// Whether the question about guests shows, and its answer.
    asks_guest: bool,
    guest: bool,
    /// Guests can come into more than one channel.
    many: bool,
    /// A place in [`STAYS`].
    stays: usize,
    /// The page with the link shows.
    by_link: bool,
    link: Option<Link>,
    channel: Id,
    /// Whether the people come into the channel's huddle, not into the channel.
    huddle: bool,
    pub people: Picker,
    error: Option<String>,
    busy: bool,
}

/// A link that lets anybody join.
#[derive(Clone)]
struct Link {
    code: String,
    url: String,
    ends: i64,
}

const CHANNELS: Spec = Spec {
    key: "invite-channels",
    label: "Add to channels",
    get: |s| &s.invite.channels,
    of: |s| &mut s.invite.channels,
    allow: |s, target| match target {
        Target::Channel(id) => {
            let store = s.store();
            let fits = store
                .channel(id)
                .is_some_and(|one| !one.is_dm() && one.is_member && !one.is_archived);
            // A guest of one channel cannot have a second one.
            let single = s.invite.guest && !s.invite.many;
            fits && !(single && !s.invite.channels.to.is_empty())
        }
        Target::User(_) => false,
    },
    changed: |s, _| s.invite.error = None,
};

pub fn open(s: &mut State, tx: &mut Tx) {
    s.invite = Ui::default();
    overlay::push(s, Overlay::Invite);
    tx.focus_when_shown("invite-emails", false);
}

fn save(s: &mut State, _: &mut Tx) {
    let ui = &s.invite;
    let typed = ui.emails.text.clone();
    let emails: Vec<_> = typed
        .split([',', ';', ' ', '\n'])
        .filter(|part| !part.is_empty())
        .collect();
    if let Some(wrong) = emails.iter().find(|email| !email.contains('@')) {
        s.invite.error = Some(format!("“{wrong}” is not an email address."));
        return;
    }
    if emails.is_empty() || ui.busy {
        return;
    }
    let channels = ui.channels.to.iter().filter_map(|target| match target {
        Target::Channel(id) => Some(id.to_string()),
        Target::User(_) => None,
    });
    let channels: Vec<_> = channels.collect();
    let kind = match (ui.guest, ui.many) {
        (false, _) => "regular",
        (true, true) => "restricted",
        (true, false) => "ultra_restricted",
    };
    let count = emails.len();
    let invites: Vec<_> = emails
        .iter()
        .map(|email| serde_json::json!({"email": email, "type": kind, "mode": "manual"}))
        .collect();
    let mut params = vec![
        ("invites", Value::from(invites).to_string()),
        ("source", "invite_modal".into()),
        ("restricted", (kind == "restricted").to_string()),
        ("ultra_restricted", (kind == "ultra_restricted").to_string()),
    ];
    let message = ui.message.text.trim();
    if !message.is_empty() {
        params.push(("extra_message", message.to_owned()));
    }
    if !channels.is_empty() {
        params.push(("channels", channels.join(",")));
    }
    let stays = STAYS[ui.stays].0;
    if ui.guest && stays > 0 {
        let end = times::at(times::day_of(times::now()) + stays, 24 * 60 - 1);
        params.push(("expiration_ts", end.to_string()));
    }
    s.invite.busy = true;
    s.invite.error = None;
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

// ---- the link ----

fn show(s: &mut State, by_link: bool, tx: &mut Tx) {
    s.invite.by_link = by_link;
    s.invite.error = None;
    if !by_link {
        tx.focus_when_shown("invite-emails", false);
    } else if s.invite.link.is_none() && !s.invite.busy {
        s.invite.busy = true;
        let params = vec![("mode", "last_active_for_user".to_owned())];
        s.ask("users.sharedInvites.list", params, |s, result, _| {
            s.invite.busy = false;
            let me = s.store().me.clone();
            // Slack may refuse the list and still make a link.
            let found = result.unwrap_or_default();
            let mut all = found["invites"].as_array().into_iter().flatten();
            let link = all.find_map(|one| {
                let mine = one["inviter_id"] == *me
                    && !one["date_delete"].as_i64().is_some_and(|at| at > 0);
                read_link(one).filter(|link| mine && link.ends > times::now())
            });
            match link {
                Some(link) => s.invite.link = Some(link),
                None => make_link(s),
            }
        });
    }
}

fn read_link(one: &Value) -> Option<Link> {
    let url = ["short_url", "url"]
        .iter()
        .find_map(|name| one[*name].as_str());
    Some(Link {
        code: one["code"].as_str().unwrap_or_default().to_owned(),
        url: url?.to_owned(),
        ends: one["date_expire"]
            .as_i64()
            .unwrap_or(times::now() + 30 * DAY),
    })
}

fn make_link(s: &mut State) {
    s.invite.busy = true;
    s.invite.error = None;
    let params = vec![
        ("expiration", "30".to_owned()),
        ("max_signups", "400".to_owned()),
    ];
    s.ask("users.admin.createSharedInvite", params, |s, result, _| {
        s.invite.busy = false;
        s.invite.link = result.ok().as_ref().and_then(read_link);
        if s.invite.link.is_none() {
            let sorry = "Something went wrong. We couldn’t generate an invite link.";
            s.invite.error = Some(sorry.into());
        }
    });
}

/// `never expires`, or the days that are left.
fn left(link: &Link) -> String {
    let days = (link.ends - times::now() + DAY - 1) / DAY;
    match days {
        ..=1 => "expires today".into(),
        2..=30 => format!("expires in {}", ui::count(days as usize, "day")),
        31..=1000 => "expires in over 30 days".into(),
        _ => "never expires".into(),
    }
}

#[cfg(test)]
pub fn has_link(s: &State) -> bool {
    s.invite.link.is_some()
}

fn copy_link(s: &mut State, tx: &mut Tx) {
    if let Some(link) = s.invite.link.clone() {
        let news = format!("Link copied - {}", left(&link));
        tx.copy(link.url);
        s.toast(news, tx);
    }
}

fn link_menu(s: &mut State, tx: &mut Tx) {
    let mut rows = vec![Row::Heading("Link works for".into())];
    rows.extend(WORKS.map(|(days, label)| {
        Item::plain(label, move |s, _| {
            let Some(link) = &s.invite.link else { return };
            let params = vec![
                ("code", link.code.clone()),
                ("expiration", days.to_string()),
            ];
            s.ask(
                "users.admin.updateSharedInvite",
                params,
                move |s, result, tx| match (result, &mut s.invite.link) {
                    (Ok(_), Some(link)) => {
                        link.ends = times::now() + days * DAY + 60;
                        let news = format!("Changed the link: {}", left(link));
                        s.toast(news, tx);
                    }
                    (Err(error), _) => s.invite.error = Some(plain(&error)),
                    _ => {}
                },
            );
        })
        .into()
    }));
    rows.push(Row::Line);
    rows.push(
        Item::plain("Deactivate Link", |s, _| {
            let Some(link) = &s.invite.link else { return };
            let params = vec![("code", link.code.clone())];
            s.ask(
                "users.sharedInvites.revoke",
                params,
                |s, result, _| match result {
                    Ok(_) => s.invite.link = None,
                    Err(error) => s.invite.error = Some(plain(&error)),
                },
            );
        })
        .danger()
        .into(),
    );
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, "invite-link-more", Side::Bottom, Align::End);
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
    let tab = |key: &'static str, icon: Icon, label: &str, by_link: bool| {
        let here = ui.by_link == by_link;
        let color = if here { theme::text() } else { theme::muted() };
        let line = rune::el()
            .pin(Some(8.0), None, Some(8.0), Some(0.0))
            .h(2.0)
            .fill(theme::text());
        row()
            .key(key)
            .role("tab")
            .label(label)
            .focus_selected(here)
            .focusable(true)
            .press_on_return()
            .cursor(rune::Cursor::Pointer)
            .grow(1.0)
            .h(42.0)
            .gap(8.0)
            .center()
            .on_press(move |s: &mut State, tx: &mut Tx| show(s, by_link, tx))
            .child(icon.el(18.0, color))
            .child(text(label).font(theme::BODY_BOLD).color(color))
            .children(here.then_some(line))
    };
    let tabs = row()
        .role("tablist")
        .focus_group()
        .w_full()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(tab("invite-by-email", Icon::Mail, "Email", false))
        .child(tab("invite-by-link", Icon::Link, "Invite link", true));
    let team = s.store().team.name.clone();
    let mut body = vec![tabs.mt(-8.0)];
    body.extend(if ui.by_link {
        link_page(ui, &team)
    } else {
        email_page(s)
    });
    body.extend(ui.error.as_deref().map(ui::alert));
    let buttons = if ui.by_link {
        Vec::new()
    } else {
        let word = if ui.busy { "Sending…" } else { "Send" };
        let ok = ui::button("invite-send", word, Look::Primary);
        let missing = ui.guest && ui.channels.to.is_empty();
        let off = ui.busy || missing || ui.emails.text.trim().is_empty();
        vec![if off {
            ui::off_button("invite-send", word)
        } else {
            ok.default_button().on_press(save)
        }]
    };
    ui::modal(
        "invite",
        &format!("Invite people to {team}"),
        650.0,
        body,
        buttons,
        overlay::close,
    )
}

fn link_page(ui: &Ui, team: &str) -> Vec<El> {
    let words = |words: String| {
        text(words)
            .font(theme::BODY)
            .color(theme::text())
            .w_full()
            .wrap()
    };
    let title = words(format!(
        "Share this link anywhere to easily invite people to {team}"
    ));
    let shown = match (&ui.link, ui.busy) {
        (Some(link), _) => link.url.clone(),
        (None, true) => "Generating invite link".into(),
        (None, false) => String::new(),
    };
    let field = row()
        .key("invite-link")
        .label(shown.clone())
        .grow(1.0)
        .shrink()
        .h(36.0)
        .px(12.0)
        .center_y()
        .radius(8.0)
        .border(1.0, theme::border())
        .child(
            text(shown)
                .font(theme::BODY)
                .color(theme::muted())
                .shrink()
                .truncate(),
        );
    let buttons = if ui.link.is_some() {
        row()
            .gap(4.0)
            .child(ui::button("invite-link-copy", "Copy", Look::Primary).on_press(copy_link))
            .child(
                ui::tile_button(
                    "invite-link-more",
                    "Link settings",
                    Icon::Down,
                    theme::green(),
                )
                .size(36.0, 36.0)
                .on_press(link_menu),
            )
    } else {
        let make = ui::button("invite-link-make", "Create link", Look::Primary);
        row().child(if ui.busy {
            ui::off_button("invite-link-make", "Create link")
        } else {
            make.on_press(|s: &mut State, _: &mut Tx| make_link(s))
        })
    };
    let line = row().w_full().gap(8.0).child(field).child(buttons);
    let mut out = vec![title.mt(4.0), line];
    out.extend(ui.link.as_ref().map(|link| {
        let mut note = left(link);
        note[..1].make_ascii_uppercase();
        text(format!("{note}."))
            .font(theme::LABEL)
            .color(theme::muted())
    }));
    out
}

fn email_page(s: &State) -> Vec<El> {
    let ui = &s.invite;
    let message = text_input(&ui.message, theme::BODY)
        .key("invite-message")
        .label("Add a personalized message (optional)")
        .placeholder("Add a personalized message (optional)", theme::faint())
        .color(theme::text())
        .w_full()
        .h(80.0)
        .px(12.0)
        .py(8.0)
        .radius(8.0)
        .border(1.0, theme::input_edge())
        .focus_ring(2.0, -1.0, theme::link())
        .focus_ring_always()
        .on_edit(|s: &mut State| &mut s.invite.message);
    let hint = "Ex. ellis@example.com, maria@example.com";
    let emails = ui::labeled_field("invite-emails", "Email addresses", hint, &ui.emails, |s| {
        Some(&mut s.invite.emails)
    });
    let mut out = vec![emails, message.mt(-6.0)];
    if ui.asks_guest {
        let label = if ui.guest { "Guest" } else { "Member" };
        out.push(
            ui::select("invite-as", label).on_press(|s: &mut State, tx: &mut Tx| {
                let now = s.invite.guest;
                let kinds = [
                    (false, "Member", "Anyone in your entire organization"),
                    (
                        true,
                        "Guest",
                        "Limited to select channels, files, and directory",
                    ),
                ];
                let rows = kinds.map(|(guest, label, detail)| {
                    Item::plain(label, move |s, _| s.invite.guest = guest)
                        .detail(detail)
                        .checked(guest == now)
                        .into()
                });
                menus::show(s, rows.into(), [0.0; 2], tx);
                menus::beside(s, "invite-as", Side::Bottom, Align::Start);
            }),
        );
    } else {
        out.push(
            ui::link("invite-guests", "Invite as guests or external partners")
                .self_end()
                .mt(-6.0)
                .on_press(|s: &mut State| s.invite.asks_guest = true),
        );
    }
    let need = if ui.guest { "(required)" } else { "(optional)" };
    out.push(
        row()
            .gap(4.0)
            .child(
                text("Add to channels")
                    .font(theme::BODY_BOLD)
                    .color(theme::text()),
            )
            .child(text(need).font(theme::BODY).color(theme::text())),
    );
    let empty = ui.channels.to.is_empty();
    out.push(
        CHANNELS
            .field(s, if empty { "Search channels" } else { "" })
            .mt(-6.0),
    );
    out.extend(CHANNELS.list(s, 602.0));
    if ui.guest {
        out.push(
            settings::option(
                "invite-many",
                "Allow them to be added to more channels.",
                "Guests who can join multiple channels are billed as full members.",
                ui.many,
                false,
            )
            .on_press(|s: &mut State| {
                s.invite.many = !s.invite.many;
                if !s.invite.many {
                    s.invite.channels.to.truncate(1);
                }
            }),
        );
        out.push(
            text("Set an expiration date")
                .font(theme::BODY_BOLD)
                .color(theme::text()),
        );
        out.push(
            ui::select("invite-stays", STAYS[ui.stays].1)
                .mt(-6.0)
                .on_press(|s: &mut State, tx: &mut Tx| {
                    let now = s.invite.stays;
                    let rows = STAYS.iter().enumerate().map(|(at, (_, label))| {
                        Item::plain(*label, move |s, _| s.invite.stays = at)
                            .checked(at == now)
                            .into()
                    });
                    menus::show(s, rows.collect(), [0.0; 2], tx);
                    menus::beside(s, "invite-stays", Side::Bottom, Align::Start);
                }),
        );
    }
    out
}

/// The window for guests or with the link, for a picture of it.
pub fn scene(s: &mut State, by_link: bool, tx: &mut Tx) {
    open(s, tx);
    s.invite.asks_guest = true;
    s.invite.guest = true;
    if by_link {
        show(s, true, tx);
    }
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
    let hint = if ui.people.to.is_empty() {
        "Name or email"
    } else {
        ""
    };
    let mut body = vec![PEOPLE.field(s, hint)];
    body.extend(PEOPLE.list(s, 472.0));
    body.extend(ui.error.as_deref().map(ui::alert));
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
