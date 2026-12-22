//! The window that shares a canvas or list, and shows who can open it.

use std::rc::Rc;

use rune::{Align, El, Side, Tx, col, el, row, spacer, text};
use serde_json::json;
use taut_slack::Id;
use taut_slack::body;

use super::{About, Level, about, link, noun, refresh};
use crate::composer;
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::overlay::{self, Confirm, Never, Overlay};
use crate::place::{self, Place};
use crate::state::State;
use crate::switcher::{self, Target};
use crate::theme;
use crate::ui::{self, Look};

#[derive(Default)]
pub struct Ui {
    file: Id,
    to: Place,
    level: Option<Level>,
}

/// The button that opens the window.
pub fn button(s: &State, id: &Id) -> El {
    let (noun, id) = (noun(s, id), id.clone());
    ui::plain_button(format!("share-{id}"), &format!("Share this {noun}"))
        .h(28.0)
        .px(10.0)
        .mx(4.0)
        .center()
        .radius(8.0)
        .border(1.0, theme::input_edge())
        .hover_fill(theme::hover())
        .child(text("Share").font(theme::LABEL_BOLD).color(theme::text()))
        .on_press(move |s: &mut State, tx: &mut Tx| open(s, &id, tx))
}

pub fn open(s: &mut State, id: &Id, tx: &mut Tx) {
    s.documents.share = Ui {
        file: id.clone(),
        ..Ui::default()
    };
    refresh(s, id);
    let store = s.store();
    let near = store.channels().find(|channel| channel.is_member);
    let near = near.map(|channel| channel.id.clone());
    drop(store);
    composer::start_note(s, &near.unwrap_or_default());
    tx.instant();
    overlay::push(s, Overlay::Share);
    tx.focus_when_shown("share-to", false);
}

/// The window with a chosen channel, for a snapshot.
pub fn scene(s: &mut State, id: &Id, tx: &mut Tx) {
    open(s, id, tx);
    let store = s.store();
    let mut channels = store.channels();
    let general = channels.find(|channel| channel.name == "general");
    let general = general.map(|channel| channel.id.clone());
    drop(channels);
    drop(store);
    s.documents.share.to = Place::of(Target::Channel(general.unwrap_or_default()));
}

fn close(s: &mut State, tx: &mut Tx) {
    composer::take_note(s);
    overlay::close(s, tx);
}

/// The most that the user can give.
pub fn most(about: Option<&About>) -> Level {
    let mine = about.and_then(|about| about.mine);
    mine.unwrap_or(Level::Write).min(Level::Write)
}

/// Shares it, or asks first where people of another company would see it.
fn press(s: &mut State, tx: &mut Tx) {
    let Some(Target::Channel(id)) = s.documents.share.to.chosen.clone() else {
        return send(s, tx);
    };
    let outside = s
        .store()
        .channel(&id)
        .is_some_and(|channel| channel.is_external);
    let quiet = "hide_external_members_canvas_sharing_speed_bump";
    if !outside || s.store().pref_on(quiet, false) {
        return send(s, tx);
    }
    let noun = noun(s, &s.documents.share.file);
    let ask = Confirm {
        title: format!("Share this {noun} outside of your company?"),
        text: format!(
            "People from other companies are in {}. They will be able to open this {noun}.",
            ui::place_name(s, &id)
        ),
        ok: "Share".into(),
        danger: false,
        run: Rc::new(send),
    };
    let never = Never {
        label: "Don’t show this again",
        cancel: "Go back",
        pref: quiet,
        value: "true",
    };
    overlay::push(s, Overlay::Prompt(ask, never));
}

fn send(s: &mut State, tx: &mut Tx) {
    let ui = &s.documents.share;
    let (id, level) = (ui.file.clone(), ui.level);
    let level = level.unwrap_or(most(about(s, &id)));
    let Some(to) = ui.to.chosen.clone() else {
        return;
    };
    let note = composer::take_note(s);
    overlay::close(s, tx);
    match to {
        Target::Channel(channel) => share(s, &id, &channel, level, &note),
        // A person gets it in a direct message.
        Target::User(user) => {
            let params = vec![("users", user.to_string())];
            s.ask(
                "conversations.open",
                params,
                move |s, answer, tx| match answer
                    .map(|answer| answer["channel"]["id"].as_str().map(Id::new))
                {
                    Ok(Some(channel)) => share(s, &id, &channel, level, &note),
                    Ok(None) => s.toast("Slack did not open the conversation".to_owned(), tx),
                    Err(error) => s.toast(format!("Could not share it. {error}"), tx),
                },
            );
        }
    }
}

fn share(s: &mut State, id: &Id, channel: &Id, level: Level, note: &body::Body) {
    let mut params = vec![
        ("files", id.to_string()),
        ("channel", channel.to_string()),
        (
            "permissions",
            json!([{"grant": level.name(), "file_id": id}]).to_string(),
        ),
        ("from_share_modal", "true".to_owned()),
    ];
    if !note.is_empty() {
        params.push(("blocks", body::to_blocks(note).to_string()));
    }
    let (id, name) = (id.clone(), ui::place_name(s, channel));
    s.ask("files.share", params, move |s, answer, tx| match answer {
        Ok(_) => {
            refresh(s, &id);
            s.toast(format!("Shared in {name}"), tx);
        }
        Err(error) => s.toast(format!("Could not share it. {error}"), tx),
    });
}

// ---- who has access ----

#[derive(Clone)]
enum Who {
    User(Id),
    Channel(Id),
}

/// Asks whether to share a list with people who got an item in it and cannot open it.
pub fn offer(s: &mut State, id: &Id, people: Vec<Id>) {
    let me = s.store().me.clone();
    let Some(about) = about(s, id).filter(|about| about.everyone.is_none()) else {
        return;
    };
    let has = |user: &Id| {
        *user == me || about.owner == *user || about.people.iter().any(|(known, _)| known == user)
    };
    let people: Vec<Id> = people.into_iter().filter(|user| !has(user)).collect();
    let channels = about.channels.iter().map(|(channel, _)| channel.clone());
    let channels = channels.collect();
    look_for(s, id.clone(), people, channels);
}

/// Drops the people who are in one of the channels with the list, then asks about the others.
fn look_for(s: &mut State, id: Id, people: Vec<Id>, mut channels: Vec<Id>) {
    if people.is_empty() {
        return;
    }
    let Some(channel) = channels.pop() else {
        return ask_about(s, id, people);
    };
    let params = vec![
        ("channel", channel.to_string()),
        ("limit", "1000".to_owned()),
    ];
    s.ask("conversations.members", params, move |s, answer, _| {
        let Ok(answer) = answer else { return };
        let more = answer["response_metadata"]["next_cursor"].as_str();
        if more.is_some_and(|more| !more.is_empty()) {
            // Too many to tell. A wrong question is worse than none.
            return;
        }
        let members = answer["members"].as_array().into_iter().flatten();
        let members: Vec<&str> = members.filter_map(|id| id.as_str()).collect();
        let others = people
            .into_iter()
            .filter(|user| !members.contains(&user.as_str()));
        let others = others.collect();
        look_for(s, id, others, channels);
    });
}

fn ask_about(s: &mut State, id: Id, people: Vec<Id>) {
    let (title, who) = if people.len() == 1 {
        (
            "Share this list with 1 person?".to_owned(),
            "this person, but they don’t",
        )
    } else {
        (
            format!("Share this list with {} people?", people.len()),
            "these people, but they don’t",
        )
    };
    overlay::confirm(
        s,
        overlay::Confirm {
            title,
            text: format!(
                "You just assigned an item to {who} have access to this list. Do you want to share it with them?"
            ),
            ok: "Share".into(),
            danger: false,
            run: std::rc::Rc::new(move |s, _| {
                for user in &people {
                    set(s, &id, &Who::User(user.clone()), Some(Level::Write));
                }
            }),
        },
    );
}

/// Gives another level, or takes the access away.
fn set(s: &mut State, id: &Id, who: &Who, level: Option<Level>) {
    let is_list = about(s, id).is_some_and(|about| about.is_list);
    let method = match (is_list, level.is_some()) {
        (false, true) => "canvases.access.set",
        (false, false) => "canvases.access.delete",
        (true, true) => "slackLists.access.set",
        (true, false) => "slackLists.access.delete",
    };
    let mut params = vec![(
        if is_list { "list_id" } else { "canvas_id" },
        id.to_string(),
    )];
    params.push(match who {
        Who::User(user) => ("user_ids", json!([user]).to_string()),
        Who::Channel(channel) => ("channel_ids", json!([channel]).to_string()),
    });
    if let Some(level) = level {
        params.push(("access_level", level.name().to_owned()));
    }
    let id = id.clone();
    s.ask(method, params, move |s, answer, tx| {
        if let Err(error) = answer {
            s.toast(format!("Could not change the access. {error}"), tx);
        }
        refresh(s, &id);
    });
}

pub fn levels(
    s: &mut State,
    anchor: String,
    most: Level,
    rows: impl Fn(Level) -> Row,
    tx: &mut Tx,
) {
    let given = Level::GIVEN.iter().filter(|level| **level <= most);
    let rows = given.map(|level| rows(*level)).collect();
    menus::show(s, rows, [0.0, 0.0], tx);
    menus::beside(s, anchor, Side::Bottom, Align::End);
}

fn access_row(s: &State, id: &Id, who: Who, level: Level, most: Level, edits: bool) -> El {
    let (key, target) = match &who {
        Who::User(user) => (format!("access-{user}"), Target::User(user.clone())),
        Who::Channel(channel) => (
            format!("access-{channel}"),
            Target::Channel(channel.clone()),
        ),
    };
    let (name, _) = switcher::label(s, &target);
    let line = row()
        .key(key.clone())
        .w_full()
        .h(40.0)
        .gap(8.0)
        .center_y()
        .child(switcher::mark(s, &target, theme::text()))
        .child(
            text(name)
                .font(theme::BODY_BOLD)
                .color(theme::text())
                .grow(1.0)
                .shrink()
                .truncate(),
        );
    if !edits || level == Level::Owner {
        return line.child(
            text(level.label())
                .font(theme::BODY)
                .color(theme::muted())
                .pr(12.0),
        );
    }
    let button = format!("{key}-level");
    let id = id.clone();
    line.child(
        ui::plain_button(button.clone(), "Access Level")
            .h(32.0)
            .px(12.0)
            .gap(6.0)
            .center_y()
            .radius(8.0)
            .hover_fill(theme::hover())
            .child(text(level.label()).font(theme::BODY).color(theme::text()))
            .child(Icon::Down.el(14.0, theme::muted()))
            .on_press(move |s: &mut State, tx: &mut Tx| {
                let choose = |next: Level| -> Row {
                    let (id, who) = (id.clone(), who.clone());
                    Item::plain(next.label(), move |s, _| set(s, &id, &who, Some(next)))
                        .checked(next == level)
                        .into()
                };
                let given = Level::GIVEN.iter().filter(|level| **level <= most);
                let mut rows: Vec<Row> = given.map(|level| choose(*level)).collect();
                let (id, who) = (id.clone(), who.clone());
                rows.push(Row::Line);
                rows.push(
                    Item::plain("Remove access", move |s, _| set(s, &id, &who, None))
                        .danger()
                        .into(),
                );
                menus::show(s, rows, [0.0, 0.0], tx);
                menus::beside(s, button.clone(), Side::Bottom, Align::End);
            }),
    )
}

fn access(s: &State, id: &Id, known: &About) -> El {
    let most = most(Some(known));
    let edits = known.mine >= Some(Level::Write);
    let everyone = known.everyone.map(|level| {
        row()
            .w_full()
            .h(40.0)
            .gap(8.0)
            .center_y()
            .child(
                el().size(20.0, 20.0)
                    .center()
                    .child(Icon::Globe.el(18.0, theme::text())),
            )
            .child(
                text(format!("Everyone at {}", s.store().team.name))
                    .font(theme::BODY_BOLD)
                    .color(theme::text())
                    .grow(1.0)
                    .shrink()
                    .truncate(),
            )
            .child(
                text(level.label())
                    .font(theme::BODY)
                    .color(theme::muted())
                    .pr(12.0),
            )
    });
    let owner = (!known.owner.is_empty()).then(|| {
        let who = Who::User(known.owner.clone());
        access_row(s, id, who, Level::Owner, most, false)
    });
    let people = known.people.iter().filter(|(user, _)| *user != known.owner);
    let people =
        people.map(|(user, level)| access_row(s, id, Who::User(user.clone()), *level, most, edits));
    let channels = known.channels.iter().map(|(channel, level)| {
        access_row(s, id, Who::Channel(channel.clone()), *level, most, edits)
    });
    col()
        .w_full()
        .child(
            text("Who has access")
                .font(theme::BODY_BOLD)
                .color(theme::text())
                .pb(4.0),
        )
        .child(
            ui::scroller("share-access").max_h(200.0).children(
                everyone
                    .into_iter()
                    .chain(owner)
                    .chain(people)
                    .chain(channels),
            ),
        )
}

pub fn view(s: &State) -> El {
    let ui = &s.documents.share;
    let known = about(s, &ui.file);
    let noun = noun(s, &ui.file);
    let most = most(known);
    let level = ui.level.unwrap_or(most);
    let place = place::view(s, &ui.to, "share-to", "Search for channel or person", |s| {
        &mut s.documents.share.to
    });
    let pick = ui::select("share-level", level.label())
        .label("Access Level")
        .w(150.0)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let row = |next: Level| -> Row {
                Item::plain(next.label(), move |s, _| {
                    s.documents.share.level = Some(next);
                })
                .checked(next == level)
                .into()
            };
            levels(s, "share-level".into(), most, row, tx);
        });
    let ready = ui.to.chosen.is_some();
    let mut body = vec![
        row()
            .w_full()
            .gap(8.0)
            .items_start()
            .child(el().grow(1.0).shrink().child(place))
            .child(pick),
    ];
    if ready {
        body.push(composer::note_view(s));
    }
    body.extend(known.map(|known| access(s, &ui.file, known)));
    let ok = ui::button("share-ok", "Share", Look::Primary);
    let ok = if ready {
        ok.on_press(press)
    } else {
        ok.disabled(true).opacity(0.4)
    };
    let link = link(s, &ui.file);
    let title = match known.map(|known| known.title.as_str()) {
        Some(title) if !title.is_empty() => format!("Share “{title}”"),
        _ => format!("Share this {noun}"),
    };
    ui::modal(
        "share",
        &title,
        560.0,
        body,
        vec![
            ui::button("share-link", "Copy link", Look::Plain).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    tx.copy(link.clone());
                    s.toast("Link copied to clipboard".to_owned(), tx);
                },
            ),
            spacer(),
            ok,
        ],
        close,
    )
}
