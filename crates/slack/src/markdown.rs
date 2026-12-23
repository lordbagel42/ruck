//! Standard Markdown, which apps and AI assistants send in `markdown` blocks.

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use crate::body::{Block, Body, Inline, Style, flatten, push_text};

/// A list that is open, with the items it has so far.
struct List {
    start: Option<u64>,
    items: Vec<Vec<Inline>>,
}

pub fn parse(text: &str) -> Body {
    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS;
    let mut out = Body::new();
    let mut line: Vec<Inline> = Vec::new();
    let mut style = Style::default();
    let mut lists: Vec<List> = Vec::new();
    // The address of the open link and the line before it.
    let mut link: Option<(String, Vec<Inline>)> = None;
    let mut code: Option<String> = None;
    let mut quote: Option<usize> = None;
    let mut rows: Vec<Vec<Vec<Inline>>> = Vec::new();
    for event in Parser::new_ext(text, options) {
        match event {
            Event::Start(Tag::Strong) => style = style.with(Style::BOLD),
            Event::End(TagEnd::Strong) => style = Style(style.0 & !Style::BOLD.0),
            Event::Start(Tag::Emphasis) => style = style.with(Style::ITALIC),
            Event::End(TagEnd::Emphasis) => style = Style(style.0 & !Style::ITALIC.0),
            Event::Start(Tag::Strikethrough) => style = style.with(Style::STRIKE),
            Event::End(TagEnd::Strikethrough) => style = Style(style.0 & !Style::STRIKE.0),
            Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. }) => {
                link = Some((dest_url.into_string(), std::mem::take(&mut line)));
            }
            Event::End(TagEnd::Link | TagEnd::Image) => {
                let Some((url, before)) = link.take() else {
                    continue;
                };
                let label: String = std::mem::replace(&mut line, before)
                    .into_iter()
                    .filter_map(|item| match item {
                        Inline::Text(text, _) => Some(text),
                        _ => None,
                    })
                    .collect();
                line.push(Inline::Link {
                    url,
                    label: Some(label).filter(|label| !label.is_empty()),
                    style,
                });
            }
            Event::Start(Tag::CodeBlock(_)) => code = Some(String::new()),
            Event::End(TagEnd::CodeBlock) => {
                let code = code.take().unwrap_or_default();
                out.push(Block::Code(code.trim_end_matches('\n').to_owned()));
            }
            Event::Start(Tag::BlockQuote(_)) => quote = quote.or(Some(out.len())),
            Event::End(TagEnd::BlockQuote(_)) => {
                if let Some(from) = quote.take() {
                    let content = flatten(out.split_off(from.min(out.len())));
                    out.push(Block::Quote(content));
                }
            }
            Event::Start(Tag::List(start)) => {
                // The text of an item comes before the list inside it.
                close_item(&mut lists, &mut line);
                close_list(&mut lists, &mut out, false);
                lists.push(List {
                    start,
                    items: Vec::new(),
                });
            }
            Event::End(TagEnd::List(_)) => close_list(&mut lists, &mut out, true),
            Event::End(TagEnd::Item) => close_item(&mut lists, &mut line),
            Event::End(TagEnd::Paragraph) if lists.is_empty() => {
                out.push(Block::Text(std::mem::take(&mut line)));
            }
            Event::End(TagEnd::Heading(level)) => {
                let title = std::mem::take(&mut line);
                let title = crate::body::plain_text(&[Block::Text(title)], |_| String::new());
                let level = match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    _ => 3,
                };
                out.push(Block::Header(title, level));
            }
            Event::Start(Tag::TableHead | Tag::TableRow) => rows.push(Vec::new()),
            Event::End(TagEnd::TableCell) => {
                if let Some(row) = rows.last_mut() {
                    row.push(std::mem::take(&mut line));
                }
            }
            Event::End(TagEnd::Table) => out.push(Block::Table(std::mem::take(&mut rows))),
            Event::Text(text) => match &mut code {
                Some(code) => code.push_str(&text),
                None => push_text(&mut line, &text, style),
            },
            Event::Code(text) => {
                line.push(Inline::Text(text.into_string(), style.with(Style::CODE)))
            }
            Event::SoftBreak | Event::HardBreak => push_text(&mut line, "\n", style),
            Event::TaskListMarker(done) => {
                push_text(&mut line, if done { "☑ " } else { "☐ " }, style);
            }
            Event::Rule => out.push(Block::Divider),
            _ => {}
        }
    }
    out
}

fn close_item(lists: &mut [List], line: &mut Vec<Inline>) {
    if let Some(list) = lists.last_mut()
        && !line.is_empty()
    {
        list.items.push(std::mem::take(line));
    }
}

/// Writes the items so far as a block. `end` also leaves the list.
fn close_list(lists: &mut Vec<List>, out: &mut Body, end: bool) {
    let indent = lists.len().saturating_sub(1).min(8) as u8;
    let Some(list) = lists.last_mut() else { return };
    let items = std::mem::take(&mut list.items);
    if !items.is_empty() {
        let start = list.start.unwrap_or(1);
        list.start = list.start.map(|start| start + items.len() as u64);
        out.push(Block::List {
            ordered: list.start.is_some(),
            indent,
            start: start.min(1 << 30) as u32,
            items,
        });
    }
    if end {
        lists.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_keep_their_order_around_an_inner_list() {
        let body = parse("1. one\n   - in\n2. two\n\n> so [said](https://a.b)");
        let text = |words: &str| Inline::Text(words.into(), Style::default());
        let list = |ordered, indent, start, words| Block::List {
            ordered,
            indent,
            start,
            items: vec![vec![text(words)]],
        };
        assert_eq!(
            body,
            [
                list(true, 0, 1, "one"),
                list(false, 1, 1, "in"),
                list(true, 0, 2, "two"),
                Block::Quote(vec![
                    text("so "),
                    Inline::Link {
                        url: "https://a.b".into(),
                        label: Some("said".into()),
                        style: Style::default(),
                    },
                ]),
            ]
        );
    }
}
