//! Edits a canvas in the real window and reads back what the server has.

use rune::{Key, Mods};
use taut_slack::Id;
use taut_slack::canvas;

use super::{Spot, open_page};
use crate::testing::Window;

struct Page {
    window: Window,
    id: Id,
}

impl Page {
    fn new() -> Self {
        let mut window = Window::new();
        let id = super::first(&window.rt.state);
        let open = id.clone();
        window.run(move |s, tx| open_page(s, &open, tx));
        let shown = id.clone();
        window.until("the canvas opens", move |s| {
            s.canvas.docs.contains_key(&shown)
        });
        Self { window, id }
    }

    /// Puts the caret at the end of the part with this text.
    fn at(&mut self, text: &str) {
        let doc = &self.window.rt.state.canvas.docs[&self.id];
        let part = doc.parts.iter().find(|part| part.edit.text == text);
        let part = part.unwrap_or_else(|| panic!("no part {text:?} in {:?}", self.texts()));
        let spot = Spot::new(&self.id, part.key);
        self.window.run(move |s, tx| {
            let edit = s.canvas.edit_mut(&spot).unwrap();
            edit.set_caret(edit.text.len());
            s.canvas.last = Some(spot.clone());
            tx.focus(spot.key(), false);
        });
    }

    fn texts(&self) -> Vec<String> {
        let doc = &self.window.rt.state.canvas.docs[&self.id];
        doc.parts
            .iter()
            .map(|part| part.edit.text.clone())
            .collect()
    }

    /// The canvas as the server has it, once everything is saved.
    fn saved(&mut self) -> String {
        let id = self.id.clone();
        self.window.until("the canvas is saved", |s| {
            let doc = &s.canvas.docs[&id];
            !doc.saving && doc.due.is_none()
        });
        let mock = self.window.rt.state.mock.as_ref().unwrap();
        let html = mock.canvas(&self.id).unwrap();
        let blocks = canvas::parse(&html);
        // The window must agree with the server.
        let doc = &self.window.rt.state.canvas.docs[&self.id];
        let shown: Vec<_> = doc.parts.iter().filter(|part| !part.is_blank()).collect();
        let there: Vec<_> = blocks
            .iter()
            .filter(|block| block.kind != canvas::Kind::Text || !block.text.is_empty())
            .collect();
        assert_eq!(shown.len(), there.len(), "{:?}", self.texts());
        canvas::join(&blocks)
    }
}

#[test]
fn writes_and_saves() {
    let mut page = Page::new();
    page.at("Clone the repository");
    page.window.write(" first");
    page.window.press(Key::Enter);
    page.window.write("Then *rest*");
    page.window.press(Key::Enter);
    page.window.press(Key::Enter);
    page.window.write("## Next");
    page.window.press(Key::Enter);
    page.window.write("[] try it");
    page.window.press(Key::Enter);
    page.window.write("and again");
    let saved = page.saved();
    let expected = "1. Clone the repository first\n1. Then **rest**\n\n## Next\n\n- [ ] try it\n- [ ] and again";
    let numbered = saved.replace("2. Then", "1. Then");
    assert!(numbered.contains(expected), "{saved}");

    // The new parts have IDs now, so they change in place.
    page.at("and again");
    page.window.write("!");
    page.window.press(Key::Tab);
    let saved = page.saved();
    assert!(
        saved.contains("- [ ] try it\n    - [ ] and again!"),
        "{saved}"
    );
    assert_eq!(saved.matches("again").count(), 1, "{saved}");
}

#[test]
fn removes_joins_and_formats() {
    let mut page = Page::new();
    page.at("One idea in each");
    page.window.press(Key::Home);
    // Out of the nested list, out of the list, then up into the item above.
    for _ in 0..3 {
        page.window.press(Key::Backspace);
    }
    let saved = page.saved();
    assert!(
        saved.contains("- **Small** changesOne idea in each\n"),
        "{saved}"
    );

    page.at("Measure the scroll");
    let spot = page.window.rt.state.canvas.last.clone().unwrap();
    page.window.click(&format!("{}-check", spot.key()));
    let saved = page.saved();
    assert!(saved.contains("- [x] Measure the scroll"), "{saved}");
}

#[test]
fn a_change_by_somebody_else_keeps_what_the_user_writes() {
    let mut page = Page::new();
    page.at("Measure the scroll");
    page.window.write(" twice");
    let mock = page.window.rt.state.mock.as_ref().unwrap();
    mock.edit_canvas(
        &page.id,
        "Ask in public, answer in threads.",
        "> Ask in public.",
    );
    let id = page.id.clone();
    page.window.run(move |s, _| super::load(s, &id));
    page.window.until("the other change shows", |s| {
        let doc = s.canvas.docs.values().next().unwrap();
        doc.parts
            .iter()
            .any(|part| part.edit.text == "Ask in public.")
    });
    let saved = page.saved();
    assert!(saved.contains("- [ ] Measure the scroll twice"), "{saved}");
    assert!(saved.contains("> Ask in public."), "{saved}");
}

#[test]
fn the_slash_menu_and_arrows() {
    let mut page = Page::new();
    page.at("Ask in public, answer in threads.");
    page.window.press(Key::Enter);
    page.window.press(Key::Backspace);
    page.window.write("/tab");
    page.window.press(Key::Enter);
    page.window.write("a");
    page.window.press(Key::Tab);
    page.window.write("b");
    let saved = page.saved();
    assert!(saved.contains("|a|b||"), "{saved}");
    page.window.press_with(
        Key::Tab,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    page.window.write("c");
    let saved = page.saved();
    assert!(saved.contains("|ac|b||"), "{saved}");
}
