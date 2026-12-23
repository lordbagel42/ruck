//! The menus of the whole app: the menu bar on a Mac, and the button at the top left elsewhere, as
//! in Slack's own app.

use rune::{Align, App, El, MenuItem, Side, Tx};

use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::overlay::Overlay;
use crate::state::State;
use crate::{
    chrome, compose, create, desktop, downloads, help, invite, keys, settings, shortcuts, sidebar,
};
use crate::{log, sign_in, simple, switcher};

type Run = fn(&mut State, &mut Tx);

enum Line {
    /// The label, the keys after the command key, and what it does.
    Do(&'static str, &'static str, Run),
    /// The same for a key that needs no command key.
    Key(&'static str, &'static str, Run),
    Gap,
}

use Line::{Do, Gap, Key};

const MENUS: &[(&str, &[Line])] = &[
    (
        "File",
        &[
            Do("New Message", "N", compose::open),
            Do("New Canvas", "Shift+N", new_canvas),
            Do("New Channel", "", create::open),
            Gap,
            Do("Invite People", "", invite::open),
            Do("Sign in to a Workspace", "", |s, _| {
                s.sign_in = sign_in::Ui::more();
            }),
            Gap,
            Do("Preferences", ",", |s, _| settings::open(s, "")),
            Gap,
            Do("Close Window", "W", desktop::close_by_key),
            Do("Quit Ruck", "Q", desktop::leave),
        ],
    ),
    (
        "View",
        &[
            Do("Search", "G", |s, tx| switcher::open_search(s, "", tx)),
            Do("Jump to…", "K", switcher::open),
            Gap,
            Do("Unreads", "Shift+A", crate::unreads::open),
            Do("Directories", "Shift+E", crate::directory::open_people),
            Do("Drafts & Sent", "", crate::drafts::open),
            Gap,
            Do("Actual Size", "0", |s, _| simple::zoom_by(s, 0)),
            Do("Zoom In", "+", |s, _| simple::zoom_by(s, 1)),
            Do("Zoom Out", "-", |s, _| simple::zoom_by(s, -1)),
            Gap,
            Do("Show or Hide Sidebar", "Shift+D", |s, _| sidebar::toggle(s)),
            Key("Toggle Full Screen", "F11", |_, tx| tx.toggle_full_screen()),
        ],
    ),
    (
        "History",
        &[
            Do("Back", "[", |s, tx| s.travel(false, tx)),
            Do("Forward", "]", |s, tx| s.travel(true, tx)),
            Gap,
            Do("Show Full History", "H", |s, _| {
                s.overlay = Some(Overlay::History);
            }),
        ],
    ),
    (
        "Window",
        &[
            Do("Minimize", "", |_, tx| tx.minimize()),
            Gap,
            Do("Downloads", "Shift+J", downloads::open),
        ],
    ),
    (
        "Help",
        &[
            Do("Keyboard Shortcuts", "/", shortcuts::toggle),
            Do("Help", "", help::toggle),
            Do("Report a Bug in Ruck", "Shift+B", crate::feedback::open),
            Do("Request a Feature in Ruck", "", crate::feedback::request),
            Do("What’s New in Slack", "", |s, tx| {
                s.browse(help::NEWS, tx);
            }),
        ],
    ),
];

/// Makes a canvas that belongs to no channel yet.
pub fn new_canvas(s: &mut State, _: &mut Tx) {
    crate::files::new_canvas(s);
}

/// The button that holds the menus.
pub fn button(s: &State) -> Option<El> {
    (!keys::MAC).then(|| {
        chrome::small_button(s, "app-menu", "Menu", Icon::Menu)
            .expanded(menus::is_open(s, "app-menu"))
            .on_press(open)
    })
}

pub fn open(s: &mut State, tx: &mut Tx) {
    let menus = MENUS.iter().map(|(title, lines)| {
        let rows = |_: &State| {
            let row = |line: &Line| match line {
                Do(label, "", run) => Item::plain(*label, *run).into(),
                Do(label, key, run) => Item::plain(*label, *run).keys(keys::name(key)).into(),
                Key(label, key, run) => Item::plain(*label, *run).keys(*key).into(),
                Gap => Row::Line,
            };
            lines.iter().map(row).collect()
        };
        Item::more(*title, rows).into()
    });
    menus::show(s, menus.collect(), [0.0; 2], tx);
    menus::beside(s, "app-menu", Side::Bottom, Align::Start);
    menus::width(s, 180.0);
}

fn noted(menu: &'static str, label: &'static str, run: Run) -> MenuItem<State> {
    MenuItem::with_action(label, move |s: &mut State, tx: &mut Tx| {
        log::menu(menu, label);
        run(s, tx);
    })
}

/// Gives the menus to the Mac's menu bar. It has the ones for Edit and the app itself already.
pub fn native(mut app: App<State>) -> App<State> {
    if !keys::MAC {
        return app;
    }
    app = app.standard_menus();
    for (title, lines) in MENUS {
        for line in *lines {
            let item = match line {
                // The menu with the app's name has this one.
                Do(_, "Q", _) => continue,
                Do(label, key, run) => {
                    let item = noted(title, label, *run).id(format!("{title}-{label}"));
                    let keys = format!("mod+{}", key.to_lowercase());
                    match keys.parse() {
                        Ok(keys) if !key.is_empty() => item.key_equivalent(keys),
                        _ => item,
                    }
                }
                Key(label, _, run) => noted(title, label, *run).id(format!("{title}-{label}")),
                Gap => MenuItem::separator(),
            };
            app = app.menu_item(item.menu(*title));
        }
    }
    app
}
