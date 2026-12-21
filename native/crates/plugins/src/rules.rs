//! Text and link rules. Plugins describe them as data and Rust applies them, because a pattern in
//! JavaScript costs more than twenty times as much per message.

use std::borrow::Cow;

use regex::{Regex, RegexBuilder};
use rune_psychoscript::Data;

/// Replaces text in messages.
#[derive(Clone, Debug)]
pub struct TextRule {
    pattern: Regex,
    with: String,
    /// Writes `with` once for each character it replaces.
    each: bool,
}

impl TextRule {
    /// Reads `{ words | pattern, with?, each?, caseSensitive? }`.
    pub fn parse(rule: &Data) -> Result<Option<Self>, String> {
        let words: Vec<&str> = list(rule.get("words"))
            .filter_map(Data::as_str)
            .map(str::trim)
            .filter(|word| !word.is_empty())
            .collect();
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
                        format!("{start}{}{end}", regex::escape(word))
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
        }))
    }

    pub fn apply<'a>(&self, text: &'a str) -> Cow<'a, str> {
        self.pattern.replace_all(text, |found: &regex::Captures| {
            if self.each {
                self.with.repeat(found[0].chars().count())
            } else {
                self.with.clone()
            }
        })
    }
}

pub fn text_rules(rules: &Data) -> Result<Vec<TextRule>, String> {
    list(rules)
        .filter_map(|rule| TextRule::parse(rule).transpose())
        .collect()
}

/// Removes query parameters from links.
#[derive(Clone, Debug)]
pub struct LinkRule {
    /// `None` applies to every link.
    url: Option<Regex>,
    params: Regex,
}

impl LinkRule {
    fn parse(rule: &Data) -> Result<Self, String> {
        let build = |pattern: &str| {
            RegexBuilder::new(pattern)
                .case_insensitive(true)
                .build()
                .map_err(|error| format!("bad link rule: {error}"))
        };
        let params: Vec<_> = list(rule.get("params")).filter_map(Data::as_str).collect();
        Ok(Self {
            url: rule.get("url").as_str().map(build).transpose()?,
            params: build(&format!("^(?:{})$", params.join("|")))?,
        })
    }
}

pub fn link_rules(rules: &Data) -> Result<Vec<LinkRule>, String> {
    list(rules).map(LinkRule::parse).collect()
}

/// The link without the parameters that the rules remove.
pub fn clean_link<'a>(url: &'a str, rules: &[LinkRule]) -> Cow<'a, str> {
    let Some((base, rest)) = url.split_once('?') else {
        return Cow::Borrowed(url);
    };
    let rules: Vec<_> = rules
        .iter()
        .filter(|rule| {
            rule.url
                .as_ref()
                .is_none_or(|pattern| pattern.is_match(url))
        })
        .collect();
    let (query, fragment) = match rest.split_once('#') {
        Some((query, fragment)) => (query, Some(fragment)),
        None => (rest, None),
    };
    let kept: Vec<&str> = query
        .split('&')
        .filter(|pair| {
            let name = pair.split('=').next().unwrap_or(pair);
            !rules.iter().any(|rule| rule.params.is_match(name))
        })
        .collect();
    let kept = kept.join("&");
    if kept == query {
        return Cow::Borrowed(url);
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
    Cow::Owned(out)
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
            {"url": "^https?://(\\w+\\.)?example\\.com", "params": ["ref"]},
        ])))
        .unwrap();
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
