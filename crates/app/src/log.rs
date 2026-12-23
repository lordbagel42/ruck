//! What the app tells the log. See [`trace`] for what may be in it.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use rune::{Key, KeyEvent, Mods, PointerButton, PointerEvent, Tx};
use taut_slack::Id;
use taut_slack::model::ChannelKind;
use taut_slack::otel::{self, Context, Span};
use taut_slack::privacy::{self, Topic};
use taut_slack::trace::{self, What};

use crate::launch::Launch;
use crate::persist::Prefs;
use crate::state::{Page, Pane, State};
use crate::{feedback, overlay, update};

/// How often the log gets the numbers of [`Pace`].
const EVERY: Duration = Duration::from_secs(60);

/// How fast the views were since the last time that the log heard of it.
struct Pace {
    since: Instant,
    views: u32,
    slowest: Duration,
    total: Duration,
    /// The first conversation with messages showed.
    started: bool,
}

/// How long after a press or a key its work can still begin.
const ACTION: Duration = Duration::from_secs(1);

/// A view that takes longer misses a frame on a screen with 60 of them a second.
const SLOW: Duration = Duration::from_millis(16);
/// No window that shows waits so long for its next view.
const HIDDEN: Duration = Duration::from_secs(1);
const MOST_UNSEEN: usize = 200;

thread_local! {
    /// The last thing that the user did, and when.
    static ACTED: Cell<Option<(Context, Instant)>> = const { Cell::new(None) };
    /// What the next view shows for the first time.
    static UNSEEN: RefCell<Vec<(Span, Instant)>> = const { RefCell::new(Vec::new()) };
    static PACE: RefCell<Pace> = RefCell::new(Pace {
        since: Instant::now(),
        views: 0,
        slowest: Duration::ZERO,
        total: Duration::ZERO,
        started: false,
    });
}

/// The folder for the traces, where this app may send any.
static TRACES: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Starts the log. What happens on a test workspace goes to a server only if `TAUT_SERVER` names
/// one.
pub fn start(launch: &Launch, folder: Option<PathBuf>, prefs: &mut Prefs) {
    let real = launch.mock.is_none() && launch.session.is_none();
    let quiet = cfg!(test) || rune::is_headless();
    let named = std::env::var_os("TAUT_SERVER").is_some();
    let sends = !quiet && (real || named);
    if sends {
        let traces = folder
            .as_ref()
            .map(|folder| folder.with_file_name("traces"));
        TRACES.set(traces).ok();
    }
    allow(prefs);
    crate::huddle::trace_steps();
    if sends {
        trace::upload(trace::server(None), folder);
    }
}

/// Puts what the user allows into effect.
pub fn allow(prefs: &mut Prefs) {
    // All tests of this crate share one log.
    if cfg!(test) {
        return;
    }
    let choice = prefs.privacy();
    privacy::allow(&choice);
    if let Some(folder) = TRACES.get()
        && choice.traces()
        && !otel::on()
    {
        if prefs.report_key.is_empty() {
            prefs.report_key = trace::key();
        }
        let key = prefs.report_key.clone();
        otel::start(trace::server(None), key, folder.clone(), update::version());
    }
}

/// Notes a press or a key. What it causes belongs to it.
pub fn acted(name: &'static str, about: impl FnOnce(&mut Span)) {
    if otel::on() {
        let mut span = otel::root(name);
        about(&mut span);
        ACTED.set(Some((span.context(), Instant::now())));
    }
}

/// Notes a key that does something. Those that write are not here, because a password is also
/// written. With Alt, or with the AltGr of some keyboards, a key can write too.
pub fn key(event: &KeyEvent) {
    let shortcut = match event.key {
        Key::Text(_) => return,
        Key::Command(_) | Key::Function(_) => true,
        _ => event.mods.cmd || event.mods.ctrl || event.mods.alt,
    };
    pressed(event, shortcut);
}

/// Notes the keys of a shortcut, also where they could write.
pub fn pressed(event: &KeyEvent, shortcut: bool) {
    let topic = if shortcut {
        Topic::Shortcuts
    } else {
        Topic::Keys
    };
    if !topic.is_noted() {
        return;
    }
    let keys = held(event.mods)
        + &match &event.key {
            Key::Command(key) => key.to_uppercase().to_string(),
            Key::Text(text) => text.to_uppercase(),
            Key::Function(number) => format!("F{number}"),
            other => format!("{other:?}"),
        };
    acted(if shortcut { "shortcut" } else { "key" }, |span| {
        span.known("keys", &keys);
    });
    trace::note(What::Key { keys, shortcut });
}

/// The keys that somebody holds, such as `Ctrl+Shift+`.
fn held(mods: Mods) -> String {
    let command = if crate::keys::MAC { "Cmd+" } else { "Ctrl+" };
    let names = [
        (crate::keys::MAC && mods.ctrl, "Ctrl+"),
        (mods.cmd, command),
        (mods.alt, "Alt+"),
        (mods.shift, "Shift+"),
    ];
    let names = names.iter().filter(|(on, _)| *on);
    names.map(|(_, name)| *name).collect()
}

/// Notes a press of the mouse, with the parts under it.
pub fn press(button: PointerButton, at: PointerEvent, tx: &mut Tx) {
    if !Topic::Clicks.is_noted() {
        return;
    }
    let button = match button {
        PointerButton::Primary => "primary",
        PointerButton::Secondary => "secondary",
        PointerButton::Middle => "middle",
        PointerButton::Back => "back",
        PointerButton::Forward => "forward",
        _ => "other",
    };
    let mut span = otel::root("press");
    ACTED.set(Some((span.context(), Instant::now())));
    let (x, y, with) = (at.window_x, at.window_y, held(tx.mods()));
    tx.elements_at(x, y, move |_: &mut State, found, _| {
        let part = found.iter().find(|part| part.key().is_some());
        let path = part.map(|part| part.path());
        let part = path.map_or_else(String::new, feedback::name);
        span.set("part", path);
        span.known("name", &part).known("button", button);
        trace::note(What::Click {
            button,
            part,
            point: [x as i32, y as i32],
            with,
        });
    });
}

/// Notes that the user chose something in the menu bar of a Mac, by a press or by its keys. Neither
/// comes to the window.
pub fn menu(menu: &'static str, item: &'static str) {
    let part = format!("{menu} / {item}");
    acted("press", |span| {
        span.known("name", &part).known("button", "menu");
    });
    trace::note(What::Click {
        button: "menu",
        part,
        point: [0, 0],
        with: String::new(),
    });
}

/// What a command of the UI belongs to: the work that runs now, or else what the user just did.
pub fn cause() -> Context {
    let current = otel::current();
    let acted = ACTED.get().filter(|_| current.is_none());
    let acted = acted.filter(|(_, at)| at.elapsed() < ACTION);
    acted.map_or(current, |(context, _)| context)
}

/// Applies an event, as a part of what caused it. The span ends when a view shows the change.
pub fn change<T>(cause: Context, work: impl FnOnce() -> T) -> T {
    if !otel::on() {
        return work();
    }
    let start = Instant::now();
    let mut span = otel::child(cause, "until it shows");
    let done = span.run(work);
    span.set("applied_us", start.elapsed().as_micros() as u64);
    UNSEEN.with_borrow_mut(|unseen| {
        // A window that is hidden draws nothing for a long time.
        if unseen.len() == MOST_UNSEEN {
            unseen.clear();
        }
        unseen.push((span, start));
    });
    done
}

/// Runs after each view with the time that it took.
pub fn drew(s: &State, took: Duration) {
    if took > SLOW {
        otel::event("slow view", |span| {
            span.set("ms", ms(took));
        });
    }
    UNSEEN.with_borrow_mut(|unseen| {
        for (mut span, since) in unseen.drain(..) {
            // The next view comes at once, but a window that nobody can see draws none.
            if since.elapsed().saturating_sub(took) > HIDDEN {
                span.rename("window was hidden");
            }
        }
    });
    PACE.with_borrow_mut(|pace| {
        pace.views += 1;
        pace.total += took;
        pace.slowest = pace.slowest.max(took);
        if pace.started {
            return;
        }
        let store = s.store();
        if let Page::Channel(id) = &s.page
            && store.timeline(id).is_some_and(|it| !it.messages.is_empty())
        {
            pace.started = true;
            let age = rune::process_age().unwrap_or_default();
            trace::measure("start_ms", ms(age));
            let channels = store.channels();
            let (mut all, mut joined) = (0, 0);
            for channel in channels {
                all += 1;
                joined += u32::from(channel.is_member);
            }
            trace::measure("channels", f64::from(all));
            trace::measure("channels_joined", f64::from(joined));
        }
    });
}

/// Tells the log the speed and the memory now and then.
pub fn tick() {
    PACE.with_borrow_mut(|pace| {
        if pace.since.elapsed() < EVERY {
            return;
        }
        if pace.views > 0 {
            trace::measure("views", f64::from(pace.views));
            trace::measure("view_ms", ms(pace.total) / f64::from(pace.views));
            trace::measure("view_ms_slowest", ms(pace.slowest));
        }
        let memory = procwatch::memory_usage();
        if let Some(bytes) = memory.footprint.or(memory.resident) {
            trace::measure("memory_mb", bytes as f64 / f64::from(1 << 20));
        }
        let started = pace.started;
        *pace = Pace {
            since: Instant::now(),
            views: 0,
            slowest: Duration::ZERO,
            total: Duration::ZERO,
            started,
        };
    });
}

fn ms(time: Duration) -> f64 {
    (time.as_secs_f64() * 1e5).round() / 100.0
}

/// Tells the log where the user is, and how the window is.
pub fn look(s: &State) {
    let (width, height) = s.window.get();
    trace::window(s.window_focused, [width as u32, height as u32]);
    trace::dialog(s.overlay.as_ref().map(overlay::Overlay::name));
    let conversation = match (&s.page, &s.pane) {
        (Page::Channel(id) | Page::Thread { channel: id, .. }, _)
        | (_, Some(Pane::Thread { channel: id, .. })) => kind(s, id),
        _ => None,
    };
    trace::page(trace::Page {
        view: view(&s.page),
        conversation,
        pane: s.side_pane().map(pane),
    });
}

fn kind(s: &State, id: &Id) -> Option<&'static str> {
    let store = s.store();
    Some(match store.channel(id)?.kind {
        ChannelKind::Public => "public",
        ChannelKind::Private => "private",
        ChannelKind::Im => "direct",
        ChannelKind::Mpim => "group",
    })
}

fn view(page: &Page) -> &'static str {
    match page {
        Page::Empty => "empty",
        Page::Channel(_) => "channel",
        Page::Thread { .. } => "thread",
        Page::Threads => "threads",
        Page::Search => "search",
        Page::Browse => "browse",
        Page::Compose => "compose",
        Page::Drafts => "drafts",
        Page::Files => "files",
        Page::Canvas(_) => "canvas",
        Page::List(_) => "list",
        Page::Unreads => "unreads",
        Page::Huddles => "huddles",
        Page::Workflows => "workflows",
        Page::Workflow(_) => "workflow",
        Page::Runs(_) => "workflow_runs",
        Page::Apps => "apps",
        Page::Saved => "saved",
        Page::Blank => "blank",
    }
}

fn pane(pane: &Pane) -> &'static str {
    match pane {
        Pane::Channel(_) => "channel",
        Pane::Thread { .. } => "thread",
        Pane::Profile(_) => "profile",
        Pane::Group(_) => "group",
        Pane::Canvas(_) => "canvas",
        Pane::Shortcuts => "shortcuts",
        Pane::Help => "help",
        Pane::Comments(_) => "comments",
        Pane::Versions(_) => "versions",
        Pane::List(_) => "list",
        Pane::Item { .. } => "list_item",
        Pane::Edits { .. } => "list_edits",
        Pane::Todo(_) => "todo",
    }
}
