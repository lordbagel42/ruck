//! What belongs to the computer and not to a workspace: the icon in the notification area, what
//! happens when the main window closes, the start at sign-in, and links from other programs.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::{Arc, OnceLock};

use rune::login_item::{self, LoginItemOptions, LoginItemStatus};
use rune::{AppHandle, CloseResponse, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec, Tx};

use crate::launch::Launch;
use crate::state::State;
use crate::{notify, overlay, routes, settings};

pub const APP: &str = "app.taut.native";
/// The scheme of the links that Slack's website and other programs use.
const SCHEME: &str = "slack";
/// Slack has no such icon on a Mac, where a closed window leaves the app in the Dock.
pub const HAS_TRAY: bool = cfg!(not(target_os = "macos"));

#[derive(Default)]
pub struct Ui {
    /// Reaches the app from other threads. A snapshot has none.
    pub app: Arc<OnceLock<AppHandle<State>>>,
    tray: Option<Tray>,
    tried: bool,
    /// The main window is closed.
    pub closed: bool,
    /// What the icon shows now.
    look: Look,
    /// Whether the system starts Taut and gives it Slack's links, once it said so.
    pub at_login: Option<bool>,
    pub takes_links: Option<bool>,
    /// The other program that gets the link of a sign-in in the browser.
    pub links_go_to: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Look {
    mentions: bool,
    unread: bool,
    paused: bool,
}

/// Makes this the only Taut that uses the folder. Returns whether it is. If it is not, the one that
/// runs got the links of this start, or came to the front.
pub fn claim(launch: &Launch) -> bool {
    if rune::is_headless() {
        return true;
    }
    // `https` is here for `taut https://acme.slack.com/archives/…`. No system gives those to Taut.
    rune::url_schemes([SCHEME, "https"]);
    let id = match launch.folder() {
        Some(folder) if !launch.is_own() => {
            let mut hasher = DefaultHasher::new();
            folder.hash(&mut hasher);
            format!("{APP}.x{:x}", hasher.finish())
        }
        _ => APP.to_owned(),
    };
    rune::single_instance(&id)
}

impl State {
    fn has_tray(&self) -> bool {
        let shown = self.desktop.tray.as_ref().and_then(Tray::host_shown);
        shown == Some(true)
    }

    /// Whether Taut goes on without its main window.
    fn stays(&self) -> bool {
        !HAS_TRAY || self.prefs.stays && self.has_tray()
    }
}

/// The user closes the main window.
pub fn close(s: &mut State, tx: &mut Tx) -> CloseResponse {
    if !s.stays() {
        leave(s, tx);
    }
    CloseResponse::Close
}

/// The same from the keyboard.
pub fn close_by_key(s: &mut State, tx: &mut Tx) {
    if s.stays() {
        tx.close_window();
    } else {
        leave(s, tx);
    }
}

/// The main window is gone.
pub fn closed(s: &mut State, _: &mut Tx) {
    s.window_focused = false;
    s.desktop.closed = true;
    s.save_now();
}

/// Ends Taut, also while it has no window.
pub fn leave(s: &mut State, tx: &mut Tx) {
    if s.prefs.links_borrowed.is_some() {
        return give_links_back(s, leave);
    }
    // Rune tells only an open window that the app ends.
    s.quit();
    tx.quit();
}

/// Brings the main window back. The token of the click that asks for it lets the window take the
/// focus on Wayland.
pub fn show(s: &State, token: Option<&str>, tx: &mut Tx) {
    match (s.desktop.app.get(), token) {
        (Some(app), Some(token)) => app.activate(token),
        (Some(app), None) => app.open(),
        (None, _) => tx.focus_window("main"),
    }
}

/// Another program opened a link.
pub fn on_link(s: &mut State, url: &str, tx: &mut Tx) {
    show(s, None, tx);
    routes::arrive(s, url, tx);
}

// ---- the icon ----

/// Runs with the timers of the main window.
pub fn tick(s: &mut State) {
    if s.prefs.links_borrowed.is_some() && !s.sign_in.waits() {
        give_links_back(s, |_, _| {});
    }
    if !HAS_TRAY || rune::is_headless() {
        return;
    }
    // The start has more urgent work than this.
    if !s.desktop.tried && (s.store().booted || s.engine.is_none()) {
        s.desktop.tried = true;
        make(s);
    }
    let Some(tray) = &s.desktop.tray else { return };
    let look = look(s);
    if look != s.desktop.look {
        tray.set_icon(icon(look)).ok();
        tray.set_menu(menu(look));
        tray.set_tooltip(tooltip(look));
        s.desktop.look = look;
    }
}

fn look(s: &State) -> Look {
    let (store, sides) = (s.store(), s.side_marks());
    Look {
        mentions: store.total_mentions() + sides.mentions > 0,
        unread: store.any_unread() || sides.unread,
        paused: s.link.paused > crate::times::now(),
    }
}

fn make(s: &mut State) {
    let Some(app) = s.desktop.app.get().cloned() else {
        return;
    };
    let look = look(s);
    let spec = TraySpec::new(APP, "Taut", icon(look))
        .tooltip(tooltip(look))
        .menu(menu(look));
    let hidden = s.launch.hidden;
    let handle = app.clone();
    let tray = Tray::new(spec, move |event| match event {
        TrayEvent::Activate { token: Some(token) } => handle.activate(token),
        TrayEvent::Activate { token: None } => handle.open(),
        TrayEvent::Menu(id) => {
            let app = handle.clone();
            handle.update(move |s: &mut State, tx: &mut Tx| picked(s, &id, &app, tx));
        }
        // Without an icon, nothing else could bring the window back.
        TrayEvent::HostChanged(false) if hidden => handle.open(),
        _ => {}
    });
    match tray {
        Ok(tray) => s.desktop.tray = Some(tray),
        Err(_) if hidden => app.open(),
        // Closing the window then ends Taut.
        Err(_) => {}
    }
    s.desktop.look = look;
}

fn picked(s: &mut State, id: &str, app: &AppHandle<State>, tx: &mut Tx) {
    match id {
        "open" => app.open(),
        "preferences" => {
            app.open();
            settings::open(s, "");
        }
        "resume" => notify::pause(s, 0),
        "quit" => leave(s, tx),
        _ => {
            let at = id.strip_prefix("pause-").and_then(|at| at.parse().ok());
            let until = at.and_then(|at: usize| Some(notify::pauses().get(at)?.1));
            if let Some(until) = until {
                notify::pause(s, until);
            }
        }
    }
}

fn menu(look: Look) -> Vec<TrayItem> {
    let pauses = notify::pauses().into_iter().enumerate();
    let mut pauses: Vec<_> = pauses
        .map(|(at, (label, _))| TrayItem::action(format!("pause-{at}"), label))
        .collect();
    if look.paused {
        pauses.insert(0, TrayItem::action("resume", "Resume notifications"));
        pauses.insert(1, TrayItem::Separator);
    }
    vec![
        TrayItem::action("open", "Open Taut"),
        TrayItem::Separator,
        TrayItem::submenu("Pause notifications", pauses),
        TrayItem::action("preferences", "Preferences"),
        TrayItem::Separator,
        TrayItem::action("quit", "Quit Taut"),
    ]
}

fn tooltip(look: Look) -> &'static str {
    match (look.mentions, look.unread) {
        (true, _) => "Taut: messages for you",
        (_, true) => "Taut: unread messages",
        _ => "Taut",
    }
}

/// The app's icon, with a red dot for mentions or a blue one for other unread messages.
fn icon(look: Look) -> TrayIcon {
    const SMALL: &[u8] = include_bytes!("../../../../assets/icons/icon-32.png");
    const LARGE: &[u8] = include_bytes!("../../../../assets/icons/icon-48.png");
    let dot = match (look.mentions, look.unread) {
        (true, _) => Some([224, 30, 90]),
        (_, true) => Some([29, 155, 209]),
        _ => None,
    };
    let draw = |side: u32, bytes: &[u8]| {
        let mut icon = TrayIcon::from_png_resized(bytes, side).ok()?;
        if let Some(color) = dot {
            put_dot(&mut icon.rgba, side, color);
        }
        Some(icon)
    };
    let icons = [(22, SMALL), (32, SMALL), (44, LARGE)];
    let mut icons = icons
        .into_iter()
        .filter_map(|(side, bytes)| draw(side, bytes));
    let first = icons.next();
    let first = first.unwrap_or_else(|| TrayIcon::rgba(1, 1, vec![0; 4]));
    icons.fold(first, TrayIcon::with_representation)
}

/// Draws a dot in the corner at the right and below, with a clear ring around it.
fn put_dot(pixels: &mut [u8], side: u32, color: [u8; 3]) {
    let radius = side as f32 * 0.24;
    let (centre, ring) = (side as f32 - radius, radius * 1.35);
    for (at, pixel) in pixels.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = (at as u32 % side, at as u32 / side);
        let away = (x as f32 + 0.5 - centre).hypot(y as f32 + 0.5 - centre);
        let covers = (radius - away + 0.5).clamp(0.0, 1.0);
        if covers > 0.0 {
            pixel[..3].copy_from_slice(&color);
            pixel[3] = (covers * 255.0) as u8;
        } else {
            let keeps = (away - ring + 0.5).clamp(0.0, 1.0);
            pixel[3] = (f32::from(pixel[3]) * keeps) as u8;
        }
    }
}

// ---- what the system does ----

/// How the system starts Taut when the user signs in to the computer.
fn login() -> LoginItemOptions {
    LoginItemOptions::new()
        .app_id(APP)
        .display_name("Taut")
        .arg("--hidden")
}

/// Asks the system what it does now, for the preferences.
pub fn ask(s: &State) {
    let Some(app) = s.desktop.app.get().cloned() else {
        return;
    };
    let links = app.url_scheme_status(SCHEME);
    std::thread::spawn(move || {
        let at_login = login_item::status_with(&login());
        let links = wait(links);
        app.update(move |s: &mut State, _: &mut Tx| {
            s.desktop.at_login = match at_login {
                LoginItemStatus::Unsupported => None,
                status => Some(status.is_enabled()),
            };
            s.desktop.takes_links = links
                .ok()
                .filter(|links| links.can_claim)
                .map(|links| links.handler.is_some_and(|handler| handler.is_current_app));
        });
    });
}

/// Waits for an answer of the system, away from the UI thread.
fn wait<T>(answer: impl Future<Output = T>) -> T {
    use std::task::{Context, Poll, Wake, Waker};
    struct Unpark(std::thread::Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(Arc::new(Unpark(std::thread::current())));
    let mut answer = std::pin::pin!(answer);
    loop {
        match answer.as_mut().poll(&mut Context::from_waker(&waker)) {
            Poll::Ready(out) => return out,
            Poll::Pending => std::thread::park(),
        }
    }
}

/// Starts Taut with the computer, or stops that.
pub fn start_at_login(s: &mut State, on: bool) {
    s.desktop.at_login = Some(on);
    let Some(app) = s.desktop.app.get().cloned() else {
        return;
    };
    std::thread::spawn(move || {
        let done = login_item::set_enabled_with(on, &login());
        app.update(move |s: &mut State, tx: &mut Tx| match done {
            // The user switched it off in the system's own settings before.
            Ok(LoginItemStatus::RequiresApproval) => {
                s.desktop.at_login = Some(false);
                overlay::toast(
                    s,
                    "Permit Taut in the system’s settings for sign-in items.".into(),
                    tx,
                );
            }
            Ok(status) => s.desktop.at_login = Some(status.is_enabled()),
            Err(error) => {
                s.desktop.at_login = Some(!on);
                overlay::toast(s, format!("Could not change this. {error}"), tx);
            }
        });
    });
}

/// Takes Slack's links from the app that has them now, or gives them back.
pub fn take_links(s: &mut State, on: bool) {
    s.desktop.takes_links = Some(on);
    let Some(app) = s.desktop.app.get().cloned() else {
        return;
    };
    if let Some(before) = s.prefs.links_borrowed.take() {
        s.prefs.links_before = Some(before);
        if on {
            return;
        }
    }
    let before = s.prefs.links_before.take();
    std::thread::spawn(move || {
        let done = if on {
            keep_menu_entry();
            wait(app.claim_url_scheme(SCHEME)).map(|token| Some(token.to_string()))
        } else {
            let before = before.as_ref().and_then(|token| token.parse().ok());
            wait(app.restore_url_scheme(SCHEME, before.as_ref())).map(|_| None)
        };
        app.update(move |s: &mut State, tx: &mut Tx| match done {
            Ok(before) => s.prefs.links_before = before,
            Err(error) => {
                s.desktop.takes_links = Some(!on);
                overlay::toast(s, format!("Could not change this. {error}"), tx);
            }
        });
    });
}

/// A sign-in waits for a link from the browser. Taut takes Slack's links for that time where no
/// program does. Where one does, the user decides.
pub fn expect_link(s: &mut State) {
    s.desktop.links_go_to = None;
    let has = gets_links(s);
    let Some(app) = s.desktop.app.get().cloned() else {
        return;
    };
    // The system would start the user's own Taut with the link, and not this one.
    if has || !s.launch.is_own() {
        return;
    }
    let status = app.url_scheme_status(SCHEME);
    std::thread::spawn(move || {
        let Ok(status) = wait(status) else { return };
        app.update(move |s: &mut State, tx: &mut Tx| match status.handler {
            Some(handler) if handler.is_current_app => s.desktop.takes_links = Some(true),
            _ if !status.can_claim => {}
            None => borrow_links(s, tx),
            Some(handler) => {
                let name = handler.name.unwrap_or_else(|| "another app".to_owned());
                s.desktop.links_go_to = Some(name);
            }
        });
    });
}

/// Whether a link from the browser reaches this Taut.
pub fn gets_links(s: &State) -> bool {
    s.desktop.takes_links == Some(true) || s.prefs.links_borrowed.is_some()
}

/// Takes Slack's links until the sign-in is over. [`tick`] gives them back.
pub fn borrow_links(s: &mut State, _: &mut Tx) {
    s.desktop.links_go_to = None;
    let Some(app) = s.desktop.app.get().cloned() else {
        return;
    };
    std::thread::spawn(move || {
        keep_menu_entry();
        let done = wait(app.claim_url_scheme(SCHEME));
        app.update(move |s: &mut State, tx: &mut Tx| match done {
            Ok(before) => s.prefs.links_borrowed = Some(before.to_string()),
            Err(error) => overlay::toast(s, format!("Could not change this. {error}"), tx),
        });
    });
}

fn give_links_back(s: &mut State, then: fn(&mut State, &mut Tx)) {
    let before = s.prefs.links_borrowed.take();
    let Some(app) = s.desktop.app.get().cloned() else {
        return;
    };
    std::thread::spawn(move || {
        let before = before.and_then(|token| token.parse().ok());
        // Where this fails, the user can still choose the program in the system's settings.
        wait(app.restore_url_scheme(SCHEME, before.as_ref())).ok();
        app.update(then);
    });
}

/// Copies the menu entry of the installed package for the user. The system finds a link's program
/// through such an entry, and Rune would write one that hides Taut from the menu.
fn keep_menu_entry() {
    if !cfg!(target_os = "linux") {
        return;
    }
    let home = || Some(Path::new(&std::env::var_os("HOME")?).join(".local/share"));
    let own = std::env::var_os("XDG_DATA_HOME").map(std::path::PathBuf::from);
    let Some(own) = own.or_else(home) else { return };
    let file = format!("applications/{APP}.desktop");
    let shared = std::env::var("XDG_DATA_DIRS").unwrap_or_default();
    let shared = if shared.is_empty() {
        "/usr/local/share:/usr/share"
    } else {
        &shared
    };
    let mut found = shared
        .split(':')
        .map(|folder| Path::new(folder).join(&file));
    let own = own.join(&file);
    if let Some(found) = found.find(|path| path.exists())
        && let Some(folder) = own.parent()
        && !own.exists()
    {
        std::fs::create_dir_all(folder).ok();
        std::fs::copy(found, own).ok();
    }
}
