//! What's new: the changes in this build of Ruck, behind the megaphone beside Help.
//!
//! `scripts/publish` makes the list from the commits. `update.rs` loads it, so an app that nobody
//! published has none and shows no megaphone.

use rune::{Align, El, Side, Tx, el, row, spacer, text};
use serde::Deserialize;

use crate::icons::Icon;
use crate::overlay::Overlay;
use crate::state::State;
use crate::{chrome, settings, theme, times, ui};

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Change {
    /// The time of the commit, in seconds.
    pub at: i64,
    /// `feat`, `fix` or `perf`.
    pub kind: String,
    pub text: String,
    /// The first version that has it.
    #[serde(default)]
    pub version: Option<String>,
}

#[derive(Default)]
pub struct Ui {
    /// The newest is first.
    changes: Vec<Change>,
    /// What was new when the list opened keeps its mark until the list closes.
    seen: i64,
}

/// Lines that the list shows.
const MOST: usize = 60;
/// Somebody who never opened the list finds the changes of the last day marked as new.
const FIRST: i64 = 24 * 3600;

/// Takes the list from the server. `built` is the time of this build, which has no later change.
pub fn take(s: &mut State, mut changes: Vec<Change>, built: i64) {
    changes.retain(|change| change.at <= built);
    changes.sort_by_key(|change| -change.at);
    changes.truncate(MOST);
    s.news.changes = changes;
}

fn newest(s: &State) -> i64 {
    s.news.changes.first().map_or(0, |change| change.at)
}

fn seen(s: &State) -> i64 {
    match s.prefs.news_seen {
        0 => newest(s) - FIRST,
        seen => seen,
    }
}

pub fn button(s: &State) -> Option<El> {
    if s.news.changes.is_empty() {
        return None;
    }
    let is_new = newest(s) > seen(s);
    let label = match is_new {
        true => "What’s new in Ruck, new changes",
        false => "What’s new in Ruck",
    };
    let dot = is_new.then(|| {
        el().pin(None, Some(3.0), Some(3.0), None)
            .size(8.0, 8.0)
            .radius(4.0)
            .fill(theme::DOT)
    });
    Some(
        chrome::small_button(s, "whats-new", "What’s new in Ruck", Icon::Megaphone)
            .label(label)
            .expanded(matches!(s.overlay, Some(Overlay::News)))
            .children(dot)
            .on_press(open),
    )
}

pub fn open(s: &mut State) {
    s.news.seen = seen(s);
    s.prefs.news_seen = newest(s).max(s.prefs.news_seen);
    s.overlay = Some(Overlay::News);
}

pub fn view(s: &State) -> El {
    let head = row()
        .w_full()
        .px(20.0)
        .pt(4.0)
        .pb(4.0)
        .child(
            text("What’s new")
                .role("heading")
                .font(theme::PREFS_TITLE)
                .color(theme::text()),
        )
        .child(spacer())
        .child(
            text(crate::update::version().replacen('t', "T", 1))
                .font(theme::LABEL)
                .color(theme::muted()),
        );
    let mut list = ui::scroller("news-list")
        .w_full()
        .max_h(420.0)
        .px(20.0)
        .pb(12.0);
    let mut shown = None;
    for change in &s.news.changes {
        let day = times::day_of(change.at);
        if shown != Some(day) {
            shown = Some(day);
            list = list.child(
                text(times::day_name(day))
                    .font(theme::LABEL_BOLD)
                    .color(theme::muted())
                    .pt(12.0)
                    .pb(2.0),
            );
        }
        list = list.child(line(change, change.at > s.news.seen));
    }
    let foot = row()
        .w_full()
        .px(20.0)
        .pt(10.0)
        .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
        .child(
            ui::link("news-settings", "Ruck settings").on_press(|s: &mut State, _: &mut Tx| {
                settings::open(s, "Ruck");
            }),
        );
    ui::popover(
        "news",
        "What’s new in Ruck",
        "whats-new",
        Side::Bottom,
        Align::End,
    )
    .role("dialog")
    .w(380.0)
    .radius(8.0)
    .child(head)
    .child(list)
    .child(foot)
}

fn line(change: &Change, is_new: bool) -> El {
    let icon = match change.kind.as_str() {
        "feat" => Icon::Sparkles,
        "perf" => Icon::Bolt,
        _ => Icon::Bug,
    };
    let mark = is_new.then(|| {
        text("New")
            .font(theme::SMALL_BOLD)
            .color(theme::link())
            .pt(1.0)
    });
    let line = match &change.version {
        Some(version) => row().help(format!("Ruck {version}")),
        None => row(),
    };
    line.key(format!("news-{}-{}", change.at, change.text))
        .w_full()
        .py(3.0)
        .gap(8.0)
        .items_start()
        .child(el().pt(3.0).child(icon.el(16.0, theme::muted())))
        .child(
            text(change.text.clone())
                .font(theme::BODY)
                .color(theme::text())
                .grow(1.0)
                .shrink()
                .wrap(),
        )
        .children(mark)
}

/// Some changes, for the scene and the tests.
pub fn sample(s: &mut State) {
    let now = times::now();
    let change = |hours: i64, kind: &str, text: &str| Change {
        at: now - hours * 3600,
        kind: kind.into(),
        text: text.into(),
        version: Some("0.1.0 (build 202612230039)".into()),
    };
    let changes = vec![
        change(-1, "feat", "A later build has this"),
        change(0, "feat", "Take over the plugins of Taut"),
        change(
            1,
            "fix",
            "Put the copy button after the reactions of a message",
        ),
        change(
            24,
            "perf",
            "Compile the bundled plugins when the app is built",
        ),
        change(
            25,
            "feat",
            "Sign in with the browser, as Slack’s own app does",
        ),
        change(
            55,
            "fix",
            "Keep the emoji picker under the top bar in a low window",
        ),
    ];
    take(s, changes, now);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Window;

    #[test]
    fn the_megaphone_marks_what_the_user_did_not_see() {
        let mut window = Window::new();
        assert!(button(&window.rt.state).is_none());
        window.run(|s, _| sample(s));
        let texts = |window: &mut Window| {
            window.frame();
            let texts = window.rt.elements().into_iter().filter_map(|it| it.text);
            texts.map(|text| text.to_string()).collect::<Vec<_>>()
        };
        let count = |texts: &[String]| texts.iter().filter(|text| *text == "New").count();
        window.click("whats-new");
        let shown = texts(&mut window);
        assert_eq!(count(&shown), 2, "{shown:?}");
        assert!(!shown.iter().any(|text| text.contains("later build")));
        assert!(shown.iter().any(|text| text == "Yesterday"), "{shown:?}");
        window.run(|s, _| s.overlay = None);
        window.click("whats-new");
        assert_eq!(count(&texts(&mut window)), 0);
    }
}
