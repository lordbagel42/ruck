//! Small parts that every view uses.

use rune::{Cursor, El, IntoMemoKey, SurfaceFit, el, row, text};
use taut_slack::model::User;

use crate::icons::Icon;
use crate::images::Pictures;
use crate::theme;

pub fn avatar(pictures: &Pictures, user: Option<&User>, size: f32) -> El {
    let square = el()
        .size(size, size)
        .radius(size * 0.22)
        .fill(theme::RAISED);
    let url = user.and_then(|user| {
        let large = user.avatar_large.as_deref().filter(|_| size > 48.0);
        large.or(user.avatar.as_deref())
    });
    match url.and_then(|url| pictures.get(url)) {
        Some(image) => square.pixels_fit(image.pixels(), SurfaceFit::Fill),
        None => square,
    }
}

pub fn icon_button(key: impl IntoMemoKey, label: &str, icon: Icon) -> El {
    el().key(key)
        .role("button")
        .label(label)
        .help(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .size(28.0, 28.0)
        .center()
        .radius(6.0)
        .hover_fill(theme::HOVER)
        .press_fill(theme::PRESS)
        .child(icon.el(18.0, theme::MUTED))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Plain,
    Primary,
    Danger,
}

pub fn button(key: impl IntoMemoKey, label: &str, look: Look) -> El {
    let button = row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .h(34.0)
        .px(14.0)
        .center()
        .radius(8.0);
    let button = match look {
        Look::Plain => button.border(1.0, theme::BORDER).hover_fill(theme::HOVER),
        Look::Primary => button.fill(theme::GREEN).hover_brightness(1.1),
        Look::Danger => button.fill(theme::RED).hover_brightness(1.1),
    };
    button.child(text(label).font(theme::LABEL_BOLD).color(theme::STRONG))
}
