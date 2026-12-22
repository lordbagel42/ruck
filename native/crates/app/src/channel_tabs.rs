//! The tabs under a conversation's name: its messages, files, pins and links.

use rune::{Align, Cursor, Cx, El, Side, TextEdit, Tx, col, el, row, text};
use rustc_hash::FxHashMap;
use serde::Deserialize;
use taut_slack::Id;
use taut_slack::engine::Cmd;
use taut_slack::model::Channel;

use crate::icons::Icon;
use crate::menus::{self, Item};
use crate::messages::body;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::ui::{self, Look};
use crate::{canvas, cards, lists, theme};

#[derive(Default)]
pub struct Ui {
    channel: Id,
    /// The tab that each conversation was left on. The ones that are not here show messages.
    open: FxHashMap<Id, Tab>,
    links: Vec<Link>,
    pins: cards::List,
    files: crate::files::List,
    title: TextEdit,
    address: TextEdit,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Messages,
    Files,
    Pins,
    Canvas(Id),
    List(Id),
}

/// A link that the members keep on the channel.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Link {
    id: String,
    title: String,
    link: String,
    emoji: Option<String>,
}

impl Link {
    fn mark(&self, s: &State) -> El {
        match self.emoji.as_deref().filter(|emoji| !emoji.is_empty()) {
            Some(emoji) => body::emoji(s, emoji, 16.0),
            None => Icon::Link.el(16.0, theme::muted()),
        }
    }
}

impl Ui {
    /// Shows the messages of a conversation again.
    pub fn leave(&mut self, channel: &Id) {
        self.open.remove(channel);
    }
}

/// Loads the links of the conversation that just opened.
pub fn opened(s: &mut State, channel: &Id, tx: &mut Tx) {
    if s.tabs.channel != *channel {
        s.tabs = Ui {
            channel: channel.clone(),
            open: std::mem::take(&mut s.tabs.open),
            ..Ui::default()
        };
        load(s);
    }
    let tab = here(s, channel);
    if tab != Tab::Messages {
        show(s, tab, tx);
    }
}

pub fn here(s: &State, channel: &Id) -> Tab {
    s.tabs.open.get(channel).cloned().unwrap_or_default()
}

fn load(s: &mut State) {
    let channel = s.tabs.channel.clone();
    let params = vec![("channel_id", channel.to_string())];
    s.ask("bookmarks.list", params, move |s, result, _| {
        // A conversation without links is the usual case, so a failure stays quiet.
        if let (Ok(found), true) = (result, s.tabs.channel == channel) {
            s.tabs.links = serde_json::from_value(found["bookmarks"].clone()).unwrap_or_default();
        }
    });
}

pub fn show(s: &mut State, tab: Tab, tx: &mut Tx) {
    tx.instant();
    let channel = s.tabs.channel.clone();
    s.tabs.open.insert(channel.clone(), tab.clone());
    match tab {
        Tab::Messages => {}
        Tab::List(id) => lists::load(s, &id),
        Tab::Canvas(id) => canvas::load(s, &id),
        Tab::Files => {
            let params = vec![("channel", channel.to_string()), ("count", "60".into())];
            s.tabs.files = crate::files::List::loading();
            s.ask("files.list", params, move |s, result, _| {
                if s.tabs.channel == channel {
                    s.tabs.files.land(result);
                }
            });
        }
        Tab::Pins => {
            let params = vec![("channel", channel.to_string())];
            s.tabs.pins = cards::List::loading();
            s.ask("pins.list", params, move |s, result, _| {
                if s.tabs.channel == channel {
                    let result = result.map(|found| cards::pinned(&channel, &found));
                    s.tabs.pins.land(result);
                }
            });
        }
    }
}

/// The tabs that the members keep on a channel, without its messages.
fn known(channel: &Channel) -> Vec<(Tab, String, Icon)> {
    let mut out: Vec<(Tab, String, Icon)> = Vec::new();
    for known in &channel.tabs {
        let (kind, name, icon) = match (known.kind.as_str(), &known.file) {
            ("canvas" | "channel_canvas", Some(id)) => {
                (Tab::Canvas(id.clone()), "Canvas", Icon::Canvas)
            }
            ("list", Some(id)) => (Tab::List(id.clone()), "List", Icon::CheckList),
            ("files", _) => (Tab::Files, "Files", Icon::Files),
            ("pins", _) => (Tab::Pins, "Pins", Icon::Pin),
            _ => continue,
        };
        let label = if known.label.is_empty() {
            name
        } else {
            &known.label
        };
        out.push((kind, label.to_owned(), icon));
    }
    if let Some(id) = &channel.canvas {
        let own = Tab::Canvas(id.clone());
        if !out.iter().any(|(kind, ..)| *kind == own) {
            out.push((own, "Canvas".into(), Icon::Canvas));
        }
    }
    out
}

/// The tabs as a list, for the window with the channel's details.
pub fn list(s: &State, channel: &Channel) -> Vec<El> {
    let line = |mark: El, label: String| {
        row()
            .w_full()
            .h(48.0)
            .px(20.0)
            .gap(12.0)
            .center_y()
            .child(mark)
            .child(
                text(label)
                    .font(theme::BODY)
                    .color(theme::text())
                    .grow(1.0)
                    .shrink()
                    .truncate(),
            )
    };
    let mut out = vec![line(
        Icon::BubbleFilled.el(18.0, theme::text()),
        "Messages".into(),
    )];
    let known = known(channel).into_iter();
    out.extend(known.map(|(_, label, icon)| line(icon.el(18.0, theme::text()), label)));
    if s.tabs.channel == channel.id {
        out.extend(s.tabs.links.iter().map(|link| {
            let id = link.id.clone();
            line(link.mark(s), link.title.clone()).child(
                ui::icon_button(format!("remove-{id}"), "Remove the link", Icon::Trash)
                    .on_press(move |s: &mut State| remove(s, &id)),
            )
        }));
    }
    out
}

pub fn view(s: &State, channel: &Channel) -> El {
    let here = here(s, &channel.id);
    let tab = |tab: Tab, label: &str, icon: Icon| {
        let key = match &tab {
            Tab::Messages => "channel-tab-messages".to_owned(),
            Tab::Files => "channel-tab-files".to_owned(),
            Tab::Pins => "channel-tab-pins".to_owned(),
            Tab::Canvas(id) | Tab::List(id) => format!("channel-tab-{id}"),
        };
        ui::page_tab(key, label, icon, here == tab)
            .on_press(move |s: &mut State, tx: &mut Tx| show(s, tab.clone(), tx))
    };
    let mut tabs = vec![tab(Tab::Messages, "Messages", Icon::BubbleFilled)];
    let known = known(channel);
    let shown: Vec<Tab> = known.iter().map(|(kind, ..)| kind.clone()).collect();
    tabs.extend(
        known
            .into_iter()
            .map(|(kind, label, icon)| tab(kind, &label, icon)),
    );
    // Slack has no tab for these until somebody adds one, but the page needs a name.
    if here == Tab::Files && !shown.contains(&here) {
        tabs.push(tab(Tab::Files, "Files", Icon::Files));
    }
    if here == Tab::Pins && !shown.contains(&here) {
        tabs.push(tab(Tab::Pins, "Pins", Icon::Pin));
    }
    let links = s.tabs.links.iter().map(|link| {
        let (open, id) = (link.link.clone(), link.id.clone());
        row()
            .key(format!("link-{}", link.id))
            .role("link")
            .label(link.title.clone())
            .help(link.link.clone())
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .shrink()
            .h(28.0)
            .mt(4.0)
            .max_w(180.0)
            .px(8.0)
            .gap(5.0)
            .center_y()
            .radius(6.0)
            .hover_fill(theme::hover())
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_url(&open, tx))
            .on_secondary_press(move |s: &mut State, at: rune::PointerPress, tx: &mut Tx| {
                let id = id.clone();
                let rows = vec![
                    Item::plain("Remove link", move |s, _| remove(s, &id))
                        .danger()
                        .into(),
                ];
                menus::show(s, rows, [at.x, at.y], tx);
            })
            .child(link.mark(s))
            .child(
                text(link.title.clone())
                    .font(theme::LABEL_BOLD)
                    .color(theme::muted())
                    .shrink()
                    .truncate(),
            )
    });
    row()
        .role("tablist")
        .w_full()
        .h(37.0)
        .px(16.0)
        .children(tabs)
        .children(links)
        .child(
            ui::plain_button("add-tab", "Add a tab")
                .size(28.0, 28.0)
                .mt(4.0)
                .hover_fill(theme::hover())
                .on_press(add_menu)
                .child(Icon::Plus.el(18.0, theme::muted())),
        )
}

fn add_menu(s: &mut State, tx: &mut Tx) {
    let known = s.store().channel(&s.tabs.channel).cloned();
    let known = known.and_then(|channel| channel.canvas);
    let rows = vec![
        Item::new("Canvas", Icon::Canvas, move |s, tx| match &known {
            Some(canvas) => show(s, Tab::Canvas(canvas.clone()), tx),
            None => s.send(Cmd::NewCanvas {
                channel: Some(s.tabs.channel.clone()),
                title: String::new(),
            }),
        })
        .into(),
        Item::new("List", Icon::CheckList, |s, _| {
            lists::create(s, Some(s.tabs.channel.clone()));
        })
        .into(),
        Item::new("Files", Icon::Files, |s, tx| show(s, Tab::Files, tx)).into(),
        Item::new("Pins", Icon::Pin, |s, tx| show(s, Tab::Pins, tx)).into(),
        menus::Row::Line,
        Item::new("Link", Icon::Link, add_link).into(),
    ];
    menus::show(s, rows, [0.0, 0.0], tx);
    menus::beside(s, "add-tab", Side::Bottom, Align::Start);
    menus::width(s, 300.0);
}

/// Opens the window that adds a link.
pub fn add_link(s: &mut State, tx: &mut Tx) {
    s.tabs.title = TextEdit::default();
    s.tabs.address = TextEdit::default();
    overlay::push(s, Overlay::ChannelLink);
    tx.focus_when_shown("link-address", false);
}

fn remove(s: &mut State, id: &str) {
    s.tabs.links.retain(|link| link.id != id);
    let params = vec![
        ("channel_id", s.tabs.channel.to_string()),
        ("bookmark_id", id.to_owned()),
    ];
    s.ask("bookmarks.remove", params, |s, result, tx| {
        if let Err(error) = result {
            s.toast(format!("Could not remove the link. {error}"), tx);
            load(s);
        }
    });
}

fn add(s: &mut State, tx: &mut Tx) {
    let address = s.tabs.address.text.trim().to_owned();
    if address.is_empty() {
        return;
    }
    let address = if address.contains("://") {
        address
    } else {
        format!("https://{address}")
    };
    let title = s.tabs.title.text.trim();
    let title = if title.is_empty() { &address } else { title }.to_owned();
    overlay::close(s, tx);
    let params = vec![
        ("channel_id", s.tabs.channel.to_string()),
        ("title", title),
        ("type", "link".into()),
        ("link", address),
    ];
    s.ask("bookmarks.add", params, |s, result, tx| match result {
        Ok(_) => load(s),
        Err(error) => s.toast(format!("Could not add the link. {error}"), tx),
    });
}

pub fn link_view(s: &State) -> El {
    ui::modal(
        "channel-link",
        "Add a link",
        480.0,
        vec![
            ui::labeled_field(
                "link-address",
                "Link",
                "https://example.com",
                &s.tabs.address,
                |s| Some(&mut s.tabs.address),
            ),
            ui::labeled_field(
                "link-title",
                "Title",
                "What the tab says",
                &s.tabs.title,
                |s| Some(&mut s.tabs.title),
            ),
        ],
        vec![
            ui::button("link-cancel", "Cancel", Look::Plain).on_press(overlay::close),
            ui::button("link-add", "Add", Look::Primary)
                .default_button()
                .on_press(add),
        ],
        overlay::close,
    )
}

/// What the open tab shows in place of the messages.
pub fn page(s: &State, channel: &Id, cx: &mut Cx<State>) -> Option<El> {
    let list = match here(s, channel) {
        Tab::Messages => return None,
        Tab::Canvas(id) => return Some(canvas::view(s, &id, cx)),
        Tab::List(id) => return Some(lists::view(s, &id, cx)),
        Tab::Files => s.tabs.files.view(
            s,
            "No files yet",
            "Files that people share here show up in this list.",
        ),
        Tab::Pins => cards::view(
            s,
            &s.tabs.pins,
            Icon::Pin,
            "No pins yet",
            "Pin a message from its menu to keep it in this list.",
        ),
    };
    Some(
        col()
            .key("tab-page")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(ui::scroller("tab-list").grow(1.0).py(12.0).child(list))
            .child(el().h(8.0)),
    )
}
