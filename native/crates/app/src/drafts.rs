//! The "Drafts & sent" page: what the user wrote and did not send, what waits for its time, and
//! what went out.

use std::rc::Rc;

use rune::{Align, Cursor, Cx, El, Side, TextEdit, Tx, col, el, row, text};
use taut_slack::engine::Cmd;
use taut_slack::model::Draft;
use taut_slack::store::Store;
use taut_slack::{Id, Ts};

use crate::cards::{self, Card, List, Load};
use crate::composer::{self, draft, sync};
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::messages::body;
use crate::overlay::{self, Confirm, Overlay};
use crate::state::{Page, State};
use crate::ui::{self, Look};
use crate::{sidebar, theme, times};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Drafts,
    Scheduled,
    Sent,
}

#[derive(Default)]
pub struct Ui {
    tab: Tab,
    sent: List,
    /// The message in the dialog that changes a scheduled one.
    editing: Option<(Draft, TextEdit)>,
}

/// How many drafts there are, and how many messages wait for their time.
pub fn counts(store: &Store) -> (usize, usize) {
    let later = store.drafts.iter().filter(|draft| draft.at > 0).count();
    (store.drafts.len() - later, later)
}

pub fn open(s: &mut State, tx: &mut Tx) {
    s.send(Cmd::Drafts);
    s.go(Page::Drafts, tx);
    if s.drafts.tab == Tab::Sent {
        load_sent(s);
    }
}

pub fn open_scheduled(s: &mut State, tx: &mut Tx) {
    s.drafts.tab = Tab::Scheduled;
    open(s, tx);
}

fn load_sent(s: &mut State) {
    if s.drafts.sent.load != Load::Done {
        s.drafts.sent = List::loading();
    }
    let params = vec![
        ("count", "50".to_owned()),
        ("cursor", "*".to_owned()),
        ("view", "channel_and_thread".to_owned()),
    ];
    s.ask("messages.sent.list", params, |s, result, _| {
        let found = match result {
            Ok(found) => found,
            Err(error) => return s.drafts.sent.land(Err(error)),
        };
        let items = found["items"].as_array().into_iter().flatten();
        let places: Vec<(Id, Ts)> = items
            .filter_map(|item| {
                let ts = item["message_ts"].as_str().and_then(Ts::parse)?;
                Some((Id::new(item["channel_id"].as_str()?), ts))
            })
            .collect();
        if places.is_empty() {
            return s.drafts.sent.land(Ok(Vec::new()));
        }
        cards::fetch(s, &places.clone(), move |s, mut found, _| {
            let cards = places.into_iter().filter_map(|place| {
                let message = found.remove(&place)?;
                Some(Card {
                    channel: place.0,
                    message,
                })
            });
            let cards = cards.collect();
            s.drafts.sent.land(Ok(cards));
        });
    });
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let ui = &s.drafts;
    let (drafts, later) = counts(&s.store());
    let tab = |key: &'static str, label: &str, count: usize, tab: Tab| {
        let label = match count {
            0 => label.to_owned(),
            count => format!("{label} {count}"),
        };
        ui::tab(key, &label, ui.tab == tab).on_press(move |s: &mut State| {
            s.drafts.tab = tab;
            if tab == Tab::Sent {
                load_sent(s);
            }
        })
    };
    let list: Vec<Draft> = {
        let store = s.store();
        let mut list: Vec<Draft> = store
            .drafts
            .iter()
            .filter(|draft| (draft.at > 0) == (ui.tab == Tab::Scheduled))
            .cloned()
            .collect();
        if ui.tab == Tab::Scheduled {
            list.sort_by_key(|draft| draft.at);
        }
        list
    };
    let content = match ui.tab {
        Tab::Drafts if list.is_empty() => ui::notice(
            Icon::Edit,
            "Draft messages to send when you’re ready",
            "Start typing a message anywhere, then find it here.",
        ),
        Tab::Scheduled if list.is_empty() => ui::notice(
            Icon::Schedule,
            "Write now, send later",
            "Schedule messages to be sent at a later date.",
        ),
        Tab::Sent => {
            let notice = ui.sent.load.view(
                ui.sent.cards.is_empty(),
                Icon::Send,
                "Nothing sent yet",
                "The messages that you send show here.",
            );
            notice.unwrap_or_else(|| {
                col()
                    .w_full()
                    .gap(15.0)
                    .children(ui.sent.cards.iter().map(|card| sent_card(s, card)))
            })
        }
        _ => col()
            .w_full()
            .gap(15.0)
            .children(list.iter().map(|draft| draft_card(s, draft))),
    };
    col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(theme::raised())
        .child(
            ui::page_header("Drafts & sent")
                .fill(theme::bg())
                .border_sides([0.0; 4], theme::CLEAR),
        )
        .child(ui::tabs([
            tab("tab-drafts", "Drafts", drafts, Tab::Drafts),
            tab("tab-scheduled", "Scheduled", later, Tab::Scheduled),
            tab("tab-sent", "Sent", 0, Tab::Sent),
        ]))
        .child(
            ui::scroller("drafts-list")
                .grow(1.0)
                .child(col().w_full().padding(20.0).child(content)),
        )
}

/// One message of the page: where it goes, its text and its time.
fn card(
    s: &State,
    key: String,
    channel: &Id,
    thread: bool,
    words: El,
    when: String,
    tools: Vec<El>,
) -> El {
    let known = s.store().channel(channel).cloned();
    let person = known.as_ref().and_then(|channel| channel.user.clone());
    let tile = match &person {
        Some(user) => {
            let user = s.store().user(user).cloned();
            ui::avatar(&s.pictures, user.as_deref(), 36.0)
        }
        None => el()
            .size(36.0, 36.0)
            .center()
            .radius(8.0)
            .fill(theme::surface())
            .children(
                known
                    .as_ref()
                    .map(|channel| sidebar::channel_mark(s, channel, theme::text())),
            ),
    };
    let name = if known.as_ref().is_none_or(|channel| channel.is_dm()) {
        s.channel_name(channel).to_string()
    } else {
        format!("#{}", s.channel_name(channel))
    };
    let name = if thread {
        format!("Thread in {name}")
    } else {
        name
    };
    let holds = ["more", "later"].map(|name| menus::is_open(s, &format!("{key}-{name}")));
    let rest = if holds.contains(&true) { 1.0 } else { 0.0 };
    let bar = (!tools.is_empty()).then(|| {
        row()
            .pin(None, Some(11.0), Some(11.0), None)
            .h(38.0)
            .px(2.0)
            .radius(6.0)
            .fill(theme::bg())
            .border(1.0, theme::border())
            .center_y()
            .group_opacity(rest, 1.0)
            .children(tools)
    });
    row()
        .key(key)
        .role("link")
        .label(name.clone())
        .hover_group()
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .padding(12.0)
        .gap(10.0)
        .items_start()
        .radius(12.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .hover_border(theme::edge())
        .child(tile)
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
                                .grow(1.0)
                                .shrink()
                                .truncate(),
                        )
                        .child(text(when).font(theme::LABEL).color(theme::muted())),
                )
                .child(words),
        )
        .children(bar)
}

fn words(s: &State, line: &str) -> El {
    body::line(s, line, theme::BODY, theme::muted())
        .w_full()
        .wrap()
        .max_lines(2)
}

fn sent_card(s: &State, card: &Card) -> El {
    let (channel, message) = (card.channel.clone(), &card.message);
    let (ts, root) = (message.ts, message.thread_ts.filter(|_| message.is_reply()));
    self::card(
        s,
        format!("sent-{channel}-{ts}"),
        &channel,
        root.is_some(),
        words(s, &cards::words(s, message)),
        ui::when(ts),
        Vec::new(),
    )
    .on_press(move |s: &mut State, tx: &mut Tx| match root {
        Some(root) => s.open_reply(&channel, root, ts, tx),
        None => s.open_message(&channel, ts, tx),
    })
}

fn draft_card(s: &State, draft: &Draft) -> El {
    let key = format!("draft-{}", draft.id);
    let tool = |name: &str, label: &str, icon: Icon| {
        ui::icon_button(format!("{key}-{name}"), label, icon).size(32.0, 32.0)
    };
    let (edited, planned, sent, gone) =
        (draft.clone(), draft.clone(), draft.clone(), draft.clone());
    let later = format!("{key}-later");
    let plan = tool(
        "later",
        if draft.at > 0 {
            "Reschedule"
        } else {
            "Schedule for later"
        },
        Icon::Schedule,
    )
    .on_press(move |s: &mut State, tx: &mut Tx| reschedule(s, planned.clone(), later.clone(), tx));
    let send = tool("send", "Send now", Icon::Drafts)
        .on_press(move |s: &mut State, _: &mut Tx| confirm_send(s, sent.clone()));
    let edit = tool("edit", "Edit draft", Icon::Edit)
        .on_press(move |s: &mut State, tx: &mut Tx| change_text(s, &edited, tx));
    let tools = if draft.at > 0 {
        let under = format!("{key}-more");
        let more = tool("more", "More actions", Icon::More);
        let more = more.on_press(move |s: &mut State, tx: &mut Tx| {
            let (kept, gone) = (gone.clone(), gone.clone());
            let rows: Vec<Row> = vec![
                Item::plain("Cancel schedule and save to drafts", move |s, _| {
                    // Slack keeps the time of a draft that it knows, so this makes a new one.
                    sync::remove(s, kept.clone());
                    s.send(Cmd::SaveDraft(Box::new(Draft {
                        id: String::new(),
                        updated: String::new(),
                        at: 0,
                        ..kept.clone()
                    })));
                })
                .into(),
                Item::plain("Delete", move |s, _| confirm_delete(s, gone.clone()))
                    .danger()
                    .into(),
            ];
            menus::show(s, rows, [0.0; 2], tx);
            menus::beside(s, under.clone(), Side::Bottom, Align::End);
        });
        vec![edit, plan, send, more]
    } else {
        let gone = tool("delete", "Delete draft", Icon::Trash)
            .on_press(move |s: &mut State, _: &mut Tx| confirm_delete(s, gone.clone()));
        vec![gone, edit, plan, send]
    };
    let when = if draft.at > 0 {
        let when = times::on(s, draft.at);
        format!("Send {}", when.strip_prefix("on ").unwrap_or(&when))
    } else {
        Ts::parse(&draft.updated).map(ui::when).unwrap_or_default()
    };
    let opened = draft.clone();
    let mut line = body::plain(s, &draft.body).replace('\n', " ");
    if line.is_empty() {
        line = composer::extras::summary(&draft.extras);
    }
    card(
        s,
        key.clone(),
        &draft.channel,
        draft.thread.is_some(),
        words(s, &line),
        when,
        tools,
    )
    .on_press(move |s: &mut State, tx: &mut Tx| change_text(s, &opened, tx))
}

/// A draft opens in its message box. What waits for its time opens in a dialog, because it must
/// still go out when the user closes the app.
fn change_text(s: &mut State, draft: &Draft, tx: &mut Tx) {
    if draft.at == 0 {
        return sync::show(s, draft, tx);
    }
    let text = draft::fill(s, &draft.body);
    s.drafts.editing = Some((draft.clone(), text));
    tx.instant();
    tx.focus_when_shown("scheduled-text", false);
    overlay::push(s, Overlay::Scheduled);
}

pub fn edit_view(s: &State) -> El {
    let Some((_, edit)) = &s.drafts.editing else {
        return col();
    };
    let field = composer::rich_input(s, edit)
        .key("scheduled-text")
        .label("Message")
        .w_full()
        .min_h(100.0)
        .max_h(320.0)
        .px(12.0)
        .py(8.0)
        .radius(8.0)
        .border(1.0, theme::input_edge());
    let field = crate::spelling::field(s, field, edit, |s| {
        s.drafts.editing.as_mut().map(|(_, edit)| edit)
    });
    ui::modal(
        "scheduled",
        "Edit scheduled message",
        520.0,
        vec![field],
        vec![
            rune::spacer(),
            ui::button("scheduled-cancel", "Cancel", Look::Plain).on_press(overlay::close),
            ui::button("scheduled-save", "Save", Look::Primary).on_press(
                |s: &mut State, tx: &mut Tx| {
                    if let Some((draft, edit)) = s.drafts.editing.take() {
                        let body = draft::read(&edit);
                        if !body.is_empty() {
                            change(s, Draft { body, ..draft });
                        }
                    }
                    overlay::close(s, tx);
                },
            ),
        ],
        overlay::close,
    )
}

/// Shows a change at once, then tells Slack.
fn change(s: &mut State, draft: Draft) {
    let mut store = s.store_mut();
    if let Some(known) = store.drafts.iter_mut().find(|known| known.id == draft.id) {
        *known = draft.clone();
    }
    drop(store);
    s.send(Cmd::SaveDraft(Box::new(draft)));
}

fn reschedule(s: &mut State, draft: Draft, anchor: String, tx: &mut Tx) {
    let mut rows = vec![Row::Heading("Schedule message".to_owned())];
    for (label, at) in times::schedule(s) {
        let draft = draft.clone();
        rows.push(
            Item::plain(label, move |s, _| {
                change(
                    s,
                    Draft {
                        at,
                        ..draft.clone()
                    },
                );
            })
            .into(),
        );
    }
    rows.push(Row::Line);
    rows.push(
        Item::plain("Custom time", move |s, tx| {
            let draft = draft.clone();
            let then = Rc::new(move |s: &mut State, at, _: &mut Tx| {
                change(
                    s,
                    Draft {
                        at,
                        ..draft.clone()
                    },
                );
            });
            times::ask(s, "Schedule message", "Schedule Message", then, tx);
        })
        .into(),
    );
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, anchor, Side::Bottom, Align::End);
    menus::width(s, 260.0);
}

fn confirm_send(s: &mut State, draft: Draft) {
    let place = ui::place_name(s, &draft.channel);
    overlay::confirm(
        s,
        Confirm {
            title: "Send message now?".into(),
            text: format!("This sends the message to {place}."),
            ok: "Send now".into(),
            danger: false,
            run: Rc::new(move |s, tx| {
                sync::discard(s, draft.clone());
                composer::send_draft(s, &draft, tx);
            }),
        },
    );
}

fn confirm_delete(s: &mut State, draft: Draft) {
    let later = draft.at > 0;
    let place = ui::place_name(s, &draft.channel);
    overlay::confirm(
        s,
        Confirm {
            title: if later {
                "Delete scheduled message?".into()
            } else {
                "Delete draft?".into()
            },
            text: format!(
                "Are you sure you want to delete this {} to {place}?",
                if later { "message" } else { "draft" }
            ),
            ok: "Delete".into(),
            danger: true,
            run: Rc::new(move |s, _| sync::discard(s, draft.clone())),
        },
    );
}
