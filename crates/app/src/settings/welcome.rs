//! First successful sign-in on this installation, also available from Preferences.
use rune::{El, Tx, col, row, spacer, text};
use taut_slack::otel;

use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::ui::{self, Look};
use crate::{keys, theme};

pub fn open(s: &mut State, _: &mut Tx) {
    s.prefs.seen_welcome = true;
    s.overlay = Some(Overlay::Welcome(0));
}

const PICK: &str = if keys::MAC {
    "Hold `Command + Shift + Option` and click the part that looks wrong. Release the keys to write a report. Release without clicking to cancel."
} else {
    "Hold `Ctrl + Shift + Alt` and click the part that looks wrong. Release the keys to write a report. Release without clicking to cancel."
};

const PREFS: &str = if keys::MAC {
    "Press `Command + ,` for *Preferences*. Choose *Ruck* to replay this guide, change diagnostics or turn off the 10-second idle restart."
} else {
    "Press `Ctrl + ,` for *Preferences*. Choose *Ruck* to replay this guide, change diagnostics or turn off the 10-second idle restart."
};

const PAGES: &[(&str, &[&str])] = &[
    (
        "Welcome to Ruck",
        &[
            "Use the *bug* in the top bar to report a problem or the *lightbulb* to request a feature.",
            PICK,
            "Tell us what you expected and what happened. For a missing feature or comparison, please paste a screenshot from Slack into the description. Hide private details before you send.",
        ],
    ),
    (
        "Make Ruck yours",
        &[
            "Request a *feature* for missing Slack behavior or improvements many people could use, like better keyboard navigation. For a team rule like tagging messages that mention deadlines, try *Preferences → Plugins → New Plugin*.",
            PREFS,
            "Updates download automatically. If you turn idle restarts off, click the update button when you’re ready or quit and reopen Ruck to install a ready update.",
            "Under *Privacy*, choose *Nothing* to stop logging, *Only bug reports* to keep the log local until you send feedback, *Basic* for automatic diagnostics or *Everything* to send the entire log. You can adjust each topic separately.",
        ],
    ),
    (
        "What goes into the log?",
        &[
            "*Basic* is the default. Ruck sends errors, connection changes, Slack method names, status codes, timings, sizes, memory use, counts and page types to Ruck’s server automatically.",
            "The ordinary log excludes names, messages and typed text. With Basic, clicks, shortcuts, non-typing keys and dialog activity go out with reports.",
            "Reports include the last two minutes by default. In *Preferences → Ruck*, choose 30 seconds to 10 minutes and whether to include the window layout. Ruck stores your description and any attachments for review, even with logging off.",
        ],
    ),
    (
        "Full traces on trusted devices",
        &[
            "A trace connects an action, like opening a thread, to Slack requests, replies and the time it took to draw the result. Only devices trusted by Ruck’s owner can send full traces.",
            "On trusted devices, Basic and Everything enable automatic full traces by default. These can include *messages, names, IDs and Slack API requests and responses*, even when you haven’t sent a report.",
            "Under *Full traces*, turn off *Include messages, names and IDs* to limit the details, or disable full traces altogether.",
        ],
    ),
];

pub fn view(s: &State, step: usize) -> El {
    let (title, paragraphs) = PAGES[step];
    let last = step + 1 == PAGES.len();
    let header = col()
        .w_full()
        .padding(24.0)
        .gap(8.0)
        .child(
            text(format!("Ruck guide   ·   {} of {}", step + 1, PAGES.len()))
                .font(theme::LABEL_BOLD)
                .color(theme::muted()),
        )
        .child(
            text(title)
                .role("heading")
                .font(theme::HEADING)
                .color(theme::body()),
        );
    let mut body = ui::scroller(format!("welcome-page-{step}"))
        .px(24.0)
        .gap(14.0)
        .children(
            paragraphs
                .iter()
                .map(|line| super::words(line, theme::body(), false).w_full()),
        );
    if last {
        let status = if otel::has_contents() {
            "This device sends full traces with message contents."
        } else if otel::trusted() {
            "This device sends full traces without message contents."
        } else if s.prefs.privacy().traces() {
            "Full traces are enabled here and require server trust before sending."
        } else {
            "Full traces are off on this device."
        };
        body = body.child(super::words(status, theme::body(), true).w_full());
    }
    let mut actions = row()
        .w_full()
        .padding(20.0)
        .gap(8.0)
        .center_y()
        .child(
            ui::button(
                "welcome-close",
                if last { "Done" } else { "Skip" },
                Look::Plain,
            )
            .on_press(overlay::close),
        )
        .child(spacer());
    if step > 0 {
        actions = actions.child(
            ui::button("welcome-back", "Back", Look::Plain)
                .on_press(move |s: &mut State| s.overlay = Some(Overlay::Welcome(step - 1))),
        );
    }
    let next = if last {
        ui::button("welcome-settings", "Open Ruck preferences", Look::Primary)
            .on_press(|s: &mut State| super::open(s, "Ruck"))
    } else {
        ui::button("welcome-next", "Next", Look::Primary)
            .on_press(move |s: &mut State| s.overlay = Some(Overlay::Welcome(step + 1)))
    };
    ui::dialog("welcome", title, 540.0, [header, body, actions.child(next)])
}
