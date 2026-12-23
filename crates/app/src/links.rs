//! What a link shows, and the question before one that names another site than its own.

use std::rc::Rc;

use rune::Tx;

use crate::overlay::{self, Confirm, Never, Overlay};
use crate::state::State;

/// Slack shows this many characters of an address.
const LONGEST: usize = 140;
/// Marks the ID of a link that needs the question. The label and the address follow it.
const DOUBTFUL: &str = "?:";
const BETWEEN: char = '\u{1f}';
/// The ends of the names that people write as addresses. `notes.md` is a file.
const ENDS: [&str; 24] = [
    "ai", "app", "biz", "club", "co", "com", "de", "dev", "edu", "eu", "fr", "gg", "gov", "info",
    "io", "link", "me", "net", "org", "page", "site", "uk", "us", "xyz",
];

/// Slack's short form of an address: the start and the end of a long one.
pub fn shorten(url: &str) -> Option<String> {
    let length = url.chars().count();
    let (_, rest) = url.split_once("://")?;
    let has_path = rest
        .split_once('/')
        .is_some_and(|(_, path)| !path.is_empty());
    if length <= LONGEST || !has_path || url.matches('?').count() > 1 {
        return None;
    }
    let half = LONGEST / 2;
    let start: String = url.chars().take(half).collect();
    let end: String = url.chars().skip(length - half).collect();
    Some(format!("{start}[…]{end}"))
}

/// The host of an address, or of a word that looks like one.
fn host(word: &str) -> Option<String> {
    let (scheme, rest) = word.split_once("://").unwrap_or(("", word));
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit('@').next()?.split(':').next()?;
    let host = host
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host).to_owned();
    let (name, end) = host.rsplit_once('.')?;
    let known = !scheme.is_empty() || word.starts_with("www.") || ENDS.contains(&end);
    (known && !name.is_empty() && !name.contains(char::is_whitespace)).then_some(host)
}

/// Whether the label of a link names another site than its address, or hides what it is.
fn is_doubtful(label: &str, url: &str) -> bool {
    if label == url || !url.starts_with("http") {
        return false;
    }
    let hidden = |c: char| {
        matches!(c, '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202f}' | '\u{2044}'
            | '\u{2215}' | '\u{2571}' | '\u{feff}' | '\u{a789}' | '\u{2d0}' | '\u{589}')
    };
    let Some(own) = host(url) else { return false };
    let names = |word: &str| host(word).is_some_and(|other| other != own);
    label.contains(hidden) || label.split_whitespace().any(names)
}

/// What [`rune::Link`] should give to [`follow`] for this link.
pub fn id(url: &str, label: Option<&str>) -> String {
    match label {
        Some(label) if is_doubtful(label, url) => format!("{DOUBTFUL}{label}{BETWEEN}{url}"),
        _ => url.to_owned(),
    }
}

/// The two parts of the ID of a doubtful link: its label and its address.
fn doubtful(id: &str) -> Option<(&str, &str)> {
    id.strip_prefix(DOUBTFUL)?.split_once(BETWEEN)
}

/// Where the link with this ID leads.
pub fn address(id: &str) -> &str {
    doubtful(id).map_or(id, |(_, url)| url)
}

/// Asks about a doubtful link. Returns the address of any other one.
pub fn check<'a>(s: &mut State, id: &'a str, tx: &mut Tx) -> Option<&'a str> {
    let Some((label, url)) = doubtful(id) else {
        return Some(id);
    };
    if s.store().pref_on("suppress_link_warning", false) {
        return Some(url);
    }
    let cut = |text: &str, most: usize| match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    };
    let target = url.to_owned();
    let confirm = Confirm {
        title: "Double-check this link".into(),
        text: format!(
            "The link {} is taking you to another site: {}. Are you sure you want to continue?",
            cut(label, 25),
            cut(url, 50)
        ),
        ok: "Continue".into(),
        danger: true,
        run: Rc::new(move |s, tx| s.open_url(&target, tx)),
    };
    let never = Never {
        label: "Don’t show this again",
        cancel: "Cancel",
        pref: "suppress_link_warning",
        value: "true",
    };
    tx.instant();
    overlay::push(s, Overlay::Prompt(confirm, never));
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_label_must_not_name_another_site() {
        let bank = "https://evil.example/bank";
        for label in [
            "bank.com",
            "go to https://bank.com/login",
            "www.bank.xx",
            "ba\u{200b}nk",
        ] {
            assert!(is_doubtful(label, bank), "{label}");
        }
        for label in [
            "my bank",
            "evil.example",
            "notes.md",
            "v1.2",
            "Hello. World",
            bank,
        ] {
            assert!(!is_doubtful(label, bank), "{label}");
        }
        let same = "https://www.bank.com/a?b";
        assert!(!is_doubtful("bank.com/a", same));
        assert_eq!(id(same, Some("bank.com")), same);
    }

    #[test]
    fn only_long_addresses_are_cut() {
        let long = format!("https://a.example/{}end", "x".repeat(200));
        let short = shorten(&long).unwrap();
        assert!(short.starts_with("https://a.example/xx") && short.ends_with("xxend"));
        assert_eq!(short.chars().count(), 143);
        assert_eq!(shorten("https://a.example/x"), None);
        assert_eq!(
            shorten(&format!("https://{}.example/", "x".repeat(200))),
            None
        );
    }
}
