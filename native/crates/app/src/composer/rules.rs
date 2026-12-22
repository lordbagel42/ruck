//! What typed characters turn into: `*bold*`, lists, quotes, code and emoji.

use std::ops::Range;

use rune::{Block as Line, Mark, TextEdit};

/// The shortcode that the user just closed with a colon, and where it is.
pub fn shortcode(edit: &TextEdit) -> Option<(Range<usize>, String)> {
    if edit.anchor != edit.focus || super::in_code(edit) {
        return None;
    }
    let end = edit.focus;
    let before = edit.text[..end].strip_suffix(':')?;
    let open = before.rfind(':')?;
    let name = &before[open + 1..];
    let valid = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '+' | '\'');
    let starts = before[..open]
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_alphanumeric());
    let fits = !name.is_empty() && starts && name.chars().all(valid);
    fits.then(|| (open..end, name.to_lowercase()))
}

/// Applies the format that the character before the caret completes. Undo brings the characters
/// back.
pub fn format(edit: &mut TextEdit) {
    if edit.anchor != edit.focus || edit.active_block() == Line::Code {
        return;
    }
    let caret = edit.focus;
    let start = edit.text[..caret].rfind('\n').map_or(0, |at| at + 1);
    let typed = &edit.text[start..caret];
    if edit.active_block() == Line::Paragraph {
        let line = match typed {
            "> " => Some(Line::Quote),
            "- " | "* " | "• " => Some(Line::Bullet(0)),
            "1. " | "1) " => Some(Line::Numbered(0)),
            "```" => Some(Line::Code),
            _ => None,
        };
        if let Some(line) = line {
            edit.break_history_group();
            edit.undo_group(|edit| {
                cut(edit, start..caret);
                edit.set_block(line);
            });
            return;
        }
    }
    marks(edit);
}

/// Applies only the formats inside a line, such as `*bold*`.
pub fn marks(edit: &mut TextEdit) {
    if edit.anchor != edit.focus {
        return;
    }
    let caret = edit.focus;
    let start = edit.text[..caret].rfind('\n').map_or(0, |at| at + 1);
    let typed = &edit.text[start..caret];
    let Some(last) = typed.chars().next_back() else {
        return;
    };
    let mark = match last {
        '*' => Mark::Bold,
        '_' => Mark::Italic,
        '~' => Mark::Strike,
        '`' => Mark::Code,
        _ => return,
    };
    let Some(open) = opening(&typed[..typed.len() - 1], last) else {
        return;
    };
    let (open, close) = (start + open, caret - 1);
    let in_code = edit
        .marks()
        .iter()
        .any(|known| known.mark == Mark::Code && known.start < caret && known.end > open);
    if in_code {
        return;
    }
    edit.break_history_group();
    edit.undo_group(|edit| {
        cut(edit, close..caret);
        cut(edit, open..open + 1);
        edit.set_selection(open, close - 1);
        edit.set_mark(mark.clone());
        edit.set_caret(close - 1);
        // What the user types next is plain again.
        edit.remove_mark(&mark);
    });
}

fn cut(edit: &mut TextEdit, range: Range<usize>) {
    edit.set_selection(range.start, range.end);
    edit.insert("");
}

/// Where the character that opens a format is in the text before the one that closes it.
fn opening(text: &str, mark: char) -> Option<usize> {
    let open = text.rfind(mark)?;
    let inner = &text[open + 1..];
    let before = text[..open].chars().next_back();
    let starts = before.is_none_or(|c| !c.is_alphanumeric() && c != mark);
    let spaced = inner.starts_with(char::is_whitespace) || inner.ends_with(char::is_whitespace);
    (starts && !inner.is_empty() && !spaced).then_some(open)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::composer::draft;

    /// Types text one character at a time, as the field does.
    fn typed(text: &str) -> TextEdit {
        let mut edit = draft::blank();
        for c in text.chars() {
            edit.insert(c.encode_utf8(&mut [0; 4]));
            format(&mut edit);
        }
        edit
    }

    fn mrkdwn(text: &str) -> String {
        taut_slack::body::to_mrkdwn(&draft::read(&typed(text)))
    }

    #[test]
    fn marks_close() {
        let edit = typed("a *b c* d");
        assert_eq!(edit.text, "a b c d");
        let [mark] = edit.marks() else {
            panic!("{:?}", edit.marks());
        };
        assert_eq!((mark.start, mark.end, &mark.mark), (2, 5, &Mark::Bold));
        for same in ["a *b c* d", "_x_ y", "~x~ y", "`x` y", "- a", "> a"] {
            let expected = same.replace("- a", "• a").replace("> a", "&gt; a");
            assert_eq!(mrkdwn(same), expected);
        }
    }

    #[test]
    fn other_text_stays() {
        for same in ["2*3*4", "snake_case_name", "a * b *", "**", "a - b", "x> y"] {
            assert_eq!(typed(same).text, same);
            assert!(typed(same).marks().is_empty(), "{same}");
        }
        // Code holds the characters of other formats.
        assert_eq!(typed("`a*b*`").text, "a*b*");
    }

    #[test]
    fn undo_brings_the_characters_back() {
        let mut edit = typed("*b*");
        edit.undo();
        assert_eq!(edit.text, "*b*");
        assert!(edit.marks().is_empty());
        let mut edit = typed("- ");
        assert_eq!(edit.active_block(), Line::Bullet(0));
        edit.undo();
        assert_eq!(
            (edit.text.as_str(), edit.active_block()),
            ("- ", Line::Paragraph)
        );
    }

    #[test]
    fn a_shortcode_closes() {
        let find = |text: &str| {
            let mut edit = draft::blank();
            edit.insert(text);
            shortcode(&edit).map(|(range, name)| (range.start, name))
        };
        assert_eq!(find("hi :Tada:"), Some((3, "tada".into())));
        assert_eq!(find(":+1:"), Some((0, "+1".into())));
        for none in ["10:30:", "::", ":a b:", "a:b:"] {
            assert_eq!(find(none), None, "{none}");
        }
    }
}
