//! The mode where the user writes Slack's signs, such as `*bold*`, and the box keeps them as signs.

use ruck_slack::body::{self, Block, Body, Inline, Style};

use crate::state::State;

/// How many spaces move an item of a list one level in.
pub(super) const INDENT: usize = 4;

pub fn is_on(s: &State) -> bool {
    s.store().pref_on("plain_text_mode", false)
}

/// What the signs mean.
pub fn read(content: &[Block]) -> Body {
    let mut out = Body::new();
    for block in body::parse(&serde_json::Value::Null, &body::to_mrkdwn(content)) {
        match block {
            Block::Text(items) => lists(items, &mut out),
            block => out.push(block),
        }
    }
    out
}

/// Makes lists of the lines that start as an item of one.
fn lists(items: Vec<Inline>, out: &mut Body) {
    let mut plain: Option<Vec<Inline>> = None;
    let from = out.len();
    for mut line in split(items) {
        let Some((ordered, indent, start)) = item(&mut line) else {
            match &mut plain {
                Some(plain) => {
                    push(plain, Inline::Text("\n".to_owned(), Style::default()));
                    line.into_iter().for_each(|item| push(plain, item));
                }
                None => plain = Some(line),
            }
            continue;
        };
        out.extend(plain.take().map(Block::Text));
        match out[from..].last_mut() {
            Some(Block::List {
                ordered: known,
                indent: level,
                items,
                ..
            }) if *known == ordered && *level == indent => items.push(line),
            _ => out.push(Block::List {
                ordered,
                indent,
                start,
                items: vec![line],
            }),
        }
    }
    out.extend(plain.map(Block::Text));
}

/// Takes the sign of a list from a line. Returns whether it is a number, the level, and the number.
fn item(line: &mut Vec<Inline>) -> Option<(bool, u8, u32)> {
    let Some(Inline::Text(text, style)) = line.first_mut() else {
        return None;
    };
    if *style != Style::default() {
        return None;
    }
    let rest = text.trim_start_matches(' ');
    let indent = ((text.len() - rest.len()) / INDENT).min(8) as u8;
    let bullet = ["- ", "* ", "• "]
        .iter()
        .find_map(|sign| rest.strip_prefix(sign));
    let (rest, number) = match bullet {
        Some(rest) => (rest, None),
        None => {
            let (number, rest) = rest.split_once(". ")?;
            (rest, Some(number.parse().ok()?))
        }
    };
    let rest = rest.to_owned();
    let found = (number.is_some(), indent, number.unwrap_or(1));
    if rest.is_empty() {
        line.remove(0);
    } else {
        *text = rest;
    }
    Some(found)
}

fn split(items: Vec<Inline>) -> Vec<Vec<Inline>> {
    let mut lines = vec![Vec::new()];
    for item in items {
        let Inline::Text(text, style) = item else {
            lines
                .last_mut()
                .into_iter()
                .for_each(|line| line.push(item.clone()));
            continue;
        };
        for (at, part) in text.split('\n').enumerate() {
            if at > 0 {
                lines.push(Vec::new());
            }
            if let Some(line) = lines.last_mut().filter(|_| !part.is_empty()) {
                line.push(Inline::Text(part.to_owned(), style));
            }
        }
    }
    lines
}

fn push(to: &mut Vec<Inline>, item: Inline) {
    if let (Some(Inline::Text(last, known)), Inline::Text(text, style)) = (to.last_mut(), &item)
        && known == style
    {
        return last.push_str(text);
    }
    to.push(item);
}

/// The message with its signs, as the user would write it.
pub fn show(content: &[Block]) -> Body {
    let mut out: Vec<Inline> = Vec::new();
    let plain = |text: &str| Inline::Text(text.to_owned(), Style::default());
    let mut rest = Body::new();
    for block in content {
        if !out.is_empty() {
            push(&mut out, plain("\n"));
        }
        match block {
            Block::Text(items) | Block::Heading { items, .. } => {
                signed(items).for_each(|item| push(&mut out, item));
            }
            Block::Quote(items) => {
                for (at, line) in split(items.clone()).iter().enumerate() {
                    push(&mut out, plain(if at == 0 { "> " } else { "\n> " }));
                    signed(line).for_each(|item| push(&mut out, item));
                }
            }
            Block::Code(code) => push(&mut out, plain(&format!("```\n{code}\n```"))),
            Block::List {
                ordered,
                indent,
                start,
                items,
            } => {
                for (at, item) in items.iter().enumerate() {
                    let sign = if *ordered {
                        format!("{}. ", start + at as u32)
                    } else {
                        "* ".to_owned()
                    };
                    let line = if at == 0 { "" } else { "\n" };
                    let space = " ".repeat(INDENT * *indent as usize);
                    push(&mut out, plain(&format!("{line}{space}{sign}")));
                    signed(item).for_each(|item| push(&mut out, item));
                }
            }
            Block::Header(title, _) => push(&mut out, plain(title)),
            block => rest.push(block.clone()),
        }
    }
    let mut shown = Body::new();
    if !out.is_empty() {
        shown.push(Block::Text(out));
    }
    shown.extend(rest);
    shown
}

fn signed(items: &[Inline]) -> impl Iterator<Item = Inline> {
    items.iter().map(|item| match item {
        Inline::Text(text, style) if *style != Style::default() => {
            let lines: Vec<String> = text.split('\n').map(|line| wrap(line, *style)).collect();
            Inline::Text(lines.join("\n"), Style::default())
        }
        item => item.clone(),
    })
}

fn wrap(text: &str, style: Style) -> String {
    let words = text.trim();
    if words.is_empty() {
        return text.to_owned();
    }
    let signs = [
        (Style::CODE, "`"),
        (Style::STRIKE, "~"),
        (Style::ITALIC, "_"),
        (Style::BOLD, "*"),
    ];
    let signs = signs.iter().filter(|(kind, _)| style.has(*kind));
    let shown = signs.fold(words.to_owned(), |text, (_, sign)| {
        format!("{sign}{text}{sign}")
    });
    // The signs touch their words.
    text.replacen(words, &shown, 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Inline {
        Inline::Text(text.to_owned(), Style::default())
    }

    #[test]
    fn signs_become_a_message_and_come_back() {
        let signs = "see *a* _b_\n> quoted\n* one\n* `two`\n    1. three\nend";
        let content = read(&[Block::Text(vec![text(signs)])]);
        let list = |ordered, indent, items| Block::List {
            ordered,
            indent,
            start: 1,
            items,
        };
        assert_eq!(content[1], Block::Quote(vec![text("quoted")]));
        let two = Inline::Text("two".to_owned(), Style::CODE);
        assert_eq!(
            content[2],
            list(false, 0, vec![vec![text("one")], vec![two]])
        );
        assert_eq!(content[3], list(true, 1, vec![vec![text("three")]]));
        assert_eq!(content[4], Block::Text(vec![text("end")]));
        assert_eq!(content.len(), 5);
        assert_eq!(show(&content), vec![Block::Text(vec![text(signs)])]);
    }

    #[test]
    fn code_and_plain_signs_stay() {
        let signs = "2 * 3 - 1\n```\n- no list & <b>\n```\n3.5 m";
        let content = read(&[Block::Text(vec![text(signs)])]);
        assert_eq!(content[1], Block::Code("- no list & <b>".to_owned()));
        assert_eq!(content.len(), 3);
        assert_eq!(show(&content), vec![Block::Text(vec![text(signs)])]);
    }
}
