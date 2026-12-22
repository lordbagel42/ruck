//! The list of direct messages, which takes the sidebar's place on the DMs tab.

use std::rc::Rc;

use rune::{Align, Cursor, El, PointerPress, ScrollSpec, Side, TextEdit, Tx, col, memo, row, text};
use taut_slack::Id;

use crate::icons::Icon;
use crate::menus::{self, Item};
use crate::messages::body;
use crate::plugin_ui::{blur_of, blurred};
use crate::state::{Page, State};
use crate::{profile, settings, sidebar, theme, ui};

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
            channel.is_dm() && channel.is_member && shows && !store.is_with_app(channel)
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
            ui::switch(
                s,
                "unread-dms",
                if s.prefs.list_width < 340.0 {
                    ""
                } else {
                    "Unreads"
                },
                unread,
            )
            .label("Show only unread messages")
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
    if list.is_empty() {
        let (title, detail) = if !s.dms.find.text.trim().is_empty() || s.dms.who != Who::Everyone {
            ("Nothing found", "Try another name or filter.")
        } else if unread {
            ("You have read everything", "New direct messages show here.")
        } else {
            ("No direct messages", "Start one with the pen above.")
        };
        return page.child(ui::notice(Icon::Dms, title, detail).px(16.0));
    }
    let (keys, rows) = (list.clone(), list.clone());
    page.child(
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
                        move |s: &State, at| s.prefs.chrome().draw(|| draw(s, &rows[at])),
                    ),
            ),
    )
}

fn draw(s: &State, id: &Id) -> El {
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
    drop(store);
    let facts = (
        s.look(),
        (selected, unread, active, s.prefs.sidebar_theme.clone()),
        (channel.mentions, channel.latest),
        last.as_ref().map(|message| message.revision),
    );
    memo(format!("dm-{id}"), facts, || {
        let name = s.channel_name(id).to_string();
        let preview = last.as_ref().map(|message| {
            let words = body::plain(s, &message.body).replace('\n', " ");
            match message.files.first() {
                Some(file) if words.trim().is_empty() => format!("Sent a file: {}", file.label()),
                _ => words,
            }
        });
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
            .py(14.0)
            .gap(8.0)
            .items_start()
            .border_sides([0.0, 0.0, 1.0, 0.0], s.prefs.chrome().edge())
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_channel(&open, tx))
            .on_secondary_press(move |s: &mut State, at: PointerPress, tx: &mut Tx| {
                menus::open(s, menus::Target::Channel(menu.clone()), [at.x, at.y], tx);
            });
        let line = if selected {
            line.fill(s.prefs.chrome().edge())
        } else {
            line.hover_fill(s.prefs.chrome().hover())
        };
        line.child(match &channel.user {
            Some(user) => ui::avatar_with_presence(s, user, 36.0),
            None => ui::faces(s, &channel.people, 36.0),
        })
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
                            blurred(
                                text(name)
                                    .font(strong)
                                    .color(s.prefs.chrome().strong)
                                    .shrink()
                                    .truncate(),
                                blur.name,
                            )
                            .shrink(),
                        )
                        .children(channel.user.as_ref().and_then(|user| {
                            let chrome = s.prefs.chrome();
                            profile::vip_mark(s, user, chrome.text, chrome.sidebar)
                        }))
                        .children(status)
                        .child(rune::spacer())
                        .children((!channel.latest.is_zero()).then(|| {
                            text(ui::when(channel.latest))
                                .font(if channel.mentions > 0 {
                                    theme::LABEL_BOLD
                                } else {
                                    theme::LABEL
                                })
                                .color(s.prefs.chrome().text)
                        }))
                        .children((channel.mentions > 0).then(|| ui::badge(s, channel.mentions))),
                )
                .children(preview.map(|words| {
                    let ink = s.prefs.chrome().strong;
                    let words = body::line(s, &words, theme::BODY, ink);
                    blurred(words.w_full().wrap().max_lines(2), blur.text)
                })),
        )
    })
}
