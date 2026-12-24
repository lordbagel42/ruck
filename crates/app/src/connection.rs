//! Workspaces: signing in, switching between them, and what is saved for the next start.

use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use rune::{Tx, WindowPlacement};
use taut_mock::Mock;
use taut_slack::client::{Error, Session, WorkspaceToken};
use taut_slack::engine::{Cmd, Event};
use taut_slack::model::Message;
use taut_slack::{Engine, Id, trace};

use crate::persist::{Frame, Saved, Settings, Workspace};
use crate::state::{Page, Pane, State};
use crate::{notify, profile, sign_in, switcher};

/// How long a lost connection stays silent. Most come back sooner.
const PATIENCE: f64 = 2.0;
/// How long after a change the workspace's copy is written.
const COPY_AFTER: f64 = 30.0;
const STORAGE_AFTER: f64 = 1.0;
const FRAME_AFTER: f64 = 1.0;
/// How many conversations the switcher remembers, newest first.
const RECENT: usize = 100;
/// How long the first frame waits for the copy of the workspace, instead of being empty.
const HOLD: Duration = Duration::from_millis(150);
/// Slack sends the presence of at most this many people.
const PRESENCE: usize = 300;

/// The connection to one workspace.
#[derive(Default)]
pub struct Link {
    pub session: Option<Session>,
    /// The ID of the account in [`Workspaces`]. Empty until Slack said who a new one is.
    pub account: Id,
    /// Keep the workspace for the next start. Test workspaces are not kept.
    keep: bool,
    /// Another workspace is open.
    pub aside: bool,
    pub copy: Option<mpsc::Receiver<Saved>>,
    copy_due: Option<f64>,
    /// The workspace's copy is older than the store.
    pub changed: bool,
    lost_at: Option<f64>,
    /// The connection is gone for long enough that the user should know.
    pub offline: bool,
    /// The copy of the last run was read, or is about to be.
    asked_copy: bool,
    /// When it was gone, in Unix seconds.
    pub last_online: i64,
    /// Why the workspace does not load.
    pub error: Option<Error>,
    /// When the pause of notifications ends, in Unix seconds. Slack keeps it for all of the
    /// user's devices.
    pub paused: i64,
    /// Messages whose notification waits for the author's name.
    pub unnamed: Vec<(Id, Arc<Message>, Instant)>,
    presence: Vec<Id>,
    presence_for: Option<(u64, Option<Id>)>,
}

impl Link {
    /// The link of a workspace that is not open.
    pub fn aside(account: Id, session: Session, keep: bool) -> Self {
        Self {
            session: Some(session),
            account,
            keep,
            aside: true,
            ..Self::default()
        }
    }

    /// The copy, once it is read. After that it may be written again, also where there was none.
    pub fn take_copy(&mut self) -> Option<Saved> {
        let read = self.copy.as_ref()?.try_recv();
        if !matches!(read, Err(mpsc::TryRecvError::Empty)) {
            self.copy = None;
        }
        read.ok()
    }

    /// The workspace is not open any longer.
    pub fn rest(&mut self) {
        self.aside = true;
        self.copy_due = None;
        self.presence.clear();
        self.presence_for = None;
    }

    /// Notes whether there is a connection.
    pub fn follow(&mut self, event: &Event, tx: &mut Tx) {
        match event {
            Event::Boot(_) => self.error = None,
            Event::Connected { .. } => {
                self.lost_at = None;
                if std::mem::take(&mut self.offline) {
                    trace::measure("offline", 0.0);
                }
            }
            Event::Disconnected { .. } if self.lost_at.is_none() => {
                self.lost_at = Some(tx.clock());
                self.last_online = taut_slack::Ts::now().secs();
                tx.wake_after(std::time::Duration::from_secs_f64(PATIENCE));
            }
            Event::Failed { what, error } if *what == "load the workspace" => {
                self.error = Some(error.clone());
            }
            _ => {}
        }
    }
}

/// What was saved or shown last, for all workspaces together.
#[derive(Default)]
pub struct Kept {
    settings: Settings,
    storage_due: Option<f64>,
    title: String,
    title_for: Option<(u64, (u64, u64), Page)>,
    badge: u32,
    /// Where the main window is, and when that is saved.
    frame: Option<Frame>,
    /// Where a new window must be.
    pub frame_wanted: Option<Frame>,
    frame_moved: bool,
    frame_due: Option<f64>,
    /// The copy that is read while the window is made. The first frame waits for it.
    pub first_copy: Option<mpsc::Receiver<Saved>>,
    /// The channel that the first frame shows and the first poll opens.
    first_open: Option<Id>,
}

impl Kept {
    /// The next main window opens where the last one was.
    pub fn want_frame(&mut self) {
        self.frame_wanted = self.frame;
    }
}

/// The session of the default user of a test workspace.
pub fn test_session(mock: &Mock) -> Session {
    let me = mock.me();
    let plain = Session {
        base_url: mock.url(),
        token: Mock::token(&me),
        cookie: Mock::cookie(&me),
        ..Session::default()
    };
    // What a sign-in to a workspace of an organization finds.
    match mock.organization() {
        Some((organization, id)) => Session {
            token: Mock::org_token(&me),
            enterprise: Some(organization.to_owned()),
            team: Some(organization.to_owned()),
            workspace: Some(WorkspaceToken {
                id,
                token: plain.token.clone(),
            }),
            ..plain
        },
        None => plain,
    }
}

impl State {
    /// Opens what the command line asks for, or the workspace that was open last.
    pub fn start(&mut self) {
        self.kept.settings = self.settings_now();
        crate::spelling::start(self);
        if let Some(options) = self.launch.mock.take() {
            self.open_test_workspace(&options);
            if self.launch.second {
                self.start_test_side(&taut_mock::Options {
                    second: true,
                    ..options
                });
            }
        } else if let Some(session) = self.launch.session.take() {
            self.connect(session, false);
        } else {
            if let Some(id) = self.workspaces.first().cloned() {
                self.open_saved(&id);
                self.keep_active(&id);
            }
        }
    }

    /// Starts a workspace on this computer and signs in to it.
    pub fn open_test_workspace(&mut self, options: &taut_mock::Options) {
        match Mock::start(options) {
            Ok(mock) => {
                self.connect(test_session(&mock), false);
                self.shared.test_origin.replace(mock.url());
                self.mock = Some(mock);
            }
            Err(error) => self.sign_in.error = Some(error.to_string()),
        }
    }

    /// Connects to a saved workspace and shows its copy until Slack answers.
    pub fn open_saved(&mut self, id: &Id) {
        if let Some(workspace) = self.workspaces.get(id).cloned() {
            self.connect(workspace.session, true);
            self.link.account = workspace.id;
            self.link.copy = match self.kept.first_copy.take() {
                Some(copy) => self.first_copy(id, &copy),
                None => self.files.load_copy(id, self.waker.clone()),
            };
            self.link.asked_copy = true;
        }
    }

    /// Opens this workspace at the next start.
    pub fn keep_active(&mut self, id: &Id) {
        if self.workspaces.get(id).is_some() && self.workspaces.active.as_ref() != Some(id) {
            self.workspaces.active = Some(id.clone());
            self.files.save_workspaces(self.workspaces.clone());
        }
    }

    pub fn start_engine(&self, session: Session) -> Result<Engine, Error> {
        let waker = self.waker.clone();
        Engine::start(session, move || {
            if let Some(waker) = &waker {
                waker();
            }
        })
    }

    /// Signs in with a session, where no workspace is open. `keep` saves it once Slack accepts it.
    pub fn connect(&mut self, session: Session, keep: bool) {
        self.leave_workspace();
        match self.start_engine(session.clone()) {
            Ok(engine) => {
                self.pictures.connect(&engine);
                self.engine = Some(engine);
                self.sign_in = sign_in::Ui::default();
                self.link.session = Some(session);
                self.link.keep = keep;
            }
            Err(error) => {
                self.sign_in = sign_in::Ui::again(None, &error.to_string());
            }
        }
    }

    /// Closes the open workspace and forgets what belongs to it.
    pub fn leave_workspace(&mut self) {
        self.save_copy();
        self.engine = None;
        self.mock = None;
        self.shared.test_origin.take();
        self.store_mut().reset();
        self.link = Link::default();
        self.recent.clear();
        self.activity = Default::default();
        self.canvas = Default::default();
        self.lists = Default::default();
        self.asks.then.clear();
        self.clear_views();
    }

    /// Removes a workspace from Ruck. The user stays signed in to Slack elsewhere.
    pub fn forget_workspace(&mut self, id: &Id, tx: &mut Tx) {
        let open = self.link.account == *id;
        if open {
            self.link.keep = false;
            self.leave_workspace();
        }
        self.drop_side(id);
        self.workspaces.remove(id);
        self.files.forget_copy(id);
        let next = self.places().into_iter().next().map(|place| place.id);
        if open {
            self.workspaces.active = None;
            if let Some(next) = next {
                self.open_workspace(&next, tx);
            }
        }
        self.files.save_workspaces(self.workspaces.clone());
    }

    pub fn reconnect(&mut self) {
        self.link.error = None;
        self.send(Cmd::Reconnect);
    }

    /// Follows the connection. Runs after the store took the event.
    pub fn connection_changed(&mut self, event: &Event, tx: &mut Tx) {
        self.link.follow(event, tx);
        match event {
            Event::Boot(_) => {
                self.name_account();
                let account = self.link.account.clone();
                self.drop_side(&account);
                self.remember();
                if self.link.keep && !std::mem::replace(&mut self.link.asked_copy, true) {
                    self.link.copy = self.files.load_copy(&account, self.waker.clone());
                }
                self.keep_active(&account);
                self.first_page(tx);
                crate::activity::open(self);
                crate::later::open(self);
                crate::notify::load(self);
                // Only now, so that the open workspace has the network for itself.
                self.start_sides();
                self.restore_windows(tx);
                if self.link.keep && !self.prefs.seen_welcome && self.overlay.is_none() {
                    crate::settings::welcome::open(self, tx);
                }
            }
            Event::BootAgain(_) => {
                self.first_page(tx);
                crate::activity::open(self);
                crate::later::open(self);
                crate::notify::load(self);
                crate::composer::sync::resume(self, tx);
                if self.page == Page::Threads {
                    self.send(Cmd::Threads { before: None });
                }
            }
            Event::Connected { first } => {
                if !first {
                    self.pictures.retry();
                }
                self.refresh_open();
            }
            _ => {}
        }
    }

    /// Slack no longer accepts the session. The workspace stays in the list, so that the user
    /// can sign in to it again.
    pub fn signed_out(&mut self, reason: &str) {
        let address = self.link.session.take().map(|session| session.base_url);
        let test = !self.link.keep;
        // It holds what the user wrote and Slack never got.
        self.save_copy();
        self.link.keep = false;
        self.leave_workspace();
        self.sign_in = sign_in::Ui::again(address.filter(|_| !test), reason);
    }

    /// Follows what Slack changed about the session, so that it still works after a restart.
    pub fn session_changed(&mut self, session: Session) {
        self.link.session = Some(session);
        if !self.store().team.id.is_empty() {
            self.remember();
        }
    }

    /// Gives a new account its ID, now that Slack said who it is.
    pub fn name_account(&mut self) {
        if self.link.account.is_empty() {
            let store = self.shared.store.borrow();
            self.link.account = self.workspaces.id_for(&store.team.id, &store.me);
        }
    }

    /// Saves the session, now that Slack said which workspace it is.
    pub fn remember(&mut self) {
        let Some(session) = self.link.session.clone().filter(|_| self.link.keep) else {
            return;
        };
        let team = self.store().team.clone();
        let workspace = Workspace {
            id: self.link.account.clone(),
            name: team.name,
            icon: team.icon,
            session,
            user: Some(self.store().me.clone()),
        };
        if self.workspaces.get(&workspace.id) != Some(&workspace) {
            self.workspaces.put(workspace);
            self.files.save_workspaces(self.workspaces.clone());
        }
    }

    /// Opens a conversation if none is open, or if the open one is gone.
    pub fn first_page(&mut self, tx: &mut Tx) {
        let first = {
            let store = self.store();
            let gone = match &self.page {
                Page::Empty => true,
                Page::Channel(id) => store.channel(id).is_none(),
                _ => false,
            };
            let mut mine: Vec<_> = store.channels().filter(|c| c.is_member).collect();
            mine.sort_by(|a, b| a.name.cmp(&b.name));
            mine.iter()
                .find(|channel| channel.name == "general")
                .or_else(|| mine.iter().find(|channel| !channel.is_dm()))
                .or(mine.first())
                .filter(|_| gone)
                .map(|channel| channel.id.clone())
        };
        let gone = |pane: &Pane| {
            let (Pane::Channel(id) | Pane::Thread { channel: id, .. }) = pane else {
                return false;
            };
            self.store().channel(id).is_none()
        };
        if self.split.last().is_some_and(gone) {
            self.close_split(tx);
        }
        if let Some(first) = first {
            self.enter_card(false);
            self.page = Page::Empty;
            self.open_channel(&first, tx);
        }
    }

    /// Loads what the open views missed while there was no connection.
    fn refresh_open(&mut self) {
        let page = match &self.page {
            Page::Channel(channel) => Some(Pane::Channel(channel.clone())),
            _ => None,
        };
        let shown = [page, self.pane.clone(), self.split.last().cloned()];
        let held = self.store().held.clone();
        let held = held.into_iter().map(|(channel, root)| match root {
            Some(root) => Pane::Thread { channel, root },
            None => Pane::Channel(channel),
        });
        for pane in shown.into_iter().flatten().chain(held) {
            let cmd = match pane {
                Pane::Channel(channel) => self.store_mut().open(&channel),
                Pane::Thread { channel, root } => self.store_mut().open_thread(&channel, root),
                _ => continue,
            };
            self.send(cmd);
        }
    }

    /// Puts a conversation first in the list of recent ones.
    pub fn visited(&mut self, channel: &Id) {
        self.recent.retain(|id| id != channel);
        self.recent.insert(0, channel.clone());
        self.recent.truncate(RECENT);
    }

    /// Work that belongs to no event: timers, saving and the window's title. Returns whether
    /// the window must redraw.
    pub fn tick(&mut self, now: f64, tx: &mut Tx) -> bool {
        let mut changed = sign_in::poll(self, tx) | notify::poll(self, tx);
        changed |= switcher::poll(self, now, tx) | self.take_copy(tx);
        changed |= crate::menus::poll(self);
        if self.link.lost_at.is_some_and(|at| now >= at + PATIENCE) && !self.link.offline {
            self.link.offline = true;
            trace::measure("offline", 1.0);
            changed = true;
        }
        changed |= crate::activity::tick(self, now, tx) | crate::later::tick(self, now, tx);
        crate::directory::tick(self, now, tx);
        crate::files::tick(self, now, tx);
        crate::documents::existing::tick(self, now, tx);
        crate::workflows::tick(self, now, tx);
        self.tick_windows();
        crate::desktop::tick(self);
        changed |= crate::routes::tick(self, now, tx);
        changed |= crate::downloads::tick(self, now, tx);
        self.save(now, tx);
        self.watch_presence();
        let version = (self.store().sidebar_version, self.look(), self.page.clone());
        if self.kept.title_for.as_ref() != Some(&version) {
            self.kept.title_for = Some(version);
            let title = self.title();
            if title != self.kept.title {
                tx.set_title(title.clone());
                self.kept.title = title;
            }
        }
        let badge = self.store().total_mentions() + self.side_marks().mentions;
        if badge != std::mem::replace(&mut self.kept.badge, badge) {
            // Only some systems can show a number on the app's icon.
            rune::taskbar::set_app_badge(Some(badge)).ok();
        }
        changed
    }

    /// Fills the window before its first frame. Gives the read to wait for if this one is late.
    fn first_copy(
        &mut self,
        id: &Id,
        copy: &mpsc::Receiver<Saved>,
    ) -> Option<mpsc::Receiver<Saved>> {
        match copy.recv_timeout(HOLD) {
            Ok(copy) => {
                let open = self.restore(copy)?;
                self.page = Page::Channel(open.clone());
                self.pane = self.trail.pane_beside(&self.page);
                self.moved();
                self.kept.first_open = Some(open);
                None
            }
            // A late read wakes nobody, so another one does it.
            Err(_) => self.files.load_copy(id, self.waker.clone()),
        }
    }

    /// Fills the window from the last run.
    fn take_copy(&mut self, tx: &mut Tx) -> bool {
        if let Some(open) = self.kept.first_open.take() {
            self.open_first(&open, tx);
            return true;
        }
        let Some(copy) = self.link.take_copy() else {
            return false;
        };
        tx.instant();
        if let Some(open) = self.restore(copy) {
            self.open_first(&open, tx);
        }
        true
    }

    /// Opens what the last run showed, or else its channel.
    fn open_first(&mut self, open: &Id, tx: &mut Tx) {
        if !self.resume_place(tx) {
            self.pane = None;
            self.open_channel(open, tx);
        }
    }

    /// Puts the copy in the store, unless the network was faster.
    /// Gives the channel to open, if no page is open.
    fn restore(&mut self, copy: Saved) -> Option<Id> {
        if self.recent.is_empty() {
            self.recent = copy.recent;
        }
        if self.store().booted {
            self.store_mut().restore_unsent(copy.store);
            return None;
        }
        self.store_mut().restore(copy.store);
        self.trail.resume(copy.trail);
        let known = |open: &Id| self.store().channel(open).is_some();
        copy.open
            .filter(|open| self.page == Page::Empty && known(open))
    }

    fn settings_now(&self) -> Settings {
        Settings {
            app: self.prefs.clone(),
            plugins: self.plugins.settings.clone(),
        }
    }

    /// Starts to write what changed. A thread does the work.
    fn save(&mut self, now: f64, tx: &mut Tx) {
        if self.prefs != self.kept.settings.app
            || self.plugins.settings != self.kept.settings.plugins
        {
            self.kept.settings = self.settings_now();
            self.files.save_settings(self.kept.settings.clone());
        }
        let moved = std::mem::take(&mut self.kept.frame_moved);
        if due(&mut self.kept.frame_due, moved, now, FRAME_AFTER, tx) {
            self.save_frame();
        }
        let dirty = self.shared.storage.borrow().dirty;
        if due(&mut self.kept.storage_due, dirty, now, STORAGE_AFTER, tx) {
            self.save_storage();
        }
        let live = self.link.keep && self.link.copy.is_none();
        let changed = live && self.link.copy_due.is_none() && self.link.changed;
        if due(&mut self.link.copy_due, changed, now, COPY_AFTER, tx) {
            self.save_copy();
        }
    }

    fn save_storage(&mut self) {
        let mut storage = self.shared.storage.borrow_mut();
        if std::mem::take(&mut storage.dirty) {
            self.files.save_storage(storage.data.clone());
        }
    }

    pub fn save_copy(&mut self) {
        if self.link.keep && self.link.changed && self.store().booted {
            self.link.changed = false;
            self.files.save_copy(&self.link.account, || Saved {
                open: self.last_channel(),
                recent: self.recent.clone(),
                trail: self.trail.clone(),
                store: self.store().snapshot(),
            });
        }
    }

    /// The open conversation, or the one that was open last.
    pub fn last_channel(&self) -> Option<Id> {
        match &self.page {
            Page::Channel(channel) => Some(channel.clone()),
            _ => self.recent.first().cloned(),
        }
    }

    /// The app closes. Waits until everything is saved.
    pub fn quit(&mut self) {
        // The new build has the files already.
        if self.handover.is_some() {
            return;
        }
        // What the main window shows is what the next start opens.
        crate::windows::leave(self, None);
        self.quits();
        crate::downloads::quit(self);
        self.save_now();
        self.files.finish();
        trace::finish();
        crate::update::quit();
    }

    /// Saves what else waits for a timer.
    pub fn save_now(&mut self) {
        self.save_storage();
        self.save_frame();
        self.save_copy();
    }

    pub fn on_placement(&mut self, at: WindowPlacement, tx: &mut Tx) -> bool {
        if let Some(frame) = self.kept.frame_wanted.take() {
            frame.put_back(&at, tx);
        }
        self.kept.frame = Some(at.into());
        self.kept.frame_moved = true;
        false
    }

    fn save_frame(&mut self) {
        if let Some(frame) = self.kept.frame {
            self.files.save_frame(frame);
        }
    }

    /// Asks Slack for the presence of the people whose dot is on the screen.
    fn watch_presence(&mut self) {
        let mut open = self.split.last().into_iter().chain(&self.pane);
        let of_pane = open.find_map(|pane| match pane {
            Pane::Profile(user) => Some(user),
            _ => None,
        });
        let profile = profile::person(self).or(of_pane).cloned();
        let version = Some((self.store().order_version, profile.clone()));
        if self.link.presence_for == version || !self.store().booted {
            return;
        }
        let mut people: Vec<Id> = {
            let store = self.store();
            let sections = store.sidebar();
            let direct = sections.iter().flat_map(|section| &section.channels);
            direct
                .filter_map(|id| store.channel(id)?.user.clone())
                .chain(profile)
                .chain([store.me.clone()])
                .take(PRESENCE)
                .collect()
        };
        people.sort_unstable();
        people.dedup();
        self.link.presence_for = version;
        if people != self.link.presence {
            self.link.presence.clone_from(&people);
            self.send(Cmd::WatchPresence(people));
        }
    }

    /// The name of the open page.
    pub fn page_name(&self) -> String {
        let store = self.store();
        match &self.page {
            Page::Channel(id) => match store.channel(id) {
                Some(channel) if channel.is_dm() => self.channel_name(id).to_string(),
                Some(_) => format!("#{}", self.channel_name(id)),
                None => String::new(),
            },
            Page::Canvas(id) => self.canvas.title(id).unwrap_or("Canvas").to_owned(),
            Page::List(id) => self.lists.title(id).unwrap_or("List").to_owned(),
            Page::Thread { channel, .. } => {
                format!("Thread in {}", crate::ui::place_name(self, channel))
            }
            Page::Threads => "Threads".to_owned(),
            Page::Search => "Search".to_owned(),
            Page::Browse => "Directories".to_owned(),
            Page::Compose => "New message".to_owned(),
            Page::Drafts => "Drafts & sent".to_owned(),
            Page::Files => "Files".to_owned(),
            Page::Unreads => "All unreads".to_owned(),
            Page::Workflows => "Workflows".to_owned(),
            Page::Workflow(_) | Page::Runs(_) => "Workflow Builder".to_owned(),
            Page::Apps => "Apps".to_owned(),
            Page::Huddles => "Huddles".to_owned(),
            Page::Saved => "Saved".to_owned(),
            Page::Blank => String::new(),
            Page::Empty => String::new(),
        }
    }

    fn title(&self) -> String {
        let store = self.store();
        if self.engine.is_none() || store.team.name.is_empty() {
            return "Ruck".to_owned();
        }
        let page = self.page_name();
        let count = match (store.total_mentions(), store.any_unread()) {
            (0, false) => String::new(),
            (0, true) => "• ".to_owned(),
            (mentions, _) => format!("({mentions}) "),
        };
        let dash = if page.is_empty() { "" } else { " – " };
        format!("{count}{page}{dash}{}", store.team.name)
    }
}

/// A timer that starts when something changed. Returns true when it is time to act.
fn due(timer: &mut Option<f64>, changed: bool, now: f64, wait: f64, tx: &mut Tx) -> bool {
    match *timer {
        Some(at) if now >= at => {
            *timer = None;
            true
        }
        None if changed => {
            *timer = Some(now + wait);
            tx.wake_at(now + wait);
            false
        }
        _ => false,
    }
}
