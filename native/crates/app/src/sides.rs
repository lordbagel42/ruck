//! The workspaces that are signed in but not open. Each one keeps its connection, so that its
//! unread marks and notifications are right and a switch shows it at once. It gives up what only
//! an open workspace needs: old messages, presence and views.

use std::cell::RefCell;
use std::time::Instant;

use rune::Tx;
use taut_slack::engine::{Cmd, Event};
use taut_slack::{Engine, Id, Store};

use crate::connection::Link;
use crate::persist::{Workspace, team_of};
use crate::state::{Asks, Names, Page, Pane, State, Tab, Trail};
use crate::{activity, canvas, composer, huddle, lists, messages, notify, settings};

/// What a [`State`] knows about one workspace.
#[derive(Default)]
pub struct Side {
    pub engine: Option<Engine>,
    pub store: RefCell<Store>,
    pub link: Link,
    pub mock: Option<taut_mock::Mock>,
    pub origin: String,
    page: Page,
    pane: Option<Pane>,
    split: Vec<Pane>,
    in_split: bool,
    recent: Vec<Id>,
    trail: Trail,
    canvas: canvas::Ui,
    lists: lists::Ui,
    activity: activity::Ui,
    asks: Asks,
    names: RefCell<Names>,
    marks: Marks,
}

/// What a workspace tells the user while it is not open.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Marks {
    pub mentions: u32,
    pub unread: bool,
}

/// A row in the list of workspaces.
pub struct Place {
    pub id: Id,
    pub team: Id,
    /// The user, where another place is in the same workspace.
    pub person: Option<String>,
    pub name: String,
    pub icon: Option<String>,
    /// What the user can type in a browser.
    pub address: String,
    pub open: bool,
    /// Slack ended the session.
    pub signed_out: bool,
    pub marks: Marks,
}

impl Side {
    pub fn id(&self) -> Id {
        self.link.account.clone()
    }

    fn count(&mut self) -> bool {
        let store = self.store.get_mut();
        let marks = Marks {
            mentions: store.total_mentions(),
            unread: store.any_unread(),
        };
        std::mem::replace(&mut self.marks, marks) != marks
    }
}

impl State {
    /// Exchanges the open workspace with another one. The views do not notice.
    pub fn swap(&mut self, side: &mut Side) {
        use std::mem::swap;
        swap(&mut self.engine, &mut side.engine);
        self.shared.store.swap(&side.store);
        swap(&mut self.link, &mut side.link);
        swap(&mut self.mock, &mut side.mock);
        swap(&mut *self.shared.test_origin.borrow_mut(), &mut side.origin);
        swap(&mut self.page, &mut side.page);
        swap(&mut self.pane, &mut side.pane);
        swap(&mut self.split, &mut side.split);
        swap(&mut self.in_split, &mut side.in_split);
        swap(&mut self.recent, &mut side.recent);
        swap(&mut self.trail, &mut side.trail);
        swap(&mut self.canvas, &mut side.canvas);
        swap(&mut self.lists, &mut side.lists);
        swap(&mut self.activity, &mut side.activity);
        swap(&mut self.asks, &mut side.asks);
        self.names.swap(&side.names);
    }

    /// Runs something in a connected workspace, as if it were the open one. Returns nothing if
    /// the workspace is gone.
    pub fn at<R>(&mut self, team: &Id, run: impl FnOnce(&mut Self) -> R) -> Option<R> {
        if self.link.account == *team {
            return self.engine.is_some().then(|| run(self));
        }
        let known = |side: &Side| side.engine.is_some() && side.id() == *team;
        let at = self.sides.iter().position(known)?;
        let mut side = self.sides.remove(at);
        self.swap(&mut side);
        let out = run(self);
        let wanted = self.store_mut().take_wanted();
        self.send(wanted);
        self.swap(&mut side);
        self.sides.insert(at, side);
        Some(out)
    }

    /// Draws something of a workspace, as if it were the open one.
    pub fn draw_at<R>(&self, team: &Id, draw: impl FnOnce(&Self) -> R) -> Option<R> {
        if self.link.account == *team {
            return Some(draw(self));
        }
        let side = self.sides.iter().find(|side| side.id() == *team)?;
        let turn = || {
            self.shared.store.swap(&side.store);
            self.names.swap(&side.names);
        };
        turn();
        let out = draw(self);
        turn();
        Some(out)
    }

    /// Every workspace, in the order of the shortcuts.
    pub fn places(&self) -> Vec<Place> {
        let store = self.store();
        let saved = self.workspaces.list.iter();
        let mut ids: Vec<Id> = saved.map(|saved| saved.id.clone()).collect();
        let mut tests: Vec<Id> = self.sides.iter().map(Side::id).collect();
        tests.push(self.link.account.clone());
        tests.retain(|id| !id.is_empty() && !ids.contains(id));
        tests.sort_unstable();
        ids.extend(tests);
        let places = ids.iter().cloned().filter_map(|id| {
            let open = id == self.link.account;
            let side = self.sides.iter().find(|side| side.id() == id);
            let aside = side.map(|side| side.store.borrow());
            let known = if open { Some(&store) } else { aside.as_ref() };
            let team = known.map(|store| &store.team);
            let team = team.filter(|team| !team.name.is_empty());
            let saved = self.workspaces.get(&id);
            let twin = ids
                .iter()
                .any(|it| *it != id && team_of(it) == team_of(&id));
            let person = known.and_then(|store| {
                let name = store.user(&store.me)?.name().to_owned();
                twin.then_some(name)
            });
            let address = match (team, saved) {
                (Some(team), _) if !team.domain.is_empty() => {
                    format!("{}.slack.com", team.domain)
                }
                (_, Some(saved)) => {
                    let url = &saved.session.base_url;
                    url.trim_start_matches("https://").to_owned()
                }
                _ => String::new(),
            };
            Some(Place {
                name: team
                    .map(|team| &team.name)
                    .or(saved.map(|s| &s.name))?
                    .clone(),
                icon: team.map_or_else(
                    || saved.and_then(|s| s.icon.clone()),
                    |team| team.icon.clone(),
                ),
                team: Id::from(team_of(&id)),
                person,
                id,
                address,
                open,
                signed_out: side.is_some_and(|side| side.engine.is_none()),
                marks: side.map(|side| side.marks).unwrap_or_default(),
            })
        });
        places.collect()
    }

    /// What the workspaces that are not open have for the user.
    pub fn side_marks(&self) -> Marks {
        let mut all = Marks::default();
        for side in &self.sides {
            all.mentions += side.marks.mentions;
            all.unread |= side.marks.unread;
        }
        all
    }

    /// Connects the saved workspaces that are not open.
    pub fn start_sides(&mut self) {
        let open = self.link.account.clone();
        for workspace in self.workspaces.list.clone() {
            let known = self.sides.iter().any(|side| side.id() == workspace.id);
            if workspace.id != open && !known {
                self.start_side(workspace);
            }
        }
    }

    fn start_side(&mut self, workspace: Workspace) {
        let mut side = Side::default();
        let store = side.store.get_mut();
        store.reset();
        store.team.id = Id::from(team_of(&workspace.id));
        store.team.name = workspace.name;
        store.team.icon = workspace.icon;
        side.link = Link::aside(workspace.id.clone(), workspace.session.clone(), true);
        side.link.copy = self.files.load_copy(&workspace.id, self.waker.clone());
        side.engine = self.start_engine(workspace.session).ok();
        self.sides.push(side);
    }

    /// Starts a test workspace that is not open.
    pub fn start_test_side(&mut self, options: &taut_mock::Options) {
        let Ok(mock) = taut_mock::Mock::start(options) else {
            return;
        };
        let session = crate::connection::test_session(&mock);
        let mut side = Side::default();
        side.store.get_mut().reset();
        side.origin = mock.url();
        side.link = Link::aside(Id::default(), session.clone(), false);
        side.engine = self.start_engine(session).ok();
        side.mock = Some(mock);
        self.sides.push(side);
    }

    /// Keeps the open workspace connected, without a view of it.
    pub fn set_aside(&mut self, tx: &mut Tx) {
        if self.engine.is_none() || self.store().team.id.is_empty() {
            return self.leave_workspace();
        }
        // A huddle goes on, but not the way to one.
        self.huddle.waits_for_dm = false;
        composer::sync::flush(self, tx);
        canvas::tick(self, f64::INFINITY, tx);
        self.save_copy();
        self.send(Cmd::WatchPresence(Vec::new()));
        self.link.rest();
        // The views that wait for these answers are gone.
        self.asks.then.retain(|_, (window, _)| window.is_some());
        let thread = match &self.pane {
            Some(Pane::Thread { channel, root }) => Some((channel.clone(), *root)),
            _ => None,
        };
        let open = self.last_channel();
        self.store_mut().rest(open.as_ref(), thread);
        let mut side = Side::default();
        side.store.get_mut().reset();
        self.swap(&mut side);
        side.count();
        self.sides.push(side);
        self.clear_views();
        messages::opened(self, tx);
    }

    /// Puts one of the workspaces that are not open in the window.
    fn bring(&mut self, mut side: Side, restore: bool, tx: &mut Tx) {
        self.swap(&mut side);
        self.link.aside = false;
        if let Some(engine) = &self.engine {
            self.pictures.connect(engine);
        }
        let (page, pane) = (std::mem::take(&mut self.page), self.pane.take());
        let split = std::mem::take(&mut self.split);
        self.in_split = false;
        if self.store().booted {
            let team = self.store().team.id.clone();
            self.plugins.workspace_ready(&team);
            settings::opened(self);
            activity::open(self);
            crate::later::open(self);
            crate::side_threads::load(self);
        }
        if !restore {
            return self.moved();
        }
        let known = |s: &Self, id: &Id| s.store().channel(id).is_some();
        match page {
            Page::Threads => self.open_threads(tx),
            Page::Canvas(_) | Page::List(_) => self.go(page, tx),
            Page::Channel(channel) if known(self, &channel) => self.open_channel(&channel, tx),
            _ => {
                let recent = self.recent.first().cloned();
                if let Some(channel) = recent.filter(|id| known(self, id)) {
                    self.open_channel(&channel, tx);
                }
            }
        }
        if self.store().booted {
            self.first_page(tx);
        }
        if let Some(Pane::Thread { channel, root }) = pane
            && self.page == Page::Channel(channel.clone())
        {
            self.open_thread(&channel, root, tx);
        }
        if let Some(pane) = split.into_iter().next_back() {
            self.open_split(pane, tx);
            self.enter_card(false);
        }
        self.moved();
    }

    pub fn open_workspace(&mut self, id: &Id, tx: &mut Tx) {
        self.enter_workspace(id, true, tx);
    }

    /// Opens a workspace. Without `restore`, no conversation opens, because opening one reads it.
    pub fn enter_workspace(&mut self, id: &Id, restore: bool, tx: &mut Tx) {
        if self.engine.is_some() && self.link.account == *id {
            return;
        }
        tx.instant();
        let known = self.sides.iter().position(|side| side.id() == *id);
        let side = known.map(|at| self.sides.remove(at));
        let side = side.filter(|side| side.engine.is_some());
        if side.is_none() && self.workspaces.get(id).is_none() {
            return;
        }
        self.set_aside(tx);
        match side {
            Some(side) => {
                self.sign_in = Default::default();
                self.bring(side, restore, tx);
            }
            None => self.open_saved(id),
        }
        self.keep_active(id);
    }

    /// Forgets a workspace that is not open.
    pub fn drop_side(&mut self, id: &Id) {
        self.sides.retain(|side| side.id() != *id);
    }

    /// Handles what arrived for the workspaces that are not open. Returns whether the window must
    /// redraw.
    pub fn poll_sides(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        let mut sides = std::mem::take(&mut self.sides);
        for side in &mut sides {
            if let Some(copy) = side.link.take_copy() {
                let open = copy.open;
                let store = side.store.get_mut();
                if !store.booted {
                    store.restore(copy.store);
                    store.rest(open.as_ref(), None);
                }
                if side.recent.is_empty() {
                    side.recent = copy.recent;
                    side.page = open.map_or(Page::Empty, Page::Channel);
                }
                changed |= side.count();
            }
            let Some(first) = side.engine.as_ref().and_then(Engine::poll) else {
                continue;
            };
            self.swap(side);
            let mut event = Some(first);
            while let Some(next) = event {
                self.aside(next, tx);
                event = self.engine.as_ref().and_then(Engine::poll);
            }
            let wanted = self.store_mut().take_wanted();
            self.send(wanted);
            self.swap(side);
            changed |= side.count();
        }
        // Handling an event can start a workspace.
        sides.append(&mut self.sides);
        self.sides = sides;
        changed
    }

    /// Follows a workspace that is not open. [`State::swap`] put it in the place of the open one.
    fn aside(&mut self, event: Event, tx: &mut Tx) {
        match &event {
            Event::Called { id, result } => {
                let result = result.clone().map_err(|error| error.to_string());
                self.answer(*id, result, tx);
                return;
            }
            Event::Upload { id, progress } => composer::uploaded(self, *id, progress, tx),
            Event::Session(session) => return self.session_changed((**session).clone()),
            Event::SignedOut(_) => {
                self.engine = None;
                let team = std::mem::take(&mut self.store_mut().team);
                self.store_mut().reset();
                self.store_mut().team = team;
                return;
            }
            _ => {}
        }
        let notice = event.clone();
        self.store_mut().apply(event, Instant::now());
        self.link.follow(&notice, tx);
        self.tell_windows(&notice);
        match &notice {
            Event::Boot(_) => {
                self.name_account();
                self.remember();
                notify::load(self);
                self.restore_windows(tx);
            }
            Event::BootAgain(_) => {
                notify::load(self);
                composer::sync::resume(self, tx);
            }
            Event::Canvas(_) | Event::CanvasFailed { .. } => canvas::landed(self, &notice, tx),
            Event::Message { channel, .. } => self.store_mut().limit(channel),
            Event::HuddleEntry { .. }
            | Event::Huddle { .. }
            | Event::HuddleInvite { .. }
            | Event::HuddleInviteGone(_) => {
                huddle::landed(self, &notice, tx);
            }
            _ => {}
        }
        composer::sync::landed(self, &notice);
        notify::landed(self, &notice);
    }

    /// Waits until the workspaces that are not open have loaded, for a snapshot.
    pub fn settle_sides(&mut self, tx: &mut Tx) {
        let limit = Instant::now() + std::time::Duration::from_secs(3);
        let waits = |s: &Self| {
            s.sides
                .iter()
                .any(|s| s.engine.is_some() && !s.store.borrow().booted)
        };
        while waits(self) && Instant::now() < limit {
            std::thread::sleep(std::time::Duration::from_millis(5));
            self.poll_sides(tx);
        }
    }

    /// Forgets what the views of a workspace showed.
    pub fn clear_views(&mut self) {
        self.page = Page::Empty;
        self.pane = None;
        self.split.clear();
        self.in_split = false;
        self.overlay = None;
        self.builder = Default::default();
        self.compose = Default::default();
        self.directory = Default::default();
        self.dms = Default::default();
        self.drafts = Default::default();
        self.files_page = Default::default();
        self.later = Default::default();
        self.search = Default::default();
        self.tabs = Default::default();
        self.unreads = Default::default();
        self.workflows = Default::default();
        self.tab = Tab::Home;
        self.tab_pages.clear();
        self.switcher = Default::default();
        self.moved();
    }
}
