//! What the app knows and what the window shows. Events from the network land in `State::poll`.
//!
//! The store sits in a `RefCell` that plugins also read. Never hold a mutable borrow of it while
//! you call a plugin: take what you need, drop the borrow, then call.

use std::cell::{Cell, Ref, RefCell, RefMut};
use std::rc::Rc;
use std::time::{Duration, Instant};

use ruck_mock::Mock;
use ruck_plugins::{Action, Open, Plugins, Shared};
use ruck_slack::engine::{Cmd, Event, Outgoing, Source};
use ruck_slack::{Engine, Id, Part, Store, Ts, otel, store};
use rune::{KeyEvent, Tx, Waker};
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::connection::{Kept, Link};
use crate::images::Pictures;
use crate::launch::{self, Launch};
use crate::notify::Notifier;
use crate::overlay::Overlay;
use crate::persist::{self, Files, Prefs, Workspaces};
use crate::sides::Side;
use crate::trail::Trail;
use crate::{
    activity, blocks, builder, canvas, channel_tabs, compose, composer, create, details, directory,
    dms, documents, drafts, emoji_add, emoji_picker, file_sections, files, gifs, huddle, invite,
    later, lists, log, menus, messages, notify, overlay, plugin_ui, profile, search, section_share,
    sections, settings, sidebar, sign_in, sweep, switcher, times, unreads, windows, workflows,
};

/// What the middle of the window shows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Page {
    #[default]
    Empty,
    Channel(Id),
    /// A thread that has a window of its own.
    Thread {
        channel: Id,
        root: Ts,
    },
    Threads,
    Search,
    Browse,
    /// The page that starts a message to people of the user's choice.
    Compose,
    Drafts,
    /// The files that the sidebar's list names.
    Files,
    Canvas(Id),
    List(Id),
    /// Every unread message, by conversation.
    Unreads,
    /// The huddles that run and those that are over.
    Huddles,
    Workflows,
    /// The builder with a workflow.
    Workflow(String),
    /// The activity log of a workflow.
    Runs(String),
    Apps,
    /// What the user keeps for later.
    Saved,
    /// Nothing is picked yet in a tab's list.
    Blank,
}

/// A tab of the rail. It picks what the sidebar shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Tab {
    #[default]
    Home,
    Dms,
    Activity,
    Files,
    Later,
    /// Workflows and apps.
    Tools,
}

/// What the side pane or the split card shows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Pane {
    /// A conversation with its header and tabs. Only the split card shows it.
    Channel(Id),
    Thread {
        channel: Id,
        root: Ts,
    },
    Profile(Id),
    /// The people and the channels of a user group.
    Group(Id),
    Canvas(Id),
    /// Every keyboard shortcut.
    Shortcuts,
    Help,
    /// The comments on a canvas.
    Comments(Id),
    /// The old versions of a canvas or list.
    Versions(Id),
    /// A list beside a conversation.
    List(Id),
    /// An item of a list.
    Item {
        list: Id,
        record: String,
    },
    /// What people changed in an item of a list.
    Edits {
        list: Id,
        record: String,
    },
    /// A to-do that the user wrote, by its ID, or a new one.
    Todo(Option<String>),
}

pub struct State {
    pub shared: Rc<Shared>,
    pub engine: Option<Engine>,
    pub plugins: Plugins,
    pub pictures: Rc<Pictures>,
    pub plugin_ui: plugin_ui::Ui,

    pub tab: Tab,
    /// The page that each other tab showed last.
    pub tab_pages: FxHashMap<Tab, (Page, Option<Pane>)>,
    pub page: Page,
    pub pane: Option<Pane>,
    /// What the split card shows, after what it showed before. Empty while it is closed.
    pub split: Vec<Pane>,
    /// The user pressed last in the split card, so what opens next opens there.
    pub in_split: bool,
    /// The user drags a channel over the place that opens it in the split card.
    pub split_over: bool,
    /// Whether the views draw the split card now. See [`State::is_split`].
    drawn: Cell<Option<bool>>,
    /// How wide the page and the split card are now.
    pub card_width: [Cell<f32>; 3],
    /// The size of the window that shows this state.
    pub window: Cell<(f32, f32)>,
    /// Whether the main window is in full screen.
    pub full_screen: Cell<bool>,
    /// The side pane takes all the room of the main card.
    pub pane_alone: Cell<bool>,
    /// What the side pane showed before it closed.
    pub closed_pane: Option<Pane>,
    pub overlay: Option<Overlay>,
    pub window_focused: bool,

    /// The app's own settings. A change here is saved.
    pub prefs: Prefs,
    pub files: Files,
    /// Every workspace the user signed in to.
    pub workspaces: Workspaces,
    pub link: Link,
    /// The other workspaces that are connected.
    pub sides: Vec<Side>,
    /// The windows beside the main one.
    pub windows: windows::Ui,
    /// The window that waits for a direct message to open.
    dm_window: Option<String>,
    pub kept: Kept,
    pub desktop: crate::desktop::Ui,
    /// A newer build runs at the next start.
    pub update_ready: bool,
    /// When the user last did something in a window.
    pub touched: f64,
    /// A newer build starts and takes the place of this process.
    pub handover: Option<crate::handover::Handover>,
    /// This process is the newer build, and the page of the older one still lies over its own.
    pub arrival: Option<crate::handover::Arrival>,
    pub routes: crate::routes::Ui,
    pub spelling: crate::spelling::Ui,
    pub downloads: crate::downloads::Ui,
    pub notifier: Notifier,
    pub simple: crate::simple::Ui,
    pub peek: Option<crate::peek::Peek>,
    pub focus: crate::focus::Ui,
    /// Conversations the user opened, newest first.
    pub recent: Vec<Id>,
    pub trail: Trail,

    pub activity: activity::Ui,
    pub blocks: blocks::Ui,
    pub builder: builder::Ui,
    pub compose: compose::Ui,
    pub create: create::Ui,
    pub canvas: canvas::Ui,
    pub documents: documents::Ui,
    pub composer: composer::Ui,
    pub drafts: drafts::Ui,
    pub files_page: files::Ui,
    pub huddles: crate::huddles_page::Ui,
    pub gifs: gifs::Ui,
    pub huddle: huddle::Ui,
    pub later: later::Ui,
    pub lists: lists::Ui,
    pub invite: invite::Ui,
    pub admin: crate::channel_admin::Ui,
    pub sections: sections::Ui,
    pub section_share: section_share::Ui,
    pub mobile: crate::mobile::Ui,
    pub sweep: sweep::Ui,
    /// The tabs of the main card and of the split card.
    pub tabs: [channel_tabs::Ui; 2],
    pub unreads: unreads::Ui,
    pub emoji_add: emoji_add::Ui,
    pub workflows: workflows::Ui,
    pub emoji_picker: emoji_picker::Ui,
    pub details: details::Ui,
    pub directory: directory::Ui,
    pub dms: dms::Ui,
    pub menus: menus::Ui,
    pub messages: messages::Ui,
    pub overlays: overlay::Ui,
    pub profile: profile::Ui,
    pub help: crate::help::Ui,
    pub feedback: crate::feedback::Ui,
    pub search: search::Ui,
    pub settings: settings::Ui,
    pub news: crate::whats_new::Ui,
    pub sidebar: sidebar::Ui,
    pub sign_in: sign_in::Ui,
    pub switcher: switcher::Ui,
    pub times: times::Ui,

    pub launch: Launch,
    pub started: launch::Start,
    pub mock: Option<Mock>,
    pub waker: Option<Waker>,
    pub names: RefCell<Names>,
    /// What a `--scene` does once the workspace is loaded.
    pub scene: Option<fn(&mut State, &mut Tx)>,
    settled: bool,
    pub asks: Asks,
}

/// What to do with an answer from Slack.
pub type Then = Box<dyn FnOnce(&mut State, Result<serde_json::Value, String>, &mut Tx)>;

/// The calls whose answers the views wait for.
#[derive(Default)]
pub struct Asks {
    last: u64,
    /// Each with the window that asked.
    pub then: FxHashMap<u64, (Option<String>, Then)>,
}

/// The plugins number their own calls from 1, so the app starts far above them.
const FIRST_ASK: u64 = 1 << 60;

/// Display names after plugins had their say.
#[derive(Default)]
pub struct Names {
    version: (u64, u64),
    users: FxHashMap<Id, Rc<str>>,
    /// Channels also change their names, which `channels_version` counts.
    order: u64,
    channels: FxHashMap<Id, Rc<str>>,
}

impl State {
    pub fn new(launch: Launch) -> Self {
        // The window does not exist yet, so reading these small files holds nothing up.
        let folder = launch.folder();
        let plugin_folder = folder.as_deref().and_then(persist::plugin_folder);
        let log_folder = folder.as_ref().map(|folder| folder.join("log"));
        let files = Files::new(folder);
        let mut saved = files.settings();
        crate::downloads::restore(&mut saved.app.downloads);
        log::start(&launch, log_folder, &mut saved.app);
        let shared = Rc::new(Shared::new(Rc::default()));
        shared.storage.borrow_mut().data = files.storage();
        let pictures = Rc::new(Pictures::default());
        rune::marks::mark("plugins");
        let plugins = Plugins::new(
            shared.clone(),
            saved.plugins,
            plugin_ui::BUNDLED,
            plugin_folder,
            plugin_ui::options(shared.clone(), pictures.clone()),
        );
        rune::marks::mark("plugins.done");
        Self {
            shared,
            engine: None,
            plugins,
            pictures,
            plugin_ui: plugin_ui::Ui::default(),
            tab: Tab::default(),
            tab_pages: FxHashMap::default(),
            page: Page::default(),
            pane: None,
            split: Vec::new(),
            in_split: false,
            split_over: false,
            drawn: Cell::default(),
            card_width: Default::default(),
            window: Cell::default(),
            full_screen: Cell::default(),
            pane_alone: Cell::default(),
            closed_pane: None,
            overlay: None,
            window_focused: true,
            prefs: saved.app,
            workspaces: files.workspaces(),
            files,
            link: Link::default(),
            sides: Vec::new(),
            windows: windows::Ui::default(),
            dm_window: None,
            kept: Kept::default(),
            desktop: Default::default(),
            update_ready: false,
            touched: 0.0,
            handover: None,
            arrival: None,
            routes: Default::default(),
            spelling: Default::default(),
            downloads: Default::default(),
            notifier: Notifier::default(),
            simple: Default::default(),
            peek: None,
            focus: Default::default(),
            recent: Vec::new(),
            trail: Trail::default(),
            activity: activity::Ui::default(),
            blocks: blocks::Ui::default(),
            builder: builder::Ui::default(),
            compose: compose::Ui::default(),
            create: create::Ui::default(),
            canvas: canvas::Ui::default(),
            documents: documents::Ui::default(),
            composer: composer::Ui::default(),
            drafts: drafts::Ui::default(),
            files_page: files::Ui::default(),
            huddles: Default::default(),
            gifs: gifs::Ui::default(),
            huddle: huddle::Ui::default(),
            later: later::Ui::default(),
            lists: lists::Ui::default(),
            invite: invite::Ui::default(),
            admin: crate::channel_admin::Ui::default(),
            sections: sections::Ui::default(),
            section_share: section_share::Ui::default(),
            mobile: crate::mobile::Ui::default(),
            sweep: sweep::Ui::default(),
            tabs: Default::default(),
            unreads: unreads::Ui::default(),
            workflows: workflows::Ui::default(),
            asks: Asks::default(),
            emoji_add: emoji_add::Ui::default(),
            emoji_picker: emoji_picker::Ui::default(),
            details: details::Ui::default(),
            directory: directory::Ui::default(),
            dms: dms::Ui::default(),
            menus: menus::Ui::default(),
            messages: messages::Ui::default(),
            overlays: overlay::Ui::default(),
            profile: profile::Ui::default(),
            help: crate::help::Ui::default(),
            feedback: crate::feedback::Ui::default(),
            search: search::Ui::default(),
            settings: settings::Ui::default(),
            news: Default::default(),
            sidebar: sidebar::Ui::default(),
            sign_in: sign_in::Ui::default(),
            switcher: switcher::Ui::default(),
            times: times::Ui::default(),
            started: launch::Start::default(),
            launch,
            mock: None,
            waker: None,
            names: RefCell::default(),
            scene: None,
            settled: !rune::is_headless(),
        }
    }

    pub fn setup(&mut self, waker: Waker) {
        self.pictures.set_waker(waker.clone());
        self.plugins.set_waker(waker.clone());
        self.waker = Some(waker);
        notify::start(self);
        self.start();
    }

    // ---- connection ----

    pub fn store(&self) -> Ref<'_, Store> {
        self.shared.store.borrow()
    }

    pub fn store_mut(&self) -> RefMut<'_, Store> {
        self.shared.store.borrow_mut()
    }

    pub fn send(&self, cmd: impl Into<Option<Cmd>>) {
        if let (Some(engine), Some(cmd)) = (&self.engine, cmd.into()) {
            log::cause().run(|| engine.send(cmd));
        }
    }

    /// Keeps what to do with the answer to a call, and names the call.
    fn expect(
        &mut self,
        then: impl FnOnce(&mut Self, Result<serde_json::Value, String>, &mut Tx) + 'static,
    ) -> u64 {
        self.asks.last += 1;
        let id = FIRST_ASK + self.asks.last;
        let window = self.window_key();
        self.asks.then.insert(id, (window, Box::new(then)));
        id
    }

    /// Does what waited for this answer, in the window that asked. Returns the answer if nothing
    /// waited.
    pub fn answer(
        &mut self,
        id: u64,
        result: Result<serde_json::Value, String>,
        tx: &mut Tx,
    ) -> Option<Result<serde_json::Value, String>> {
        let Some((window, then)) = self.asks.then.remove(&id) else {
            return Some(result);
        };
        self.post(window.as_deref(), move |s, tx| then(s, result, tx), tx);
        None
    }

    /// Calls a method of Slack's Web API and gives the answer to `then` on the UI thread.
    pub fn ask(
        &mut self,
        method: &str,
        params: Vec<(&str, String)>,
        then: impl FnOnce(&mut Self, Result<serde_json::Value, String>, &mut Tx) + 'static,
    ) {
        let id = self.expect(then);
        self.send(Cmd::Call {
            id,
            plugin: false,
            method: method.to_owned(),
            params: params
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
        });
    }

    /// The same for a method of the user's session, such as the one that ends it.
    pub fn ask_account(
        &mut self,
        method: &'static str,
        params: Vec<(&'static str, String)>,
        then: impl FnOnce(&mut Self, Result<serde_json::Value, String>, &mut Tx) + 'static,
    ) {
        let id = self.expect(then);
        self.send(Cmd::CallAccount { id, method, params });
    }

    /// Asks for a meeting of the user alone, which tests the way to Slack's media servers.
    pub fn ask_for_trial(
        &mut self,
        then: impl FnOnce(&mut Self, Result<serde_json::Value, String>, &mut Tx) + 'static,
    ) {
        let id = self.expect(then);
        self.send(Cmd::TryHuddles { id });
    }

    /// The same with a file: the name of its field, its own name, and its bytes.
    pub fn ask_with_file(
        &mut self,
        method: &'static str,
        params: Vec<(&str, String)>,
        (field, name, file): (&'static str, String, Source),
        then: impl FnOnce(&mut Self, Result<serde_json::Value, String>, &mut Tx) + 'static,
    ) {
        let id = self.expect(then);
        self.send(Cmd::CallWithFile {
            id,
            method,
            params: params
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
            field,
            name,
            file,
        });
    }

    /// Waits for the network to go quiet, so that a snapshot shows a loaded workspace.
    pub fn settle(&mut self, tx: &mut Tx) {
        for _ in 0..500 {
            let quiet = Duration::from_millis(if self.store().booted { 150 } else { 3000 });
            self.store().want_everyone();
            workflows::tick(self, 0.0, tx);
            messages::load_linked(self);
            documents::load_titles(self);
            let wanted = self.store_mut().take_wanted();
            self.send(wanted);
            let Some(event) = self.engine.as_ref().and_then(|engine| engine.wait(quiet)) else {
                break;
            };
            self.apply(event, tx);
        }
        self.settle_sides(tx);
    }

    pub fn poll(&mut self, now: f64, tx: &mut Tx) -> bool {
        if self.handover.is_some() {
            crate::handover::poll(self, now, tx);
            return false;
        }
        if self.in_window() {
            return windows::poll(self, now, tx);
        }
        if !self.settled {
            self.settled = true;
            self.settle(tx);
            if let Some(scene) = self.scene.take() {
                scene(self, tx);
                self.settle(tx);
            }
        }
        self.started.tell(self.launch.times);
        log::tick();
        let mut changed = self.plugins.poll(now, tx);
        while let Some((event, cause)) = self.engine.as_ref().and_then(Engine::next) {
            log::change(cause, || self.apply(event, tx));
            changed = true;
        }
        changed |= self.poll_sides(tx);
        for (plugin, action) in self.plugins.take_actions() {
            self.act(&plugin, action, tx);
            changed = true;
        }
        changed |= self.tick(now, tx);
        settings::sync(self, tx);
        changed |= overlay::tick(self, now, tx);
        changed |= crate::handover::tick(self, now, tx);
        changed |= crate::feedback::tick(self, now, tx);
        changed |= composer::tick(self, now, tx);
        changed |= emoji_picker::tick(self, now);
        changed |= canvas::tick(self, now, tx);
        changed |= lists::tick(self);
        changed |= settings::tick(self, tx);
        changed |= huddle::tick(self, now, tx);
        changed |= crate::huddles_page::tick(self, now, tx);
        gifs::tick(self, now);
        let expiry = {
            let mut store = self.store_mut();
            store.expire_typing(Instant::now())
        };
        if let Some(at) = expiry {
            tx.wake_at(now + at.saturating_duration_since(Instant::now()).as_secs_f64());
        }
        changed |= messages::poll(self, now, tx);
        // Views name the users they miss while they draw, so this asks once per batch.
        let wanted = {
            let mut store = self.store_mut();
            if store.on_want.is_none() {
                store.on_want.clone_from(&self.waker);
            }
            store.take_wanted()
        };
        let waits = wanted.is_some() && rune::is_headless() && !cfg!(test);
        self.send(wanted);
        if waits {
            // A snapshot shows what its own first frames asked for, too.
            self.settle(tx);
            changed = true;
        }
        self.note_place(tx);
        crate::handover::watch(self, now, tx);
        changed
    }

    /// The store owns the bulk data. Views read those lists from the store after the
    /// event lands, and plugins only need the team ID from Boot. Copying a whole
    /// directory here would allocate once per name on the UI thread.
    pub(crate) fn record_event(&self, event: Event) -> Event {
        let notice = match &event {
            Event::Boot(boot) => Event::Boot(Box::new(ruck_slack::model::Boot {
                team: boot.team.clone(),
                ..Default::default()
            })),
            Event::BootAgain(_) => Event::BootAgain(Default::default()),
            Event::Users(_) => Event::Users(Vec::new()),
            Event::Channels(_) => Event::Channels(Vec::new()),
            Event::Counts(_) => Event::Counts(Vec::new()),
            Event::Emoji(_) => Event::Emoji(Default::default()),
            Event::Previews(_) => Event::Previews(Vec::new()),
            _ => event.clone(),
        };
        self.store_mut().apply(event, Instant::now());
        notice
    }

    pub(crate) fn apply(&mut self, event: Event, tx: &mut Tx) {
        // Data that arrives must not slide into place.
        tx.instant();
        // A message that the user just took back stays under its red light for a moment.
        if let Event::Deleted { channel, ts } = &event
            && messages::holds(self, channel, *ts)
        {
            return;
        }
        let composing = compose::landed(self, &event, tx);
        match &event {
            Event::Search { .. } => search::landed(self, &event),
            Event::View { .. } => blocks::landed(self, &event, tx),
            Event::DmOpened(channel) if !composing => {
                let (window, channel) = (self.dm_window.take(), channel.clone());
                self.post(
                    window.as_deref(),
                    move |s, tx| s.open_channel(&channel, tx),
                    tx,
                );
            }
            // This one repeats until it works, so the window shows it in place of the messages.
            Event::Failed { what, .. } if *what == "load the workspace" => {}
            Event::Failed { what, error } if canvas::is_refused(what, error) => {
                canvas::refused(self, tx);
            }
            Event::Failed { what, error } => {
                self.toast(format!("Could not {what}. {error}"), tx);
            }
            Event::Session(session) => return self.session_changed((**session).clone()),
            Event::SignedOut(reason) => {
                self.signed_out(&reason.clone());
                return;
            }
            Event::Notice(text) => self.toast(text.clone(), tx),
            Event::Upload { id, progress } => composer::uploaded(self, *id, progress, tx),
            Event::Called { id, result } => {
                let result = result.clone().map_err(|error| error.to_string());
                let Some(result) = self.answer(*id, result, tx) else {
                    return;
                };
                self.plugins.finish(*id, result);
            }
            Event::Fetched { id, result } => {
                let result = match result {
                    Ok(got) => Ok(serde_json::json!({"status": got.status, "body": got.body})),
                    Err(error) => Err(error.to_string()),
                };
                self.plugins.finish(*id, result);
            }
            _ => {}
        }
        let notice = self.record_event(event);
        settings::landed(self, &notice, tx);
        self.link.changed |= !matches!(notice, Event::Typing { .. } | Event::Presence { .. });
        self.connection_changed(&notice, tx);
        messages::landed(self, &notice, tx);
        self.tell_windows(&notice);
        canvas::landed(self, &notice);
        composer::sync::landed(self, &notice);
        lists::landed(self, &notice);
        huddle::landed(self, &notice, tx);
        notify::landed(self, &notice);
        activity::landed(self, &notice, tx);
        crate::dms::landed(self, &notice, tx);
        later::landed(self, &notice);
        crate::side_threads::landed(self, &notice);
        self.plugins.notice(&notice);
    }

    /// Does what a plugin asked for.
    fn act(&mut self, plugin: &Rc<str>, action: Action, tx: &mut Tx) {
        // A request has a span of its own.
        if !matches!(action, Action::Slack { .. } | Action::Fetch { .. }) {
            otel::event("plugin", |span| {
                span.set("plugin", &**plugin).debug("action", &action);
            });
        }
        match action {
            Action::Toast(text) => self.toast(text, tx),
            Action::Copy(text) => tx.copy(text),
            Action::OpenUrl(url) => self.open_url(&url, tx),
            Action::OpenChannel(channel) => self.open_channel(&channel, tx),
            Action::OpenThread(channel, root, at) => {
                self.open_thread(&channel, root, tx);
                if let Some(at) = at {
                    messages::thread::show(self, &channel, root, at, tx);
                }
            }
            Action::OpenMessage(channel, ts) => self.open_message(&channel, ts, tx),
            Action::OpenProfile(user) => self.open_profile(&user, tx),
            Action::Send {
                channel,
                text,
                thread,
            } => self.send_text(channel, thread, text),
            Action::React { channel, ts, name } => self.react(&channel, ts, &name),
            Action::Join(channel) => self.send(Cmd::Join(channel)),
            Action::MarkRead(channel) => {
                let cmd = self.store_mut().mark_read(&channel);
                self.send(cmd);
            }
            Action::Insert(text) => composer::insert(self, &text, tx),
            Action::Fill(open, text) => composer::fill(self, open, &text),
            Action::ClearBox(open) => composer::empty(self, open),
            Action::Modal(modal) => {
                let plugin = plugin.clone();
                // A plugin's next dialog takes the place of its last one.
                if matches!(self.overlay, Some(Overlay::Plugin { .. })) {
                    overlay::close(self, tx);
                }
                overlay::push(self, Overlay::Plugin { plugin, modal });
            }
            Action::Menu(choices) => plugin_ui::menu(self, plugin, choices, tx),
            Action::CloseModal => {
                if matches!(self.overlay, Some(Overlay::Plugin { .. })) {
                    overlay::close(self, tx);
                }
            }
            Action::Slack {
                request,
                method,
                params,
            } => self.send(Cmd::Call {
                plugin: true,
                id: request,
                method,
                params,
            }),
            Action::Fetch { request, fetch } => self.send(Cmd::Fetch { id: request, fetch }),
        }
    }

    // ---- navigation ----

    /// Tells the store and the plugins where the user is now.
    pub fn moved(&mut self) {
        let (channel, thread) = if self.in_split {
            let mut shown = self.split.iter().rev();
            match shown.next() {
                Some(Pane::Thread { channel, root }) => (Some(channel), Some(*root)),
                // A profile or a canvas belongs to the conversation that it was opened from.
                top => {
                    let mut all = top.into_iter().chain(shown);
                    let channel = all.find_map(|pane| match pane {
                        Pane::Channel(channel) | Pane::Thread { channel, .. } => Some(channel),
                        _ => None,
                    });
                    (channel, None)
                }
            }
        } else {
            let channel = match &self.page {
                Page::Channel(channel) | Page::Thread { channel, .. } => Some(channel),
                _ => None,
            };
            let thread = match (&self.pane, &self.page) {
                (Some(Pane::Thread { root, .. }), _) | (_, Page::Thread { root, .. }) => {
                    Some(*root)
                }
                _ => None,
            };
            (channel, thread)
        };
        let open = Open {
            channel: channel.cloned(),
            thread,
        };
        if *self.shared.open.borrow() != open {
            self.shared.open.replace(open.clone());
            // The plugins follow the main window.
            if !self.in_window() {
                self.plugins.emit_open(&open);
            }
        }
    }

    /// The conversation that the user is in.
    pub fn here(&self) -> Option<Id> {
        self.shared.open.borrow().channel.clone()
    }

    /// Whether one of the cards shows this conversation.
    pub fn is_on_screen(&self, channel: &Id) -> bool {
        self.page == Page::Channel(channel.clone())
            || matches!(self.split.last(), Some(Pane::Channel(open)) if open == channel)
    }

    // ---- the split card ----

    /// Whether this is about the split card: a view that draws it asks, or something that the user
    /// did there.
    pub fn is_split(&self) -> bool {
        self.drawn.get().unwrap_or(self.in_split)
    }

    /// Draws a part of the split card or of the main one.
    pub fn draw<R>(&self, split: bool, view: impl FnOnce() -> R) -> R {
        let before = self.drawn.replace(Some(split));
        let out = view();
        self.drawn.set(before);
        out
    }

    /// The user went to one of the two cards.
    pub fn enter_card(&mut self, split: bool) {
        let split = split && !self.split.is_empty();
        if self.in_split != split {
            self.in_split = split;
            self.moved();
        }
    }

    pub fn tabs(&self) -> &channel_tabs::Ui {
        &self.tabs[usize::from(self.is_split())]
    }

    pub fn tabs_mut(&mut self) -> &mut channel_tabs::Ui {
        &mut self.tabs[usize::from(self.in_split)]
    }

    /// What stands beside the page, or on top in the split card.
    pub fn side_pane(&self) -> Option<&Pane> {
        if self.is_split() {
            self.split.last()
        } else {
            self.pane.as_ref()
        }
    }

    /// Opens something in the split card in place of what was there. Without a split card, as in
    /// the simple layout, it opens as usual.
    pub fn open_split(&mut self, pane: Pane, tx: &mut Tx) {
        if !self.prefs.simple && !self.in_window() {
            self.in_split = true;
            self.split = vec![pane.clone()];
        }
        self.show_pane(pane, tx);
    }

    /// Whether what opens now goes to the split card.
    pub fn splits(&mut self, tx: &Tx) -> bool {
        self.split_by_keys(tx);
        self.in_split
    }

    /// The canvases and lists that a card shows.
    fn documents(&self, split: bool) -> impl Iterator<Item = Id> {
        let of = |pane: Option<&Pane>| match pane {
            Some(Pane::Canvas(id) | Pane::List(id)) => Some(id.clone()),
            _ => None,
        };
        let channel = match (&self.page, self.split.last()) {
            (_, Some(Pane::Channel(channel))) if split => Some(channel),
            (Page::Channel(channel), _) if !split => Some(channel),
            _ => None,
        };
        let tab = channel.map(|id| self.draw(split, || channel_tabs::here(self, id)));
        let tab = match tab {
            Some(channel_tabs::Tab::Canvas(id) | channel_tabs::Tab::List(id)) => Some(id),
            _ => None,
        };
        let page = match &self.page {
            Page::Canvas(id) | Page::List(id) if !split => Some(id.clone()),
            _ => None,
        };
        let pane = if split {
            self.split.last()
        } else {
            self.pane.as_ref()
        };
        [page, tab, of(pane)].into_iter().flatten()
    }

    /// Keeps one document out of both cards, because they would share its text fields. The card
    /// that the user is in keeps it.
    pub fn part(&mut self, tx: &mut Tx) {
        let Some(shown) = self.documents(true).next() else {
            return;
        };
        if !self.documents(false).any(|id| id == shown) {
            return;
        }
        if !self.in_split {
            self.close_split(tx);
            return;
        }
        if matches!(&self.pane, Some(Pane::Canvas(id) | Pane::List(id)) if *id == shown) {
            self.pane = None;
        }
        match self.page.clone() {
            Page::Channel(channel) => self.tabs[0].leave(&channel),
            Page::Canvas(id) | Page::List(id) if id == shown => {
                self.page = self.page_before().unwrap_or(Page::Threads);
            }
            _ => {}
        }
    }

    /// A click with these keys opens in the split card, whatever it opens.
    fn split_by_keys(&mut self, tx: &Tx) {
        let mods = tx.mods();
        let command = if crate::keys::MAC {
            mods.cmd
        } else {
            mods.ctrl
        };
        if command && mods.alt && self.can_part() && !self.prefs.simple {
            self.in_split = true;
            self.split.clear();
        }
    }

    /// Shows what the split card showed before.
    pub fn split_back(&mut self, tx: &mut Tx) {
        tx.instant();
        lists::finish(self, tx);
        self.split.pop();
        self.enter_card(true);
        if let Some(Pane::Channel(channel)) = self.split.last().cloned() {
            channel_tabs::opened(self, &channel, tx);
        }
        messages::opened(self, tx);
        self.moved();
    }

    pub fn close_split(&mut self, tx: &mut Tx) {
        tx.instant();
        lists::finish(self, tx);
        self.split.clear();
        self.enter_card(false);
        messages::opened(self, tx);
        self.moved();
    }

    pub fn go(&mut self, page: Page, tx: &mut Tx) {
        tx.instant();
        self.enter_card(false);
        let beside = self.in_window();
        // As in Slack, only what the list opened stands beside it.
        let leaves = page != Page::Blank && crate::view::is_wide(self) && !self.activity.opens;
        if !beside {
            self.sidebar.drawer = false;
            self.simple.go(crate::simple::Level::Page);
        }
        // Only the sidebar of Home has a line for these.
        let of_home = matches!(
            page,
            Page::Threads
                | Page::Browse
                | Page::Drafts
                | Page::Unreads
                | Page::Huddles
                | Page::Saved
                | Page::Thread { .. }
        );
        if beside {
            // This window has no sidebar and no tabs.
        } else if self.prefs.simple {
            self.pane = None;
        } else if (of_home || leaves) && page != Page::Search && self.tab != Tab::Home {
            let left = (self.page.clone(), self.pane.take());
            self.tab_pages.insert(self.tab, left);
            self.tab = Tab::Home;
        }
        if page != self.page {
            self.page = page;
            // As in Slack, the pane belongs to the page that it was opened on.
            self.pane = None;
        }
        self.part(tx);
        messages::opened(self, tx);
        self.moved();
        if !beside {
            sidebar::reveal(self, tx);
        }
    }

    /// Changes the tab. Answers whether it shows the page that it showed last.
    fn turn(&mut self, tab: Tab, tx: &mut Tx) -> bool {
        let left = std::mem::replace(&mut self.tab, tab);
        if left == tab || self.prefs.simple {
            return false;
        }
        // A thread belongs to the tab that it was opened in.
        let pane = self.pane.take();
        // The results of a search have no list beside them.
        if self.page != Page::Search {
            self.tab_pages.insert(left, (self.page.clone(), pane));
        }
        let (page, pane) = match self.tab_pages.remove(&tab) {
            Some(left) => left,
            // Nothing is picked yet in the list.
            None if matches!(tab, Tab::Dms | Tab::Activity | Tab::Later) => (Page::Blank, None),
            None => return false,
        };
        self.activity.opens = true;
        match page {
            Page::Channel(channel) => self.open_channel(&channel, tx),
            page => self.go(page, tx),
        }
        self.activity.opens = false;
        if let Some(pane) = pane {
            self.show_pane(pane, tx);
        }
        true
    }

    pub fn open_tab(&mut self, tab: Tab, tx: &mut Tx) {
        if tab == self.tab && crate::view::is_wide(self) {
            return activity::home(self, tx);
        }
        let back = self.turn(tab, tx);
        match tab {
            Tab::Files if back && self.page != Page::Files => file_sections::load(self),
            Tab::Tools if back => {}
            Tab::Home => {}
            Tab::Dms => self.send(Cmd::Previews),
            Tab::Activity => activity::visit(self),
            Tab::Files => files::open(self, tx),
            Tab::Later => later::visit(self),
            Tab::Tools => workflows::open(self, tx),
        }
        // The results of a search have no list beside them.
        let empty = tab == Tab::Home && self.page == Page::Blank;
        if (empty || self.page == Page::Search)
            && let Some(channel) = self.recent.first().cloned()
        {
            self.open_channel(&channel, tx);
        }
        // In a narrow window the tab's list has no other place.
        self.sidebar.drawer = sidebar::is_narrow(self) && !crate::view::is_wide(self);
        if self.prefs.simple {
            tx.instant();
            crate::simple::tab_opened(self);
        }
        self.prefs.sidebar_hidden = false;
    }

    /// Opens the window that changes the user's status.
    pub fn edit_status(&mut self, tx: &mut Tx) {
        self.overlay = None;
        crate::profile::open_status(self, tx);
    }

    pub fn open_threads(&mut self, tx: &mut Tx) {
        self.send(Cmd::Threads { before: None });
        self.go(Page::Threads, tx);
    }

    /// The direct message with exactly these people, where the store knows one.
    pub fn direct_with(&self, people: &[Id]) -> Option<Id> {
        let store = self.store();
        let mut wanted: Vec<&Id> = people.iter().filter(|id| **id != store.me).collect();
        wanted.sort_unstable();
        let found = store
            .channels()
            .find(|channel| match (&channel.user, people) {
                (Some(user), [person]) => user == person,
                (None, [_, _, ..]) if channel.is_dm() => {
                    let others = channel.people.iter().filter(|id| **id != store.me);
                    let mut others: Vec<&Id> = others.collect();
                    others.sort_unstable();
                    others == wanted
                }
                _ => false,
            });
        let id = found.filter(|channel| channel.is_open)?.id.clone();
        Some(id)
    }

    /// Opens the direct message with these people. Slack makes one if there is none.
    pub fn message_people(&mut self, people: &[Id], tx: &mut Tx) {
        match self.direct_with(people) {
            Some(channel) => self.open_channel(&channel, tx),
            None => {
                self.dm_window = self.window_key();
                self.send(Cmd::OpenDm(people.to_vec()));
            }
        }
    }

    pub fn open_channel(&mut self, channel: &Id, tx: &mut Tx) {
        if self.window_by_keys(Pane::Channel(channel.clone()), None, tx) {
            return;
        }
        self.split_by_keys(tx);
        self.visited(channel);
        notify::clear(self, channel);
        let cmd = self.store_mut().open(channel);
        self.send(cmd);
        let uncounted = {
            let store = self.store();
            let known = store.channel(channel);
            known.is_some_and(|known| !known.is_dm() && known.members.is_none())
        };
        if uncounted {
            self.send(Cmd::CountMembers(channel.clone()));
        }
        self.show_channel(channel, tx);
        self.say_offline(channel, tx);
    }

    /// Opens a conversation that the user named, and not one of the list beside the page. That list
    /// may have no line for it, so a direct message goes to the DMs tab and the rest to Home.
    pub fn jump_to(&mut self, channel: &Id, tx: &mut Tx) {
        let (from, left) = (self.tab, (self.page.clone(), self.pane.clone()));
        self.open_channel(channel, tx);
        let tab = if crate::dms::has(self, channel) {
            Tab::Dms
        } else {
            Tab::Home
        };
        // The keys can also open it in another window or in the split card.
        let here = self.page == Page::Channel(channel.clone()) && !self.in_window();
        if here && self.tab != tab && !self.in_split && !self.prefs.simple {
            self.pane = None;
            self.tab_pages.insert(from, left);
            self.tab = tab;
            if tab == Tab::Dms {
                self.send(Cmd::Previews);
                crate::dms::reveal(channel, tx);
            } else {
                sidebar::reveal(self, tx);
            }
        }
    }

    /// Says how old the messages of a conversation are, where no newer ones can come.
    fn say_offline(&mut self, channel: &Id, tx: &mut Tx) {
        if !self.link.offline {
            return;
        }
        let shows = |open: &store::Timeline| !open.messages.is_empty();
        let text = if self.store().timeline(channel).is_some_and(shows) {
            let when = crate::messages::when::ago(self.link.last_online);
            format!("Last updated {when}.")
        } else {
            "Go online to get the latest messages.".to_owned()
        };
        overlay::offline_toast(self, text, tx);
    }

    fn show_channel(&mut self, channel: &Id, tx: &mut Tx) {
        if self.in_split {
            self.open_pane(Some(Pane::Channel(channel.clone())), tx);
        } else {
            self.go(Page::Channel(channel.clone()), tx);
        }
        channel_tabs::opened(self, channel, tx);
        composer::opened(self, tx);
    }

    /// Whether the card that this is about shows a conversation.
    pub fn shows_channel(&self, channel: &Id) -> bool {
        if self.is_split() {
            matches!(self.split.last(), Some(Pane::Channel(open)) if open == channel)
        } else {
            matches!(&self.page, Page::Channel(open) if open == channel)
        }
    }

    pub fn open_thread(&mut self, channel: &Id, root: Ts, tx: &mut Tx) {
        let pane = Pane::Thread {
            channel: channel.clone(),
            root,
        };
        if self.window_by_keys(pane.clone(), None, tx) {
            return;
        }
        let spot = messages::Spot::new(self, channel, Some(root));
        let part = match self.messages.jump {
            Some((_, ts)) => Some(Part::Around(ts)),
            None if messages::is_open(self, &spot) => None,
            None => messages::place_in(self, &spot),
        };
        let cmd = match part {
            Some(part) => self.store_mut().open_thread_at(channel, root, part),
            None => self.store_mut().open_thread(channel, root),
        };
        self.send(cmd);
        messages::moderation::ask(self);
        // In the window of a thread, the next one takes its place.
        if self.in_window() && matches!(self.page, Page::Empty | Page::Thread { .. }) {
            self.go(
                Page::Thread {
                    channel: channel.clone(),
                    root,
                },
                tx,
            );
        } else {
            self.open_pane(Some(pane), tx);
        }
        composer::thread_opened(self, channel, root, tx);
    }

    /// Opens a channel at one message, loading the messages around it where needed.
    pub fn open_message(&mut self, channel: &Id, ts: Ts, tx: &mut Tx) {
        let root = {
            let store = self.store();
            store
                .message(channel, ts)
                .filter(|message| message.is_reply() && !message.is_broadcast())
                .and_then(|message| message.thread_ts)
        };
        if let Some(root) = root {
            return self.open_reply(channel, root, ts, tx);
        }
        if self.window_by_keys(Pane::Channel(channel.clone()), Some(ts), tx) {
            return;
        }
        self.split_by_keys(tx);
        self.tabs_mut().leave(channel);
        let cmd = self.store_mut().open_at(channel, ts);
        self.send(cmd);
        self.messages.jump = Some((None, ts));
        self.show_channel(channel, tx);
        self.messages.jump = None;
        messages::show(self, channel, ts, tx);
    }

    /// Opens a channel at a message with replies, and its thread.
    pub fn open_start(&mut self, channel: &Id, root: Ts, tx: &mut Tx) {
        let pane = Pane::Thread {
            channel: channel.clone(),
            root,
        };
        if self.window_by_keys(pane, None, tx) {
            return;
        }
        self.open_message(channel, root, tx);
        self.open_thread(channel, root, tx);
    }

    /// Opens a thread at one of its replies.
    pub fn open_reply(&mut self, channel: &Id, root: Ts, ts: Ts, tx: &mut Tx) {
        let pane = Pane::Thread {
            channel: channel.clone(),
            root,
        };
        if self.window_by_keys(pane, Some(ts), tx) {
            return;
        }
        self.split_by_keys(tx);
        let alone = matches!(self.page, Page::Thread { .. });
        if !self.in_split && !alone && !self.shows_channel(channel) {
            self.open_channel(channel, tx);
        }
        self.messages.jump = Some((Some(root), ts));
        self.open_thread(channel, root, tx);
        self.messages.jump = None;
        messages::show_reply(self, channel, root, ts, tx);
    }

    pub fn open_profile(&mut self, user: &Id, tx: &mut Tx) {
        profile::load(self, user);
        self.profile.seen_as = None;
        self.open_pane(Some(Pane::Profile(user.clone())), tx);
    }

    pub fn open_pane(&mut self, pane: Option<Pane>, tx: &mut Tx) {
        tx.instant();
        if pane.is_some() {
            self.split_by_keys(tx);
        } else {
            lists::finish(self, tx);
        }
        if self.in_split {
            let Some(pane) = pane else {
                return self.close_split(tx);
            };
            if self.split.last() != Some(&pane) {
                self.split.push(pane);
            }
        } else if let Some(closed) = std::mem::replace(&mut self.pane, pane) {
            self.closed_pane = Some(closed);
        }
        self.part(tx);
        messages::opened(self, tx);
        self.moved();
    }

    pub fn open_url(&mut self, url: &str, tx: &mut Tx) {
        if workflows::open_link(self, url, None, tx)
            || documents::open_link(self, url, tx)
            || crate::routes::open(self, url, tx)
        {
            return;
        }
        self.browse(url, tx);
    }

    /// Opens an address in the browser, also where Ruck could show it.
    pub fn browse(&mut self, url: &str, tx: &mut Tx) {
        if tx.open_url(url).is_err() {
            self.toast("This link cannot be opened".to_owned(), tx);
        }
    }

    pub fn toast(&mut self, text: String, tx: &mut Tx) {
        overlay::toast(self, text, tx);
    }

    // ---- actions ----

    /// Sends mrkdwn text to a conversation. It shows at once.
    pub fn send_text(&mut self, channel: Id, thread: Option<Ts>, text: String) {
        let cmd = self.store_mut().send(Outgoing {
            channel,
            thread,
            text,
            body: None,
            broadcast: false,
            client_msg_id: store::client_msg_id(),
            ..Default::default()
        });
        self.send(cmd);
    }

    pub fn react(&mut self, channel: &Id, ts: Ts, name: &str) {
        let message = self.store().message(channel, ts).cloned();
        if message.is_some_and(|message| self.plugins.takes_reaction(channel, &message, name)) {
            return;
        }
        let cmd = self.store_mut().toggle_reaction(channel, ts, name);
        self.send(cmd);
    }

    // ---- names ----

    /// The name to show for a user, after plugins changed it.
    pub fn user_name(&self, id: &str) -> Rc<str> {
        let version = self.look();
        {
            let mut names = self.names.borrow_mut();
            if names.version != version {
                names.version = version;
                names.users.clear();
            }
            if let Some(name) = names.users.get(id) {
                return name.clone();
            }
        }
        let Some(user) = self.store().user(id).cloned() else {
            // As in Slack, an ID is all there is of somebody that Slack does not know.
            return Rc::from(if self.store().is_nobody(id) {
                id
            } else {
                "…"
            });
        };
        let name = self.plugins.member_name(&user);
        let own = if self.store().prefs.full_names {
            user.full_name()
        } else {
            user.name()
        };
        let name: Rc<str> = Rc::from(name.as_deref().unwrap_or(own));
        self.names
            .borrow_mut()
            .users
            .insert(user.id.clone(), name.clone());
        name
    }

    /// The other people of a group direct message, in the order of their names.
    pub fn people_names(&self, channel: &ruck_slack::model::Channel) -> Vec<Rc<str>> {
        let me = self.store().me.clone();
        let others = channel.people.iter().filter(|user| **user != me);
        let mut names: Vec<_> = others.map(|user| self.user_name(user)).collect();
        names.sort_by_cached_key(|name| name.to_lowercase());
        names
    }

    /// The name to show for a conversation, without `#`.
    pub fn channel_name(&self, id: &str) -> Rc<str> {
        let (version, order) = (self.look(), self.store().channels_version());
        {
            let mut names = self.names.borrow_mut();
            if names.version != version || names.order != order {
                if names.version != version {
                    names.version = version;
                    names.users.clear();
                }
                names.order = order;
                names.channels.clear();
            }
            if let Some(name) = names.channels.get(id) {
                return name.clone();
            }
        }
        let Some(channel) = self.store().channel(id).cloned() else {
            self.store().want(id);
            let name = self.plugins.missing_channel(id);
            return name.map_or_else(|| Rc::from("Private channel"), Rc::from);
        };
        let name = if let Some(name) = self.plugins.channel_name(&channel) {
            Rc::from(name)
        } else if let Some(user) = &channel.user {
            self.user_name(user)
        } else if channel.people.is_empty() || channel.is_named {
            Rc::from(channel.name.as_str())
        } else {
            Rc::from(self.people_names(&channel).join(", "))
        };
        let mut names = self.names.borrow_mut();
        names.channels.insert(channel.id.clone(), name.clone());
        name
    }

    /// Changes whenever a name, picture or plugin answer may look different. Use it, with the
    /// message's `revision`, as the version of a memoized row.
    pub fn look(&self) -> (u64, u64) {
        let light = u64::from(crate::theme::is_light()) + 2 * u64::from(crate::theme::is_focus());
        let lang = crate::lang::version() as u64;
        let paint = self.plugins.epoch() * 64 + lang * 4 + light;
        (self.store().names_version, paint)
    }

    pub fn on_focus(&mut self, focused: bool, tx: &mut Tx) {
        self.window_focused = focused;
        self.touched = tx.clock();
        if focused && !self.in_window() && std::mem::take(&mut self.desktop.closed) {
            // The new window has no focus of its own yet.
            composer::opened(self, tx);
        }
        if focused {
            overlay::moved(self, false);
        }
    }

    pub fn on_key(&mut self, event: &KeyEvent, tx: &mut Tx) -> bool {
        crate::keys::unhandled(self, event, tx)
    }
}
