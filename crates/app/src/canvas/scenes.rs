//! States of canvases for snapshots.

use rune::Tx;
use taut_slack::Id;

use super::{Spot, comments, open_page, range};
use crate::documents;
use crate::state::State;

/// Opens the canvas, then does more once it is there.
fn then(s: &mut State, tx: &mut Tx, run: fn(&mut State, &Id, &mut Tx)) {
    let id = super::first(s);
    open_page(s, &id, tx);
    wait(s, id, run);
}

fn wait(s: &mut State, id: Id, run: fn(&mut State, &Id, &mut Tx)) {
    s.ask("api.test", Vec::new(), move |s, _, tx| {
        if s.canvas.docs.contains_key(&id) && comments::count(s, &id) > 0 {
            run(s, &id, tx);
        } else {
            wait(s, id, run);
        }
    });
}

pub fn threads(s: &mut State, tx: &mut Tx) {
    then(s, tx, comments::show_all);
}

pub fn thread(s: &mut State, tx: &mut Tx) {
    then(s, tx, |s, id, tx| {
        let doc = &s.canvas.docs[id];
        let mut parts = doc.parts.iter();
        let part = parts.find(|part| part.edit.text.starts_with("Ask in public"));
        let spot = Spot::new(id, part.map_or(0, |part| part.key));
        comments::open(s, &spot, tx);
    });
}

pub fn versions(s: &mut State, tx: &mut Tx) {
    then(s, tx, documents::history::scene);
}

pub fn share(s: &mut State, tx: &mut Tx) {
    then(s, tx, documents::share::scene);
}

pub fn templates(s: &mut State, tx: &mut Tx) {
    documents::templates::open(s, documents::templates::To::Me, tx);
}

pub fn selection(s: &mut State, tx: &mut Tx) {
    then(s, tx, |s, id, tx| {
        let doc = &s.canvas.docs[id];
        let (from, to) = (doc.parts[1].key, doc.parts[6].key);
        range::between(s, id, (from, 4), (to, 5), tx);
    });
}

/// A canvas with a callout and two columns.
pub fn boxes(s: &mut State, _: &mut Tx) {
    s.ask("files.list", Vec::new(), |s, found, tx| {
        let found = found.unwrap_or_default();
        let mut files = found["files"].as_array().into_iter().flatten();
        let file = files.find(|file| file["title"] == "Demo night");
        if let Some(id) = file.and_then(|file| file["id"].as_str()) {
            open_page(s, &Id::new(id), tx);
        }
    });
}
