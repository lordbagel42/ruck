//! The rows of both pages, their buttons and their menus.

use std::rc::Rc;

use rune::{Align, Color, Cursor, El, PointerPress, ScrollSpec, Side, Tx, col, el, row, text};
use taut_slack::Ts;

use super::item::{Item, Kept, What};
use super::{Change, Of, ask, change, open_item, pane_of, part, press};
use crate::cards::Load;
use crate::icons::Icon;
use crate::menus::{self, Row};
use crate::messages::{self, body, when};
use crate::plugin_ui::{blur_of, blurred};
use crate::state::{Page, State, Tab};
use crate::ui::Look;
use crate::{header, lists, theme, times, ui};

/// The height of most rows, for the ones that are not on the screen.
const TALL: f32 = 66.0;

enum Line {
    /// The name of a part, and how many items it has.
    Heading(Kept, usize),
    Item(String),
    /// Ends what is in progress.
    Gap,
    /// The next page is on its way.
    More,
}

/// The to-dos, or why there are none.
pub fn list(s: &State) -> El {
    let ui = &s.later;
    let feed = &ui.feeds[Of::Todos as usize];
    let (open, done) = (part(s, Kept::Todo), part(s, Kept::Done));
    if open.is_empty() && done.is_empty() && (feed.load != Load::Done || !feed.busy) {
        return empty(s, &feed.load);
    }
    let all = feed.next.is_none();
    let counts = [&ui.counts.open, &ui.counts.done];
    let count = |here: usize, at: usize| if all { here } else { here.max(*counts[at]) };
    let keys = |items: &[&Item]| -> Vec<Line> {
        items.iter().map(|item| Line::Item(item.key())).collect()
    };
    let mut lines = Vec::with_capacity(open.len() + done.len() + 4);
    if !open.is_empty() {
        lines.push(Line::Heading(Kept::Todo, count(open.len(), 0)));
        if !ui.folded[0] {
            lines.extend(keys(&open));
        }
        lines.push(Line::Gap);
    }
    if !done.is_empty() {
        lines.push(Line::Heading(Kept::Done, count(done.len(), 1)));
        if !ui.folded[1] {
            lines.extend(keys(&done));
        }
    }
    if !all {
        lines.push(Line::More);
    }
    let list = scroller(lines, "To-dos", Of::Todos);
    // What is done stands on another ground, which goes on to the end of the page.
    if done.is_empty() {
        list
    } else {
        list.fill(theme::surface())
    }
}

/// What the user saved.
pub fn saved(s: &State) -> El {
    let feed = &s.later.feeds[Of::Saved as usize];
    let items = part(s, Kept::Saved);
    if items.is_empty() {
        return empty_saved(&feed.load);
    }
    let mut lines: Vec<Line> = items.iter().map(|item| Line::Item(item.key())).collect();
    if feed.next.is_some() {
        lines.push(Line::More);
    }
    scroller(lines, "Saved", Of::Saved)
}

fn scroller(lines: Vec<Line>, label: &'static str, of: Of) -> El {
    let lines: Rc<[Line]> = lines.into();
    let keys = lines.clone();
    let saved = of == Of::Saved;
    let name = |part: &str| format!("{}-{part}", if saved { "saved" } else { "todo" });
    col()
        .key(name("list"))
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            col()
                .key(name("rows"))
                .role("list")
                .label(label)
                .focus_group()
                .w_full()
                .pt(if saved { 28.0 } else { 0.0 })
                .growth(Default::default())
                .virtual_rows(
                    lines.len(),
                    TALL,
                    move |_: &State, at| match &keys[at] {
                        Line::Heading(kept, _) => format!("todo-part-{kept:?}").into(),
                        Line::Item(key) => format!("todo-{key}").into(),
                        Line::Gap => "todo-gap".into(),
                        Line::More => "todo-next".into(),
                    },
                    move |s: &State, at| match &lines[at] {
                        Line::Heading(kept, count) => heading(s, *kept, *count),
                        Line::Item(key) => s.later.item(key).map_or_else(el, |item| line(s, item)),
                        Line::Gap => el().w_full().h(32.0).fill(theme::bg()),
                        Line::More => row()
                            .w_full()
                            .h(64.0)
                            .center()
                            .child(ui::spinner(20.0, theme::muted()))
                            .on_visible(move |s: &mut State, on, _: &mut Tx| {
                                if on {
                                    ask(s, of, true);
                                }
                            }),
                    },
                ),
        )
}

fn heading(s: &State, kept: Kept, count: usize) -> El {
    let done = kept == Kept::Done;
    let (name, ink) = if done {
        ("Completed", theme::muted())
    } else {
        ("In progress", theme::text())
    };
    let folded = s.later.folded[usize::from(done)];
    let caret = if folded { Icon::Right } else { Icon::Down };
    let head = row()
        .key(format!("todo-fold-{name}"))
        .role("button")
        .label(format!("{name}, {count}"))
        .expanded(!folded)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .h(32.0)
        .pl(20.0)
        .center_y()
        .hover_fill(theme::hover())
        .child(caret.el(16.0, theme::faint()))
        .child(text(name).font(theme::CAPTION_BOLD).color(ink).ml(8.0))
        .child(
            text(count.to_string())
                .font(theme::CAPTION_BOLD)
                .color(theme::faint())
                .ml(8.0),
        )
        .on_press(move |s: &mut State| s.later.folded[usize::from(done)] ^= true);
    if done {
        col()
            .w_full()
            .pt(4.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
            .child(head)
    } else {
        col().w_full().fill(theme::bg()).child(head)
    }
}

/// What the page says without rows.
fn empty(s: &State, load: &Load) -> El {
    match load {
        Load::Never | Load::Now => return ui::loading("Loading").pt(28.0),
        Load::Failed(error) => {
            let again = ui::link("todo-again", "Try again").on_press(super::open);
            return words("This did not load", error, Some(again));
        }
        Load::Done => {}
    }
    if super::picked(s) > 0 {
        let clear = ui::small_button("todo-clear-filters", "Clear Filters", Look::Plain)
            .on_press(|s: &mut State| super::pick(s, Default::default()));
        let detail = "Your filters are hiding all your to-dos.";
        return words("Nothing to see here", detail, Some(clear));
    }
    let add = ui::small_button("todo-first", "Add To-do", Look::Plain)
        .on_press(|s: &mut State, tx: &mut Tx| super::note::start(s, tx));
    let mark = el()
        .size(80.0, 80.0)
        .center()
        .radius(40.0)
        .fill(theme::surface())
        .child(Icon::CheckCircle.el(40.0, theme::muted()));
    let detail = "Add a to-do from any message, or write your own.";
    let words = words("No to-dos yet", detail, Some(add));
    col()
        .w_full()
        .grow(1.0)
        .center()
        .child(mark)
        .child(words.grow(0.0).mt(16.0))
}

fn empty_saved(load: &Load) -> El {
    match load {
        Load::Never | Load::Now => ui::loading("Loading").pt(28.0),
        Load::Failed(error) => {
            let again = ui::link("saved-again", "Try again").on_press(super::open);
            words("This did not load", error, Some(again))
        }
        Load::Done => words(
            "No saved items",
            "Use the bookmark on a message or a file to keep it here.",
            None,
        ),
    }
}

fn words(title: &str, detail: &str, button: Option<El>) -> El {
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(24.0)
        .center()
        .child(
            text(title.to_owned())
                .font(theme::BODY_BOLD)
                .color(theme::text()),
        )
        .child(
            text(detail.to_owned())
                .font(theme::BODY)
                .color(theme::muted())
                .align(Align::Center)
                .max_w(400.0)
                .mt(4.0)
                .wrap(),
        )
        .children(button.map(|button| button.mt(16.0)))
}

/// The picture of who wrote it, or the icon of what it is.
fn face(s: &State, item: &Item) -> El {
    let user = |id: Option<&taut_slack::Id>| id.and_then(|id| s.store().user(id).cloned());
    match &item.what {
        What::Message(message) => {
            let message = message.as_deref();
            let own = message.and_then(|message| message.icon_url.as_deref());
            match own {
                Some(url) => ui::picture(&s.pictures, url, 36.0),
                None => {
                    let user = user(message.and_then(|message| message.user.as_ref()));
                    ui::avatar(&s.pictures, user.as_deref(), 36.0)
                }
            }
        }
        What::Note(_) => {
            let me = s.store().me.clone();
            ui::avatar(&s.pictures, user(Some(&me)).as_deref(), 36.0)
        }
        What::File(Some(file)) => messages::files::tile(file),
        What::File(None) => el().size(36.0, 36.0).radius(8.0).fill(theme::surface()),
        What::Record => el()
            .size(36.0, 36.0)
            .center()
            .radius(8.0)
            .fill(theme::list_plate())
            .child(Icon::CheckList.el(20.0, theme::white(1.0))),
    }
}

fn small(words: impl Into<String>, bold: bool) -> El {
    text(words.into())
        .font(if bold {
            theme::SMALL_BOLD
        } else {
            theme::SMALL
        })
        .color(theme::faint())
}

fn own_name(s: &State) -> String {
    let store = s.store();
    let me = store.me.clone();
    drop(store);
    format!("{} (you)", s.user_name(&me))
}

/// Who made it and where it is.
fn about(s: &State, item: &Item) -> El {
    let out = row().shrink().gap(4.0).center_y();
    let name = |name: String| small(name, true).shrink().truncate();
    match &item.what {
        What::Message(message) => {
            let who = message.as_ref().map(|message| ui::author(s, message));
            let direct = s.store().channel(&item.id).is_some_and(|one| one.is_dm());
            let out = out
                .child(name(who.unwrap_or_default()))
                .child(small("in", false));
            if direct {
                return out.child(small("direct message", false));
            }
            let place = row()
                .shrink()
                .gap(1.0)
                .center_y()
                .child(header::channel_icon(s, &item.id).el(12.0, theme::faint()))
                .child(small(s.channel_name(&item.id).to_string(), false).truncate());
            out.child(place)
        }
        What::Note(_) => out.child(name(own_name(s))),
        What::File(None) => out,
        What::File(Some(file)) => {
            let mine = file.user == s.store().me;
            let who = if mine {
                own_name(s)
            } else {
                s.user_name(&file.user).to_string()
            };
            let out = out.child(name(who));
            if file.pretty_type.is_empty() {
                return out;
            }
            out.child(Icon::File.el(12.0, theme::faint()))
                .child(small(file.pretty_type.clone(), false).truncate())
        }
        What::Record => out
            .child(small("Item in", false))
            .child(Icon::CheckList.el(12.0, theme::faint()))
            .child(small(lists::title(s, &item.id), false).truncate()),
    }
}

/// When it is due, or when the user made it.
fn date(item: &Item) -> El {
    let now = times::now();
    let due = item.reminds().filter(|_| item.kept == Kept::Todo);
    let quiet = |words: String| text(words).font(theme::CAPTION).color(theme::faint());
    match due {
        Some(due) if due <= now => text(format!("Overdue \u{2022} {} ago", when::span(now - due)))
            .font(theme::CAPTION)
            .color(theme::text())
            .h(18.3)
            .px(10.0)
            .align_y(Align::Center)
            .radius(16.0)
            .fill(theme::late()),
        Some(due) => quiet(format!("Due in {}", when::span(due - now))),
        None => quiet(when::month_day(item.reminds().unwrap_or(item.created))),
    }
}

/// What it says, on at most two lines.
pub fn said(s: &State, item: &Item, color: Color) -> El {
    let paint = body::Paint {
        color,
        jumbo: false,
        ..body::Paint::default()
    };
    let words = body::run(s, &item.words(s, 2), paint)
        .max_lines(2)
        .selectable(false)
        .inert();
    blurred(words, blur_of(s, &item.id).text)
}

fn line(s: &State, item: &Item) -> El {
    let ui = &s.later;
    let key = item.key();
    let is = |one: &Option<String>| one.as_ref() == Some(&key);
    let done = item.kept == Kept::Done;
    let menu = s.overlay.is_some() && menus::is_open(s, &more_key(&key));
    let hovered = is(&ui.hovered) && s.overlay.is_none() || menu;
    let beside = s.pane.is_some() || s.page != Page::Blank;
    let open = is(&ui.open) && s.tab == Tab::Later && beside;
    let (pressed, secondary) = (key.clone(), key.clone());
    let (hover, focus) = (key.clone(), key.clone());
    let out = row()
        .key(format!("todo-row-{key}"))
        .role("listitem")
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .px(24.0)
        .py(12.0)
        .gap(8.0)
        .items_start()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .on_press(move |s: &mut State, tx: &mut Tx| press(s, &pressed, tx))
        .on_secondary_press(move |s: &mut State, at: PointerPress, tx: &mut Tx| {
            open_menu(s, &secondary, Some([at.x, at.y]), tx);
        })
        .on_hover_change(move |s: &mut State, on, _: &mut Tx| {
            let now = &mut s.later.hovered;
            if on {
                *now = Some(hover.clone());
            } else if now.as_ref() == Some(&hover) {
                *now = None;
            }
        })
        .on_focus_within_change(move |s: &mut State, on, _: &mut Tx| {
            let now = &mut s.later.active;
            if on {
                *now = Some(focus.clone());
            } else if now.as_ref() == Some(&focus) {
                *now = None;
            }
        });
    let out = if let Some(gone) = item.gone_words() {
        out.child(
            el().size(36.0, 36.0)
                .center()
                .child(Icon::Trash.el(20.0, theme::muted())),
        )
        .child(
            text(gone)
                .font(theme::BODY)
                .color(theme::muted())
                .grow(1.0)
                .h(36.0)
                .align_y(Align::Center),
        )
    } else {
        let second = row()
            .w_full()
            .mt(2.0)
            .gap(8.0)
            .center_y()
            .child(blurred(about(s, item), blur_of(s, &item.id).name))
            .child(el().w(1.0).h(12.0).fill(theme::faint()))
            .child(date(item));
        out.child(face(s, item)).child(
            col()
                .grow(1.0)
                .shrink()
                .child(said(s, item, theme::text()))
                .child(second),
        )
    };
    let check = done.then(|| {
        el().h(40.8)
            .center()
            .child(Icon::CheckCircleFilled.el(20.0, theme::active()))
    });
    let out = out.children(check);
    let out = if open {
        out.fill(theme::mention_wash())
    } else if hovered {
        out.fill(theme::hover())
    } else {
        out
    };
    let out = out.children(
        (hovered || is(&ui.active)).then(|| tools(item).pin(None, Some(-16.0), Some(28.0), None)),
    );
    if done || item.kept == Kept::Saved {
        el().w_full().child(out)
    } else {
        el().w_full().fill(theme::bg()).child(out)
    }
}

fn more_key(key: &str) -> String {
    format!("todo-more-{key}")
}

/// The buttons over a row, which the card of a note has too.
pub fn tools(item: &Item) -> El {
    let key = item.key();
    let tool = |part: &str, label: &str, icon: Icon| {
        ui::plain_button(format!("todo-{part}-{key}"), label)
            .size(32.0, 32.0)
            .radius(8.0)
            .hover_fill(theme::hover())
            .child(icon.el(18.0, theme::time()))
    };
    let act = |button: El, wanted: Change| {
        let key = key.clone();
        button.on_press(move |s: &mut State, tx: &mut Tx| change(s, &key, wanted, tx))
    };
    let bar = row()
        .role("toolbar")
        .label("Actions")
        .h(36.0)
        .padding(2.0)
        .gap(2.0)
        .center_y()
        .radius(12.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .shadow(1.0, 2.0, theme::shadow())
        .cursor(Cursor::Default)
        // A press between the buttons is not one on the row.
        .on_press(|_: &mut State| {});
    let bar = match item.kept {
        Kept::Todo => {
            let check = ui::plain_button(format!("todo-check-{key}"), "Mark complete")
                .size(24.0, 24.0)
                .ml(3.0)
                .mr(4.0)
                .radius(12.0)
                .fill(theme::green())
                .hover_brightness(1.1)
                .child(Icon::Check.el(14.0, theme::on_color()));
            let label = if item.reminds().is_some() {
                "Edit reminder"
            } else {
                "Add reminder"
            };
            let remind = key.clone();
            let clock =
                tool("clock", label, Icon::Clock).on_press(move |s: &mut State, tx: &mut Tx| {
                    let rows = reminders(s, &remind);
                    menus::show(s, rows, [0.0; 2], tx);
                    let button = format!("todo-clock-{remind}");
                    menus::beside(s, button, Side::Bottom, Align::Start);
                    s.later.hovered = Some(remind.clone());
                });
            bar.child(act(check, Change::Complete)).child(clock)
        }
        Kept::Done => bar.child(act(
            tool("check", "Mark incomplete", Icon::CheckCircle),
            Change::Reopen,
        )),
        Kept::Saved => bar,
    };
    let more = key.clone();
    bar.child(act(tool("clear", "Clear", Icon::Eraser), Change::Clear))
        .child(
            tool("more", "More actions", Icon::More)
                .on_press(move |s: &mut State, tx: &mut Tx| open_menu(s, &more, None, tx)),
        )
}

/// Opens the menu of an item at a point, or under its button.
fn open_menu(s: &mut State, key: &str, at: Option<[f32; 2]>, tx: &mut Tx) {
    let Some(item) = s.later.item(key).cloned() else {
        return;
    };
    let rows = rows(s, &item);
    menus::show(s, rows, at.unwrap_or_default(), tx);
    menus::width(s, 240.0);
    if at.is_none() {
        menus::beside(s, more_key(key), Side::Bottom, Align::End);
    }
}

fn rows(s: &State, item: &Item) -> Vec<Row> {
    let act = |label: &str, icon: Icon, wanted: Change| {
        let key = item.key();
        menus::Item::new(label, icon, move |s, tx| change(s, &key, wanted, tx))
    };
    let mut out: Vec<Row> = Vec::new();
    match item.kept {
        Kept::Done => out.push(act("Mark incomplete", Icon::CheckCircle, Change::Reopen).into()),
        Kept::Saved => out.push(act("Move to to-dos", Icon::AddTodo, Change::ToTodos).into()),
        Kept::Todo => {
            out.push(act("Mark complete", Icon::Check, Change::Complete).into());
            if matches!(item.what, What::Note(_)) {
                let key = item.key();
                let edit = move |s: &mut State, tx: &mut Tx| super::note::edit(s, &key, tx);
                out.push(menus::Item::new("Edit to-do", Icon::Edit, edit).into());
            }
            let label = if item.reminds().is_some() {
                "Edit reminder"
            } else {
                "Add reminder"
            };
            let key = item.key();
            let more = menus::Item::more(label, move |s| reminders(s, &key));
            out.push(more.icon(Icon::Clock).into());
        }
    }
    if item.kept != Kept::Saved {
        out.push(act("Move to saved", Icon::Bookmark, Change::ToSaved).into());
    }
    if item.kept != Kept::Done && !item.gone {
        let home = matches!(item.what, What::Message(_)).then(|| {
            let home = item.clone();
            let open = move |s: &mut State, tx: &mut Tx| {
                s.open_tab(Tab::Home, tx);
                open_item(s, &home, tx);
            };
            menus::Item::new("Open in Home", Icon::Home, open).into()
        });
        let apart = pane_of(item).filter(|_| s.can_part());
        if home.is_some() || apart.is_some() {
            out.push(Row::Line);
        }
        out.extend(home);
        if let Some((pane, at)) = apart {
            out.push(menus::split_row(pane.clone(), false));
            let window = menus::window_row(pane, at);
            out.push(match window {
                Row::Item(item) => Row::Item(menus::Item { keys: None, ..item }),
                other => other,
            });
        }
    }
    out.push(Row::Line);
    out.push(act("Clear", Icon::Eraser, Change::Clear).danger().into());
    out
}

/// The times to remind the user at. A reminder that is there moves.
fn reminders(s: &State, key: &str) -> Vec<Row> {
    let has = s
        .later
        .item(key)
        .is_some_and(|item| item.reminds().is_some());
    let set = |key: &str| {
        let key = key.to_owned();
        move |s: &mut State, at: i64, tx: &mut Tx| change(s, &key, Change::Remind(Some(at)), tx)
    };
    let mut out = Vec::new();
    if has {
        out.push(Row::Heading("Snooze…".into()));
    }
    out.extend(times::reminder_rows(s, !has, Rc::new(set(key))));
    if has {
        let key = key.to_owned();
        out.push(Row::Line);
        let clear = move |s: &mut State, tx: &mut Tx| change(s, &key, Change::Remind(None), tx);
        out.push(menus::Item::plain("Clear reminder", clear).into());
    }
    out
}

// ---- the preview beside the rail ----

/// The newest to-dos, as cards.
pub fn cards(s: &State) -> El {
    let mut items = part(s, Kept::Todo);
    if items.is_empty() {
        return empty(s, &s.later.feeds[Of::Todos as usize].load);
    }
    items.sort_by_key(|item| -item.created);
    ui::scroller("todo-cards")
        .grow(1.0)
        .children(items.into_iter().map(|item| card(s, item)))
}

fn card(s: &State, item: &Item) -> El {
    let key = item.key();
    let quiet = |words: &str| {
        text(words.to_owned())
            .font(theme::CAPTION)
            .color(theme::time())
    };
    let place = match &item.what {
        What::Note(_) => quiet("To-do"),
        What::Record => quiet("List item"),
        What::File(_) => quiet("File"),
        What::Message(_) => row()
            .shrink()
            .gap(2.0)
            .center_y()
            .child(header::channel_icon(s, &item.id).el(13.0, theme::time()))
            .child(quiet(&s.channel_name(&item.id)).truncate()),
    };
    let due = item.reminds().map(|_| {
        let dot = if item.is_late() { "" } else { "\u{2022}" };
        row()
            .gap(8.0)
            .center_y()
            .child(date(item))
            .child(quiet(dot))
    });
    let name = match &item.what {
        What::Message(Some(message)) => ui::author(s, message),
        What::Message(None) => String::new(),
        What::Note(_) => {
            let me = s.store().me.clone();
            s.user_name(&me).to_string()
        }
        What::Record => lists::title(s, &item.id),
        What::File(file) => file
            .as_ref()
            .map_or_else(String::new, |file| s.user_name(&file.user).to_string()),
    };
    let words = match item.gone_words() {
        Some(gone) => text(gone).font(theme::BODY).color(theme::muted()),
        None => said(s, item, theme::muted()),
    };
    col()
        .key(format!("todo-card-{key}"))
        .role("link")
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .padding(12.0)
        .gap(8.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .hover_fill(theme::hover())
        .child(
            row()
                .w_full()
                .gap(4.0)
                .center_y()
                .children(due)
                .child(place),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .items_start()
                .child(face(s, item))
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .child(
                            text(name)
                                .font(theme::BODY_BOLD)
                                .color(theme::text())
                                .shrink()
                                .truncate(),
                        )
                        .child(words),
                ),
        )
        .on_press(move |s: &mut State, tx: &mut Tx| {
            s.open_tab(Tab::Later, tx);
            press(s, &key, tx);
        })
}

/// "Yesterday at 11:12 PM", for the card of a note.
pub fn made(s: &State, item: &Item) -> String {
    let hours_24 = s.store().prefs.hours_24;
    when::short(item.created.max(Ts::default().secs()), hours_24)
}
