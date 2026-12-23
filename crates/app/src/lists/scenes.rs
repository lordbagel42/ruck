//! States of the lists for snapshots.

use rune::Tx;

use super::{What, about, cells, item, start_edit, views};
use crate::state::State;
use crate::{channel_tabs, overlay};

fn tab(s: &mut State, tx: &mut Tx) -> taut_slack::Id {
    let (channel, list) = super::first(s);
    s.open_channel(&channel, tx);
    channel_tabs::show(s, channel_tabs::Tab::List(list.clone()), tx);
    list
}

/// Opens the list, then does more once it is there.
fn then(s: &mut State, tx: &mut Tx, run: fn(&mut State, &taut_slack::Id, &mut Tx)) {
    let list = tab(s, tx);
    wait(s, list, run);
}

fn wait(s: &mut State, list: taut_slack::Id, run: fn(&mut State, &taut_slack::Id, &mut Tx)) {
    s.ask("api.test", Vec::new(), move |s, _, tx| {
        if s.lists.lists.contains_key(&list) {
            run(s, &list, tx);
        } else {
            wait(s, list, run);
        }
    });
}

pub fn table(s: &mut State, tx: &mut Tx) {
    tab(s, tx);
}

pub fn board(s: &mut State, tx: &mut Tx) {
    then(s, tx, |s, list, _| views::show(s, list, "View0BOARD"));
}

pub fn groups(s: &mut State, tx: &mut Tx) {
    then(s, tx, |s, list, _| views::show(s, list, "View0STATE"));
}

/// The fourth item, which has comments.
fn fourth(s: &State, list: &str) -> String {
    let open = &s.lists.lists[list];
    open.shown().nth(3).unwrap_or_default().to_owned()
}

pub fn item(s: &mut State, tx: &mut Tx) {
    then(s, tx, |s, list, tx| {
        let record = fourth(s, list);
        item::open(s, list, &record, tx);
    });
}

pub fn comments(s: &mut State, tx: &mut Tx) {
    then(s, tx, |s, list, tx| {
        let record = fourth(s, list);
        item::talk(s, list, &record, tx);
    });
}

pub fn views(s: &mut State, tx: &mut Tx) {
    then(s, tx, |s, list, tx| views::scene(s, list, "list-views", tx));
}

pub fn filters(s: &mut State, tx: &mut Tx) {
    then(s, tx, |s, list, tx| {
        views::scene(s, list, "list-filters", tx)
    });
}

pub fn filter(s: &mut State, tx: &mut Tx) {
    then(s, tx, |s, list, tx| {
        views::show(s, list, "View0MINE");
        views::scene(s, list, "list-filter", tx);
    });
}

pub fn field(s: &mut State, tx: &mut Tx) {
    then(s, tx, |s, list, tx| {
        super::fields::edit(s, list, "Col0STATE", "list-header-0-Col0STATE", tx)
    });
}

pub fn column_menu(s: &mut State, tx: &mut Tx) {
    then(s, tx, |s, list, tx| {
        views::column_menu(s, list, "Col0STATE", "list-header-0-Col0STATE", tx);
    });
}

/// The window for a new view.
pub fn new_view(s: &mut State, tx: &mut Tx) {
    then(s, tx, views::scene_form);
}

pub fn sorts(s: &mut State, tx: &mut Tx) {
    then(s, tx, |s, list, tx| views::scene(s, list, "list-sort", tx));
}

pub fn hide(s: &mut State, tx: &mut Tx) {
    then(s, tx, |s, list, tx| views::scene(s, list, "list-hide", tx));
}

pub fn group(s: &mut State, tx: &mut Tx) {
    then(s, tx, |s, list, tx| {
        views::show(s, list, "View0STATE");
        views::scene(s, list, "list-group", tx);
    });
}

pub fn menu(s: &mut State, tx: &mut Tx) {
    then(s, tx, about::menu);
}

pub fn item_menu(s: &mut State, tx: &mut Tx) {
    then(s, tx, |s, list, tx| {
        let record = fourth(s, list);
        let rows = item::actions(s, list, &record, Some("Col0OWNER"));
        crate::menus::show(s, rows, [520.0, 300.0], tx);
    });
}

pub fn archive(s: &mut State, tx: &mut Tx) {
    then(s, tx, |s, list, _| about::show_archive(s, list, true));
}

pub fn details(s: &mut State, tx: &mut Tx) {
    then(s, tx, about::details);
}

/// The versions of the list. The newest one shows.
pub fn history(s: &mut State, tx: &mut Tx) {
    then(s, tx, super::history::open);
}

/// The first version of the list.
pub fn old(s: &mut State, tx: &mut Tx) {
    then(s, tx, |s, list, tx| {
        super::history::scene(s, list, false, tx)
    });
}

pub fn restore(s: &mut State, tx: &mut Tx) {
    then(s, tx, |s, list, tx| {
        super::history::scene(s, list, true, tx)
    });
}

pub fn item_history(s: &mut State, tx: &mut Tx) {
    then(s, tx, |s, list, tx| {
        let record = fourth(s, list);
        super::edits::open(s, list, &record, tx);
    });
}

/// The window for a new list, with a template.
pub fn templates(s: &mut State, tx: &mut Tx) {
    super::templates::open(s, None, tx);
    super::templates::choose(s, 0);
}

/// "Add to list…" of the last message.
pub fn keep(s: &mut State, tx: &mut Tx) {
    let place = {
        let store = s.store();
        let channel = store.channels().find(|channel| &*channel.name == "general");
        channel.map(|channel| channel.id.clone())
    };
    super::keep::open(s, &place.unwrap_or_default(), taut_slack::Ts::now(), tx);
}

/// The third step of an import.
pub fn import(s: &mut State, tx: &mut Tx) {
    use taut_slack::engine::Source;
    super::import::open(s, None, tx);
    let csv = "Workshop,Room,Seats\nSolder a badge,Lab,12\nWrite a shader,Library,20\nPrint a map,Lab,8\n";
    let file = (
        "workshops.csv".to_owned(),
        Source::Bytes(csv.as_bytes().into()),
    );
    super::import::read(s, file);
    fn go_on(s: &mut State, tries: u32) {
        s.ask("api.test", Vec::new(), move |s, _, tx| {
            super::import::next(s, tx);
            super::import::next(s, tx);
            if tries > 0 && super::import::step(s) == 0 {
                go_on(s, tries - 1);
            }
        });
    }
    go_on(s, 500);
}

/// The fields of files and of ranges of days, next to the names.
pub fn files(s: &mut State, tx: &mut Tx) {
    then(s, tx, |s, list, tx| {
        for column in ["Col0FILES", "Col0WHEN"] {
            views::move_column(s, list, column, "Col0STATE");
        }
        let open = &s.lists.lists[list];
        let filled = open.shown().find(|id| {
            let record = open.list.record(id);
            record.is_some_and(|record| record.cells.contains_key("Col0FILES"))
        });
        let record = filled.unwrap_or_default().to_owned();
        super::table::go(s, list, &record, "Col0FILES", tx);
        cells::change(s, list, &record, "Col0FILES", false, tx);
    });
}

pub fn select(s: &mut State, tx: &mut Tx) {
    then(s, tx, |s, list, tx| {
        let record = fourth(s, list);
        super::table::go(s, list, &record, "Col0OWNER", tx);
        cells::change(s, list, &record, "Col0OWNER", false, tx);
    });
}

pub fn text(s: &mut State, tx: &mut Tx) {
    then(s, tx, |s, list, tx| {
        let what = What::Cell {
            record: fourth(s, list),
            column: "Col0NAME".into(),
        };
        start_edit(s, list, what, false, tx);
    });
}

/// The list of tasks that is shared in a channel, as a page.
pub fn todo(s: &mut State, tx: &mut Tx) {
    overlay::close(s, tx);
    let params = vec![("types", "lists".to_owned())];
    s.ask("files.list", params, |s, result, tx| {
        let found = result.unwrap_or_default();
        let files = found["files"].as_array().cloned().unwrap_or_default();
        let list = files.iter().find(|file| {
            file["title"]
                .as_str()
                .is_some_and(|title| title.contains("to-dos"))
        });
        if let Some(id) = list.and_then(|file| file["id"].as_str()) {
            super::open_page(s, &taut_slack::Id::new(id), tx);
        }
    });
}
