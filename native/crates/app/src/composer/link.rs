//! The window that adds a link to the text, or changes one.

use rune::{Cx, El, Mark, TextEdit, Tx};
use taut_slack::body::address_end;

use super::Spot;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::ui::{self, Look};

#[derive(Default)]
pub struct Ui {
    spot: Option<Spot>,
    /// The part of the message that becomes the link.
    range: (usize, usize),
    text: TextEdit,
    url: TextEdit,
}

/// Opens the window for the selected text, or for the link that the caret is in.
pub fn open(s: &mut State, spot: &Spot, tx: &mut Tx) {
    let edit = s.composer.text_mut(spot);
    let (mut from, mut to) = edit.range();
    let mut url = String::new();
    if let Some(link) = edit
        .marks()
        .iter()
        .find(|mark| mark.start <= from && to <= mark.end && mark.mark.link_url().is_some())
    {
        (from, to) = (link.start, link.end);
        url = link.mark.link_url().unwrap_or_default().to_owned();
    }
    let text = edit.text[from..to].to_owned();
    if url.is_empty() && address_end(&text) == Some(text.len()) {
        url.clone_from(&text);
    }
    let start = if text.is_empty() {
        "link-text"
    } else {
        "link-url"
    };
    s.composer.link = Ui {
        spot: Some(spot.clone()),
        range: (from, to),
        text: TextEdit::new(text),
        url: TextEdit::new(url),
    };
    tx.instant();
    overlay::push(s, Overlay::Link);
    tx.focus_when_shown(start, false);
}

/// The address with a scheme, where the user left it out.
pub fn address(typed: &str) -> Option<String> {
    let typed = typed.trim();
    if typed.is_empty() || typed.contains(char::is_whitespace) {
        return None;
    }
    if typed.starts_with("mailto:") || typed.contains("://") {
        return Some(typed.to_owned());
    }
    if typed.contains('@') && !typed.contains('/') {
        return Some(format!("mailto:{typed}"));
    }
    Some(format!("https://{typed}"))
}

fn save(s: &mut State, tx: &mut Tx) {
    let link = &s.composer.link;
    let (Some(url), Some(spot)) = (address(&link.url.text), link.spot.clone()) else {
        return;
    };
    let text = link.text.text.trim().to_owned();
    let text = if text.is_empty() { url.clone() } else { text };
    let (from, to) = link.range;
    overlay::close(s, tx);
    let edit = s.composer.text_mut(&spot);
    edit.break_history_group();
    edit.undo_group(|edit| {
        edit.set_selection(from, to);
        if edit.selected() != text {
            edit.insert(&text);
        }
        edit.set_selection(from, from + text.len());
        edit.set_link(Some(&url));
        edit.set_caret(from + text.len());
        // What the user types next is not a part of the link.
        edit.remove_mark(&Mark::Link(url.clone()));
    });
    super::changed(s, &spot, tx);
    tx.focus(super::key(&spot), false);
}

fn remove(s: &mut State, tx: &mut Tx) {
    let link = &s.composer.link;
    let (from, to) = link.range;
    let Some(spot) = link.spot.clone() else {
        return;
    };
    overlay::close(s, tx);
    let edit = s.composer.text_mut(&spot);
    edit.set_selection(from, to);
    edit.set_link(None);
    edit.set_caret(to);
    tx.focus(super::key(&spot), false);
}

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let link = &s.composer.link;
    let known = link.spot.as_ref().and_then(|spot| s.composer.text(spot));
    let exists = known.is_some_and(|edit| {
        let marks = edit.marks().iter();
        let (from, to) = link.range;
        from < to
            && marks
                .filter(|mark| mark.mark.link_url().is_some())
                .any(|mark| mark.start == from && mark.end == to)
    });
    let mut buttons = Vec::new();
    if exists {
        buttons.push(ui::button("link-remove", "Remove", Look::Plain).on_press(remove));
    }
    buttons.extend([
        ui::button("link-cancel", "Cancel", Look::Plain).on_press(overlay::close),
        ui::button("link-save", "Save", Look::Primary)
            .default_button()
            .on_press(save),
    ]);
    ui::modal(
        "link",
        if exists { "Edit link" } else { "Add link" },
        520.0,
        vec![
            ui::labeled_field("link-text", "Text", "", &link.text, |s: &mut State| {
                Some(&mut s.composer.link.text)
            }),
            ui::labeled_field("link-url", "Link", "", &link.url, |s: &mut State| {
                Some(&mut s.composer.link.url)
            }),
        ],
        buttons,
        overlay::close,
    )
}

#[cfg(test)]
mod tests {
    use super::address;

    #[test]
    fn addresses_get_a_scheme() {
        let some = |text: &str| Some(text.to_owned());
        assert_eq!(address(" a.b/c "), some("https://a.b/c"));
        assert_eq!(address("http://a.b"), some("http://a.b"));
        assert_eq!(address("me@a.b"), some("mailto:me@a.b"));
        assert_eq!(address("two words"), None);
        assert_eq!(address(""), None);
    }
}
