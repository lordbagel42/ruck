//! What went wrong between Ruck and Slack since the start, for a person who tries Ruck on a real
//! workspace and wants to tell what happened.
//!
//! It holds the names of methods, Slack's error codes, how often and when. It never holds what
//! was sent, what came, or who the user is, so that anybody can send it on without reading it.

use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::trace::{self, What};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// A method such as `chat.postMessage`, or the kind of thing that Ruck could not read.
    pub what: String,
    /// Slack's error code, such as `channel_not_found`.
    pub code: String,
    pub times: u32,
    /// The last time, in Unix seconds.
    pub last: i64,
}

/// So many kinds of problem mean that something is wrong with all of Slack.
const MOST: usize = 200;

static SEEN: Mutex<Vec<Problem>> = Mutex::new(Vec::new());

/// All problems, in the order in which they came first.
pub fn problems() -> Vec<Problem> {
    SEEN.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

pub(crate) fn note(what: &str, code: &str) {
    // A server could put anything in these two places. Only what looks like a name stays.
    let (what, code) = (method(what), self::code(code));
    trace::note(What::Problem {
        what: what.to_owned(),
        code: code.to_owned(),
    });
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let last = now.map_or(0, |now| now.as_secs() as i64);
    let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(known) = seen.iter_mut().find(|p| p.what == what && p.code == code) {
        known.times += 1;
        known.last = last;
    } else if seen.len() < MOST {
        seen.push(Problem {
            what: what.to_owned(),
            code: code.to_owned(),
            times: 1,
            last,
        });
    }
}

/// Notes an entry of a list that Ruck could not read, by the name of its type.
pub(crate) fn unread<T>() {
    let name = std::any::type_name::<T>();
    note(
        name.rsplit("::").next().unwrap_or_default(),
        "cannot_be_read",
    );
}

pub(crate) fn method(text: &str) -> &str {
    if is_method(text) { text } else { "?" }
}

pub(crate) fn code(text: &str) -> &str {
    if is_code(text) { text } else { "?" }
}

/// No token or cookie passes: each of them has a `-` or a `%`.
fn is_method(text: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '/' | '_');
    !text.is_empty() && text.len() <= 60 && text.chars().all(plain)
}

/// Slack's codes have no capital letters. IDs, tokens and names have.
fn is_code(text: &str) -> bool {
    let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_';
    !text.is_empty() && text.len() <= 60 && text.chars().all(plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_problem_counts_and_holds_only_names() {
        for (what, code) in [
            ("report.test", "not_allowed"),
            ("report.test", "not_allowed"),
            ("report.test", "Orpheus wrote this"),
            ("report.test", "xoxc-1-2-abc"),
            ("report.test", "xoxd-a%2Fb"),
            ("report.test", "U0ME"),
            ("hello Orpheus", "report_test"),
            ("xoxc-1-2-abc", "report_test"),
        ] {
            note(what, code);
        }
        let mine: Vec<_> = problems()
            .into_iter()
            .filter(|p| p.what == "report.test" || p.code == "report_test")
            .map(|p| (p.what, p.code, p.times))
            .collect();
        let row = |what: &str, code: &str, times| (what.to_owned(), code.to_owned(), times);
        assert_eq!(
            mine,
            [
                row("report.test", "not_allowed", 2),
                row("report.test", "?", 4),
                row("?", "report_test", 2)
            ]
        );
    }
}
