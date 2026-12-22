//! The side pane with every keyboard shortcut, as in Slack.

use rune::*;

use crate::icons::Icon;
use crate::keys::MAC;
use crate::overlay::Overlay;
use crate::state::{Pane, State, Tab};
use crate::{compose, directory, profile, switcher, theme, ui, unreads};

type Run = fn(&mut State, &mut Tx);

/// What a shortcut does, its keys and, for a line that is also a link, what a press does.
///
/// The keys are words with a space between them. `Cmd` is the primary key of this system, `or`
/// divides two ways, and what follows `+` is plain text.
struct Line(&'static str, &'static str, Option<Run>);

const fn line(label: &'static str, keys: &'static str) -> Line {
    Line(label, keys, None)
}

const fn link(label: &'static str, keys: &'static str, run: Run) -> Line {
    Line(label, keys, Some(run))
}

/// Every shortcut that works here, in Slack's order and with Slack's words.
const GROUPS: &[(&str, &[Line])] = &[
    (
        "Basics",
        &[
            link("New message", "Shift Cmd K", compose::open),
            link("New canvas", "Shift Cmd N", crate::menubar::new_canvas),
            link("Jump to…", "Cmd K", switcher::open),
            link("Search", "Cmd G", |s, tx| {
                switcher::open_search(s, "", tx);
            }),
            line("Search current conversation", "Cmd F"),
            line("Edit last message (in empty text input)", "↑ or Cmd ↑"),
            line("Unsend last message (in empty text input)", "Cmd Z"),
            line("Back in history", "Alt ←"),
            line("Forward in history", "Alt →"),
            link("Show full history", "Cmd H", |s, _| {
                s.overlay = Some(Overlay::History);
            }),
            link("Threads", "Shift Cmd T", State::open_threads),
            line("Dismiss dialogs", "Esc"),
            link("Set a status", "Shift Cmd Y", profile::open_status),
            link(
                "Report a bug in Taut Native",
                "Shift Cmd B",
                crate::feedback::open,
            ),
        ],
    ),
    ("Sidebar", &[line("Show / hide", "Shift Cmd D")]),
    (
        "Navigation",
        &[
            link("Home", "Cmd Shift 1", |s, tx| s.open_tab(Tab::Home, tx)),
            link("DMs", "Cmd Shift 2", |s, tx| s.open_tab(Tab::Dms, tx)),
            link("Activity", "Cmd Shift 3", |s, tx| {
                s.open_tab(Tab::Activity, tx);
            }),
            link("Files", "Cmd Shift 4", |s, tx| s.open_tab(Tab::Files, tx)),
            link("Later", "Cmd Shift 5", |s, tx| s.open_tab(Tab::Later, tx)),
            line("Open More menu", "Cmd Shift 0"),
            link("All Unreads", "Cmd Shift A", unreads::open),
            line("Move focus through messages", "↑ or ↓"),
            line("Increase text size", "Cmd +"),
            line("Decrease text size", "Cmd -"),
            line("Full screen", "F11"),
            line("Preferences", "Cmd ,"),
            link("View all downloads", "Cmd Shift J", crate::downloads::open),
            line("Close or re-open right pane", "Cmd ."),
            line("Channel Info", "Shift Cmd I"),
            link("Browse channels", "Shift Cmd L", directory::open),
            link("Directory", "Shift Cmd E", directory::open_people),
        ],
    ),
    (
        "Messaging",
        &[
            line("Start a new line", "Shift Enter"),
            line("React to last message", "Shift Cmd \\"),
            line("Autocomplete @username", "@"),
            line("Autocomplete channel", "#"),
            line("Autocomplete emoji", ":"),
        ],
    ),
    (
        "Formatting",
        &[
            line("Bold text", "Cmd B"),
            line("Italic text", "Cmd I"),
            line("Underline text", "Cmd U"),
            line("Strikethrough text", "Shift Cmd X"),
            line("Format text as code", "Shift Cmd C"),
            line("Format selection as bullet list", "Shift Cmd 8"),
            line("Format selection as numbered list", "Shift Cmd 7"),
            line("Format selection as quote", "Shift Cmd 9"),
            line("Format selection as code block", "Alt Shift Cmd C"),
            line("Add a link", "Shift Cmd U"),
        ],
    ),
    (
        "Mark Messages Read and Unread",
        &[
            line("Mark all messages in current channel as read", "Esc"),
            line("Mark all messages as read", "Shift Esc"),
            line("Mark a message as unread", "Alt + and click message"),
        ],
    ),
    (
        "Channels & Direct Messages",
        &[
            line("Previous channel or DM", "Alt ↑"),
            line("Next channel or DM", "Alt ↓"),
            line("Previous unread channel or DM", "Alt Shift ↑"),
            line("Next unread channel or DM", "Alt Shift ↓"),
        ],
    ),
    (
        "Simplified layout mode",
        &[line("Back to main", "Alt Home")],
    ),
    (
        "Files and Snippets",
        &[
            line("Add a file", "Cmd O"),
            line("Create a snippet", "Shift Cmd Enter"),
        ],
    ),
    (
        "Workspace Switching",
        &[
            line("A specific workspace", "Cmd + and 1-9"),
            line("Open workspace switcher", "Shift Cmd S"),
        ],
    ),
    (
        "Huddles",
        &[
            line("Toggle huddles start / stop", "Cmd Shift H"),
            line("Toggle huddles mute / unmute", "Cmd Shift Space"),
        ],
    ),
    (
        "When focused on a message",
        &[
            line("Edit (your own message)", "E"),
            line("Delete (your own message)", "Delete"),
            line("Add an emoji reaction", "R"),
            line("Open a thread", "T"),
            line("Pin / unpin", "P"),
            line("Forward", "F"),
            line("Save / remove from Later", "A"),
            line("Mark as unread from this message", "U"),
            line("Remind me about this message", "M"),
            line("Copy a link to this message", "L"),
        ],
    ),
];

/// Opens the pane, or closes it.
pub fn toggle(s: &mut State, tx: &mut Tx) {
    s.enter_card(false);
    let open = s.pane == Some(Pane::Shortcuts);
    s.open_pane((!open).then_some(Pane::Shortcuts), tx);
}

/// The keys of a shortcut, each on its own plate.
fn plates(keys: &str, small: bool) -> Vec<El> {
    let quiet = |word: &str| {
        text(word.to_owned())
            .font(theme::LABEL)
            .color(theme::muted())
    };
    let (keys, rest) = keys.split_once(" + ").unwrap_or((keys, ""));
    let mut out: Vec<El> = keys
        .split(' ')
        .map(|key| match key {
            "or" => quiet("or"),
            key => plate(key, small),
        })
        .collect();
    if !rest.is_empty() {
        out.push(quiet(rest));
    }
    out
}

fn plate(key: &str, small: bool) -> El {
    let (label, name) = match key {
        "Cmd" if MAC => ("⌘", "command"),
        "Cmd" => ("Ctrl", "control"),
        "Alt" if MAC => ("⌥", "option"),
        "Shift" if MAC => ("⇧", "shift"),
        "↑" => (key, "up arrow"),
        "↓" => (key, "down arrow"),
        "←" => (key, "left arrow"),
        "→" => (key, "right arrow"),
        _ => (key, key),
    };
    let arrow = match key {
        "↑" => Some(Icon::CaretUp),
        "↓" => Some(Icon::CaretDown),
        "←" => Some(Icon::CaretLeft),
        "→" => Some(Icon::CaretRight),
        _ => None,
    };
    let plate = row()
        .center()
        .radius(4.0)
        .fill(theme::canvas())
        .role("img")
        .label(name);
    let (plate, font) = if small {
        (plate.h(20.0).min_w(20.0).px(4.0), theme::LABEL)
    } else {
        (plate.h(28.0).min_w(28.0).px(8.0), theme::BODY)
    };
    plate.child(match arrow {
        Some(icon) => icon.el(20.0, theme::text()).mx(-4.0),
        None => text(label.to_owned()).font(font).color(theme::text()),
    })
}

fn line_view(line: &'static Line) -> El {
    let Line(label, keys, run) = *line;
    let mut title = text(label).font(theme::BODY).color(theme::text()).wrap();
    if let Some(run) = run {
        title = title
            .key(format!("shortcut-{label}"))
            .role("link")
            .color(theme::link())
            .cursor(Cursor::Pointer)
            .on_press(move |s: &mut State, tx: &mut Tx| run(s, tx));
    }
    row()
        .w_full()
        .min_h(47.0)
        .py(9.0)
        .gap(16.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(row().grow(1.0).shrink().min_w(0.0).child(title.shrink()))
        .child(row().center_y().gap(8.0).children(plates(keys, false)))
}

pub fn view() -> El {
    let header = row()
        .w_full()
        .h(49.0)
        .pl(16.0)
        .pr(12.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(
            text("Keyboard Shortcuts")
                .role("heading")
                .font(theme::TITLE)
                .color(theme::text()),
        )
        .child(spacer())
        .child(ui::icon_button("shortcuts-close", "Close", Icon::Close).on_press(toggle));
    let hint = row()
        .w_full()
        .h(36.0)
        .px(20.0)
        .items_end()
        .gap(8.0)
        .children(plates("Cmd /", true))
        .child(
            text("to toggle this panel")
                .font(theme::LABEL)
                .color(theme::muted()),
        );
    let groups = GROUPS.iter().map(|(title, lines)| {
        col()
            .w_full()
            .px(16.0)
            .pt(28.0)
            .child(
                text(*title)
                    .role("heading")
                    .font(theme::TITLE)
                    .color(theme::text())
                    .pb(4.0),
            )
            .children(lines.iter().map(line_view))
    });
    col()
        .key("shortcuts")
        .role("complementary")
        .label("Keyboard shortcuts")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(header)
        .child(
            ui::scroller("shortcut-list")
                .pb(24.0)
                .child(hint)
                .children(groups),
        )
}
