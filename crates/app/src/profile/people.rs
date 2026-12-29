//! Who somebody works for, and who works for them.

use ruck_slack::Id;
use rune::{Cursor, El, Tx, col, row, text};
use serde_json::Value;

use crate::state::State;
use crate::ui::{self, Look};
use crate::{directory, org_chart, theme};

/// How many people a list shows first, and at most.
const FIRST: usize = 7;
const MOST: usize = 100;

/// The part "Organization" of a profile.
#[derive(Clone, Debug)]
pub struct People {
    title: String,
    /// The lead, then the reports.
    lists: Vec<List>,
    /// The user wants to see more than the first ones.
    all: bool,
}

#[derive(Clone, Debug)]
struct List {
    label: String,
    people: Vec<Id>,
}

impl People {
    pub fn from_json(section: &Value) -> Option<Self> {
        let elements = || section["profileElements"].as_array().into_iter().flatten();
        // Slack names each element after the field it holds, or a custom key,
        // and types it `PERSON`.
        let lists = elements()
            .filter(|element| element["type"] == "PERSON")
            .filter_map(|element| {
                let people = element["persons"].as_array()?.iter();
                let people: Vec<Id> = people.filter_map(Value::as_str).map(Id::new).collect();
                (!people.is_empty()).then(|| List {
                    label: element["label"].as_str().unwrap_or_default().to_owned(),
                    people,
                })
            });
        let lists: Vec<List> = lists.collect();
        (!lists.is_empty()).then(|| Self {
            title: section["label"].as_str().unwrap_or_default().to_owned(),
            lists,
            all: false,
        })
    }
}

pub fn view(s: &State, user: &Id) -> Option<El> {
    let people = s.profile.people.get(user)?;
    let chart = org_chart::is_on(s);
    let lists = people.lists.iter().map(|list| {
        let count = list.people.len();
        let shown = if people.all { MOST } else { FIRST };
        let badge = (count > 1).then(|| {
            text(count.min(MOST).to_string())
                .font(theme::SMALL_BOLD)
                .color(theme::muted())
                .px(6.0)
        });
        let more = (count > shown && !people.all).then(|| {
            let rest = count - shown;
            let word = if rest == 1 { "report" } else { "reports" };
            let user = user.clone();
            ui::link("profile-reports", &format!("See {rest} more direct {word}"))
                .self_start()
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    if org_chart::is_on(s) {
                        directory::open_org_chart(s, &user, tx);
                    } else if let Some(people) = s.profile.people.get_mut(&user) {
                        people.all = true;
                    }
                })
        });
        col()
            .w_full()
            .gap(12.0)
            .child(
                row()
                    .gap(4.0)
                    .center_y()
                    .child(
                        text(list.label.clone())
                            .font(theme::LABEL_BOLD)
                            .color(theme::muted()),
                    )
                    .children(badge),
            )
            .children(list.people.iter().take(shown).map(|id| person(s, id)))
            .children(more)
    });
    let button = chart.then(|| {
        let user = user.clone();
        ui::button("profile-org-chart", "View Org Chart", Look::Plain)
            .self_start()
            .on_press(move |s: &mut State, tx: &mut Tx| directory::open_org_chart(s, &user, tx))
    });
    Some(
        super::section(&people.title)
            .children(lists)
            .children(button),
    )
}

fn person(s: &State, id: &Id) -> El {
    let name = s.user_name(id).to_string();
    let title = s.store().user(id).map(|user| user.title.clone());
    let title = title.unwrap_or_default();
    let title = (!title.is_empty()).then(|| {
        text(title)
            .font(theme::LABEL)
            .color(theme::muted())
            .truncate()
    });
    let open = id.clone();
    row()
        .key(format!("profile-person-{id}"))
        .role("button")
        .label(format!("Open the profile of {name}"))
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover_group()
        .w_full()
        .h(36.0)
        .gap(12.0)
        .center_y()
        .on_press(move |s: &mut State, tx: &mut Tx| s.open_profile(&open, tx))
        .child(ui::avatar(
            &s.pictures,
            s.store().user(id).map(AsRef::as_ref),
            36.0,
        ))
        .child(
            col()
                .shrink()
                .child(
                    text(name)
                        .font(theme::BODY_BOLD)
                        .color(theme::body())
                        .truncate(),
                )
                .children(title),
        )
}
