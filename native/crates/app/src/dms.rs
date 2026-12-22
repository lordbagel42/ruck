//! The list of direct messages, which takes the sidebar's place on the DMs tab.

use std::rc::Rc;

use rune::{
    Align, Color, Cursor, El, PointerPress, ScrollSpec, Side, TextEdit, Tx, col, memo, row, text,
};
use taut_slack::Id;

use crate::icons::Icon;
use crate::menus::{self, Item};
use crate::messages::body;
use crate::plugin_ui::{blur_of, blurred};
use crate::state::{Page, State};
use crate::{peek, profile, settings, sidebar, theme, ui};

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
        .filter(|channel| !s.dms.unread_only || store.is_unread(channel))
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
                if s.prefs.list_width < 340.0 {
                    ""
                } else {
                    "Unreads"
                },
                unread,
                s.prefs.chrome().text,
            )
            .help("Show only unread messages")
            .on_press(|s: &mut State| s.dms.unread_only = !s.dms.unread_only),
        )
        .child(
            sidebar::tool(s, "new-dm", "New message", Icon::Compose).on_press(crate::compose::open),
        );
    let field = sidebar::search(s, &s.dms.find, "find-dm", "Find a DM", |s| &mut s.dms.find);
    let page = col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(header)
        .child(row().w_full().px(16.0).pt(10.0).pb(12.0).child(field));
    page.child(s.prefs.chrome().draw(|| rows(s, list, false)))
}

/// The list that shows while the pointer rests on the tab.
pub fn peek(s: &State) -> El {
    let on = s.dms.unread_only;
    let switch = ui::unreads_switch("peek-unread-dms", "Unreads", on, theme::muted())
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
    let selected = matches!(&s.page, Page::Channel(open) if open == id);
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
        (channel.mentions, when.clone(), peek),
        last.as_ref().map(|message| message.revision),
    );
    memo(format!("dm-{id}-{peek}"), facts, || {
        let name = s.channel_name(id).to_string();
        let preview = last.as_ref().map(|message| {
            let words = body::plain(s, &message.body).replace('\n', " ");
            let words = match message.files.first() {
                Some(file) if words.trim().is_empty() => format!("Sent a file: {}", file.label()),
                _ => words,
            };
            if message.user.as_ref() == Some(&me) {
                format!("You: {words}")
            } else if message.bot_id.is_some() {
                format!("{}: {words}", ui::author(s, message))
            } else {
                words
            }
        });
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
            hover,
        } = Inks::new(s, peek);
        let status = channel.user.as_ref().and_then(|user| {
            let emoji = s.store().user(user)?.status_emoji.clone();
            (!emoji.is_empty()).then(|| body::emoji(s, &emoji, 16.0))
        });
        let (open, menu) = (id.clone(), id.clone());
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
                menus::open(s, menus::Target::Channel(menu.clone()), [at.x, at.y], tx);
            });
        let line = if selected {
            line.fill(edge)
        } else {
            line.hover_fill(hover)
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
        line.child(picture.mt(4.0)).child(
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
                .children(preview.map(|words| {
                    let words = body::line(s, &words, theme::BODY, quiet);
                    blurred(words.w_full().wrap().max_lines(2), blur.text)
                })),
        )
    })
}
