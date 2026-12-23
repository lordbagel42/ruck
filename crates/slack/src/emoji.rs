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

/// The standard emoji with this shortcode, which has no colons and no skin tone.
pub fn get(name: &str) -> Option<&'static Emoji> {
    let (all, by_name) = &*TABLE;
    by_name.get(name).map(|at| &all[*at as usize])
}

/// Splits `wave::skin-tone-3` into the name and the tone, from 2 to 6.
pub fn split_tone(shortcode: &str) -> (&str, Option<u8>) {
    match shortcode.split_once("::skin-tone-") {
        Some((name, tone)) => (name, tone.parse().ok()),
        None => (shortcode, None),
    }
}

/// The shortcode with a skin tone, where the emoji has skin tones and no tone yet.
pub fn with_tone(name: &str, tone: u8) -> String {
    match get(name).filter(|emoji| emoji.skins && (2..=6).contains(&tone)) {
        Some(_) => format!("{name}::skin-tone-{tone}"),
        None => name.to_owned(),
    }
}

/// The shortcode of the emoji that `text` starts with, and its length in bytes.
fn glyph_at(text: &str) -> Option<(usize, String)> {
    static BY_GLYPH: LazyLock<FxHashMap<String, u16>> = LazyLock::new(|| {
        let bare = |emoji: &Emoji| emoji.glyph.replace('\u{FE0F}', "");
        let all = all().iter().enumerate();
        all.map(|(at, emoji)| (bare(emoji), at as u16)).collect()
    });
    let first = text.chars().next()?;
    // Digits, `#` and `*` start a keycap. Every other emoji starts past the arrows.
    let keycap =
        matches!(first, '0'..='9' | '#' | '*') && text[1..].starts_with(['\u{FE0F}', '\u{20E3}']);
    if (first as u32) < 0x2190 && !keycap && !matches!(first, '©' | '®' | '‼' | '⁉' | '™' | 'ℹ')
    {
        return None;
    }
    let mut glyph = String::new();
    let mut tone = None;
    let mut found = None;
    for (at, c) in text.char_indices().take(12) {
        match c {
            '\u{FE0F}' => {}
            '\u{1F3FB}'..='\u{1F3FF}' if at > 0 => tone = Some(c as u32 - 0x1F3FB + 2),
            _ => glyph.push(c),
        }
        if let Some(emoji) = BY_GLYPH.get(&glyph) {
            found = Some((at + c.len_utf8(), &all()[*emoji as usize], tone));
        }
    }
    let (end, emoji, tone) = found?;
    let name = emoji.names[0];
    Some(match tone.filter(|_| emoji.skins) {
        Some(tone) => (end, format!("{name}::skin-tone-{tone}")),
        None => (end, name.to_owned()),
    })
}

/// The shortcode for the ID that Slack counts an emoji by: `Eyay` for a custom one, and
/// `E1f44b-1f3fb` for a standard one with the code points of its glyph.
pub fn from_id(id: &str) -> Option<String> {
    let id = id.strip_prefix('E')?;
    let points = id.split('-').map(|point| u32::from_str_radix(point, 16));
    let glyph: Option<String> = points.map(|point| char::from_u32(point.ok()?)).collect();
    let name = glyph.and_then(|glyph| {
        let (end, name) = glyph_at(&glyph)?;
        (end == glyph.len()).then(|| split_tone(&name).0.to_owned())
    });
    Some(name.unwrap_or_else(|| id.to_owned()))
}

/// Splits text at its emoji. `Err` holds the shortcode of an emoji, `Ok` the text between two.
pub fn split_glyphs(text: &str) -> Vec<Result<&str, String>> {
    let mut out = Vec::new();
    let (mut plain, mut at) = (0, 0);
    while let Some(c) = text[at..].chars().next() {
        match glyph_at(&text[at..]).filter(|_| !text.is_ascii()) {
            Some((len, name)) => {
                if at > plain {
                    out.push(Ok(&text[plain..at]));
                }
                out.push(Err(name));
                at += len;
                plain = at;
            }
            None => at += c.len_utf8(),
        }
    }
    if plain < text.len() {
        out.push(Ok(&text[plain..]));
    }
    out
}

/// The glyph for a shortcode without colons. `wave::skin-tone-3` applies a skin tone.
pub fn unicode(shortcode: &str) -> Option<String> {
    let (name, tone) = split_tone(shortcode);
    let emoji = get(name)?;
    let tone = tone
        .filter(|tone| emoji.skins && (2..=6).contains(tone))
        .and_then(|tone| char::from_u32(0x1F3FB + u32::from(tone) - 2));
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

    #[test]
    fn glyphs_split_from_text() {
        let names = |text| {
            let parts = split_glyphs(text).into_iter();
            parts
                .map(|part| part.map_or_else(|name| format!(":{name}:"), str::to_owned))
                .collect::<String>()
        };
        assert_eq!(
            names("hi 👋🏼, 1 → 2 🎉🎉"),
            "hi :wave::skin-tone-3:, 1 → 2 :tada::tada:"
        );
        assert_eq!(names("❤️ #1 1️⃣"), ":heart: #1 :one:");
        assert_eq!(names("👩‍💻 über"), ":female-technologist: über");
        // Every emoji that the picker inserts must come back as itself.
        for emoji in all() {
            let [Err(name)] = &split_glyphs(emoji.glyph)[..] else {
                panic!("{} does not split", emoji.names[0]);
            };
            assert_eq!(unicode(name).as_deref(), Some(emoji.glyph));
        }
    }
}
