//! What Slack does itself in the `/` list: the commands that need no app, and the shortcuts that
//! open a window or a page.

use taut_slack::body::{Block, Body, Inline, to_mrkdwn};
use taut_slack::engine::Cmd;
use taut_slack::model::{Channel, Command};
use taut_slack::store::{Level, rank};

use rune::Tx;

use super::{Spot, extras, insert, key, snippet};
use crate::details::{self, Tab};
use crate::state::{Pane, State};
use crate::theme::{self, Mode};
use crate::{
    activity, builder, compose, create, directory, downloads, drafts, files, invite, later, menus,
    messages, notify, settings, switcher, times, workflows,
};

/// What the app runs by itself. Slack answers for the rest.
type Local = fn(&mut State, &Spot, &Body, &mut Tx) -> bool;

struct Own {
    /// The names, with the one that the list shows in front.
    names: &'static [&'static str],
    usage: &'static str,
    about: &'static str,
    run: Local,
}

const fn own(
    names: &'static [&'static str],
    usage: &'static str,
    about: &'static str,
    run: Local,
) -> Own {
    Own {
        names,
        usage,
        about,
        run,
    }
}

const ASK_SLACK: Local = |_, _, _, _| false;

const COMMANDS: &[Own] = &[
    own(
        &["/archive"],
        "",
        "Archive the current channel",
        |s, spot, _, _| {
            details::archive(s, &spot.channel);
            true
        },
    ),
    own(
        &["/collapse"],
        "",
        "Collapse all files in the current channel or thread (opposite of /expand)",
        |s, spot, _, _| {
            fold(s, spot, true);
            true
        },
    ),
    own(
        &["/expand"],
        "",
        "Expand all files in the current channel or thread (opposite of /collapse)",
        |s, spot, _, _| {
            fold(s, spot, false);
            true
        },
    ),
    own(
        &["/invite_people"],
        "[name@example.com, ...]",
        "Invite people to your Slack workspace",
        |s, _, _, tx| {
            invite::open(s, tx);
            true
        },
    ),
    own(
        &["/leave", "/close", "/part"],
        "",
        "Leave a channel",
        |s, spot, _, _| {
            let channel = here(s, spot).filter(|channel| channel.is_member && !channel.is_dm());
            if let Some(channel) = &channel {
                menus::leave(s, channel);
            }
            channel.is_some()
        },
    ),
    own(
        &["/msg", "/dm"],
        "[your message]",
        "Send a direct message to a channel member",
        ASK_SLACK,
    ),
    own(
        &["/open", "/join"],
        "[channel]",
        "Open a channel",
        |s, _, rest, tx| {
            let typed = to_mrkdwn(rest);
            let typed = typed.trim().trim_start_matches('#').to_lowercase();
            let id = match rest.first() {
                Some(Block::Text(line)) => line.iter().find_map(|part| match part {
                    Inline::Channel { id, .. } => Some(id.clone()),
                    _ => None,
                }),
                _ => None,
            };
            let id = id.or_else(|| {
                let store = s.store();
                let mut all = store.channels();
                let found = all.find(|channel| !channel.is_dm() && channel.name == typed);
                found.map(|channel| channel.id.clone())
            });
            if let Some(id) = &id {
                s.open_channel(id, tx);
            }
            id.is_some()
        },
    ),
    own(
        &["/remove", "/kick"],
        "[@someone]",
        "Remove someone from the channel",
        ASK_SLACK,
    ),
    own(
        &["/rename"],
        "[new name]",
        "Rename a channel",
        |s, spot, rest, tx| rest.is_empty() && edit(s, spot, details::Field::Name, tx),
    ),
    own(
        &["/search", "/s"],
        "[your text]",
        "Search Slack messages and files",
        |s, _, rest, tx| {
            switcher::open_search(s, &to_mrkdwn(rest), tx);
            true
        },
    ),
    own(
        &["/shortcuts", "/keys"],
        "",
        "Open the keyboard shortcuts dialog",
        |s, _, _, tx| {
            s.open_pane(Some(Pane::Shortcuts), tx);
            true
        },
    ),
    own(
        &["/topic"],
        "[new topic]",
        "Set the channel topic",
        |s, spot, rest, tx| rest.is_empty() && edit(s, spot, details::Field::Topic, tx),
    ),
];

/// Slack offers this one only where the workspace has GIFs.
const GIF: Own = own(
    &["/gif"],
    "[search terms]",
    "A GIF is worth a thousand words",
    |s, spot, rest, tx| {
        extras::open_gifs(s, format!("{}-emoji", key(spot)), tx);
        crate::gifs::find(s, &to_mrkdwn(rest));
        true
    },
);

fn all(s: &State) -> impl Iterator<Item = &'static Own> {
    let gifs = crate::gifs::are_on(s);
    COMMANDS.iter().chain(gifs.then_some(&GIF))
}

/// The commands that match, with Slack's words for those that the server knows too.
pub(super) fn commands(s: &State, query: &str) -> Vec<Command> {
    let store = s.store();
    let fits = |name: &str| name[1..].starts_with(query);
    let mut found: Vec<Command> = store
        .commands
        .iter()
        .filter(|command| fits(&command.name))
        .cloned()
        .collect();
    for own in all(s) {
        let known = |name: &str| store.commands.iter().any(|known| known.name == name);
        if known(own.names[0]) {
            continue;
        }
        if let Some(name) = own.names.iter().find(|name| fits(name)) {
            found.push(Command {
                name: (*name).to_owned(),
                description: own.about.to_owned(),
                usage: own.usage.to_owned(),
                app: String::new(),
            });
        }
    }
    found
}

pub(super) fn is_known(s: &State, name: &str) -> bool {
    all(s).any(|own| own.names.contains(&name))
}

/// Does what the command says, where Slack needs no answer from its server for it.
pub(super) fn run_command(
    s: &mut State,
    spot: &Spot,
    name: &str,
    rest: &Body,
    tx: &mut Tx,
) -> bool {
    let own = all(s).find(|own| own.names.contains(&name));
    own.is_some_and(|own| (own.run)(s, spot, rest, tx))
}

fn here(s: &State, spot: &Spot) -> Option<Channel> {
    s.store().channel(&spot.channel).cloned()
}

fn fold(s: &mut State, spot: &Spot, folded: bool) {
    let spot = messages::Spot::new(s, &spot.channel, spot.thread);
    messages::fold_all(s, &spot, folded);
}

fn edit(s: &mut State, spot: &Spot, field: details::Field, tx: &mut Tx) -> bool {
    details::open(s, &spot.channel, Tab::About, tx);
    details::edit(s, field, tx);
    true
}

type Run = fn(&mut State, &Spot, &mut Tx);

/// A shortcut of Slack's own.
#[derive(Clone, Copy, Debug)]
pub(super) struct Shortcut {
    pub label: &'static str,

    run: Run,
}

impl PartialEq for Shortcut {
    fn eq(&self, other: &Self) -> bool {
        self.label == other.label
    }
}

impl Shortcut {
    pub fn run(self, s: &mut State, spot: &Spot, tx: &mut Tx) {
        (self.run)(s, spot, tx);
    }
}

fn set_level(s: &mut State, spot: &Spot, level: Level) {
    let cmds = s.store_mut().set_level(&spot.channel, level);
    for cmd in cmds {
        s.send(cmd);
    }
}

fn follow(s: &mut State, spot: &Spot, on: bool) {
    if let Some(root) = spot.thread {
        let cmd = s.store_mut().follow(&spot.channel, root, on);
        s.send(cmd);
    }
}

/// The shortcuts that make sense in this box and match, with how well they do.
#[rustfmt::skip]
pub(super) fn shortcuts(s: &State, spot: &Spot, query: &str) -> Vec<(u8, Shortcut)> {
    let mut out: Vec<(u8, Shortcut)> = Vec::new();
    // `also` has other words that find it.
    let mut add = |fits: bool, label: &'static str, also: &str, run: Run| {
        let found = rank(&label.to_lowercase(), query);
        // Its own words come before the others.
        let found = found.or_else(|| rank(also, query).map(|_| u8::MAX));
        if let Some(rank) = found.filter(|_| fits) {
            out.push((rank, Shortcut { label, run }));
        }
    };
    let store = s.store();
    let channel = store.channel(&spot.channel).cloned().unwrap_or_default();
    let direct = channel.is_dm();
    let place = !direct && channel.is_member;
    let muted = store.is_muted(&channel.id);
    let away = !store.is_active(&store.me);
    let paused = s.link.paused > times::now();
    let me = store.user(&store.me);
    let status = me.is_some_and(|me| !me.status_emoji.is_empty() || !me.status_text.is_empty());
    let root = spot.thread.and_then(|root| store.message(&spot.channel, root).cloned());
    let follows = root.as_ref().map(|root| root.subscribed);

    add(place, "Add apps to this channel", "integration", |s, spot, tx| details::open(s, &spot.channel, Tab::Integrations, tx));
    add(crate::gifs::are_on(s), "Attach a GIF", "animation\npicture", |s, spot, tx| extras::open_gifs(s, format!("{}-emoji", key(spot)), tx));
    add(true, "Browse apps", "integration", |s, _, tx| workflows::open_apps(s, tx));
    add(true, "Browse channels", "join\ndirectory", |s, _, tx| directory::open(s, tx));
    add(true, "Browse files", "documents", |s, _, tx| files::open(s, tx));
    add(true, "Browse people and user groups", "directory\nmembers", |s, _, tx| directory::open_people(s, tx));
    add(place, "Change this channel's notifications", "alert\nbell\nmute", |s, spot, tx| crate::header::notify_menu(s, &spot.channel, tx));
    add(true, "Create a canvas", "new\nnote\ndocument", |s, _, _| files::new_canvas(s));
    add(true, "Create a channel", "new", |s, _, tx| create::open(s, tx));
    add(true, "Create a text snippet", "new\ncode", |s, spot, tx| snippet::open(s, spot, tx));
    add(true, "Create a workflow", "new\nautomation", |s, _, tx| builder::create(s, tx));
    add(place, "Edit this channel's topic", "set\nchange", |s, spot, tx| { edit(s, spot, details::Field::Topic, tx); });
    add(place, "Edit this channel's description", "set\nchange\npurpose", |s, spot, tx| { edit(s, spot, details::Field::Purpose, tx); });
    add(place, "Rename this channel", "change name", |s, spot, tx| { edit(s, spot, details::Field::Name, tx); });
    add(follows == Some(false), "Follow thread", "subscribe", |s, spot, _| follow(s, spot, true));
    add(follows == Some(true), "Unfollow thread", "unsubscribe", |s, spot, _| follow(s, spot, false));
    add(place, "Invite someone to this channel", "add people", |s, spot, tx| invite::open_people(s, &spot.channel, tx));
    add(true, "Invite someone new to join this workspace", "add people", |s, _, tx| invite::open(s, tx));
    add(place, "Leave this channel", "close\npart", |s, spot, _| {
        if let Some(channel) = here(s, spot) { menus::leave(s, &channel); }
    });
    add(place && !muted, "Mute this channel", "silence", |s, spot, _| set_level(s, spot, Level::Muted));
    add(place && muted, "Unmute this channel", "", |s, spot, _| set_level(s, spot, Level::Mentions));
    add(direct && !muted, "Mute this DM", "silence", |s, spot, _| set_level(s, spot, Level::Muted));
    add(direct && muted, "Unmute this DM", "", |s, spot, _| set_level(s, spot, Level::Mentions));
    add(true, "Open Workflow Builder", "automation", |s, _, tx| workflows::open(s, tx));
    add(!paused, "Pause all your notifications", "dnd\ndo not disturb\nsnooze", |s, _, tx| {
        let rows = notify::pause_rows(s);
        let anchor = super::current(s).map(|spot| format!("{}-emoji", key(&spot)));
        menus::show(s, rows, [0.0, 0.0], tx);
        if let Some(anchor) = anchor { menus::beside(s, anchor, rune::Side::Top, rune::Align::Start); }
    });
    add(paused, "Resume all your notifications", "dnd\ndo not disturb\nsnooze", |s, _, _| notify::pause(s, 0));
    add(true, "Search — for anything, anywhere in Slack", "find", |s, _, tx| switcher::open_search(s, "", tx));
    add(true, "Send a new message", "compose\nwrite", |s, _, tx| compose::open(s, tx));
    add(true, "Set yourself a reminder", "remind\nlater", |s, _, tx| insert(s, "/remind me ", tx));
    add(!away, "Set yourself as away", "presence", |s, _, _| s.send(Cmd::SetAway(true)));
    add(away, "Set yourself as active", "presence\nback", |s, _, _| s.send(Cmd::SetAway(false)));
    add(true, "Toggle dark mode", "light\ntheme\nappearance", |s, _, tx| {
        tx.instant();
        s.prefs.mode = if theme::is_light() { Mode::Dark } else { Mode::Light };
    });
    add(true, "Update your status", "set", |s, _, tx| s.edit_status(tx));
    add(status, "Clear your status", "remove", |s, _, _| s.send(Cmd::SetStatus { emoji: String::new(), text: String::new(), until: 0 }));
    add(true, "View all your DMs", "direct messages", |s, _, tx| s.open_tab(crate::state::Tab::Dms, tx));
    add(true, "View all your downloads", "files", |s, _, tx| downloads::open(s, tx));
    add(true, "View all your drafts", "scheduled\nsent", |s, _, tx| drafts::open(s, tx));
    add(true, "View all your mentions & reactions", "activity", |s, _, _| activity::open(s));
    add(true, "View all your saved items", "later\nbookmarks", |s, _, _| later::open(s));
    add(true, "View keyboard shortcuts", "keys", |s, _, tx| s.open_pane(Some(Pane::Shortcuts), tx));
    add(true, "View your preferences", "settings\noptions", |s, _, _| settings::open(s, ""));
    out
}
