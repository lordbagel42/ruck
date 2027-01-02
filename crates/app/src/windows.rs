//! Windows that show one conversation, thread, canvas or list, beside the main window.
//!
//! Every window shares the [`State`], with its store and connection. What a window shows is its
//! [`Views`]. Rune says whose turn it is before it runs a handler or draws a view, and [`enter`]
//! puts the views of that window in the place of those of the main one until the turn ends. So the
//! rest of the app reads `s.page` or `s.overlay` and does not notice which window it is in.

use ruck_plugins::Open;
use ruck_slack::engine::Event;
use ruck_slack::{Id, Ts};
use rune::{Cx, El, KeyEvent, SharedWindowSpec, Tx, WindowHandle, col, el, row};
use rune::{Key, WindowPlacement, spacer};
use serde::{Deserialize, Serialize};

use crate::icons::Icon;
use crate::persist::Frame;
use crate::sides::Side;
use crate::state::{Page, Pane, State};
use crate::trail::Trail;
use crate::{
    canvas, channel_tabs, chrome, emoji_picker, keys, lists, log, menus, messages, overlay,
    profile, settings, switcher, theme, view,
};

/// Slack shows one column in a window that is not wider than this.
const ONE_COLUMN: f32 = 785.0;
/// The least size of a window, as in Slack's client.
const SMALLEST: (f32, f32) = (380.0, 400.0);
const BAR: f32 = 40.0;
/// Starts the key of each of these windows.
const KEY: &str = "window-";

/// What one window shows.
#[derive(Default)]
pub struct Views {
    page: Page,
    pane: Option<Pane>,
    split: Vec<Pane>,
    in_split: bool,
    closed_pane: Option<Pane>,
    overlay: Option<overlay::Overlay>,
    focused: bool,
    trail: Trail,
    tabs: [channel_tabs::Ui; 2],
    /// Where the user is, for the plugins.
    open: Open,
    messages: messages::Ui,
    overlays: overlay::Ui,
    menus: menus::Ui,
    emoji_picker: emoji_picker::Ui,
    switcher: switcher::Ui,
    card: Option<profile::Card>,
}

/// A window beside the main one.
pub struct Window {
    key: String,
    /// The workspace that it shows, which need not be the one in the main window.
    team: Id,
    views: Views,
    /// What to do in this window's next turn, with its own [`Tx`].
    posts: Vec<Post>,
    /// Events that the lists of messages follow.
    events: Vec<Event>,
    handle: WindowHandle,
    frame: Option<Frame>,
    /// Where it must be when it opens.
    frame_wanted: Option<Frame>,
    title: String,
    closed: bool,
}

type Post = Box<dyn FnOnce(&mut State, &mut Tx)>;

#[derive(Default)]
pub struct Ui {
    all: Vec<Window>,
    count: u64,
    /// The window whose turn it is, where that is not the main one or the huddle's.
    turn: Option<usize>,
    /// The workspace of the main window, during the turn of a window of another one.
    out: Option<(usize, Side)>,
    /// The app closes, so its windows come back at the next start.
    quits: bool,
    /// Workspaces whose windows of the last start are open again.
    restored: Vec<Id>,
}

/// A window to open again at the next start.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    team: Id,
    kind: String,
    id: Id,
    #[serde(default)]
    thread: Option<String>,
    #[serde(default)]
    frame: Option<Frame>,
}

impl Ui {
    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }
}

impl Saved {
    fn new(window: &Window) -> Option<Self> {
        let (kind, id, thread) = match &window.views.page {
            Page::Channel(id) => ("channel", id, None),
            Page::Thread { channel, root } => ("thread", channel, Some(root.to_string())),
            Page::Canvas(id) => ("canvas", id, None),
            Page::List(id) => ("list", id, None),
            _ => return None,
        };
        Some(Self {
            team: window.team.clone(),
            kind: kind.to_owned(),
            id: id.clone(),
            thread,
            frame: window.frame,
        })
    }

    fn pane(&self) -> Option<Pane> {
        let id = self.id.clone();
        Some(match &*self.kind {
            "channel" => Pane::Channel(id),
            "thread" => Pane::Thread {
                channel: id,
                root: Ts::parse(self.thread.as_deref()?)?,
            },
            "canvas" => Pane::Canvas(id),
            "list" => Pane::List(id),
            _ => return None,
        })
    }
}

fn exchange(s: &mut State, views: &mut Views) {
    use std::mem::swap;
    swap(&mut s.page, &mut views.page);
    swap(&mut s.pane, &mut views.pane);
    swap(&mut s.split, &mut views.split);
    swap(&mut s.in_split, &mut views.in_split);
    swap(&mut s.closed_pane, &mut views.closed_pane);
    swap(&mut s.overlay, &mut views.overlay);
    swap(&mut s.window_focused, &mut views.focused);
    swap(&mut s.trail, &mut views.trail);
    swap(&mut s.tabs, &mut views.tabs);
    swap(&mut *s.shared.open.borrow_mut(), &mut views.open);
    swap(&mut s.messages, &mut views.messages);
    swap(&mut s.overlays, &mut views.overlays);
    swap(&mut s.menus, &mut views.menus);
    swap(&mut s.emoji_picker, &mut views.emoji_picker);
    swap(&mut s.switcher, &mut views.switcher);
    swap(&mut s.profile.card, &mut views.card);
}

/// Runs before each turn of a window.
pub fn enter(s: &mut State, key: Option<&str>) {
    let Some(at) = key.and_then(|key| s.windows.all.iter().position(|one| one.key == key)) else {
        return;
    };
    let team = &s.windows.all[at].team;
    if s.link.account != *team {
        let there = s.sides.iter().position(|side| side.id() == *team);
        let Some(there) = there else {
            // The user left this workspace.
            s.windows.all[at].closed = true;
            return;
        };
        let mut side = s.sides.remove(there);
        s.swap(&mut side);
        s.windows.out = Some((there, side));
    }
    s.windows.turn = Some(at);
    let mut views = std::mem::take(&mut s.windows.all[at].views);
    exchange(s, &mut views);
    s.windows.all[at].views = views;
}

/// Whether this view is for one of these windows.
pub fn is_here(s: &State, cx: &Cx<State>) -> bool {
    // One whose workspace is gone draws a last time before it closes.
    s.in_window() || cx.window_key().is_some_and(|key| key.starts_with(KEY))
}

/// Runs after each turn of a window.
pub fn leave(s: &mut State, _: Option<&str>) {
    let Some(at) = s.windows.turn.take() else {
        return;
    };
    let mut views = std::mem::take(&mut s.windows.all[at].views);
    exchange(s, &mut views);
    s.windows.all[at].views = views;
    s.hold();
    if let Some((there, mut side)) = s.windows.out.take() {
        s.swap(&mut side);
        s.sides.insert(there, side);
    }
}

impl State {
    /// Whether this turn is one of a window beside the main one.
    pub fn in_window(&self) -> bool {
        self.windows.turn.is_some()
    }

    pub fn has_window(&self, key: &str) -> bool {
        self.windows.all.iter().any(|window| window.key == key)
    }

    /// Whether something here can open in the split card or in a new window. As in Slack, that
    /// goes from the main window only.
    pub fn can_part(&self) -> bool {
        !self.in_split && !self.in_window()
    }

    /// The key of the window whose turn it is.
    pub fn window_key(&self) -> Option<String> {
        let at = self.windows.turn?;
        Some(self.windows.all[at].key.clone())
    }

    /// Runs something in a window's next turn: the main one, or the one with this key. If that
    /// one is closed since, it runs in the main one.
    pub fn post(
        &mut self,
        key: Option<&str>,
        run: impl FnOnce(&mut State, &mut Tx) + 'static,
        tx: &mut Tx,
    ) {
        let mut all = self.windows.all.iter_mut();
        match key.and_then(|key| all.find(|window| window.key == key)) {
            Some(window) => window.posts.push(Box::new(run)),
            None => run(self, tx),
        }
    }

    /// Tells the store which conversations the windows of its workspace show, so that it keeps
    /// their messages.
    fn hold(&mut self) {
        let team = self.link.account.clone();
        let windows = self.windows.all.iter().filter(|one| one.team == team);
        let held = windows
            .flat_map(|window| messages::shown(&window.views.page, window.views.pane.as_ref()))
            .collect();
        self.store_mut().held = held;
    }

    /// Whether the user sees this conversation or thread now, in any window.
    pub fn is_watched(&self, channel: &Id, thread: Option<Ts>) -> bool {
        let shows = |page: &Page, panes: [Option<&Pane>; 2]| {
            let split = panes.into_iter().flatten().any(|pane| match pane {
                Pane::Channel(id) => thread.is_none() && id == channel,
                Pane::Thread { channel: id, root } => id == channel && thread == Some(*root),
                _ => false,
            });
            let page = match page {
                Page::Channel(id) => thread.is_none() && id == channel,
                Page::Thread { channel: id, root } => id == channel && thread == Some(*root),
                _ => false,
            };
            split || page
        };
        let main = self.window_focused && !self.link.aside;
        let team = self.link.account.clone();
        main && shows(&self.page, [self.pane.as_ref(), self.split.last()])
            || self.windows.all.iter().any(|window| {
                let views = &window.views;
                views.focused
                    && window.team == team
                    && shows(&views.page, [views.pane.as_ref(), None])
            })
    }

    /// Opens something in a window of its own, at a message if there is one. A window that shows
    /// it already comes to the front.
    pub fn open_window(&mut self, pane: Pane, at: Option<Ts>, tx: &mut Tx) {
        self.open_window_at(pane, at, None, tx);
    }

    fn open_window_at(&mut self, pane: Pane, at: Option<Ts>, frame: Option<Frame>, tx: &mut Tx) {
        let team = self.link.account.clone();
        let page = match &pane {
            Pane::Channel(id) => Page::Channel(id.clone()),
            Pane::Thread { channel, root } => Page::Thread {
                channel: channel.clone(),
                root: *root,
            },
            Pane::Canvas(id) => Page::Canvas(id.clone()),
            Pane::List(id) => Page::List(id.clone()),
            _ => return,
        };
        let run = move |s: &mut State, tx: &mut Tx| match (&pane, at) {
            (Pane::Channel(id), Some(ts)) => s.open_message(id, ts, tx),
            (Pane::Channel(id), None) => s.open_channel(id, tx),
            (Pane::Thread { channel, root }, at) => {
                s.messages.jump = at.map(|ts| (Some(*root), ts));
                s.open_thread(channel, *root, tx);
                s.messages.jump = None;
                if let Some(ts) = at {
                    messages::show_reply(s, channel, *root, ts, tx);
                }
            }
            (Pane::Canvas(id), _) => canvas::open_page(s, id, tx),
            (Pane::List(id), _) => lists::open_page(s, id, tx),
            _ => {}
        };
        let mut all = self.windows.all.iter_mut();
        if let Some(open) = all.find(|one| one.team == team && one.views.page == page) {
            tx.focus_window(open.key.clone());
            if at.is_some() {
                open.posts.push(Box::new(run));
            }
            return;
        }
        // A new window is as large as the card that it comes from.
        let width = match page {
            Page::Thread { .. } => self.card_width[2].get().clamp(400.0, 600.0),
            _ => self.card_width[0].get().clamp(560.0, 1100.0),
        };
        self.windows.count += 1;
        let key = format!("{KEY}{}", self.windows.count);
        let spec = SharedWindowSpec::new(&*key, "Ruck", (width, 720.0), view::view)
            .min_size(SMALLEST)
            .poll(State::poll)
            .on_key(State::on_key)
            .on_key_capture(capture)
            .on_focus(State::on_focus)
            .on_placement(|s: &mut State, placement, tx| {
                if let Some(at) = s.windows.turn {
                    let window = &mut s.windows.all[at];
                    if let Some(frame) = window.frame_wanted.take() {
                        frame.put_back(&placement, tx);
                    }
                    window.frame = Some(placement.into());
                }
                false
            })
            .on_close(|s: &mut State, _| {
                if let Some(at) = s.windows.turn {
                    s.windows.all[at].closed = true;
                }
            });
        let spec = match frame {
            Some(frame) => spec.window_placement(WindowPlacement::from(frame)),
            None => spec,
        };
        let handle = tx.open_shared_window(spec);
        self.windows.all.push(Window {
            key,
            team,
            views: Views::default(),
            posts: vec![Box::new(run)],
            events: Vec::new(),
            handle,
            frame,
            frame_wanted: frame,
            title: String::new(),
            closed: false,
        });
    }

    /// A click with the command key opens a new window, whatever it opens, as in Slack. Returns
    /// whether it did.
    pub fn window_by_keys(&mut self, pane: Pane, at: Option<Ts>, tx: &mut Tx) -> bool {
        let mods = tx.mods();
        let command = if keys::MAC { mods.cmd } else { mods.ctrl };
        // The shortcuts of the app use this key too, so only the pointer counts.
        if !command || mods.alt || tx.press_point().is_none() {
            return false;
        }
        self.open_window(pane, at, tx);
        true
    }

    /// Gives an event to the lists of messages in the other windows of this workspace.
    pub fn tell_windows(&mut self, event: &Event) {
        if self.windows.all.is_empty() {
            return;
        }
        let team = self.link.account.clone();
        for window in &mut self.windows.all {
            if window.team == team && messages::follows(event) {
                window.events.push(event.clone());
            }
        }
    }

    /// Opens the windows of the last start that belong to this workspace.
    pub fn restore_windows(&mut self, tx: &mut Tx) {
        let team = self.link.account.clone();
        if self.windows.restored.contains(&team) {
            return;
        }
        for saved in self.prefs.windows.clone() {
            let gone = match (&*saved.kind, saved.pane()) {
                (_, None) => true,
                ("channel" | "thread", _) => self.store().channel(&saved.id).is_none(),
                _ => false,
            };
            if let Some(pane) = saved.pane().filter(|_| saved.team == team && !gone) {
                self.open_window_at(pane, None, saved.frame, tx);
            }
        }
        self.windows.restored.push(team);
    }

    /// Forgets closed windows, and keeps the others for the next start.
    pub fn tick_windows(&mut self) {
        let ui = &mut self.windows;
        if ui.quits {
            return;
        }
        ui.all.retain(|window| {
            let closed = window.closed || window.handle.is_closed();
            if window.closed && !window.handle.is_closed() {
                window.handle.close();
            }
            !closed
        });
        // The windows of a workspace that has not loaded yet wait for it.
        let waits = |saved: &&Saved| {
            !ui.restored.contains(&saved.team) && self.workspaces.get(&saved.team).is_some()
        };
        let waiting = self.prefs.windows.iter().filter(waits).cloned();
        let open = ui.all.iter().filter_map(Saved::new);
        let now: Vec<Saved> = waiting.chain(open).collect();
        if now != self.prefs.windows {
            self.prefs.windows = now;
        }
    }

    /// The app closes its windows now.
    pub fn quits(&mut self) {
        self.windows.quits = true;
    }
}

/// Runs in the window's own turn before each frame.
pub fn poll(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let Some(at) = s.windows.turn else {
        return false;
    };
    let window = &mut s.windows.all[at];
    let events = std::mem::take(&mut window.events);
    let posts = std::mem::take(&mut window.posts);
    let mut changed = !events.is_empty() || !posts.is_empty();
    if changed {
        // What arrives must not slide into place.
        tx.instant();
    }
    for post in posts {
        post(s, tx);
    }
    for event in &events {
        messages::landed(s, event, tx);
    }
    changed |= overlay::tick(s, now, tx) | menus::poll(s) | switcher::poll(s, now, tx);
    changed |= messages::poll(s, now, tx);
    let title = format!("{} – {}", s.page_name(), s.store().team.name);
    let window = &mut s.windows.all[at];
    if window.title != title {
        tx.set_title(&*title);
        window.title = title;
    }
    let wanted = s.store_mut().take_wanted();
    s.send(wanted);
    s.note_place(tx);
    changed
}

/// Slack's shortcuts in such a window: those that need no sidebar.
fn capture(s: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let shift = event.mods.shift;
    if s.overlay.is_none() && !event.mods.alt {
        if !shift && event.is_command('w') {
            log::key(event);
            tx.close_window();
            return true;
        }
        // History goes back and forth with the primary key and an arrow, outside a text field.
        if matches!(event.key, Key::Left | Key::Right)
            && event.mods.cmd
            && !event.mods.alt
            && !shift
        {
            return keys::capture(s, event, tx);
        }
        // The rest of the app is in the main window.
        let Key::Command(key) = event.key else {
            log::key(event);
            return false;
        };
        let here = matches!(
            (key, shift),
            (
                'k' | 'g' | 'f' | '[' | ']' | '+' | '=' | '-' | '0' | '.' | 'q',
                false
            ) | ('+' | 'i' | '\\' | '|', true)
        );
        if !here {
            log::key(event);
            return false;
        }
    } else if event.mods.alt && matches!(event.key, Key::Up | Key::Down) {
        log::key(event);
        return false;
    }
    keys::capture(s, event, tx)
}

/// A window beside the main one.
pub fn draw(s: &State, cx: &mut Cx<State>) -> El {
    view::set_mode(s, cx);
    let root = el().key("root").w_full().h_full();
    let width = cx.window_width() - 8.0;
    let one = cx.window_width() <= ONE_COLUMN;
    let pane_width = view::pane_width(s, width * 0.3, width);
    let alone = s.pane.is_some() && one;
    let beside = if s.pane.is_some() && !alone {
        pane_width
    } else {
        0.0
    };
    // The main window measures its own cards again when it draws.
    s.card_width[0].set(width - beside);
    s.card_width[2].set(if alone { width } else { pane_width });
    s.pane_alone.set(alone);
    let main = view::main(s, pane_width, alone, cx);
    let card = row()
        .key("panes")
        .grow(1.0)
        .w_full()
        .min_h(0.0)
        .radius(6.0)
        .clip_rounded(6.0)
        .border(1.0, theme::border())
        .fill(theme::bg())
        .child(main);
    let shell = col()
        .key("shell")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(bar(s))
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .px(4.0)
                .pb(4.0)
                .child(card),
        );
    let root = root
        .child(settings::backdrop(s, cx.window_size()))
        .child(shell);
    root.children(messages::hint(s))
        .children(overlay::view(s, cx))
}

/// The top of the window: the way back, and the search.
fn bar(s: &State) -> El {
    let arrow = |key: &'static str, label: &str, icon: Icon, forward: bool| {
        chrome::small_button(s, key, label, icon)
            .help_keys([keys::name(if forward { "]" } else { "[" })])
            .on_press(move |s: &mut State, tx: &mut Tx| s.travel(forward, tx))
            .disabled(!s.can_travel(forward))
            .opacity(if s.can_travel(forward) { 1.0 } else { 0.5 })
    };
    // As in Slack, a window whose page never changed shows no arrows.
    let moved = s.can_travel(false) || s.can_travel(true);
    row()
        .key("top-bar")
        .w_full()
        .h(BAR)
        .px(8.0)
        .gap(2.0)
        .center_y()
        .window_drag()
        .children(moved.then(|| arrow("back", "Back in history", Icon::ArrowLeft, false)))
        .children(moved.then(|| arrow("forward", "Forward in history", Icon::ArrowRight, true)))
        .child(spacer())
        .child(
            chrome::small_button(s, "search", "Search", Icon::Search)
                .help_keys([keys::name("G")])
                .on_press(|s: &mut State, tx: &mut Tx| switcher::open_search(s, "", tx)),
        )
}

/// The windows that are open, for the tests.
#[cfg(test)]
pub fn keys(s: &State) -> Vec<String> {
    s.windows.all.iter().map(|one| one.key.clone()).collect()
}
