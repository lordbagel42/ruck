//! Slack's standard emoji shortcodes, from `iamcal/emoji-data` (MIT), which Slack also uses.

use std::sync::LazyLock;

use rustc_hash::FxHashMap;

pub struct Emoji {
    pub glyph: &'static str,
    pub skins: bool,
    pub category: &'static str,
    /// Every shortcode; the first is the usual one.
    pub names: Vec<&'static str>,
}

static TABLE: LazyLock<(Vec<Emoji>, FxHashMap<&'static str, u16>)> = LazyLock::new(|| {
    let mut all = Vec::with_capacity(2000);
    let mut by_name = FxHashMap::default();
    for line in include_str!("../data/emoji.tsv").lines() {
        let mut columns = line.split('\t');
        let (Some(glyph), Some(skins), Some(category), Some(names)) = (
            columns.next(),
            columns.next(),
            columns.next(),
            columns.next(),
        ) else {
            continue;
        };
        let names: Vec<_> = names.split(' ').collect();
        for name in &names {
            by_name.insert(*name, all.len() as u16);
        }
        all.push(Emoji {
            glyph,
            skins: skins == "1",
            category,
            names,
        });
    }
    (all, by_name)
});

/// Every standard emoji in picker order.
pub fn all() -> &'static [Emoji] {
    &TABLE.0
}

/// The glyph for a shortcode without colons. `wave::skin-tone-3` applies a skin tone.
pub fn unicode(shortcode: &str) -> Option<String> {
    let (name, tone) = match shortcode.split_once("::skin-tone-") {
        Some((name, tone)) => (name, tone.parse::<u32>().ok()),
        None => (shortcode, None),
    };
    let emoji = &TABLE.0[*TABLE.1.get(name)? as usize];
    let tone = tone
        .filter(|tone| emoji.skins && (2..=6).contains(tone))
        .and_then(|tone| char::from_u32(0x1F3FB + tone - 2));
    let Some(tone) = tone else {
        return Some(emoji.glyph.to_owned());
    };
    let mut out = String::with_capacity(emoji.glyph.len() + 4);
    let mut chars = emoji.glyph.chars();
    out.extend(chars.next());
    out.push(tone);
    // A tone replaces the emoji-presentation selector.
    out.extend(chars.skip_while(|c| *c == '\u{FE0F}'));
    Some(out)
}

/// Replaces `:shortcode:` with glyphs and leaves unknown names as they are.
pub fn replace_shortcodes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find(':') {
        let after = &rest[open + 1..];
        match after
            .find(':')
            .and_then(|end| unicode(&after[..end]).map(|glyph| (end, glyph)))
        {
            Some((end, glyph)) => {
                out.push_str(&rest[..open]);
                out.push_str(&glyph);
                rest = &after[end + 1..];
            }
            None => {
                out.push_str(&rest[..=open]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skin_tones() {
        assert_eq!(unicode("wave").as_deref(), Some("👋"));
        assert_eq!(unicode("wave::skin-tone-3").as_deref(), Some("👋🏼"));
        assert_eq!(unicode("rocket::skin-tone-3").as_deref(), Some("🚀"));
        assert_eq!(unicode("not-an-emoji"), None);
    }

    #[test]
    fn shortcodes_in_text() {
        assert_eq!(
            replace_shortcodes("at 10:30 :tada: :nope: a:b"),
            "at 10:30 🎉 :nope: a:b"
        );
    }
}
