//! Ruck's own page: what Ruck notes about itself, and where that may go. See [`privacy`].

use ruck_slack::otel;
use ruck_slack::privacy::{self, Level, Privacy, Share, Topic};
use rune::{Cx, El, Tx, col, row};

use super::{heading, line, option, option_off, report, select, small, words};
use crate::state::State;
use crate::{log, theme};

const LEVELS: [(Level, &str, &str); 4] = [
    (
        Level::Nothing,
        "Nothing",
        "Ruck keeps no log. A bug report has what you write, the part that you pick, and the version and look of Ruck.",
    ),
    (
        Level::Reports,
        "Only bug reports",
        "The log stays on this computer until you send a bug report.",
    ),
    (
        Level::Basic,
        "Basic",
        "Errors, requests, speed and pages go to Ruck’s server by themselves. What you click and press goes only with a bug report.",
    ),
    (
        Level::Everything,
        "Everything",
        "The whole log goes to Ruck’s server by itself.",
    ),
];

const SHARES: [(Share, &str); 3] = [
    (Share::Never, "Never"),
    (Share::Reports, "Bug reports"),
    (Share::Always, "Always"),
];

const GROUPS: [(&str, &[Topic]); 4] = [
    (
        "How Ruck runs",
        &[
            Topic::Errors,
            Topic::Refusals,
            Topic::Requests,
            Topic::Connection,
            Topic::Speed,
            Topic::Counts,
        ],
    ),
    (
        "What you see",
        &[Topic::Pages, Topic::Dialogs, Topic::Window],
    ),
    (
        "What you do",
        &[Topic::Clicks, Topic::Shortcuts, Topic::Keys],
    ),
    (
        "Features",
        &[
            Topic::Notifications,
            Topic::Downloads,
            Topic::Huddles,
            Topic::Media,
        ],
    ),
];

/// The label of a topic, and all that its entries hold.
fn about(topic: Topic) -> (&'static str, &'static str) {
    match topic {
        Topic::Errors => (
            "Errors",
            "Where in its code Ruck failed, the ID of a plugin that failed, and what went wrong with an update.",
        ),
        Topic::Refusals => (
            "What Slack refused",
            "The names of Slack’s methods and the error codes. Also the types of files that Ruck could not read or play.",
        ),
        Topic::Requests => (
            "Requests",
            "The name of each method of Slack that Ruck calls, the status, the time and the size.",
        ),
        Topic::Connection => ("Connection", "When Ruck is online and when it is not."),
        Topic::Speed => (
            "Speed and memory",
            "How long the start, the frames and an update take, how large it is, and how much memory Ruck uses.",
        ),
        Topic::Counts => (
            "Counts",
            "How many channels you have, how many replies a thread has, and how many of them are missing.",
        ),
        Topic::Pages => (
            "Pages",
            "The kind of page that is open, such as a thread in a private channel. Not which one.",
        ),
        Topic::Dialogs => (
            "Menus and dialogs",
            "The kind of menu or dialog that opens, such as the emoji picker.",
        ),
        Topic::Window => ("Window", "The size of the window, and when you use it."),
        Topic::Clicks => (
            "Clicks",
            "The mouse button, the keys that you hold, the place, and the kind of part that you click, such as a channel in the sidebar. Not which one.",
        ),
        Topic::Shortcuts => (
            "Keyboard shortcuts",
            "Keys that you press with `Ctrl`, `Alt` or `⌘`, and function keys.",
        ),
        Topic::Keys => (
            "Other keys",
            "Keys that write nothing, such as `Enter`, `Esc`, `Backspace` and the arrows. Never letters or digits.",
        ),
        Topic::Notifications => (
            "Notifications",
            "When one shows, and why one does not. Not who wrote or what.",
        ),
        Topic::Downloads => ("Downloads", "When one ends or fails. Not the file."),
        Topic::Huddles => (
            "Huddles",
            "When the sound starts, breaks and ends. Not who is there.",
        ),
        Topic::Media => (
            "Video and audio",
            "When a video or a clip starts or fails. Not which one.",
        ),
    }
}

/// A time as words, such as "2 minutes".
pub fn span(seconds: u64) -> String {
    match seconds {
        0..60 => format!("{seconds} seconds"),
        _ => format!("{} minutes", seconds / 60),
    }
}

/// Changes the user's choice and puts it into effect.
fn change(s: &mut State, change: impl FnOnce(&mut Privacy)) {
    let mut privacy = s.prefs.privacy();
    change(&mut privacy);
    s.prefs.set_privacy(privacy);
    log::allow(&mut s.prefs);
}

pub fn view(s: &State, cx: &mut Cx<State>) -> Vec<El> {
    let now = s.prefs.privacy();
    let text = |content: &str| words(content, theme::body(), false).pb(8.0);
    let head = |title: &str| words(title, theme::body(), true).role("heading").pb(4.0);
    let mut out = vec![
        crate::ui::small_button("welcome-replay", "Show the Ruck guide", crate::ui::Look::Plain)
            .on_press(super::welcome::open),
        heading("Menus", theme::PREFS_TITLE).pb(6.0),
        setting(
            "Open a message in",
            "Adds “Open in Slack”, “Open in Taut” or “Open in Slick” to the menu of each message.",
            select(
                "open-in",
                150.0,
                crate::open_in::name(s.prefs.open_in),
                [
                    crate::persist::OpenIn::Off,
                    crate::persist::OpenIn::Slack,
                    crate::persist::OpenIn::Taut,
                    crate::persist::OpenIn::Slick,
                ]
                .into_iter()
                .map(|client| {
                    let pick = move |s: &mut State, _: &mut Tx| s.prefs.open_in = client;
                    let label = crate::open_in::name(client).to_owned();
                    (label, client == s.prefs.open_in, pick)
                })
                .collect(),
            ),
        ),
        line(),
        heading("Updates", theme::PREFS_TITLE).pb(6.0),
        option(
            "restart-when-idle",
            "Restart to update after 10 seconds of inactivity",
            "Updates are required. If you turn this off, Ruck still downloads updates and installs them the next time you start it. You can also restart from the update button.",
            s.prefs.restart_when_idle,
            false,
        )
        .on_press(|s: &mut State, tx: &mut Tx| {
            s.prefs.restart_when_idle = !s.prefs.restart_when_idle;
            s.touched = tx.clock();
        }),
        line(),
        heading("Privacy", theme::PREFS_TITLE).pb(6.0),
        text(
            "Ruck keeps a log of what it does, so that the people who make it can find faults. ~The log never has messages, names, what you type, tokens or cookies.~",
        ),
    ];
    if otel::trusted() {
        out.push(text(match otel::has_contents() {
            true => "*This device also sends full traces, with messages and names.* You can turn that off below.",
            false => "*This device also sends full traces.* You can turn that off below.",
        }));
    }
    out.extend([head("What leaves this computer"), levels(&now), line()]);
    for (title, topics) in GROUPS {
        out.push(head(title).pt(4.0));
        out.extend(topics.iter().map(|it| topic(&now, *it)));
    }
    out.push(line());
    out.push(heading("Bug reports", theme::PREFS_TITLE).pb(6.0));
    out.push(setting(
        "How far back a report looks",
        "It has the parts of the log above that are not on “Never”.",
        select(
            "privacy-seconds",
            150.0,
            &span(now.seconds.into()),
            privacy::SPANS
                .iter()
                .map(|seconds| {
                    let pick = move |s: &mut State, _: &mut Tx| {
                        change(s, |it| it.seconds = *seconds);
                    };
                    let label = span((*seconds).into());
                    (label, *seconds == now.seconds, pick)
                })
                .collect(),
        ),
    ));
    out.push(switch(
        "privacy-layout",
        "Add the layout of the window",
        "The places and kinds of all parts on the screen, without their texts.",
        now.layout(),
        Privacy::set_layout,
    ));
    out.push(switch(
        "privacy-picture",
        "Attach a screenshot unless I turn it off",
        "It shows everything in the window, also private messages. You see it before you send.",
        now.picture,
        |it, on| it.picture = on,
    ));
    out.push(line());
    out.push(heading("Full traces", theme::PREFS_TITLE).pb(6.0));
    out.push(text(match otel::trusted() {
        true => "Ruck’s server *trusts this device*, so it takes full traces of all that Ruck does.",
        false => "Ruck’s server takes these only from devices that Ruck’s owner trusts. *This device sends none now.*",
    }));
    out.push(switch(
        "privacy-traces",
        "Send full traces from this device if it is trusted",
        "They go out by themselves and have everything above that is not on “Never”.",
        now.traces(),
        Privacy::set_traces,
    ));
    let contents = "Include messages, names and IDs";
    out.push(if now.traces() {
        switch(
            "privacy-contents",
            contents,
            "Also what Ruck asks Slack and what Slack answers. Without this, traces have only names of methods, codes, numbers and the log above.",
            now.contents(),
            Privacy::set_contents,
        )
    } else {
        option_off("privacy-contents", contents, false)
    });
    out.push(line());
    out.push(heading("What Slack refused", theme::PREFS_TITLE).pb(6.0));
    out.push(text(
        "~A list that you can copy and send yourself. It has the names of Slack’s methods, the error codes, how often and when. It has no messages, names, tokens or cookies.~",
    ));
    out.push(report::view(s, cx));
    out.push(line());
    out.push(small(&format!("Ruck {}", env!("CARGO_PKG_VERSION"))));
    out
}

fn levels(now: &Privacy) -> El {
    let custom = now.is_custom();
    let all = LEVELS.iter().map(|(level, label, note)| {
        let on = !custom && now.level == *level;
        option(format!("privacy-{label}"), label, note, on, true)
            .on_press(move |s: &mut State, _: &mut Tx| change(s, |it| it.choose(*level)))
    });
    // The user gets it with a change below, and a press does nothing. It is always there, because
    // else the page would move at the first change.
    let base = LEVELS.iter().find(|(level, ..)| *level == now.level);
    let base = base.map_or("", |(_, label, _)| label);
    let note = match custom {
        true => format!("“{base}” with your own changes. Choose one above to undo them."),
        false => "Change any part of the log below.".to_owned(),
    };
    let own = option("privacy-custom", "Custom", &note, custom, true);
    col()
        .w_full()
        .role("radiogroup")
        .label("What leaves this computer")
        .children(all)
        .child(own)
}

fn topic(now: &Privacy, topic: Topic) -> El {
    let (label, note) = about(topic);
    let share = now.share(topic);
    let items = SHARES.map(|(to, name)| {
        let pick = move |s: &mut State, _: &mut Tx| change(s, |it| it.set(topic, to));
        (name.to_owned(), to == share, pick)
    });
    let shown = SHARES.iter().find(|(to, _)| *to == share);
    let shown = shown.map_or("", |(_, name)| name);
    let key = format!("privacy-{}", topic.id());
    let field = select(&key, 150.0, shown, items.into());
    setting(label, note, field.label(format!("{label}: {shown}")))
}

/// A setting with its field at the right.
fn setting(label: &str, note: &str, field: El) -> El {
    row()
        .w_full()
        .py(6.0)
        .gap(16.0)
        .items_start()
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(words(label, theme::body(), false))
                .child(small(note)),
        )
        .child(field)
}

fn switch(key: &'static str, label: &str, note: &str, on: bool, set: fn(&mut Privacy, bool)) -> El {
    option(key, label, note, on, false)
        .on_press(move |s: &mut State, _: &mut Tx| change(s, |it| set(it, !on)))
}

/// The page with changes of the user's own, for a snapshot.
pub fn scene(s: &mut State, _: &mut Tx) {
    change(s, |it| {
        it.set(Topic::Counts, Share::Never);
        it.set(Topic::Clicks, Share::Always);
        it.set_traces(false);
    });
    super::open(s, "Ruck");
}
