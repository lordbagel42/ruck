//! What typed characters turn into: `*bold*`, lists, quotes, code and emoji.

use std::ops::Range;

use ruck_slack::body;
use rune::{Block as Line, Mark, MarkRange, TextEdit};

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

const EMOTICONS: [(&str, &str); 34] = [
    (":)", "slightly_smiling_face"),
    (":-)", "slightly_smiling_face"),
    ("(:", "slightly_smiling_face"),
    ("=)", "smiley"),
    ("=-)", "smiley"),
    (":D", "smile"),
    (":-D", "smile"),
    (";)", "wink"),
    (";-)", "wink"),
    (":(", "disappointed"),
    (":-(", "disappointed"),
    ("):", "disappointed"),
    (">:(", "angry"),
    (">:-(", "angry"),
    (":'(", "cry"),
    ("D:", "anguished"),
    (":\\", "confused"),
    (":-\\", "confused"),
    (":/", "confused"),
    (":-/", "confused"),
    (":|", "neutral_face"),
    (":-|", "neutral_face"),
    (":o", "open_mouth"),
    (":-o", "open_mouth"),
    (":O", "open_mouth"),
    (":p", "stuck_out_tongue"),
    (":-p", "stuck_out_tongue"),
    (":P", "stuck_out_tongue"),
    (":-P", "stuck_out_tongue"),
    (";p", "stuck_out_tongue_winking_eye"),
    (":*", "kissing_heart"),
    ("8)", "sunglasses"),
    ("<3", "heart"),
    ("</3", "broken_heart"),
];

/// The emoji of the emoticon that ends at the caret, or before the space at the caret.
pub fn emoticon(edit: &TextEdit) -> Option<(Range<usize>, &'static str)> {
    if edit.anchor != edit.focus || super::in_code(edit) {
        return None;
    }
    let before = &edit.text[..edit.focus];
    let end = before.strip_suffix([' ', '\n']).unwrap_or(before).len();
    let start = before[..end].rfind(char::is_whitespace);
    let start = start.map_or(0, |at| {
        at + before[at..].chars().next().map_or(1, char::len_utf8)
    });
    let word = &before[start..end];
    let (_, name) = EMOTICONS.iter().find(|(face, _)| *face == word)?;
    Some((start..end, *name))
}

/// Turns what the user just typed into a typographic sign: curly quotes, dashes and arrows.
pub fn symbols(edit: &mut TextEdit) {
    if edit.anchor != edit.focus || super::in_code(edit) {
        return;
    }
    let caret = edit.focus;
    let text = &edit.text[..caret];
    // Dashes and arrows change when the space after them comes.
    if let Some(words) = text.strip_suffix(' ') {
        let sign = match words.as_bytes() {
            [.., b'-', b'>'] => "→",
            [.., b'<', b'-'] => "←",
            [.., b'-', b'-'] => "—",
            _ => return,
        };
        let before = words[..words.len() - 2].chars().next_back();
        if before.is_none_or(|c| c.is_whitespace() || c == '<') {
            edit.break_history_group();
            edit.undo_group(|edit| {
                edit.set_selection(caret - 3, caret);
                edit.insert(sign);
                edit.insert(" ");
            });
        }
        return;
    }
    let opens = |quote: char| {
        let before = text
            .strip_suffix(quote)
            .and_then(|text| text.chars().next_back());
        before.is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | '{' | '“' | '‘'))
    };
    let (length, sign) = match text.as_bytes() {
        [.., b'.', b'.', b'.'] => (3, "…"),
        [.., b'"'] => (1, if opens('"') { "“" } else { "”" }),
        [.., b'\''] => (1, if opens('\'') { "‘" } else { "’" }),
        _ => return,
    };
    edit.break_history_group();
    edit.undo_group(|edit| {
        edit.set_selection(caret - length, caret);
        edit.insert(sign);
    });
}

/// Applies the format that the character before the caret completes. Undo brings the characters
/// back.
///
/// Slack's markup is `*bold* _italic_ ~strike~`. Markdown is `**bold** *italic* ~~strike~~`.
pub fn format(edit: &mut TextEdit, markdown: bool) {
    if edit.anchor != edit.focus || edit.active_block() == Line::Code {
        return;
    }
    let caret = edit.focus;
    let start = edit.text[..caret].rfind('\n').map_or(0, |at| at + 1);
    let typed = &edit.text[start..caret];
    if edit.active_block() == Line::Paragraph {
        if typed == "--- " {
            edit.break_history_group();
            edit.undo_group(|edit| {
                cut(edit, start..caret);
                divider(edit);
            });
            return;
        }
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
    close(edit, markdown);
}

/// Puts a line across the message at the caret, and the caret under it.
pub fn divider(edit: &mut TextEdit) {
    edit.undo_group(|edit| {
        let line = super::line_of(edit);
        if edit.active_block() != Line::Paragraph || !edit.text[line].is_empty() {
            edit.insert("\n");
            edit.set_block(Line::Paragraph);
        }
        let at = edit.focus;
        edit.insert("\n");
        edit.set_caret(at);
        edit.set_block(Line::Rule);
        edit.set_caret(at + 1);
    });
}

/// Makes links of the web addresses in the text, as they are now. This is no step of its own for
/// an undo.
pub fn addresses(edit: &mut TextEdit) {
    if !edit.text.contains('.') && !edit.text.contains("://") {
        return;
    }
    let caret = edit.focus;
    let word = {
        let (before, after) = edit.text.split_at(caret);
        let start = before.rfind(char::is_whitespace).map_or(0, |at| at + 1);
        let end = after.find(char::is_whitespace);
        start..end.map_or(edit.text.len(), |at| caret + at)
    };
    let mut marks = edit.marks().to_vec();
    // The user changes this address, so its link starts anew.
    marks.retain(|mark| {
        let Mark::Link(url) = &mark.mark else {
            return true;
        };
        let shown = &edit.text[mark.start..mark.end];
        let touches = mark.start < caret && caret <= mark.end;
        let near = touches || word.start <= mark.start && mark.end <= word.end;
        let bare = url.strip_prefix("http://").is_some_and(|host| {
            host == shown || touches && (shown.starts_with(host) || host.starts_with(shown))
        });
        !(near && (bare || shown.contains("://") && (touches || shown == url)))
    });
    let mut code = Vec::new();
    let mut at = 0;
    for (line, block) in edit.text.split('\n').zip(edit.blocks()) {
        if *block == Line::Code {
            code.push(at..at + line.len());
        }
        at += line.len() + 1;
    }
    for found in body::addresses(&edit.text) {
        let taken = marks.iter().any(|mark| {
            let blocks = matches!(mark.mark, Mark::Link(_) | Mark::Code | Mark::Pill(_));
            blocks && mark.start < found.end && found.start < mark.end
        });
        if !taken && !code.iter().any(|code| code.contains(&found.start)) {
            let url = body::address_url(&edit.text[found.clone()]);
            marks.push(MarkRange::new(found, Mark::Link(url)));
        }
    }
    marks.sort_by_key(|mark| mark.start);
    if marks != edit.marks() {
        edit.set_marks(marks);
    }
}

/// Applies only the formats inside a line, such as `*bold*`.
pub fn marks(edit: &mut TextEdit) {
    close(edit, false);
}

/// Makes the lines of a pasted list into the items of a rich list.
pub fn pasted(edit: &mut TextEdit) {
    let lines = edit.paragraphs();
    let mut blocks = edit.blocks().to_vec();
    let mut soft = edit.soft_breaks().to_vec();
    let mut strips = Vec::new();
    for line in &lines {
        if line.soft_break && line.block.is_list() {
            soft.retain(|&at| at as usize != line.index);
        }
        if line.block == Line::Paragraph {
            let text = &edit.text[line.range.clone()];
            if let Some((block, len)) = list_marker(text) {
                blocks[line.index] = block;
                strips.push((line.range.start, len));
            }
        }
    }
    if strips.is_empty() && soft.len() == edit.soft_breaks().len() {
        return;
    }
    if !strips.is_empty() {
        edit.undo_group(|edit| {
            for &(start, len) in strips.iter().rev() {
                edit.set_selection(start, start + len);
                edit.insert("");
            }
        });
    }
    edit.set_blocks(blocks);
    edit.set_soft_breaks(soft);
}

/// The list that a pasted line starts, and how many bytes its sign takes.
fn list_marker(line: &str) -> Option<(Line, usize)> {
    let rest = line.trim_start_matches(' ');
    let spaces = line.len() - rest.len();
    let level = (spaces / super::markup::INDENT).min(5) as u8;
    if let Some(sign) = ["- ", "* ", "• "]
        .iter()
        .find(|sign| rest.starts_with(**sign))
    {
        return Some((Line::Bullet(level), spaces + sign.len()));
    }
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 && rest[..digits].parse::<u32>().is_ok() {
        let after = &rest[digits..];
        if after.starts_with(". ") || after.starts_with(") ") {
            return Some((Line::Numbered(level), spaces + digits + 2));
        }
    }
    None
}

/// Applies the format inside a line that the last character closes.
fn close(edit: &mut TextEdit, markdown: bool) {
    if edit.anchor != edit.focus {
        return;
    }
    let caret = edit.focus;
    let start = edit.text[..caret].rfind('\n').map_or(0, |at| at + 1);
    let typed = &edit.text[start..caret];
    let Some(last) = typed.chars().next_back() else {
        return;
    };
    let twice =
        markdown && last != '`' && typed.ends_with([last; 2].iter().collect::<String>().as_str());
    let mark = match (last, twice) {
        ('*', false) if !markdown => Mark::Bold,
        ('*' | '_', true) => Mark::Bold,
        ('*' | '_', false) => Mark::Italic,
        ('~', _) if twice != markdown => return,
        ('~', _) => Mark::Strike,
        ('`', _) => Mark::Code,
        _ => return,
    };
    let length = if twice { 2 } else { 1 };
    let Some(open) = opening(&typed[..typed.len() - length], last, length) else {
        return;
    };
    let (open, close) = (start + open, caret - length);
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
        cut(edit, open..open + length);
        edit.set_selection(open, close - length);
        edit.set_mark(mark.clone());
        edit.set_caret(close - length);
        // What the user types next is plain again.
        edit.remove_mark(&mark);
    });
}

fn cut(edit: &mut TextEdit, range: Range<usize>) {
    edit.set_selection(range.start, range.end);
    edit.insert("");
}

/// Where the 1 or 2 characters that open a format are in the text before those that close it.
fn opening(text: &str, mark: char, length: usize) -> Option<usize> {
    let marks: String = std::iter::repeat_n(mark, length).collect();
    let open = text.rfind(&marks)?;
    let inner = &text[open + length..];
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
            format(&mut edit, false);
        }
        edit
    }

    fn mrkdwn(text: &str) -> String {
        ruck_slack::body::to_mrkdwn(&draft::read(&typed(text)))
    }

    #[test]
    fn an_address_is_a_link_that_stays_true() {
        let mut edit = draft::blank();
        let write = |edit: &mut TextEdit, text: &str| {
            for c in text.chars() {
                edit.insert(c.encode_utf8(&mut [0; 4]));
                format(edit, false);
                addresses(edit);
            }
        };
        let read = |edit: &TextEdit| body::to_mrkdwn(&draft::read(edit));
        let links = |edit: &TextEdit| -> Vec<String> {
            let marks = edit.marks().iter();
            marks
                .map(|mark| edit.text[mark.start..mark.end].to_owned())
                .collect()
        };
        write(&mut edit, "see https://a.b");
        assert_eq!(links(&edit), ["https://a.b"]);
        write(&mut edit, ".c/x, or");
        assert_eq!(links(&edit), ["https://a.b.c/x"]);
        assert_eq!(read(&edit), "see <https://a.b.c/x>, or");
        edit.set_caret("see https://a.b.c/x".len());
        write(&mut edit, "yz");
        assert_eq!(read(&edit), "see <https://a.b.c/xyz>, or");

        // Also several at once, but not in code. A link with other words stays.
        let mut edit = draft::blank();
        edit.insert("`https://no.no` https://a.b https://c.d");
        edit.set_selection(1, 14);
        edit.toggle_mark(Mark::Code);
        edit.set_caret(edit.text.len());
        addresses(&mut edit);
        assert_eq!(
            links(&edit),
            ["https://no.no", "https://a.b", "https://c.d"]
        );
        assert_eq!(edit.marks()[0].mark, Mark::Code);
        let mut edit = draft::blank();
        edit.insert("https://a.b");
        edit.set_selection(0, 11);
        edit.set_link(Some("https://long.example"));
        edit.set_caret(11);
        edit.insert(" ");
        edit.set_link(None);
        edit.insert("https://c.d");
        addresses(&mut edit);
        let kept = Mark::Link("https://long.example".into());
        assert_eq!(edit.marks()[0].mark, kept);
        assert_eq!(edit.marks().len(), 2);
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
    fn markdown_closes_with_its_own_marks() {
        let typed = |text: &str| {
            let mut edit = draft::blank();
            for c in text.chars() {
                edit.insert(c.encode_utf8(&mut [0; 4]));
                format(&mut edit, true);
            }
            let marks: Vec<_> = edit.marks().iter().map(|mark| mark.mark.clone()).collect();
            (edit.text.clone(), marks)
        };
        assert_eq!(typed("a **b c** d"), ("a b c d".into(), vec![Mark::Bold]));
        assert_eq!(typed("*b*"), ("b".into(), vec![Mark::Italic]));
        assert_eq!(typed("__b__"), ("b".into(), vec![Mark::Bold]));
        assert_eq!(typed("~~b~~"), ("b".into(), vec![Mark::Strike]));
        assert_eq!(typed("~b~"), ("~b~".into(), vec![]));
        assert_eq!(typed("2 ** 3 ** 4"), ("2 ** 3 ** 4".into(), vec![]));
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
    fn signs_and_faces() {
        let signs = |text: &str| {
            let mut edit = draft::blank();
            for c in text.chars() {
                edit.insert(c.encode_utf8(&mut [0; 4]));
                symbols(&mut edit);
            }
            edit.text.clone()
        };
        assert_eq!(signs("\"it's\" -> a--b..."), "“it’s” → a--b…");
        assert_eq!(signs("a -- b --> c <- d ->"), "a — b --> c ← d ->");
        let face = |text: &str| {
            let mut edit = draft::blank();
            edit.insert(text);
            emoticon(&edit).map(|(range, name)| (range.start, range.end, name))
        };
        assert_eq!(face("é :D "), Some((3, 5, "smile")));
        assert_eq!(face(":)"), Some((0, 2, "slightly_smiling_face")));
        assert_eq!((face("https:/ "), face("a:)")), (None, None));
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
