//! The check of what the user writes: the languages, the user's own words, and the menu of a text
//! field. The system does the check itself, on Linux with the installed Hunspell dictionaries.

use std::ops::Range;

use rune::{
    Block, Cx, El, FieldMenuRequest, Label, Mark, PopupEntry, PopupMenu, TextEdit, Tx, col, spell,
    text,
};

use crate::menus::{self, Item, Row};
use crate::state::State;
use crate::{keys, theme, ui};

/// The item of the menu that keeps a word. The name is Rune's.
const LEARN: &str = "learn-spelling";
const MOST_WORDS: usize = 2000;

#[derive(Default)]
pub struct Ui {
    /// The wrong word under the open menu.
    word: Option<String>,
    /// The dictionaries of this computer, once the user looked at the preferences.
    known: Vec<String>,
}

/// Tells the system what the user chose. Reads no dictionary.
pub fn start(s: &State) {
    rune::set_labels(|label| {
        Some(match label {
            Label::LearnSpelling => "Add to dictionary".into(),
            Label::NoGuesses => "No suggestions".into(),
            Label::SelectAll => "Select all".into(),
            _ => return None,
        })
    });
    spell::set_languages(&s.prefs.languages);
    // Windows and macOS keep these words themselves, for all programs.
    if cfg!(target_os = "linux") {
        s.prefs.words.iter().for_each(|word| spell::learn(word));
    }
}

/// Binds a field to its text, and checks what the user writes in it.
pub fn field(
    s: &State,
    input: El,
    edit: &TextEdit,
    of: impl for<'a> Fn(&'a mut State) -> Option<&'a mut TextEdit> + Clone + 'static,
) -> El {
    let input = input.on_edit_opt(of.clone());
    if !s.prefs.spellcheck {
        return input;
    }
    let word = move |s: &mut State, range: Option<(usize, usize)>| {
        let (from, to) = range?;
        Some(of(s)?.text.get(from..to)?.to_owned())
    };
    input
        .spellcheck(true)
        .spellcheck_skip(no_words(edit))
        .field_menu(
            move |s: &mut State, at, menu| {
                s.spelling.word = word(s, at.misspelled_word());
                menu
            },
            |_, _, _, _| {},
        )
}

/// The parts of a text that no dictionary knows: code and addresses.
fn no_words(edit: &TextEdit) -> Vec<Range<usize>> {
    let marks = edit.marks().iter();
    let code = marks.filter(|one| one.mark == Mark::Code);
    let mut out: Vec<_> = code.map(|one| one.range()).collect();
    if edit.blocks().contains(&Block::Code) {
        let lines = edit.paragraphs().into_iter();
        out.extend(
            lines
                .filter(|line| line.block == Block::Code)
                .map(|line| line.range),
        );
    }
    let text = edit.text.as_str();
    if text.contains(['/', '@', '.', '_', ':']) {
        let mut at = 0;
        for word in text.split_inclusive(char::is_whitespace) {
            let inside = word.trim_end().trim_end_matches(['.', ':', ')', ',']);
            let strange = |(at, c): (usize, char)| match c {
                '/' => inside.contains("//") || inside.starts_with(['/', '.', '~']),
                '.' | '@' | '_' => at > 0,
                ':' => at == 0,
                _ => false,
            };
            if inside.char_indices().any(strange) {
                out.push(at..at + inside.len());
            }
            at += word.len();
        }
    }
    out
}

/// Opens the menu of a text field, where the system has none for it.
pub fn open_menu(s: &mut State, request: FieldMenuRequest, tx: &mut Tx) {
    let at = request.point();
    let rows = rows(request.menu());
    menus::show(s, rows, [at.x, at.y], tx);
    menus::width(s, 220.0);
    menus::over(s);
}

fn rows(menu: &PopupMenu) -> Vec<Row> {
    let row = |entry: &PopupEntry| {
        let PopupEntry::Item(item) = entry else {
            return Row::Line;
        };
        let id = item.id().to_owned();
        let keys = match &*id {
            "cut" => "X",
            "copy" => "C",
            "paste" => "V",
            "select-all" => "A",
            _ => "",
        };
        let row = Item::plain(item.title(), move |s, tx| {
            if id == LEARN {
                keep(s);
            }
            tx.resolve_field_menu(Some(&id));
        })
        .off(!item.is_enabled());
        match keys {
            "" => row,
            keys => row.keys(keys::name(keys)),
        }
        .into()
    };
    menu.entries().iter().map(row).collect()
}

/// Keeps the word for the next start.
fn keep(s: &mut State) {
    let words = &mut s.prefs.words;
    if let Some(word) = s.spelling.word.take()
        && words.len() < MOST_WORDS
        && !words.contains(&word)
    {
        words.push(word);
    }
}

// ---- preferences ----

/// Looks for the dictionaries. The preferences ask for it when they open.
pub fn ask(s: &mut State) {
    s.spelling.known = spell::available_languages();
}

pub fn languages(s: &State, _: &mut Cx<State>) -> El {
    if !s.prefs.spellcheck {
        return col();
    }
    let words = |words: &str| {
        text(words)
            .font(theme::BODY)
            .color(theme::muted())
            .w_full()
            .wrap()
    };
    let out = col().w_full().pt(8.0).gap(8.0).items_start();
    if keys::MAC {
        return out.child(words("macOS finds the language of each text itself."));
    }
    if s.spelling.known.is_empty() {
        return out.child(words(
            "This computer has no dictionaries. Install one, such as the package hunspell-en-us, and start Taut Native again.",
        ));
    }
    let on = spell::languages();
    let names: Vec<String> = on.iter().map(|tag| spell::language_name(tag)).collect();
    out.child(words("Check spelling in these languages:"))
        .child(ui::drop_pill("languages", &names.join(", ")).on_press(
            |s: &mut State, tx: &mut Tx| {
                menus::show_ticks(s, language_rows, "languages", rune::Align::Start, tx);
            },
        ))
}

fn language_rows(s: &State) -> Vec<Row> {
    let on = spell::languages();
    let row = |tag: &String| {
        let (is_on, next) = (on.contains(tag), tag.clone());
        let mut next = match is_on {
            true => on.iter().filter(|one| **one != next).cloned().collect(),
            false => [&on[..], &[next]].concat(),
        };
        next.sort_unstable();
        // The last one stays. The box above it stops the check.
        let last = is_on && on.len() == 1;
        Item::plain(spell::language_name(tag), move |s, _| {
            spell::set_languages(&next);
            s.prefs.languages.clone_from(&next);
        })
        .tick(is_on)
        .off(last)
        .into()
    };
    s.spelling.known.iter().map(row).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_and_code_are_no_words() {
        let skipped = |text: &str| -> Vec<String> {
            let ranges = no_words(&TextEdit::new(text)).into_iter();
            ranges.map(|range| text[range].to_owned()).collect()
        };
        assert_eq!(
            skipped("Look (at) https://exmple.org/abc. Then: mail adda@exmple.org, ok."),
            ["https://exmple.org/abc", "adda@exmple.org"]
        );
        assert_eq!(skipped("either/or, and that. Größe:"), Vec::<String>::new());
        assert_eq!(
            skipped("run ~/bin/tset main.rs :tada: 3:4"),
            ["~/bin/tset", "main.rs", ":tada"]
        );
    }
}
