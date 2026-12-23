//! Emails that Slack puts into a channel: HTML from any mail program, read as blocks.

use crate::body::{Block, Inline, Picture, Style};
use crate::canvas::{Tag, Token, Tokens, decode};

/// A block and how many quotes it stands in. A reply quotes what it answers, often several deep.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub quotes: usize,
    pub block: Block,
}

/// Reads the HTML of an email. Tables lose their columns, because emails use them for layout.
pub fn parse(html: &str) -> Vec<Part> {
    let mut reader = Reader::default();
    for token in Tokens(html) {
        match token {
            Token::Open(tag) => reader.open(&tag),
            Token::Close(name) => reader.close(&name.to_ascii_lowercase()),
            Token::Text(text) => reader.text(text),
        }
    }
    reader.flush();
    reader.out
}

#[derive(Default)]
struct Reader {
    out: Vec<Part>,
    /// The text or list item that is being read. Its lines end with `\n`.
    text: Vec<Inline>,
    quotes: usize,
    /// For each open list, whether it has numbers, and the number of its last item.
    lists: Vec<(bool, u32)>,
    in_item: bool,
    styles: Vec<(String, Style)>,
    link: Option<String>,
    pre: bool,
    /// The element that does not show, and how many of its kind are open.
    hidden: Option<(String, u32)>,
}

impl Reader {
    fn open(&mut self, tag: &Tag) {
        let name = tag.name.to_ascii_lowercase();
        if let Some((hidden, depth)) = &mut self.hidden {
            *depth += u32::from(*hidden == name);
            return;
        }
        let css = tag.attr("style").unwrap_or_default();
        let unseen = css.replace(' ', "").contains("display:none");
        let mut style = None;
        match name.as_str() {
            "br" => self.push("\n"),
            "hr" => self.add(Block::Divider),
            "img" => {
                if !unseen {
                    self.image(tag);
                }
            }
            "head" | "style" | "script" | "title" => self.hidden = Some((name.clone(), 1)),
            _ if unseen => self.hidden = Some((name.clone(), 1)),
            "a" => self.link = tag.attr("href").filter(|url| is_address(url)),
            "b" | "strong" => style = Some(Style::BOLD),
            "i" | "em" => style = Some(Style::ITALIC),
            "u" => style = Some(Style::UNDERLINE),
            "s" | "del" | "strike" => style = Some(Style::STRIKE),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.end_line(true);
                style = Some(Style::BOLD);
            }
            "blockquote" => {
                self.flush();
                self.quotes += 1;
            }
            "ul" | "ol" => {
                self.flush();
                let start = tag.attr("start").and_then(|start| start.parse().ok());
                let before = start.unwrap_or(1_u32).saturating_sub(1);
                self.lists.push((name == "ol", before));
            }
            "li" => {
                self.flush();
                self.in_item = true;
                if let Some((_, number)) = self.lists.last_mut() {
                    *number = number.saturating_add(1);
                }
            }
            "p" => self.end_line(true),
            "pre" => {
                self.end_line(true);
                self.pre = true;
            }
            "td" | "th" => self.push(" "),
            "div" | "tr" | "table" => self.end_line(false),
            _ => {}
        }
        if let Some(style) = style {
            self.styles.push((name, style));
        }
    }

    fn close(&mut self, name: &str) {
        if let Some((hidden, depth)) = &mut self.hidden {
            *depth -= u32::from(hidden == name);
            if *depth == 0 {
                self.hidden = None;
            }
            return;
        }
        if let Some(at) = self.styles.iter().rposition(|(open, _)| open == name) {
            self.styles.remove(at);
        }
        match name {
            "a" => self.link = None,
            "blockquote" => {
                self.flush();
                self.quotes = self.quotes.saturating_sub(1);
            }
            "ul" | "ol" => {
                self.flush();
                self.lists.pop();
            }
            "li" => self.flush(),
            "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => self.end_line(true),
            "pre" => {
                self.end_line(true);
                self.pre = false;
            }
            "div" | "tr" | "table" => self.end_line(false),
            _ => {}
        }
    }

    /// How many line breaks the text ends with. None when there is no text yet.
    fn breaks(&self) -> Option<usize> {
        let (Inline::Text(last, _)
        | Inline::Link {
            label: Some(last), ..
        }) = self.text.last()?
        else {
            return Some(0);
        };
        Some(last.len() - last.trim_end_matches('\n').len())
    }

    /// Goes to a new line, if this one has text. A paragraph also leaves a line free.
    fn end_line(&mut self, paragraph: bool) {
        let wanted = 1 + usize::from(paragraph && !self.in_item);
        if let Some(breaks) = self.breaks() {
            (breaks..wanted).for_each(|_| self.push("\n"));
        }
    }

    fn image(&mut self, tag: &Tag) {
        let side = |name| tag.attr(name).and_then(|side| side.parse::<u32>().ok());
        let (width, height) = (side("width"), side("height"));
        // Senders count their readers with pictures of one pixel.
        let is_dot = width.is_some_and(|side| side < 3) || height.is_some_and(|side| side < 3);
        let url = tag.attr("src").filter(|url| url.starts_with("https://"));
        let Some(url) = url.filter(|_| !is_dot) else {
            return;
        };
        self.add(Block::Image {
            picture: Picture {
                url,
                alt: tag.attr("alt").unwrap_or_default(),
                width: width.unwrap_or(0),
                height: height.unwrap_or(0),
            },
            title: None,
        });
    }

    fn text(&mut self, raw: &str) {
        if self.hidden.is_some() {
            return;
        }
        // Spaces and line ends count as one space, and as none at the start of a line.
        let mut lines = raw.split('\n');
        if let Some(first) = lines.next().filter(|_| self.pre) {
            self.words(first);
            for line in lines {
                self.push("\n");
                self.words(line);
            }
        } else {
            self.words(raw);
        }
    }

    fn words(&mut self, raw: &str) {
        let is_space = |c: char| c.is_ascii_whitespace();
        let words: Vec<&str> = raw
            .split(is_space)
            .filter(|word| !word.is_empty())
            .collect();
        if raw.starts_with(is_space) {
            self.push(" ");
        }
        self.push(&decode(&words.join(" ")));
        if !words.is_empty() && raw.ends_with(is_space) {
            self.push(" ");
        }
    }

    fn push(&mut self, text: &str) {
        let last = match self.text.last() {
            Some(
                Inline::Text(last, _)
                | Inline::Link {
                    label: Some(last), ..
                },
            ) => last.chars().next_back(),
            _ => None,
        };
        if text.is_empty() || text == " " && last.is_none_or(char::is_whitespace) {
            return;
        }
        let mut style = Style::default();
        // Breaks have no style, so that `breaks` finds all of them in one piece.
        for (_, one) in self.styles.iter().filter(|_| text != "\n") {
            style = style.with(*one);
        }
        // A link can go around whole paragraphs. The breaks are not a part of it.
        let link = self.link.as_ref().filter(|_| !text.trim().is_empty());
        match (self.text.last_mut(), link) {
            (Some(Inline::Text(last, known)), None) if *known == style => last.push_str(text),
            (_, None) => self.text.push(Inline::Text(text.to_owned(), style)),
            (_, Some(url)) => self.text.push(Inline::Link {
                url: url.clone(),
                label: Some(text.to_owned()),
                style,
            }),
        }
    }

    fn add(&mut self, block: Block) {
        self.flush();
        let quotes = self.quotes;
        self.out.push(Part { quotes, block });
    }

    /// Ends the text or the list item.
    fn flush(&mut self) {
        let mut text = std::mem::take(&mut self.text);
        let in_item = std::mem::take(&mut self.in_item);
        while let Some(Inline::Text(last, _)) = text.last_mut() {
            last.truncate(last.trim_end().len());
            if !last.is_empty() {
                break;
            }
            text.pop();
        }
        while let Some(Inline::Text(first, _)) = text.first_mut() {
            *first = first.trim_start().to_owned();
            if !first.is_empty() {
                break;
            }
            text.remove(0);
        }
        if text.is_empty() {
            return;
        }
        let quotes = self.quotes;
        let depth = self.lists.len().saturating_sub(1) as u8;
        let block = match self.lists.last() {
            Some((ordered, number)) if in_item => Block::List {
                ordered: *ordered,
                indent: depth,
                start: *number,
                items: vec![text],
            },
            _ => Block::Text(text),
        };
        self.out.push(Part { quotes, block });
    }
}

fn is_address(url: &str) -> bool {
    ["https://", "http://", "mailto:", "tel:"]
        .iter()
        .any(|start| url.starts_with(start))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each part on its own, with `>` for each quote, `_` around links and `*` around bold text.
    fn shown(html: &str) -> Vec<String> {
        let inline = |item: &Inline| match item {
            Inline::Text(text, style) if style.has(Style::BOLD) => format!("*{text}*"),
            Inline::Text(text, _) => text.clone(),
            Inline::Link { url, label, .. } => {
                format!("_{}={url}_", label.as_deref().unwrap_or_default())
            }
            other => format!("{other:?}"),
        };
        let line = |items: &[Inline]| items.iter().map(inline).collect::<String>();
        let block = |block: &Block| match block {
            Block::Text(items) => line(items),
            Block::List {
                ordered,
                indent,
                start,
                items,
            } => {
                let mark = if *ordered {
                    format!("{start}.")
                } else {
                    "-".into()
                };
                format!("{indent}{mark} {}", line(&items[0]))
            }
            Block::Image { picture, .. } => format!("[{}]", picture.alt),
            other => format!("{other:?}"),
        };
        parse(html)
            .iter()
            .map(|part| format!("{}{}", ">".repeat(part.quotes), block(&part.block)))
            .collect()
    }

    #[test]
    fn a_reply_keeps_its_lines_and_quotes() {
        let html = "<div>Hi!<div><br></div>\n<div>See <a href=\"https://a.example/?a=1&amp;b=2\">the\npage</a>, <b>now</b> &ndash; please<br>\n</div>\n</div>\n<br><div>\n<div>On Mon, Ann &lt;<a href=\"mailto:a@b.example\">a@b.example</a>&gt; wrote:<br>\n</div>\n<blockquote>\n<div>First</div>\n<div>Second</div><blockquote><p>Older</p>\n<p>Oldest</p></blockquote></blockquote>\n</div>After";
        assert_eq!(
            shown(html),
            [
                "Hi!\n\nSee _the page=https://a.example/?a=1&b=2_, *now* – please\n\nOn Mon, Ann <_a@b.example=mailto:a@b.example_> wrote:",
                ">First\nSecond",
                ">>Older\n\nOldest",
                "After",
            ]
        );
    }

    #[test]
    fn newsletters_lose_only_their_layout() {
        let html = "<style>p { color: red }</style><div style=\"display: none\">Peek<div>a</div>boo</div><table><tr><td><h1>News</h1></td></tr><tr><td>Total</td><td>&euro; 5</td></tr></table>\
            <ol start=\"3\"><li><p>Three</p></li><li>Four<ul><li>Inner</li></ul></li></ol><a href=\"javascript:alert(1)\">Odd</a>\
            <img src=\"https://a.example/x.png\" alt=\"Boat\" width=\"40\" height=\"30\"><img src=\"https://a.example/dot\" width=\"1\" height=\"1\"><pre>a\n  b</pre>";
        assert_eq!(
            shown(html),
            [
                "*News*\n\nTotal € 5",
                "03. Three",
                "04. Four",
                "1- Inner",
                "Odd",
                "[Boat]",
                "a\nb",
            ]
        );
    }

    #[test]
    fn broken_html_does_not_panic() {
        for html in [
            "",
            "<",
            "</div></blockquote></li></ol>",
            "<li>a",
            "<div style=display:none>a",
            "<a href=>b</a>&#0;&;",
        ] {
            parse(html);
        }
    }
}
