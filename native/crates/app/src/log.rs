//! What the app tells the log. See [`trace`] for what may be in it.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use rune::{Key, KeyEvent, PointerButton, PointerEvent, Tx};
use taut_slack::Id;
use taut_slack::model::ChannelKind;
use taut_slack::otel::{self, Context, Span};
use taut_slack::trace;

use crate::launch::Launch;
use crate::persist::Prefs;
use crate::state::{Page, Pane, State};
use crate::update;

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

/// Starts the log. What happens on a test workspace goes to a server only if `TAUT_SERVER` names
/// one.
pub fn start(launch: &Launch, folder: Option<PathBuf>, prefs: &mut Prefs) {
    let real = launch.mock.is_none() && launch.session.is_none();
    let quiet = cfg!(test) || rune::is_headless();
    let named = std::env::var_os("TAUT_SERVER").is_some();
    if quiet || !(real || named) {
        return;
    }
    trace::share(prefs.shares_log);
    trace::upload(trace::server(None), folder.clone());
    if prefs.shares_log {
        if prefs.report_key.is_empty() {
            prefs.report_key = trace::key();
        }
        let folder = folder.map(|folder| folder.with_file_name("traces"));
        let key = prefs.report_key.clone();
        otel::start(trace::server(None), key, folder, update::version());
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
/// written.
pub fn key(s: &State, event: &KeyEvent) {
    let writes = matches!(event.key, Key::Text(_)) && !event.mods.cmd && !event.mods.ctrl;
    if s.engine.is_some() && !writes {
        acted("key", |span| {
            span.debug("key", &event.key).debug("with", &event.mods);
        });
    }
}

/// Notes a press of the mouse, with the parts under it.
pub fn press(s: &mut State, _: PointerButton, at: PointerEvent, tx: &mut Tx) {
    if !otel::on() || s.engine.is_none() {
        return;
    }
    let mut span = otel::root("press");
    ACTED.set(Some((span.context(), Instant::now())));
    tx.elements_at(at.window_x, at.window_y, move |_: &mut State, found, _| {
        let part = found.iter().find(|part| part.key().is_some());
        span.set("part", part.map(|part| part.path()));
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

/// Tells the log where the user is.
pub fn look(s: &State) {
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
