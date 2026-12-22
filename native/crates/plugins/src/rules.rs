//! Text and link rules. Plugins describe them as data and Rust applies them, because a pattern in
//! JavaScript costs more than twenty times as much per message.

use std::borrow::Cow;
use std::cell::OnceCell;
use std::rc::Rc;

use regex::{Regex, RegexBuilder};
use rune_psychoscript::Data;

/// Replaces text in messages.
#[derive(Clone, Debug)]
pub struct TextRule {
    pattern: Regex,
    with: String,
    /// Writes `with` once for each character it replaces, and leaves spaces.
    each: bool,
    /// With `each`, leaves the first or last letter of each word.
    keep_first: bool,
    keep_last: bool,
}

impl TextRule {
    /// Reads `{ words | pattern, with?, each?, keepFirst?, keepLast?, caseSensitive? }`.
    pub fn parse(rule: &Data) -> Result<Option<Self>, String> {
        let mut words: Vec<&str> = list(rule.get("words"))
            .filter_map(Data::as_str)
            .map(str::trim)
            .filter(|word| !word.is_empty())
            .collect();
        // A phrase wins over a word that starts it.
        words.sort_by_key(|word| std::cmp::Reverse(word.chars().count()));
        let pattern = match rule.get("pattern").as_str() {
            Some(pattern) => pattern.to_owned(),
            None if words.is_empty() => return Ok(None),
            None => {
                let words: Vec<_> = words
                    .into_iter()
                    .map(|word| {
                        // A boundary only makes sense beside a letter, a digit or `_`.
                        let edge = |c: Option<char>| match c {
                            Some(c) if c.is_alphanumeric() || c == '_' => r"\b",
                            _ => "",
                        };
                        let start = edge(word.chars().next());
                        let end = edge(word.chars().next_back());
                        let parts: Vec<_> = word.split_whitespace().map(regex::escape).collect();
                        format!(r"{start}{}{end}", parts.join(r"\s+"))
                    })
                    .collect();
                words.join("|")
            }
        };
        let pattern = RegexBuilder::new(&pattern)
            .case_insensitive(!rule.get("caseSensitive").as_bool().unwrap_or(false))
            .size_limit(4 << 20)
            .build()
            .map_err(|error| format!("bad text rule: {error}"))?;
        Ok(Some(Self {
            pattern,
            with: rule.get("with").as_str().unwrap_or("•").to_owned(),
            each: rule.get("each").as_bool().unwrap_or(false),
            keep_first: rule.get("keepFirst").as_bool().unwrap_or(false),
            keep_last: rule.get("keepLast").as_bool().unwrap_or(false),
        }))
    }

    pub fn apply<'a>(&self, text: &'a str) -> Cow<'a, str> {
        self.pattern.replace_all(text, |found: &regex::Captures| {
            if self.each {
                self.mask(&found[0])
            } else {
                self.with.clone()
            }
        })
    }

    fn mask(&self, words: &str) -> String {
        let mut out = String::with_capacity(words.len());
        let mut chars = words.chars().peekable();
        let mut before = ' ';
        while let Some(c) = chars.next() {
            let first = before.is_whitespace();
            let last = chars.peek().is_none_or(|next| next.is_whitespace());
            before = c;
            if c.is_whitespace() || (self.keep_first && first) || (self.keep_last && last) {
                out.push(c);
            } else {
                out.push_str(&self.with);
            }
        }
        out
    }
}

pub fn text_rules(rules: &Data) -> Result<Vec<TextRule>, String> {
    list(rules)
        .filter_map(|rule| TextRule::parse(rule).transpose())
        .collect()
}

/// Removes query parameters from links.
#[derive(Clone, Debug)]
pub struct LinkRule(Rc<Link>);

/// Rule lists are long and most sessions need few of them, so each pattern compiles on first use.
/// One that Rust cannot read, such as a look-ahead, matches nothing.
#[derive(Debug)]
struct Link {
    /// `None` applies to every link.
    url: Option<Pattern>,
    params: Option<Pattern>,
    except: Vec<Pattern>,
    /// Parts of the address to cut out.
    cut: Vec<Pattern>,
}

#[derive(Debug)]
struct Pattern {
    source: String,
    built: OnceCell<Option<Regex>>,
}

impl Pattern {
    fn new(source: String) -> Self {
        Self {
            source,
            built: OnceCell::new(),
        }
    }

    fn get(&self) -> Option<&Regex> {
        let build = || {
            RegexBuilder::new(&self.source)
                .case_insensitive(true)
                .size_limit(4 << 20)
                .build()
                .ok()
        };
        self.built.get_or_init(build).as_ref()
    }

    fn is_match(&self, text: &str) -> bool {
        self.get().is_some_and(|pattern| pattern.is_match(text))
    }
}

impl LinkRule {
    /// Reads `{ url?, params?, except?, cut? }`.
    fn parse(rule: &Data) -> Self {
        let patterns = |key: &str| -> Vec<_> {
            list(rule.get(key))
                .filter_map(|pattern| Some(Pattern::new(pattern.as_str()?.to_owned())))
                .collect()
        };
        let params: Vec<_> = list(rule.get("params")).filter_map(Data::as_str).collect();
        Self(Rc::new(Link {
            url: rule
                .get("url")
                .as_str()
                .map(str::to_owned)
                .map(Pattern::new),
            params: (!params.is_empty())
                .then(|| Pattern::new(format!("^(?:{})$", params.join("|")))),
            except: patterns("except"),
            cut: patterns("cut"),
        }))
    }

    fn applies(&self, url: &str) -> bool {
        self.0.url.as_ref().is_none_or(|only| only.is_match(url))
            && !self.0.except.iter().any(|except| except.is_match(url))
    }
}

pub fn link_rules(rules: &Data) -> Vec<LinkRule> {
    list(rules).map(LinkRule::parse).collect()
}

/// The link without the parameters that the rules remove.
pub fn clean_link<'a>(url: &'a str, rules: &[LinkRule]) -> Cow<'a, str> {
    let rules: Vec<_> = rules.iter().filter(|rule| rule.applies(url)).collect();
    let mut out = Cow::Borrowed(url);
    for pattern in rules.iter().flat_map(|rule| &rule.0.cut) {
        if let Some(Cow::Owned(cut)) = pattern.get().map(|pattern| pattern.replace_all(&out, "")) {
            out = Cow::Owned(cut);
        }
    }
    let Some(kept) = drop_params(&out, &rules) else {
        return out;
    };
    Cow::Owned(kept)
}

/// The link without the named parameters, or `None` where it had none of them.
fn drop_params(url: &str, rules: &[&LinkRule]) -> Option<String> {
    let (base, rest) = url.split_once('?')?;
    let (query, fragment) = match rest.split_once('#') {
        Some((query, fragment)) => (query, Some(fragment)),
        None => (rest, None),
    };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|pair| {
            let name = pair.split('=').next().unwrap_or(pair);
            !rules
                .iter()
                .filter_map(|rule| rule.0.params.as_ref())
                .any(|params| params.is_match(name))
        })
        .collect();
    let kept = kept.join("&");
    if kept == query {
        return None;
    }
    let mut out = base.to_owned();
    if !kept.is_empty() {
        out.push('?');
        out.push_str(&kept);
    }
    if let Some(fragment) = fragment {
        out.push('#');
        out.push_str(fragment);
    }
    Some(out)
}

/// Cleans every link in text that a person typed.
pub fn clean_links<'a>(text: &'a str, rules: &[LinkRule]) -> Cow<'a, str> {
    if rules.is_empty() || !text.contains("://") {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    for word in text.split_inclusive(char::is_whitespace) {
        let end = word.trim_end().len();
        let start = word.find("http").unwrap_or(end);
        out.push_str(&word[..start]);
        out.push_str(&clean_link(&word[start..end], rules));
        out.push_str(&word[end..]);
    }
    Cow::Owned(out)
}

/// The items of a JavaScript array.
pub fn list(data: &Data) -> impl Iterator<Item = &Data> {
    match data {
        Data::List(items) => items.as_slice(),
        _ => &[],
    }
    .iter()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn rule(value: serde_json::Value) -> TextRule {
        TextRule::parse(&Data::from_json(&value)).unwrap().unwrap()
    }

    #[test]
    fn words_match_whole_words_only() {
        let rule = rule(json!({"words": ["ass", "c++"], "with": "*", "each": true}));
        assert_eq!(rule.apply("Ass class C++ c"), "*** class *** c");
    }

    #[test]
    fn a_mask_keeps_spaces_and_the_letters_it_is_told_to() {
        let words = json!(["big", "big job"]);
        let rule = rule(json!({"words": words, "with": "*", "each": true, "keepFirst": true}));
        assert_eq!(rule.apply("a Big  job"), "a B**  j**");
        assert_eq!(rule.apply("big jobs"), "b** jobs");
    }

    #[test]
    fn a_rule_without_words_does_nothing() {
        assert!(
            TextRule::parse(&Data::from_json(&json!({"words": [" "]})))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn links_lose_only_the_named_parameters() {
        let rules = link_rules(&Data::from_json(&json!([
            {"params": ["utm_\\w+", "fbclid"]},
            {"url": "^https?://(\\w+\\.)?example\\.com", "params": ["ref"], "except": ["/keep"],
             "cut": ["/ref=[^/?]*"]},
            {"url": "(?=look-ahead)", "params": [".*"]},
        ])));
        assert_eq!(
            clean_link("https://example.com/a/ref=x_1?ref=2&b=1", &rules),
            "https://example.com/a?b=1"
        );
        assert_eq!(
            clean_link("https://example.com/keep?ref=2", &rules),
            "https://example.com/keep?ref=2"
        );
        assert_eq!(
            clean_links("see https://a.b/x?utm_source=q&id=1&ref=2#top ok?", &rules),
            "see https://a.b/x?id=1&ref=2#top ok?"
        );
        assert_eq!(
            clean_link("https://www.example.com/?ref=1", &rules),
            "https://www.example.com/"
        );
        assert_eq!(
            clean_link("https://a.b/?x_utm_y=1", &rules),
            "https://a.b/?x_utm_y=1"
        );
    }
}
