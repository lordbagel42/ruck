//! What Slack refused, for a person who tries Taut on a real workspace. See [`report`] for what
//! this can hold.

use std::fmt::Write;

use rune::{Cx, El, Tx, col, row, spacer, text};
use taut_slack::Ts;
use taut_slack::proof::Kept;
use taut_slack::report::{self, Problem};

use crate::documents::history;
use crate::state::State;
use crate::ui::{self, Look};
use crate::{menus, theme, times};

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let problems = report::problems();
    let word = |words: String, color| text(words).font(theme::LABEL).color(color);
    if problems.is_empty() {
        return word(
            "Slack refused nothing since Taut Native started.".into(),
            theme::muted(),
        );
    }
    let line = |(at, problem): (usize, &Problem)| {
        let how_often = ui::count(problem.times as usize, "time");
        let when = history::moment(s, Ts(problem.last as u64 * 1_000_000));
        row()
            .key(format!("problem-{at}"))
            .w_full()
            .px(12.0)
            .py(8.0)
            .gap(8.0)
            .center_y()
            .border_sides(
                [if at == 0 { 0.0 } else { 1.0 }, 0.0, 0.0, 0.0],
                theme::border(),
            )
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .child(
                        text(problem.what.clone())
                            .font(theme::BODY_BOLD)
                            .color(theme::text())
                            .truncate(),
                    )
                    .child(word(problem.code.clone(), theme::red()).truncate()),
            )
            .child(word(format!("{how_often}, last {when}"), theme::muted()))
    };
    let list = col()
        .w_full()
        .radius(8.0)
        .border(1.0, theme::border())
        .children(problems.iter().enumerate().map(line));
    let copy = ui::button("copy-report", "Copy", Look::Plain).on_press(copy);
    col()
        .w_full()
        .gap(12.0)
        .child(list)
        .child(row().w_full().child(copy).child(spacer()))
}

pub fn copy(s: &mut State, tx: &mut Tx) {
    menus::copy(s, written(s), "the report", tx);
}

/// The report as text, which has nothing about the user or the workspace.
pub fn written(s: &State) -> String {
    let organization = !s.store().team.workspace.is_empty();
    let kind = match organization {
        true => "an organization",
        false => "one workspace or not known",
    };
    let version = env!("CARGO_PKG_VERSION");
    let mut out = format!(
        "Taut Native {version} on {}, {kind}\n",
        std::env::consts::OS
    );
    if let Some(session) = &s.link.session {
        out.push_str(match (&session.key, &session.cookies) {
            (Some(Kept::System(_)), _) => "Session: bound to a key in the key store\n",
            (Some(Kept::Enclave(_)), _) => "Session: bound to a key of the Secure Enclave\n",
            (Some(Kept::Here(_)), _) => "Session: bound to a key in Taut Native's folder\n",
            (None, Some(_)) => "Session: from a link, not bound\n",
            (None, None) => "Session: from a cookie\n",
        });
    }
    for problem in report::problems() {
        let Problem {
            what,
            code,
            times,
            last,
        } = problem;
        let day = times::day_of(last);
        let (year, month, date) = times::date(day);
        let minute = (last - times::at(day, 0)) / 60;
        let (hour, minute) = (minute / 60, minute % 60);
        let _ = writeln!(
            out,
            "{what}: {code}, {times}x, last {year}-{month:02}-{date:02} {hour:02}:{minute:02}"
        );
    }
    out
}
