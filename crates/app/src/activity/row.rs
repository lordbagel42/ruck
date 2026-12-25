//! The rows of the page, their buttons and their menu.

use std::rc::Rc;

use rune::{Align, Cursor, El, PointerPress, ScrollSpec, Side, Tx, col, el, memo, row, text};
use taut_slack::model::ChannelKind;

use super::item::{Item, Place, What};
use super::{Filter, ask, clear_before, clear_one, mark, pick_one, press, show_view};
use crate::cards::Load;
use crate::icons::Icon;
use crate::menus::{self, Row, Target};
use crate::messages::{body, files, when};
use crate::plugin_ui::{blur_of, blurred};
use crate::state::{Pane, State};
use crate::{composer, connect, theme, times, ui};

/// The height of most rows, for the ones that are not on the screen.
const TALL: f32 = 99.0;
const DENSE: f32 = 50.0;
/// The largest size of a picture in a row, and how many show.
const PICTURE: [f32; 2] = [200.0, 96.0];
const PICTURES: usize = 3;
/// The place gets less room in a list that is less wide.
const WIDE: f32 = 700.0;

enum Line {
    /// Invitations from other companies.
    Review,
    Day(i64),
    Item(String),
    /// The next page is on its way.
    More,
}

/// Which items of the open list show, by their place in it.
pub fn shown(s: &State) -> Vec<usize> {
    let find = s.activity.find.as_ref();
    let words = find.map(|find| find.text.trim().to_lowercase());
    let words = words.unwrap_or_default();
    let list = s.activity.list();
    let fits = |item: &Item| {
        item.cleared == list.filter.cleared && (words.is_empty() || says(s, item, &words))
    };
    let items = list.items.iter().enumerate();
    let items = items.filter(|(_, item)| fits(item)).map(|(at, _)| at);
    items.collect()
}

fn says(s: &State, item: &Item, words: &str) -> bool {
    let said = body::plain(
        s,
        &vec![taut_slack::body::Block::Text(item.words(s, usize::MAX))],
    );
    said.to_lowercase().contains(words)
        || item.who(s).name.to_lowercase().contains(words)
        || (!item.channel.is_empty()
            && s.channel_name(&item.channel).to_lowercase().contains(words))
}

pub fn list(s: &State) -> El {
    let at = shown(s);
    let list = s.activity.list();
    let plain = list.filter == Filter::default() && s.activity.find.is_none();
    let review = plain && connect::to_review(s).is_some();
    if at.is_empty() && !review || matches!(list.load, Load::Never | Load::Now) {
        return empty(s, &list.load);
    }
    let mut lines = Vec::with_capacity(at.len() + 8);
    if review {
        lines.push(Line::Review);
    }
    let mut day = when::today();
    for at in at {
        let item = &list.items[at];
        let its = when::day(item.at.secs());
        // Nothing stands over what happened today.
        if its < day {
            day = its;
            lines.push(Line::Day(item.at.secs()));
        }
        lines.push(Line::Item(item.key.clone()));
    }
    if list.next.is_some() {
        lines.push(Line::More);
    }
    let lines: Rc<[Line]> = lines.into();
    let keys = lines.clone();
    let first = lines.iter().find_map(|line| match line {
        Line::Item(key) => Some(key.clone()),
        _ => None,
    });
    let dense = s.activity.dense;
    col()
        .key(super::LIST)
        .on_hover_change(|s: &mut State, on, _: &mut Tx| s.activity.over = on)
        .on_pointer_move_local(|s: &mut State, _, tx: &mut Tx| {
            s.activity.touched = Some(tx.clock());
            tx.live_only();
        })
        .on_wheel(|s: &mut State, _, tx: &mut Tx| {
            s.activity.touched = Some(tx.clock());
            tx.live_only();
            false
        })
        // A press is in the list when the pointer is on it.
        .on_any_press(|s: &mut State, _, _, tx: &mut Tx| {
            if s.activity.over {
                s.activity.touched = Some(tx.clock());
            }
        })
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .mt(8.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            col()
                .key("activity-rows")
                .role("list")
                .label("Activity")
                .focus_group()
                .w_full()
                .pt(9.0)
                .growth(Default::default())
                .virtual_rows(
                    lines.len(),
                    if dense { DENSE } else { TALL },
                    move |_: &State, at| match &keys[at] {
                        Line::Review => "activity-review".into(),
                        Line::Day(day) => format!("activity-day-{day}").into(),
                        Line::Item(key) => format!("activity-{key}").into(),
                        Line::More => "activity-next".into(),
                    },
                    move |s: &State, at| match &lines[at] {
                        Line::Review => col().w_full().children(connect::to_review(s)),
                        Line::Day(secs) => heading(*secs),
                        Line::Item(key) => match s.activity.item(key) {
                            Some(item) => draw(s, item, first.as_ref() == Some(key)),
                            None => el(),
                        },
                        Line::More => row()
                            .w_full()
                            .h(64.0)
                            .center()
                            .child(ui::spinner(20.0, theme::muted()))
                            .on_visible(|s: &mut State, on, _: &mut Tx| {
                                if on {
                                    let filter = s.activity.list().filter.clone();
                                    ask(s, filter, true);
                                }
                            }),
                    },
                ),
        )
}

fn heading(secs: i64) -> El {
    row().w_full().h(50.0).px(16.0).center_y().child(
        text(when::divider(secs, when::today()))
            .role("heading")
            .font(theme::LABEL_BOLD)
            .color(theme::body()),
    )
}

/// What the page says without rows.
fn empty(s: &State, load: &Load) -> El {
    let filter = &s.activity.list().filter;
    let searched = s.activity.find.as_ref();
    let searched = searched.is_some_and(|find| !find.text.trim().is_empty());
    let (emoji, title, detail) = match load {
        Load::Never | Load::Now => return ui::loading("Loading").pt(28.0),
        Load::Failed(error) => ("warning", "This did not load", error.as_str()),
        Load::Done if searched => ("thinking_face", "Nothing found", ""),
        Load::Done if filter.unread => [
            ("raised_hands", "You’re all caught up", "Nice work!"),
            ("sun_with_face", "Nothing new", "Carry on."),
            ("tada", "Ta-da!", "You’re up to date."),
            ("horse", "You’ve read all the unreads", "Here’s a pony."),
            ("otter", "No unread activity", "Isn’t that nice?"),
        ][s.activity.turn % 5],
        Load::Done => (
            "white_check_mark",
            "All caught up",
            "Looks like things are quiet for now. When there’s new activity, it’ll be here.",
        ),
    };
    let plain = *filter == Filter::default() && !searched;
    let failed = matches!(load, Load::Failed(_));
    let again = if failed {
        Some(ui::link("activity-again", "Try again").on_press(super::open))
    } else {
        (!plain).then(|| {
            ui::link("activity-show-all", "Show all activity").on_press(
                |s: &mut State, tx: &mut Tx| {
                    let all = s.activity.views[0].id.clone();
                    s.activity.views[0].now = Filter::default();
                    show_view(s, &all, tx);
                },
            )
        })
    };
    col()
        .key("activity-empty")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(24.0)
        .center()
        .child(body::emoji(s, emoji, 32.0))
        .child(
            text(title)
                .font(theme::BODY_BOLD)
                .color(theme::text())
                .mt(12.0),
        )
        .child(
            text(detail.to_owned())
                .font(theme::BODY)
                .color(theme::body())
                .align(Align::Center)
                .max_w(360.0)
                .mt(4.0)
                .wrap(),
        )
        .children(again.map(|again| again.mt(12.0)))
}

/// How a row looks now, beside what it says.
#[derive(Clone, Hash)]
struct Look {
    dense: bool,
    wide: bool,
    open: bool,
    hovered: bool,
    /// The keyboard or its menu holds it.
    held: bool,
    picked: Option<bool>,
    first: bool,
    count: u32,
    when: String,
}

fn draw(s: &State, item: &Item, first: bool) -> El {
    let ui = &s.activity;
    let is = |key: &Option<String>| key.as_ref() == Some(&item.key);
    let everything = ui.picked.as_ref().is_some_and(|picked| picked.everything);
    let menu = s.overlay.is_some() && menus::is_open(s, &more_key(item));
    let look = Look {
        dense: ui.dense,
        wide: ui.width.get() >= WIDE,
        open: is(&ui.open) && super::is_page(s) && (s.pane.is_some() || s.here().is_some()),
        hovered: is(&ui.hovered) && s.overlay.is_none() || menu,
        held: is(&ui.active),
        picked: ui
            .picked
            .as_ref()
            .map(|picked| everything || picked.keys.contains(&item.key)),
        first,
        count: item.count(s),
        when: ui::ago(item.at),
    };
    let seen = |message: &Option<std::sync::Arc<taut_slack::model::Message>>| {
        message.as_ref().map(|message| message.revision)
    };
    let facts = (
        s.look(),
        look.clone(),
        (item.unread, item.cleared),
        (seen(&item.message), seen(&item.root)),
    );
    memo(format!("activity-{}", item.key), facts, || {
        line(s, item, look)
    })
}

fn line(s: &State, item: &Item, look: Look) -> El {
    let content = if look.dense {
        dense(s, item, &look)
    } else {
        tall(s, item, &look)
    };
    let (key, hover, focus) = (item.key.clone(), item.key.clone(), item.key.clone());
    let open = item.key.clone();
    let out = row()
        .key(format!("activity-row-{}", item.key))
        .role("link")
        .label(item.who(s).name)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .grow(1.0)
        .shrink()
        .px(16.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(content)
        .on_press(move |s: &mut State, tx: &mut Tx| press(s, &open, tx))
        .on_hover_change(move |s: &mut State, on, _: &mut Tx| {
            let now = &mut s.activity.hovered;
            if on {
                *now = Some(hover.clone());
            } else if now.as_ref() == Some(&hover) {
                *now = None;
            }
        })
        .on_focus_within_change(move |s: &mut State, on, tx: &mut Tx| {
            let now = &mut s.activity.active;
            if on {
                *now = Some(focus.clone());
                s.activity.reading = tx.focus_visible();
            } else if now.as_ref() == Some(&focus) {
                *now = None;
                s.activity.reading = false;
            }
        })
        .on_secondary_press(move |s: &mut State, at: PointerPress, tx: &mut Tx| {
            menu(s, &key, Some([at.x, at.y]), tx);
        });
    let out = if look.open {
        out.fill(theme::yellow_wash())
    } else if look.hovered {
        out.fill(theme::hover())
    } else if look.picked == Some(true) {
        out.fill(theme::blue_wash())
    } else {
        out
    };
    let out = out.children(look.hovered.then(|| toolbar(s, item, &look)));
    let Some(picked) = look.picked else {
        return row().w_full().child(out);
    };
    let key = item.key.clone();
    row()
        .w_full()
        .pr(16.0)
        .center_y()
        .child(
            ui::plain_button(format!("activity-pick-{}", item.key), "Select")
                .role("checkbox")
                .checked(picked)
                .w(48.0)
                .h(40.0)
                .center()
                .child(ui::check_mark(16.0, Some(picked)))
                .on_press(move |s: &mut State| pick_one(s, &key)),
        )
        .child(out)
}

/// Who did it: the picture, or an icon.
fn face(s: &State, item: &Item, size: f32) -> El {
    let who = item.who(s);
    if matches!(item.what, What::Reminder) || who.user.is_none() && item.message.is_none() {
        return el()
            .size(size, size)
            .center()
            .radius(4.0)
            .child(item.icon().el(size * 0.8, theme::muted()));
    }
    let face = match (&who.user, item.message.as_deref()) {
        // A message can come with a name and a picture of its own.
        (None, Some(message)) | (Some(_), Some(message)) if message.icon_url.is_some() => {
            let url = message.icon_url.as_deref().unwrap_or_default();
            ui::picture(&s.pictures, url, size)
        }
        (user, _) => {
            let user = user.as_ref().and_then(|user| s.store().user(user).cloned());
            ui::avatar(&s.pictures, user.as_deref(), size)
        }
    };
    if item.unread {
        face
    } else {
        face.opacity(0.75)
    }
}

fn name(s: &State, item: &Item) -> El {
    let who = item.who(s);
    let (font, color) = if item.unread {
        (theme::NAME, theme::text())
    } else {
        (theme::BODY, theme::muted())
    };
    row()
        .shrink()
        .gap(4.0)
        .center_y()
        .child(blurred(
            text(who.name).font(font).color(color).shrink().truncate(),
            blur_of(s, &item.channel).name,
        ))
        .children((who.others > 0).then(|| {
            text(format!("+{}", who.others))
                .font(theme::BODY)
                .color(theme::muted())
        }))
        .children((who.app && !s.activity.dense).then(|| ui::app_mark(false).ml(2.0)))
}

fn words(s: &State, item: &Item, lines: usize) -> El {
    let paint = body::Paint {
        color: if item.unread {
            theme::text()
        } else {
            theme::muted()
        },
        jumbo: false,
        ..body::Paint::default()
    };
    let words = item.words(s, lines);
    let words = body::run(s, &words, paint)
        .max_lines(lines)
        .selectable(false)
        .inert();
    blurred(words, blur_of(s, &item.channel).text)
}

/// The pictures of the message, small. Slack's page only names them.
fn pictures(s: &State, item: &Item) -> Option<El> {
    let files = &item.message.as_ref()?.files;
    let files = files.iter().filter(|file| file.is_image()).take(PICTURES);
    let shown: Vec<El> = files.map(|file| files::small(s, file, PICTURE)).collect();
    let line = || row().w_full().pt(6.0).gap(8.0).inert();
    let blur = blur_of(s, &item.channel).text;
    (!shown.is_empty()).then(|| blurred(line().children(shown), blur))
}

/// Where it happened.
fn place(s: &State, item: &Item, icon: bool) -> El {
    let quiet = |words: &str| {
        text(words.to_owned())
            .font(theme::CAPTION)
            .color(theme::faint())
    };
    let strong = |words: String| {
        text(words)
            .font(if icon {
                theme::CAPTION_BOLD
            } else {
                theme::CAPTION
            })
            .color(theme::faint())
            .shrink()
            .truncate()
    };
    let out = row().shrink().gap(4.0).center_y();
    let mark = match item.what {
        What::Reminder => Icon::Bookmark,
        _ => item.icon(),
    };
    let mark = mark.el(16.0, theme::faint());
    match item.place(s) {
        Place::Words(words) => out.child(strong(words)),
        Place::In(before, words) if icon => {
            out.child(mark).child(quiet(before)).child(strong(words))
        }
        Place::In(_, words) => out.child(strong(words)),
        Place::Channel(before, id, after) => {
            let private = s
                .store()
                .channel(&id)
                .is_some_and(|one| one.kind == ChannelKind::Private);
            let kind = if private { Icon::Lock } else { Icon::Hash };
            let name = row()
                .shrink()
                .gap(2.0)
                .center_y()
                .child(kind.el(13.0, theme::faint()))
                .child(strong(s.channel_name(&id).to_string()));
            if !icon {
                return out.child(name);
            }
            out.children((!before.is_empty()).then_some(mark))
                .children((!before.is_empty()).then(|| quiet(before)))
                .child(name)
                .children((!after.is_empty()).then(|| quiet(after)))
        }
    }
}

fn tall(s: &State, item: &Item, look: &Look) -> El {
    let reminder = matches!(item.what, What::Reminder);
    let head = row()
        .w_full()
        .h(22.5)
        .gap(8.0)
        .center_y()
        .child(name(s, item))
        .child(
            text(look.when.clone())
                .font(theme::CAPTION)
                .color(theme::faint())
                .mt(2.0),
        )
        .children(answered(s, item));
    let said = item.has_message() || !matches!(item.what, What::Reminder);
    let pills =
        match (&item.what, &item.message) {
            (What::Reaction { .. }, Some(message)) => {
                Some(row().w_full().pt(8.0).pb(4.0).gap(4.0).children(
                    message.reactions.iter().map(|mark| {
                        row()
                            .h(24.0)
                            .px(8.0)
                            .gap(4.0)
                            .center_y()
                            .radius(12.0)
                            .fill(theme::surface())
                            .child(body::emoji(s, &mark.name, 16.0))
                            .child(
                                text(mark.count.to_string())
                                    .font(theme::SMALL)
                                    .color(theme::text()),
                            )
                    }),
                ))
            }
            _ => None,
        };
    row()
        .w_full()
        .py(12.0)
        .gap(8.0)
        .items_start()
        .child(face(s, item, if reminder { 24.0 } else { 28.0 }).mt(6.0))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(head)
                .children(said.then(|| words(s, item, 2)))
                .children(pictures(s, item))
                .child(place(s, item, true).h(16.25).mt(8.0))
                .children(pills),
        )
        .children((look.count > 0).then(|| {
            el().mt(5.0)
                .child(ui::badge(s, look.count).label(format!("{} unread", look.count)))
        }))
}

/// A mark on what the user answered.
fn answered(s: &State, item: &Item) -> Option<El> {
    let answered = match (&item.what, &item.message) {
        (What::Mention, Some(message)) => {
            message.reply_users.contains(&s.store().me) && message.thread_ts == Some(message.ts)
        }
        _ => false,
    };
    answered.then(|| {
        Icon::Check
            .el(14.0, theme::faint())
            .mt(2.0)
            .label("You replied")
    })
}

fn dense(s: &State, item: &Item, look: &Look) -> El {
    row()
        .w_full()
        .h(DENSE - 1.0)
        .center_y()
        .child(face(s, item, 20.0).mr(8.0))
        .child(row().w(144.0).pr(12.0).center_y().child(name(s, item)))
        .child(
            item.icon()
                .el(
                    20.0,
                    if item.unread {
                        theme::text()
                    } else {
                        theme::muted()
                    },
                )
                .mr(8.0),
        )
        .child(row().grow(1.0).shrink().child(words(s, item, 1)))
        .children((look.count > 0).then(|| ui::badge(s, look.count).ml(8.0)))
        .child(
            row()
                .w(if look.wide { 224.0 } else { 100.0 })
                .pl(12.0)
                .center_y()
                .child(place(s, item, false)),
        )
        .child(
            text(look.when.clone())
                .font(theme::CAPTION)
                .color(theme::faint())
                .min_w(72.0)
                .align(Align::End),
        )
}

fn more_key(item: &Item) -> String {
    format!("activity-more-{}", item.key)
}

fn toolbar(_: &State, item: &Item, look: &Look) -> El {
    let top = match (look.dense, look.first) {
        (true, _) => 5.0,
        (false, true) => 16.0,
        (false, false) => -26.0,
    };
    let (marked, cleared, more) = (item.key.clone(), item.key.clone(), item.key.clone());
    let read = item.unread;
    let (label, icon) = if read {
        ("Mark as read", Icon::MarkRead)
    } else {
        ("Mark as unread", Icon::Unread)
    };
    let gone = if item.cleared { "Unclear" } else { "Clear" };
    ui::row_tools("activity-tools")
        .pin(None, Some(top), Some(16.0), None)
        .child(
            ui::row_tool("activity-mark", label, icon)
                .on_press(move |s: &mut State| mark(s, std::slice::from_ref(&marked), read)),
        )
        .child(
            ui::row_tool("activity-clear", gone, Icon::Eraser)
                .on_press(move |s: &mut State, tx: &mut Tx| clear_one(s, &cleared, tx)),
        )
        .child(
            ui::row_tool(more_key(item), "More", Icon::More)
                .on_press(move |s: &mut State, tx: &mut Tx| menu(s, &more, None, tx)),
        )
}

/// Opens the menu of a row at a point, or under its button.
fn menu(s: &mut State, key: &str, at: Option<[f32; 2]>, tx: &mut Tx) {
    let Some(item) = s.activity.item(key).cloned() else {
        return;
    };
    let on_message = item.has_message() && !matches!(item.what, What::List(_));
    let target = on_message.then(|| Target::Message {
        channel: item.channel.clone(),
        ts: item.ts,
    });
    menus::show(s, rows(s, &item), at.unwrap_or_default(), tx);
    s.menus.target = target;
    if at.is_none() {
        menus::beside(s, more_key(&item), Side::Bottom, Align::End);
    }
    s.activity.hovered = Some(item.key);
}

fn rows(s: &State, item: &Item) -> Vec<Row> {
    let key = || item.key.clone();
    let read = item.unread;
    let marks = key();
    let mut out: Vec<Row> = vec![
        menus::Item::new(
            if read {
                "Mark as read"
            } else {
                "Mark as unread"
            },
            if read { Icon::MarkRead } else { Icon::Unread },
            move |s, _| mark(s, std::slice::from_ref(&marks), read),
        )
        .keys("U")
        .into(),
    ];
    if matches!(item.what, What::Reminder) || !item.has_message() {
        return out;
    }
    let (todo, saved) = (key(), item.message.as_ref().is_some_and(|m| m.saved));
    let label = if saved { "Remove to-do" } else { "Add to-do" };
    out.push(
        menus::Item::new(label, Icon::CheckCircle, move |s, tx| {
            run_key(s, &todo, "a", tx);
        })
        .keys("A")
        .into(),
    );
    out.push(Row::Line);
    out.push(menus::Item::more("Remind me about this", times::reminders).into());
    let root = item.message.as_ref().and_then(|message| message.thread_ts);
    let root = item.thread.or(root).unwrap_or(item.ts);
    let follows = {
        let store = s.store();
        let root = store.message(&item.channel, root).or(item.root.as_ref());
        root.is_some_and(|root| root.subscribed)
    };
    let channel = item.channel.clone();
    let label = if follows {
        "Turn off notifications for replies"
    } else {
        "Get notified about new replies"
    };
    out.push(
        menus::Item::plain(label, move |s, _| {
            let cmd = s.store_mut().follow(&channel, root, !follows);
            s.send(cmd);
        })
        .into(),
    );
    let link = item.message.clone();
    let channel = item.channel.clone();
    out.push(
        menus::Item::plain("Copy link", move |s, tx| {
            let link = menus::link(s, &channel, link.as_deref());
            menus::copy(s, link, "Link", tx);
        })
        .into(),
    );
    out.push(Row::Line);
    let at = item.at;
    out.push(
        menus::Item::new("Clear all before…", Icon::Eraser, move |s, _| {
            clear_before(s, at);
        })
        .into(),
    );
    out.push(Row::Line);
    let home = item.clone();
    out.push(
        menus::Item::new("Open in home", Icon::Home, move |s, tx| {
            s.open_tab(crate::state::Tab::Home, tx);
            super::open_item(s, &home, tx);
        })
        .into(),
    );
    let pane = match item.thread {
        Some(root) if root != item.ts || matches!(item.what, What::Thread { .. }) => Pane::Thread {
            channel: item.channel.clone(),
            root,
        },
        _ => Pane::Channel(item.channel.clone()),
    };
    out.push(menus::split_row(pane.clone(), true));
    out.push(menus::window_row(pane, Some(item.ts)));
    out
}

/// What the keys on a row do that its menu has too.
pub fn run_key(s: &mut State, key: &str, letter: &str, tx: &mut Tx) -> bool {
    let Some(item) = s.activity.item(key).cloned() else {
        return false;
    };
    if !item.has_message() {
        return false;
    }
    let (channel, ts) = (item.channel.clone(), item.ts);
    match letter {
        "a" => {
            let saved = item.message.as_ref().is_some_and(|message| message.saved);
            let cmd = s.store_mut().save_for_later(&channel, ts, !saved);
            s.send(cmd);
            s.toast(
                if saved {
                    "To-do removed"
                } else {
                    "To-do added"
                }
                .to_owned(),
                tx,
            );
        }
        "f" => composer::forward::open(s, &channel, ts, tx),
        "m" => {
            let remind = move |s: &mut State, at: i64, _: &mut Tx| {
                let cmd = s.store_mut().remind(&channel, ts, at);
                s.send(cmd);
            };
            times::ask(s, "Reminder", "Save", Rc::new(remind), tx);
        }
        _ => {
            s.menus.target = Some(Target::Message { channel, ts });
            let rows = times::reminders(s);
            let target = s.menus.target.take();
            menus::show(s, rows, [0.0; 2], tx);
            s.menus.target = target;
            menus::beside(s, format!("activity-row-{key}"), Side::Bottom, Align::End);
        }
    }
    true
}
