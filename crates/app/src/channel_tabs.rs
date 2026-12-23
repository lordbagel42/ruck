//! The tabs under a conversation's name: its messages, files, pins, links and folders.

use rune::{Align, Cursor, Cx, El, Side, TextEdit, Tx, col, el, row, spacer, text};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use taut_slack::Id;
use taut_slack::engine::Cmd;
use taut_slack::model::{Channel, ChannelTab, File};

use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::messages::{body, files};
use crate::overlay::{self, Overlay};
use crate::state::{Pane, State};
use crate::ui::{self, Look};
use crate::{blocks, canvas, cards, details, documents, lists, theme, workflows};

/// What Slack calls a folder of links.
const FOLDER: &str = "local_folder";
/// What Slack calls a workflow among the links.
pub const SHORTCUT: &str = "shortcut";

#[derive(Default)]
pub struct Ui {
    channel: Id,
    /// The tab that each conversation was left on. The ones that are not here show messages.
    open: FxHashMap<Id, Tab>,
    links: Vec<Link>,
    pins: cards::List,
    files: crate::files::List,
    /// The file in the open tab.
    file: Option<Result<File, String>>,
    /// The page that an app draws for its conversation.
    home: Option<String>,
    title: TextEdit,
    address: TextEdit,
    /// The folder that the new link goes in.
    into: Option<String>,
    /// The open window makes a folder, not a link.
    folder: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tab {
    #[default]
    Messages,
    /// The page of an app.
    Home,
    /// What Slack knows about an app.
    About,
    Files,
    Pins,
    Workflows,
    /// Links that the members keep together.
    Folder(String),
    Canvas(Id),
    List(Id),
    /// Any other file.
    File(Id),
}

/// A link that the members keep on the channel, or a folder of them.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Link {
    id: String,
    title: Option<String>,
    link: Option<String>,
    emoji: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    parent_id: Option<String>,
    shortcut_id: Option<String>,
}

impl Link {
    fn is_folder(&self) -> bool {
        self.kind == FOLDER
    }

    fn title(&self) -> &str {
        let given = self.title.as_deref().filter(|title| !title.is_empty());
        given.or(self.link.as_deref()).unwrap_or("Untitled")
    }

    fn mark(&self, s: &State) -> El {
        match self.emoji.as_deref().filter(|emoji| !emoji.is_empty()) {
            Some(emoji) => body::emoji(s, emoji.trim_matches(':'), 16.0),
            None if self.is_folder() => Icon::Folder.el(16.0, theme::muted()),
            None => Icon::Link.el(16.0, theme::muted()),
        }
    }
}

impl Ui {
    /// Shows the messages of a conversation again.
    pub fn leave(&mut self, channel: &Id) {
        self.open.remove(channel);
    }

    /// A conversation opens at this tab.
    pub fn show_next(&mut self, channel: &Id, tab: Tab) {
        self.open.insert(channel.clone(), tab);
    }

    #[cfg(test)]
    pub fn has_shortcuts(&self) -> bool {
        self.links.iter().any(|link| link.kind == SHORTCUT)
    }
}

/// Loads the links of the conversation that just opened.
pub fn opened(s: &mut State, channel: &Id, tx: &mut Tx) {
    if s.tabs().channel != *channel {
        let open = std::mem::take(&mut s.tabs_mut().open);
        *s.tabs_mut() = Ui {
            channel: channel.clone(),
            open,
            ..Ui::default()
        };
        load(s);
        if app(s, channel).is_some() {
            let at = channel.clone();
            blocks::load_home(s, channel, move |s, id| {
                for tabs in of(s, &at) {
                    tabs.home = Some(id.clone());
                }
            });
        }
    }
    let tab = here(s, channel);
    if tab != Tab::Messages {
        show(s, tab, tx);
    }
}

pub fn here(s: &State, channel: &Id) -> Tab {
    s.tabs().open.get(channel).cloned().unwrap_or_default()
}

/// The app that a conversation is with.
fn app(s: &State, channel: &Id) -> Option<Id> {
    let store = s.store();
    let user = store.channel(channel)?.user.clone()?;
    let is_app = &*user != "USLACKBOT" && store.user(&user)?.is_bot;
    is_app.then_some(user)
}

/// The cards that show this conversation.
fn of<'a>(s: &'a mut State, channel: &'a Id) -> impl Iterator<Item = &'a mut Ui> {
    s.tabs.iter_mut().filter(|tabs| tabs.channel == *channel)
}

fn load(s: &mut State) {
    let channel = s.tabs().channel.clone();
    let params = vec![
        ("channel", channel.to_string()),
        ("include_folders", "true".into()),
    ];
    s.ask("bookmarks.list", params, move |s, result, _| {
        // A conversation without links is the usual case, so a failure stays quiet.
        let Ok(found) = result else { return };
        for tabs in of(s, &channel) {
            tabs.links = serde_json::from_value(found["bookmarks"].clone()).unwrap_or_default();
        }
    });
}

pub fn show(s: &mut State, tab: Tab, tx: &mut Tx) {
    tx.instant();
    let channel = s.tabs().channel.clone();
    s.tabs_mut().open.insert(channel.clone(), tab.clone());
    match tab {
        Tab::Messages | Tab::About | Tab::Folder(_) | Tab::Workflows => {}
        Tab::Home => blocks::looked(s, &channel, "home"),
        Tab::List(id) => lists::load(s, &id),
        Tab::Canvas(id) => canvas::load(s, &id),
        Tab::File(id) => {
            s.tabs_mut().file = None;
            let params = vec![("file", id.to_string())];
            s.ask("files.info", params, move |s, result, _| {
                let file = result.and_then(|found| {
                    let file = serde_json::from_value(found["file"].clone());
                    file.map_err(|error| error.to_string())
                });
                for tabs in of(s, &channel) {
                    tabs.file = Some(file.clone());
                }
            });
        }
        Tab::Files => {
            let params = vec![("channel", channel.to_string()), ("count", "60".into())];
            s.tabs_mut().files = crate::files::List::loading();
            s.ask("files.list", params, move |s, result, _| {
                for tabs in of(s, &channel) {
                    tabs.files.land(result.clone());
                }
            });
        }
        Tab::Pins => {
            let params = vec![("channel", channel.to_string())];
            s.tabs_mut().pins = cards::List::loading();
            s.ask("pins.list", params, move |s, result, _| {
                for tabs in of(s, &channel) {
                    let result = result.as_ref().map_err(Clone::clone);
                    let result = result.map(|found| cards::pinned(&channel, found));
                    tabs.pins.land(result);
                }
            });
        }
    }
    s.part(tx);
}

fn file_icon(name: &str) -> Icon {
    let kind = name.rsplit_once('.').map(|(_, kind)| kind.to_lowercase());
    match kind.as_deref().unwrap_or_default() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "heic" | "svg" => Icon::Image,
        "pdf" => Icon::Pdf,
        _ => Icon::File,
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
            ("native_file", Some(id)) => (Tab::File(id.clone()), "File", file_icon(&known.label)),
            ("files", _) => (Tab::Files, "Files", Icon::Files),
            ("pins", _) => (Tab::Pins, "Pins", Icon::Pin),
            ("workflows", _) => (Tab::Workflows, "Workflows", Icon::Bolt),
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
    let line = |mark: El, label: String, color| {
        row()
            .w_full()
            .h(46.0)
            .px(8.0)
            .gap(6.0)
            .center_y()
            .radius(8.0)
            .hover_fill(theme::hover())
            .child(mark)
            .child(
                text(label)
                    .font(theme::BODY)
                    .color(color)
                    .grow(1.0)
                    .shrink()
                    .truncate(),
            )
    };
    let ink = theme::text();
    let mut out = vec![line(Icon::Bubble.el(18.0, ink), "Messages".into(), ink)];
    if wants_canvas(s, channel) && s.tabs().channel == channel.id {
        let add = line(Icon::AddCanvas.el(18.0, ink), "Add canvas".into(), ink);
        out.push(
            add.key("list-add-canvas")
                .role("button")
                .label("Add canvas")
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .on_press(|s: &mut State| {
                    s.overlay = None;
                    begin_here(s);
                }),
        );
    }
    let known = known(channel);
    let kept = &channel.tabs;
    let shown: Vec<&str> = kept.iter().map(|tab| tab.kind.as_str()).collect();
    for (tab, label, icon) in known {
        let at = tab_at(channel, &tab);
        let more = at.map(|at| {
            let (id, channel) = (kept[at].id.clone(), channel.clone());
            let key = format!("tab-more-{id}");
            let anchor = key.clone();
            ui::icon_button(key, "Change this tab", Icon::More).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    menus::show(s, tab_rows(&channel, at), [0.0; 2], tx);
                    menus::beside(s, anchor.clone(), Side::Bottom, Align::End);
                },
            )
        });
        out.push(line(icon.el(18.0, ink), label, ink).children(more));
    }
    if s.tabs().channel == channel.id {
        out.extend(links_in(s, None).map(|link| {
            let id = link.id.clone();
            let label = if link.is_folder() {
                "Remove the folder"
            } else {
                "Remove the link"
            };
            line(link.mark(s), link.title().to_owned(), ink).child(
                ui::icon_button(format!("remove-{id}"), label, Icon::Trash)
                    .on_press(move |s: &mut State| remove(s, &id)),
            )
        }));
    }
    let hidden = [
        ("workflows", "Workflows", Icon::Bolt),
        ("files", "Files", Icon::Files),
        ("pins", "Pins", Icon::Pin),
    ];
    let hidden = hidden
        .into_iter()
        .filter(|(kind, ..)| !shown.contains(kind));
    out.extend(hidden.map(|(kind, label, icon)| {
        let id = channel.id.clone();
        line(icon.el(18.0, theme::muted()), label.into(), theme::muted())
            .key(format!("show-tab-{kind}"))
            .role("button")
            .label(format!("Show the tab {label}"))
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .hover_group()
            .on_press(move |s: &mut State| {
                let params = vec![
                    ("channel_id", id.to_string()),
                    ("type", kind.to_owned()),
                    ("label", label.to_owned()),
                ];
                change(s, "show the tab", "conversations.addTab", params, &id);
            })
            .child(
                text("Show")
                    .font(theme::BODY)
                    .color(theme::link())
                    .group_opacity(0.0, 1.0),
            )
            .child(text("Hidden").font(theme::BODY).color(theme::muted()))
    }));
    out
}

fn change(
    s: &mut State,
    what: &'static str,
    method: &'static str,
    params: Vec<(&'static str, String)>,
    channel: &Id,
) {
    s.send(Cmd::Act {
        what,
        method,
        params,
        refresh: Some(channel.clone()),
    });
}

/// Where a tab is among those that the members keep.
fn tab_at(channel: &Channel, tab: &Tab) -> Option<usize> {
    channel.tabs.iter().position(|one| match tab {
        Tab::Canvas(id) | Tab::List(id) | Tab::File(id) => one.file.as_ref() == Some(id),
        Tab::Files => one.kind == "files",
        Tab::Pins => one.kind == "pins",
        Tab::Workflows => one.kind == "workflows",
        _ => false,
    })
}

/// What the user can do with one of the tabs that the members keep.
fn tab_rows(channel: &Channel, at: usize) -> Vec<Row> {
    let tabs = &channel.tabs;
    let own = |params: &[(&'static str, &str)]| {
        let mut out = vec![
            ("channel_id", channel.id.to_string()),
            ("id", tabs[at].id.clone()),
        ];
        out.extend(
            params
                .iter()
                .map(|(name, value)| (*name, (*value).to_owned())),
        );
        out
    };
    let act = |label: &str, what: &'static str, method: &'static str, params: Vec<_>| {
        let id = channel.id.clone();
        Item::plain(label, move |s, _| {
            change(s, what, method, params.clone(), &id);
        })
    };
    let mut rows = Vec::new();
    if at > 0 {
        // A tab without one before it goes to the start.
        let after = at.checked_sub(2).map(|before| ("after", &*tabs[before].id));
        let params = own(after.as_slice());
        rows.push(act("Move left", "move the tab", "conversations.moveTab", params).into());
    }
    if let Some(next) = tabs.get(at + 1) {
        let params = own(&[("after", &next.id)]);
        rows.push(
            act(
                "Move right",
                "move the tab",
                "conversations.moveTab",
                params,
            )
            .into(),
        );
    }
    let file = tabs[at].file.is_some();
    let label = if file { "Remove tab" } else { "Hide tab" };
    let gone = act(label, "remove the tab", "conversations.removeTab", own(&[]));
    rows.push(gone.danger().into());
    rows
}

/// The links in a folder, or the ones that have a tab of their own.
fn links_in<'a>(s: &'a State, folder: Option<&'a str>) -> impl Iterator<Item = &'a Link> {
    let links = s.tabs().links.iter().filter(|link| link.kind != SHORTCUT);
    links.filter(move |link| link.parent_id.as_deref().filter(|id| !id.is_empty()) == folder)
}

/// The workflows among the links of a channel: the id of each link, and what it starts.
pub fn shortcuts(s: &State, channel: &Id) -> Vec<(String, String)> {
    let Some(tabs) = s.tabs.iter().find(|tabs| tabs.channel == *channel) else {
        return Vec::new();
    };
    let links = tabs.links.iter().filter(|link| link.kind == SHORTCUT);
    links
        .filter_map(|link| Some((link.id.clone(), link.shortcut_id.clone()?)))
        .collect()
}

/// One of the tabs under a conversation's name.
enum Entry {
    Page(Tab, String, Icon),
    /// Offers to start the canvas of the conversation.
    NewCanvas,
    Link(Link),
}

impl Entry {
    fn label(&self) -> &str {
        match self {
            Self::Page(_, label, _) => label,
            Self::NewCanvas => "Add canvas",
            Self::Link(link) => link.title(),
        }
    }

    /// About how wide the tab is: its icon, its label and the space around them.
    fn width(&self) -> f32 {
        let letters = self.label().chars().map(|letter| match letter {
            'i' | 'j' | 'l' | 'I' | ' ' | '.' | ',' | '\'' | '!' | '|' => 3.8,
            'f' | 'r' | 't' | '-' => 5.0,
            'm' | 'w' | 'M' | 'W' => 11.0,
            letter if letter.is_uppercase() || !letter.is_ascii() => 9.0,
            _ => 7.2,
        });
        37.0 + letters.sum::<f32>().min(180.0)
    }

    fn view(self, s: &State, channel: &Channel, here: &Tab) -> El {
        match self {
            Self::Page(tab, label, icon) => page_tab(s, channel, tab, &label, icon, here),
            Self::NewCanvas => {
                let add = ui::page_tab(s, "add-canvas", "Add canvas", Icon::AddCanvas, false);
                add.on_press(|s: &mut State| begin_here(s))
            }
            Self::Link(link) => link_tab(s, &link),
        }
    }

    /// The same as a line of the menu with the tabs that have no room.
    fn row(self, here: &Tab) -> Row {
        let label = self.label().to_owned();
        match self {
            Self::Page(tab, _, icon) => {
                let open = tab == *here;
                Item::new(label, icon, move |s, tx| show(s, tab.clone(), tx)).checked(open)
            }
            Self::NewCanvas => Item::new(label, Icon::AddCanvas, |s, _| begin_here(s)),
            Self::Link(link) => {
                let open = link.link.unwrap_or_default();
                Item::new(label, Icon::Link, move |s, tx| s.open_url(&open, tx))
            }
        }
        .into()
    }
}

fn entries(s: &State, channel: &Channel, here: &Tab) -> Vec<Entry> {
    let page = |tab, label: &str, icon| Entry::Page(tab, label.to_owned(), icon);
    let mut out = vec![page(Tab::Messages, "Messages", Icon::BubbleFilled)];
    if app(s, &channel.id).is_some() {
        if s.tabs().channel == channel.id && s.tabs().home.is_some() {
            out.insert(0, page(Tab::Home, "Home", Icon::Home));
        }
        out.push(page(Tab::About, "About", Icon::Info));
    }
    let known = known(channel);
    let shown: Vec<Tab> = known.iter().map(|(kind, ..)| kind.clone()).collect();
    if wants_canvas(s, channel) {
        out.push(Entry::NewCanvas);
    }
    out.extend(
        known
            .into_iter()
            .map(|(kind, label, icon)| Entry::Page(kind, label, icon)),
    );
    // Slack has no tab for these until somebody adds one, but the page needs a name.
    if *here == Tab::Files && !shown.contains(here) {
        out.push(page(Tab::Files, "Files", Icon::Files));
    }
    if *here == Tab::Pins && !shown.contains(here) {
        out.push(page(Tab::Pins, "Pins", Icon::Pin));
    }
    if (*here == Tab::Workflows || workflows::has_any(s, channel))
        && !shown.contains(&Tab::Workflows)
    {
        out.push(page(Tab::Workflows, "Workflows", Icon::Bolt));
    }
    out.extend(links_in(s, None).map(|link| {
        if link.is_folder() {
            return page(Tab::Folder(link.id.clone()), link.title(), Icon::Folder);
        }
        Entry::Link(link.clone())
    }));
    out
}

fn page_tab(s: &State, channel: &Channel, tab: Tab, label: &str, icon: Icon, here: &Tab) -> El {
    let key = match &tab {
        Tab::Messages => "channel-tab-messages".to_owned(),
        Tab::Home => "channel-tab-home".to_owned(),
        Tab::About => "channel-tab-about".to_owned(),
        Tab::Files => "channel-tab-files".to_owned(),
        Tab::Pins => "channel-tab-pins".to_owned(),
        Tab::Workflows => "channel-tab-workflows".to_owned(),
        Tab::Folder(id) => format!("channel-tab-{id}"),
        Tab::Canvas(id) | Tab::List(id) | Tab::File(id) => format!("channel-tab-{id}"),
    };
    let (open, channel) = (tab.clone(), channel.clone());
    let menu = tab.clone();
    ui::page_tab(s, key, label, icon, *here == tab)
        .on_press(move |s: &mut State, tx: &mut Tx| show(s, open.clone(), tx))
        .on_secondary_press(move |s: &mut State, at, tx| {
            if let Tab::Folder(id) = &menu {
                return link_menu(s, id, "Remove folder", at, tx);
            }
            let rows = page_rows(s, &channel, &menu);
            menus::show(s, rows, [at.x, at.y], tx);
        })
}

/// The menu of a tab: its place, the split card, and its end.
fn page_rows(s: &State, channel: &Channel, tab: &Tab) -> Vec<Row> {
    let mut rows = tab_at(channel, tab).map_or_else(Vec::new, |at| tab_rows(channel, at));
    let pane = match tab {
        Tab::Canvas(id) => Some(Pane::Canvas(id.clone())),
        Tab::List(id) => Some(Pane::List(id.clone())),
        _ => None,
    };
    if let Some(pane) = pane.filter(|_| !s.in_split) {
        let split = Item::new("Open tab in split view", Icon::Split, move |s, tx| {
            s.open_split(pane.clone(), tx);
        });
        let end = rows.pop();
        if !rows.is_empty() {
            rows.push(Row::Line);
        }
        rows.push(split.into());
        rows.extend(end.into_iter().flat_map(|end| [Row::Line, end]));
    }
    rows
}

fn link_tab(s: &State, link: &Link) -> El {
    let (open, id) = (link.link.clone().unwrap_or_default(), link.id.clone());
    row()
        .key(format!("link-{}", link.id))
        .role("link")
        .label(link.title().to_owned())
        .help(open.clone())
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
        .on_secondary_press(move |s: &mut State, at, tx| {
            link_menu(s, &id, "Remove link", at, tx);
        })
        .child(link.mark(s))
        .child(
            text(link.title().to_owned())
                .font(theme::LABEL_BOLD)
                .color(theme::muted())
                .shrink()
                .truncate(),
        )
}

/// Splits the tabs into those with room and those in the menu. The open one always has room.
fn split_entries(mut all: Vec<Entry>, here: &Tab, width: f32) -> (Vec<Entry>, Vec<Entry>) {
    // The space at the sides, and the button that adds a tab.
    let room = width - 32.0 - 28.0;
    if all.iter().map(Entry::width).sum::<f32>() <= room {
        return (all, Vec::new());
    }
    let room = room - MORE_WIDTH;
    let mut used = 0.0;
    let fits = |entry: &Entry| {
        used += entry.width();
        used <= room
    };
    let count = all.iter().map(fits).take_while(|fits| *fits).count();
    let count = count.max(1);
    let open = |entry: &Entry| matches!(entry, Entry::Page(tab, ..) if tab == here);
    if let Some(at) = all.iter().position(open).filter(|at| *at >= count) {
        let entry = all.remove(at);
        all.insert(count - 1, entry);
    }
    let rest = all.split_off(count);
    (all, rest)
}

const MORE_WIDTH: f32 = 62.0;

pub fn view(s: &State, channel: &Channel) -> El {
    let here = here(s, &channel.id);
    let width = s.card_width[usize::from(s.is_split())].get();
    let (tabs, rest) = split_entries(entries(s, channel, &here), &here, width);
    let id = channel.id.clone();
    let more = (!rest.is_empty()).then(|| {
        ui::plain_button("tabs-more", "More tabs")
            .h(28.0)
            .mt(5.0)
            .px(8.0)
            .gap(2.0)
            .hover_fill(theme::hover())
            .child(text("More").font(theme::LABEL_BOLD).color(theme::muted()))
            .child(Icon::Down.el(14.0, theme::muted()))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let Some(channel) = s.store().channel(&id).cloned() else {
                    return;
                };
                let (_, rest) = split_entries(entries(s, &channel, &here), &here, width);
                let rows = rest.into_iter().map(|entry| entry.row(&here)).collect();
                menus::show(s, rows, [0.0; 2], tx);
                menus::beside(s, "tabs-more", Side::Bottom, Align::Start);
            })
    });
    let here = self::here(s, &channel.id);
    row()
        .role("tablist")
        .label("Tabs of this conversation")
        .focus_group()
        // One of them opens a menu, so an arrow must not press it.
        .no_focus_follows()
        .w_full()
        .h(37.0)
        .px(16.0)
        .gap(4.0)
        .children(tabs.into_iter().map(|entry| entry.view(s, channel, &here)))
        .children(more)
        .children((!s.store().is_with_app(channel)).then(|| {
            ui::plain_button("add-tab", "Add a tab")
                .size(32.0, 28.0)
                .mt(5.0)
                .hover_fill(theme::hover())
                .on_press(add_menu)
                .child(Icon::Plus.el(16.0, theme::muted()))
        }))
}

/// Whether the tabs offer to start the canvas that each conversation can have.
fn wants_canvas(s: &State, channel: &Channel) -> bool {
    let has = |tab: &ChannelTab| matches!(tab.kind.as_str(), "canvas" | "channel_canvas");
    channel.canvas.is_none()
        && !channel.tabs.iter().any(has)
        && (channel.is_member || channel.is_dm())
        && !s.store().is_with_app(channel)
}

fn begin_here(s: &mut State) {
    let channel = s.tabs().channel.clone();
    begin_canvas(s, &channel);
}

/// Makes a canvas and puts it on a conversation as a tab.
pub fn begin_canvas(s: &mut State, channel: &Id) {
    let channel = channel.clone();
    make_canvas(s, move |s, id, _| {
        add_file(s, channel, Tab::Canvas(id), Some("write"));
    });
}

/// Makes an empty canvas. Slack refuses `canvases.create` for the token of a person, so this asks
/// as its own client does.
pub fn make_canvas(s: &mut State, then: impl FnOnce(&mut State, Id, &mut Tx) + 'static) {
    let params = vec![
        ("title", "Untitled".to_owned()),
        // Slack's own client also writes an empty line so.
        ("markdown", "\u{a0}".to_owned()),
    ];
    s.ask(
        "files.createCanvas",
        params,
        move |s, answer, tx| match answer.map(|answer| answer["file_id"].as_str().map(Id::new)) {
            Ok(Some(id)) => then(s, id, tx),
            Ok(None) => s.toast("Slack made no canvas".to_owned(), tx),
            Err(error) => s.toast(format!("Could not make the canvas. {error}"), tx),
        },
    );
}

/// Puts a canvas or a list on a conversation as a tab, and shows it. `access` is what the members
/// can do with it, where Slack has to give it to them.
pub fn add_file(s: &mut State, channel: Id, tab: Tab, access: Option<&'static str>) {
    let (kind, id) = match &tab {
        Tab::Canvas(id) => ("canvas", id),
        Tab::List(id) => ("list", id),
        Tab::File(id) => ("native_file", id),
        _ => return,
    };
    let mut data = serde_json::json!({"file_id": id});
    if let Some(access) = access {
        data["access_level"] = access.into();
    }
    let params = vec![
        ("channel_id", channel.to_string()),
        ("type", kind.to_owned()),
        ("data", data.to_string()),
    ];
    s.ask("conversations.addTab", params, move |s, result, tx| {
        if let Err(error) = result {
            s.toast(format!("Could not add the tab. {error}"), tx);
            match tab {
                Tab::Canvas(id) => canvas::open_page(s, &id, tx),
                Tab::List(id) => lists::open_page(s, &id, tx),
                _ => {}
            }
        } else if s.shows_channel(&channel) {
            show(s, tab, tx);
        }
    });
}

pub fn add_existing(s: &mut State, tx: &mut Tx) {
    let channel = s.tabs().channel.clone();
    documents::existing::open(s, &channel, tx);
}

/// Shows the tab of the open channel that has this canvas. Returns whether there is one.
pub fn show_canvas(s: &mut State, canvas: &Id, tx: &mut Tx) -> bool {
    let at = s.tabs().channel.clone();
    let tab = Tab::Canvas(canvas.clone());
    let has = |channel: &Channel| known(channel).iter().any(|(known, ..)| *known == tab);
    let found = s.shows_channel(&at) && s.store().channel(&at).is_some_and(has);
    if found {
        show(s, tab, tx);
    }
    found
}

/// Whether the open tab of the open channel is this canvas.
pub fn shows(s: &State, canvas: &Id) -> bool {
    let tabs = s.tabs();
    let shown = tabs.open.get(&tabs.channel) == Some(&Tab::Canvas(canvas.clone()));
    shown && s.shows_channel(&tabs.channel)
}

pub fn add_menu(s: &mut State, tx: &mut Tx) {
    let rows = vec![
        Item::new("Files", Icon::Files, add_existing).into(),
        Item::new("Link", Icon::Link, add_link).into(),
        Item::new("Workflow", Icon::Bolt, workflows::add).into(),
        Item::new("Folder", Icon::Folder, add_folder).into(),
        menus::Row::Line,
        Item::plain("Show files shared here", |s, tx| show(s, Tab::Files, tx)).into(),
        Item::plain("Show pins", |s, tx| show(s, Tab::Pins, tx)).into(),
        Item::plain("Edit tabs", |s, tx| {
            details::open_here(s, details::Tab::Tabs, tx);
        })
        .into(),
    ];
    menus::show(s, rows, [0.0, 0.0], tx);
    menus::beside(s, "add-tab", Side::Bottom, Align::Start);
    menus::width(s, 300.0);
}

fn link_menu(s: &mut State, id: &str, label: &'static str, at: rune::PointerPress, tx: &mut Tx) {
    let id = id.to_owned();
    let remove = Item::plain(label, move |s, _| remove(s, &id)).danger();
    menus::show(s, vec![remove.into()], [at.x, at.y], tx);
}

/// Opens the window that makes a folder for links.
pub fn add_folder(s: &mut State, tx: &mut Tx) {
    s.tabs_mut().title = TextEdit::default();
    s.tabs_mut().folder = true;
    overlay::push(s, Overlay::ChannelLink);
    tx.focus_when_shown("link-title", false);
}

/// Opens the window that adds a link.
pub fn add_link(s: &mut State, tx: &mut Tx) {
    add_link_to(s, None, tx);
}

fn add_link_to(s: &mut State, folder: Option<String>, tx: &mut Tx) {
    s.tabs_mut().into = folder;
    s.tabs_mut().folder = false;
    s.tabs_mut().title = TextEdit::default();
    s.tabs_mut().address = TextEdit::default();
    overlay::push(s, Overlay::ChannelLink);
    tx.focus_when_shown("link-address", false);
}

pub fn remove(s: &mut State, id: &str) {
    let inside = |link: &Link| link.parent_id.as_deref() == Some(id);
    s.tabs_mut()
        .links
        .retain(|link| link.id != id && !inside(link));
    let channel = s.tabs().channel.clone();
    if here(s, &channel) == Tab::Folder(id.to_owned()) {
        s.tabs_mut().leave(&channel);
    }
    let params = vec![
        ("channel", channel.to_string()),
        ("bookmark", id.to_owned()),
    ];
    s.ask("bookmarks.remove", params, |s, result, tx| {
        if let Err(error) = result {
            s.toast(format!("Could not remove it. {error}"), tx);
            load(s);
        }
    });
}

fn make_folder(s: &mut State, tx: &mut Tx) {
    let title = s.tabs().title.text.trim();
    let title = if title.is_empty() {
        "Untitled folder"
    } else {
        title
    }
    .to_owned();
    overlay::close(s, tx);
    let channel = s.tabs().channel.clone();
    let params = vec![
        ("channel", channel.to_string()),
        ("title", title),
        ("type", FOLDER.into()),
    ];
    s.ask("bookmarks.add", params, move |s, result, tx| match result {
        Ok(made) if s.tabs().channel == channel => {
            if let Ok(folder) = serde_json::from_value::<Link>(made["bookmark"].clone()) {
                let id = folder.id.clone();
                s.tabs_mut().links.push(folder);
                show(s, Tab::Folder(id), tx);
            }
        }
        Ok(_) => {}
        Err(error) => s.toast(format!("Could not make the folder. {error}"), tx),
    });
}

fn add(s: &mut State, tx: &mut Tx) {
    if s.tabs().folder {
        return make_folder(s, tx);
    }
    let address = s.tabs().address.text.trim().to_owned();
    if address.is_empty() {
        return;
    }
    let address = if address.contains("://") {
        address
    } else {
        format!("https://{address}")
    };
    let title = s.tabs().title.text.trim();
    let title = if title.is_empty() { &address } else { title }.to_owned();
    overlay::close(s, tx);
    let mut params = vec![("title", title), ("type", "link".into()), ("link", address)];
    params.extend(s.tabs().into.clone().map(|folder| ("parent_id", folder)));
    bookmark(s, params);
}

/// Keeps a link or a workflow on the open channel.
pub fn bookmark(s: &mut State, mut params: Vec<(&str, String)>) {
    params.push(("channel", s.tabs().channel.to_string()));
    s.ask("bookmarks.add", params, |s, result, tx| match result {
        Ok(_) => load(s),
        Err(error) => s.toast(format!("Could not add it. {error}"), tx),
    });
}

pub fn link_view(s: &State) -> El {
    let folder = s.tabs().folder;
    let address = (!folder).then(|| {
        ui::labeled_field(
            "link-address",
            "Link",
            "https://example.com",
            &s.tabs().address,
            |s| Some(&mut s.tabs_mut().address),
        )
    });
    let (heading, label, hint) = if folder {
        ("New folder", "Name", "Untitled folder")
    } else {
        ("Add a link", "Title", "What the tab says")
    };
    let title = ui::labeled_field("link-title", label, hint, &s.tabs().title, |s| {
        Some(&mut s.tabs_mut().title)
    });
    let done = if folder { "Create" } else { "Add" };
    ui::modal(
        "channel-link",
        heading,
        480.0,
        address.into_iter().chain([title]).collect(),
        vec![
            ui::button("link-cancel", "Cancel", Look::Plain).on_press(overlay::close),
            ui::button("link-add", done, Look::Primary)
                .default_button()
                .on_press(add),
        ],
        overlay::close,
    )
}

fn folder_page(s: &State, folder: &str) -> El {
    let into = folder.to_owned();
    let add = ui::button("folder-add", "Add a link", Look::Plain)
        .on_press(move |s: &mut State, tx: &mut Tx| add_link_to(s, Some(into.clone()), tx));
    let mut links = links_in(s, Some(folder)).peekable();
    if links.peek().is_none() {
        let title = "This folder is empty";
        let detail = "Links that you add here stay together for everybody in the channel.";
        return col()
            .w_full()
            .items_center()
            .child(ui::notice(Icon::Folder, title, detail))
            .child(add);
    }
    let lines = links.map(|link| {
        let (open, id) = (link.link.clone().unwrap_or_default(), link.id.clone());
        let line = |label: &str, font, color| {
            text(label.to_owned())
                .font(font)
                .color(color)
                .shrink()
                .truncate()
        };
        row()
            .key(format!("link-{id}"))
            .role("link")
            .label(link.title().to_owned())
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .w_full()
            .px(12.0)
            .py(8.0)
            .gap(12.0)
            .center_y()
            .radius(8.0)
            .hover_fill(theme::hover())
            .child(link.mark(s))
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .child(line(link.title(), theme::BODY_BOLD, theme::text()))
                    .child(line(&open, theme::LABEL, theme::muted())),
            )
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_url(&open, tx))
            .on_secondary_press(move |s: &mut State, at, tx| {
                link_menu(s, &id, "Remove link", at, tx);
            })
    });
    let lines: Vec<El> = lines.collect();
    col()
        .w_full()
        .px(8.0)
        .children(lines)
        .child(row().px(12.0).py(12.0).child(add))
}

/// The page about an app.
fn about(s: &State, id: &Id) -> El {
    let user = s.store().user(id).cloned();
    let title = user.as_ref().map(|user| user.title.clone());
    let title = title.filter(|title| !title.is_empty());
    let (copied, link) = (
        id.clone(),
        format!("https://{}.slack.com/marketplace", s.store().team.domain),
    );
    col()
        .w_full()
        .px(20.0)
        .py(12.0)
        .gap(20.0)
        .child(
            row()
                .gap(16.0)
                .center_y()
                .child(ui::avatar(&s.pictures, user.as_deref(), 72.0))
                .child(
                    col()
                        .shrink()
                        .gap(4.0)
                        .child(
                            text(s.user_name(id).to_string())
                                .font(theme::TITLE)
                                .color(theme::text()),
                        )
                        .children(
                            title.map(|title| text(title).font(theme::BODY).color(theme::muted())),
                        ),
                ),
        )
        .child(
            row()
                .gap(8.0)
                .child(
                    ui::small_button("app-more", "Find in the Marketplace", Look::Plain)
                        .on_press(move |s: &mut State, tx: &mut Tx| s.open_url(&link, tx)),
                )
                .child(
                    ui::small_button("app-id", "Copy member ID", Look::Plain).on_press(
                        move |s: &mut State, tx: &mut Tx| {
                            menus::copy(s, copied.to_string(), "the member ID", tx);
                        },
                    ),
                ),
        )
}

/// A file as large as the page, with its name over it.
fn file_page(s: &State, id: &Id) -> El {
    let page = col().key("tab-page").w_full().grow(1.0).min_h(0.0);
    let file = match &s.tabs().file {
        Some(Ok(file)) if file.id == *id => file,
        Some(Err(error)) => {
            let words = format!("Could not load the file. {error}");
            return page
                .center()
                .child(text(words).font(theme::BODY).color(theme::muted()));
        }
        _ => return page.center().child(ui::spinner(24.0, theme::muted())),
    };
    let more = file.clone();
    let head = row()
        .w_full()
        .h(50.0)
        .px(12.0)
        .center_y()
        .child(
            text(file.label().to_owned())
                .role("heading")
                .font(theme::TITLE)
                .color(theme::text())
                .shrink()
                .truncate(),
        )
        .child(spacer())
        .child(
            ui::icon_button("tab-file-more", "More actions", Icon::More).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    menus::show(s, crate::files::actions(&more), [0.0; 2], tx);
                    menus::beside(s, "tab-file-more", Side::Bottom, Align::End);
                },
            ),
        );
    let width = s.card_width[usize::from(s.is_split())].get();
    let shown = files::large(s, file, [(width - 112.0).max(200.0), 640.0]);
    let list = ui::scroller("tab-list").grow(1.0).py(24.0).items_center();
    page.child(head).child(list.child(shown))
}

/// What the open tab shows in place of the messages.
pub fn page(s: &State, channel: &Id, cx: &mut Cx<State>) -> Option<El> {
    let list = match here(s, channel) {
        Tab::Messages => return None,
        Tab::Home => blocks::home(s, s.tabs().home.as_deref().unwrap_or_default()),
        Tab::About => about(s, &app(s, channel)?),
        Tab::Canvas(id) => return Some(canvas::tab(s, &id, cx)),
        Tab::List(id) => return Some(lists::view(s, &id, cx)),
        Tab::File(id) => return Some(file_page(s, &id)),
        Tab::Folder(id) => folder_page(s, &id),
        Tab::Files => s.tabs().files.view(
            s,
            "No files yet",
            "Files that people share here show up in this list.",
        ),
        Tab::Workflows => workflows::channel_page(s, channel),
        Tab::Pins => cards::view(
            s,
            &s.tabs().pins,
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
