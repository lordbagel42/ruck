//! Ruck, a native Slack client.
//!
//! `State` owns the connection, the plugins and what the window shows. Each view module owns its
//! part of the window and its own `Ui` state inside `State`.

mod activity;
mod blocks;
mod builder;
mod canvas;
mod cards;
mod channel_admin;
mod channel_tabs;
mod checklist;
mod chrome;
mod compose;
mod composer;
mod connect;
mod connection;
mod create;
mod desktop;
mod details;
mod directory;
mod dms;
mod documents;
mod downloads;
mod drafts;
mod emoji_add;
mod emoji_picker;
mod feedback;
mod file_sections;
mod files;
mod focus;
mod gifs;
mod handover;
mod header;
mod help;
mod huddle;
mod huddles_page;
mod icons;
mod images;
mod invite;
mod keys;
mod lang;
mod later;
mod launch;
mod links;
mod lists;
mod log;
mod looks;
mod menubar;
mod menus;
mod messages;
mod mobile;
mod notify;
mod open_in;
mod org_chart;
mod overlay;
mod own_theme;
mod peek;
mod persist;
mod picker;
mod place;
mod plugin_ui;
mod profile;
#[cfg(test)]
mod requests;
mod routes;
mod search;
mod section_share;
mod sections;
mod settings;
#[cfg(test)]
mod shell_tests;
mod shortcuts;
mod side_threads;
mod sidebar;
mod sides;
mod sign_in;
mod simple;
mod sounds;
#[cfg(test)]
mod speed;
mod spelling;
#[cfg(test)]
mod split_tests;
mod state;
mod sweep;
mod switcher;
#[cfg(test)]
mod testing;
mod theme;
mod times;
mod trail;
mod ui;
mod unreads;
mod update;
mod view;
mod whats_new;
#[cfg(test)]
mod window_tests;
mod windows;
mod workflows;

pub use desktop::claim;
pub use launch::Launch;
pub use notify::register;
pub use state::State;
pub use update::apply as apply_update;

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use rune::{App, AppSpec};

/// The app, ready to run in a window or headless.
pub fn app(launch: Launch) -> App<State> {
    #[cfg(target_os = "macos")]
    allow_more_files();
    let spec = AppSpec {
        min_size: Some((640.0, 420.0)),
        fonts: theme::FONTS,
        families: ("Lato", "Geist Mono"),
        scenes: view::SCENES,
        setup: Some(State::setup),
        poll: Some(State::poll),
        on_key: Some(State::on_key),
        ..AppSpec::without_init("Ruck", (1280.0, 800.0), view::view)
    };
    let first_copy = launch.first_copy();
    let (hidden, frame) = (launch.hidden, launch.frame());
    let updates = launch.is_own() && !rune::is_headless();
    if let Some(folder) = launch.folder().filter(|_| updates) {
        ruck_huddle::renew_access(folder);
    }
    let reach = Arc::new(OnceLock::new());
    let given = reach.clone();
    let mut app = App::new_with(spec, move || {
        let mut state = State::new(launch);
        state.kept.first_copy = first_copy;
        state.kept.frame_wanted = frame;
        state.desktop.app = given;
        state.arrival = handover::arrive(simple::zoom(&state));
        state
    });
    if let Some(frame) = frame {
        app = app.window_placement(frame.into());
    }
    if let Some(mode) = smoothing() {
        app = app.font_smoothing(mode);
    }
    if hidden {
        app = app.windowless();
    }
    app = menubar::native(app);
    // A test that has no window needs no way back to it either.
    reach.set(app.handle()).ok();
    if updates {
        update::start(reach);
    }
    app.keep_running()
        .release_gpu_when_closed()
        .on_close_request(desktop::close)
        .on_close(desktop::closed)
        .on_open_url(desktop::on_link)
        .on_placement(State::on_placement)
        .on_window_event(handover::touch)
        .on_key_capture(keys::capture)
        .on_modifiers(feedback::on_mods)
        .on_field_menu(spelling::open_menu)
        .on_focus(State::on_focus)
        .on_quit(|s, _| s.quit())
        .turn_scope_with_key(windows::enter, windows::leave)
        .settle_ready(Duration::from_secs(20), |s| {
            let loaded = s.pictures.is_idle() && !s.store().is_wanting();
            s.scene.is_none() && !s.huddle.stages && loaded
        })
}

/// How the app rasterises text, where Rune's default is not what Slack's client draws.
fn smoothing() -> Option<rune::FontSmoothing> {
    // Slack's stylesheet turns off the smoothing of macOS, which makes light text on a dark
    // background look bolder.
    #[cfg(target_os = "macos")]
    {
        Some(rune::FontSmoothing::Off)
    }
    // Chromium, and so Slack's desktop client, draws Linux text with FreeType's light autohinter
    // on whole-pixel pens. Unhinted outlines look uneven at fractional scales such as 1.25x.
    #[cfg(target_os = "linux")]
    {
        Some(rune::FontSmoothing::Hinted)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        None
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn text_is_rasterised_as_slacks_client_does() {
        #[cfg(target_os = "macos")]
        assert_eq!(super::smoothing(), Some(rune::FontSmoothing::Off));
        #[cfg(target_os = "linux")]
        assert_eq!(super::smoothing(), Some(rune::FontSmoothing::Hinted));
    }
}

/// macOS lets a process have 256 files and sockets open until it asks for more. A few workspaces
/// with a huddle come close to that, and the tests go far over it.
#[cfg(target_os = "macos")]
fn allow_more_files() {
    use rustix::process::{Resource, getrlimit, setrlimit};
    /// The most that macOS gives to a process.
    const MOST: u64 = 10_240;
    let mut limit = getrlimit(Resource::Nofile);
    let most = limit.maximum.map_or(MOST, |most| most.min(MOST));
    if limit.current.is_some_and(|now| now < most) {
        limit.current = Some(most);
        // With the old limit the app still works.
        let _ = setrlimit(Resource::Nofile, limit);
    }
}
