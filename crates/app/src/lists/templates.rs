//! The window where a new list starts: empty, from a template, or from a file.

use rune::{Cursor, El, Tx, col, el, row, spacer, text};
use serde_json::{Value, json};
use taut_slack::Id;
use taut_slack::lists::List;

use super::cells::{self, Place, Spot};
use super::{import, make};
use crate::icons::Icon;
use crate::messages::body;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::theme;
use crate::ui::{self, Look};

/// How many fields and items the preview shows.
const SHOWN: [usize; 2] = [5, 8];

#[derive(Default)]
pub struct Ui {
    /// The channel that gets the list in a tab.
    channel: Option<Id>,
    templates: Option<Result<Vec<Template>, String>>,
    /// The chosen template. An empty list has none.
    chosen: Option<usize>,
}

struct Template {
    id: String,
    about: String,
    icon: String,
    /// The template as a list, with a few items.
    list: List,
}

impl Template {
    fn from_json(value: &Value) -> Option<Self> {
        let string = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
        let id = value["id"].as_str()?.to_owned();
        let file = json!({"id": id, "title": value["name"], "access": "read", "list_metadata": {"schema": value["schema"]}});
        let mut list = List::from_json(&file)?;
        let records = value["previewRecords"].as_array().into_iter().flatten();
        let records = records.enumerate().map(|(at, record)| {
            let mut record = record.clone();
            if record["id"].as_str().is_none_or(str::is_empty) {
                record["id"] = json!(format!("{id}-{at}"));
            }
            record
        });
        list.set_records(&records.collect());
        Some(Self {
            about: string("description"),
            icon: string("icon").trim_matches(':').to_owned(),
            id,
            list,
        })
    }
}

impl Ui {
    /// Whether Slack's templates are here.
    #[cfg(test)]
    pub fn is_ready(&self) -> bool {
        self.templates.is_some()
    }
}

/// Opens the window for a new list.
pub fn open(s: &mut State, channel: Option<Id>, tx: &mut Tx) {
    s.lists.templates = Ui {
        channel,
        ..Ui::default()
    };
    s.ask("lists.templates", Vec::new(), |s, answer, _| {
        let templates = answer.map(|answer| {
            // Slack gives the old form to teams that do not have the new one.
            let files = ["starter_template_files", "template_files"];
            let old = ["starter_templates", "templates"];
            let read = |keys: [&str; 2]| -> Vec<Template> {
                let all = keys.iter().filter_map(|key| answer[*key].as_array());
                all.flatten().filter_map(Template::from_json).collect()
            };
            let found = read(files);
            if found.is_empty() { read(old) } else { found }
        });
        s.lists.templates.templates = Some(templates);
    });
    tx.instant();
    overlay::push(s, Overlay::ListTemplates);
}

/// Chooses a template by its place, for the snapshots.
pub fn choose(s: &mut State, at: usize) {
    s.lists.templates.chosen = Some(at);
}

fn chosen(ui: &Ui) -> Option<&Template> {
    ui.templates.as_ref()?.as_ref().ok()?.get(ui.chosen?)
}

fn start(s: &mut State, tx: &mut Tx) {
    let ui = std::mem::take(&mut s.lists.templates);
    overlay::close(s, tx);
    let params = match chosen(&ui) {
        Some(template) => {
            let is_file = template.id.starts_with('F');
            let key = if is_file {
                "template_file_id"
            } else {
                "template_id"
            };
            vec![
                ("name", template.list.title.clone()),
                (key, template.id.clone()),
            ]
        }
        None => vec![("name", "Untitled list".to_owned())],
    };
    make(s, ui.channel, params, None);
}

pub fn view(s: &State) -> El {
    let ui = &s.lists.templates;
    let mut lines = vec![entry(
        "list-template-blank",
        "Blank list",
        Icon::Plus.el(18.0, theme::text()),
        ui.chosen.is_none(),
        |s, _| s.lists.templates.chosen = None,
    )];
    lines.push(entry(
        "list-template-import",
        "Import a list",
        Icon::Upload.el(18.0, theme::text()),
        false,
        |s, tx| {
            let channel = std::mem::take(&mut s.lists.templates).channel;
            overlay::close(s, tx);
            import::open(s, channel, tx);
        },
    ));
    let heading = text("Templates")
        .font(theme::LABEL_BOLD)
        .color(theme::muted())
        .px(12.0)
        .pt(16.0)
        .pb(6.0);
    match &ui.templates {
        None => lines.extend([heading, ui::loading("Loading the templates")]),
        Some(Err(error)) => lines.push(ui::notice(
            Icon::CheckList,
            "The templates did not load",
            error,
        )),
        Some(Ok(templates)) if templates.is_empty() => {}
        Some(Ok(templates)) => {
            lines.push(heading);
            lines.extend(templates.iter().enumerate().map(|(at, template)| {
                let icon = if template.icon.is_empty() {
                    Icon::CheckList.el(18.0, theme::link())
                } else {
                    body::emoji(s, &template.icon, 18.0)
                };
                entry(
                    &format!("list-template-{}", template.id),
                    &template.list.title,
                    icon,
                    ui.chosen == Some(at),
                    move |s, _| choose(s, at),
                )
            }));
        }
    }
    let side = ui::scroller("list-templates-side")
        .w(260.0)
        .h_full()
        .px(16.0)
        .py(24.0)
        .border_sides([0.0, 1.0, 0.0, 0.0], theme::border())
        .children(lines);
    let chrome = s.prefs.chrome();
    let chosen = chosen(ui);
    let (title, about) = match chosen {
        Some(template) => (template.list.title.as_str(), template.about.as_str()),
        None => (
            "Untitled list",
            "Start with an empty list, and add your own fields.",
        ),
    };
    let mut large = theme::INTRO;
    large.line_height = 35.0;
    let page = col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(28.0)
        .pt(24.0)
        .gap(8.0)
        .radius(12.0)
        .border(1.0, theme::border())
        .fill(theme::bg())
        .clip_rounded(12.0)
        .child(text(title.to_owned()).font(large).color(theme::text()))
        .child(
            text(about.to_owned())
                .font(theme::BODY)
                .color(theme::text())
                .wrap(),
        )
        .children(chosen.map(|template| sample(s, &template.list)));
    let ok = if chosen.is_some() {
        "Use Template"
    } else {
        "Create List"
    };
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
            row().w_full().child(spacer()).child(
                ui::button("list-template-use", ok, Look::Primary)
                    .default_button()
                    .on_press(start),
            ),
        )
        .child(
            ui::plain_button("list-templates-close", "Close")
                .size(32.0, 32.0)
                .radius(6.0)
                .hover_brightness(1.2)
                .pin(None, Some(10.0), Some(12.0), None)
                .child(Icon::Close.el(20.0, chrome.on_window))
                .on_press(overlay::close),
        );
    let window = row()
        .key("list-templates")
        .role("dialog")
        .label("New list")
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

fn entry(
    key: &str,
    label: &str,
    icon: El,
    chosen: bool,
    run: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let line = row()
        .key(key.to_owned())
        .role("option")
        .label(label.to_owned())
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
        .child(icon)
        .child(
            text(label.to_owned())
                .font(theme::BODY)
                .color(if chosen {
                    theme::on_color()
                } else {
                    theme::text()
                })
                .shrink()
                .truncate(),
        )
        .on_press(run);
    if chosen {
        line.fill(theme::selected())
    } else {
        line.hover_fill(theme::hover())
    }
}

/// The fields of a template with its first items. Nothing in it reacts.
fn sample(s: &State, list: &List) -> El {
    let [fields, items] = SHOWN;
    let columns: Vec<_> = list.columns.iter().take(fields).collect();
    let cell = |first: bool, content: El| {
        row()
            .w(if first { 220.0 } else { 130.0 })
            .min_h(40.0)
            .px(12.0)
            .center_y()
            .child(content)
    };
    let head = columns.iter().enumerate().map(|(at, column)| {
        let name = text(column.name.clone())
            .font(theme::LABEL)
            .color(theme::muted())
            .shrink()
            .truncate();
        cell(at == 0, name)
    });
    let lines = list.records.iter().take(items).map(|record| {
        let cells = columns.iter().enumerate().map(|(at, column)| {
            let spot = Spot {
                list: &list.id,
                record: &record.id,
                column,
                place: Place::Table,
                wrap: false,
            };
            cell(
                at == 0,
                cells::value(s, &spot, record.cell(column).as_ref()),
            )
        });
        row()
            .w_full()
            .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
            .children(cells)
    });
    col()
        .mt(16.0)
        .w_full()
        .radius(8.0)
        .border(1.0, theme::border())
        .clip_rounded(8.0)
        .child(row().w_full().fill(cells::frame()).children(head))
        .children(lines)
}
