//! Draws the content of a message. Search results, previews and profiles use it too.

use rune::{El, SurfaceFit, el, text};
use taut_slack::body::{self, Body, Inline};
use taut_slack::emoji;

use crate::state::State;
use crate::theme;

pub fn view(s: &State, content: &Body) -> Vec<El> {
    vec![
        text(plain(s, content))
            .font(theme::BODY)
            .color(theme::text())
            .w_full()
            .wrap(),
    ]
}

/// The content as text, with mentions as names, for previews, copying and notifications.
pub fn plain(s: &State, content: &Body) -> String {
    body::plain_text(content, |item| match item {
        Inline::User(user, _) => format!("@{}", s.user_name(user)),
        Inline::Channel { id, .. } => format!("#{}", s.channel_name(id)),
        Inline::Usergroup { handle, .. } => format!("@{}", handle.as_deref().unwrap_or("group")),
        _ => String::new(),
    })
}

/// A standard or custom emoji by its name, without colons.
pub fn emoji(s: &State, name: &str, size: f32) -> El {
    if let Some(glyph) = emoji::unicode(name) {
        let mut style = theme::BODY;
        style.size = size;
        style.line_height = size * 1.2;
        return text(glyph).font(style);
    }
    let url = s.store().emoji.get(name).cloned();
    let picture = el().size(size, size);
    match url.and_then(|url| s.pictures.get(&url)) {
        Some(image) => picture.pixels_fit(image.pixels(), SurfaceFit::Fit),
        None => picture,
    }
}
