//! The page that starts a message to people of the user's choice.

use rune::{
    Align, Cursor, Cx, El, Key, KeyEvent, Side, TextEdit, Tx, col, el, row, text, text_input,
};
use taut_slack::Id;
use taut_slack::engine::{Cmd, Event};

use crate::icons::Icon;
use crate::state::{Page, State};
use crate::switcher::{self, Target};
use crate::{composer, messages, theme, ui};

const SHOWN: usize = 30;

#[derive(Default)]
pub struct Ui {
    find: TextEdit,
    to: Vec<Target>,
    at: usize,
    /// The conversation with exactly these people.
    channel: Option<Id>,
}

pub fn open(s: &mut State, tx: &mut Tx) {
    s.compose = Ui::default();
    s.go(Page::Compose, tx);
    tx.focus_when_shown("compose-to", false);
}

fn found(s: &State) -> Vec<Target> {
    let ui = &s.compose;
    let people = !ui.to.is_empty();
    let mut found = switcher::matching(s, ui.find.text.trim(), |target| match target {
        Target::User(user) => !ui.to.contains(&Target::User(user.clone())),
        Target::Channel(id) => {
            let store = s.store();
            !people
                && store.channel(id).is_some_and(|channel| {
                    channel.is_member && !channel.is_archived && channel.user.is_none()
                })
        }
    });
    found.truncate(SHOWN);
    found
}

fn choose(s: &mut State, target: Target, tx: &mut Tx) {
    s.compose.find = TextEdit::default();
    s.compose.at = 0;
    s.compose.to.push(target);
    resolve(s, tx);
}

/// Finds the conversation for the recipients. Slack makes one where there is none.
fn resolve(s: &mut State, tx: &mut Tx) {
    s.compose.channel = None;
    let people: Vec<Id> = match s.compose.to.as_slice() {
        [] => return,
        [Target::Channel(channel)] => return show(s, &channel.clone(), tx),
        to => to
            .iter()
            .filter_map(|target| match target {
                Target::User(user) => Some(user.clone()),
                Target::Channel(_) => None,
            })
            .collect(),
    };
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

fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Backspace && s.compose.find.text.is_empty() {
        s.compose.to.pop();
        resolve(s, tx);
        return true;
    }
    if s.compose.find.text.trim().is_empty() {
        return false;
    }
    let found = found(s);
    if found.is_empty() {
        return false;
    }
    let at = s.compose.at.min(found.len() - 1);
    s.compose.at = match event.key {
        Key::Down => (at + 1) % found.len(),
        Key::Up => (at + found.len() - 1) % found.len(),
        Key::Enter | Key::Tab => {
            choose(s, found[at].clone(), tx);
            return true;
        }
        Key::Escape => {
            s.compose.find = TextEdit::default();
            return true;
        }
        _ => return false,
    };
    tx.scroll_into_view_in("compose-list", format!("compose-{}", s.compose.at));
    true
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
    let pills = ui.to.iter().enumerate().map(|(at, target)| {
        let (name, _) = switcher::label(s, target);
        row()
            .key(format!("to-{at}"))
            .h(28.0)
            .pl(4.0)
            .pr(2.0)
            .gap(6.0)
            .center_y()
            .radius(6.0)
            .fill(theme::link_wash())
            .child(switcher::mark(s, target, theme::link()))
            .child(text(name).font(theme::BODY_BOLD).color(theme::link()))
            .child(
                ui::plain_button(format!("drop-{at}"), "Remove")
                    .size(20.0, 20.0)
                    .hover_fill(theme::hover())
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        s.compose.to.remove(at);
                        resolve(s, tx);
                    })
                    .child(Icon::Close.el(14.0, theme::link())),
            )
    });
    let hint = if ui.to.is_empty() {
        "#a-channel, @somebody or somebody@example.com"
    } else if matches!(ui.to.as_slice(), [Target::Channel(_)]) {
        ""
    } else {
        "Add more people"
    };
    let to = row()
        .key("compose-line")
        .w_full()
        .min_h(49.0)
        .px(20.0)
        .py(8.0)
        .gap(6.0)
        .center_y()
        .flex_wrap()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(text("To:").font(theme::BODY).color(theme::muted()))
        .children(pills)
        .child(
            text_input(&ui.find, theme::BODY)
                .key("compose-to")
                .label("To")
                .single_line()
                .placeholder(hint, theme::faint())
                .color(theme::text())
                .grow(1.0)
                .min_w(180.0)
                .h(30.0)
                .align_y(Align::Center)
                .no_focus_ring()
                .on_key(on_key)
                .on_edit(|s: &mut State| {
                    s.compose.at = 0;
                    &mut s.compose.find
                }),
        );
    let list = (!ui.find.text.trim().is_empty()).then(|| {
        let found = found(s);
        let at = ui.at.min(found.len().saturating_sub(1));
        let list = ui::surface(col())
            .key("compose-list-frame")
            .anchored("compose-line", Side::Bottom, Align::Start, 0.0)
            .w(520.0)
            .max_h(360.0)
            .min_h(0.0)
            .py(8.0);
        if found.is_empty() {
            return list.child(
                text("Nobody and nothing has this name")
                    .font(theme::BODY)
                    .color(theme::muted())
                    .px(20.0)
                    .py(6.0),
            );
        }
        list.child(
            ui::scroller("compose-list").role("listbox").children(
                found
                    .into_iter()
                    .enumerate()
                    .map(|(row, target)| suggestion(s, row, target, row == at)),
            ),
        )
    });
    let page = page.child(title).child(to).children(list);
    match &ui.channel {
        Some(channel) => page
            .child(messages::view(s, channel, cx))
            .child(composer::view(s, channel, None, cx)),
        None => page.child(el().grow(1.0)),
    }
}

fn suggestion(s: &State, at: usize, target: Target, here: bool) -> El {
    let (name, detail) = switcher::label(s, &target);
    let (color, faint) = if here {
        (theme::on_color(), theme::on_color())
    } else {
        (theme::text(), theme::muted())
    };
    let mark = switcher::mark(s, &target, color);
    let line = row()
        .key(format!("compose-{at}"))
        .role("option")
        .label(name.clone())
        .cursor(Cursor::Pointer)
        .w_full()
        .h(36.0)
        .px(20.0)
        .gap(8.0)
        .center_y()
        .on_hover(move |s: &mut State| s.compose.at = at)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            choose(s, target.clone(), tx);
            tx.focus("compose-to", false);
        })
        .child(mark)
        .child(text(name).font(theme::BODY_BOLD).color(color))
        .child(
            text(detail)
                .font(theme::BODY)
                .color(faint)
                .shrink()
                .truncate(),
        );
    if here {
        line.fill(theme::accent())
    } else {
        line
    }
}
