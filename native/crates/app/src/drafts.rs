//! The page with messages that are not sent, that wait for their time, and that were sent.

use rune::{Align, Cursor, Cx, El, Side, Tx, col, el, row, text};
use taut_slack::Id;
use taut_slack::engine::Cmd;
use taut_slack::model::{Channel, Draft, Message};

use crate::cards::{self, Card, Load};
use crate::composer::{self, Spot};
use crate::icons::Icon;
use crate::menus::{self, Item};
use crate::messages::body;
use crate::overlay::{self, Confirm};
use crate::state::{Page, State};
use crate::{sidebar, theme, times, ui};

#[derive(Default)]
pub struct Ui {
    here: Tab,
    sent: cards::List,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Drafts,
    Scheduled,
    Sent,
}

/// One line of the first two tabs.
struct Unsent {
    /// The draft in a message box of this window.
    spot: Option<Spot>,
    /// The draft that Slack keeps.
    draft: Draft,
}

/// The drafts of the user, those in this window first.
fn unsent(s: &State) -> Vec<Unsent> {
    let mut out: Vec<Unsent> = composer::unsent(s)
        .into_iter()
        .map(|(spot, body)| Unsent {
            draft: Draft {
                channel: spot.channel.clone(),
                thread: spot.thread,
                body,
                ..Draft::default()
            },
            spot: Some(spot),
        })
        .collect();
    let store = s.store();
    let kept = store.drafts.iter().filter(|draft| draft.at == 0);
    let kept = kept.map(|draft| Unsent {
        spot: None,
        draft: draft.clone(),
    });
    out.extend(kept);
    out
}

/// How many messages wait for the user to finish them.
pub fn count(s: &State) -> usize {
    let kept = s
        .store()
        .drafts
        .iter()
        .filter(|draft| draft.at == 0)
        .count();
    composer::unsent_count(s) + kept
}

pub fn open(s: &mut State, tx: &mut Tx) {
    s.send(Cmd::Drafts);
    s.go(Page::Drafts, tx);
}

fn show(s: &mut State, tab: Tab) {
    s.drafts.here = tab;
    if tab != Tab::Sent {
        return;
    }
    if s.drafts.sent.load != Load::Done {
        s.drafts.sent = cards::List::loading();
    }
    let params = vec![
        ("query", "from:me".to_owned()),
        ("count", "40".into()),
        ("sort", "timestamp".into()),
    ];
    s.ask("search.messages", params, |s, result, _| {
        let cards = result.map(|found| {
            let matches = found["messages"]["matches"]
                .as_array()
                .into_iter()
                .flatten();
            matches
                .filter_map(|hit| {
                    Some(Card {
                        channel: Id::new(hit["channel"]["id"].as_str()?),
                        message: std::sync::Arc::new(Message::from_json(hit)?),
                    })
                })
                .collect()
        });
        s.drafts.sent.land(cards);
    });
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let ui = &s.drafts;
    let drafts = unsent(s);
    let store = s.store();
    let mut scheduled: Vec<Unsent> = store
        .drafts
        .iter()
        .filter(|draft| draft.at > 0)
        .map(|draft| Unsent {
            spot: None,
            draft: draft.clone(),
        })
        .collect();
    drop(store);
    scheduled.sort_by_key(|one| one.draft.at);
    let tab = |key: &'static str, label: &str, tab: Tab, icon: Icon, count: usize| {
        let label = if count > 0 {
            format!("{label} {count}")
        } else {
            label.to_owned()
        };
        ui::page_tab(key, &label, icon, ui.here == tab).on_press(move |s: &mut State| show(s, tab))
    };
    let tabs = row()
        .role("tablist")
        .w_full()
        .h(37.0)
        .px(12.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(tab(
            "drafts-tab",
            "Drafts",
            Tab::Drafts,
            Icon::Edit,
            drafts.len(),
        ))
        .child(tab(
            "scheduled-tab",
            "Scheduled",
            Tab::Scheduled,
            Icon::Clock,
            scheduled.len(),
        ))
        .child(tab("sent-tab", "Sent", Tab::Sent, Icon::Drafts, 0));
    let lines = |list: Vec<Unsent>| {
        col().w_full().px(20.0).children(
            list.into_iter()
                .enumerate()
                .map(|(at, one)| line(s, at, one)),
        )
    };
    let list = match ui.here {
        Tab::Drafts if drafts.is_empty() => ui::notice(
            Icon::Edit,
            "Draft messages to send when you are ready",
            "Start to write a message anywhere, then find it here.",
        ),
        Tab::Scheduled if scheduled.is_empty() => ui::notice(
            Icon::Clock,
            "Write now, send later",
            "Pick a time with the arrow beside the send button.",
        ),
        Tab::Drafts => lines(drafts),
        Tab::Scheduled => lines(scheduled),
        Tab::Sent => cards::view(
            s,
            &ui.sent,
            Icon::Drafts,
            "Nothing sent yet",
            "The messages you send show here.",
        ),
    };
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(ui::page_title("Drafts & sent"))
        .child(tabs)
        .child(ui::scroller("drafts-list").grow(1.0).py(16.0).child(list))
}

fn mark(s: &State, channel: &Channel) -> El {
    let picture = match &channel.user {
        Some(user) => ui::avatar(&s.pictures, s.store().user(user).map(|user| &**user), 36.0),
        None if channel.is_dm() => ui::faces(s, &channel.people, 36.0),
        None => el()
            .size(36.0, 36.0)
            .radius(8.0)
            .center()
            .fill(theme::surface())
            .child(sidebar::channel_mark(s, channel, theme::muted())),
    };
    el().child(picture)
}

fn line(s: &State, at: usize, one: Unsent) -> El {
    let Unsent { spot, draft } = one;
    let channel = s.store().channel(&draft.channel).cloned();
    let name = match &channel {
        Some(channel) if !channel.is_dm() => format!("#{}", s.channel_name(&draft.channel)),
        Some(_) => s.channel_name(&draft.channel).to_string(),
        None => "No recipient yet".to_owned(),
    };
    let words = body::plain(s, &draft.body).replace('\n', " ");
    let when = (draft.at > 0).then(|| format!("Sends {}", times::name(s, draft.at)));
    let (opened, thrown) = ((spot.clone(), draft.clone()), (spot, draft.clone()));
    let timed = draft.clone();
    let button = |part: &str, label: &str, icon: Icon| {
        ui::icon_button(format!("draft-{at}-{part}"), label, icon)
    };
    let mut tools = row()
        .px(2.0)
        .py(2.0)
        .radius(8.0)
        .fill(theme::bg())
        .border(1.0, theme::edge())
        .group_opacity(0.0, 1.0);
    if draft.at > 0 {
        tools = tools
            .child(button("now", "Send now", Icon::Send).on_press({
                let draft = draft.clone();
                move |s: &mut State, tx: &mut Tx| send_now(s, &draft, tx)
            }))
            .child(button("time", "Change the time", Icon::Clock).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    let rows = times::schedule(s).into_iter().map(|(label, at)| {
                        let draft = timed.clone();
                        Item::plain(label, move |s, _| {
                            let draft = Draft {
                                at,
                                ..draft.clone()
                            };
                            s.send(Cmd::SaveDraft(Box::new(draft)));
                        })
                        .into()
                    });
                    menus::show(s, rows.collect(), [0.0, 0.0], tx);
                    menus::beside(s, format!("draft-{at}-time"), Side::Bottom, Align::End);
                },
            ));
    }
    let tools = tools.child(
        button("delete", "Delete", Icon::Trash)
            .on_press(move |s: &mut State| ask_delete(s, thrown.clone())),
    );
    row()
        .key(format!("draft-{at}"))
        .role("link")
        .label(format!("{name}: {words}"))
        .hover_group()
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .min_h(68.0)
        .px(12.0)
        .py(12.0)
        .gap(12.0)
        .items_start()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .hover_fill(theme::hover())
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let (spot, draft) = opened.clone();
            edit(s, spot, draft, tx);
        })
        .children(channel.map(|channel| mark(s, &channel)))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .center_y()
                        .child(
                            text(name)
                                .font(theme::NAME)
                                .color(theme::text())
                                .shrink()
                                .truncate(),
                        )
                        .children(
                            draft
                                .thread
                                .map(|_| text("Thread").font(theme::LABEL).color(theme::muted())),
                        )
                        .children(
                            when.map(|when| text(when).font(theme::LABEL).color(theme::muted())),
                        ),
                )
                .child(
                    text(words)
                        .font(theme::BODY)
                        .color(theme::muted())
                        .wrap()
                        .max_lines(2),
                ),
        )
        .child(el().child(tools).pin(None, Some(10.0), Some(12.0), None))
}

/// Opens the message box that has the draft. A draft that Slack keeps moves into the box.
fn edit(s: &mut State, spot: Option<Spot>, draft: Draft, tx: &mut Tx) {
    if draft.channel.is_empty() {
        return;
    }
    if spot.is_none() {
        composer::take_draft(s, &draft);
        s.send(Cmd::DropDraft(Box::new(draft.clone())));
        s.store_mut().drafts.retain(|known| known.id != draft.id);
    }
    s.open_channel(&draft.channel, tx);
    if let Some(root) = draft.thread {
        s.open_thread(&draft.channel, root, tx);
    }
}

fn send_now(s: &mut State, draft: &Draft, tx: &mut Tx) {
    let text: String = taut_slack::body::to_mrkdwn(&draft.body);
    s.send_text(draft.channel.clone(), draft.thread, text);
    s.send(Cmd::DropDraft(Box::new(draft.clone())));
    s.store_mut().drafts.retain(|known| known.id != draft.id);
    s.toast("Sent the message".into(), tx);
}

fn ask_delete(s: &mut State, (spot, draft): (Option<Spot>, Draft)) {
    overlay::confirm(
        s,
        Confirm {
            title: "Delete this message?".into(),
            text: "You cannot get it back.".into(),
            ok: "Delete".into(),
            danger: true,
            run: std::rc::Rc::new(move |s, _| match &spot {
                Some(spot) => composer::forget(s, spot),
                None => {
                    s.send(Cmd::DropDraft(Box::new(draft.clone())));
                    s.store_mut().drafts.retain(|known| known.id != draft.id);
                }
            }),
        },
    );
}
