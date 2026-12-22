//! The window with the canvases that a new one can start from.

use rune::{Cursor, Cx, El, TextEdit, Tx, col, el, row, spacer, text};
use serde_json::Value;
use taut_slack::Id;

use super::clone;
use crate::channel_tabs::{self, Tab};
use crate::icons::Icon;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::ui::{self, Look};
use crate::{canvas, theme};

/// Where the new canvas goes.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum To {
    /// To the user alone.
    #[default]
    Me,
    Channel(Id),
    /// Into a canvas that is still empty.
    Canvas(Id),
}

#[derive(Default)]
pub struct Ui {
    to: To,
    groups: Option<Result<Vec<Group>, String>>,
    chosen: Id,
    query: TextEdit,
}

struct Group {
    title: String,
    templates: Vec<Template>,
}

struct Template {
    id: Id,
    title: String,
    owner: Id,
}

/// Opens the window.
pub fn open(s: &mut State, to: To, tx: &mut Tx) {
    s.documents.templates = Ui {
        to,
        ..Ui::default()
    };
    let params = vec![("section_type", "all".to_owned())];
    s.ask("canvases.getTemplates", params, |s, answer, _| {
        let groups = answer.map(|answer| groups(s, &answer));
        let first = groups.as_ref().ok().and_then(|groups| {
            let template = groups.first()?.templates.first()?;
            Some(template.id.clone())
        });
        s.documents.templates.groups = Some(groups);
        if let Some(first) = first {
            choose(s, &first);
        }
    });
    tx.instant();
    overlay::push(s, Overlay::Templates);
    tx.focus_when_shown("template-search", false);
}

fn groups(s: &State, answer: &Value) -> Vec<Group> {
    let team = s.store().team.name.clone();
    let kinds = [
        ("created_by_user", "Your templates".to_owned()),
        ("shared_with_user", "Shared with you".to_owned()),
        ("created_by_org", format!("Created by {team}")),
        ("canned_templates", "Templates".to_owned()),
    ];
    let groups = kinds.into_iter().map(|(kind, title)| {
        let templates = answer[kind].as_array().into_iter().flatten();
        let templates = templates.filter_map(|file| {
            let text = |key: &str| file[key].as_str().unwrap_or_default();
            Some(Template {
                id: Id::new(file["id"].as_str()?),
                title: text("title").to_owned(),
                owner: Id::new(text("user")),
            })
        });
        Group {
            title,
            templates: templates.collect(),
        }
    });
    groups.filter(|group| !group.templates.is_empty()).collect()
}

fn choose(s: &mut State, id: &Id) {
    s.documents.templates.chosen = id.clone();
    canvas::load(s, id);
}

/// Whether a canvas is only here as the picture of a template.
pub fn shows(s: &State, id: &Id) -> bool {
    s.documents.templates.chosen == *id && matches!(s.overlay, Some(Overlay::Templates))
}

/// Makes the canvas.
fn make(s: &mut State, tx: &mut Tx) {
    let ui = std::mem::take(&mut s.documents.templates);
    overlay::close(s, tx);
    let channel = match ui.to {
        To::Me => return clone(s, &ui.chosen, true),
        To::Canvas(target) => return fill(s, &ui.chosen, target, false),
        To::Channel(channel) => channel,
    };
    let known = s.store().channel(&channel).cloned();
    if let Some(target) = known.and_then(|channel| channel.canvas) {
        return fill(s, &ui.chosen, target, true);
    }
    let content = serde_json::json!({"type": "markdown", "markdown": ""}).to_string();
    let params = vec![
        ("channel_id", channel.to_string()),
        ("document_content", content),
    ];
    s.ask(
        "conversations.canvases.create",
        params,
        move |s, answer, tx| match answer.map(|answer| answer["canvas_id"].as_str().map(Id::new)) {
            Ok(Some(target)) => fill(s, &ui.chosen, target, true),
            Ok(None) => s.toast("Slack made no canvas".to_owned(), tx),
            Err(error) => s.toast(format!("Could not make the canvas. {error}"), tx),
        },
    );
}

/// Puts a template into a canvas that is there. `shows` opens it in its tab.
fn fill(s: &mut State, template: &Id, target: Id, shows: bool) {
    let params = vec![
        ("file_id", template.to_string()),
        ("target_file_id", target.to_string()),
        ("keep_original_title", "true".to_owned()),
    ];
    s.ask(
        "quip.cloneCanvas",
        params,
        move |s, answer, tx| match answer {
            Ok(_) => {
                canvas::load(s, &target);
                if shows {
                    channel_tabs::show(s, Tab::Canvas(target), tx);
                }
            }
            Err(error) => s.toast(format!("Could not use the template. {error}"), tx),
        },
    );
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let ui = &s.documents.templates;
    let query = ui.query.text.trim().to_lowercase();
    let list = match &ui.groups {
        None => vec![ui::loading("Loading the templates")],
        Some(Err(error)) => vec![ui::notice(
            Icon::Canvas,
            "The templates did not load",
            error,
        )],
        Some(Ok(groups)) => {
            let mut out = Vec::new();
            for group in groups {
                let fits = |template: &&Template| template.title.to_lowercase().contains(&query);
                let found: Vec<&Template> = group.templates.iter().filter(fits).collect();
                if found.is_empty() {
                    continue;
                }
                out.push(
                    text(group.title.clone())
                        .font(theme::LABEL_BOLD)
                        .color(theme::muted())
                        .px(12.0)
                        .pt(16.0)
                        .pb(6.0)
                        .truncate(),
                );
                out.extend(found.into_iter().map(|template| line(ui, template)));
            }
            if out.is_empty() {
                out.push(ui::notice(
                    Icon::Search,
                    "Nothing turned up",
                    "Try different keywords or check for typos.",
                ));
            }
            out
        }
    };
    let side = col()
        .w(260.0)
        .h_full()
        .min_h(0.0)
        .px(16.0)
        .pt(24.0)
        .border_sides([0.0, 1.0, 0.0, 0.0], theme::border())
        .child(ui::search_field(
            &ui.query,
            "template-search",
            "Search all templates",
            |s| &mut s.documents.templates.query,
        ))
        .child(ui::scroller("template-list").grow(1.0).children(list));
    let chosen = ui.groups.iter().flatten().flatten();
    let chosen = chosen
        .flat_map(|group| &group.templates)
        .find(|template| template.id == ui.chosen);
    let owner = chosen.map(|template| {
        let name = s.user_name(&template.owner);
        if *template.owner == *"USLACKBOT" {
            "Created by Slack".to_owned()
        } else {
            format!("Created by {name}")
        }
    });
    let page = col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .radius(12.0)
        .border(1.0, theme::border())
        .fill(theme::bg())
        .clip_rounded(12.0)
        .children(chosen.map(|template| canvas::view(s, &template.id, cx)));
    let ok = ui::button("template-use", "Use Template", Look::Primary);
    let ok = if chosen.is_some() {
        ok.on_press(make)
    } else {
        ok.disabled(true).opacity(0.4)
    };
    let chrome = s.prefs.chrome();
    let preview = col()
        .grow(1.0)
        .shrink()
        .h_full()
        .min_h(0.0)
        .px(52.0)
        .pt(48.0)
        .pb(20.0)
        .gap(16.0)
        .fill(chrome.window)
        .child(page)
        .child(
            row()
                .w_full()
                .h(36.0)
                .center_y()
                .children(owner.map(|owner| text(owner).font(theme::BODY).color(chrome.on_window)))
                .child(spacer())
                .child(ok),
        )
        .child(
            ui::plain_button("templates-close", "Close")
                .size(32.0, 32.0)
                .center()
                .radius(6.0)
                .hover_brightness(1.2)
                .pin(None, Some(10.0), Some(12.0), None)
                .child(Icon::Close.el(20.0, chrome.on_window))
                .on_press(overlay::close),
        );
    let window = row()
        .key("templates")
        .role("dialog")
        .label("Canvas Templates")
        .modal_tx(true, overlay::close)
        .w(1102.0)
        .h(597.0)
        .shrink()
        .min_h(0.0)
        .radius(8.0)
        .clip_rounded(8.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .child(side)
        .child(preview);
    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .center()
        .padding(24.0)
        .fill(theme::scrim())
        .child(window)
}

fn line(ui: &Ui, template: &Template) -> El {
    let id = template.id.clone();
    let chosen = ui.chosen == id;
    let line = row()
        .key(format!("template-{id}"))
        .role("option")
        .label(template.title.clone())
        .a11y_selected(chosen)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .h(36.0)
        .px(12.0)
        .gap(10.0)
        .center_y()
        .radius(6.0)
        .child(Icon::Canvas.el(18.0, theme::link()))
        .child(
            text(template.title.clone())
                .font(theme::BODY)
                .color(theme::text())
                .shrink()
                .truncate(),
        )
        .on_press(move |s: &mut State, _: &mut Tx| choose(s, &id));
    if chosen {
        line.fill(theme::selected())
    } else {
        line.hover_fill(theme::hover())
    }
}
