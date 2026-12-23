//! The page that starts a message to people of the user's choice.

use rune::{Cx, El, Tx, el, row, text};
use taut_slack::Id;
use taut_slack::engine::{Cmd, Event};

use crate::picker::{Picker, Spec};
use crate::state::{Page, State};
use crate::switcher::Target;
use crate::{composer, messages, theme};

#[derive(Default)]
pub struct Ui {
    pub to: Picker,
    /// The conversation with exactly these people.
    channel: Option<Id>,
}

#[cfg(test)]
impl Ui {
    pub fn is_ready(&self) -> bool {
        self.channel.is_some()
    }
}

const TO: Spec = Spec {
    key: "compose-to",
    label: "To",
    get: |s| &s.compose.to,
    of: |s| &mut s.compose.to,
    allow: |s, target| match target {
        Target::User(_) => true,
        Target::Channel(id) => {
            let store = s.store();
            s.compose.to.to.is_empty()
                && store.channel(id).is_some_and(|channel| {
                    channel.is_member && !channel.is_archived && channel.user.is_none()
                })
        }
    },
    changed: resolve,
};

pub fn open(s: &mut State, tx: &mut Tx) {
    s.compose = Ui::default();
    s.go(Page::Compose, tx);
    tx.focus_when_shown(TO.key, false);
}

/// Finds the conversation for the recipients. Slack makes one where there is none.
fn resolve(s: &mut State, tx: &mut Tx) {
    s.compose.channel = None;
    if let [Target::Channel(channel)] = s.compose.to.to.as_slice() {
        return show(s, &channel.clone(), tx);
    }
    let people = s.compose.to.people();
    if people.is_empty() {
        return;
    }
    match s.direct_with(&people) {
        Some(channel) => show(s, &channel, tx),
        None => s.send(Cmd::OpenDm(people)),
    }
}

fn show(s: &mut State, channel: &Id, _: &mut Tx) {
    s.compose.channel = Some(channel.clone());
    let cmd = s.store_mut().open(channel);
    s.send(cmd);
}

/// Takes the events that the page waits for. Returns whether it took this one.
pub fn landed(s: &mut State, event: &Event, tx: &mut Tx) -> bool {
    if s.page != Page::Compose {
        return false;
    }
    match event {
        Event::DmOpened(channel) => {
            show(s, &channel.clone(), tx);
            true
        }
        // A sent message ends the page, as in Slack.
        Event::Sent { channel, .. } if s.compose.channel.as_ref() == Some(channel) => {
            s.open_channel(&channel.clone(), tx);
            false
        }
        _ => false,
    }
}

pub fn view(s: &State, page: El, cx: &mut Cx<State>) -> El {
    let ui = &s.compose;
    let title = row()
        .w_full()
        .h(50.0)
        .px(20.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(
            text("New message")
                .role("heading")
                .font(theme::TITLE)
                .color(theme::text()),
        );
    let hint = match ui.to.to.as_slice() {
        [] => "#a-channel, @somebody or somebody@example.com",
        [Target::Channel(_)] => "",
        _ => "Add more people",
    };
    let to = row()
        .w_full()
        .min_h(49.0)
        .px(20.0)
        .py(8.0)
        .gap(6.0)
        .items_start()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(text("To:").font(theme::BODY).color(theme::muted()).mt(4.0))
        .child(TO.line(s, hint).shrink());
    let page = page.child(title).child(to).children(TO.list(s, 520.0));
    match &ui.channel {
        Some(channel) => page
            .child(messages::view(s, channel, cx))
            .child(composer::view(s, channel, None, cx)),
        None => page.child(el().grow(1.0)),
    }
}
