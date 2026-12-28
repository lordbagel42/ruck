//! Who may do what in a channel: its managers, who posts, and its email address.

use ruck_slack::Id;
use ruck_slack::engine::Cmd;
use rune::{Align, El, Side, Tx, col, el, row, text};
use serde_json::{Value, json};

use crate::icons::Icon;
use crate::menus::{self, Item};
use crate::overlay::{self, Overlay};
use crate::picker::{Picker, Spec};
use crate::state::State;
use crate::switcher::Target;
use crate::ui::{self, Look};
use crate::{settings, theme};

/// Slack's role that manages a channel.
const MANAGER: &str = "Rl0A";
const HELP_POSTING: &str = "https://slack.com/help/articles/360004635551";
const HELP_EMAIL: &str = "https://slack.com/help/articles/206819278";

#[derive(Default)]
pub struct Ui {
    channel: Id,
    /// `None` until Slack names them.
    managers: Option<Vec<Id>>,
    posting: Option<Posting>,
    email: Option<String>,
    // What a window changes.
    pub people: Picker,
    draft: Posting,
    busy: bool,
    error: Option<String>,
}

#[cfg(test)]
impl Ui {
    /// How many managers the channel has, and whether the rules for posts are here.
    pub fn knows(&self) -> (usize, bool) {
        let managers = self.managers.as_ref().map_or(0, Vec::len);
        (managers, self.posting.is_some())
    }

    pub fn has_email(&self) -> bool {
        self.email.is_some()
    }
}

/// Who may write in a channel.
#[derive(Clone, Debug, Default, PartialEq)]
struct Posting {
    who: Who,
    people: Vec<Id>,
    threads: bool,
    broadcasts: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Who {
    #[default]
    Everyone,
    /// Everyone but guests.
    Members,
    Admins,
    /// Admins and the people that the user names.
    Some,
}

impl Who {
    const ALL: [Self; 4] = [Self::Everyone, Self::Members, Self::Admins, Self::Some];

    fn label(self) -> &'static str {
        match self {
            Self::Everyone => "Everyone",
            Self::Members => "Everyone, except guests",
            Self::Admins => "Admins only",
            Self::Some => "Admins, plus specific people",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Window {
    Managers,
    Posting,
    Email,
}

/// Asks who manages the channel and who may post in it.
pub fn load(s: &mut State, channel: &Id) {
    s.admin = Ui {
        channel: channel.clone(),
        ..Ui::default()
    };
    let at = channel.clone();
    let params = vec![("entity_id", channel.to_string())];
    s.ask(
        "admin.roles.entity.listAssignments",
        params,
        move |s, result, _| {
            if s.admin.channel != at {
                return;
            }
            // Slack refuses this to some guests. The card is empty for them.
            let found = result.unwrap_or_default();
            let roles = found["role_assignments"].as_array();
            let mut roles = roles.into_iter().flatten();
            let people = roles.find(|role| role["role_id"] == MANAGER);
            let people = people.map_or(&Value::Null, |role| &role["users"]);
            s.admin.managers = Some(ids(people));
            let unknown = s.admin.managers.clone().unwrap_or_default();
            for user in unknown {
                s.user_name(&user);
            }
            fill(s, Window::Managers);
        },
    );
    load_posting(s, channel);
}

fn ids(list: &Value) -> Vec<Id> {
    let list = list.as_array().into_iter().flatten();
    list.filter_map(|id| id.as_str().map(Id::new)).collect()
}

/// Slack keeps each setting on its own.
fn load_posting(s: &mut State, channel: &Id) {
    let names = ["who_can_post", "can_thread", "enable_at_here"];
    for name in names {
        let at = channel.clone();
        let params = vec![
            ("channel_id", channel.to_string()),
            ("pref_name", name.to_owned()),
        ];
        s.ask("channels.prefs.get", params, move |s, result, _| {
            let Some(found) = result.ok().filter(|_| s.admin.channel == at) else {
                return;
            };
            let value = &found["pref_value"];
            let role = value["type"][0].as_str().unwrap_or("ra");
            let me = s.store().me.clone();
            let known = s.admin.posting.get_or_insert_with(|| Posting {
                threads: true,
                broadcasts: true,
                ..Posting::default()
            });
            match name {
                "who_can_post" => {
                    known.people = ids(&value["user"]);
                    known.people.retain(|user| *user != me);
                    known.who = match role {
                        "regular" => Who::Members,
                        "admin" | "owner" | "org_admin" if known.people.is_empty() => Who::Admins,
                        "admin" | "owner" | "org_admin" => Who::Some,
                        _ => Who::Everyone,
                    };
                }
                "can_thread" => known.threads = matches!(role, "ra" | "all"),
                _ => known.broadcasts = value["enabled"] != false,
            }
            fill(s, Window::Posting);
        });
    }
}

// ---- in the details ----

fn quiet(label: impl Into<String>) -> El {
    text(label.into())
        .font(theme::BODY)
        .color(theme::text())
        .wrap()
}

/// A heading with an Edit link beside it, and what it tells below.
pub fn section(key: &str, label: &str, edit: Option<Window>, content: Vec<El>) -> El {
    let edit = edit.map(|window| {
        ui::link(format!("edit-{key}"), "Edit")
            .font(theme::LABEL_BOLD)
            .label(format!("Edit {label}"))
            .on_press(move |s: &mut State, tx: &mut Tx| open(s, window, tx))
    });
    col()
        .w_full()
        .px(20.0)
        .py(17.0)
        .child(
            row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(text(label).font(theme::BODY_BOLD).color(theme::text()))
                .child(rune::spacer())
                .children(edit),
        )
        .children(content)
}

pub fn managers(s: &State) -> El {
    let ui = &s.admin;
    let content = match &ui.managers {
        None => vec![quiet("Loading…").color(theme::muted())],
        Some(none) if none.is_empty() => vec![
            quiet("This channel doesn\u{2019}t have any Channel Managers yet."),
            ui::link("add-managers", "Add Channel Managers")
                .on_press(|s: &mut State, tx: &mut Tx| open(s, Window::Managers, tx)),
        ],
        Some(people) => {
            let names = people.iter().enumerate().map(|(at, user)| {
                let to = user.clone();
                let comma = if at + 1 < people.len() { "," } else { "" };
                ui::link(
                    format!("manager-{user}"),
                    &format!("{}{comma}", s.user_name(user)),
                )
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    s.overlay = None;
                    s.open_profile(&to, tx);
                })
            });
            vec![row().w_full().flex_wrap().gap(4.0).children(names)]
        }
    };
    section("managers", "Managed by", Some(Window::Managers), content)
}

pub fn posting(s: &State) -> El {
    let mut content = Vec::new();
    if let Some(known) = &s.admin.posting {
        let who = match known.who {
            Who::Everyone => "Everyone can post",
            Who::Members => "Everyone except guests can post",
            Who::Admins => "Only admins can post",
            Who::Some => "Only admins and specific people can post",
        };
        let threads = if known.threads {
            "Everyone can reply to messages"
        } else {
            "No one can reply to messages"
        };
        let broadcasts = if known.broadcasts {
            "People can use @channel and @here mentions"
        } else {
            "No one can use @channel or @here mentions"
        };
        content.extend([who, threads, broadcasts].map(|line| {
            row()
                .w_full()
                .pl(8.0)
                .gap(8.0)
                .child(quiet("•"))
                .child(quiet(line).shrink())
        }));
    }
    content.push(
        ui::link("posting-help", "Learn more")
            .on_press(|s: &mut State, tx: &mut Tx| s.open_url(HELP_POSTING, tx)),
    );
    section(
        "posting",
        "Posting permissions",
        Some(Window::Posting),
        content,
    )
}

/// Lets the user choose who changes the tabs of a channel.
pub fn tabs(channel: &ruck_slack::model::Channel) -> El {
    let label = |managers: bool| {
        if managers {
            "Channel managers"
        } else {
            "Everyone"
        }
    };
    let now = channel.managed_tabs;
    let id = channel.id.clone();
    let select = ui::select("who-changes-tabs", label(now))
        .w(222.0)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let rows = [false, true].map(|managers| {
                let id = id.clone();
                Item::plain(label(managers), move |s, _| {
                    let who = if managers { "managers" } else { "everyone" };
                    let props = json!({"who_can_manage_tabs": who}).to_string();
                    s.send(Cmd::Act {
                        what: "change who manages the tabs",
                        method: "conversations.setProperties",
                        params: vec![("channel_id", id.to_string()), ("props", props)],
                        refresh: Some(id.clone()),
                    });
                })
                .checked(managers == now)
                .into()
            });
            menus::show(s, rows.into(), [0.0; 2], tx);
            menus::beside(s, "who-changes-tabs", Side::Bottom, Align::Start);
        });
    section(
        "tabs",
        "Choose who can add, remove, and reorder tabs",
        None,
        vec![select.mt(8.0)],
    )
}

// ---- windows ----

pub fn open(s: &mut State, window: Window, tx: &mut Tx) {
    let ui = &mut s.admin;
    ui.busy = false;
    ui.error = None;
    ui.people = Picker::default();
    match window {
        Window::Managers => tx.focus_when_shown(MANAGERS.key, false),
        Window::Posting => {}
        Window::Email => {
            let channel = ui.channel.clone();
            if ui.email.is_none() {
                let params = vec![("conversation_id", channel.to_string())];
                s.ask(
                    "conversations.emailaddresses.info",
                    params,
                    |s, result, _| {
                        if let Ok(found) = result {
                            s.admin.email = address(&found["conversation_email_addresses"][0]);
                        }
                    },
                );
            }
        }
    }
    overlay::push(s, Overlay::ChannelAdmin(window));
    fill(s, window);
}

/// Shows the rules as they are now in their window, if it is open.
fn fill(s: &mut State, window: Window) {
    if !matches!(&s.overlay, Some(Overlay::ChannelAdmin(open)) if *open == window) {
        return;
    }
    let ui = &mut s.admin;
    let people = match window {
        Window::Managers => ui.managers.clone().unwrap_or_default(),
        Window::Posting => {
            ui.draft = ui.posting.clone().unwrap_or_default();
            ui.draft.people.clone()
        }
        Window::Email => return,
    };
    ui.people.to = people.into_iter().map(Target::User).collect();
}

fn address(found: &Value) -> Option<String> {
    found["address"].as_str().map(str::to_owned)
}

fn is_member(s: &State, target: &Target) -> bool {
    let Target::User(user) = target else {
        return false;
    };
    let store = s.store();
    let members = store.members(&s.admin.channel);
    members.is_none_or(|members| members.contains(user))
}

const MANAGERS: Spec = Spec {
    key: "channel-managers",
    label: "Channel Managers",
    get: |s| &s.admin.people,
    of: |s| &mut s.admin.people,
    allow: is_member,
    changed: |s, _| s.admin.error = None,
};

const WRITERS: Spec = Spec {
    key: "channel-writers",
    label: "People",
    get: |s| &s.admin.people,
    of: |s| &mut s.admin.people,
    allow: is_member,
    changed: |s, _| s.admin.error = None,
};

pub fn view(s: &State, window: Window) -> El {
    match window {
        Window::Managers => managers_view(s),
        Window::Posting => posting_view(s),
        Window::Email => email_view(s),
    }
}

fn failed(error: &str) -> String {
    let known = [
        (
            "no_channel_manager",
            "Add a channel manager first, so that somebody can change this back.",
        ),
        (
            "not_permitted",
            "Only admins and channel managers can change this.",
        ),
        (
            "restricted_action",
            "Only admins and channel managers can change this.",
        ),
        (
            "too_many_users",
            "Only 100 people and workflows can post in this channel.",
        ),
        (
            "feature_not_enabled",
            "This workspace does not have channel managers.",
        ),
    ];
    let found = known.iter().find(|(code, _)| error.contains(code));
    found.map_or_else(|| error.to_owned(), |(_, words)| (*words).to_owned())
}

fn managers_view(s: &State) -> El {
    let ui = &s.admin;
    let now = ui.managers.clone().unwrap_or_default();
    let people = ui.people.people();
    let same = now.len() == people.len() && now.iter().all(|user| people.contains(user));
    let mut body = vec![
        quiet("Channel Managers must be existing members of this channel."),
        MANAGERS.field(
            s,
            if ui.people.to.is_empty() {
                "Select members"
            } else {
                ""
            },
        ),
    ];
    body.extend(MANAGERS.list(s, 472.0));
    body.extend(ui.error.as_deref().map(ui::alert));
    let place = ui::place_name(s, &ui.channel);
    let (title, ok) = if now.is_empty() {
        (format!("Add Channel Managers for {place}"), "Add")
    } else {
        (format!("Channel Managers for {place}"), "Save Changes")
    };
    ui::modal(
        "channel-managers-window",
        &title,
        520.0,
        body,
        vec![
            ui::button("managers-cancel", "Cancel", Look::Plain).on_press(overlay::close),
            ui::button("managers-save", ok, Look::Primary)
                .disabled(ui.busy || same || ui.managers.is_none())
                .default_button()
                .on_press(save_managers),
        ],
        overlay::close,
    )
}

pub fn member_button(s: &State, id: &Id, user: &Id) -> Option<El> {
    let store = s.store();
    let channel = store.channel(id)?;
    let me = store.user(&store.me)?;
    let target = store.user(user)?;
    if channel.is_dm()
        || channel.is_archived
        || !channel.is_member
        || me.is_guest
        || user == &store.me
        || target.is_bot
        || id != &s.admin.channel
    {
        return None;
    }
    let managers = s.admin.managers.as_ref()?;
    let manage = store.is_admin() || managers.contains(&store.me);
    let kick = !channel.is_general && (manage || channel.creator.as_ref() == Some(&store.me));
    let role = manage && !target.is_guest;
    if !role && !kick {
        return None;
    }
    let manager = managers.contains(user);
    let user = user.clone();
    let key = format!("member-menu-{user}");
    Some(
        ui::icon_button(key.clone(), "Member actions", Icon::More)
            .border(1.0, theme::border())
            .fill(theme::bg())
            .group_opacity(0.0, 1.0)
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let mut rows = Vec::new();
                if role {
                    let action = if manager {
                        MemberAction::Demote
                    } else {
                        MemberAction::Promote
                    };
                    rows.push(action.item(&user).into());
                }
                if kick {
                    rows.push(MemberAction::Remove.item(&user).danger().into());
                }
                menus::show(s, rows, [0.0; 2], tx);
                menus::beside(s, key.clone(), Side::Bottom, Align::End);
            }),
    )
}

#[derive(Clone, Copy)]
enum MemberAction {
    Promote,
    Demote,
    Remove,
}

impl MemberAction {
    fn item(self, user: &Id) -> Item {
        let user = user.clone();
        let label = match self {
            Self::Promote => "Make Channel Manager",
            Self::Demote => "Remove from Channel Managers",
            Self::Remove => "Remove from channel",
        };
        Item::plain(label, move |s, _| {
            let channel = s.admin.channel.clone();
            let place = ui::place_name(s, &channel);
            let name = s.user_name(&user);
            let (title, text) = match self {
                Self::Promote => (
                    format!("Make {name} a Channel Manager of {place}?"),
                    "This person will be able to manage all aspects of the channel.",
                ),
                Self::Demote => (
                    format!("Remove {name} as a Channel Manager of {place}?"),
                    "This person will remain a member of the channel.",
                ),
                Self::Remove => (
                    format!("Remove {name} from {place}?"),
                    "This person will no longer be a member of the channel. Their messages will stay in the channel.",
                ),
            };
            let user = user.clone();
            overlay::confirm(
                s,
                overlay::Confirm {
                    title,
                    text: text.into(),
                    ok: label.into(),
                    danger: !matches!(self, Self::Promote),
                    run: std::rc::Rc::new(move |s, _| {
                        let channel = channel.clone();
                        let user = user.clone();
                        let (method, params) = match self {
                            Self::Remove => (
                                "conversations.kick",
                                vec![("channel", channel.to_string()), ("user", user.to_string())],
                            ),
                            _ => (
                                if matches!(self, Self::Promote) {
                                    "admin.roles.addMembers"
                                } else {
                                    "admin.roles.removeMembers"
                                },
                                manager_params(&channel, user.to_string()),
                            ),
                        };
                        s.ask(method, params, move |s, result, tx| {
                            if let Err(error) = result {
                                s.toast(failed(&error), tx);
                                return;
                            }
                            if matches!(self, Self::Remove) {
                                s.send(Cmd::Members(channel.clone()));
                                s.send(Cmd::CountMembers(channel.clone()));
                            }
                            if s.admin.channel == channel
                                && let Some(people) = &mut s.admin.managers
                            {
                                people.retain(|id| id != &user);
                                if matches!(self, Self::Promote) {
                                    people.push(user);
                                }
                            }
                        });
                    }),
                },
            );
        })
    }
}

fn manager_params(channel: &Id, users: String) -> Vec<(&'static str, String)> {
    vec![
        ("role_id", MANAGER.to_owned()),
        ("role_scopes", channel.to_string()),
        ("user_ids", users),
    ]
}

fn save_managers(s: &mut State, _: &mut Tx) {
    let before = s.admin.managers.clone().unwrap_or_default();
    let after = s.admin.people.people();
    let but = |all: &[Id], not: &[Id]| -> Vec<String> {
        let left = all.iter().filter(|user| !not.contains(user));
        left.map(Id::to_string).collect()
    };
    let changes = [
        ("admin.roles.addMembers", but(&after, &before)),
        ("admin.roles.removeMembers", but(&before, &after)),
    ];
    s.admin.busy = true;
    let changes: Vec<_> = changes
        .into_iter()
        .filter(|(_, users)| !users.is_empty())
        .collect();
    let count = changes.len();
    for (at, (method, users)) in changes.into_iter().enumerate() {
        let params = manager_params(&s.admin.channel, users.join(","));
        let after = after.clone();
        s.ask(method, params, move |s, result, tx| {
            if let Err(error) = result {
                s.admin.busy = false;
                s.admin.error = Some(failed(&error));
            } else if at + 1 == count && s.admin.error.is_none() {
                s.admin.busy = false;
                s.admin.managers = Some(after);
                overlay::close(s, tx);
            }
        });
    }
}

fn posting_view(s: &State) -> El {
    let ui = &s.admin;
    let draft = &ui.draft;
    let mut body = vec![
        text("Who can post in this channel?")
            .font(theme::BODY_BOLD)
            .color(theme::text()),
        col().w_full().gap(4.0).children(Who::ALL.map(|who| {
            settings::option(
                format!("post-{who:?}"),
                who.label(),
                "",
                draft.who == who,
                true,
            )
            .on_press(move |s: &mut State, tx: &mut Tx| {
                s.admin.draft.who = who;
                if who == Who::Some {
                    tx.focus_when_shown(WRITERS.key, false);
                }
            })
        })),
    ];
    if draft.who == Who::Some {
        let hint = if ui.people.to.is_empty() {
            "Select people…"
        } else {
            ""
        };
        body.push(WRITERS.field(s, hint));
        body.extend(WRITERS.list(s, 472.0));
    }
    // Where everyone may post, everyone may reply.
    if draft.who != Who::Everyone {
        body.push(
            settings::option(
                "allow-threads",
                "Allow threads",
                "Everyone will be able to add replies to messages posted in this channel, \
                 regardless of overall posting permissions",
                draft.threads,
                false,
            )
            .on_press(|s: &mut State| s.admin.draft.threads = !s.admin.draft.threads),
        );
    }
    body.push(
        settings::option(
            "allow-broadcasts",
            "Allow @here and @channel mentions",
            "These mentions notify everyone in the channel.",
            draft.broadcasts,
            false,
        )
        .on_press(|s: &mut State| s.admin.draft.broadcasts = !s.admin.draft.broadcasts),
    );
    body.extend(ui.error.as_deref().map(ui::alert));
    let mut wanted = draft.clone();
    wanted.people = ui.people.people();
    let same = ui.posting.as_ref() == Some(&wanted);
    ui::modal(
        "posting-window",
        "Posting permissions",
        520.0,
        body,
        vec![
            ui::button("posting-cancel", "Cancel", Look::Plain).on_press(overlay::close),
            ui::button("posting-save", "Save Changes", Look::Primary)
                .disabled(ui.busy || same || ui.posting.is_none())
                .default_button()
                .on_press(save_posting),
        ],
        overlay::close,
    )
}

fn save_posting(s: &mut State, _: &mut Tx) {
    let mut wanted = s.admin.draft.clone();
    wanted.people = if wanted.who == Who::Some {
        s.admin.people.people()
    } else {
        Vec::new()
    };
    let mut who = match wanted.who {
        Who::Everyone => "type:ra",
        Who::Members => "type:regular",
        Who::Admins | Who::Some => "type:admin",
    }
    .to_owned();
    if wanted.who == Who::Some {
        // The user stays able to post, as in Slack.
        for user in wanted.people.iter().chain([&s.store().me]) {
            who.push_str(&format!(",user:{user}"));
        }
    }
    let threads = if wanted.threads { "type:ra" } else { &who };
    let on = wanted.broadcasts.to_string();
    let prefs = json!({"who_can_post": who, "can_thread": threads,
        "enable_at_here": on, "enable_at_channel": on});
    let channel = s.admin.channel.clone();
    let params = vec![
        ("channel_id", channel.to_string()),
        ("prefs", prefs.to_string()),
    ];
    s.admin.busy = true;
    s.admin.error = None;
    s.ask("channels.prefs.set", params, move |s, result, tx| {
        s.admin.busy = false;
        match result {
            Ok(_) => {
                s.admin.posting = Some(wanted);
                overlay::close(s, tx);
                s.send(Cmd::ChannelInfo(channel));
            }
            Err(error) => s.admin.error = Some(failed(&error)),
        }
    });
}

/// The card that opens the window with the address.
pub fn email_card() -> El {
    row()
        .key("channel-email")
        .role("button")
        .label("Send emails to this channel")
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .w_full()
        .px(20.0)
        .py(18.0)
        .gap(12.0)
        .center_y()
        .hover_fill(theme::hover())
        .on_press(|s: &mut State, tx: &mut Tx| open(s, Window::Email, tx))
        .child(
            el().size(36.0, 36.0)
                .radius(4.0)
                .center()
                .fill(theme::link_wash())
                .child(Icon::MailIn.el(20.0, theme::link())),
        )
        .child(
            col()
                .shrink()
                .child(
                    text("Send emails to this channel")
                        .font(theme::BODY_BOLD)
                        .color(theme::text()),
                )
                .child(quiet(
                    "Get an email address that posts incoming emails in this channel.",
                )),
        )
}

fn email_view(s: &State) -> El {
    let ui = &s.admin;
    let place = ui::place_name(s, &ui.channel);
    let mut body = vec![
        col()
            .w_full()
            .child(quiet(format!(
                "Emails sent to this email address will be posted in the {place} channel."
            )))
            .child(
                ui::link("email-help", "How to use this address")
                    .on_press(|s: &mut State, tx: &mut Tx| s.open_url(HELP_EMAIL, tx)),
            ),
    ];
    let mut buttons = Vec::new();
    match &ui.email {
        Some(address) => {
            let copied = address.clone();
            body.push(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(
                        row()
                            .grow(1.0)
                            .shrink()
                            .h(36.0)
                            .px(12.0)
                            .center_y()
                            .radius(8.0)
                            .border(1.0, theme::input_edge())
                            .child(
                                text(address.clone())
                                    .font(theme::BODY)
                                    .color(theme::text())
                                    .selectable(true)
                                    .shrink()
                                    .truncate(),
                            ),
                    )
                    .child(
                        ui::button("copy-email", "Copy", Look::Primary)
                            .default_button()
                            .on_press(move |s: &mut State, tx: &mut Tx| {
                                menus::copy(s, copied.clone(), "the email address", tx);
                            }),
                    ),
            );
        }
        None => buttons.push(
            ui::button("get-email", "Get Email Address", Look::Primary)
                .disabled(ui.busy)
                .default_button()
                .on_press(|s: &mut State| {
                    s.admin.busy = true;
                    s.admin.error = None;
                    let params = vec![("conversation_id", s.admin.channel.to_string())];
                    let method = "conversations.emailaddresses.create";
                    s.ask(method, params, |s, result, _| {
                        s.admin.busy = false;
                        match result {
                            Ok(made) => {
                                let one = &made["conversation_email_address"];
                                let listed = &made["conversation_email_addresses"][0];
                                s.admin.email = address(one).or_else(|| address(listed));
                            }
                            Err(_) => {
                                let place = ui::place_name(s, &s.admin.channel);
                                s.admin.error =
                                    Some(format!("Failed to get email address for {place}"));
                            }
                        }
                    });
                }),
        ),
    }
    body.extend(ui.error.as_deref().map(ui::alert));
    ui::modal(
        "email-window",
        &format!("Send emails to {place}"),
        580.0,
        body,
        buttons,
        overlay::close,
    )
}
