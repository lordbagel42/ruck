//! The picture behind the people in a huddle, which is the same for everyone in it.

use rune::{Align, El, SurfaceFit, Tx, col, el, row, spacer, text};
use serde_json::Value;

use super::{Live, Panel};
use crate::icons::Icon;
use crate::overlay::{self, Overlay};
use crate::state::State;
use crate::ui::{self, Look};
use crate::{theme, ui::modal};

/// The pictures that Slack offers.
#[derive(Default)]
pub struct Themes {
    list: Option<Vec<Theme>>,
    /// The one that is chosen in the open window.
    chosen: String,
}

struct Theme {
    id: String,
    name: String,
    artist: String,
    category: String,
    /// The place of the category.
    order: i64,
    url: String,
    preview: String,
}

impl Themes {
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.list.iter().flatten().next().is_none()
    }
}

impl Theme {
    fn read(value: &Value) -> Option<Self> {
        let text = |key: &str| value[key].as_str().unwrap_or_default().to_owned();
        Some(Self {
            id: value["id"].as_str()?.to_owned(),
            name: text("name"),
            artist: text("artist"),
            category: text("category_name"),
            order: value["category_order"].as_i64().unwrap_or(0),
            url: text("url"),
            preview: text("preview_url"),
        })
    }
}

/// Asks for the pictures once.
pub fn load(s: &mut State) {
    if s.huddle.themes.list.is_some() {
        return;
    }
    s.huddle.themes.list = Some(Vec::new());
    let ask = |s: &mut State| {
        s.ask("huddles.listBackgrounds", Vec::new(), |s, result, _| {
            let Ok(answer) = result else {
                s.huddle.themes.list = None;
                return;
            };
            let list = answer["backgrounds"].as_array().into_iter().flatten();
            let mut list: Vec<Theme> = list.filter_map(Theme::read).collect();
            list.sort_by_key(|theme| theme.order);
            s.huddle.themes.list = Some(list);
        });
    };
    if s.huddle.live.is_some() {
        super::at_home(s, ask);
    } else {
        ask(s);
    }
}

fn current(s: &State, live: &Live) -> String {
    let store = s.store();
    let huddle = store.huddle(&live.channel);
    huddle.map_or_else(String::new, |huddle| huddle.theme.clone())
}

/// The picture behind the people, once it is loaded.
pub fn backdrop(s: &State, live: &Live) -> Option<El> {
    behind(s, &current(s, live))
}

/// The picture of a theme, to put behind something.
pub fn behind(s: &State, id: &str) -> Option<El> {
    let mut list = s.huddle.themes.list.iter().flatten();
    let theme = list.find(|theme| theme.id == id)?;
    // Some move. Their preview is a still picture.
    let url = if theme.url.ends_with(".mp4") || theme.url.is_empty() {
        &theme.preview
    } else {
        &theme.url
    };
    let picture = s.pictures.get_full(url).filter(|_| !url.is_empty())?;
    Some(
        el().key("huddle-theme")
            .a11y_hidden()
            .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .pixels_fit(picture.pixels(), SurfaceFit::Fill),
    )
}

pub fn open(s: &mut State, tx: &mut Tx) {
    let Some(live) = &s.huddle.live else { return };
    let chosen = s.draw_at(&live.team, |s| current(s, live));
    s.huddle.themes.chosen = chosen.unwrap_or_default();
    load(s);
    tx.instant();
    overlay::push(s, Overlay::Huddle(Panel::Themes));
}

fn save(s: &mut State, tx: &mut Tx) {
    overlay::close(s, tx);
    let Some(live) = &s.huddle.live else { return };
    let params = vec![
        ("huddle_id", live.room.clone()),
        ("background_id", s.huddle.themes.chosen.clone()),
    ];
    super::at_home(s, |s| {
        s.ask("huddles.update", params, |s, result, tx| {
            if let Err(error) = result {
                s.toast(format!("Could not change the theme. {error}"), tx);
            }
        });
    });
}

pub fn view(s: &State) -> El {
    let themes = &s.huddle.themes;
    let list = themes.list.as_deref().unwrap_or_default();
    let button = |theme: &Theme| {
        let on = theme.id == themes.chosen;
        let label = match (theme.name.as_str(), theme.artist.as_str()) {
            (name, "") => name.to_owned(),
            (name, artist) => format!("{name}, {artist}"),
        };
        let id = theme.id.clone();
        let plate = el().size(139.0, 92.0).radius(8.0).fill(theme::surface());
        let picture = match s.pictures.get(&theme.preview) {
            Some(picture) => plate
                .pixels_fit(picture.pixels(), SurfaceFit::Fill)
                .clip_rounded(8.0),
            None => plate,
        };
        let button = ui::plain_button(format!("huddle-theme-{id}"), &label)
            .role("radio")
            .checked(on)
            .size(143.0, 96.0)
            .center()
            .radius(8.0)
            .child(picture)
            .on_press(move |s: &mut State, _: &mut Tx| s.huddle.themes.chosen.clone_from(&id));
        if on {
            let mark = el()
                .size(20.0, 20.0)
                .radius(4.0)
                .center()
                .fill(theme::selected())
                .child(Icon::Check.el(16.0, theme::WHITE))
                .pin(None, Some(5.0), Some(5.0), None);
            button.border(2.0, theme::selected()).child(mark)
        } else {
            button
        }
    };
    let mut body = Vec::new();
    for part in list.chunk_by(|a, b| a.category == b.category) {
        body.push(
            text(&part[0].category)
                .font(theme::BODY_BOLD)
                .color(theme::text()),
        );
        let lines = part.chunks(3);
        body.push(
            col()
                .role("radiogroup")
                .label(&part[0].category)
                .gap(20.0)
                .children(lines.map(|line| row().gap(20.0).children(line.iter().map(button)))),
        );
    }
    if list.is_empty() {
        body.push(ui::loading("Loading themes"));
    }
    let hint = row()
        .grow(1.0)
        .shrink()
        .items_center()
        .child(
            text("Everyone in this huddle will see the same theme.")
                .font(theme::BODY)
                .color(theme::muted())
                .align(Align::Start)
                .wrap()
                .shrink(),
        )
        .child(spacer());
    modal(
        "huddle-themes",
        "Choose a huddle theme",
        520.0,
        body,
        vec![
            hint,
            ui::button("huddle-theme-cancel", "Cancel", Look::Plain).on_press(overlay::close),
            ui::button("huddle-theme-save", "Set Theme", Look::Primary)
                .default_button()
                .on_press(save),
        ],
        overlay::close,
    )
}
