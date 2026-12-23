//! People of other companies: who is connected to the workspace, and the invitations.

use std::rc::Rc;

use rune::{Align, Cursor, El, Tx, col, el, row, text};
use serde_json::Value;
use taut_slack::Id;
use taut_slack::model::User;
use taut_slack::store::natural;

use crate::cards::Load;
use crate::icons::Icon;
use crate::menus::{self, Item};
use crate::overlay::{self, Confirm};
use crate::state::State;
use crate::ui::{self, Look};
use crate::{compose, create, directory, theme, times};

const HELP: &str = "https://slack.com/help/articles/360035280511";
const FACE: f32 = 36.0;

#[derive(Default)]
pub struct Ui {
    orgs: Vec<Org>,
    orgs_load: Load,
    invites: Vec<Rc<Invite>>,
    load: Load,
    show: Show,
    /// The invitation that Slack works on, and why the last answer failed.
    busy: Option<String>,
    error: Option<(String, String)>,
}

impl Ui {
    /// The other companies that the workspace knows, with their names.
    pub fn names(&self) -> Vec<(String, String)> {
        let orgs = self.orgs.iter();
        orgs.map(|org| (org.id.to_string(), org.name.clone()))
            .collect()
    }
}

#[cfg(test)]
impl Ui {
    /// The channels of the invitations that wait for an answer of the user.
    pub fn waiting(&self) -> Vec<&str> {
        let open = |one: &&Rc<Invite>| one.incoming && one.stage == Stage::Open;
        let open = self.invites.iter().filter(open);
        open.map(|one| one.channel_name.as_str()).collect()
    }

    pub fn companies(&self) -> usize {
        self.orgs.len()
    }
}

/// Another company that shares a conversation with this one.
struct Org {
    id: Id,
    name: String,
    icon: Option<String>,
    /// Whether the user shares a channel with it, and how many the workspace shares.
    mine: bool,
    channels: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Show {
    #[default]
    All,
    Received,
    Sent,
}

impl Show {
    const ALL: [Self; 3] = [Self::All, Self::Received, Self::Sent];

    fn label(self) -> &'static str {
        match self {
            Self::All => "Show all",
            Self::Received => "Received",
            Self::Sent => "Sent",
        }
    }

    fn holds(self, invite: &Invite) -> bool {
        match self {
            Self::All => true,
            Self::Received => invite.incoming,
            Self::Sent => !invite.incoming,
        }
    }
}

/// How far an invitation is.
#[derive(Clone, Debug, PartialEq)]
enum Stage {
    Open,
    /// An admin has to agree. The name is that of the admin's company.
    Waiting(String),
    Joined,
    Denied(String),
    Expired,
    Revoked,
}

#[derive(Clone, Debug, PartialEq)]
struct Invite {
    id: String,
    sig: String,
    incoming: bool,
    /// To write to each other, and not to a channel.
    direct: bool,
    stage: Stage,
    sent: i64,
    until: i64,
    /// The address that the invitation went to.
    email: String,
    team: String,
    team_icon: Option<String>,
    from: Option<User>,
    /// Who accepted it.
    by: Option<User>,
    channel: Id,
    channel_name: String,
    private: bool,
    message: String,
}

fn team_icon(team: &Value) -> Option<String> {
    let icon = &team["icon"];
    let sizes = ["image_88", "image_68", "image_132", "image_44"];
    let url = sizes.iter().find_map(|size| icon[*size].as_str());
    url.map(str::to_owned)
}

impl Org {
    fn from_json(value: &Value, mine: bool) -> Option<Self> {
        Some(Self {
            id: Id::new(value["id"].as_str()?),
            name: value["name"].as_str()?.to_owned(),
            icon: team_icon(value),
            mine,
            channels: 0,
        })
    }
}

impl Invite {
    fn from_json(value: &Value, now: i64) -> Option<Self> {
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        let secs = |value: &Value| value.as_i64().unwrap_or(0);
        let answers = value["acceptances"].as_array();
        let answer = answers.and_then(|answers| answers.last());
        let until = secs(&value["date_invalid"]);
        let channel = &value["invite_payload"]["channel"];
        let asked = &value["invite_request"];
        let stage = match answer.and_then(|answer| answer["approval_status"].as_str()) {
            Some("pending_approval") => Stage::Waiting(text(&answer?["accepting_team"]["name"])),
            Some("approved") => Stage::Joined,
            Some("rejected") => Stage::Denied(text(&answer?["accepting_team"]["name"])),
            Some("expired") => Stage::Expired,
            _ => match value["status"].as_str() {
                Some("revoked") => Stage::Revoked,
                _ if secs(&asked["date_denied"]) > 0 => Stage::Denied(String::new()),
                Some("requested") => Stage::Waiting(String::new()),
                Some("expired") => Stage::Expired,
                _ if until > 0 && until < now => Stage::Expired,
                _ => Stage::Open,
            },
        };
        Some(Self {
            id: value["id"].as_str()?.to_owned(),
            sig: text(&value["sig"]),
            incoming: value["direction"] == "incoming",
            direct: value["invite_type"] == "im",
            stage,
            sent: secs(&value["date_created"]),
            until,
            email: text(&value["recipient_email"]),
            team: text(&value["inviting_team"]["name"]),
            team_icon: team_icon(&value["inviting_team"]),
            from: User::from_json(&value["inviting_user"]),
            by: answer.and_then(|answer| User::from_json(&answer["accepting_user"])),
            channel: Id::new(channel["id"].as_str().unwrap_or_default()),
            channel_name: text(&channel["name"]),
            private: channel["is_private"] == true,
            message: ["invite_payload", "invite"]
                .iter()
                .find_map(|key| value[*key]["message"].as_str())
                .unwrap_or_default()
                .to_owned(),
        })
    }

    /// Slack has one method for channels and one for direct messages.
    fn method(&self, channel: &'static str, direct: &'static str) -> &'static str {
        if self.direct { direct } else { channel }
    }
}

// ---- loading ----

/// Asks for the companies that the user is connected to, and then for the rest.
pub fn load_orgs(s: &mut State) {
    let ui = &mut s.directory.connect;
    if ui.orgs_load != Load::Done {
        ui.orgs_load = Load::Now;
    }
    ask_orgs(s, true);
}

fn ask_orgs(s: &mut State, mine: bool) {
    let filter = if mine { "connected" } else { "available" };
    let params = vec![("count", "60".into()), ("filter", filter.into())];
    s.ask("externalTeams/list", params, move |s, result, _| {
        let ui = &mut s.directory.connect;
        let found = match result {
            Ok(found) => found,
            Err(error) => return ui.orgs_load = Load::Failed(error),
        };
        let list = found["results"].as_array().into_iter().flatten();
        let list: Vec<_> = list.filter_map(|team| Org::from_json(team, mine)).collect();
        ui.orgs.retain(|org| org.mine != mine);
        ui.orgs
            .retain(|org| !list.iter().any(|new| new.id == org.id));
        let ids: Vec<_> = list.iter().map(|org| org.id.to_string()).collect();
        ui.orgs.extend(list);
        ui.orgs
            .sort_by(|a, b| natural(&a.name.to_lowercase(), &b.name.to_lowercase()));
        if mine {
            ask_orgs(s, false);
        } else {
            ui.orgs_load = Load::Done;
        }
        if !ids.is_empty() {
            count(s, &ids);
        }
    });
}

fn count(s: &mut State, teams: &[String]) {
    let params = vec![
        ("team_ids", serde_json::Value::from(teams).to_string()),
        ("count", teams.len().to_string()),
    ];
    s.ask("externalTeams/counts", params, |s, result, _| {
        // Without the numbers, the names are still of use.
        let Ok(found) = result else { return };
        for org in &mut s.directory.connect.orgs {
            if let Some(total) = found["counts"][&*org.id]["total"].as_u64() {
                org.channels = total as usize;
            }
        }
    });
}

impl Ui {
    /// Whether nobody asked for the invitations yet.
    pub fn is_new(&self) -> bool {
        self.load == Load::Never
    }
}

pub fn load_invites(s: &mut State) {
    let ui = &mut s.directory.connect;
    ui.error = None;
    if ui.load != Load::Done {
        ui.load = Load::Now;
    }
    let params = vec![
        ("invite_types", "channel,im".into()),
        ("include_invite_requests", "true".into()),
    ];
    s.ask("connectInvites.list", params, |s, result, _| {
        let ui = &mut s.directory.connect;
        match result {
            Ok(found) => {
                let list = found["connect_invites"].as_array().into_iter().flatten();
                let now = times::now();
                let mut invites: Vec<_> = list
                    .filter_map(|invite| Invite::from_json(invite, now))
                    .map(Rc::new)
                    .collect();
                invites.sort_by_key(|invite| std::cmp::Reverse(invite.sent));
                ui.invites = invites;
                ui.load = Load::Done;
            }
            Err(error) => ui.load = Load::Failed(error),
        }
    });
}

// ---- what the buttons do ----

fn run(
    s: &mut State,
    invite: &Rc<Invite>,
    method: &'static str,
    params: Vec<(&str, String)>,
    then: fn(&mut State, &Invite, Value, &mut Tx),
) {
    let ui = &mut s.directory.connect;
    if ui.busy.is_some() {
        return;
    }
    ui.busy = Some(invite.id.clone());
    ui.error = None;
    let invite = invite.clone();
    s.ask(method, params, move |s, result, tx| {
        let ui = &mut s.directory.connect;
        ui.busy = None;
        match result {
            Ok(answer) => {
                then(s, &invite, answer, tx);
                load_invites(s);
            }
            Err(error) => ui.error = Some((invite.id.clone(), plain(&error))),
        }
    });
}

fn plain(error: &str) -> String {
    let known = [
        (
            "email_does_not_match",
            "The invitation went to another email address than yours.",
        ),
        (
            "accepter_email_not_verified",
            "Confirm your own email address in Slack first.",
        ),
        ("not_paid", "This needs a paid plan."),
        ("name_taken", "A channel with this name exists already."),
        (
            "invite_not_found",
            "This invitation does not exist any more.",
        ),
        ("invite_inactive", "This invitation is no longer active."),
        ("invite_already_used", "This invitation is used already."),
        (
            "accept_not_allowed",
            "You may not accept invitations in this workspace.",
        ),
        (
            "invite_not_allowed",
            "You may not accept invitations in this workspace.",
        ),
    ];
    let found = known.iter().find(|(code, _)| error.contains(code));
    found.map_or_else(|| error.to_owned(), |(_, text)| (*text).to_owned())
}

fn accept(s: &mut State, invite: &Rc<Invite>) {
    let id = invite.id.clone();
    let mut params = vec![("sig", invite.sig.clone())];
    if invite.direct {
        params.push(("invite", id));
    } else {
        params.push(("invite_id", id));
        params.push(("channel_name", invite.channel_name.clone()));
        params.push(("is_private", invite.private.to_string()));
    }
    let method = invite.method("conversations.acceptSharedInvite", "sharedInvites.accept");
    run(s, invite, method, params, |s, invite, _, tx| {
        let what = if invite.direct {
            "Accepted".to_owned()
        } else {
            format!("Joined #{}", invite.channel_name)
        };
        s.toast(what, tx);
    });
}

fn ignore(s: &mut State, invite: &Rc<Invite>) {
    let name = invite.from.as_ref().map_or("", |user| user.full_name());
    let email = invite.from.as_ref().map_or("", |user| &user.email);
    let who = if email.is_empty() {
        name.to_owned()
    } else {
        format!("{name} ({email})")
    };
    let invite = invite.clone();
    overlay::confirm(
        s,
        Confirm {
            title: format!("Ignore this invitation from {name}?"),
            text: format!("{who} won’t be notified you’ve done this."),
            ok: "Ignore Invitation".into(),
            danger: true,
            run: Rc::new(move |s, _| {
                let method =
                    invite.method("conversations.ignoreInvite", "sharedInvites.ignoreInvite");
                let params = vec![("invite", invite.id.clone())];
                run(s, &invite, method, params, |_, _, _, _| {});
            }),
        },
    );
}

fn revoke(s: &mut State, invite: &Rc<Invite>) {
    let invite = invite.clone();
    overlay::confirm(
        s,
        Confirm {
            title: "Revoke this invitation?".into(),
            text: format!("{} can no longer accept it.", invite.email),
            ok: "Revoke Invitation".into(),
            danger: true,
            run: Rc::new(move |s, _| {
                let method =
                    invite.method("conversations.revokeSharedInvite", "sharedInvites.revoke");
                let key = if invite.direct { "id" } else { "invite_id" };
                let params = vec![(key, invite.id.clone())];
                run(s, &invite, method, params, |_, _, _, _| {});
            }),
        },
    );
}

// ---- the page of other companies ----

fn heading(label: &str) -> El {
    text(label.to_owned())
        .role("heading")
        .font(theme::LABEL_BOLD)
        .color(theme::muted())
        .pt(4.0)
        .pb(8.0)
}

fn boxed(rows: impl IntoIterator<Item = El>) -> El {
    col()
        .role("list")
        .w_full()
        .mb(20.0)
        .radius(8.0)
        .clip_rounded(8.0)
        .border(1.0, theme::border())
        .children(rows)
}

fn words(label: &str, font: rune::TextStyle, color: rune::Color) -> El {
    text(label.to_owned())
        .font(font)
        .color(color)
        .shrink()
        .truncate()
}

fn org_icon(s: &State, icon: Option<&str>, size: f32) -> El {
    match icon {
        Some(url) => ui::picture(&s.pictures, url, size),
        None => el()
            .size(size, size)
            .radius(ui::corner(size))
            .center()
            .fill(theme::raised())
            .child(Icon::Building.el(size * 0.55, theme::muted())),
    }
}

fn line(key: String, name: &str, first: bool) -> El {
    row()
        .key(key)
        .role("listitem")
        .label(name.to_owned())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .h(directory::ROW)
        .px(16.0)
        .gap(12.0)
        .center_y()
        .border_sides(
            [if first { 0.0 } else { 1.0 }, 0.0, 0.0, 0.0],
            theme::border(),
        )
        .hover_fill(theme::raised())
}

fn two(name: &str, detail: &str) -> El {
    col()
        .grow(1.0)
        .shrink()
        .gap(2.0)
        .child(words(name, theme::BODY_BOLD, theme::text()))
        .children((!detail.is_empty()).then(|| words(detail, theme::LABEL, theme::muted())))
}

/// What the page shows for the text in its field.
pub fn external(s: &State, body: El) -> El {
    let ui = &s.directory.connect;
    let query = s.directory.typed().text.trim().to_lowercase();
    let home = s.store().home();
    let known = |team: &str| ui.orgs.iter().find(|org| *org.id == *team);
    let company = |team: &str| known(team).map_or("", |org| org.name.as_str());
    let orgs: Vec<_> = ui
        .orgs
        .iter()
        .filter(|org| org.name.to_lowercase().contains(&query))
        .collect();
    let (mut channels, mut people) = (Vec::new(), Vec::new());
    {
        let store = s.store();
        for channel in store.channels().filter(|channel| channel.is_external) {
            let teams = channel.teams.iter().map(|team| company(team));
            let mut names = teams.chain([channel.name.as_str()]);
            if !channel.is_dm() && names.any(|name| name.to_lowercase().contains(&query)) {
                channels.push(channel.id.clone());
            }
        }
        for user in store
            .users()
            .filter(|user| !user.deleted && user.is_from_outside(&home))
        {
            let names = [
                user.name(),
                &user.real_name,
                &user.email,
                company(&user.home),
            ];
            if names
                .iter()
                .any(|name| name.to_lowercase().contains(&query))
            {
                people.push((user.name().to_lowercase(), user.id.clone()));
            }
        }
    }
    people.sort();
    if query.is_empty() && orgs.is_empty() {
        let none = channels.is_empty() && people.is_empty();
        return match &ui.orgs_load {
            Load::Never | Load::Now => body.child(el().h(14.0)).child(ui::loading("Loading")),
            Load::Failed(error) if !none => {
                found(s, body.child(orgs_failed(error)), &[], &channels, &people)
            }
            // Slack refuses this where the plan has no shared channels.
            Load::Failed(error) if !error.starts_with("Slack refused") => body.child(
                ui::notice(Icon::Offline, "The connections did not load", error).child(
                    ui::button("retry", "Try again", Look::Plain)
                        .mt(12.0)
                        .on_press(|s: &mut State, _: &mut Tx| load_orgs(s)),
                ),
            ),
            _ if none => body.child(
                ui::scroller("external-welcome")
                    .grow(1.0)
                    .pt(15.0)
                    .child(hero(s, false)),
            ),
            _ => found(s, body, &[], &channels, &people),
        };
    }
    if query.is_empty() {
        channels.clear();
        people.clear();
    }
    if orgs.is_empty() && channels.is_empty() && people.is_empty() {
        return body.child(el().h(14.0)).child(ui::notice(
            Icon::Building,
            "Nobody matches",
            "Check the spelling, or invite them to a channel.",
        ));
    }
    found(s, body, &orgs, &channels, &people)
}

/// Over the channels and people that the app knows without the list of companies.
fn orgs_failed(error: &str) -> El {
    row()
        .key("orgs-failed")
        .role("alert")
        .w_full()
        .mt(16.0)
        .mx(16.0)
        .px(16.0)
        .py(10.0)
        .gap(12.0)
        .center_y()
        .radius(8.0)
        .border(1.0, theme::border())
        .child(Icon::Offline.el(18.0, theme::muted()))
        .child(
            text(format!("The connected organizations did not load. {error}"))
                .font(theme::LABEL)
                .color(theme::text())
                .grow(1.0)
                .shrink()
                .wrap(),
        )
        .child(
            ui::small_button("retry", "Try again", Look::Plain)
                .on_press(|s: &mut State, _: &mut Tx| load_orgs(s)),
        )
}

fn found(s: &State, body: El, orgs: &[&Org], channels: &[Id], people: &[(String, Id)]) -> El {
    let ui = &s.directory.connect;
    let searches = !s.directory.typed().text.trim().is_empty();
    let mut list = col().w_full().px(16.0).py(16.0);
    let team = &s.store().team.name;
    let groups = match searches {
        true => vec![("Organizations".to_owned(), None)],
        false => vec![
            ("Your connections".to_owned(), Some(true)),
            (format!("Other {team} connections"), Some(false)),
        ],
    };
    for (label, mine) in groups {
        let orgs = orgs
            .iter()
            .filter(|org| mine.is_none_or(|mine| org.mine == mine));
        let rows: Vec<_> = orgs
            .enumerate()
            .map(|(at, org)| {
                let name = org.name.clone();
                let detail = match org.channels {
                    0 => String::new(),
                    count => ui::count(count, "conversation"),
                };
                line(format!("org-{}", org.id), &org.name, at == 0)
                    .on_press(move |s: &mut State, _: &mut Tx| directory::type_in(s, &name))
                    .child(org_icon(s, org.icon.as_deref(), FACE))
                    .child(two(&org.name, &detail))
            })
            .collect();
        if !rows.is_empty() {
            list = list.child(heading(&label)).child(boxed(rows));
        }
    }
    if !channels.is_empty() {
        let rows = channels
            .iter()
            .enumerate()
            .map(|(at, id)| directory::channel(s, id, at == 0).key(format!("shared-{id}")));
        list = list.child(heading("Channels")).child(boxed(rows));
    }
    if !people.is_empty() {
        let rows = people.iter().enumerate().map(|(at, (_, id))| {
            let user = s.store().user(id).cloned();
            let team = user.as_ref().map(|user| user.home.clone());
            let company = team.and_then(|team| {
                let org = ui.orgs.iter().find(|org| org.id == team)?;
                Some(org.name.clone())
            });
            let name = s.user_name(id).to_string();
            let open = id.clone();
            line(format!("outside-{id}"), &name, at == 0)
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_profile(&open, tx))
                .child(ui::avatar_with_presence(s, id, FACE))
                .child(two(&name, &company.unwrap_or_default()))
        });
        list = list.child(heading("People")).child(boxed(rows));
    }
    let hero = (!searches && !s.prefs.external_seen).then(|| hero(s, true));
    body.child(
        ui::scroller("external-list")
            .grow(1.0)
            .mt(15.0)
            .children(hero)
            .child(list),
    )
}

/// Tells what the page is for, until the user closes it. The page of a workspace without
/// connections always has it.
fn hero(s: &State, closes: bool) -> El {
    let team = s.store().team.name.clone();
    let card = |title: &str, detail: String, button: El| {
        col()
            .grow(1.0)
            .w(240.0)
            .shrink()
            .min_h(130.0)
            .padding(16.0)
            .gap(4.0)
            .radius(12.0)
            .fill(theme::alpha(theme::bg(), 0.7))
            .child(
                text(title.to_owned())
                    .font(theme::BODY_BOLD)
                    .color(theme::text())
                    .wrap(),
            )
            .child(
                text(detail)
                    .font(theme::CAPTION)
                    .color(theme::faint())
                    .wrap(),
            )
            .child(rune::spacer())
            .child(row().pt(12.0).child(button))
    };
    let close = ui::icon_button("external-close", "Close", Icon::Close)
        .pin(None, Some(16.0), Some(16.0), None)
        .on_press(|s: &mut State, _: &mut Tx| {
            s.prefs.external_seen = true;
        });
    col()
        .key("external-hero")
        .w_full()
        .fill(theme::hero())
        .items_center()
        .child(
            col()
                .w_full()
                .max_w(960.0)
                .px(16.0)
                .py(32.0)
                .child(
                    text(format!("Work with people outside {team} in Slack"))
                        .role("heading")
                        .font(theme::HEADING)
                        .color(theme::text())
                        .my(8.0)
                        .max_w(560.0)
                        .wrap(),
                )
                .child(
                    text("Move your conversations out of siloed email threads and collaborate with external people, clients, vendors, and partners in Slack.")
                        .font(theme::BODY)
                        .color(theme::muted())
                        .max_w(560.0)
                        .wrap(),
                )
                .child(
                    row()
                        .w_full()
                        .gap(24.0)
                        .flex_wrap()
                        .pt(32.0)
                        .child(card(
                            "Create a channel with external people",
                            format!("Work with multiple people and organizations outside of {team}"),
                            ui::button("external-channel", "Create Channel", Look::Plain)
                                .on_press(create::open),
                        ))
                        .child(card(
                            "Talk one-on-one",
                            format!("Talk one-on-one with anyone outside of {team}"),
                            ui::button("external-dm", "Start a DM", Look::Plain)
                                .on_press(compose::open),
                        )),
                ),
        )
        .children(closes.then_some(close))
}

// ---- the page of invitations ----

pub fn invitations(s: &State, body: El) -> El {
    let ui = &s.directory.connect;
    if let Load::Failed(error) = &ui.load
        && ui.invites.is_empty()
    {
        return body.child(
            ui::notice(Icon::Offline, "The invitations did not load", error).child(
                ui::button("retry", "Try again", Look::Plain)
                    .mt(12.0)
                    .on_press(load_invites),
            ),
        );
    }
    if ui.invites.is_empty() {
        if ui.load != Load::Done {
            return body.child(ui::loading("Loading invitations"));
        }
        return body.child(
            ui::notice(
                Icon::Mail,
                "Track your invitations",
                "You’ll see the status of invitations you’ve sent and received here.",
            )
            .child(
                ui::button("connect-help", "Learn More", Look::Plain)
                    .mt(12.0)
                    .on_press(|s: &mut State, tx: &mut Tx| s.open_url(HELP, tx)),
            ),
        );
    }
    const SHOW: &str = "invites-show";
    let now = ui.show;
    let filter = ui::drop_pill(SHOW, now.label()).on_press(move |s: &mut State, tx: &mut Tx| {
        let rows = Show::ALL.map(|show| {
            Item::plain(show.label(), move |s, _| s.directory.connect.show = show)
                .checked(show == now)
                .into()
        });
        menus::show(s, rows.into(), [0.0; 2], tx);
        menus::beside(s, SHOW, rune::Side::Bottom, Align::Start);
    });
    let shown: Vec<_> = ui.invites.iter().filter(|one| now.holds(one)).collect();
    let body = body.child(row().w_full().pb(14.0).child(filter));
    if shown.is_empty() {
        return body.child(ui::notice(
            Icon::Mail,
            "No new invitations — yet",
            "But you’re in the right place to accept them. We’ll let you know when a new one comes in.",
        ));
    }
    let mut list = ui::scroller("invites").grow(1.0).pb(16.0).gap(16.0);
    for (label, incoming) in [("Sent", false), ("Received", true)] {
        let cards = shown.iter().filter(|one| one.incoming == incoming);
        let cards: Vec<_> = cards.map(|invite| card(s, invite)).collect();
        if !cards.is_empty() {
            list = list.child(
                text(label)
                    .role("heading")
                    .font(theme::BODY_BOLD)
                    .color(theme::muted())
                    .px(4.0),
            );
            list = list.children(cards);
        }
    }
    body.child(list)
}

/// The invitations that wait for an answer of the user, for the top of Activity.
pub fn to_review(s: &State) -> Option<El> {
    let ui = &s.directory.connect;
    let open = |one: &&Rc<Invite>| one.incoming && one.stage == Stage::Open;
    let cards = ui
        .invites
        .iter()
        .filter(open)
        .enumerate()
        .map(|(at, invite)| {
            let user = invite.from.as_ref();
            let name = user.map_or("Somebody", |user| user.name());
            let say = |words: String| text(words).font(theme::BODY).color(theme::muted());
            let what = if invite.direct {
                "invited you to direct message".to_owned()
            } else {
                format!("invited you to #{}", invite.channel_name)
            };
            let busy = ui.busy.as_ref() == Some(&invite.id);
            let note = (!invite.message.is_empty()).then(|| {
                row()
                    .w_full()
                    .pt(6.0)
                    .gap(12.0)
                    .child(el().w(4.0).h_full().radius(2.0).fill(theme::muted()))
                    .child(
                        text(invite.message.clone())
                            .font(theme::LABEL)
                            .color(theme::muted())
                            .shrink()
                            .wrap(),
                    )
            });
            let error = ui.error.as_ref().filter(|(id, _)| *id == invite.id);
            let team = org_icon(s, invite.team_icon.as_deref(), 16.0);
            let team = el().padding(2.0).radius(5.0).fill(theme::bg()).child(team);
            let face = el()
                .size(FACE, FACE)
                .child(ui::avatar(&s.pictures, user, FACE))
                .child(team.pin(None, None, Some(-4.0), Some(-4.0)));
            row()
                .key(format!("review-{}", invite.id))
                .role("listitem")
                .label(format!("{name} from {} {what}", invite.team))
                .w_full()
                .px(16.0)
                .pt(if at == 0 { 4.0 } else { 14.0 })
                .pb(16.0)
                .gap(11.0)
                .items_start()
                .border_sides(
                    [if at == 0 { 0.0 } else { 1.0 }, 0.0, 0.0, 0.0],
                    theme::border(),
                )
                .child(face)
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .child(
                            row()
                                .w_full()
                                .gap(4.0)
                                .child(words(name, theme::BODY_BOLD, theme::link()))
                                .child(say(format!("from {}", invite.team)).shrink().truncate()),
                        )
                        .child(say(what).shrink().truncate())
                        .children(note)
                        .child(
                            row()
                                .pt(10.0)
                                .gap(4.0)
                                .children(theme::as_page(|| actions(invite, busy))),
                        )
                        .children(error.map(|(_, error)| ui::alert(error).mt(8.0))),
                )
        });
    let cards: Vec<_> = cards.collect();
    (!cards.is_empty()).then(|| {
        col().w_full().px(16.0).py(16.0).child(
            col()
                .role("list")
                .label("Invitations to review")
                .w_full()
                .radius(8.0)
                .border(1.0, theme::border())
                .fill(if theme::is_page_light() {
                    theme::surface()
                } else {
                    theme::alpha(theme::BLACK, 0.3)
                })
                .child(
                    text("Invitations to review")
                        .font(theme::LABEL_BOLD)
                        .color(theme::muted())
                        .px(16.0)
                        .py(14.0),
                )
                .children(cards),
        )
    })
}

/// `Today at 9:00 AM`, or `Dec 19th`.
fn sent(s: &State, secs: i64) -> String {
    let day = times::day_of(secs);
    if times::day_of(times::now()) - day < 2 {
        return times::name(s, secs);
    }
    times::month_day(day, true)
}

/// `Expires tomorrow`, or `Expires December 31st`.
fn expires(secs: i64) -> String {
    let day = times::day_of(secs);
    match day - times::day_of(times::now()) {
        0 => "Expires today".into(),
        1 => "Expires tomorrow".into(),
        _ => format!("Expires {}", times::month_day(day, false)),
    }
}

fn quiet(label: impl Into<String>) -> El {
    text(label.into())
        .font(theme::LABEL)
        .color(theme::muted())
        .shrink()
        .truncate()
}

fn strong(label: &str) -> El {
    text(label.to_owned())
        .font(theme::LABEL_BOLD)
        .color(theme::muted())
        .shrink()
        .truncate()
}

/// The channel with its mark.
fn place(invite: &Invite, name: El, size: f32) -> El {
    let mark = if invite.private {
        Icon::Lock
    } else {
        Icon::Hash
    };
    row()
        .shrink()
        .gap(2.0)
        .center_y()
        .child(mark.el(size, theme::muted()))
        .child(name)
}

/// Who invited whom to what.
fn head(s: &State, invite: &Invite) -> El {
    let line = row().shrink().gap(4.0).center_y();
    match (invite.incoming, invite.direct) {
        (true, true) => line.child(quiet("You were invited to direct message with:")),
        (true, false) => {
            let user = invite.from.as_ref();
            line.child(ui::avatar(&s.pictures, user, 16.0).mr(2.0))
                .child(strong(user.map_or("Somebody", |user| user.full_name())))
                .child(quiet(format!("from {} invited you to join:", invite.team)))
        }
        (false, true) => line.child(quiet("Invited to direct message:")),
        (false, false) => line.child(quiet("Invited to")).child(place(
            invite,
            strong(&format!("{}:", invite.channel_name)),
            14.0,
        )),
    }
}

/// How far the invitation is, for the foot of its card. An open one says it beside the name.
fn state(s: &State, invite: &Invite) -> Option<(Icon, rune::Color, String)> {
    let own = |team: &str| team.is_empty() || *team == *s.store().team.name;
    Some(match &invite.stage {
        Stage::Open => return None,
        Stage::Waiting(team) => {
            let team = if own(team) {
                s.store().team.name.clone()
            } else {
                team.clone()
            };
            let what = format!("Awaiting admin approval from {team}");
            (Icon::Clock, theme::muted(), what)
        }
        Stage::Joined if invite.direct => (Icon::Check, theme::active(), "Accepted".into()),
        Stage::Joined => (Icon::Check, theme::active(), "Joined".into()),
        Stage::Denied(team) if own(team) => {
            (Icon::Close, theme::danger(), "Denied by your admin".into())
        }
        Stage::Denied(team) => {
            let what = format!("Denied by {team}’s admin");
            (Icon::Close, theme::danger(), what)
        }
        Stage::Expired => (Icon::Clock, theme::muted(), "Invitation has expired".into()),
        Stage::Revoked => (
            Icon::Close,
            theme::muted(),
            "Invitation has been revoked".into(),
        ),
    })
}

/// Where a joined person goes next.
fn next(s: &State, invite: &Invite) -> Option<El> {
    if invite.stage != Stage::Joined {
        return None;
    }
    if !invite.direct {
        let id = invite.channel.clone();
        s.store().channel(&id)?;
        return Some(
            ui::link("go", "Go to channel")
                .on_press(move |s: &mut State, tx: &mut Tx| s.open_channel(&id, tx)),
        );
    }
    let user = if invite.incoming {
        invite.from.as_ref()?
    } else {
        invite.by.as_ref()?
    };
    let id = user.id.clone();
    Some(
        ui::link("message", &format!("Message {}", user.name())).on_press(
            move |s: &mut State, tx: &mut Tx| s.message_people(std::slice::from_ref(&id), tx),
        ),
    )
}

fn actions(invite: &Rc<Invite>, busy: bool) -> Vec<El> {
    let one = invite.clone();
    match (&invite.stage, invite.incoming) {
        (Stage::Open, true) => {
            let label = if busy { "Accepting…" } else { "Accept" };
            let same = invite.clone();
            vec![
                ui::small_button("ignore", "Ignore", Look::Plain)
                    .disabled(busy)
                    .on_press(move |s: &mut State| ignore(s, &one)),
                ui::small_button("accept", label, Look::Primary)
                    .disabled(busy)
                    .on_press(move |s: &mut State| accept(s, &same)),
            ]
        }
        (Stage::Open | Stage::Waiting(_), false) => {
            let label = if busy { "Revoking…" } else { "Revoke" };
            vec![
                ui::small_button("revoke", label, Look::Plain)
                    .disabled(busy)
                    .on_press(move |s: &mut State| revoke(s, &one)),
            ]
        }
        _ => Vec::new(),
    }
}

fn card(s: &State, invite: &Rc<Invite>) -> El {
    let ui = &s.directory.connect;
    let plate = |icon: Icon, fill, ink| {
        let plate = el().size(FACE, FACE).radius(4.0).center().fill(fill);
        plate.child(icon.el(20.0, ink))
    };
    let bold = |label: &str| words(label, theme::BODY_BOLD, theme::text());
    let live = invite.stage == Stage::Open;
    let (face, name) = match (invite.incoming, invite.direct, &invite.by) {
        (true, false, _) => (
            org_icon(s, invite.team_icon.as_deref(), FACE),
            place(invite, bold(&invite.channel_name), 16.0),
        ),
        (true, true, _) => {
            let user = invite.from.as_ref();
            let name = user.map_or("Somebody", |user| user.full_name());
            (ui::avatar(&s.pictures, user, FACE), bold(name))
        }
        (false, _, Some(user)) => (
            ui::avatar(&s.pictures, Some(user), FACE),
            bold(user.full_name()),
        ),
        (false, direct, None) => {
            let icon = if direct { Icon::Bubble } else { Icon::Connect };
            let (fill, ink) = if live {
                (theme::alpha(theme::active(), 0.12), theme::active())
            } else {
                (theme::raised(), theme::muted())
            };
            (plate(icon, fill, ink), bold(&invite.email))
        }
    };
    let detail = match (&invite.stage, invite.incoming, invite.direct) {
        (Stage::Open, false, _) if invite.until > 0 => expires(invite.until),
        (_, true, true) => invite.team.clone(),
        (_, false, _) if invite.by.is_some() => invite.email.clone(),
        _ => String::new(),
    };
    let label = match (invite.incoming, invite.direct) {
        (true, false) => format!("#{}", invite.channel_name),
        _ => invite.email.clone(),
    };
    let busy = ui.busy.as_ref() == Some(&invite.id);
    let body = col()
        .w_full()
        .px(16.0)
        .pt(8.0)
        .pb(14.0)
        .gap(5.0)
        .child(
            row()
                .w_full()
                .gap(12.0)
                .center_y()
                .child(head(s, invite).grow(1.0))
                .child(quiet(sent(s, invite.sent))),
        )
        .child(
            row()
                .w_full()
                .gap(12.0)
                .center_y()
                .child(face)
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .child(name)
                        .children((!detail.is_empty()).then(|| quiet(detail))),
                )
                .child(row().gap(4.0).children(actions(invite, busy))),
        )
        .children((!invite.message.is_empty()).then(|| {
            row()
                .w_full()
                .pt(8.0)
                .gap(12.0)
                .child(el().w(4.0).h_full().radius(8.0).fill(theme::edge()))
                .child(
                    text(invite.message.clone())
                        .font(theme::BODY)
                        .color(theme::muted())
                        .shrink()
                        .wrap(),
                )
        }));
    let foot = |icon: Icon, tint, what: String| {
        row()
            .w_full()
            .min_h(34.0)
            .px(16.0)
            .py(6.0)
            .gap(4.0)
            .center_y()
            .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
            .child(icon.el(14.0, tint))
            .child(
                text(what)
                    .font(theme::LABEL)
                    .color(theme::muted())
                    .shrink()
                    .wrap(),
            )
    };
    let failed = ui.error.as_ref().filter(|(id, _)| *id == invite.id);
    let foot = match (failed, state(s, invite)) {
        (Some((_, error)), _) => {
            Some(foot(Icon::Alert, theme::danger(), error.clone()).role("alert"))
        }
        (None, Some((icon, tint, what))) => {
            let ended = matches!(invite.stage, Stage::Expired | Stage::Revoked);
            let line = foot(icon, tint, what);
            let line = if ended {
                line.fill(theme::raised())
            } else {
                line
            };
            Some(line.children(next(s, invite).map(|link| {
                row()
                    .pl(4.0)
                    .gap(8.0)
                    .center_y()
                    .child(el().w(1.0).h(13.0).fill(theme::edge()))
                    .child(link.font(theme::LABEL_BOLD))
            })))
        }
        (None, None) if invite.incoming && invite.until > 0 => {
            Some(foot(Icon::Clock, theme::muted(), expires(invite.until)))
        }
        (None, None) => None,
    };
    col()
        .key(format!("invite-{}", invite.id))
        .role("group")
        .label(label)
        .w_full()
        .radius(8.0)
        .clip_rounded(8.0)
        .border(1.0, theme::border())
        .child(body)
        .children(foot)
}
