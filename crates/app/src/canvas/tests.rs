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

fn held(shift: bool, ctrl: bool) -> Mods {
    Mods {
        shift,
        ctrl,
        ..Mods::default()
    }
}

impl Page {
    fn ctrl(&mut self, key: char) {
        self.window.press_with(Key::Command(key), held(false, true));
    }

    fn spot(&self, text: &str) -> Spot {
        let doc = &self.window.rt.state.canvas.docs[&self.id];
        let part = doc.parts.iter().find(|part| part.edit.text == text);
        Spot::new(&self.id, part.expect(text).key)
    }
}

#[test]
fn a_selection_goes_over_paragraphs() {
    let mut page = Page::new();
    let before = page.texts();
    let place = |text: &str| before.iter().position(|it| it == text).unwrap();
    let (first, last) = (place("Clone the repository"), place("Measure the scroll"));
    page.at("Clone the repository");
    page.window.press(Key::Home);
    while super::range::of(&page.window.rt.state, &page.id).is_none_or(|ends| ends.last < last) {
        page.window.press_with(Key::Down, held(true, false));
    }
    page.ctrl('c');
    let (copied, blocks) = page.window.rt.state.canvas.copied.clone().unwrap();
    assert!(copied.starts_with("1. Clone the repository\n"), "{copied}");
    assert_eq!(blocks.len(), last - first + 1);

    page.window.press(Key::Backspace);
    assert_eq!(page.texts().len(), before.len() - (last - first));
    let saved = page.saved();
    assert!(!saved.contains("Clone the repository"), "{saved}");
    // One step brings everything back, also on the server.
    page.ctrl('z');
    assert_eq!(page.texts(), before);
    let saved = page.saved();
    assert!(saved.contains("Clone the repository"), "{saved}");
    assert!(saved.contains("Measure the scroll"), "{saved}");
}

#[test]
fn typing_and_formats_take_the_whole_selection() {
    let mut page = Page::new();
    let before = page.texts();
    page.at("Clone the repository");
    page.window.press(Key::Home);
    let start = before.iter().position(|it| it == "Clone the repository");
    let (start, next) = (start.unwrap(), before[start.unwrap() + 1].clone());
    page.window.press_with(Key::Down, held(true, false));
    page.window.press_with(Key::Down, held(true, false));
    page.ctrl('b');
    let saved = page.saved();
    assert!(saved.contains("**Clone the repository**"), "{saved}");
    page.window.write("x");
    let now = page.texts();
    assert_eq!(now.len(), before.len() - 1, "{now:?}");
    assert!(now[start].starts_with('x'), "{:?}", now[start]);
    assert!(!now.contains(&next), "{now:?}");
    page.window.write("y");
    assert!(page.texts()[start].starts_with("xy"));
    page.ctrl('z');
    page.ctrl('z');
    assert_eq!(page.texts(), before);
    page.saved();
}

#[test]
fn a_paste_brings_blocks() {
    let mut page = Page::new();
    page.at("Ask in public, answer in threads.");
    let spot = page.window.rt.state.canvas.last.clone().unwrap();
    let html = "<h2>Plan</h2><ul><li>one</li><li>two</li></ul>";
    let content = rune::ClipboardContent::new("Plan\none\ntwo").with_html(html);
    page.window.run(move |s, tx| {
        assert!(super::range::paste(s, &spot, &content, tx));
    });
    page.window.write("!");
    let saved = page.saved();
    assert!(saved.contains("## Plan\n\n- one\n- two!"), "{saved}");
}

#[test]
fn a_table_gets_rows_and_columns_and_a_block_moves() {
    use super::blocks::{Change, reshape, step};
    let mut page = Page::new();
    let doc = &page.window.rt.state.canvas.docs[&page.id];
    let table = doc.parts.iter().find(|part| !part.cells.is_empty());
    let table = Spot {
        cell: Some((1, 1)),
        ..Spot::new(&page.id, table.unwrap().key)
    };
    let at = table.clone();
    page.window
        .run(move |s, tx| reshape(s, &at, Change::AddRow(2), tx));
    page.window.write("new");
    let saved = page.saved();
    assert!(saved.contains("||new||\n"), "{saved}");
    let at = table.clone();
    page.window
        .run(move |s, tx| reshape(s, &at, Change::DeleteColumn(1), tx));
    let saved = page.saved();
    assert!(saved.contains("|Area|State|\n"), "{saved}");
    assert_eq!(saved.matches("|Area|").count(), 1, "{saved}");

    let heading = page.spot("Who does what");
    page.window.run(move |s, tx| step(s, &heading, true, tx));
    let texts = page.texts();
    let at = texts.iter().position(|text| text == "Who does what");
    assert!(texts[at.unwrap() + 1].starts_with("fn main"), "{texts:?}");
    let saved = page.saved();
    assert!(saved.contains("## Who does what\n\n```"), "{saved}");
}

#[test]
fn names_complete() {
    let mut page = Page::new();
    page.at("Ask in public, answer in threads.");
    page.window.write(" @ada");
    page.window.until("people are suggested", |s| {
        s.composer.complete_choices() > 0
    });
    page.window.press(Key::Enter);
    let saved = page.saved();
    assert!(saved.contains("threads. ![](@UADA)"), "{saved}");
}

#[test]
fn a_file_goes_in() {
    let mut page = Page::new();
    page.at("Ask in public, answer in threads.");
    let spot = page.window.rt.state.canvas.last.clone().unwrap();
    let source = taut_slack::engine::Source::Bytes(b"hello".as_slice().into());
    page.window.run(move |s, tx| {
        super::files::insert(s, &spot, vec![("notes.txt".into(), source)], tx);
    });
    let id = page.id.clone();
    page.window.until("the file is there", |s| {
        let doc = &s.canvas.docs[&id];
        doc.files.iter().any(|file| file.name == "notes.txt")
    });
    let saved = page.saved();
    assert!(saved.contains("threads.\n\n![](F"), "{saved}");
}

#[test]
fn comments_versions_and_templates() {
    use super::comments;
    use crate::state::{Page as Shown, Pane};
    let mut page = Page::new();
    let id = page.id.clone();
    page.window
        .until("comments load", |s| comments::count(s, &id) == 1);
    let spot = page.spot("Clone the repository");
    page.window.run(move |s, tx| comments::open(s, &spot, tx));
    page.window.until("the thread opens", |s| {
        matches!(s.pane, Some(Pane::Thread { .. }))
    });
    page.window.write("How?");
    page.window.press(Key::Enter);
    page.window
        .until("it is counted", |s| comments::count(s, &id) == 2);

    page.at("Measure the scroll");
    page.window.write(" now");
    page.saved();
    let open = id.clone();
    page.window
        .run(move |s, tx| crate::documents::history::open(s, &open, tx));
    page.window.until("versions load", |s| {
        crate::documents::history::keys(s, &id).len() > 1
    });
    let old = crate::documents::history::keys(&page.window.rt.state, &id).remove(1);
    page.window.click(&old);
    page.window.click("version-restore");
    page.window.click("confirm-ok");
    page.window.until("the old text is back", |s| {
        let doc = &s.canvas.docs[&id];
        doc.parts
            .iter()
            .any(|part| part.edit.text == "Measure the scroll")
    });

    page.window.run(|s, tx| {
        use crate::documents::templates;
        templates::open(s, templates::To::Me, tx);
    });
    page.window.until("templates load", |s| {
        s.canvas
            .docs
            .values()
            .any(|doc| doc.title == "Release checklist")
    });
    page.window.click("template-use");
    page.window.until("the new canvas opens", |s| {
        let Shown::Canvas(new) = &s.page else {
            return false;
        };
        *new != id && s.canvas.title(new) == Some("Release checklist")
    });
}

#[test]
fn callouts_and_columns_hold_what_the_user_writes() {
    let mut page = Page::new();
    page.window.run(super::scenes::boxes);
    page.window.until("the canvas opens", |s| {
        s.canvas.docs.values().any(|doc| doc.title == "Demo night")
    });
    let docs = &page.window.rt.state.canvas.docs;
    let found = docs.iter().find(|(_, doc)| doc.title == "Demo night");
    page.id = found.unwrap().0.clone();

    // A block goes into the box below it, and out again.
    let doors = "Doors open at 19:00. Bring something that moves.";
    for (up, there) in [
        (
            false,
            format!("# Demo night\n\n::: {{.callout}}\n{doors}\n"),
        ),
        (
            true,
            format!("# Demo night\n\n{doors}\n\n::: {{.callout}}\n:bulb:"),
        ),
    ] {
        let doc = &page.window.rt.state.canvas.docs[&page.id];
        let part = doc.parts.iter().find(|part| part.edit.text == doors);
        let spot = Spot::new(&page.id, part.unwrap().key);
        page.window
            .run(move |s, tx| super::blocks::step(s, &spot, up, tx));
        let saved = page.saved();
        assert!(saved.starts_with(&there), "{saved}");
    }

    // Return starts another line in the box, and one more leaves it.
    page.at("Ask Quinn for the spare one");
    page.window.press(Key::Enter);
    page.window.write("Or Leo");
    page.window.press(Key::Enter);
    page.window.press(Key::Enter);
    page.window.write("Inside");
    page.window.press(Key::Enter);
    page.window.press(Key::Enter);
    page.window.write("Outside");
    let saved = page.saved();
    assert!(
        saved.contains("spare one\n- Or Leo\n\nInside\n:::\n\nOutside\n\n::: {.layout}"),
        "{saved}"
    );

    // The first column grows, and the second one stays as it is.
    page.at("Leo: sorting, but wrong");
    page.window.press(Key::Enter);
    page.window.write("Mina: knitting");
    let saved = page.saved();
    assert!(
        saved.contains("but wrong\n- Mina: knitting\n:::\n::: {.column}\n## Games"),
        "{saved}"
    );

    // Two new columns come from the menu.
    page.at("Order pizza");
    page.window.press(Key::Enter);
    page.window.press(Key::Enter);
    page.window.write("/2 col");
    page.window.press(Key::Enter);
    page.window.write("One");
    page.window.press(Key::Down);
    page.window.write("Two");
    let saved = page.saved();
    assert!(
        saved.contains("::: {.layout}\n::: {.column}\nOne\n:::\n::: {.column}\nTwo\n:::\n:::"),
        "{saved}"
    );

    // Backspace in empty columns takes them away.
    page.at("One");
    for _ in 0..3 {
        page.window.press(Key::Backspace);
    }
    page.at("Two");
    for _ in 0..3 {
        page.window.press(Key::Backspace);
    }
    page.window.press(Key::Backspace);
    page.window.write("Plain");
    let saved = page.saved();
    assert!(
        saved.contains("Order pizza\n\nPlain\n\n- [ ] Test"),
        "{saved}"
    );
}

#[test]
fn an_existing_canvas_becomes_a_tab() {
    use crate::channel_tabs;
    use crate::overlay::Overlay;
    let mut window = Window::new();
    let channel = window.rt.state.here().unwrap();
    window.run(channel_tabs::add_existing);
    // Every file shows first, then the canvases, then the ones that Slack finds.
    let shown = |s: &crate::state::State| s.documents.existing.shown();
    window.until("the files load", |s| shown(s).len() > 20);
    window.click("canvas-pick-kind-1");
    window.until("the canvases load", |s| (4..20).contains(&shown(s).len()));
    window.run(|_, tx| tx.focus("canvas-pick-search", false));
    window.write("demo");
    window.until("Slack answers the search", |s| shown(s).len() == 1);
    let (id, name) = shown(&window.rt.state).remove(0);
    assert_eq!(name, "Demo night");
    window.click(&format!("canvas-pick-{id}"));
    window.click("canvas-pick-insert");
    let asks = |s: &crate::state::State| matches!(s.overlay, Some(Overlay::CanvasShare));
    assert!(asks(&window.rt.state));
    window.click("canvas-tab-level");
    window.click("menu-0-2");
    window.click("canvas-tab-ok");
    window.until("the tab shows the canvas", |s| channel_tabs::shows(s, &id));
    window.until("Slack reports the tab", |s| {
        let store = s.store();
        let tabs = store.channel(&channel).map(|channel| &channel.tabs);
        tabs.is_some_and(|tabs| tabs.iter().any(|tab| tab.file.as_ref() == Some(&id)))
    });
    // The channel can open it now, so a second try goes to the tab without a question.
    window.run(|s, tx| {
        let channel = s.here().unwrap();
        s.tabs_mut().leave(&channel);
        channel_tabs::add_existing(s, tx);
    });
    window.until("the canvases load again", |s| shown(s).len() > 3);
    window.click(&format!("canvas-pick-{id}"));
    window.click("canvas-pick-insert");
    assert!(channel_tabs::shows(&window.rt.state, &id));
}

#[test]
fn a_new_canvas_becomes_a_tab() {
    use crate::channel_tabs;
    let mut window = Window::new();
    let channel = window.rt.state.here().unwrap();
    let count = |s: &crate::state::State| {
        let store = s.store();
        let tabs = &store.channel(&channel).unwrap().tabs;
        tabs.iter().filter(|tab| tab.kind == "canvas").count()
    };
    let before = count(&window.rt.state);
    window.run(|s, _| channel_tabs::begin_canvas(s, &channel));
    window.until("Slack reports the tab", |s| count(s) == before + 1);
    let store = window.rt.state.store();
    let tabs = store.channel(&channel).unwrap().tabs.clone();
    drop(store);
    let made = tabs.iter().rev().find(|tab| tab.kind == "canvas").unwrap();
    let id = made.file.clone().unwrap();
    window.until("the tab shows it", |s| channel_tabs::shows(s, &id));
    window.until("it loads", |s| s.canvas.title(&id) == Some("Untitled"));
}

#[test]
fn a_refused_change_makes_canvases_read_only() {
    let mut page = Page::new();
    let error = taut_slack::client::Error::Slack("not_allowed_token_type".into());
    assert!(super::is_refused("change the canvas", &error));
    page.window.run(super::refused);
    let id = page.id.clone();
    assert!(!page.window.rt.state.canvas.docs[&id].editable);
    page.window.run(|s, _| {
        s.canvas.docs.remove(&id);
        super::load(s, &id);
    });
    page.window
        .until("it loads again", |s| s.canvas.docs.contains_key(&id));
    assert!(!page.window.rt.state.canvas.docs[&id].editable);
}

#[test]
fn a_picture_and_a_list_become_tabs() {
    use crate::channel_tabs::{self, Tab};
    let mut window = Window::new();
    let channel = window.rt.state.here().unwrap();
    let shown = |s: &crate::state::State| s.documents.existing.shown();
    for (kind, tab) in [(7, Tab::File as fn(Id) -> Tab), (2, Tab::List)] {
        window.run(channel_tabs::add_existing);
        window.click(&format!("canvas-pick-kind-{kind}"));
        window.until("the files load", |s| !shown(s).is_empty());
        let (id, name) = shown(&window.rt.state).remove(0);
        window.click(&format!("canvas-pick-{id}"));
        window.click("canvas-pick-insert");
        if window.rt.state.overlay.is_some() {
            window.click("canvas-tab-ok");
        }
        window.until("the tab shows it", |s| {
            channel_tabs::here(s, &channel) == tab(id.clone())
        });
        let texts = |window: &mut Window| {
            window.rt.invalidate();
            window.frame();
            let texts = window.rt.elements().into_iter().filter_map(|it| it.text);
            texts.filter(|text| **text == *name).count()
        };
        // The tab and the title of its page.
        for _ in 0..200 {
            if texts(&mut window) == 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(texts(&mut window), 2, "{name}");
    }
}
