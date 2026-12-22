//! The side pane with the people and the channels of a user group.

use rune::{Cursor, El, Tx, col, el, row, spacer, text};
use taut_slack::Id;

use crate::cards::Load;
use crate::icons::Icon;
use crate::state::{Pane, State};
use crate::{details, sidebar, theme, ui};

#[derive(Default)]
pub struct Ui {
    load: Load,
    people: Vec<Id>,
    /// The channels are open, not the people.
    channels: bool,
}

pub fn open(s: &mut State, id: &Id, tx: &mut Tx) {
    s.profile.group = Ui {
        load: Load::Now,
        ..Ui::default()
    };
    s.open_pane(Some(Pane::Group(id.clone())), tx);
    let params = vec![
        ("usergroups", id.to_string()),
        ("include_users", "true".into()),
        ("include_count", "true".into()),
    ];
    let id = id.clone();
    s.ask("subteams.info", params, move |s, result, _| {
        if ![s.pane.as_ref(), s.split.last()].contains(&Some(&Pane::Group(id))) {
            return;
        }
        let ui = &mut s.profile.group;
        match result {
            Ok(found) => {
                let users = found["subteams"][0]["users"]
                    .as_array()
                    .into_iter()
                    .flatten();
                ui.people = users.filter_map(|id| Some(Id::new(id.as_str()?))).collect();
                ui.load = Load::Done;
            }
            Err(error) => ui.load = Load::Failed(error),
        }
    });
}

pub fn view(s: &State, id: &Id) -> El {
    let ui = &s.profile.group;
    let group = { s.store().usergroup(id).cloned() };
    let group = group.unwrap_or_default();
    let line = |words: String, font, color| {
        (!words.is_empty()).then(|| text(words).font(font).color(color).w_full().wrap())
    };
    let about = col()
        .w_full()
        .px(16.0)
        .pt(12.0)
        .pb(12.0)
        .children(line(group.name, theme::TITLE, theme::body()))
        .children(line(group.about, theme::BODY, theme::text()))
        .child(el().h(4.0))
        .children(line(
            format!("@{}", group.handle),
            theme::LABEL_BOLD,
            theme::muted(),
        ));
    let tab = |key: &str, label: &str, count: usize, here: bool| {
        let color = if here { theme::text() } else { theme::muted() };
        let under = el()
            .pin(Some(0.0), None, Some(0.0), Some(0.0))
            .h(2.0)
            .fill(theme::tab_line());
        row()
            .key(key.to_owned())
            .role("tab")
            .label(label)
            .focus_selected(here)
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .grow(1.0)
            .h(32.0)
            .gap(4.0)
            .center()
            .child(text(label).font(theme::LABEL_BOLD).color(color))
            .child(text(count.to_string()).font(theme::LABEL).color(color))
            .children(here.then_some(under))
    };
    let count = ui.people.len().max(group.count as usize);
    let tabs = row()
        .role("tablist")
        .focus_group()
        .w_full()
        .px(8.0)
        .gap(28.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(
            tab("group-people-tab", "Members", count, !ui.channels)
                .on_press(|s: &mut State| s.profile.group.channels = false),
        )
        .child(
            tab(
                "group-channels-tab",
                "Channels",
                group.channels.len(),
                ui.channels,
            )
            .on_press(|s: &mut State| s.profile.group.channels = true),
        );
    let (rows, empty): (Vec<El>, _) = if ui.channels {
        let rows = group.channels.iter().map(|id| channel(s, id));
        let detail = "New members come into the channels of a group by themselves.";
        (
            rows.collect(),
            Load::Done.view(
                group.channels.is_empty(),
                Icon::Hash,
                "No channels yet",
                detail,
            ),
        )
    } else {
        let rows = ui.people.iter().map(|id| {
            details::person(s, id)
                .px(12.0)
                .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        });
        (
            rows.collect(),
            ui.load.view(
                ui.people.is_empty(),
                Icon::People,
                "Nobody is in this group",
                "An admin of the workspace adds people to it.",
            ),
        )
    };
    let list = empty.unwrap_or_else(|| {
        ui::scroller(if ui.channels {
            "group-channels"
        } else {
            "group-people"
        })
        .grow(1.0)
        .children(rows)
    });
    let header = row()
        .w_full()
        .h(49.0)
        .pl(16.0)
        .pr(12.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .children(ui::back(s))
        .child(text("User Group").font(theme::TITLE).color(theme::text()))
        .child(spacer())
        .children(ui::pane_close(s, "group-close"));
    col()
        .key("group")
        .role("complementary")
        .label("User Group")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(header)
        .child(about)
        .child(tabs)
        .child(list)
}

fn channel(s: &State, id: &Id) -> El {
    let name = s.channel_name(id);
    let mark = s
        .store()
        .channel(id)
        .map(|channel| sidebar::channel_mark(s, channel, theme::body()));
    let open = id.clone();
    row()
        .key(format!("group-channel-{id}"))
        .role("button")
        .label(&*name)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .h(61.0)
        .px(12.0)
        .gap(2.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .hover_fill(theme::hover())
        .children(mark)
        .child(
            text(name.to_string())
                .font(theme::BODY_BOLD)
                .color(theme::body())
                .shrink()
                .truncate(),
        )
        .on_press(move |s: &mut State, tx: &mut Tx| s.open_channel(&open, tx))
}
