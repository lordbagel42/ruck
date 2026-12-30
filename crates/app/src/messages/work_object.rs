//! The card Slack draws for an app's Work Object: a task, file or other entity.

use ruck_slack::model::{Attachment, Message, WorkObject};
use rune::{Cursor, El, Tx, col, el, row, text};

use super::body::Paint;
use super::{Spot, body, files, links, when};
use crate::blocks::Host;
use crate::state::State;
use crate::theme;

/// The widest Slack draws this card.
const WIDTH: f32 = 480.0;

pub fn view(
    s: &State,
    spot: &Spot,
    message: &Message,
    attachment: &Attachment,
    work: &WorkObject,
) -> El {
    let url = work
        .url
        .clone()
        .or_else(|| attachment.title_link.clone())
        .unwrap_or_default();
    let title = if work.title.is_empty() {
        attachment.title.clone().unwrap_or_default()
    } else {
        work.title.clone()
    };
    let paint = Paint {
        color: theme::text(),
        jumbo: false,
        host: Some(Host::Message(&spot.channel, message)),
        ..Paint::default()
    };
    let mut content = col().w_full().items_start().child(header(s, &title, work));
    for field in &work.fields {
        let mut part = col().w_full().gap(2.0).items_start();
        if !field.label.is_empty() {
            part = part.child(
                text(field.label.clone())
                    .font(theme::CAPTION)
                    .color(theme::muted()),
            );
        }
        if !field.body.is_empty() {
            part = part.children(body::draw(s, &field.body, paint));
        }
        if let Some(image) = &field.image {
            part = part.child(files::fitted(s, image, [WIDTH, 240.0], 8.0).mt(2.0));
        }
        content = content.child(part);
    }
    if let Some(secs) = work.updated {
        content = content
            .child(el().w_full().h(1.0).fill(theme::border()).my(2.0))
            .child(
                text(details(secs, s.store().prefs.hours_24))
                    .font(theme::CAPTION)
                    .color(theme::muted()),
            );
    }
    let out = col()
        .max_w(WIDTH)
        .w_full()
        .mt(4.0)
        .mb(6.0)
        .padding(16.0)
        .radius(12.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .hover_border(theme::edge())
        .hover_group()
        .key(format!("work-object-{}", attachment.id))
        .role("link")
        .label(title)
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut State, tx: &mut Tx| body::follow(s, &url, tx))
        .child(content);
    let out = match attachment.author.clone() {
        Some(name) => {
            let icon = attachment
                .author_icon
                .as_deref()
                .map(|icon| files::square(s, icon, 16.0, 3.0));
            let line = row()
                .gap(6.0)
                .items_center()
                .my(2.0)
                .children(icon)
                .child(text(name).font(theme::CAPTION_BOLD).color(theme::muted()));
            col().items_start().child(line).child(out)
        }
        None => col().items_start().child(out),
    };
    links::removable(s, spot, message, attachment, out)
}

fn header(s: &State, title: &str, work: &WorkObject) -> El {
    let icon = work
        .icon
        .as_ref()
        .map(|icon| files::square(s, &icon.url, 36.0, 8.0));
    let mut words = col().grow(1.0).shrink().min_w(0.0).items_start();
    if !title.is_empty() {
        words = words.child(
            text(title)
                .font(theme::BODY_BOLD)
                .color(theme::text())
                .shrink()
                .wrap(),
        );
    }
    if !work.subtitle.is_empty() {
        words = words.child(
            text(work.subtitle.clone())
                .font(theme::CAPTION)
                .color(theme::muted()),
        );
    }
    let line = row().w_full().gap(10.0).items_start();
    match icon {
        Some(icon) => line.child(icon).child(words),
        None => line.child(words),
    }
}

fn details(secs: i64, hours_24: bool) -> String {
    let today = when::today();
    let day = when::day(secs);
    let clock = when::clock(secs, hours_24);
    if day == today {
        format!("Details as of today at {clock}")
    } else if day == today - 1 {
        format!("Details as of yesterday at {clock}")
    } else {
        format!("Details as of {} at {clock}", when::month_day(secs))
    }
}
