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
        self.window.until("the changes are at the server", |s| {
            s.lists.waiting.values().all(|waiting| waiting.is_empty())
        });
        let id = self.id.clone();
        self.window.run(move |s, _| {
            s.lists.lists.remove(&id);
            super::load(s, &id);
        });
        let id = self.id.clone();
        self.window.until("the list loads again", move |s| {
            s.lists.lists.contains_key(&id)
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
    page.window.click("list-filter-by-Col0NAME");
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

/// Runs something with the list of the page.
fn with(page: &mut Page, run: impl FnOnce(&mut crate::state::State, &Id, &mut rune::Tx)) {
    let id = page.id.clone();
    page.window.run(move |s, tx| run(s, &id, tx));
}

fn command(key: &str) -> (Key, rune::Mods) {
    let mods = rune::Mods {
        cmd: true,
        ctrl: true,
        ..rune::Mods::default()
    };
    (Key::Text(key.into()), mods)
}

#[test]
fn the_keyboard_takes_changes_back_and_copies_values() {
    let mut page = Page::new();
    let (post, stickers) = (
        page.record("Write the launch post"),
        page.record("Order stickers"),
    );
    let states = |page: &Page| [&post, &stickers].map(|row| page.cell(row, "Col0STATE"));
    let before = states(&page);
    assert_ne!(before[0], before[1]);
    let press = |page: &mut Page, key: &str| {
        let (key, mods) = command(key);
        page.window.press_with(key, mods);
    };
    let row = post.clone();
    with(&mut page, |s, id, tx| {
        super::table::go(s, id, &row, "Col0STATE", tx);
    });
    page.window.frame();
    press(&mut page, "c");
    page.window.press(Key::Down);
    page.window.press(Key::Down);
    press(&mut page, "v");
    assert_eq!(states(&page)[1], before[0]);
    press(&mut page, "z");
    assert_eq!(states(&page), before);
    press(&mut page, "y");
    page.again();
    assert_eq!(states(&page)[1], before[0]);
}

#[test]
fn the_archive_takes_items_and_gives_them_back() {
    let mut page = Page::new();
    let stickers = page.record("Order stickers");
    let row = stickers.clone();
    with(&mut page, |s, id, tx| {
        super::about::archive(s, id, vec![row], false, tx);
    });
    page.again();
    assert!(!page.names().contains(&"Order stickers".to_owned()));

    with(&mut page, |s, id, _| {
        super::about::show_archive(s, id, true)
    });
    let id = page.id.clone();
    page.window.until("the archive is here", move |s| {
        s.lists.lists[&id].archive == Some(true)
    });
    let mut names = page.names();
    names.sort();
    assert_eq!(names, ["Order stickers", "Pick a name for the release"]);
    // Nobody writes in the archive.
    let row = stickers.clone();
    with(&mut page, |s, id, _| {
        super::set_cell(s, id, &row, "Col0STATE", None);
    });
    assert_ne!(page.cell(&stickers, "Col0STATE"), "");

    with(&mut page, |s, id, tx| {
        super::about::archive(s, id, vec![stickers], true, tx);
        super::about::show_archive(s, id, false);
    });
    page.again();
    assert!(page.names().contains(&"Order stickers".to_owned()));
}

#[test]
fn news_about_an_item_can_be_chosen() {
    let mut page = Page::new();
    let load = page.record("Load test with 10,000 people");
    let follows = |page: &Page| {
        let list = &page.window.rt.state.lists.lists[&page.id].list;
        list.record(&load).unwrap().follows
    };
    assert!(!follows(&page));
    let row = load.clone();
    with(&mut page, |s, id, _| {
        super::item::follow(s, id, &row, [true, false]);
    });
    page.again();
    assert!(follows(&page));
}

#[test]
fn an_item_shows_where_people_shared_it() {
    let mut page = Page::new();
    let load = page.record("Load test with 10,000 people");
    let stickers = page.record("Order stickers");
    for (row, count) in [(load, 1), (stickers, 0)] {
        with(&mut page, |s, id, tx| super::item::open(s, id, &row, tx));
        page.window.until("the threads are here", |s| {
            s.lists.related.messages.is_some()
        });
        let related = &page.window.rt.state.lists.related;
        assert_eq!(related.messages.as_ref().unwrap().len(), count);
    }
}

/// The list that shows as the page, once it is another one than before.
fn next_list(page: &mut Page) {
    let old = page.id.clone();
    let is_new = move |s: &crate::state::State| match &s.page {
        crate::state::Page::List(id) => *id != old && s.lists.lists.contains_key(id),
        _ => false,
    };
    page.window.until("the new list opens", is_new);
    if let crate::state::Page::List(id) = &page.window.rt.state.page {
        page.id = id.clone();
    }
}

#[test]
fn new_lists_come_from_templates_copies_and_files() {
    let mut page = Page::new();
    page.window.run(|s, tx| super::templates::open(s, None, tx));
    page.window
        .until("the templates are here", |s| s.lists.templates.is_ready());
    page.window.frame();
    page.window.click("list-template-Ft0PROJECT");
    page.window.click("list-template-use");
    next_list(&mut page);
    assert_eq!(page.names()[0], "Write down the goal");
    let goal = page.record("Write down the goal");
    assert_eq!(page.cell(&goal, "Col0STATE"), "Done");

    with(&mut page, |s, id, _| super::about::copy(s, id));
    next_list(&mut page);
    assert_eq!(page.names()[0], "Write down the goal");
    let title = |page: &Page| {
        page.window
            .rt
            .state
            .lists
            .title(&page.id)
            .map(str::to_owned)
    };
    assert_eq!(title(&page).as_deref(), Some("Copy of Project tracker"));

    page.window.run(super::scenes::import);
    page.window
        .until("the file is read", |s| super::import::step(s) == 2);
    page.window.click("list-import-kind-1");
    page.window.frame();
    page.window.press(Key::End);
    page.window.press(Key::Enter);
    page.window.click("list-import-next");
    page.window.click("list-import-next");
    next_list(&mut page);
    assert_eq!(title(&page).as_deref(), Some("workshops"));
    assert_eq!(
        page.names(),
        ["Solder a badge", "Write a shader", "Print a map"]
    );
    let list = &page.window.rt.state.lists.lists[&page.id].list;
    let map = page.record("Print a map");
    let values: Vec<String> = list.columns[1..]
        .iter()
        .map(|column| page.cell(&map, &column.id))
        .collect();
    assert_eq!(values, ["Lab", "8"]);
    let rooms = &list.columns[1];
    assert_eq!(rooms.kind, taut_slack::lists::Kind::Select);
    assert_eq!(rooms.choices.len(), 2);
}

#[test]
fn an_assignment_becomes_news() {
    let mut page = Page::new();
    let stickers = page.record("Order stickers");
    let me = page.window.rt.state.store().me.to_string();
    let cells: Value =
        serde_json::json!([{"row_id": stickers, "column_id": "Col0OWNER", "user": [me]}]);
    page.window
        .until("the activity loads", |s| s.activity.is_unread());
    let before = crate::activity::count(&page.window.rt.state);
    let mock = page.window.rt.state.mock.as_ref().unwrap();
    mock.set_cells("UADA", &page.id, &cells);
    page.window.until("the news counts", move |s| {
        crate::activity::count(s) == before + 1
    });
}

#[test]
fn a_new_field_keeps_what_the_window_holds() {
    let mut page = Page::new();
    with(&mut page, |s, id, tx| {
        super::fields::add(s, id, super::fields::Place::End, "list-plus-0", tx);
    });
    page.window.frame();
    page.window.write("Effort");
    page.window.click("list-field-kind");
    page.window.frame();
    page.window.press(Key::Text("rating".into()));
    page.window.press(Key::Enter);
    page.window.click("list-field-save");
    page.again();
    let s = &page.window.rt.state;
    let columns = &s.lists.lists[&page.id].list.columns;
    let effort = columns.iter().find(|column| column.name == "Effort");
    let effort = effort.expect("the field is there");
    assert_eq!(effort.kind, taut_slack::lists::Kind::Rating);
}

#[test]
fn files_and_ranges_of_days_stay_in_their_fields() {
    let mut page = Page::new();
    let stickers = page.record("Order stickers");
    let row = stickers.clone();
    with(&mut page, |s, id, tx| {
        use taut_slack::engine::Source;
        let words = Source::Bytes(b"red, round".as_slice().into());
        let files = vec![("stickers.txt".to_owned(), words)];
        super::files::add(s, id, &row, "Col0FILES", files, tx);
        let days = ["2026-12-24", "2026-12-28"].map(str::to_owned);
        let days = taut_slack::lists::Cell::Days(days.into());
        super::set_cell(s, id, &row, "Col0WHEN", Some(days));
    });
    let id = page.id.clone();
    let row = stickers.clone();
    page.window.until("the file is in its field", move |s| {
        let list = &s.lists.lists[&id].list;
        list.record(&row).unwrap().cells.contains_key("Col0FILES")
    });
    page.again();
    let list = &page.window.rt.state.lists.lists[&page.id].list;
    let files = &list.record(&stickers).unwrap().cells["Col0FILES"];
    assert!(matches!(files, taut_slack::lists::Cell::Files(files) if files.len() == 1));
    let days = page.cell(&stickers, "Col0WHEN");
    assert_eq!(days, "Dec 24, 2026 to Dec 28, 2026");
}

#[test]
fn fast_changes_arrive_in_order() {
    let mut page = Page::new();
    let stickers = page.record("Order stickers");
    let row = stickers.clone();
    with(&mut page, |s, id, _| {
        for cost in 1..=40 {
            let cell = taut_slack::lists::Cell::Number(f64::from(cost));
            super::set_cell(s, id, &row, "Col0COST", Some(cell));
        }
    });
    page.again();
    assert_eq!(page.cell(&stickers, "Col0COST"), "40");
}

#[test]
fn a_message_becomes_an_item() {
    let mut page = Page::new();
    let said = {
        let store = page.window.rt.state.store();
        store.channels().find_map(|channel| {
            let message = store.timeline(&channel.id)?.messages.last()?;
            Some((channel.id.clone(), message.ts))
        })
    };
    let (channel, ts) = said.expect("a message");
    page.window
        .run(move |s, tx| super::keep::open(s, &channel, ts, tx));
    let key = format!("list-keep-{}", page.id);
    let id = page.id.clone();
    page.window
        .until("the lists are here", move |s| s.lists.keep.has(&id));
    page.window.frame();
    page.window.click(&key);
    page.window.click("list-keep-add");
    page.window.until("the item opens", |s| {
        matches!(s.pane, Some(Pane::Item { .. }))
    });
    page.again();
    assert_eq!(page.names().len(), 13);
}

#[test]
fn lanes_move_and_go_away() {
    let mut page = Page::new();
    page.show("View0BOARD");
    page.window.frame();
    let lanes = |page: &Page| -> Vec<String> {
        let s = &page.window.rt.state;
        let open = &s.lists.lists[&page.id];
        let lanes = 0..open.sections.len();
        lanes
            .map(|at| super::table::section_name(s, open, at))
            .collect()
    };
    let before = lanes(&page);
    page.window.click("list-lane-more-1");
    page.window.frame();
    page.window.press(Key::Text("move left".into()));
    page.window.press(Key::Enter);
    page.again();
    page.show("View0BOARD");
    let after = lanes(&page);
    assert_eq!(after[..2], [before[1].clone(), before[0].clone()]);
}

#[test]
fn people_without_access_are_offered_the_list() {
    let mut page = Page::new();
    let id = page.id.clone();
    let (stickers, name) = (page.record("Order stickers"), "Col0OWNER");
    let outsider = {
        let mock = page.window.rt.state.mock.as_ref().unwrap();
        let members = mock.members("C0003SHIP");
        let mut all = mock.members("C0001GENERAL").into_iter();
        all.find(|user| !members.contains(user)).expect("somebody")
    };
    page.window.run(move |s, _| {
        let people = taut_slack::lists::Cell::People(vec![Id::new(&outsider)]);
        super::set_cell(s, &id, &stickers, name, Some(people));
    });
    page.window.until("the question shows", |s| {
        matches!(s.overlay, Some(crate::overlay::Overlay::Confirm(_)))
    });
}

#[test]
fn an_old_version_shows_and_comes_back() {
    use super::history;
    let mut page = Page::new();
    let id = page.id.clone();
    let names = page.names();
    let title = page.window.rt.state.lists.title(&id).unwrap().to_owned();

    let open = id.clone();
    page.window.run(move |s, tx| history::open(s, &open, tx));
    page.window
        .until("the versions load", |s| history::keys(s).len() == 4);
    let list = id.clone();
    let shows = move |s: &crate::state::State, title: &str| s.lists.title(&list) == Some(title);
    let oldest = history::keys(&page.window.rt.state).remove(3);
    page.window.click(&oldest);
    page.window
        .until("the oldest version shows", |s| shows(s, "Launch"));
    // Rows that exist only now stay, so nobody loses sight of them.
    let mut old = page.names();
    old.sort();
    let mut now = names.clone();
    now.sort();
    assert_eq!(old, now);
    let open = &page.window.rt.state.lists.lists[&id];
    assert!(!open.can_edit());
    assert!(open.past.as_ref().unwrap().title);

    // Escape asks, and the list is as it was after it.
    page.window.press(Key::Escape);
    page.window.click("confirm-ok");
    page.window
        .until("the list is back", |s| shows(s, &title) && s.pane.is_none());
    assert_eq!(page.names(), names);
    assert!(page.window.rt.state.lists.lists[&id].can_edit());

    let open = id.clone();
    page.window.run(move |s, tx| history::open(s, &open, tx));
    page.window
        .until("the versions load again", |s| history::keys(s).len() == 4);
    page.window.click(&oldest);
    page.window.until("it shows again", |s| shows(s, "Launch"));
    page.window.click("version-restore");
    page.window.until("Slack counts the changes", |s| {
        matches!(s.overlay, Some(crate::overlay::Overlay::ListRestore))
    });
    page.window.click("list-restore-ok");
    page.window
        .until("the versions close", |s| s.pane.is_none());
    page.again();
    assert_eq!(page.window.rt.state.lists.title(&id), Some("Launch"));
    assert_eq!(page.names().len(), names.len() - 2);
}

#[test]
fn an_item_goes_back_to_an_older_value() {
    use super::edits;
    let mut page = Page::new();
    let id = page.id.clone();
    let row = page.record("Order stickers");
    let before = page.cell(&row, "Col0NAME");
    for words in [" today", " soon"] {
        page.window.click(&cells::key(&row, "Col0NAME", false));
        page.window.write(words);
        page.window.press(Key::Enter);
    }
    let after = page.cell(&row, "Col0NAME");
    assert_eq!(after, format!("{before} today soon"));
    page.again();
    let (list, record) = (id.clone(), row.clone());
    page.window
        .run(move |s, tx| edits::open(s, &list, &record, tx));
    page.window
        .until("the changes load", |s| edits::keys(s).len() >= 2);
    let first = edits::keys(&page.window.rt.state).remove(1);
    page.window.click(&first);
    page.window.click("item-restore");
    page.window.click("confirm-ok");
    page.window.until("the change is new too", |s| {
        edits::keys(s).first().is_some_and(|key| *key != first) && edits::keys(s).len() >= 3
    });
    page.again();
    assert_eq!(page.cell(&row, "Col0NAME"), format!("{before} today"));
}
