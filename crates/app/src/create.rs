//! The window that makes a channel.

use rune::{Align, El, TextEdit, Tx, col, row, text, text_input};
use taut_slack::Id;

use crate::icons::Icon;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::ui::{self, Look};
use crate::{details, settings, theme};

/// The longest name that Slack takes.
const LONGEST: usize = 80;

#[derive(Default)]
pub struct Ui {
    /// The name is done, and the user says who can find the channel.
    named: bool,
    name: TextEdit,
    private: bool,
    error: Option<String>,
    busy: bool,
}

pub fn open(s: &mut State, tx: &mut Tx) {
    s.create = Ui::default();
    overlay::push(s, Overlay::CreateChannel);
    tx.focus_when_shown("channel-name", false);
}

/// Goes from the name to the question who can find the channel, and then makes it.
fn next(s: &mut State, tx: &mut Tx) {
    if s.create.named {
        save(s, tx);
    } else if !clean(&s.create.name.text).is_empty() {
        s.create.named = true;
        s.create.error = None;
        tx.focus_when_shown("create-save", false);
    }
}

fn back(s: &mut State, tx: &mut Tx) {
    s.create.named = false;
    tx.focus_when_shown("channel-name", false);
}

/// The name as Slack keeps it.
fn clean(name: &str) -> String {
    let name = name.trim().trim_start_matches('#').to_lowercase();
    let plain = |c: char| {
        if c.is_whitespace() || c == '.' {
            '-'
        } else {
            c
        }
    };
    name.chars().map(plain).take(LONGEST).collect()
}

fn save(s: &mut State, _: &mut Tx) {
    if s.create.busy {
        return;
    }
    let name = clean(&s.create.name.text);
    s.create.busy = true;
    s.create.error = None;
    let mut params = vec![("name", name), ("is_private", s.create.private.to_string())];
    let workspace = {
        let store = s.store();
        let workspace = store.team.workspace();
        (*workspace != store.team.id).then(|| workspace.to_string())
    };
    // An organization has to know which of its workspaces gets the channel.
    params.extend(workspace.map(|id| ("team_id", id)));
    s.ask("conversations.create", params, |s, result, tx| {
        s.create.busy = false;
        match result {
            Ok(made) => {
                let Some(id) = made["channel"]["id"].as_str().map(Id::new) else {
                    return;
                };
                if let Some(channel) = taut_slack::model::Channel::from_json(&made["channel"]) {
                    let event = taut_slack::engine::Event::Channel(Box::new(channel));
                    s.store_mut().apply(event, std::time::Instant::now());
                }
                overlay::close(s, tx);
                s.open_channel(&id, tx);
                details::open(s, &id, details::Tab::Members, tx);
            }
            Err(error) => {
                // Slack's words are about the name.
                back(s, tx);
                s.create.error = Some(match error.as_str() {
                    e if e.contains("name taken") => "A channel has this name already.".into(),
                    e if e.contains("invalid name") => {
                        "Use only letters, numbers, hyphens and underscores.".into()
                    }
                    e if e.contains("restricted action") => {
                        "This workspace does not let you make channels.".into()
                    }
                    _ => error,
                });
            }
        }
    });
}

pub fn view(s: &State) -> El {
    let ui = &s.create;
    let (key, page) = if ui.named {
        ("channel-visibility", visibility(s))
    } else {
        ("channel-naming", name_field(ui))
    };
    let mut body = vec![col().key(key).w_full().gap(14.0).children(page)];
    body.extend(ui.error.as_deref().map(ui::alert));
    let mut buttons = vec![ui::step(Some(if ui.named {
        "Step 2 of 2"
    } else {
        "Step 1 of 2"
    }))];
    if ui.named {
        buttons.push(ui::button("create-back", "Back", Look::Plain).on_press(back));
    }
    let word = match (ui.named, ui.busy) {
        (false, _) => "Next",
        (true, false) => "Create",
        (true, true) => "Creating…",
    };
    let ok = ui::button("create-save", word, Look::Primary);
    buttons.push(if ui.busy || clean(&ui.name.text).is_empty() {
        ui::off_button("create-save", word)
    } else {
        ok.default_button().on_press(next)
    });
    ui::modal_about(
        "create-channel",
        "Create a channel",
        ui.named.then(|| about(ui)),
        520.0,
        body,
        buttons,
        overlay::close,
    )
}

fn name_field(ui: &Ui) -> Vec<El> {
    let left = LONGEST.saturating_sub(ui.name.text.trim().chars().count());
    let field = row()
        .w_full()
        .h(46.0)
        .px(14.0)
        .gap(8.0)
        .center_y()
        .radius(12.0)
        .border(1.0, theme::input_edge())
        .focus_within_ring(1.0, -1.0, theme::link())
        .child(ui::glow("channel-name").radius(12.0))
        .child(Icon::Hash.el(18.0, theme::text()))
        .child(
            text_input(&ui.name, theme::SUBTITLE)
                .key("channel-name")
                .label("Name")
                .single_line()
                .placeholder("e.g. plan-budget", theme::faint())
                .color(theme::text())
                .grow(1.0)
                .shrink()
                .h(44.0)
                .align_y(Align::Center)
                .no_focus_ring()
                .on_edit(|s: &mut State| &mut s.create.name),
        )
        .child(
            text(left.to_string())
                .font(theme::SUBTITLE)
                .color(theme::muted()),
        );
    let hint = "Channels are where conversations happen around a topic. Use a name that is easy to find and understand.";
    vec![
        text("Name").font(theme::BODY_BOLD).color(theme::body()),
        field,
        text(hint)
            .font(theme::LABEL)
            .color(theme::muted())
            .w_full()
            .mt(-8.0)
            .wrap(),
    ]
}

/// The channel's mark and name, under the title.
fn about(ui: &Ui) -> El {
    let icon = if ui.private { Icon::Lock } else { Icon::Hash };
    row()
        .gap(2.0)
        .center_y()
        .child(icon.el(14.0, theme::text()))
        .child(
            text(clean(&ui.name.text))
                .font(theme::LABEL)
                .color(theme::text())
                .shrink()
                .truncate(),
        )
}

fn visibility(s: &State) -> Vec<El> {
    let ui = &s.create;
    let public = format!("Public — anyone in *{}*", s.store().team.name);
    let private = "Private — only specific people";
    let detail = "Can only be viewed or joined by invitation";
    vec![
        text("Visibility")
            .font(theme::BODY_BOLD)
            .color(theme::text()),
        settings::option("channel-public", &public, "", !ui.private, true)
            .mt(-8.0)
            .on_press(|s: &mut State| s.create.private = false),
        settings::option("channel-private", private, detail, ui.private, true)
            .mt(-12.0)
            .mb(16.0)
            .on_press(|s: &mut State| s.create.private = true),
    ]
}

/// The second step, for a picture of it.
pub fn scene(s: &mut State, tx: &mut Tx) {
    open(s, tx);
    s.create.name = TextEdit::new("plan-budget");
    next(s, tx);
}
