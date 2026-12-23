//! Colours the code of snippets as Slack does.

use rune::{Color, Span};
use rune_highlights::{Highlighter, Lang};

use crate::theme;

/// Longer files stay plain, so that no frame waits for them.
const MAX: usize = 512 << 10;

/// The spans of a source text. `filetype` is Slack's name for the language, such as `python`.
pub fn spans(lexer: &mut Highlighter, filetype: &str, source: &str) -> Vec<Span> {
    let Some(lang) = Lang::from_name(filetype).filter(|_| source.len() <= MAX) else {
        return Vec::new();
    };
    let tokens = lexer.highlight(lang, source).into_iter();
    tokens
        .filter_map(|(range, token)| {
            let (color, italic) = look(token.name())?;
            let span = Span::new(range.start, range.end).color(color);
            Some(if italic { span.italic() } else { span })
        })
        .collect()
}

/// The colour of a kind of word, and whether it leans. `None` for plain text.
fn look(token: &str) -> Option<(Color, bool)> {
    let (kind, detail) = token.split_once('.').unwrap_or((token, ""));
    Some(match kind {
        "keyword" if detail == "operator" => (theme::code_operator(), false),
        "keyword" | "preproc" => (theme::code_keyword(), false),
        "string" if detail.is_empty() || detail == "doc" => (theme::code_string(), false),
        "string" | "boolean" | "constant" => (theme::code_constant(), false),
        "comment" => (theme::code_comment(), true),
        "number" | "type" | "attribute" | "enum" | "constructor" => (theme::code_number(), false),
        "function" if detail == "definition" => (theme::code_name(), false),
        "operator" | "tag" => (theme::code_operator(), false),
        "title" => (theme::code_name(), false),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_known_languages_only() {
        let mut lexer = Highlighter::new();
        let source = "# hi\ndef f(): return 'a'";
        let found = spans(&mut lexer, "python", source);
        let of = |word: &str| {
            let at = source.find(word).unwrap() as u32;
            let span = found.iter().find(|span| span.start <= at && at < span.end);
            span.and_then(|span| span.color)
        };
        assert_eq!(of("# hi"), Some(theme::code_comment()));
        assert_eq!(of("return"), Some(theme::code_keyword()));
        assert_eq!(of("'a'"), Some(theme::code_string()));
        assert!(spans(&mut lexer, "text", source).is_empty());
    }
}
