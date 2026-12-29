//! Loads plugins, keeps them running and asks them for their answers.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use ruck_slack::engine::Event;
use ruck_slack::model::{Channel, Message, Reaction, User};
use ruck_slack::{Id, otel, trace};
use rune::{El, Tx, Waker};
use rune_psychoscript::{
    Data, ErrorKind, HostCtx, JsError, JsFn, Record, Script, ScriptError, ScriptOptions, Sources,
    Val,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::host::{
    self, Action, Choice, Hook, Item, Open, Outgoing, Owner, Place, Registry, Shared, Shortcut,
    channel_val, field_key, message_val, message_val_as, outgoing_val, place_val, reaction_val,
    user_val,
};
use crate::rules;

/// One entry into a plugin may take this long. A frame at 120 Hz takes 8 ms, so a plugin that
/// comes near this is broken.
const TIME_LIMIT: Duration = Duration::from_millis(150);
const MEMORY_LIMIT: usize = 64 << 20;
/// A plugin stops after this many failures in a row.
const MAX_STRIKES: u32 = 5;
/// The teams that plugins for Hack Club work in: the organization and its workspace.
const HACK_CLUB: [&str; 2] = ["E09V59WQY1E", "T0266FRGM"];
/// How long plugin files must stay unchanged before they load again. Editors save in steps.
const SETTLE: f64 = 0.08;

/// The user's choices, saved with the app's settings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: BTreeMap<String, bool>,
    pub options: BTreeMap<String, serde_json::Map<String, Value>>,
    /// Where the plugins came from that the user added from the web.
    pub origins: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum OptKind {
    Bool,
    Number { min: Option<f64>, max: Option<f64> },
    Text,
    Color,
    Secret,
    List,
    Choice(Vec<(String, String)>),
}

/// One option in a plugin's settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Opt {
    pub key: String,
    pub label: String,
    pub help: String,
    pub kind: OptKind,
    pub default: Value,
}

/// What a plugin says about itself.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Meta {
    pub name: String,
    pub description: String,
    pub authors: Vec<String>,
    pub category: String,
    pub hack_club_only: bool,
    pub enabled_by_default: bool,
    pub options: Vec<Opt>,
    pub hosts: Vec<String>,
    /// The methods of Slack that it may call as the user.
    pub slack: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    Bundled,
    /// A file or folder in the user's plugin folder.
    User(PathBuf),
}

pub struct Plugin {
    pub id: Rc<str>,
    pub origin: Origin,
    pub meta: Meta,
    pub enabled: bool,
    sources: Sources,
    /// Whether `meta` came from the plugin.
    read: bool,
    script: Option<Script>,
    registry: Rc<RefCell<Registry>>,
    error: RefCell<Option<String>>,
    trouble: RefCell<Option<String>>,
    strikes: Cell<u32>,
}

/// A plugin that comes with the app.
#[derive(Clone, Copy)]
pub struct Bundled {
    pub id: &'static str,
    pub source: &'static str,
    /// What `source` compiled to when the app was built, so that the start does not have to.
    pub code: &'static [u8],
}

impl Plugin {
    fn bundled(Bundled { id, source, code }: &Bundled) -> Self {
        let sources = Sources::new()
            .with("init.tsx", *source)
            .with_psbc("init.tsx", *code);
        Self::new(Rc::from(*id), Origin::Bundled, sources)
    }

    fn new(id: Rc<str>, origin: Origin, sources: Sources) -> Self {
        let meta = Meta {
            name: id.to_string(),
            ..Meta::default()
        };
        Self {
            id,
            origin,
            meta,
            enabled: false,
            sources,
            read: false,
            script: None,
            registry: Rc::default(),
            error: RefCell::default(),
            trouble: RefCell::default(),
            strikes: Cell::new(0),
        }
    }

    fn owner(&self, shared: &Rc<Shared>) -> Owner {
        Owner {
            id: self.id.clone(),
            registry: self.registry.clone(),
            shared: shared.clone(),
        }
    }

    /// The text of a plugin that is one file.
    pub fn source(&self) -> Option<&str> {
        self.sources.get("init.tsx")
    }

    /// Why the plugin does not run.
    pub fn error(&self) -> Option<String> {
        self.error.borrow().clone()
    }

    /// The last call that failed, also where the plugin still runs.
    pub fn trouble(&self) -> Option<String> {
        self.trouble.borrow().clone()
    }

    pub fn is_running(&self) -> bool {
        self.script.is_some() && self.error.borrow().is_none()
    }

    fn running(&self) -> Option<&Script> {
        self.script
            .as_ref()
            .filter(|_| self.error.borrow().is_none())
    }

    /// Records the end of a call and stops a plugin that keeps failing.
    fn judge<R>(&self, result: Result<R, ScriptError>) -> Option<R> {
        match result {
            Ok(value) => {
                self.strikes.set(0);
                Some(value)
            }
            Err(error) => {
                let weight = if error.kind == ErrorKind::Timeout {
                    3
                } else {
                    1
                };
                self.strikes.set(self.strikes.get() + weight);
                eprintln!("[{}] {}", self.id, error.message);
                trace::error("plugin", &self.id);
                otel::event("plugin", |span| {
                    span.set("plugin", &*self.id).fail(&error.message);
                });
                if self.strikes.get() >= MAX_STRIKES {
                    *self.error.borrow_mut() = Some(error.message.clone());
                }
                *self.trouble.borrow_mut() = Some(error.message);
                None
            }
        }
    }

    fn eval<R>(
        &self,
        f: &JsFn,
        args: impl FnOnce(&mut HostCtx<'_>) -> Vec<Val>,
        read: impl FnOnce(&mut HostCtx<'_>, Val) -> R,
    ) -> Option<R> {
        let script = self.running()?;
        self.judge(script.eval_fn_with(f, args, read))
    }

    fn hooks(&self, hook: Hook) -> Vec<JsFn> {
        if self.running().is_none() {
            return Vec::new();
        }
        self.registry.borrow().hooks(hook).to_vec()
    }
}

/// A small label that a plugin adds beside a name.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tag {
    pub text: String,
    /// `muted`, `red`, `orange`, `green`, `blue` or a hex colour.
    pub color: Option<String>,
    pub help: Option<String>,
    /// Draws a filled chip instead of plain text.
    pub chip: bool,
    /// Goes after the time of a message, not after the name.
    pub after_time: bool,
}

impl Tag {
    fn read(value: &Data) -> Option<Self> {
        if let Some(text) = value.as_str() {
            return (!text.is_empty()).then(|| Self {
                text: text.to_owned(),
                ..Self::default()
            });
        }
        let string = |key: &str| value.get(key).as_str().map(str::to_owned);
        Some(Self {
            text: string("text").filter(|text| !text.is_empty())?,
            color: string("color"),
            help: string("help"),
            chip: value.get("chip").as_bool().unwrap_or(false),
            after_time: value.get("afterTime").as_bool().unwrap_or(false),
        })
    }
}

/// How plugins change the look of one message.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Decoration {
    pub hidden: bool,
    pub dim: bool,
    pub tags: Vec<Tag>,
    /// A line under the message.
    pub note: Option<String>,
    /// Shows the message as sent by this user.
    pub user: Option<Id>,
    pub name: Option<String>,
    /// Underlines the author's name in this colour.
    pub underline: Option<String>,
    /// Holds link previews until the reader asks for them. The text of the button.
    pub hold_previews: Option<String>,
    /// Leaves out the last line where it is small print, such as `Sent using …`.
    pub hide_footer: bool,
    /// A small picture on the corner of the author's picture.
    pub badge: Option<Badge>,
}

impl Decoration {
    fn add(&mut self, answer: &Data, plugin: &Plugin, shared: &Rc<Shared>) {
        let string = |key: &str| answer.get(key).as_str().map(str::to_owned);
        let flag = |key: &str| answer.get(key).as_bool().unwrap_or(false);
        self.hidden |= flag("hidden");
        self.dim |= flag("dim");
        self.hide_footer |= flag("hideFooter");
        self.tags
            .extend(rules::list(answer.get("tags")).filter_map(Tag::read));
        self.tags.extend(Tag::read(answer.get("tag")));
        self.note = string("note").or(self.note.take());
        self.user = string("user").map(Id::from).or(self.user.take());
        self.name = string("name").or(self.name.take());
        self.underline = string("underline").or(self.underline.take());
        self.hold_previews = string("holdPreviews").or(self.hold_previews.take());
        let badge = answer.get("badge");
        if matches!(badge, Data::Map(_)) {
            let string = |key: &str| badge.get(key).as_str().map(str::to_owned);
            self.badge = Some(Badge {
                user: string("user").map(Id::from),
                image: string("image").filter(|url| plugin.owner(shared).may_show(url)),
                label: string("label").unwrap_or_default(),
            });
        }
    }
}

/// Who else had a part in a message.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Badge {
    pub user: Option<Id>,
    pub image: Option<String>,
    pub label: String,
}

/// How much to blur a conversation in lists, in points.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Blur {
    pub name: f32,
    pub text: f32,
}

/// What happens to a message the user sends.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Send(String),
    /// Keep the text in the message box.
    Cancel,
    /// The plugin sends it in its own way. Empty the message box.
    Taken,
    /// Ask first. The user can still send it.
    Ask {
        title: String,
        text: String,
        ok: String,
    },
}

/// What a menu entry or button acts on.
#[derive(Clone, Copy)]
pub enum Target<'a> {
    Message(&'a Id, &'a Message),
    User(&'a User),
    Channel(&'a Channel),
    Open(&'a Open),
}

impl Target<'_> {
    fn val(self, ctx: &mut HostCtx<'_>) -> Val {
        match self {
            Self::Message(channel, message) => message_val(ctx, channel, message),
            Self::User(user) => user_val(ctx, user),
            Self::Channel(channel) => channel_val(ctx, channel),
            Self::Open(open) => place_val(ctx, open),
        }
    }
}

/// A plugin's button or menu entry, ready to draw.
#[derive(Clone)]
pub struct Entry {
    pub plugin: Rc<str>,
    pub item: Rc<Item>,
    pub label: String,
    pub icon: Option<String>,
    pub active: bool,
}

type Options = Rc<dyn Fn(Owner) -> ScriptOptions>;

pub struct Plugins {
    pub list: Vec<Plugin>,
    bundled: Vec<Bundled>,
    pub shared: Rc<Shared>,
    pub settings: Settings,
    options: Options,
    waker: Option<Waker>,
    folder: Option<PathBuf>,
    /// Counts changes in the plugin folder.
    changes: Arc<AtomicU64>,
    seen: u64,
    settle_at: Option<f64>,
    hack_club: bool,
    watcher: Option<rune_fs_watch::Watcher>,
}

impl Plugins {
    /// `options` builds the UI side of each VM: colours, text and the app's own nodes.
    pub fn new(
        shared: Rc<Shared>,
        settings: Settings,
        bundled: &[Bundled],
        folder: Option<PathBuf>,
        options: impl Fn(Owner) -> ScriptOptions + 'static,
    ) -> Self {
        let mut plugins = Self {
            list: bundled.iter().map(Plugin::bundled).collect(),
            bundled: bundled.to_vec(),
            shared,
            settings,
            options: Rc::new(options),
            waker: None,
            folder,
            changes: Arc::default(),
            seen: 0,
            settle_at: None,
            hack_club: false,
            watcher: None,
        };
        let wanted: Vec<bool> = plugins.list.iter().map(|one| plugins.is_on(one)).collect();
        plugins.boot_all(|at, _| wanted[at]);
        plugins.load_folder();
        plugins
    }

    /// Whether the plugin runs, without a look into it. One that is off costs nothing until
    /// someone looks at the settings.
    fn is_on(&self, plugin: &Plugin) -> bool {
        let choice = self.settings.enabled.get(&*plugin.id).copied();
        choice.unwrap_or_else(|| on_by_default(&plugin.sources))
    }

    pub fn set_waker(&mut self, waker: Waker) {
        for plugin in &self.list {
            if let Some(script) = &plugin.script {
                script.set_waker(waker.clone());
            }
        }
        self.waker = Some(waker);
        self.watch();
    }

    fn watch(&mut self) {
        let (Some(folder), Some(waker)) = (&self.folder, &self.waker) else {
            return;
        };
        let (changes, waker) = (self.changes.clone(), waker.clone());
        let watcher = rune_fs_watch::Watcher::new(move |event| {
            if event.is_ok() {
                changes.fetch_add(1, Ordering::Relaxed);
                waker();
            }
        });
        // Without a watcher, the reload button in the settings still works.
        self.watcher = watcher.ok().and_then(|mut watcher| {
            let mode = rune_fs_watch::RecursiveMode::Recursive;
            watcher.watch(folder, mode).ok().map(|()| watcher)
        });
    }

    /// Reads the names, descriptions and options of the plugins that never ran.
    pub fn read_all(&mut self) {
        self.boot_all(|_, plugin| !plugin.read);
    }

    /// Starts some of the plugins.
    fn boot_all(&mut self, wanted: impl Fn(usize, &Plugin) -> bool) {
        let mut list = std::mem::take(&mut self.list);
        for (at, plugin) in list.iter_mut().enumerate() {
            if wanted(at, plugin) {
                self.boot(plugin);
            }
        }
        self.list = list;
    }

    /// Says which workspace is open. Plugins that only work with Hack Club start or stop.
    pub fn set_workspace(&mut self, team: &str) {
        let hack_club = HACK_CLUB.contains(&team);
        if self.hack_club == hack_club {
            return;
        }
        self.hack_club = hack_club;
        self.boot_all(|_, plugin| plugin.meta.hack_club_only && plugin.enabled);
    }

    /// Starts the plugin's VM, reads what it says about itself and runs it if it is on.
    fn boot(&mut self, plugin: &mut Plugin) {
        let choice = self.settings.enabled.get(&*plugin.id).copied();
        let late = self.launch(plugin, &self.shared, choice);
        if late && plugin.origin != Origin::Bundled && choice != Some(false) {
            // Else each start of the app would wait for it.
            self.settings.enabled.insert(plugin.id.to_string(), false);
            plugin.enabled = false;
            *plugin.error.borrow_mut() =
                Some("It took too long to start, so Ruck turned it off.".to_owned());
        }
        self.shared.refresh();
    }

    /// Reads what a file says about itself, before the user adds it. It does not start, and what
    /// it does meanwhile reaches nothing.
    pub fn preview(&self, id: &str, source: &str) -> Plugin {
        let sources = Sources::new().with("init.tsx", source);
        let mut plugin = Plugin::new(Rc::from(id), Origin::User(PathBuf::new()), sources);
        self.launch(&mut plugin, &Rc::default(), Some(false));
        plugin
    }

    /// Returns whether it took too long.
    fn launch(&self, plugin: &mut Plugin, shared: &Rc<Shared>, choice: Option<bool>) -> bool {
        plugin.script = None;
        plugin.registry = Rc::default();
        *plugin.error.borrow_mut() = None;
        *plugin.trouble.borrow_mut() = None;
        plugin.strikes.set(0);
        plugin.read = true;
        let hack_club = self.hack_club;
        let found: Rc<RefCell<Option<(Meta, bool)>>> = Rc::default();
        let chosen = self.settings.options.get(&*plugin.id).cloned();
        let options = {
            let (id, shared) = (plugin.id.clone(), shared.clone());
            let (bound, started) = (plugin.registry.clone(), plugin.registry.clone());
            let found = found.clone();
            let log_id = plugin.id.clone();
            (self.options)(plugin.owner(&shared))
                .time_limit(TIME_LIMIT)
                .memory_limit(MEMORY_LIMIT)
                .on_log(move |level, line| eprintln!("[{log_id}] {level:?}: {line}"))
                .setup(move |host| host::bind(host, &id, &shared, &bound))
                .start(move |ctx, module, _| {
                    let plugin = ctx.obj_get_str(module, "default").unwrap_or(module);
                    let meta = read_meta(ctx, plugin);
                    let enabled = choice.unwrap_or(meta.enabled_by_default);
                    let config = merged(&meta.options, chosen.as_ref());
                    let runs = enabled && (hack_club || !meta.hack_club_only);
                    if runs {
                        started.borrow_mut().allow(&meta);
                    }
                    *found.borrow_mut() = Some((meta, enabled));
                    if ctx.obj_get_str(plugin, "start").is_none() {
                        return Err(JsError::missing("a plugin needs `start(taut)`"));
                    }
                    if runs {
                        start(ctx, plugin, &config)?;
                    }
                    Ok(())
                })
        };
        let sources = plugin.sources.clone();
        let script = Script::with_options(&plugin.id, sources, options);
        if let Some((meta, enabled)) = found.take() {
            plugin.meta = meta;
            plugin.enabled = enabled;
        } else {
            plugin.enabled = choice.unwrap_or(false);
        }
        if plugin.meta.name.is_empty() {
            plugin.meta.name = plugin.id.to_string();
        }
        let mut late = false;
        if let Some(error) = script.error() {
            trace::error("plugin", &plugin.id);
            otel::event("plugin", |span| {
                span.set("plugin", &*plugin.id).fail(&error.message);
            });
            late = error.kind == ErrorKind::Timeout;
            *plugin.error.borrow_mut() = Some(error.message);
        } else if plugin.enabled && (hack_club || !plugin.meta.hack_club_only) {
            if let Some(waker) = &self.waker {
                script.set_waker(waker.clone());
            }
            plugin.script = Some(script);
            if shared.store.borrow().booted {
                self.emit_to(plugin, "ready", |_| Vec::new());
            }
        }
        late
    }

    /// Whether the open workspace is Hack Club's.
    pub fn is_hack_club(&self) -> bool {
        self.hack_club
    }

    /// Whether the plugin can work in the open workspace.
    pub fn runs_here(&self, plugin: &Plugin) -> bool {
        self.hack_club || !plugin.meta.hack_club_only
    }

    /// Where the user's own plugins are.
    pub fn folder(&self) -> Option<&Path> {
        self.folder.as_deref()
    }

    pub fn get(&self, id: &str) -> Option<&Plugin> {
        self.list.iter().find(|plugin| &*plugin.id == id)
    }

    pub fn set_enabled(&mut self, id: &str, enabled: bool) {
        self.settings.enabled.insert(id.to_owned(), enabled);
        self.restart(id);
    }

    pub fn set_option(&mut self, id: &str, key: &str, value: Value) {
        let options = self.settings.options.entry(id.to_owned()).or_default();
        options.insert(key.to_owned(), value);
        self.restart(id);
    }

    /// The value of an option: the user's, or the plugin's default.
    pub fn option(&self, plugin: &Plugin, opt: &Opt) -> Value {
        self.settings
            .options
            .get(&*plugin.id)
            .and_then(|options| options.get(&opt.key))
            .unwrap_or(&opt.default)
            .clone()
    }

    pub fn restart(&mut self, id: &str) {
        if let Some(at) = self.list.iter().position(|plugin| &*plugin.id == id) {
            let mut plugin = self.list.remove(at);
            self.boot(&mut plugin);
            self.list.insert(at, plugin);
        }
    }

    /// Reads the user's plugin folder and starts, restarts or removes what changed.
    pub fn load_folder(&mut self) {
        let Some(folder) = self.folder.clone() else {
            return;
        };
        let found = read_folder(&folder);
        self.list.retain(|plugin| match &plugin.origin {
            Origin::Bundled => true,
            Origin::User(_) => found.iter().any(|(id, ..)| **id == *plugin.id),
        });
        // Ruck's own plugin comes back when the user's one with its name is gone.
        for (at, bundled) in self.bundled.clone().iter().enumerate() {
            if self.get(bundled.id).is_none() {
                let mut plugin = Plugin::bundled(bundled);
                if self.is_on(&plugin) {
                    self.boot(&mut plugin);
                }
                self.list.insert(at.min(self.list.len()), plugin);
            }
        }
        for (id, path, sources) in found {
            let known = self.list.iter().position(|plugin| *plugin.id == *id);
            if known.is_some_and(|at| self.list[at].sources == sources) {
                continue;
            }
            let mut plugin = Plugin::new(Rc::from(id), Origin::User(path), sources);
            // At the start, one that is off waits like a bundled one.
            if self.is_on(&plugin) || self.waker.is_some() {
                self.boot(&mut plugin);
            }
            // A user's plugin replaces a bundled one with the same name.
            match known {
                Some(at) => self.list[at] = plugin,
                None => self.list.push(plugin),
            }
        }
        self.shared.refresh();
    }

    /// Writes a plugin that the user looked at to the folder, in the place of an older one, and
    /// turns it on. `origin` is its address on the web.
    pub fn install(&mut self, id: &str, source: &str, origin: Option<&str>) -> io::Result<()> {
        let folder = self.folder.clone().ok_or(io::ErrorKind::NotFound)?;
        let known = self.get(id).map(|plugin| plugin.origin.clone());
        let path = match known {
            Some(Origin::User(path)) if path.is_dir() => {
                let text = format!("{} is a folder that you made", path.display());
                return Err(io::Error::other(text));
            }
            Some(Origin::User(path)) => path,
            _ => folder.join(format!("{id}.tsx")),
        };
        std::fs::create_dir_all(&folder)?;
        // A file with a dot is not a plugin, so nothing reads one that is half written.
        let part = folder.join(format!(".{id}.part"));
        std::fs::write(&part, source)?;
        std::fs::rename(part, path)?;
        self.settings.enabled.insert(id.to_owned(), true);
        match origin {
            Some(origin) => self
                .settings
                .origins
                .insert(id.to_owned(), origin.to_owned()),
            None => self.settings.origins.remove(id),
        };
        self.load_folder();
        // The same text as before does not start again on its own.
        if self.get(id).is_some_and(|plugin| !plugin.enabled) {
            self.restart(id);
        }
        Ok(())
    }

    /// Deletes a plugin of the user with its options and what it saved.
    pub fn remove(&mut self, id: &str) -> io::Result<()> {
        let Some(Origin::User(path)) = self.get(id).map(|plugin| plugin.origin.clone()) else {
            return Ok(());
        };
        if path.is_dir() {
            std::fs::remove_dir_all(path)?;
        } else {
            std::fs::remove_file(path)?;
        }
        self.settings.enabled.remove(id);
        self.settings.options.remove(id);
        self.settings.origins.remove(id);
        let mut storage = self.shared.storage.borrow_mut();
        storage.dirty |= storage.data.remove(id).is_some();
        drop(storage);
        self.load_folder();
        Ok(())
    }

    /// Runs timers, finished requests and reloads. Returns whether the window must redraw.
    pub fn poll(&mut self, now: f64, tx: &mut Tx) -> bool {
        let before = self.shared.epoch.get();
        for plugin in &self.list {
            if let Some(script) = plugin.running() {
                script.poll(now, tx);
            }
        }
        let changes = self.changes.load(Ordering::Relaxed);
        if changes != self.seen {
            self.seen = changes;
            self.settle_at = Some(now + SETTLE);
        }
        if let Some(at) = self.settle_at {
            if now >= at {
                self.settle_at = None;
                self.load_folder();
            } else {
                tx.wake_at(at);
            }
        }
        self.shared.epoch.get() != before || self.shared.redraw.take()
    }

    /// Settles a request that a plugin made through [`Action::Slack`] or [`Action::Fetch`].
    pub fn finish(&self, request: u64, result: Result<Value, String>) {
        let done = self.shared.requests.borrow_mut().remove(&request);
        match (done, result) {
            (Some(done), Ok(value)) => done.complete(Data::from_json(&value)),
            (Some(done), Err(message)) => done.reject(message),
            (None, _) => {}
        }
    }

    pub fn take_actions(&self) -> Vec<(Rc<str>, Action)> {
        std::mem::take(&mut *self.shared.actions.borrow_mut())
    }

    /// Grows when plugin answers may have changed.
    pub fn epoch(&self) -> u64 {
        self.shared.epoch.get()
    }

    // ---- answers ----

    /// Calls every function on a hook and keeps the answers.
    fn collect<R>(
        &self,
        hook: Hook,
        args: impl Fn(&mut HostCtx<'_>) -> Vec<Val>,
        read: impl Fn(&HostCtx<'_>, Val) -> Option<R>,
    ) -> Vec<R> {
        let mut out = Vec::new();
        for plugin in &self.list {
            for f in plugin.hooks(hook) {
                out.extend(
                    plugin
                        .eval(&f, &args, |ctx, value| read(ctx, value))
                        .flatten(),
                );
            }
        }
        out
    }

    pub fn member_name(&self, user: &User) -> Option<String> {
        let args = |ctx: &mut HostCtx<'_>| vec![user_val(ctx, user)];
        self.collect(Hook::MemberName, args, string).pop()
    }

    pub fn member_tags(&self, user: &User) -> Vec<Tag> {
        let args = |ctx: &mut HostCtx<'_>| vec![user_val(ctx, user)];
        self.collect(Hook::MemberBadge, args, |ctx, value| {
            Tag::read(&Data::from_val(ctx, value))
        })
    }

    pub fn channel_name(&self, channel: &Channel) -> Option<String> {
        let args = |ctx: &mut HostCtx<'_>| vec![channel_val(ctx, channel)];
        self.collect(Hook::ChannelName, args, string).pop()
    }

    /// A name for a conversation that Slack does not show the user.
    pub fn missing_channel(&self, id: &str) -> Option<String> {
        let args = |ctx: &mut HostCtx<'_>| vec![ctx.new_str(id)];
        self.collect(Hook::ChannelMissing, args, string).pop()
    }

    pub fn channel_blur(&self, channel: &Channel) -> Blur {
        let args = |ctx: &mut HostCtx<'_>| vec![channel_val(ctx, channel)];
        let answers = self.collect(Hook::ChannelBlur, args, |ctx, value| {
            let answer = Data::from_val(ctx, value);
            let part = |key: &str| answer.get(key).as_f64().unwrap_or(0.0).clamp(0.0, 20.0) as f32;
            Some(Blur {
                name: part("name"),
                text: part("text"),
            })
        });
        answers.into_iter().fold(Blur::default(), |a, b| Blur {
            name: a.name.max(b.name),
            text: a.text.max(b.text),
        })
    }

    pub fn channel_tags(&self, channel: &Channel) -> Vec<Tag> {
        let args = |ctx: &mut HostCtx<'_>| vec![channel_val(ctx, channel)];
        self.collect(Hook::ChannelBadge, args, |ctx, value| {
            Tag::read(&Data::from_val(ctx, value))
        })
    }

    pub fn decorate(&self, channel: &Id, message: &Message) -> Decoration {
        let mut out = Decoration::default();
        for plugin in &self.list {
            for f in plugin.hooks(Hook::MessageDecorate) {
                let user = out.user.clone().or_else(|| message.user.clone());
                let answer = plugin.eval(
                    &f,
                    |ctx| vec![message_val_as(ctx, channel, message, user.as_deref())],
                    |ctx, value| ctx.is_object(value).then(|| Data::from_val(ctx, value)),
                );
                if let Some(answer) = answer.flatten() {
                    out.add(&answer, plugin, &self.shared);
                }
            }
        }
        out
    }

    /// The message's mrkdwn after plugins changed it, or `None` where none did.
    pub fn message_text(&self, channel: &Id, message: &Message) -> Option<String> {
        let mut text = None;
        for plugin in &self.list {
            for f in plugin.hooks(Hook::MessageText) {
                let current = text.as_deref().unwrap_or(message.text.as_str()).to_owned();
                let args = |ctx: &mut HostCtx<'_>| {
                    vec![ctx.new_str(&current), message_val(ctx, channel, message)]
                };
                let next = plugin
                    .eval(&f, args, |ctx, value| ctx.as_str(value))
                    .flatten();
                if next.as_ref().is_some_and(|next| *next != current) {
                    text = next;
                }
            }
        }
        text
    }

    /// The rules that hide or replace words in messages.
    pub fn text_rules(&self) -> Vec<rules::TextRule> {
        self.running()
            .flat_map(|plugin| plugin.registry.borrow().text_rules.clone())
            .collect()
    }

    pub fn link_rules(&self) -> Vec<rules::LinkRule> {
        self.running()
            .flat_map(|plugin| plugin.registry.borrow().link_rules.clone())
            .collect()
    }

    fn running(&self) -> impl Iterator<Item = &Plugin> {
        self.list.iter().filter(|plugin| plugin.is_running())
    }

    /// A named setting that a plugin turned on, such as `composer.slim`.
    pub fn setting(&self, name: &str) -> Option<Data> {
        self.running()
            .find_map(|plugin| plugin.registry.borrow().settings.get(name).cloned())
    }

    pub fn flag(&self, name: &str) -> bool {
        self.setting(name)
            .is_some_and(|value| value.as_bool().unwrap_or(false))
    }

    pub fn before_send(&self, open: &Open, more: Outgoing, text: &str) -> Outcome {
        let mut text = text.to_owned();
        for plugin in &self.list {
            for f in plugin.hooks(Hook::ComposerSend) {
                let args =
                    |ctx: &mut HostCtx<'_>| vec![ctx.new_str(&text), outgoing_val(ctx, open, more)];
                let answer = plugin.eval(&f, args, |ctx, value| Data::from_val(ctx, value));
                match answer {
                    Some(Data::String(next)) => text = next,
                    Some(Data::Bool(false)) => return Outcome::Cancel,
                    Some(Data::Bool(true)) => return Outcome::Taken,
                    Some(ask @ Data::Map(_)) => {
                        let string = |key: &str, other: &str| {
                            ask.get(key).as_str().unwrap_or(other).to_owned()
                        };
                        return Outcome::Ask {
                            title: string("title", "Send this message?"),
                            text: string("text", ""),
                            ok: string("ok", "Send anyway"),
                        };
                    }
                    _ => {}
                }
            }
        }
        Outcome::Send(text)
    }

    /// Whether a plugin reacts in the user's place.
    pub fn takes_reaction(&self, channel: &Id, message: &Message, name: &str) -> bool {
        let args =
            |ctx: &mut HostCtx<'_>| vec![message_val(ctx, channel, message), ctx.new_str(name)];
        let answers = self.collect(Hook::ReactionAdd, args, |_, value| {
            (value.as_bool() == Some(true)).then_some(())
        });
        !answers.is_empty()
    }

    /// Whether Slack may keep what waits in a message box.
    pub fn allow_draft(&self, open: &Open) -> bool {
        self.allows(Hook::ComposerDraft, open)
    }

    pub fn allow_typing(&self, open: &Open) -> bool {
        self.allows(Hook::ComposerTyping, open)
    }

    fn allows(&self, hook: Hook, open: &Open) -> bool {
        let args = |ctx: &mut HostCtx<'_>| vec![place_val(ctx, open)];
        let answers = self.collect(hook, args, |_, value| {
            (value.as_bool() == Some(false)).then_some(())
        });
        answers.is_empty()
    }

    pub fn upload_name(&self, name: &str) -> String {
        let args = |ctx: &mut HostCtx<'_>| vec![ctx.new_str(name)];
        self.collect(Hook::ComposerUpload, args, string)
            .pop()
            .unwrap_or_else(|| name.to_owned())
    }

    pub fn typing_text(&self, names: &[String]) -> Option<String> {
        let args = |ctx: &mut HostCtx<'_>| {
            let names: Vec<Val> = names.iter().map(|name| ctx.new_str(name)).collect();
            vec![ctx.new_array_from(&names)]
        };
        self.collect(Hook::TypingText, args, string).pop()
    }

    // ---- plugin UI ----

    /// Draws every plugin's UI for one place. `S` is the app's state.
    fn draw<S: 'static>(&self, hook: Hook, args: impl Fn(&mut HostCtx<'_>) -> Vec<Val>) -> Vec<El> {
        let mut out = Vec::new();
        for plugin in &self.list {
            for f in plugin.hooks(hook) {
                let Some(script) = plugin.running() else {
                    continue;
                };
                let drawn = script.try_render_fn_with::<S>(true, &f, |ctx| args(ctx));
                out.extend(plugin.judge(drawn).flatten());
            }
        }
        out
    }

    /// Whether any plugin draws at a place, so the app can skip an empty container.
    pub fn draws(&self, hook: Hook) -> bool {
        self.running()
            .any(|plugin| !plugin.registry.borrow().hooks(hook).is_empty())
    }

    /// Whether every plugin lets a message notify.
    pub fn allow_notification(&self, channel: &Id, message: &Message) -> bool {
        let args = |ctx: &mut HostCtx<'_>| vec![message_val(ctx, channel, message)];
        let answers = self.collect(Hook::Notify, args, |_, value| {
            (value.as_bool() == Some(false)).then_some(())
        });
        answers.is_empty()
    }

    /// The number of members to show for a channel.
    pub fn channel_count(&self, channel: &Channel) -> Option<u32> {
        let args = |ctx: &mut HostCtx<'_>| vec![channel_val(ctx, channel)];
        self.collect(Hook::ChannelCount, args, |_, value| {
            value.as_f64().map(|count| count.max(0.0) as u32)
        })
        .pop()
    }

    /// Conversations that plugins add to the `#` list for a typed query, as `(ID, name)`.
    pub fn find_channels(&self, query: &str) -> Vec<(Id, String)> {
        let args = |ctx: &mut HostCtx<'_>| vec![ctx.new_str(query)];
        self.collect(Hook::ChannelFind, args, |ctx, value| {
            let found = Data::from_val(ctx, value);
            let found = rules::list(&found).filter_map(|item| {
                let name = item.get("name").as_str()?.to_owned();
                Some((Id::from(item.get("id").as_str()?.to_owned()), name))
            });
            Some(found.collect::<Vec<_>>())
        })
        .concat()
    }

    /// What a plugin shows instead of the message box.
    pub fn composer_replace<S: 'static>(&self, open: &Open) -> Option<El> {
        self.draw::<S>(Hook::ComposerReplace, |ctx| vec![place_val(ctx, open)])
            .pop()
    }

    pub fn thread_header<S: 'static>(&self, open: &Open) -> Vec<El> {
        self.draw::<S>(Hook::ThreadHeader, |ctx| vec![place_val(ctx, open)])
    }

    /// The line of people who type. `names` are as the app shows them.
    pub fn typing_view<S: 'static>(&self, people: &[(Id, String)]) -> Option<El> {
        self.draw::<S>(Hook::TypingView, |ctx| {
            let people: Vec<Val> = people
                .iter()
                .map(|(id, name)| {
                    Record::build(ctx, 2, |out| {
                        out.str("id", id).str("name", name);
                    })
                })
                .collect();
            vec![ctx.new_array_from(&people)]
        })
        .pop()
    }

    pub fn message_footer<S: 'static>(&self, channel: &Id, message: &Message) -> Vec<El> {
        self.draw::<S>(Hook::MessageFooter, |ctx| {
            vec![message_val(ctx, channel, message)]
        })
    }

    pub fn reaction_extra<S: 'static>(&self, reaction: &Reaction) -> Vec<El> {
        self.draw::<S>(Hook::ReactionExtra, |ctx| vec![reaction_val(ctx, reaction)])
    }

    pub fn channel_header<S: 'static>(&self, channel: &Channel) -> Vec<El> {
        self.draw::<S>(Hook::ChannelHeader, |ctx| vec![channel_val(ctx, channel)])
    }

    pub fn member_profile<S: 'static>(&self, user: &User) -> Vec<El> {
        self.draw::<S>(Hook::MemberProfile, |ctx| vec![user_val(ctx, user)])
    }

    pub fn composer_banner<S: 'static>(&self, open: &Open, text: &str) -> Vec<El> {
        self.draw::<S>(Hook::ComposerBanner, |ctx| {
            vec![place_val(ctx, open), ctx.new_str(text)]
        })
    }

    pub fn window_overlay<S: 'static>(&self) -> Vec<El> {
        self.draw::<S>(Hook::WindowOverlay, |_| Vec::new())
    }

    /// The tabs that plugins add beside a huddle's thread, as `(plugin, label)`.
    pub fn huddle_tabs(&self) -> Vec<(Rc<str>, String)> {
        let tab = |plugin: &Plugin| {
            let registry = plugin.registry.borrow();
            let label = registry.settings.get("huddle.tab")?.as_str()?.to_owned();
            Some((plugin.id.clone(), label))
        };
        self.running().filter_map(tab).collect()
    }

    pub fn huddle_tab<S: 'static>(&self, plugin: &str) -> Vec<El> {
        let plugin = self.get(plugin);
        plugin.map_or_else(Vec::new, |plugin| {
            self.render::<S>(plugin, &plugin.hooks(Hook::HuddleTab))
        })
    }

    /// One plugin's own settings panel.
    pub fn settings_panel<S: 'static>(&self, plugin: &Plugin) -> Vec<El> {
        self.render::<S>(plugin, &plugin.hooks(Hook::SettingsPanel))
    }

    /// Draws one function of a plugin, such as the content of its modal.
    pub fn render_modal<S: 'static>(&self, plugin: &str, render: &JsFn) -> Vec<El> {
        self.get(plugin)
            .map(|plugin| self.render::<S>(plugin, std::slice::from_ref(render)))
            .unwrap_or_default()
    }

    fn render<S: 'static>(&self, plugin: &Plugin, functions: &[JsFn]) -> Vec<El> {
        let Some(script) = plugin.running() else {
            return Vec::new();
        };
        functions
            .iter()
            .filter_map(|f| {
                plugin
                    .judge(script.try_render_fn::<S>(true, f, &[]))
                    .flatten()
            })
            .collect()
    }

    // ---- buttons, menus and events ----

    pub fn entries(&self, place: Place, target: Target<'_>) -> Vec<Entry> {
        let mut out = Vec::new();
        for plugin in &self.list {
            if plugin.running().is_none() {
                continue;
            }
            let items: Vec<_> = plugin
                .registry
                .borrow()
                .items
                .iter()
                .filter(|item| item.place == place)
                .cloned()
                .collect();
            for item in items {
                let truthy = |f: &JsFn| {
                    plugin
                        .eval(
                            f,
                            |ctx| vec![target.val(ctx)],
                            |ctx, value| truthy(ctx, value),
                        )
                        .unwrap_or(false)
                };
                if item.when.as_ref().is_some_and(|when| !truthy(when)) {
                    continue;
                }
                let part = |value: &rune_psychoscript::JsVal| {
                    plugin.running()?.with_ctx(|ctx| {
                        let mut value = value.val(ctx);
                        if ctx.is_fn(value) {
                            let target = target.val(ctx);
                            value = ctx.call_fn_val(value, Val::UNDEFINED, &[target]).ok()?;
                        }
                        ctx.as_str(value)
                    })?
                };
                let Some(label) = part(&item.label) else {
                    continue;
                };
                out.push(Entry {
                    plugin: plugin.id.clone(),
                    label,
                    icon: item.icon.as_ref().and_then(part),
                    active: item.active.as_ref().is_some_and(truthy),
                    item,
                });
            }
        }
        out
    }

    /// Runs a button or menu entry. It may be an async function.
    pub fn run(&self, plugin: &str, item: &Item, target: Target<'_>, tx: &mut Tx) {
        self.spawn(plugin, &item.run, |ctx| vec![target.val(ctx)], tx);
    }

    /// Runs a line of a menu that the plugin opened.
    pub fn choose(&self, plugin: &str, choice: &Choice, tx: &mut Tx) {
        self.spawn(plugin, &choice.run, |_| Vec::new(), tx);
    }

    /// Runs a modal's submit function with the texts of the plugin's inputs.
    pub fn submit(&self, plugin: &str, submit: &JsFn, tx: &mut Tx) {
        let prefix = field_key(plugin, "");
        let fields: Vec<_> = self
            .shared
            .fields
            .borrow()
            .iter()
            .filter_map(|(key, field)| {
                Some((
                    key.strip_prefix(&prefix)?.to_owned(),
                    field.edit.text.clone(),
                ))
            })
            .collect();
        let args = |ctx: &mut HostCtx<'_>| {
            vec![Record::build(ctx, fields.len(), |out| {
                for (key, value) in &fields {
                    out.str(key, value);
                }
            })]
        };
        self.spawn(plugin, submit, args, tx);
    }

    /// Runs the plugin function for a key press. Returns whether one took it.
    pub fn press_shortcut(&self, pressed: &Shortcut, tx: &mut Tx) -> bool {
        for plugin in self.running() {
            let run = plugin
                .registry
                .borrow()
                .shortcuts
                .iter()
                .find(|(shortcut, _)| shortcut == pressed)
                .map(|(_, run)| run.clone());
            if let Some(run) = run {
                self.spawn(&plugin.id, &run, |_| Vec::new(), tx);
                return true;
            }
        }
        false
    }

    fn spawn(
        &self,
        plugin: &str,
        f: &JsFn,
        args: impl FnOnce(&mut HostCtx<'_>) -> Vec<Val>,
        tx: &mut Tx,
    ) {
        if let Some(plugin) = self.get(plugin)
            && let Some(script) = plugin.running()
        {
            plugin.judge(script.spawn_fn_with(f, args, Some(tx)));
        }
    }

    /// Whether a plugin listens, so that the app builds no values for nobody.
    pub fn listens(&self, event: &str) -> bool {
        self.running()
            .any(|plugin| plugin.registry.borrow().events.contains_key(event))
    }

    /// Tells the plugins about a change in the huddle that the user is in.
    pub fn emit_huddle(&self, change: &Value) {
        if self.listens("huddle") {
            let change = Data::from_json(change);
            self.emit("huddle", |ctx| vec![change.to_val(ctx)]);
        }
    }

    pub fn emit(&self, event: &str, args: impl Fn(&mut HostCtx<'_>) -> Vec<Val>) {
        for plugin in &self.list {
            self.emit_to(plugin, event, &args);
        }
    }

    fn emit_to(&self, plugin: &Plugin, event: &str, args: impl Fn(&mut HostCtx<'_>) -> Vec<Val>) {
        let Some(script) = plugin.running() else {
            return;
        };
        let listeners = plugin.registry.borrow().events.get(event).cloned();
        for f in listeners.into_iter().flatten() {
            plugin.judge(script.spawn_fn_with(&f, &args, None));
        }
    }

    /// Tells the plugins that a loaded workspace is open now.
    pub fn workspace_ready(&mut self, team: &str) {
        self.set_workspace(team);
        self.emit("ready", |_| Vec::new());
    }

    /// Tells the plugins what arrived. The store must have it already.
    pub fn notice(&mut self, event: &Event) {
        match event {
            Event::Boot(boot) => self.workspace_ready(&boot.team.id),
            Event::Message { channel, message } => self.emit_message("message", channel, message),
            Event::Changed { channel, message } => self.emit_message("change", channel, message),
            Event::Deleted { channel, ts } => self.emit_fields("delete", |out| {
                out.str("channel", channel).str("ts", &ts.to_string());
            }),
            Event::Reaction {
                channel,
                ts,
                name,
                user,
                added,
            } => self.emit_fields("reaction", |out| {
                out.str("channel", channel)
                    .str("ts", &ts.to_string())
                    .str("name", name)
                    .str("user", user)
                    .bool("added", *added);
            }),
            Event::Typing { channel, user, .. } => self.emit_fields("typing", |out| {
                out.str("channel", channel).str("user", user);
            }),
            Event::Presence { users, active } => self.emit_fields("presence", |out| {
                host::strings(out, "users", users.iter().map(Id::as_str));
                out.bool("active", *active);
            }),
            Event::View {
                token: Some(token),
                id,
                ..
            } => self.emit_fields("view_opened", |out| {
                out.str("client_token", token);
                out.str("view_id", id);
            }),
            Event::Other { kind, value } if self.listens(kind) => {
                let value = Data::from_json(value);
                self.emit(kind, |ctx| vec![value.to_val(ctx)]);
            }
            Event::Joined {
                channel,
                user,
                joined,
            } => {
                let kind = if *joined {
                    "member_joined_channel"
                } else {
                    "member_left_channel"
                };
                if self.listens(kind) {
                    self.emit_fields(kind, |out| {
                        out.str("channel", channel).str("user", user);
                    });
                }
            }
            _ => {}
        }
    }

    fn emit_fields(&self, event: &str, fill: impl Fn(&mut Record<'_, '_>)) {
        if self.listens(event) {
            self.emit(event, |ctx| vec![Record::build(ctx, 5, &fill)]);
        }
    }

    fn emit_message(&self, event: &str, channel: &Id, message: &Message) {
        if self.listens(event) {
            self.emit(event, |ctx| vec![message_val(ctx, channel, message)]);
        }
    }

    pub fn emit_open(&self, open: &Open) {
        if self.listens("open") {
            self.emit("open", |ctx| vec![place_val(ctx, open)]);
        }
    }
}

/// Reads the default from the source, so that a plugin that is off needs no VM.
fn on_by_default(sources: &Sources) -> bool {
    sources
        .get("init.tsx")
        .is_some_and(|source| source.contains("enabledByDefault: true"))
}

fn string(ctx: &HostCtx<'_>, value: Val) -> Option<String> {
    ctx.as_str(value).filter(|text| !text.is_empty())
}

fn truthy(ctx: &HostCtx<'_>, value: Val) -> bool {
    match Data::from_val(ctx, value) {
        Data::Nil | Data::Bool(false) | Data::Integer(0) => false,
        Data::String(text) => !text.is_empty(),
        _ => true,
    }
}

/// Calls the plugin's `start(taut)` with its options in place.
fn start(
    ctx: &mut HostCtx<'_>,
    plugin: Val,
    config: &serde_json::Map<String, Value>,
) -> Result<(), JsError> {
    let Some(start) = ctx.obj_get_str(plugin, "start") else {
        return Err(JsError::missing("a plugin needs `start(taut)`"));
    };
    let taut = ctx.get_global("__taut").unwrap_or(Val::UNDEFINED);
    ctx.set_global("__taut", Val::UNDEFINED);
    let config = Data::from_json(&Value::Object(config.clone())).to_val(ctx);
    ctx.obj_set_str(taut, "config", config);
    ctx.call_fn_val(start, plugin, &[taut])
        .map(|_| ())
        .map_err(|error| JsError::runtime(ctx.format_val(error)))
}

fn read_meta(ctx: &HostCtx<'_>, plugin: Val) -> Meta {
    let get = |key: &str| {
        ctx.obj_get_str(plugin, key)
            .map(|value| Data::from_val(ctx, value))
            .unwrap_or_default()
    };
    let string = |key: &str| get(key).as_str().unwrap_or_default().to_owned();
    let strings = |key: &str| {
        rules::list(&get(key))
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect()
    };
    let mut options = Vec::new();
    // Read in the order the plugin wrote them, which a map would lose.
    if let Some(config) = ctx.obj_get_str(plugin, "config") {
        ctx.obj_for_each(config, |key, value| {
            options.push(read_opt(key, &Data::from_val(ctx, value)));
        });
    }
    Meta {
        name: string("name"),
        description: string("description"),
        authors: strings("authors"),
        category: string("category"),
        hack_club_only: get("hackClubOnly").as_bool().unwrap_or(false),
        enabled_by_default: get("enabledByDefault").as_bool().unwrap_or(false),
        options,
        hosts: strings("hosts"),
        slack: strings("slack"),
    }
}

fn read_opt(key: &str, value: &Data) -> Opt {
    let text = |name: &str| value.get(name).as_str().unwrap_or_default().to_owned();
    let (kind, default) = match value.get("option").as_str() {
        Some(kind) => (kind.to_owned(), value.get("value").to_json()),
        None => ("auto".to_owned(), value.to_json()),
    };
    let label = text("label");
    let kind = match (kind.as_str(), &default) {
        ("choice", _) => OptKind::Choice(
            rules::list(value.get("choices"))
                .filter_map(|choice| match choice {
                    Data::String(value) => Some((value.clone(), value.clone())),
                    choice => Some((
                        choice.get("value").as_str()?.to_owned(),
                        choice.get("label").as_str()?.to_owned(),
                    )),
                })
                .collect(),
        ),
        ("number", _) | ("auto", Value::Number(_)) => OptKind::Number {
            min: value.get("min").as_f64(),
            max: value.get("max").as_f64(),
        },
        ("color", _) => OptKind::Color,
        ("secret", _) => OptKind::Secret,
        ("list", _) | (_, Value::Array(_)) => OptKind::List,
        (_, Value::Bool(_)) => OptKind::Bool,
        _ => OptKind::Text,
    };
    Opt {
        key: key.to_owned(),
        label: if label.is_empty() { title(key) } else { label },
        help: text("help"),
        kind,
        default,
    }
}

/// `maxAvatars` as `Max avatars`.
fn title(key: &str) -> String {
    let mut out = String::with_capacity(key.len() + 4);
    for (at, c) in key.chars().enumerate() {
        if at == 0 {
            out.extend(c.to_uppercase());
        } else if c.is_uppercase() {
            out.push(' ');
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// The plugin's defaults with the user's values over them.
fn merged(
    options: &[Opt],
    chosen: Option<&serde_json::Map<String, Value>>,
) -> serde_json::Map<String, Value> {
    options
        .iter()
        .map(|opt| {
            let value = chosen
                .and_then(|chosen| chosen.get(&opt.key))
                // A new version of a plugin can change an option's type.
                .filter(|value| {
                    std::mem::discriminant(*value) == std::mem::discriminant(&opt.default)
                })
                .unwrap_or(&opt.default);
            (opt.key.clone(), value.clone())
        })
        .collect()
}

/// Finds plugins: `Name.tsx`, or a folder `Name/` with an `init` or `index` file.
fn read_folder(folder: &Path) -> Vec<(String, PathBuf, Sources)> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(folder) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(['.', '_']) || name.ends_with(".d.ts") {
            continue;
        }
        if path.is_dir() {
            let Ok(sources) = Sources::from_dir(&path) else {
                continue;
            };
            let entry = ["index.tsx", "index.ts", "index.js", "index.jsx"]
                .into_iter()
                .find(|entry| sources.get(entry).is_some());
            let sources = match entry {
                Some(entry) => sources.entry(entry),
                None if sources.paths().any(|path| path.starts_with("init.")) => sources,
                None => continue,
            };
            out.push((name, path, sources));
            continue;
        }
        let Some((stem, "tsx" | "ts" | "jsx" | "js")) = name.rsplit_once('.') else {
            continue;
        };
        if let Ok(source) = std::fs::read_to_string(&path) {
            // TypeScript syntax is a superset, so one entry name fits every kind.
            let sources = Sources::new().with("init.tsx", source);
            out.push((stem.to_owned(), path, sources));
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

#[cfg(test)]
#[path = "manager_tests.rs"]
mod tests;
