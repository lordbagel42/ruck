//! The native side of the `taut` module: what a plugin registers and what it can ask for.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::Rc;

use rune::TextEdit;
use rune_psychoscript::psychoscript::CompiledModule;
use rune_psychoscript::{
    Completer, Data, DirectArgs, Host, HostCtx, JsError, JsFn, JsResult, JsVal, Record, Val,
};
use rustc_hash::FxHashMap;
use taut_slack::body::{self, Block, Inline};
use taut_slack::client::Fetch;
use taut_slack::huddles::Huddle;
use taut_slack::model::{Channel, ChannelKind, Message, User};
use taut_slack::{Id, Store, Ts};

use crate::manager::Meta;
use crate::rules::{self, LinkRule, TextRule};

/// Everything a plugin can hook with a function. `on.<event>` hooks are separate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Hook {
    ChannelName,
    /// The name of a conversation that Slack does not show the user.
    ChannelMissing,
    /// How much to blur a conversation's name and its messages in lists.
    ChannelBlur,
    ChannelBadge,
    ChannelHeader,
    /// How many members the header shows.
    ChannelCount,
    /// More conversations for the `#` list of the message box.
    ChannelFind,
    MemberName,
    MemberBadge,
    MemberProfile,
    MessageDecorate,
    MessageFooter,
    MessageText,
    ReactionExtra,
    /// Before the user's own reaction goes out.
    ReactionAdd,
    ComposerBanner,
    /// Something to show instead of the message box.
    ComposerReplace,
    ComposerSend,
    /// Whether Slack may keep the text of a message box.
    ComposerDraft,
    ComposerTyping,
    ComposerUpload,
    TypingText,
    /// The line of people who type, drawn by the plugin.
    TypingView,
    ThreadHeader,
    /// Whether a message may notify.
    Notify,
    WindowOverlay,
    /// The content of a tab beside a huddle's thread.
    HuddleTab,
    SettingsPanel,
}

const HOOKS: usize = Hook::SettingsPanel as usize + 1;

impl Hook {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "channel.name" => Self::ChannelName,
            "channel.missing" => Self::ChannelMissing,
            "channel.blur" => Self::ChannelBlur,
            "channel.badge" => Self::ChannelBadge,
            "channel.header" => Self::ChannelHeader,
            "channel.count" => Self::ChannelCount,
            "channel.find" => Self::ChannelFind,
            "member.name" => Self::MemberName,
            "member.badge" => Self::MemberBadge,
            "member.profile" => Self::MemberProfile,
            "message.decorate" => Self::MessageDecorate,
            "message.footer" => Self::MessageFooter,
            "message.text" => Self::MessageText,
            "reaction.extra" => Self::ReactionExtra,
            "reaction.add" => Self::ReactionAdd,
            "composer.banner" => Self::ComposerBanner,
            "composer.replace" => Self::ComposerReplace,
            "composer.send" => Self::ComposerSend,
            "composer.draft" => Self::ComposerDraft,
            "composer.typing" => Self::ComposerTyping,
            "composer.upload" => Self::ComposerUpload,
            "typing.text" => Self::TypingText,
            "typing.view" => Self::TypingView,
            "thread.header" => Self::ThreadHeader,
            "notify" => Self::Notify,
            "window.overlay" => Self::WindowOverlay,
            "huddle.tab" => Self::HuddleTab,
            "settings.panel" => Self::SettingsPanel,
            _ => return None,
        })
    }
}

/// Where a plugin can add a button or a menu entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    MessageAction,
    /// After the reactions of a message.
    ReactionButton,
    MemberMenu,
    ChannelMenu,
    ComposerButton,
    /// Beside the search button at the top of the window.
    WindowButton,
}

impl Place {
    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "message.action" => Self::MessageAction,
            "reaction.button" => Self::ReactionButton,
            "member.menu" => Self::MemberMenu,
            "channel.menu" => Self::ChannelMenu,
            "composer.button" => Self::ComposerButton,
            "window.button" => Self::WindowButton,
            _ => return None,
        })
    }
}

/// A button or menu entry. Every part except `run` can be a value or a function of the target.
pub struct Item {
    pub place: Place,
    pub label: JsVal,
    pub icon: Option<JsVal>,
    pub active: Option<JsFn>,
    pub when: Option<JsFn>,
    pub run: JsFn,
}

/// One line of a menu that a plugin opened.
#[derive(Clone)]
pub struct Choice {
    pub label: String,
    pub emoji: String,
    pub run: JsFn,
}

impl fmt::Debug for Choice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.label)
    }
}

/// A window a plugin opened over the app.
#[derive(Clone)]
pub struct Modal {
    pub title: String,
    pub submit: Option<String>,
    pub danger: bool,
    pub render: JsFn,
    pub on_submit: Option<JsFn>,
}

impl fmt::Debug for Modal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.title)
    }
}

/// Something a plugin asked the app to do.
#[derive(Debug)]
pub enum Action {
    Toast(String),
    Copy(String),
    OpenUrl(String),
    OpenChannel(Id),
    /// A conversation, a thread's root and maybe a reply to show.
    OpenThread(Id, Ts, Option<Ts>),
    OpenMessage(Id, Ts),
    OpenProfile(Id),
    Send {
        channel: Id,
        text: String,
        thread: Option<Ts>,
    },
    React {
        channel: Id,
        ts: Ts,
        name: String,
    },
    Join(Id),
    MarkRead(Id),
    /// Puts text at the caret of the message box.
    Insert(String),
    /// Gives an empty message box this text, in Slack's markup.
    Fill(Open, String),
    ClearBox(Open),
    Modal(Modal),
    /// Opens a menu at the button that the user pressed.
    Menu(Vec<Choice>),
    CloseModal,
    Slack {
        request: u64,
        method: String,
        params: Vec<(String, String)>,
    },
    Fetch {
        request: u64,
        fetch: Fetch,
    },
}

/// What one running plugin registered. It goes away with the plugin's VM.
#[derive(Default)]
pub struct Registry {
    hooks: [Vec<JsFn>; HOOKS],
    pub events: FxHashMap<String, Vec<JsFn>>,
    pub items: Vec<Rc<Item>>,
    pub text_rules: Vec<TextRule>,
    pub link_rules: Vec<LinkRule>,
    pub shortcuts: Vec<(Shortcut, JsFn)>,
    pub settings: FxHashMap<String, Data>,
    /// Hosts that `taut.fetch` may reach.
    hosts: Vec<String>,
    /// Methods of Slack that the plugin may call.
    slack: Vec<String>,
    /// Whether `start` runs or ran. What the file does before that must not reach the user.
    started: bool,
}

/// What the app's own `ui` nodes know about the plugin that draws them.
#[derive(Clone)]
pub struct Owner {
    pub id: Rc<str>,
    pub(crate) registry: Rc<RefCell<Registry>>,
    pub(crate) shared: Rc<Shared>,
}

impl Owner {
    /// Whether the plugin may show the picture at a URL. A picture's address can carry data out.
    pub fn may_show(&self, url: &str) -> bool {
        let slack = [
            "files.slack.com",
            "emoji.slack-edge.com",
            "avatars.slack-edge.com",
        ];
        let slack = slack.map(str::to_owned);
        let test = &*self.shared.test_origin.borrow();
        (!test.is_empty() && url.starts_with(test))
            || allowed(url, &slack)
            || allowed(url, &self.registry.borrow().hosts)
    }
}

impl Registry {
    pub fn hooks(&self, hook: Hook) -> &[JsFn] {
        &self.hooks[hook as usize]
    }

    /// Lets the plugin do what it says about itself.
    pub fn allow(&mut self, meta: &Meta) {
        self.hosts.clone_from(&meta.hosts);
        self.slack.clone_from(&meta.slack);
        self.started = true;
    }

    fn check_started(&self) -> Result<(), String> {
        let early = || "do this in `start` or later".to_owned();
        self.started.then_some(()).ok_or_else(early)
    }

    fn check_method(&self, method: &str) -> Result<(), String> {
        let known = self.slack.iter().any(|allowed| allowed == method);
        let missing = || format!("{method} is not in this plugin's `slack` list");
        known.then_some(()).ok_or_else(missing)
    }
}

/// A key with the modifiers that must be down. `command` is Cmd on a Mac and Ctrl elsewhere.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shortcut {
    pub key: String,
    pub command: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Shortcut {
    /// Reads `mod+shift+p`. A shortcut without `mod` or `alt` would fire while someone types.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.to_lowercase();
        let mut parts: Vec<_> = text.split('+').map(str::trim).collect();
        let key = parts.pop().filter(|key| !key.is_empty())?.to_owned();
        let has = |names: &[&str]| parts.iter().any(|part| names.contains(part));
        let shortcut = Self {
            key,
            command: has(&["mod", "cmd", "ctrl"]),
            shift: has(&["shift"]),
            alt: has(&["alt", "option"]),
        };
        (shortcut.command || shortcut.alt).then_some(shortcut)
    }
}

/// The text of one `ui.input`.
#[derive(Default)]
pub struct Field {
    pub edit: TextEdit,
    /// The `value` the plugin gave last. A new one replaces the text.
    given: String,
}

/// Which conversation and thread the window shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Open {
    pub channel: Option<Id>,
    pub thread: Option<Ts>,
}

/// State that all plugins and the app share on the UI thread.
#[derive(Default)]
pub struct Shared {
    pub store: Rc<RefCell<Store>>,
    pub open: RefCell<Open>,
    /// The huddle that the user is in.
    pub huddle: RefCell<Option<Huddle>>,
    /// The inputs that plugins drew, by [`field_key`].
    pub fields: RefCell<FxHashMap<String, Field>>,
    /// Where the pointer is in the window, and the window's size, in points.
    pub pointer: Cell<[f32; 2]>,
    pub window: Cell<[f32; 2]>,
    /// The address of a local test workspace, which serves its own pictures.
    pub test_origin: RefCell<String>,
    /// Set when a plugin's own UI changed and nothing else did.
    pub redraw: Cell<bool>,
    /// `(plugin ID, action)`, for the app to take.
    pub actions: RefCell<Vec<(Rc<str>, Action)>>,
    pub requests: RefCell<FxHashMap<u64, Completer>>,
    pub storage: RefCell<Storage>,
    next_request: Cell<u64>,
    /// Grows when anything a plugin draws may have changed.
    pub epoch: Cell<u64>,
}

impl Shared {
    pub fn new(store: Rc<RefCell<Store>>) -> Self {
        Self {
            store,
            ..Self::default()
        }
    }

    pub fn refresh(&self) {
        self.epoch.set(self.epoch.get() + 1);
    }

    /// The input a plugin draws. `value` is its first text, and replaces the text when it changes.
    pub fn field(&self, key: &str, value: &str) -> TextEdit {
        let mut fields = self.fields.borrow_mut();
        let known = fields.contains_key(key);
        let field = fields.entry(key.to_owned()).or_default();
        if !known || field.given != value {
            value.clone_into(&mut field.given);
            if field.edit.text != value {
                field.edit = TextEdit::new(value);
            }
        }
        field.edit.clone()
    }

    /// Forgets the texts in a plugin's inputs, so that they start from their `value` again.
    fn clear_fields(&self, plugin: &str) {
        let prefix = field_key(plugin, "");
        self.fields
            .borrow_mut()
            .retain(|key, _| !key.starts_with(&prefix));
    }
}

/// A plugin reads only its own inputs.
pub fn field_key(plugin: &str, key: &str) -> String {
    format!("{plugin}/{key}")
}

/// Saved plugin data, by plugin ID.
#[derive(Default)]
pub struct Storage {
    pub data: serde_json::Map<String, serde_json::Value>,
    pub dirty: bool,
}

thread_local! {
    /// The `taut` module, which `build.rs` compiled. Every plugin's VM runs it, so it is read once.
    static API: Result<CompiledModule, String> =
        CompiledModule::from_bytes(include_bytes!(concat!(env!("OUT_DIR"), "/taut.psbc")))
            .map_err(|error| error.to_string());
}

/// Binds the `taut` module into a new VM.
pub fn bind(
    host: &mut Host<'_>,
    id: &Rc<str>,
    shared: &Rc<Shared>,
    registry: &Rc<RefCell<Registry>>,
) -> JsResult<()> {
    *registry.borrow_mut() = Registry::default();
    let request = {
        let (id, shared, registry) = (id.clone(), shared.clone(), registry.clone());
        host.async_function("request", move |ctx, args, done| {
            request(ctx, &args, done, &id, &shared, &registry)
        })?
    };
    let ui = host.get_module("@rune/ui").unwrap_or(Val::UNDEFINED);
    let ctx = host.ctx();
    let native = ctx.new_object(12);
    let add = |ctx: &mut HostCtx<'_>, name: &str, f: Native| {
        let (id, shared, registry) = (id.clone(), shared.clone(), registry.clone());
        let function = ctx.new_local_fn(name, move |ctx, args| {
            let scope = Scope {
                id: &id,
                shared: &shared,
                registry: &registry,
            };
            f(ctx, &args, &scope).map_err(|message| ctx.type_error(&message))
        });
        ctx.obj_set_str(native, name, function);
    };
    add(ctx, "hook", hook);
    add(ctx, "item", item);
    add(ctx, "set", set);
    add(ctx, "act", act);
    add(ctx, "modal", modal);
    add(ctx, "menu", menu);
    add(ctx, "shortcut", shortcut);
    add(ctx, "get", get);
    add(ctx, "load", |ctx, _, scope| {
        let storage = scope.shared.storage.borrow();
        Ok(match storage.data.get(&**scope.id) {
            Some(value) => Data::from_json(value).to_val(ctx),
            None => Val::UNDEFINED,
        })
    });
    add(ctx, "save", |ctx, args, scope| {
        let value = Data::from_val(ctx, args.get(0)).to_json();
        let mut storage = scope.shared.storage.borrow_mut();
        storage.data.insert(scope.id.to_string(), value);
        storage.dirty = true;
        Ok(Val::UNDEFINED)
    });
    ctx.obj_set_str(native, "request", request);

    let failed = |ctx: &mut HostCtx<'_>, error: Val| JsError::runtime(ctx.format_val(error));
    let api = API.with(|api| {
        let api = api.as_ref().map_err(JsError::runtime)?;
        ctx.eval_compiled(api).map_err(|error| failed(ctx, error))
    })?;
    let create = ctx
        .obj_get_str(api, "create")
        .ok_or_else(|| JsError::missing("taut.js has no create()"))?;
    let module = ctx
        .call_fn_val(create, Val::UNDEFINED, &[native, ui])
        .map_err(|error| failed(ctx, error))?;
    // The start hook takes this and gives it to the plugin.
    let taut = ctx.obj_get_str(module, "taut").unwrap_or(Val::UNDEFINED);
    ctx.set_global("__taut", taut);
    host.register_module("taut", module);
    Ok(())
}

struct Scope<'a> {
    id: &'a Rc<str>,
    shared: &'a Rc<Shared>,
    registry: &'a Rc<RefCell<Registry>>,
}

type Native = fn(&mut HostCtx<'_>, &DirectArgs<'_>, &Scope<'_>) -> Result<Val, String>;

fn text(ctx: &HostCtx<'_>, value: Val, what: &str) -> Result<String, String> {
    ctx.as_str(value)
        .ok_or_else(|| format!("{what} must be text"))
}

fn hook(ctx: &mut HostCtx<'_>, args: &DirectArgs<'_>, scope: &Scope<'_>) -> Result<Val, String> {
    let name = text(ctx, args.get(0), "the hook's name")?;
    let function = JsFn::pin(ctx, args.get(1)).ok_or("a hook needs a function")?;
    let mut registry = scope.registry.borrow_mut();
    if let Some(event) = name.strip_prefix("on.") {
        registry
            .events
            .entry(event.to_owned())
            .or_default()
            .push(function);
    } else {
        let hook = Hook::parse(&name).ok_or_else(|| format!("there is no hook {name}"))?;
        registry.hooks[hook as usize].push(function);
    }
    Ok(Val::UNDEFINED)
}

fn item(ctx: &mut HostCtx<'_>, args: &DirectArgs<'_>, scope: &Scope<'_>) -> Result<Val, String> {
    let place = text(ctx, args.get(0), "the place")?;
    let place = Place::parse(&place).ok_or_else(|| format!("there is no place {place}"))?;
    let spec = args.get(1);
    let function = |ctx: &mut HostCtx<'_>, name: &str| {
        let value = ctx.obj_get_str(spec, name)?;
        JsFn::pin(ctx, value)
    };
    let run = function(ctx, "run").ok_or("run must be a function")?;
    let when = function(ctx, "when");
    let active = function(ctx, "active");
    let label = ctx.obj_get_str(spec, "label").unwrap_or(Val::UNDEFINED);
    let label = JsVal::pin(ctx, label).ok_or("label must be text or a function")?;
    let icon = ctx
        .obj_get_str(spec, "icon")
        .and_then(|icon| JsVal::pin(ctx, icon));
    scope.registry.borrow_mut().items.push(Rc::new(Item {
        place,
        label,
        icon,
        active,
        when,
        run,
    }));
    Ok(Val::UNDEFINED)
}

fn set(ctx: &mut HostCtx<'_>, args: &DirectArgs<'_>, scope: &Scope<'_>) -> Result<Val, String> {
    let name = text(ctx, args.get(0), "the setting's name")?;
    let value = Data::from_val(ctx, args.get(1));
    let mut registry = scope.registry.borrow_mut();
    match name.as_str() {
        "text.rules" => registry.text_rules = rules::text_rules(&value)?,
        "link.rules" => registry.link_rules = rules::link_rules(&value),
        _ => {
            registry.settings.insert(name, value);
        }
    }
    scope.shared.refresh();
    Ok(Val::UNDEFINED)
}

fn act(ctx: &mut HostCtx<'_>, args: &DirectArgs<'_>, scope: &Scope<'_>) -> Result<Val, String> {
    let name = text(ctx, args.get(0), "the action's name")?;
    let list = args.get(1);
    let arg = |ctx: &HostCtx<'_>, index: usize, what: &str| {
        let value = ctx.array_get(list, index).unwrap_or(Val::UNDEFINED);
        ctx.as_str(value)
            .filter(|text| !text.is_empty() && text != "undefined" && text != "null")
            .ok_or_else(|| format!("{name} needs {what}"))
    };
    let id = |ctx: &HostCtx<'_>, index, what| arg(ctx, index, what).map(Id::from);
    let ts = |ctx: &HostCtx<'_>, index, what| {
        let text = arg(ctx, index, what)?;
        Ts::parse(&text).ok_or_else(|| format!("{text} is not a message timestamp"))
    };
    let action = match name.as_str() {
        "refresh" => {
            scope.shared.refresh();
            return Ok(Val::UNDEFINED);
        }
        "redraw" => {
            scope.shared.redraw.set(true);
            return Ok(Val::UNDEFINED);
        }
        "toast" => Action::Toast(arg(ctx, 0, "text")?),
        "copy" => Action::Copy(arg(ctx, 0, "text")?),
        "openUrl" => {
            let url = arg(ctx, 0, "a URL")?;
            // Other schemes can start programs.
            if !url.starts_with("https://") && !url.starts_with("http://") {
                return Err(format!("{url} is not a web address"));
            }
            Action::OpenUrl(url)
        }
        "openChannel" => Action::OpenChannel(id(ctx, 0, "a channel ID")?),
        "openThread" => Action::OpenThread(
            id(ctx, 0, "a channel ID")?,
            ts(ctx, 1, "a timestamp")?,
            ts(ctx, 2, "a timestamp").ok(),
        ),
        "openMessage" => {
            Action::OpenMessage(id(ctx, 0, "a channel ID")?, ts(ctx, 1, "a timestamp")?)
        }
        "openProfile" => Action::OpenProfile(id(ctx, 0, "a user ID")?),
        "send" => Action::Send {
            channel: id(ctx, 0, "a channel ID")?,
            text: arg(ctx, 1, "text")?,
            thread: ts(ctx, 2, "a timestamp").ok(),
        },
        "react" => Action::React {
            channel: id(ctx, 0, "a channel ID")?,
            ts: ts(ctx, 1, "a timestamp")?,
            name: arg(ctx, 2, "an emoji name")?,
        },
        "join" => Action::Join(id(ctx, 0, "a channel ID")?),
        "markRead" => Action::MarkRead(id(ctx, 0, "a channel ID")?),
        "insert" => Action::Insert(arg(ctx, 0, "text")?),
        "fill" => {
            let open = Open {
                channel: Some(id(ctx, 0, "a channel ID")?),
                thread: ts(ctx, 1, "a timestamp").ok(),
            };
            match arg(ctx, 2, "text") {
                Ok(text) => Action::Fill(open, text),
                Err(_) => Action::ClearBox(open),
            }
        }
        "closeModal" => Action::CloseModal,
        _ => return Err(format!("there is no action {name}")),
    };
    let registry = scope.registry.borrow();
    registry.check_started()?;
    match &action {
        Action::Send { .. } => registry.check_method("chat.postMessage")?,
        Action::React { .. } => registry.check_method("reactions.add")?,
        Action::Join(_) => registry.check_method("conversations.join")?,
        Action::MarkRead(_) => registry.check_method("conversations.mark")?,
        _ => {}
    }
    push(scope.shared, scope.id, action);
    Ok(Val::UNDEFINED)
}

fn push(shared: &Shared, id: &Rc<str>, action: Action) {
    shared.actions.borrow_mut().push((id.clone(), action));
}

fn shortcut(
    ctx: &mut HostCtx<'_>,
    args: &DirectArgs<'_>,
    scope: &Scope<'_>,
) -> Result<Val, String> {
    let keys = text(ctx, args.get(0), "the shortcut")?;
    let run = JsFn::pin(ctx, args.get(1)).ok_or("a shortcut needs a function")?;
    let keys = Shortcut::parse(&keys)
        .ok_or_else(|| format!("the shortcut {keys} needs mod or alt, and a key"))?;
    scope.registry.borrow_mut().shortcuts.push((keys, run));
    Ok(Val::UNDEFINED)
}

fn modal(ctx: &mut HostCtx<'_>, args: &DirectArgs<'_>, scope: &Scope<'_>) -> Result<Val, String> {
    let spec = args.get(0);
    let function = |ctx: &mut HostCtx<'_>, name: &str| {
        let value = ctx.obj_get_str(spec, name)?;
        JsFn::pin(ctx, value)
    };
    let render = function(ctx, "render").ok_or("a modal needs render()")?;
    let on_submit = function(ctx, "onSubmit");
    let string = |ctx: &HostCtx<'_>, name: &str| {
        ctx.obj_get_str(spec, name)
            .and_then(|value| ctx.as_str(value))
    };
    let modal = Modal {
        title: string(ctx, "title").unwrap_or_default(),
        submit: string(ctx, "submit").or_else(|| on_submit.is_some().then(|| "Save".to_owned())),
        danger: matches!(ctx.obj_get_str(spec, "danger"), Some(value) if value.as_bool() == Some(true)),
        render,
        on_submit,
    };
    scope.registry.borrow().check_started()?;
    scope.shared.clear_fields(scope.id);
    push(scope.shared, scope.id, Action::Modal(modal));
    Ok(Val::UNDEFINED)
}

fn menu(ctx: &mut HostCtx<'_>, args: &DirectArgs<'_>, scope: &Scope<'_>) -> Result<Val, String> {
    let list = args.get(0);
    let mut choices = Vec::new();
    let line = |ctx: &HostCtx<'_>, at| {
        let line = ctx.array_get(list, at);
        line.filter(|line| !matches!(line, Val::Undefined))
    };
    while let Some(spec) = line(ctx, choices.len()) {
        let run = ctx.obj_get_str(spec, "run");
        let run = run.and_then(|run| JsFn::pin(ctx, run));
        let text = |ctx: &HostCtx<'_>, name: &str| {
            let value = ctx.obj_get_str(spec, name);
            value.and_then(|value| ctx.as_str(value))
        };
        choices.push(Choice {
            label: text(ctx, "label").ok_or("a line of a menu needs a label")?,
            emoji: text(ctx, "emoji").unwrap_or_default(),
            run: run.ok_or("a line of a menu needs run()")?,
        });
    }
    scope.registry.borrow().check_started()?;
    push(scope.shared, scope.id, Action::Menu(choices));
    Ok(Val::UNDEFINED)
}

fn get(ctx: &mut HostCtx<'_>, args: &DirectArgs<'_>, scope: &Scope<'_>) -> Result<Val, String> {
    let what = text(ctx, args.get(0), "the kind")?;
    let store = scope
        .shared
        .store
        .try_borrow()
        .map_err(|_| "the workspace is changing; read it from a hook or an event".to_owned())?;
    let key = ctx.as_str(args.get(1)).unwrap_or_default();
    Ok(match what.as_str() {
        "me" => ctx.new_str(&store.me),
        "team" => Record::build(ctx, 2, |out| {
            out.str("id", &store.team.id).str("name", &store.team.name);
        }),
        "user" => match store.user(&key) {
            Some(user) => user_val(ctx, user),
            None => Val::NULL,
        },
        "active" => Val::from(store.is_active(&key)),
        "away" => Val::from(store.is_away),
        "channels" => {
            let channels: Vec<Val> = store
                .channels()
                .map(|channel| channel_val(ctx, channel))
                .collect();
            ctx.new_array_from(&channels)
        }
        "users" => {
            let users: Vec<Val> = store.users().map(|user| user_val(ctx, user)).collect();
            ctx.new_array_from(&users)
        }
        "channel" => match store.channel(&key) {
            Some(channel) => channel_val(ctx, channel),
            None => Val::NULL,
        },
        "message" | "body" => {
            let ts = ctx.as_str(args.get(2)).as_deref().and_then(Ts::parse);
            let channel = Id::from(key);
            match ts.and_then(|ts| store.message(&channel, ts)) {
                Some(message) if what == "body" => ctx.new_str(&body::to_mrkdwn(&message.body)),
                Some(message) => message_val(ctx, &channel, message),
                None => Val::NULL,
            }
        }
        "huddle" => match &*scope.shared.huddle.borrow() {
            Some(huddle) => Data::from_json(&huddle_json(huddle)).to_val(ctx),
            None => Val::NULL,
        },
        "place" => place_val(ctx, &scope.shared.open.borrow()),
        "field" => {
            let key = field_key(scope.id, &key);
            match scope.shared.fields.borrow().get(&key) {
                Some(field) => ctx.new_str(&field.edit.text),
                None => Val::UNDEFINED,
            }
        }
        "richText" => {
            let block = body::to_blocks(&body::mrkdwn(&key))[0].take();
            Data::from_json(&block).to_val(ctx)
        }
        "pointer" => point_val(ctx, scope.shared.pointer.get(), ["x", "y"]),
        "window" => point_val(ctx, scope.shared.window.get(), ["width", "height"]),
        _ => return Err(format!("there is no {what} to get")),
    })
}

fn request(
    ctx: &mut HostCtx<'_>,
    args: &[Val],
    done: Completer,
    id: &Rc<str>,
    shared: &Rc<Shared>,
    registry: &Rc<RefCell<Registry>>,
) -> JsResult<()> {
    let kind = args.first().and_then(|kind| ctx.as_str(*kind));
    let input = Data::from_val(ctx, args.get(1).copied().unwrap_or(Val::UNDEFINED));
    let request = shared.next_request.get() + 1;
    let pairs = |data: &Data| match data {
        Data::Map(map) => map
            .iter()
            .filter_map(|(key, value)| Some((key.clone(), value.as_str()?.to_owned())))
            .collect(),
        _ => Vec::new(),
    };
    let action = match kind.as_deref() {
        Some("slack") => {
            let method = input.get("method").as_str().unwrap_or_default().to_owned();
            let allowed = registry.borrow().check_method(&method);
            allowed.map_err(JsError::type_error)?;
            Action::Slack {
                request,
                method,
                params: pairs(input.get("params")),
            }
        }
        Some("fetch") => {
            let url = input.get("url").as_str().unwrap_or_default().to_owned();
            if !allowed(&url, &registry.borrow().hosts) {
                return Err(JsError::type_error(format!(
                    "{url} is not in this plugin's `hosts` list"
                )));
            }
            Action::Fetch {
                request,
                fetch: Fetch {
                    url,
                    method: input.get("method").as_str().unwrap_or("GET").to_owned(),
                    headers: pairs(input.get("headers")),
                    body: input.get("body").as_str().map(str::to_owned),
                    hosts: registry.borrow().hosts.clone(),
                },
            }
        }
        _ => return Err(JsError::type_error("unknown request")),
    };
    shared.next_request.set(request);
    shared.requests.borrow_mut().insert(request, done);
    push(shared, id, action);
    Ok(())
}

/// Whether a URL's host is one that the plugin declared.
fn allowed(url: &str, hosts: &[String]) -> bool {
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return false;
    };
    let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or_default();
    // `https://good.example@evil.example/` goes to the second host.
    if authority.contains('@') {
        return false;
    }
    let host = authority.split(':').next().unwrap_or_default();
    hosts
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(host))
}

// ---- values for JavaScript ----

pub fn huddle_json(huddle: &Huddle) -> serde_json::Value {
    let by_user = |list: &[(Id, String)]| -> serde_json::Value {
        let pairs = list
            .iter()
            .map(|(user, status)| (user.to_string(), status.clone().into()));
        serde_json::Value::Object(pairs.collect())
    };
    fn ids(list: &[Id]) -> Vec<&str> {
        list.iter().map(Id::as_str).collect()
    }
    serde_json::json!({
        "id": huddle.id,
        "channel": huddle.channel.as_str(),
        "topic": huddle.name,
        "theme": huddle.theme,
        "language": huddle.language,
        "people": ids(&huddle.people),
        "cameras": ids(&huddle.cameras),
        "sharing": ids(&huddle.shares),
        "invites": by_user(&huddle.invited),
        "knocks": by_user(&huddle.knocks),
    })
}

fn point_val(ctx: &mut HostCtx<'_>, at: [f32; 2], names: [&str; 2]) -> Val {
    Record::build(ctx, 2, |out| {
        out.num(names[0], at[0].into()).num(names[1], at[1].into());
    })
}

pub fn user_val(ctx: &mut HostCtx<'_>, user: &User) -> Val {
    Record::build(ctx, 16, |out| {
        out.str("id", &user.id)
            .str("name", user.name())
            .str("handle", &user.handle)
            .str("realName", &user.real_name)
            .str("displayName", &user.display_name)
            .str("title", &user.title)
            .str("pronouns", &user.pronouns)
            .str("status", &user.status_text)
            .str("statusEmoji", &user.status_emoji)
            .opt_str("avatar", user.avatar.as_deref())
            .int("tzOffset", user.tz_offset.into())
            .bool("isBot", user.is_bot)
            .bool("isAdmin", user.is_admin)
            .bool("isGuest", user.is_guest)
            .bool("deleted", user.deleted);
    })
}

pub(crate) fn strings<'a>(
    out: &mut Record<'_, '_>,
    name: &str,
    items: impl Iterator<Item = &'a str>,
) {
    out.array(name, 0, |ctx, array| {
        for item in items {
            let item = ctx.new_str(item);
            ctx.array_push(array, item);
        }
    });
}

pub fn channel_val(ctx: &mut HostCtx<'_>, channel: &Channel) -> Val {
    Record::build(ctx, 14, |out| {
        out.str("id", &channel.id)
            .str("name", &channel.name)
            .str("kind", kind_name(channel.kind))
            .str("topic", &channel.topic)
            .str("purpose", &channel.purpose)
            .opt_str("user", channel.user.as_deref())
            .bool("isMember", channel.is_member)
            .bool("isArchived", channel.is_archived)
            .bool("isReadOnly", channel.is_read_only)
            .bool("unread", channel.has_unreads)
            .int("mentions", channel.mentions.into())
            .str("lastRead", &channel.last_read.to_string());
        for (name, rule) in [
            ("posting", &channel.posting),
            ("replying", &channel.replying),
        ] {
            if let Some(rule) = rule {
                out.record(name, 2, |out| {
                    strings(out, "roles", rule.roles.iter().map(String::as_str));
                    strings(out, "users", rule.users.iter().map(Id::as_str));
                });
            }
        }
        if let Some(members) = channel.members {
            out.int("members", members.into());
        }
    })
}

fn kind_name(kind: ChannelKind) -> &'static str {
    match kind {
        ChannelKind::Public => "public",
        ChannelKind::Private => "private",
        ChannelKind::Im => "dm",
        ChannelKind::Mpim => "group",
    }
}

pub fn message_val(ctx: &mut HostCtx<'_>, channel: &str, message: &Message) -> Val {
    message_val_as(ctx, channel, message, message.user.as_deref())
}

/// The message as sent by `user`, for plugins that run after one that changed the sender.
pub fn message_val_as(
    ctx: &mut HostCtx<'_>,
    channel: &str,
    message: &Message,
    user: Option<&str>,
) -> Val {
    let reactions: Vec<Val> = message
        .reactions
        .iter()
        .map(|reaction| reaction_val(ctx, reaction))
        .collect();
    let reactions = ctx.new_array_from(&reactions);
    Record::build(ctx, 16, |out| {
        out.str("ts", &message.ts.to_string())
            .str("channel", channel)
            .str("text", &message.text)
            .opt_str("user", user)
            .opt_str("bot", message.bot_id.as_deref())
            .opt_str("app", message.app_id.as_deref())
            .opt_str("appName", message.app_name.as_deref())
            .opt_str("botIcon", message.icon_url.as_deref())
            .opt_str("username", message.username.as_deref())
            .opt_str("subtype", message.subtype.as_deref())
            .int("replies", message.reply_count.into())
            .int("files", message.files.len() as i64)
            .bool("edited", message.edited.is_some())
            .bool("ephemeral", message.ephemeral)
            .val("reactions", reactions);
        if let Some(thread) = message.thread_ts {
            out.str("thread", &thread.to_string());
        }
        if let Some(last) = message.latest_reply {
            out.str("lastReply", &last.to_string());
        }
        if let Some(metadata) = &message.metadata
            && let Ok(metadata) = serde_json::from_str(metadata)
        {
            let metadata = Data::from_json(&metadata).to_val(out.ctx());
            out.val("metadata", metadata);
        }
        let players = || {
            message
                .attachments
                .iter()
                .filter_map(|item| item.player.as_deref())
        };
        if players().next().is_some() {
            strings(out, "players", players());
        }
        if let Some(Block::Context { text, .. }) = message.body.last() {
            let footer = body::plain_text(&[Block::Text(text.clone())], |item| match item {
                Inline::User(user, _) => format!("<@{user}>"),
                _ => String::new(),
            });
            out.str("footer", &footer);
        }
    })
}

pub fn reaction_val(ctx: &mut HostCtx<'_>, reaction: &taut_slack::model::Reaction) -> Val {
    let users: Vec<Val> = reaction
        .users
        .iter()
        .map(|user| ctx.new_str(user))
        .collect();
    let users = ctx.new_array_from(&users);
    Record::build(ctx, 3, |out| {
        out.str("name", &reaction.name)
            .int("count", reaction.count.into())
            .val("users", users);
    })
}

/// What goes out with a message, beside its text.
#[derive(Clone, Copy, Debug, Default)]
pub struct Outgoing {
    pub files: usize,
    pub broadcast: bool,
    pub scheduled: bool,
    pub command: bool,
}

pub fn outgoing_val(ctx: &mut HostCtx<'_>, open: &Open, more: Outgoing) -> Val {
    Record::build(ctx, 6, |out| {
        out.opt_str("channel", open.channel.as_deref());
        if let Some(thread) = open.thread {
            out.str("thread", &thread.to_string());
        }
        out.int("files", more.files as i64)
            .bool("broadcast", more.broadcast)
            .bool("scheduled", more.scheduled)
            .bool("command", more.command);
    })
}

pub fn place_val(ctx: &mut HostCtx<'_>, open: &Open) -> Val {
    Record::build(ctx, 2, |out| {
        out.opt_str("channel", open.channel.as_deref());
        if let Some(thread) = open.thread {
            out.str("thread", &thread.to_string());
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fetch_reaches_only_declared_hosts() {
        let hosts = ["api.example.com".to_owned()];
        assert!(allowed("https://api.example.com/x", &hosts));
        assert!(allowed("https://API.example.com:443?x", &hosts));
        assert!(!allowed("https://example.com/", &hosts));
        assert!(!allowed("https://api.example.com@evil.example/", &hosts));
        assert!(!allowed("https://evil.example\\@api.example.com/", &hosts));
        assert!(!allowed("file:///etc/passwd", &hosts));
    }
}
