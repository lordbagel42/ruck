//! What Slack will show under a message for its links, before the user sends it.

use ruck_slack::body;
use ruck_slack::model::Attachment;
use rune::{El, Span, Tx, col, el, rich, row, text};

use super::{Spot, draft};
use crate::icons::Icon;
use crate::messages;
use crate::state::State;
use crate::{theme, ui};

/// Links are looked up once the user stops to type for this many seconds.
const REST: f64 = 0.5;

#[derive(Default)]
pub struct Ui {
    /// What Slack knows about each address. `None` while it looks, and where it found nothing.
    pages: rustc_hash::FxHashMap<String, Option<Attachment>>,
    due: Option<(Spot, f64)>,
}

/// The text of a box changed.
pub fn touch(s: &mut State, spot: &Spot, tx: &mut Tx) {
    // An edited message keeps the previews that it has.
    if !spot.is_new() {
        return;
    }
    let draft = s.composer.draft_mut(spot);
    if draft.links.is_empty() && !draft.text.text.contains("http") && draft.text.marks().is_empty()
    {
        return;
    }
    let due = tx.clock() + REST;
    s.composer.preview.due = Some((spot.clone(), due));
    tx.wake_at(due);
}

/// Asks for the links of a box that rests. Returns whether anything changed.
pub fn tick(s: &mut State, now: f64) -> bool {
    let due = &mut s.composer.preview.due;
    let Some((spot, _)) = due.take_if(|(_, due)| *due <= now) else {
        return false;
    };
    let Some(text) = s.composer.text(&spot) else {
        return false;
    };
    let mut links: Vec<String> = Vec::new();
    for link in body::links(&draft::read(text)) {
        if !links.iter().any(|known| known == link) {
            links.push(link.to_owned());
        }
    }
    for url in &links {
        if s.composer.preview.pages.contains_key(url) {
            continue;
        }
        s.composer.preview.pages.insert(url.clone(), None);
        let params = vec![
            ("url", url.clone()),
            ("channel", spot.channel.to_string()),
            ("client_msg_id", ruck_slack::store::client_msg_id()),
        ];
        let url = url.clone();
        s.ask("chat.unfurlLink", params, move |s, result, _| {
            // Many pages have no preview, so an error is not news for the user.
            let found = result.ok().map(|found| found["attachments"][&url].clone());
            let found =
                found.filter(|found| found.is_object() && found["is_preview_pending"] != true);
            let found = found.map(|found| Attachment::from_json(&found));
            s.composer.preview.pages.insert(url, found);
        });
    }
    s.composer.draft_mut(&spot).links = links;
    true
}

fn cross(spot: &Spot, url: &str) -> El {
    let (spot, url) = (spot.clone(), url.to_owned());
    el().key("remove")
        .role("button")
        .label("Remove link preview")
        .help("Remove link preview")
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .pin(None, Some(-10.0), Some(-10.0), None)
        .size(20.0, 20.0)
        .center()
        .radius(10.0)
        .fill(theme::bg())
        .group_opacity(0.0, 1.0)
        .child(Icon::Close.el(12.0, theme::text()))
        .on_press(move |s: &mut State, _: &mut Tx| {
            let draft = s.composer.draft_mut(&spot);
            draft.without_preview.push(url.clone());
        })
}

fn card(s: &State, page: &Attachment) -> El {
    let picture = page.image.as_ref().map(|image| image.url.as_str());
    if let Some(picture) = picture.filter(|_| page.title.is_none()) {
        return messages::files::square(s, picture, 62.0, 4.0);
    }
    let title = page.title.clone().unwrap_or_default();
    let about = messages::body::plain(s, &page.body).replace('\n', " ");
    let site = page.author.clone();
    let header = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .children(
            page.author_icon
                .as_ref()
                .map(|icon| ui::picture(&s.pictures, icon, 16.0).radius(2.0)),
        )
        .children(site.map(|site| {
            text(site)
                .font(theme::LABEL_BLACK)
                .color(theme::text())
                .shrink()
                .truncate()
        }));
    let end = title.len();
    let mut line = title;
    let mut spans = vec![Span::new(0, end).weight(700.0).color(theme::link())];
    if !about.is_empty() {
        line.push_str(if end > 0 { " | " } else { "" });
        line.push_str(&about);
        if end > 0 {
            spans.push(Span::new(end, end + 3).color(theme::border()));
        }
    }
    col()
        .w(260.0)
        .padding(12.0)
        .radius(4.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .child(header)
        .child(
            rich(line, spans)
                .font(theme::LABEL)
                .color(theme::faint())
                .w_full()
                .truncate(),
        )
}

/// The previews of a message that is not sent, with a cross on each.
pub fn view(s: &State, spot: &Spot) -> Option<El> {
    let draft = s.composer.drafts.get(spot)?;
    if draft.links.is_empty() || !s.store().prefs.show_previews {
        return None;
    }
    let pages = &s.composer.preview.pages;
    let cards = draft.links.iter().filter_map(|url| {
        let page = pages.get(url)?.as_ref()?;
        let wanted = !draft.without_preview.contains(url);
        wanted.then(|| {
            el().key(format!("preview-{url}"))
                .role("group")
                .label(page.title.clone().unwrap_or_else(|| url.clone()))
                .hover_group()
                .child(card(s, page))
                .child(cross(spot, url))
        })
    });
    let cards: Vec<El> = cards.collect();
    (!cards.is_empty()).then(|| {
        row()
            .key("previews")
            .w_full()
            .padding(8.0)
            .gap(12.0)
            .flex_wrap()
            .children(cards)
    })
}
