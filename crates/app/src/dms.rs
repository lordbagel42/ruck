//! The list of direct messages, which takes the sidebar's place on the DMs tab.

use std::rc::Rc;

use ruck_slack::{Event, Id, Store};
use rune::{
    Align, Color, Cursor, El, Key, KeyEvent, PointerPress, ScrollSpec, Side, TextEdit, Tx, col,
    memo, row, text,
};

use crate::icons::Icon;
use crate::menus::{self, Item, Row, Target};
use crate::messages::{self, body};
use crate::plugin_ui::{blur_of, blurred};
use crate::state::{Page, Pane, State, Tab};
use crate::{peek, profile, settings, sidebar, theme, times, ui};

/// The height of a row whose words fit on one line. Two lines make it higher.
const ROW: f32 = 74.0;

/// Whose conversations show.
#[derive(Clone, Copy, Default, PartialEq)]
enum Who {
    #[default]
    Everyone,
    Inside,
    Outside,
}

#[derive(Default)]
pub struct Ui {
    find: TextEdit,
    unread_only: bool,
    who: Who,
    hovered: Option<Id>,
    active: Option<Id>,
    /// Keys put the keyboard in a row, so the reader may be reading there. A click may give a row
    /// the keyboard too, and that says nothing about reading.
    reading: bool,
    /// When the pointer last moved, scrolled or pressed in the list. A pointer that rests on the
    /// list says nothing, while its person types elsewhere.
    touched: Option<f64>,
}

/// Opens the menu of the list's title.
pub fn menu(s: &mut State, tx: &mut Tx) {
    let rows = vec![
        Item::plain("Manage VIP", |s, _| settings::open(s, "VIP")).into(),
        Item::more("Filter conversations", |s| {
            let choices = [
                ("Everyone", Who::Everyone),
                ("Only internal people", Who::Inside),
                ("Only external people", Who::Outside),
            ];
            let row = |(label, who)| {
                Item::plain(label, move |s, _| s.dms.who = who)
                    .checked(s.dms.who == who)
                    .into()
            };
            choices.map(row).into()
        })
        .into(),
    ];
    menus::show(s, rows, [0.0; 2], tx);
    menus::beside(s, "dms-title", Side::Bottom, Align::Start);
    menus::width(s, 320.0);
}

fn is_here(s: &State, id: &Id) -> bool {
    matches!(&s.page, Page::Channel(open) if open == id)
}

/// Whether the user can see this conversation in the list of the DMs tab.
pub fn has(s: &State, id: &Id) -> bool {
    let mut tabs = settings::rail(s).into_iter();
    let shows = tabs.any(|one| one.tab == Tab::Dms && settings::shows_tab(s, one));
    shows && list(s).contains(id)
}

pub fn reveal(id: &Id, tx: &mut Tx) {
    tx.scroll_into_view_in("dm-viewport", id.to_string());
}

/// Follow a new DM unless the reader is further down in the list, as in Activity.
pub fn landed(s: &State, event: &Event, tx: &mut Tx) {
    let Event::Message { channel, message } = event else {
        return;
    };
    if s.tab != Tab::Dms || message.ephemeral || message.is_system() {
        return;
    }
    let store = s.store();
    if message.user.as_ref() == Some(&store.me)
        || !store
            .channel(channel)
            .is_some_and(|dm| dm.is_dm() && dm.latest == message.ts)
    {
        return;
    }
    drop(store);
    if list(s).first() != Some(channel) {
        return;
    }
    tx.read_scroll_offset("dm-viewport", |s: &mut State, at, tx| {
        let Some(at) = at else { return };
        let last_input = s.dms.touched.is_some_and(|at| at >= s.touched);
        let reads = s.window_focused && (s.dms.reading || s.dms.hovered.is_some() && last_input);
        if at.offset[1] > 0.0 && (at.offset[1] < 40.0 || !reads) {
            tx.scroll_to("dm-viewport", 0.0, 0.0);
        }
    });
}

fn list(s: &State) -> Rc<[Id]> {
    let query = s.dms.find.text.trim().to_lowercase();
    let store = s.store();
    let mut list: Vec<_> = store
        .channels()
        .filter(|channel| {
            let shows = channel.is_open || !channel.latest.is_zero();
            channel.is_dm() && channel.is_member && shows
        })
        .filter(|channel| {
            let user = channel.user.as_ref().and_then(|id| store.user(id));
            user.is_none_or(|user| !user.is_bot || user.is_agent)
        })
        // What the user reads now stays until another one is open.
        .filter(|channel| !s.dms.unread_only || store.is_unread(channel) || is_here(s, &channel.id))
        .filter(|channel| {
            let user = channel.user.as_ref().and_then(|id| store.user(id));
            let outside =
                channel.is_external || user.is_some_and(|user| user.is_from_outside(&store.home()));
            match s.dms.who {
                Who::Everyone => true,
                Who::Inside => !outside,
                Who::Outside => outside,
            }
        })
        .collect();
    list.sort_by(|a, b| b.latest.cmp(&a.latest).then_with(|| a.id.cmp(&b.id)));
    let list: Vec<Id> = list.into_iter().map(|channel| channel.id.clone()).collect();
    drop(store);
    list.into_iter()
        .filter(|id| query.is_empty() || s.channel_name(id).to_lowercase().contains(&query))
        .collect()
}

pub fn view(s: &State) -> El {
    let list = list(s);
    let unread = s.dms.unread_only;
    let chrome = s.prefs.chrome();
    let header = row()
        .w_full()
        .h(50.0)
        .pl(8.0)
        .pr(12.0)
        .gap(8.0)
        .center_y()
        .child(sidebar::title_button(s, "dms-title", "Direct messages").on_press(menu))
        .child(rune::spacer())
        .child(
            ui::unreads_switch(
                "unread-dms",
                if sidebar::width(s) < 340.0 {
                    ""
                } else {
                    "Unreads"
                },
                unread,
                if unread { chrome.strong } else { chrome.text },
                [chrome.badge, chrome.on_badge],
            )
            .help("Show only unread messages")
            .on_press(|s: &mut State| s.dms.unread_only = !s.dms.unread_only),
        )
        .child(
            sidebar::tool(s, "new-dm", "New message", Icon::Compose).on_press(crate::compose::open),
        );
    let field = sidebar::search(s, &s.dms.find, "find-dm", "Find a DM…", |s| {
        &mut s.dms.find
    });
    let page = col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(header)
        .child(row().w_full().px(8.0).pb(4.0).child(field));
    page.child(s.prefs.chrome().draw(|| rows(s, list, false)))
}

/// The list that shows while the pointer rests on the tab.
pub fn peek(s: &State) -> El {
    let on = s.dms.unread_only;
    let switch = ui::unreads_switch(
        "peek-unread-dms",
        "Unreads",
        on,
        theme::muted(),
        [theme::active(), theme::on_color()],
    )
    .on_press(|s: &mut State| s.dms.unread_only = !s.dms.unread_only);
    col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(theme::raised())
        .child(peek::head("Direct messages", None).child(switch))
        .child(rows(s, list(s), true))
}

/// The conversations. `peek` is for a card of the page, which has not the colours of the sidebar.
fn rows(s: &State, list: Rc<[Id]>, peek: bool) -> El {
    if list.is_empty() {
        let (title, detail) = if !s.dms.find.text.trim().is_empty() || s.dms.who != Who::Everyone {
            ("Nothing found", "Try another name or filter.")
        } else if s.dms.unread_only {
            ("You have read everything", "New direct messages show here.")
        } else {
            ("No direct messages", "Start one with the pen above.")
        };
        return ui::notice(Icon::Dms, title, detail).px(16.0);
    }
    let (keys, rows) = (list.clone(), list.clone());
    col()
        .key("dm-viewport")
        .on_key(on_key)
        .on_pointer_move_local(|s: &mut State, _, tx: &mut Tx| {
            s.dms.touched = Some(tx.clock());
            tx.live_only();
        })
        .on_wheel(|s: &mut State, _, tx: &mut Tx| {
            s.dms.touched = Some(tx.clock());
            tx.live_only();
            false
        })
        // A press is in the list when the pointer is on a row.
        .on_any_press(|s: &mut State, _, _, tx: &mut Tx| {
            if s.dms.hovered.is_some() {
                s.dms.touched = Some(tx.clock());
            }
        })
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            col()
                .key("dm-rows")
                .role("list")
                .w_full()
                .growth(Default::default())
                .virtual_rows(
                    list.len(),
                    ROW,
                    move |_: &State, at| keys[at].to_string().into(),
                    move |s: &State, at| {
                        if peek {
                            draw(s, &rows[at], true)
                        } else {
                            s.prefs.chrome().draw(|| draw(s, &rows[at], false))
                        }
                    },
                ),
        )
}

/// The colours of a row.
struct Inks {
    name: Color,
    words: Color,
    time: Color,
    edge: Color,
    hover: Color,
}

impl Inks {
    fn new(s: &State, peek: bool) -> Self {
        let chrome = s.prefs.chrome();
        if peek {
            Self {
                name: theme::text(),
                words: theme::muted(),
                time: theme::muted(),
                edge: theme::text().alpha(0.2),
                hover: theme::hover(),
            }
        } else {
            Self {
                name: chrome.strong,
                words: chrome.strong,
                time: chrome.text,
                edge: chrome.edge(),
                hover: chrome.hover(),
            }
        }
    }
}

fn draw(s: &State, id: &Id, peek: bool) -> El {
    let store = s.store();
    let Some(channel) = store.channel(id).cloned() else {
        return row().h(ROW);
    };
    let selected = is_here(s, id);
    let is = |one: &Option<Id>| one.as_ref() == Some(id);
    let menu = menus::is_open(s, &more_key(id));
    let tools = !peek && (menu || is(&s.dms.active) || is(&s.dms.hovered) && s.overlay.is_none());
    let todo = last_todo(&store, id);
    let unread = store.is_unread(&channel);
    let last = store.newest(id).cloned();
    let active = channel
        .user
        .as_ref()
        .is_some_and(|user| store.is_active(user));
    let agent = channel.user.as_ref().and_then(|user| store.user(user));
    let agent = agent.is_some_and(|user| user.is_agent);
    let me = store.me.clone();
    drop(store);
    let when = (!channel.latest.is_zero()).then(|| ui::ago(channel.latest));
    let facts = (
        s.look(),
        (selected, unread, active, s.prefs.sidebar_theme.clone()),
        (channel.mentions, when.clone(), peek, tools, todo),
        last.as_ref().map(|message| message.revision),
    );
    memo(format!("dm-{id}-{peek}"), facts, || {
        let name = s.channel_name(id).to_string();
        let people = channel.is_named.then(|| {
            let names = s.people_names(&channel);
            match &names[..] {
                [first, second, rest @ ..] if rest.len() > 1 => {
                    format!("{first}, {second}, {} others", rest.len())
                }
                _ => names.join(", "),
            }
        });
        let chrome = s.prefs.chrome();
        let Inks {
            name: ink,
            words: quiet,
            time,
            edge,
            hover: wash,
        } = Inks::new(s, peek);
        let preview = last.as_ref().map(|message| {
            let mut lead = if message.user.as_ref() == Some(&me) {
                "You: ".to_owned()
            } else if message.bot_id.is_some() {
                format!("{}: ", ui::author(s, message))
            } else {
                String::new()
            };
            let mut body = &message.body;
            let empty = Vec::new();
            if body::plain(s, &message.body).trim().is_empty() {
                if let Some(file) = message.files.first() {
                    lead.push_str(&format!("Sent a file: {}", file.label()));
                }
                body = &empty;
            }
            let paint = body::Paint {
                style: theme::BODY,
                color: quiet,
                jumbo: false,
                ..body::Paint::default()
            };
            body::preview(s, &lead, body, paint)
                .w_full()
                .wrap()
                .selectable(false)
        });
        let status = channel.user.as_ref().and_then(|user| {
            let emoji = s.store().user(user)?.status_emoji.clone();
            (!emoji.is_empty()).then(|| body::emoji(s, &emoji, 16.0))
        });
        let (open, menu) = (id.clone(), id.clone());
        let (hover, focus) = (id.clone(), id.clone());
        let strong = if unread {
            theme::NAME
        } else {
            theme::BODY_BOLD
        };
        let blur = if selected {
            Default::default()
        } else {
            blur_of(s, id)
        };
        let line = row()
            .hover_group()
            .role("link")
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .w_full()
            .min_h(ROW)
            .px(16.0)
            .pt(12.0)
            .pb(17.0)
            .gap(8.0)
            .items_start()
            .border_sides([0.0, 0.0, 1.0, 0.0], edge)
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_channel(&open, tx))
            .on_secondary_press(move |s: &mut State, at: PointerPress, tx: &mut Tx| {
                open_menu(s, &menu, Some([at.x, at.y]), tx);
            })
            .on_hover_change(move |s: &mut State, on, _: &mut Tx| {
                note(&mut s.dms.hovered, &hover, on);
            })
            .on_focus_within_change(move |s: &mut State, on, tx: &mut Tx| {
                let now = &mut s.dms.active;
                if on {
                    *now = Some(focus.clone());
                    s.dms.reading = tx.focus_visible();
                } else if now.as_ref() == Some(&focus) {
                    *now = None;
                    s.dms.reading = false;
                }
            });
        let line = if selected {
            line.fill(wash)
        } else {
            line.hover_fill(wash)
        };
        let picture = match &channel.user {
            Some(user) => ui::avatar_with_presence(s, user, 36.0),
            None => {
                // Who wrote last stands in front, as in Slack.
                let mut people = channel.people.clone();
                let writer = last.as_ref().and_then(|message| message.user.as_ref());
                people.sort_by_key(|id| Some(id) != writer);
                ui::faces(s, &people, 36.0)
            }
        };
        let line = line.child(picture.mt(4.0)).child(
            col()
                .grow(1.0)
                .shrink()
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .items_start()
                        .child(
                            blurred(
                                text(name)
                                    .font(strong)
                                    .color(ink)
                                    .shrink()
                                    .wrap()
                                    .max_lines(3),
                                blur.name,
                            )
                            .shrink(),
                        )
                        .children(channel.user.as_ref().filter(|_| !peek).and_then(|user| {
                            let mark = profile::vip_mark(s, user, chrome.text, chrome.sidebar)?;
                            Some(mark.mt(2.0))
                        }))
                        .children(status.map(|status| status.mt(3.0)))
                        .children(agent.then(|| ui::mark("AGENT").mt(5.0)))
                        .child(rune::spacer())
                        .children(when.map(|when| {
                            text(when)
                                .font(if channel.mentions > 0 {
                                    theme::CAPTION_BOLD
                                } else {
                                    theme::CAPTION
                                })
                                .color(time)
                                .mt(2.0)
                        }))
                        .children(
                            (channel.mentions > 0).then(|| ui::badge(s, channel.mentions).mt(2.0)),
                        ),
                )
                .children(people.map(|names| {
                    let names = text(names).font(theme::CAPTION).color(time);
                    blurred(names.w_full().truncate(), blur.name)
                }))
                .children(preview.map(|words| blurred(words, blur.text))),
        );
        // It lies over the time.
        line.children(tools.then(|| toolbar(id, unread, todo)))
    })
}

/// Keeps which row the pointer or the keyboard is on.
fn note(now: &mut Option<Id>, id: &Id, on: bool) {
    if on {
        *now = Some(id.clone());
    } else if now.as_ref() == Some(id) {
        *now = None;
    }
}

/// Whether the last message is a to-do. `None` where there is no message to act on.
fn last_todo(store: &Store, id: &Id) -> Option<bool> {
    let last = store.newest(id).filter(|last| !last.ephemeral)?;
    Some(last.due.is_some())
}

fn more_key(id: &Id) -> String {
    format!("dm-more-{id}")
}

fn read(s: &mut State, id: &Id) {
    let cmd = s.store_mut().mark_read(id);
    s.send(cmd);
}

/// Makes a to-do of the last message, or completes it.
fn turn_todo(s: &mut State, id: &Id, tx: &mut Tx) {
    let last = s.store().newest(id).map(|last| last.ts);
    if let Some(last) = last {
        messages::turn_todo(s, id, last, tx);
    }
}

/// A key while a row has the keyboard.
fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let Some(id) = s.dms.active.clone() else {
        return false;
    };
    if s.overlay.is_some() || event.mods.cmd || event.mods.ctrl || event.mods.alt {
        return false;
    }
    match &event.key {
        Key::Text(text) if text == "u" => read(s, &id),
        Key::Text(text) if text == "a" => turn_todo(s, &id, tx),
        _ => return false,
    }
    true
}

fn todo_label(open: bool) -> (&'static str, Icon) {
    if open {
        ("Complete to-do", Icon::CheckCircle)
    } else {
        ("Add to-do", Icon::AddTodo)
    }
}

fn toolbar(id: &Id, unread: bool, todo: Option<bool>) -> El {
    let (marked, more) = (id.clone(), id.clone());
    let mark = unread.then(|| {
        ui::row_tool("dm-read", "Mark as read", Icon::MarkRead)
            .on_press(move |s: &mut State| read(s, &marked))
    });
    let todo = todo.map(|open| {
        let id = id.clone();
        let (label, icon) = todo_label(open);
        ui::row_tool("dm-todo", label, icon)
            .on_press(move |s: &mut State, tx: &mut Tx| turn_todo(s, &id, tx))
    });
    ui::row_tools("dm-tools")
        .pin(None, Some(8.0), Some(12.0), None)
        .children(mark)
        .children(todo)
        .child(
            ui::row_tool(more_key(id), "More actions", Icon::More)
                .on_press(move |s: &mut State, tx: &mut Tx| open_menu(s, &more, None, tx)),
        )
}

/// Opens the menu of a row at a point, or under its button.
fn open_menu(s: &mut State, id: &Id, at: Option<[f32; 2]>, tx: &mut Tx) {
    let rows = actions(s, id);
    let last = s.store().newest(id).map(|last| last.ts);
    menus::show(s, rows, at.unwrap_or_default(), tx);
    s.menus.target = last.map(|ts| Target::Message {
        channel: id.clone(),
        ts,
    });
    if at.is_none() {
        menus::beside(s, more_key(id), Side::Bottom, Align::End);
    }
}

fn actions(s: &State, id: &Id) -> Vec<Row> {
    let Some(channel) = s.store().channel(id).cloned() else {
        return Vec::new();
    };
    let mut out: Vec<Row> = Vec::new();
    if s.store().is_unread(&channel) {
        let id = id.clone();
        let mark = Item::new("Mark as read", Icon::MarkRead, move |s, _| read(s, &id));
        out.push(mark.keys("U").into());
    }
    let todo = last_todo(&s.store(), id);
    if let Some(open) = todo {
        let id = id.clone();
        let (label, icon) = todo_label(open);
        let todo = Item::new(label, icon, move |s, tx| turn_todo(s, &id, tx));
        out.push(todo.keys("A").into());
    }
    if !out.is_empty() {
        out.push(Row::Line);
    }
    if todo.is_some() {
        out.push(Item::more("Remind me about this", times::reminders).into());
    }
    let user = channel.user.as_ref();
    let user = user.and_then(|user| s.store().user(user).cloned());
    out.extend(user.and_then(|user| menus::vip_row(s, &user)));
    out.push(menus::copies(s, &channel));
    let home = id.clone();
    let open = Item::new("Open in home", Icon::Home, move |s, tx| {
        s.open_tab(Tab::Home, tx);
        s.open_channel(&home, tx);
    });
    let pane = Pane::Channel(id.clone());
    out.push(Row::Line);
    out.push(open.into());
    out.push(menus::split_row(pane.clone(), true));
    out.push(menus::window_row(pane, None));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Window;

    #[test]
    fn only_an_incoming_dm_scrolls_the_list_to_the_top() {
        use ruck_slack::Ts;
        use ruck_slack::model::Message;

        let mut window = Window::sized(1100.0, 450.0);
        window.run(|s, tx| s.open_tab(Tab::Dms, tx));
        window.until("the DM previews and bot identities load", |s| {
            let ids = list(s);
            let store = s.store();
            ids.len() > 5
                && ids.iter().all(|id| {
                    store.newest(id).is_some()
                        && store.channel(id).is_some_and(|dm| {
                            dm.user
                                .as_ref()
                                .is_none_or(|user| store.user(user).is_some())
                        })
                })
        });
        let offset = |window: &mut Window| {
            let result = Rc::new(std::cell::Cell::new(None));
            let read = result.clone();
            window.run(|_, tx| {
                tx.read_scroll_offset("dm-viewport", move |_: &mut State, at, _| {
                    read.set(at.map(|at| at.offset[1]));
                });
            });
            result.get().unwrap()
        };
        let arrive = |window: &mut Window, event: Event| {
            window.run(|s, tx| {
                s.store_mut()
                    .apply(event.clone(), std::time::Instant::now());
                landed(s, &event, tx);
            });
            for _ in 0..90 {
                window.frame();
            }
        };
        let channel = list(&window.rt.state).last().unwrap().clone();
        let message = std::sync::Arc::new(Message {
            ts: Ts(2_000_000_000_000_000),
            user: Some("UADA".into()),
            ..Message::default()
        });
        window.run(|_, tx| tx.scroll_to_instant("dm-viewport", 0.0, 120.0));
        assert!(offset(&mut window) > 40.0);
        arrive(
            &mut window,
            Event::History {
                channel: channel.clone(),
                messages: vec![message.clone()],
                has_more: false,
                before: None,
                after: None,
                around: None,
            },
        );
        assert!(offset(&mut window) > 40.0);
        // The pointer rests on the list, and its person presses a key somewhere else.
        let [left, top, width, height] = window
            .rt
            .elements()
            .into_iter()
            .find(|element| element.key.as_deref() == Some("dm-viewport"))
            .expect("the list shows")
            .rect;
        window
            .rt
            .pointer_move(left + width / 2.0, top + height / 2.0);
        window.frame();
        assert!(window.rt.state.dms.hovered.is_some());
        window.press(rune::Key::Function(15));
        arrive(&mut window, Event::Message { channel, message });
        assert_eq!(offset(&mut window), 0.0);
    }

    #[test]
    fn the_preview_of_your_word_says_you_said_it() {
        let mut window = Window::new();
        window.run(|s, tx| s.open_tab(Tab::Dms, tx));
        window.until("the last messages load", |s| {
            let list = list(s);
            list.len() > 3 && list.iter().all(|id| s.store().newest(id).is_some())
        });
        let id = list(&window.rt.state)[0].clone();
        let mock = window.rt.state.mock.as_ref().unwrap();
        mock.say(
            &id,
            serde_json::json!({"user": "U0ME", "text": "hello <@UGRACE>"}),
        );
        window.until("the word lands", |s| {
            s.store()
                .newest(&id)
                .is_some_and(|message| message.text == "hello <@UGRACE>")
        });
        window.frame();
        let words: Vec<String> = window
            .rt
            .elements()
            .into_iter()
            .filter_map(|one| one.text)
            .collect();
        assert!(
            words.iter().any(|words| words == "You: hello @grace"),
            "{words:?}"
        );
    }

    #[test]
    fn a_row_acts_on_its_last_message() {
        let mut window = Window::new();
        window.run(|s, tx| s.open_tab(Tab::Dms, tx));
        window.until("the last messages load", |s| {
            let list = list(s);
            list.len() > 3 && list.iter().all(|id| s.store().newest(id).is_some())
        });
        let unread = |s: &State, id: &Id| {
            let store = s.store();
            store.is_unread(store.channel(id).unwrap())
        };
        let s = &window.rt.state;
        let id = list(s).iter().find(|id| unread(s, id)).unwrap().clone();
        let act = |window: &mut Window, label: &str| {
            let rows = actions(&window.rt.state, &id).into_iter();
            let mut items = rows.filter_map(|row| match row {
                Row::Item(item) if item.label == label => Some(item),
                _ => None,
            });
            let item = items.next().expect(label);
            window.run(move |s, tx| (item.run)(s, tx));
        };
        let last = |s: &State| s.store().newest(&id).unwrap().clone();
        act(&mut window, "Add to-do");
        assert!(last(&window.rt.state).due.is_some());
        window.until("it is on the page", |s| {
            crate::later::has(s, &id, last(s).ts)
        });
        act(&mut window, "Complete to-do");
        assert!(last(&window.rt.state).due.is_none());

        // The list of unread ones keeps the one that is open.
        window.run(|s, _| s.dms.unread_only = true);
        let count = list(&window.rt.state).len();
        let open = id.clone();
        window.run(move |s, tx| s.open_channel(&open, tx));
        act(&mut window, "Mark as read");
        assert!(!unread(&window.rt.state, &id));
        assert_eq!(list(&window.rt.state).len(), count);
        window.run(|s, tx| s.go(Page::Blank, tx));
        assert_eq!(list(&window.rt.state).len(), count - 1);
    }
}
