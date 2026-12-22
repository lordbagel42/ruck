//! States of the lists for snapshots.

use rune::Tx;

use super::{What, cells, item, start_edit, views};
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
        views::edit_field(s, list, "Col0STATE", tx)
    });
}

pub fn column_menu(s: &mut State, tx: &mut Tx) {
    then(s, tx, |s, list, tx| {
        views::column_menu(s, list, "Col0STATE", "list-header-0-Col0STATE", tx);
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
