//! What the text field holds must reach Slack as it looks, and come back for editing.

use rune::{Block as Line, Mark, MarkRange, TextEdit};
use taut_slack::body::{self, mrkdwn, to_mrkdwn};

use super::draft::{fill, read};
use crate::launch::Launch;
use crate::state::State;

fn written(text: &str, marks: Vec<MarkRange>, lines: Vec<Line>) -> String {
    to_mrkdwn(&read(&TextEdit::from_parts(text, marks, lines)))
}

#[test]
fn text_is_escaped_once() {
    let plain = |text: &str| written(text, vec![], vec![]);
    assert_eq!(plain("a < b && c > d"), "a &lt; b &amp;&amp; c &gt; d");
    assert_eq!(plain("&lt;"), "&amp;lt;");
    assert_eq!(plain("<!channel> <@U1>"), "&lt;!channel&gt; &lt;@U1&gt;");
    assert_eq!(plain("  \n\n indent\nb \n \n"), " indent\nb");
}

#[test]
fn marks_and_pills_become_mrkdwn() {
    let marks = vec![
        MarkRange::new(0..4, Mark::Pill("@U1".into())),
        MarkRange::new(5..9, Mark::Bold),
        MarkRange::new(10..14, Mark::Link("https://a.b/?x=1&y=2".into())),
        MarkRange::new(15..18, Mark::Pill("#C1".into())),
        MarkRange::new(19..24, Mark::Pill("!here".into())),
    ];
    assert_eq!(
        written("@Ada bold link #ab @here", marks, vec![Line::Paragraph]),
        "<@U1> *bold* <https://a.b/?x=1&amp;y=2|link> <#C1> <!here>"
    );
}

#[test]
fn lines_become_blocks() {
    let lines = vec![
        Line::Paragraph,
        Line::Code,
        Line::Code,
        Line::Quote,
        Line::Quote,
        Line::Numbered(0),
        Line::Numbered(0),
    ];
    let content = read(&TextEdit::from_parts(
        "a\n*x*\n<b>\nq\nr\none\ntwo",
        vec![],
        lines,
    ));
    assert_eq!(
        to_mrkdwn(&content),
        "a\n```*x*\n&lt;b&gt;```\n&gt; q\n&gt; r\n1. one\n2. two"
    );
}

/// A message that the user opens for editing and saves without a change must not change.
#[test]
fn editing_keeps_the_content() {
    let s = State::new(Launch::default());
    for text in [
        "plain *bold* _it_ ~no~ `code`",
        "a\n\nb",
        "```\nlet a = 1;\n\nb\n```",
        "> quote\nafter",
        "<https://a.b|label> and <https://c.d>",
        "<@U1> <#C1> <!channel> :tada: :wave::skin-tone-3:",
        "1 &lt; 2 &amp;&amp; 3",
    ] {
        let content = mrkdwn(text);
        let edit = fill(&s, &content);
        assert_eq!(to_mrkdwn(&read(&edit)), to_mrkdwn(&content), "{text}");
    }
    let nested = vec![
        body::Block::List {
            ordered: true,
            indent: 0,
            start: 1,
            items: vec![vec![text("a")], vec![text("b\nc")]],
        },
        body::Block::List {
            ordered: false,
            indent: 1,
            start: 1,
            items: vec![vec![text("d")]],
        },
        body::Block::List {
            ordered: true,
            indent: 0,
            start: 3,
            items: vec![vec![text("e")]],
        },
    ];
    assert_eq!(read(&fill(&s, &nested)), nested);
}

fn text(text: &str) -> body::Inline {
    body::Inline::Text(text.to_owned(), body::Style::default())
}
