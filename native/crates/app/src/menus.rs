//! Menus for messages, people and conversations. Other views show their own with [`show`].

use std::rc::Rc;

use rune::{Align, Cx, El, Key, KeyEvent, ScrollSpec, Side, Tx, col, el, row, text};
use taut_plugins::{self as plugins, Place};
use taut_slack::engine::Cmd;
use taut_slack::model::{Channel, Delivery, Message};
use taut_slack::{Id, Ts};

use crate::icons::Icon;
use crate::overlay::{self, Confirm, Overlay, Run};
use crate::state::State;
use crate::{
    composer, details, emoji_picker, header, messages, search, sections, switcher, theme, ui,
};

/// What the open menu acts on.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Message { channel: Id, ts: Ts },
    User(Id),
    Channel(Id),
}

/// One line of a menu.
pub enum Row {
    Item(Item),
    Line,
    /// A quiet line that names what follows.
    Heading(String),
}

/// Makes the lines of a menu that opens beside its item.
pub type More = Rc<dyn Fn(&State) -> Vec<Row>>;

pub struct Item {
    pub label: String,
    pub icon: Option<Icon>,
    pub danger: bool,
    /// Shows a check mark.
    pub active: bool,
    /// A second line that explains it.
    pub detail: Option<String>,
    /// The shortcut that does the same.
    pub keys: Option<String>,
    pub more: Option<More>,
    pub run: Run,
}

impl Item {
    pub fn new(
        label: impl Into<String>,
        icon: Icon,
        run: impl Fn(&mut State, &mut Tx) + 'static,
    ) -> Self {
        Self {
            label: label.into(),
            icon: Some(icon),
            danger: false,
            active: false,
            detail: None,
            keys: None,
            more: None,
            run: Rc::new(run),
        }
    }

    /// An item without an icon, for a list of choices.
    pub fn plain(label: impl Into<String>, run: impl Fn(&mut State, &mut Tx) + 'static) -> Self {
        Self {
            icon: None,
            ..Self::new(label, Icon::Check, run)
        }
    }

    /// An item that opens a second menu.
    pub fn more(label: impl Into<String>, rows: impl Fn(&State) -> Vec<Row> + 'static) -> Self {
        Self {
            more: Some(Rc::new(rows)),
            ..Self::plain(label, |_, _| {})
        }
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn checked(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn keys(mut self, keys: impl Into<String>) -> Self {
        self.keys = Some(keys.into());
        self
    }

    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}

impl From<Item> for Row {
    fn from(item: Item) -> Self {
        Self::Item(item)
    }
}

#[derive(Default)]
pub struct Ui {
    pub target: Option<Target>,
    /// Where the menu opens, in window points.
    pub at: [f32; 2],
    /// The button that opened it, where there is one.
    anchor: Option<(String, Side, Align)>,
    rows: Vec<Row>,
    /// The row that Enter runs.
    active: Option<usize>,
    /// What the user typed to find an item, and when.
    typed: (String, f64),
    sub: Option<Sub>,
    width: f32,
}

/// The menu beside the row `of`.
struct Sub {
    of: usize,
    rows: Vec<Row>,
    active: Option<usize>,
}

/// Opens the menu of a message, person or conversation. `at` is in window points.
pub fn open(s: &mut State, target: Target, at: [f32; 2], tx: &mut Tx) {
    let rows = match &target {
        Target::Message { channel, ts } => message(s, channel, *ts),
        Target::User(user) => person(s, user),
        Target::Channel(channel) => conversation(s, channel),
    };
    show(s, rows, at, tx);
    s.menus.target = Some(target);
}

/// Opens a menu with these rows.
pub fn show(s: &mut State, rows: Vec<Row>, at: [f32; 2], tx: &mut Tx) {
    if rows.is_empty() {
        return;
    }
    tx.instant();
    s.menus = Ui {
        target: None,
        at,
        anchor: None,
        rows,
        active: None,
        typed: Default::default(),
        sub: None,
        width: 300.0,
    };
    overlay::push(s, Overlay::Menu);
}

/// Puts the menu that just opened beside the button with this key.
pub fn beside(s: &mut State, key: impl Into<String>, side: Side, align: Align) {
    s.menus.anchor = Some((key.into(), side, align));
}

/// Sets the width of the menu that just opened.
pub fn width(s: &mut State, width: f32) {
    s.menus.width = width;
}

fn run(s: &mut State, (sub, at): (bool, usize), tx: &mut Tx) {
    let rows = match &s.menus.sub {
        Some(sub_menu) if sub => &sub_menu.rows,
        _ => &s.menus.rows,
    };
    let Some(Row::Item(item)) = rows.get(at) else {
        return;
    };
    if item.more.is_some() {
        point(s, (sub, at));
        return;
    }
    let run = item.run.clone();
    overlay::close(s, tx);
    run(s, tx);
}

/// Makes a row the current one, and opens the menu it has.
fn point(s: &mut State, (sub, at): (bool, usize)) {
    if sub {
        if let Some(sub) = &mut s.menus.sub {
            sub.active = Some(at);
        }
        return;
    }
    s.menus.active = Some(at);
    if s.menus.sub.as_ref().is_some_and(|sub| sub.of == at) {
        return;
    }
    let more = match s.menus.rows.get(at) {
        Some(Row::Item(item)) => item.more.clone(),
        _ => None,
    };
    s.menus.sub = more.map(|more| Sub {
        of: at,
        rows: more(s),
        active: None,
    });
}

/// The next item in a direction, past lines and around the ends.
fn step(rows: &[Row], from: Option<usize>, back: bool) -> Option<usize> {
    let count = rows.len();
    let mut at = from.unwrap_or(if back { 0 } else { count - 1 });
    for _ in 0..count {
        at = if back {
            (at + count - 1) % count
        } else {
            (at + 1) % count
        };
        if matches!(rows[at], Row::Item(_)) {
            return Some(at);
        }
    }
    from
}

fn on_key(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let ui = &mut s.menus;
    let inside = ui.sub.as_ref().is_some_and(|sub| sub.active.is_some());
    let (rows, active) = match &mut ui.sub {
        Some(sub) if inside => (&sub.rows, &mut sub.active),
        _ => (&ui.rows, &mut ui.active),
    };
    match &event.key {
        Key::Down => *active = step(rows, *active, false),
        Key::Up => *active = step(rows, *active, true),
        Key::Home => *active = step(rows, None, false),
        Key::End => *active = step(rows, None, true),
        Key::Right if !inside => {
            if let Some(at) = *active {
                point(s, (false, at));
                if let Some(sub) = &mut s.menus.sub {
                    sub.active = step(&sub.rows, None, false);
                }
            }
        }
        Key::Left => {
            ui.sub = None;
        }
        Key::Enter => {
            if let Some(at) = *active {
                run(s, (inside, at), tx);
            }
        }
        Key::Text(typed) if typed == " " && ui.typed.0.is_empty() => {
            if let Some(at) = *active {
                run(s, (inside, at), tx);
            }
        }
        Key::Text(typed) if !event.mods.cmd && !event.mods.alt => {
            let now = tx.clock();
            if now - ui.typed.1 > 0.8 {
                ui.typed.0.clear();
            }
            ui.typed.0.push_str(&typed.to_lowercase());
            ui.typed.1 = now;
            let found = rows.iter().position(|row| {
                matches!(row, Row::Item(item) if item.label.to_lowercase().starts_with(&ui.typed.0))
            });
            *active = found.or(*active);
        }
        Key::Tab => {}
        _ => return false,
    }
    if !inside
        && s.menus
            .sub
            .as_ref()
            .is_some_and(|sub| Some(sub.of) != s.menus.active)
    {
        s.menus.sub = None;
    }
    if let Some(at) = s.menus.active {
        tx.scroll_into_view(format!("menu-{at}"));
    }
    true
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let ui = &s.menus;
    let active = ui.active.map(|at| format!("menu-{at}"));
    let rows = lines(&ui.rows, false, ui.active);
    let sub = ui.sub.as_ref().map(|sub| {
        ui::surface(col())
            .key("submenu")
            .role("menu")
            .label("More")
            .anchored_fit(format!("menu-{}", sub.of), Side::Right, Align::Start, 0.0)
            .w(280.0)
            .py(12.0)
            .min_h(0.0)
            .child(ui::scroller("submenu-list").children(lines(&sub.rows, true, sub.active)))
    });
    let menu = ui::surface(col()).key("menu").role("menu").label("Actions");
    let menu = match &ui.anchor {
        Some((key, side, align)) => menu
            .anchored_fit(key.clone(), *side, *align, 4.0)
            .focus_return(key.clone()),
        None => menu.anchored_rect_fit(
            [ui.at[0], ui.at[1], 1.0, 1.0],
            Side::Bottom,
            Align::Start,
            2.0,
        ),
    };
    menu.modal_tx(true, overlay::close)
        .w(ui.width)
        .py(12.0)
        .min_h(0.0)
        .children(sub)
        .child(
            col()
                .key("menu-list")
                .w_full()
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .focusable(true)
                .autofocus()
                .no_focus_ring()
                .active_descendant(active.unwrap_or_default())
                .on_key(on_key)
                .children(rows),
        )
}

fn lines(rows: &[Row], sub: bool, active: Option<usize>) -> Vec<El> {
    let name = if sub { "submenu" } else { "menu" };
    let line = |(at, line): (usize, &Row)| match line {
        Row::Line => el()
            .key(format!("{name}-{at}"))
            .w_full()
            .py(8.0)
            .child(el().w_full().h(1.0).fill(theme::border())),
        Row::Heading(label) => row()
            .key(format!("{name}-{at}"))
            .w_full()
            .h(26.0)
            .px(24.0)
            .center_y()
            .child(
                text(label.clone())
                    .font(theme::LABEL)
                    .color(theme::muted())
                    .shrink()
                    .truncate(),
            ),
        Row::Item(item) => entry(item, name, (sub, at), active == Some(at)),
    };
    rows.iter().enumerate().map(line).collect()
}

fn entry(item: &Item, name: &str, at: (bool, usize), active: bool) -> El {
    let (color, faint) = match (active, item.danger) {
        (true, _) => (theme::on_color(), theme::on_color()),
        (false, true) => (theme::danger(), theme::danger()),
        (false, false) => (theme::text(), theme::muted()),
    };
    let mut line = row()
        .key(format!("{name}-{}", at.1))
        .role("menuitem")
        .label(item.label.clone())
        .w_full()
        .min_h(28.0)
        .px(24.0)
        .gap(10.0)
        .center_y()
        .on_hover(move |s: &mut State| point(s, at))
        .on_press(move |s: &mut State, tx: &mut Tx| run(s, at, tx));
    if active {
        line = line.fill(if item.danger {
            theme::red()
        } else {
            theme::accent()
        });
    }
    let quiet = |label: String| text(label).font(theme::LABEL).color(faint);
    line = line
        .children(item.icon.map(|icon| icon.el(18.0, faint)))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .py(if item.detail.is_some() { 3.0 } else { 0.0 })
                .child(
                    text(item.label.clone())
                        .font(theme::BODY)
                        .color(color)
                        .shrink()
                        .truncate(),
                )
                .children(item.detail.clone().map(|detail| quiet(detail).wrap())),
        )
        .children(item.keys.clone().map(quiet));
    if item.active {
        line = line.child(Icon::Check.el(16.0, faint));
    }
    if item.more.is_some() {
        line = line.child(Icon::Right.el(16.0, faint));
    }
    line
}

/// Adds the entries that plugins have for this place.
fn plugin_rows<T: Clone + 'static>(
    s: &State,
    rows: &mut Vec<Row>,
    place: Place,
    data: &T,
    target: fn(&T) -> plugins::Target<'_>,
) {
    let entries = s.plugins.entries(place, target(data));
    if entries.is_empty() {
        return;
    }
    rows.push(Row::Line);
    for entry in entries {
        let data = data.clone();
        let icon = entry.icon.as_deref().and_then(Icon::named);
        rows.push(Row::Item(Item {
            label: entry.label.clone(),
            icon: Some(icon.unwrap_or(Icon::Plus)),
            danger: false,
            active: entry.active,
            detail: None,
            keys: None,
            more: None,
            run: Rc::new(move |s, tx| {
                s.plugins.run(&entry.plugin, &entry.item, target(&data), tx);
            }),
        }));
    }
}

pub fn copy(s: &mut State, text: impl Into<String>, what: &str, tx: &mut Tx) {
    tx.copy(text);
    s.toast(format!("Copied {what}"), tx);
}

/// The address of a conversation or message, which Slack's own clients open.
pub fn link(s: &State, channel: &Id, message: Option<&Message>) -> String {
    let base = s
        .engine
        .as_ref()
        .map_or("", |engine| engine.client().session().base_url.as_str());
    let mut link = format!("{base}/archives/{channel}");
    if let Some(message) = message {
        link.push_str(&format!("/p{:016}", message.ts.0));
        if let Some(root) = message.thread_ts.filter(|_| message.is_reply()) {
            link.push_str(&format!("?thread_ts={root}&cid={channel}"));
        }
    }
    link
}

fn message(s: &State, channel: &Id, ts: Ts) -> Vec<Row> {
    let Some(message) = s.store().message(channel, ts).cloned() else {
        return Vec::new();
    };
    let id = channel.clone();
    let mine = message.user.as_ref() == Some(&s.store().me);
    if message.delivery != Delivery::Sent {
        if message.delivery == Delivery::Sending {
            return Vec::new();
        }
        let again = id.clone();
        return vec![
            Item::new("Try again", Icon::Retry, move |s, _| {
                let cmd = s.store_mut().retry(&again, ts);
                s.send(cmd);
            })
            .into(),
            Item::new("Discard message", Icon::Trash, move |s, _| {
                s.store_mut().discard(&id, ts);
            })
            .danger()
            .into(),
        ];
    }
    let mut rows = Vec::new();
    let writable = !message.is_deleted() && !message.ephemeral;
    if writable {
        let at = id.clone();
        rows.push(
            Item::new("Add reaction…", Icon::Smile, move |s, tx| {
                let target = emoji_picker::Target::Reaction {
                    channel: at.clone(),
                    ts,
                };
                emoji_picker::open(s, target, "", tx);
            })
            .into(),
        );
        let (at, root) = (id.clone(), message.thread_ts.unwrap_or(ts));
        rows.push(
            Item::new("Reply in thread", Icon::Thread, move |s, tx| {
                s.open_thread(&at, root, tx);
                let spot = composer::Spot::new(&at, Some(root));
                tx.focus_when_shown(composer::key(&spot), false);
            })
            .into(),
        );
        rows.push(Row::Line);
    }
    let (at, unread) = (id.clone(), message.clone());
    rows.push(
        Item::new("Mark unread", Icon::Unread, move |s, _| {
            let root = unread.thread_ts.filter(|_| unread.is_reply());
            let cmd = match root {
                Some(root) => s.store_mut().mark_thread_unread(&at, root, ts),
                None => s.store_mut().mark_unread(&at, ts),
            };
            s.send(cmd);
        })
        .into(),
    );
    let (at, linked) = (id.clone(), message.clone());
    rows.push(
        Item::new("Copy link", Icon::Link, move |s, tx| {
            let link = link(s, &at, Some(&linked));
            copy(s, link, "the link", tx);
        })
        .into(),
    );
    let copied = message.clone();
    rows.push(
        Item::new("Copy text", Icon::Copy, move |s, tx| {
            let text = messages::body::plain(s, &copied.body);
            copy(s, text, "the text", tx);
        })
        .into(),
    );
    plugin_rows(
        s,
        &mut rows,
        Place::MessageAction,
        &(id.clone(), message.clone()),
        |(channel, message)| plugins::Target::Message(channel, message),
    );
    rows.push(Row::Line);
    let (at, opened) = (id.clone(), message.clone());
    rows.push(
        Item::new("Open in Slack", Icon::External, move |s, tx| {
            let link = link(s, &at, Some(&opened));
            s.open_url(&link, tx);
        })
        .into(),
    );
    let me = s.store().me.clone();
    let admin = s.store().user(&me).is_some_and(|me| me.is_admin);
    if writable && (mine || admin) && !message.is_system() {
        rows.push(Row::Line);
        if mine {
            let at = id.clone();
            rows.push(
                Item::new("Edit message", Icon::Edit, move |s, tx| {
                    composer::edit(s, &at, ts, tx);
                })
                .into(),
            );
        }
        rows.push(
            Item::new("Delete message…", Icon::Trash, move |s, _| {
                confirm_delete(s, &id, ts);
            })
            .danger()
            .into(),
        );
    }
    rows
}

/// Asks, then deletes a message.
pub fn confirm_delete(s: &mut State, channel: &Id, ts: Ts) {
    let channel = channel.clone();
    overlay::confirm(
        s,
        Confirm {
            title: "Delete message".into(),
            text: "Are you sure you want to delete this message? This cannot be undone.".into(),
            ok: "Delete".into(),
            danger: true,
            run: Rc::new(move |s, _| {
                s.send(Cmd::Delete {
                    channel: channel.clone(),
                    ts,
                });
            }),
        },
    );
}

fn person(s: &State, id: &Id) -> Vec<Row> {
    let Some(user) = s.store().user(id).cloned() else {
        return Vec::new();
    };
    let (dm, profile, copied) = (id.clone(), id.clone(), id.clone());
    let mut rows: Vec<Row> = vec![
        Item::new("Message", Icon::Thread, move |s, _| {
            s.send(Cmd::OpenDm(vec![dm.clone()]));
        })
        .into(),
        Item::new("View profile", Icon::Person, move |s, tx| {
            s.open_profile(&profile, tx);
        })
        .into(),
        Row::Line,
        Item::new("Copy member ID", Icon::Copy, move |s, tx| {
            copy(s, copied.as_str(), "the member ID", tx);
        })
        .into(),
    ];
    plugin_rows(s, &mut rows, Place::MemberMenu, &user, |user| {
        plugins::Target::User(user)
    });
    rows.push(Row::Line);
    let id = id.clone();
    rows.push(
        Item::new("Open in Slack", Icon::External, move |s, tx| {
            let base = s
                .engine
                .as_ref()
                .map(|engine| engine.client().session().base_url.clone());
            s.open_url(&format!("{}/team/{id}", base.unwrap_or_default()), tx);
        })
        .into(),
    );
    rows
}

fn conversation(s: &State, id: &Id) -> Vec<Row> {
    let Some(channel) = s.store().channel(id).cloned() else {
        return Vec::new();
    };
    let direct = channel.is_dm();
    let word = if direct { "conversation" } else { "channel" };
    let mut rows: Vec<Row> = Vec::new();
    let opened = id.clone();
    rows.push(match channel.user.clone() {
        Some(user) => Item::plain("View profile", move |s, tx| s.open_profile(&user, tx)).into(),
        None => Item::plain(format!("View {word} details"), move |s, tx| {
            details::open(s, &opened, details::Tab::About, tx);
        })
        .into(),
    });
    let here = id.clone();
    rows.push(
        Item::plain(format!("Search in {word}"), move |s, tx| {
            let query = search::scope(s, &here);
            switcher::open_search(s, &query, tx);
        })
        .into(),
    );
    let (copied, name) = (id.clone(), channel.name.clone());
    rows.push(
        Item::more("Copy", move |_| {
            let (id, name) = (copied.clone(), name.clone());
            let mut rows = vec![
                Item::plain("Copy link", move |s, tx| {
                    let link = link(s, &id, None);
                    copy(s, link, "the link", tx);
                })
                .into(),
            ];
            if !direct {
                rows.insert(
                    0,
                    Item::plain("Copy name", move |s, tx| {
                        copy(s, format!("#{name}"), "the name", tx);
                    })
                    .into(),
                );
            }
            rows
        })
        .into(),
    );
    if channel.is_member {
        rows.push(Row::Line);
        if s.store().is_unread(&channel) {
            let id = id.clone();
            rows.push(
                Item::plain("Mark as read", move |s, _| {
                    let cmd = s.store_mut().mark_channel_read(&id);
                    s.send(cmd);
                })
                .into(),
            );
        }
        let id_ = id.clone();
        rows.push(Item::more("Edit notifications", move |s| header::notify_rows(s, &id_)).into());
        rows.push(Row::Line);
        let id_ = id.clone();
        rows.push(Item::more(format!("Move {word}"), move |s| sections::targets(s, &id_)).into());
    }
    plugin_rows(s, &mut rows, Place::ChannelMenu, &channel, |channel| {
        plugins::Target::Channel(channel)
    });
    rows.push(Row::Line);
    let opened = id.clone();
    rows.push(
        Item::plain("Open in Slack", move |s, tx| {
            let link = link(s, &opened, None);
            s.open_url(&link, tx);
        })
        .icon(Icon::External)
        .into(),
    );
    if direct {
        let id = id.clone();
        rows.push(
            Item::plain("Close conversation", move |s, _| {
                s.send(Cmd::Leave(id.clone()))
            })
            .into(),
        );
    } else if channel.is_member {
        rows.push(Row::Line);
        rows.push(
            Item::plain("Leave channel", move |s, _| leave(s, &channel))
                .danger()
                .into(),
        );
    }
    rows
}

/// Leaves a public channel at once. A private one asks first, because only an invitation opens it
/// again.
pub fn leave(s: &mut State, channel: &Channel) {
    let id = channel.id.clone();
    if channel.kind == taut_slack::model::ChannelKind::Public {
        return s.send(Cmd::Leave(id));
    }
    overlay::confirm(
        s,
        Confirm {
            title: format!("Leave #{}?", channel.name),
            text: "This channel is private. To join it again, someone must invite you.".into(),
            ok: "Leave channel".into(),
            danger: true,
            run: Rc::new(move |s, _| s.send(Cmd::Leave(id.clone()))),
        },
    );
}
