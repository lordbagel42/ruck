//! What the app tells the log. See [`trace`] for what may be in it.

use taut_slack::Id;
use taut_slack::model::ChannelKind;
use taut_slack::trace;

use crate::state::{Page, Pane, State};

/// Tells the log where the user is.
pub fn look(s: &State) {
    let conversation = match (&s.page, &s.pane) {
        (Page::Channel(id) | Page::Thread { channel: id, .. }, _)
        | (_, Some(Pane::Thread { channel: id, .. })) => kind(s, id),
        _ => None,
    };
    trace::page(trace::Page {
        view: view(&s.page),
        conversation,
        pane: s.side_pane().map(pane),
    });
}

fn kind(s: &State, id: &Id) -> Option<&'static str> {
    let store = s.store();
    Some(match store.channel(id)?.kind {
        ChannelKind::Public => "public",
        ChannelKind::Private => "private",
        ChannelKind::Im => "direct",
        ChannelKind::Mpim => "group",
    })
}

fn view(page: &Page) -> &'static str {
    match page {
        Page::Empty => "empty",
        Page::Channel(_) => "channel",
        Page::Thread { .. } => "thread",
        Page::Threads => "threads",
        Page::Search => "search",
        Page::Browse => "browse",
        Page::Compose => "compose",
        Page::Drafts => "drafts",
        Page::Files => "files",
        Page::Canvas(_) => "canvas",
        Page::List(_) => "list",
        Page::Unreads => "unreads",
        Page::Huddles => "huddles",
        Page::Workflows => "workflows",
        Page::Workflow(_) => "workflow",
        Page::Runs(_) => "workflow_runs",
        Page::Apps => "apps",
        Page::Blank => "blank",
    }
}

fn pane(pane: &Pane) -> &'static str {
    match pane {
        Pane::Channel(_) => "channel",
        Pane::Thread { .. } => "thread",
        Pane::Profile(_) => "profile",
        Pane::Group(_) => "group",
        Pane::Canvas(_) => "canvas",
        Pane::Shortcuts => "shortcuts",
        Pane::Help => "help",
        Pane::Comments(_) => "comments",
        Pane::Versions(_) => "versions",
        Pane::List(_) => "list",
        Pane::Item { .. } => "list_item",
        Pane::Edits { .. } => "list_edits",
    }
}
