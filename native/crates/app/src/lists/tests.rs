//! Works with a list in the real window and reads back what the server has.

use rune::Key;
use serde_json::Value;
use taut_slack::Id;

use super::{cells, views};
use crate::state::Pane;
use crate::testing::Window;

struct Page {
    window: Window,
    id: Id,
}

impl Page {
    fn new() -> Self {
        let mut window = Window::new();
        window.run(super::scenes::table);
        let (_, id) = super::first(&window.rt.state);
        let shown = id.clone();
        window.until("the list opens", move |s| {
            s.lists.lists.contains_key(&shown)
        });
        Self { window, id }
    }

    fn names(&self) -> Vec<String> {
        let s = &self.window.rt.state;
        let open = &s.lists.lists[&self.id];
        let ids = open.shown();
        ids.map(|id| super::item::name(s, &open.list, id)).collect()
    }

    fn record(&self, name: &str) -> String {
        let s = &self.window.rt.state;
        let open = &s.lists.lists[&self.id];
        let mut ids = open.shown();
        let found = ids.find(|id| super::item::name(s, &open.list, id) == name);
        found
            .unwrap_or_else(|| panic!("no {name:?} in {:?}", self.names()))
            .to_owned()
    }

    fn cell(&self, record: &str, column: &str) -> String {
        let s = &self.window.rt.state;
        let list = &s.lists.lists[&self.id].list;
        let column = list.column(column).unwrap();
        let cell = list.record(record).unwrap().cell(column);
        cell.map_or(String::new(), |cell| cells::plain(s, column, &cell))
    }

    /// Loads the list again, so that only what the server knows is left.
    fn again(&mut self) {
        let id = self.id.clone();
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        let seen = done.clone();
        self.window.run(move |s, _| {
            // The answers come in order, so every change is there before this one.
            s.ask("api.test", Vec::new(), move |s, _, _| {
                s.lists.lists.remove(&id);
                super::load(s, &id);
                seen.set(true);
            });
        });
        let id = self.id.clone();
        self.window.until("the list loads again", move |s| {
            done.get() && s.lists.lists.contains_key(&id)
        });
    }

    fn show(&mut self, view: &'static str) {
        let id = self.id.clone();
        self.window.run(move |s, _| views::show(s, &id, view));
    }
}

#[test]
fn writes_moves_and_picks_with_the_keyboard() {
    let mut page = Page::new();
    let stickers = page.record("Order stickers");
    page.window.click(&cells::key(&stickers, "Col0NAME", false));
    page.window.write(" today");
    page.window.press(Key::Enter);
    // The keyboard is on the next item now. Its budget is five columns to the right.
    for _ in 0..5 {
        page.window.press(Key::Right);
    }
    // Outside of a text field, letters come as keys.
    page.window.press(Key::Text("9".into()));
    page.window.frame();
    page.window.write("9.5");
    page.window.press(Key::Enter);
    page.window.press(Key::Up);
    // Back to the state, which opens the list of labels.
    for _ in 0..4 {
        page.window.press(Key::Left);
    }
    page.window.press(Key::Enter);
    page.window.write("ship");
    page.window.press(Key::Enter);
    page.again();
    let load = page.record("Load test with 10,000 people");
    assert_eq!(page.record("Order stickers today"), stickers);
    assert_eq!(page.cell(&load, "Col0COST"), "100");
    assert_eq!(page.cell(&load, "Col0STATE"), "Shipped");
}

#[test]
fn escape_forgets_and_a_new_label_stays() {
    let mut page = Page::new();
    let stickers = page.record("Order stickers");
    page.window.click(&cells::key(&stickers, "Col0NAME", false));
    page.window.write("!!!");
    page.window.press(Key::Escape);
    page.window
        .click(&cells::key(&stickers, "Col0STATE", false));
    page.window.write("Someday");
    page.window.press(Key::Enter);
    page.again();
    assert_eq!(page.record("Order stickers"), stickers);
    assert_eq!(page.cell(&stickers, "Col0STATE"), "Someday");
}

#[test]
fn adds_moves_and_deletes_items_in_groups() {
    let mut page = Page::new();
    page.show("View0STATE");
    let id = page.id.clone();
    let state = |page: &Page, name: &str| page.cell(&page.record(name), "Col0STATE");
    page.window.run(move |s, tx| {
        let open = &s.lists.lists[&id];
        let value = open.sections[1].value.clone();
        super::add(s, &id, value, None, tx);
    });
    page.window
        .until("the new item is open", |s| s.lists.edit.is_some());
    page.window.write("Buy tape");
    page.window.press(Key::Enter);
    assert_eq!(state(&page, "Buy tape"), "Next up");

    // Into another group, before an item there.
    let (tape, rent) = (page.record("Buy tape"), page.record("Rent a projector"));
    let id = page.id.clone();
    page.window
        .run(move |s, _| super::put(s, &id, &tape, Some(&rent), None));
    page.again();
    page.show("View0STATE");
    let names = page.names();
    let at = names.iter().position(|name| name == "Buy tape").unwrap();
    assert_eq!(names[at + 1], "Rent a projector");
    assert_eq!(state(&page, "Buy tape"), "Idea");

    let (id, tape) = (page.id.clone(), page.record("Buy tape"));
    page.window
        .run(move |s, tx| super::delete(s, &id, &tape, tx));
    page.again();
    assert!(!page.names().contains(&"Buy tape".to_owned()));
}

#[test]
fn views_keep_their_columns_and_filters() {
    let mut page = Page::new();
    let id = page.id.clone();
    page.window.run(move |s, _| {
        views::move_column(s, &id, "Col0COST", "Col0STATE");
        views::resize(s, &id, "Col0COST", 222.0, true);
    });
    let columns = |page: &Page| -> Vec<(String, f32)> {
        let open = &page.window.rt.state.lists.lists[&page.id];
        let columns = open.columns.iter().take(3);
        columns
            .map(|field| (field.column.name.clone(), field.width))
            .collect()
    };
    let expected = columns(&page);
    assert_eq!(expected[1], ("Budget".to_owned(), 222.0));
    page.again();
    assert_eq!(columns(&page), expected);

    // A filter that a person makes in the panel.
    page.window.click("list-filters");
    page.window.click("list-edit-filter");
    page.window.click("list-add-filter");
    // It waits for its value, and hides nothing until then.
    assert_eq!(page.names().len(), 12);
    page.window.click("list-filter-value-0");
    page.window.frame();
    page.window.write("post");
    page.window.press(Key::Enter);
    assert_eq!(page.names(), ["Write the launch post"]);
    page.again();
    assert_eq!(page.names(), ["Write the launch post"]);
}

#[test]
fn others_change_the_list_too() {
    let mut page = Page::new();
    let stickers = page.record("Order stickers");
    let cells: Value =
        serde_json::json!([{"row_id": stickers, "column_id": "Col0COST", "number": [7]}]);
    let mock = page.window.rt.state.mock.as_ref().unwrap();
    mock.set_cells("UADA", &page.id, &cells);
    let id = page.id.clone();
    let row = stickers.clone();
    page.window.until("the change shows", move |s| {
        let list = &s.lists.lists[&id].list;
        let column = list.column("Col0COST").unwrap();
        list.record(&row).unwrap().cell(column) == Some(taut_slack::lists::Cell::Number(7.0))
    });
}

#[test]
fn comments_open_and_send() {
    let mut page = Page::new();
    let stickers = page.record("Order stickers");
    let id = page.id.clone();
    let row = stickers.clone();
    page.window
        .run(move |s, tx| super::item::talk(s, &id, &row, tx));
    page.window.until("the comments open", |s| {
        matches!(s.pane, Some(Pane::Thread { .. }))
    });
    page.window.frame();
    page.window.write("Which ones?");
    page.window.press(Key::Enter);
    let (id, row) = (page.id.clone(), stickers);
    page.window.until("the comment counts", move |s| {
        let open = &s.lists.lists[&id];
        super::item::replies(open, open.list.record(&row).unwrap()) == 1
    });
    // The channel behind the comments is no place to go.
    let s = &page.window.rt.state;
    let hidden = s.lists.lists[&page.id].list.comments();
    assert!(!s.store().channels().any(|channel| channel.id == hidden));
}
