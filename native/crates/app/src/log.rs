//! What the app tells the log. See [`trace`] for what may be in it.

use std::cell::RefCell;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use taut_slack::Id;
use taut_slack::model::ChannelKind;
use taut_slack::trace;

use crate::launch::Launch;
use crate::persist::Prefs;
use crate::state::{Page, Pane, State};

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

thread_local! {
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
pub fn start(launch: &Launch, folder: Option<PathBuf>, prefs: &Prefs) {
    let real = launch.mock.is_none() && launch.session.is_none();
    let quiet = cfg!(test) || rune::is_headless();
    let named = std::env::var_os("TAUT_SERVER").is_some();
    if quiet || !(real || named) {
        return;
    }
    trace::share(prefs.shares_log);
    trace::upload(trace::server(None), folder);
}

/// Runs after each view with the time that it took.
pub fn drew(s: &State, took: Duration) {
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
    }
}
