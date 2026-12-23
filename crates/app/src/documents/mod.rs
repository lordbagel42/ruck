//! What canvases and lists have in common: who can open them, their old versions, copies and
//! templates.

pub mod existing;
pub mod history;
pub mod share;
pub mod templates;

use std::cell::RefCell;

use rune::{El, Tx};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value;
use taut_slack::{Id, Ts};

use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::state::{Pane, State};
use crate::{canvas, channel_tabs, file_sections, lists, theme, ui};

#[derive(Default)]
pub struct Ui {
    about: FxHashMap<Id, About>,
    /// Canvases that a message named and whose title is not known yet.
    wanted: RefCell<Vec<Id>>,
    asked: FxHashSet<Id>,
    share: share::Ui,
    history: history::Ui,
    templates: templates::Ui,
    pub existing: existing::Ui,
}

/// What somebody can do with a canvas or list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Read,
    Comment,
    Write,
    Owner,
}

impl Level {
    /// The ones that the user can give.
    pub const GIVEN: [Self; 3] = [Self::Write, Self::Comment, Self::Read];

    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "owner" => Self::Owner,
            "write" => Self::Write,
            "comment" => Self::Comment,
            "read" => Self::Read,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Write => "write",
            Self::Comment => "comment",
            Self::Read => "read",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Owner => "Owner",
            Self::Write => "Can edit",
            Self::Comment => "Can comment",
            Self::Read => "Can view",
        }
    }
}

/// What Slack's list of files says about a canvas or list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct About {
    title: String,
    link: String,
    owner: Id,
    /// What the user can do.
    mine: Option<Level>,
    /// In Unix seconds.
    updated: i64,
    is_list: bool,
    people: Vec<(Id, Level)>,
    channels: Vec<(Id, Level)>,
    /// What everybody in the workspace can do.
    everyone: Option<Level>,
}

impl About {
    fn from_json(file: &Value) -> Self {
        let text = |key: &str| file[key].as_str().unwrap_or_default();
        let people = file["dm_mpdm_users_with_file_access"].as_array();
        let people = people.into_iter().flatten().filter_map(|entry| {
            let level = Level::parse(entry["access"].as_str()?)?;
            Some((Id::new(entry["user_id"].as_str()?), level))
        });
        let mut channels: Vec<(Id, Level)> = Vec::new();
        for kind in ["public", "private"] {
            for (id, shares) in file["shares"][kind].as_object().into_iter().flatten() {
                if shares.is_null() {
                    continue;
                }
                let level = shares[0]["access"].as_str().and_then(Level::parse);
                channels.push((Id::new(id), level.unwrap_or(Level::Read)));
            }
        }
        Self {
            title: text("title").to_owned(),
            link: text("permalink").to_owned(),
            owner: Id::new(text("user")),
            mine: Level::parse(text("access")),
            updated: file["updated"].as_i64().unwrap_or_default(),
            is_list: text("filetype") == "list" || text("mode") == "list",
            people: people.collect(),
            channels,
            everyone: Level::parse(text("org_or_workspace_access")),
        }
    }
}

/// Takes over what Slack says about a file.
pub fn learn(s: &mut State, file: &Value) {
    if let Some(id) = file["id"].as_str() {
        let about = About::from_json(file);
        let title = about.title.clone();
        let old = s.documents.about.insert(Id::new(id), about);
        // Messages name canvases by their titles.
        if old.is_none_or(|old| old.title != title) {
            s.store_mut().names_version += 1;
        }
    }
}

/// Asks for the titles that messages on the screen need.
pub fn load_titles(s: &mut State) {
    for id in s.documents.wanted.take() {
        if s.documents.asked.insert(id.clone()) {
            refresh(s, &id);
        }
    }
}

/// Asks Slack again.
fn refresh(s: &mut State, id: &Id) {
    let params = vec![("file", id.to_string())];
    s.ask("files.info", params, |s, answer, _| {
        if let Ok(answer) = answer {
            learn(s, &answer["file"]);
        }
    });
}

pub fn about<'a>(s: &'a State, id: &Id) -> Option<&'a About> {
    s.documents.about.get(id)
}

pub fn is_owner(s: &State, id: &Id) -> bool {
    about(s, id)
        .is_some_and(|about| about.mine == Some(Level::Owner) || about.owner == s.store().me)
}

/// The name that Slack's list of files has for it.
pub fn title<'a>(s: &'a State, id: &Id) -> Option<&'a str> {
    let title = about(s, id).map(|about| about.title.as_str());
    title.filter(|title| !title.is_empty())
}

/// The title of a canvas in a message, which loads when it is not known.
pub fn name<'a>(s: &'a State, id: &Id) -> &'a str {
    if about(s, id).is_none() && !s.documents.asked.contains(id) {
        s.documents.wanted.borrow_mut().push(id.clone());
        // A window that rests does not ask on its own.
        if let Some(waker) = &s.waker {
            waker();
        }
    }
    title(s, id).unwrap_or("Canvas")
}

/// Who made it.
pub fn owner(s: &State, id: &Id) -> Option<Id> {
    let owner = about(s, id)?.owner.clone();
    (!owner.is_empty()).then_some(owner)
}

/// The word for the thing that has this ID.
fn noun(s: &State, id: &Id) -> &'static str {
    if about(s, id).is_some_and(|about| about.is_list) {
        "list"
    } else {
        "canvas"
    }
}

/// The address that Slack's own clients open.
pub fn link(s: &State, id: &Id) -> String {
    let known = about(s, id).map(|about| about.link.clone());
    known.filter(|link| !link.is_empty()).unwrap_or_else(|| {
        let engine = s.engine.as_ref();
        let base = engine.map(|engine| engine.client().session().base_url.clone());
        let base = base.unwrap_or_default();
        format!("{base}/docs/{}/{id}", s.store().team.workspace())
    })
}

/// When somebody changed a canvas last. A press shows its old versions.
pub fn edited(s: &State, id: &Id) -> Option<El> {
    let updated = about(s, id)?.updated;
    let when = ui::when(Ts(u64::try_from(updated).ok()?.checked_mul(1_000_000)?));
    let id = id.clone();
    let shown = updated > 0;
    shown.then(|| {
        ui::link("canvas-edited", &format!("Edited {when}"))
            .font(theme::LABEL)
            .color(theme::muted())
            .mr(8.0)
            .on_press(move |s: &mut State, tx: &mut Tx| history::open(s, &id, tx))
    })
}

/// Opens a canvas that a message names: in its tab, where the open channel has one.
pub fn open_canvas(s: &mut State, id: &Id, tx: &mut Tx) {
    if !channel_tabs::show_canvas(s, id, tx) {
        canvas::open_page(s, id, tx);
    }
}

/// Opens a canvas or list whose address the user pressed. Returns whether it was one.
pub fn open_link(s: &mut State, url: &str, tx: &mut Tx) -> bool {
    let engine = s.engine.as_ref();
    let base = engine.map(|engine| engine.client().session().base_url.clone());
    let path = base.as_deref().and_then(|base| url.strip_prefix(base));
    let Some(path) = path.filter(|path| !path.is_empty()) else {
        return false;
    };
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let mut parts = path.trim_start_matches('/').split('/');
    let (kind, id) = (parts.next(), parts.nth(1));
    match (kind, id) {
        (Some("docs"), Some(id)) => {
            if s.window_by_keys(Pane::Canvas(Id::new(id)), None, tx) {
                return true;
            }
            canvas::open_page(s, &Id::new(id), tx);
            let mut fields = query.split('&');
            let section = fields.find_map(|field| field.strip_prefix("focus_section_id="));
            canvas::look_at(s, &Id::new(id), section.unwrap_or_default(), tx);
            true
        }
        (Some("lists"), Some(id)) => {
            if s.window_by_keys(Pane::List(Id::new(id)), None, tx) {
                return true;
            }
            lists::open_page(s, &Id::new(id), tx);
            let mut fields = query.split('&');
            if let Some(record) = fields.find_map(|field| field.strip_prefix("record_id=")) {
                lists::open_item(s, &Id::new(id), record, tx);
            }
            true
        }
        _ => false,
    }
}

/// The rows that a canvas's and a list's menu share.
pub fn rows(s: &State, id: &Id) -> Vec<Row> {
    let (linked, shared, versions, copied) = (id.clone(), id.clone(), id.clone(), id.clone());
    let noun = noun(s, id);
    let mut rows: Vec<Row> = vec![
        Item::new("Copy link", Icon::Link, move |s, tx| {
            let link = link(s, &linked);
            menus::copy(s, link, "the link", tx);
        })
        .into(),
        Item::new(format!("Share this {noun}"), Icon::Forward, move |s, tx| {
            share::open(s, &shared, tx);
        })
        .into(),
        file_sections::move_item(id).icon(Icon::Folder).into(),
    ];
    if noun == "canvas" {
        rows.push(Row::Line);
        rows.push(
            Item::new("View version history", Icon::Clock, move |s, tx| {
                history::open(s, &versions, tx);
            })
            .into(),
        );
        rows.push(
            Item::new("Make a copy", Icon::Copy, move |s, _| {
                clone(s, &copied, false);
            })
            .into(),
        );
        rows.extend(menus::open_rows(s, Pane::Canvas(id.clone()), false));
    }
    rows
}

/// Makes a canvas from another one, and opens it. The one from a template has its title too.
fn clone(s: &mut State, id: &Id, is_template: bool) {
    let mut params = vec![("file_id", id.to_string())];
    if is_template {
        params.push(("keep_original_title", "true".to_owned()));
    }
    s.ask("quip.cloneCanvas", params, |s, answer, tx| match answer {
        Ok(answer) => {
            let made = Id::new(answer["file"]["id"].as_str().unwrap_or_default());
            canvas::open_page(s, &made, tx);
        }
        Err(error) => s.toast(format!("Could not make the canvas. {error}"), tx),
    });
}
