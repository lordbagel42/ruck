//! The parts of messages that apps make: cards, alerts, calls and videos on other sites.

use rune::{Align, Color, Cursor, El, Side, SurfaceFit, Tx, col, el, row, text};
use taut_slack::Id;
use taut_slack::body::{Call, Card, Control, Inline, Picture, Video};

use super::body::{self, Paint, run};
use super::{files, viewer, when};
use crate::blocks::Host;
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::state::State;
use crate::{blocks, theme, ui};

const CARD: f32 = 340.0;
/// The room for a card's picture.
const HERO: [f32; 2] = [314.0, 235.5];
const CARD_GAP: f32 = 16.0;

fn small(paint: Paint<'_>) -> Paint<'_> {
    Paint {
        style: theme::LABEL,
        color: theme::faint(),
        ..body::inner(paint)
    }
}

/// Text with a control on its right. A list of boxes goes under it.
pub fn aside(s: &State, words: &[Inline], control: &Control, paint: Paint) -> El {
    let drawn = blocks::control(s, paint.host, control, false);
    // A page of an app is as wide as the app's lines on it.
    let view = matches!(paint.host, Some(Host::View(_)));
    let widest = if view { f32::INFINITY } else { 600.0 };
    if matches!(control.kind(), "checkboxes" | "radio_buttons") {
        return col()
            .w_full()
            .max_w(widest)
            .items_start()
            .mb(if view { 20.0 } else { 16.0 })
            .gap(4.0)
            .child(run(s, words, body::inner(paint)))
            .child(drawn);
    }
    row()
        .w_full()
        .max_w(widest)
        .gap(16.0)
        .items_start()
        .mb(if view { 12.0 } else { 4.0 })
        .child(run(s, words, body::inner(paint)).grow(1.0).shrink())
        .child(drawn.mb(if view { 0.0 } else { 4.0 }))
}

/// The card of a person that somebody introduced. A press opens the profile.
pub fn contact(s: &State, user: &Id) -> El {
    let known = s.store().user(user).cloned();
    let team = s.store().team.name.clone();
    let id = user.clone();
    row()
        .key(format!("contact-{user}"))
        .role("button")
        .label(format!("{}, view profile", s.user_name(user)))
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .self_start()
        .min_w(200.0)
        .max_w_full()
        .my(4.0)
        .pl(12.0)
        .pr(24.0)
        .py(12.0)
        .gap(12.0)
        .items_center()
        .radius(12.0)
        .border(1.0, theme::border())
        .hover_fill(theme::hover())
        .child(ui::avatar(&s.pictures, known.as_deref(), 36.0))
        .child(
            col()
                .shrink()
                .child(
                    text(s.user_name(user).to_string())
                        .font(theme::BODY_BOLD)
                        .color(theme::body())
                        .truncate(),
                )
                .child(
                    text(team)
                        .font(theme::LABEL)
                        .color(theme::muted())
                        .truncate(),
                ),
        )
        .on_press(move |s: &mut State, tx: &mut Tx| s.open_profile(&id, tx))
}

/// The card of a section that somebody shared from their sidebar.
pub fn section(s: &State, name: &str, emoji: &str, channels: &[Id]) -> El {
    let mark = if emoji.is_empty() {
        Icon::Folder.el(20.0, theme::muted())
    } else {
        body::emoji(s, emoji, 20.0)
    };
    let names = channels.iter().map(|id| {
        let open = id.clone();
        ui::link(format!("shared-{id}"), &ui::place_name(s, id))
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_channel(&open, tx))
    });
    let (title, icon, ids) = (name.to_owned(), emoji.to_owned(), channels.to_vec());
    col()
        .key("shared-section")
        .self_start()
        .w(CARD)
        .max_w_full()
        .my(4.0)
        .padding(16.0)
        .gap(10.0)
        .radius(12.0)
        .border(1.0, theme::border())
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(mark)
                .child(
                    text(name.to_owned())
                        .font(theme::BODY_BOLD)
                        .color(theme::body())
                        .shrink()
                        .truncate(),
                )
                .child(
                    text(ui::count(channels.len(), "channel"))
                        .font(theme::LABEL)
                        .color(theme::muted()),
                ),
        )
        .child(row().w_full().flex_wrap().gap(8.0).children(names))
        .child(
            ui::small_button("adopt-section", "Add to sidebar", ui::Look::Plain)
                .self_start()
                .on_press(move |s: &mut State, _: &mut Tx| {
                    crate::sections::adopt(s, &title, &icon, &ids);
                }),
        )
}

/// A coloured box for something the reader must know.
pub fn alert(s: &State, level: &str, content: &[Inline], paint: Paint) -> El {
    let (wash, color, icon) = match level {
        "warning" => (theme::mention_wash(), theme::orange(), Icon::Alert),
        "error" => (
            theme::alpha(theme::red(), 0.18),
            theme::danger(),
            Icon::Alert,
        ),
        "success" => (
            theme::alpha(theme::active(), 0.18),
            theme::active(),
            Icon::CheckCircle,
        ),
        _ => (theme::link_wash(), theme::link(), Icon::Info),
    };
    let words = Paint {
        color: theme::text(),
        ..body::inner(paint)
    };
    row()
        .self_start()
        .max_w_full()
        .mt(8.0)
        .mb(16.0)
        .px(16.0)
        .py(13.0)
        .gap(12.0)
        .items_start()
        .radius(8.0)
        .fill(wash)
        .child(el().pt(1.25).child(icon.el(20.0, color)))
        .child(run(s, content, words).w_fit().shrink())
}

/// One card, or several side by side.
pub fn cards(s: &State, cards: &[Card], paint: Paint) -> El {
    if let [only] = cards {
        return card(s, only, paint)
            .self_start()
            .max_w_full()
            .mt(4.0)
            .mb(8.0);
    }
    // The first picture or title tells one group of cards from the others on the page.
    let name = cards.iter().find_map(|card| {
        let hero = card.hero.as_ref().map(|hero| hero.url.clone());
        hero.or_else(|| match card.title.first() {
            Some(Inline::Text(title, _)) => Some(title.clone()),
            _ => None,
        })
    });
    let key = format!("cards-{}", name.unwrap_or_default());
    let target = key.clone();
    let next = move |_: &mut State, tx: &mut Tx| {
        let key = target.clone();
        tx.read_scroll_offset(target.clone(), move |_: &mut State, at, tx| {
            let Some(at) = at else { return };
            let next = at.offset[0] + CARD + CARD_GAP;
            let end = at.offset[0] + 1.0 >= at.max[0];
            tx.scroll_to(key, if end { 0.0 } else { next }, 0.0);
        });
    };
    let mut line = row().gap(CARD_GAP).items_stretch();
    for one in cards {
        line = line.child(card(s, one, paint));
    }
    el().w_full()
        .mt(4.0)
        .mb(8.0)
        .child(el().key(key).w_full().scroll_x().child(line))
        .child(
            row()
                .pin(None, Some(0.0), Some(8.0), Some(0.0))
                .items_center()
                .child(
                    ui::icon_button("next-card", "Next", Icon::Right)
                        .size(32.0, 32.0)
                        .radius(16.0)
                        .fill(theme::raised())
                        .border(1.0, theme::edge())
                        .hover_fill(theme::canvas())
                        .on_press(next),
                ),
        )
}

fn card(s: &State, card: &Card, paint: Paint) -> El {
    let mut out = col()
        .w(CARD)
        .padding(12.0)
        .radius(12.0)
        .fill(theme::bg())
        .border(1.0, theme::border());
    if let Some(hero) = &card.hero {
        out = out.child(hero_picture(s, hero));
    }
    let mut words = col().grow(1.0).shrink();
    if !card.title.is_empty() {
        words = words.child(run(s, &card.title, body::inner(paint)));
    }
    if !card.subtitle.is_empty() {
        words = words.child(run(s, &card.subtitle, small(paint)));
    }
    let mut head = row().w_full().gap(8.0).items_start();
    if card.hero.is_some() {
        head = head.mt(13.5);
    }
    if let Some(icon) = &card.icon {
        head = head.child(files::square(s, &icon.url, 36.0, 8.0).label(icon.alt.clone()));
    }
    out = out.child(head.child(words));
    if !card.text.is_empty() {
        out = out.child(run(s, &card.text, body::inner(paint)).mt(8.0));
    }
    if !card.small.is_empty() {
        out = out.child(run(s, &card.small, small(paint)).mt(8.0));
    }
    if !card.buttons.is_empty() {
        let mut line = row().w_full().flex_wrap().gap(8.0).justify_end().mt(12.0);
        for button in &card.buttons {
            line = line.child(blocks::control(s, paint.host, button, false));
        }
        // The buttons of cards side by side are on one line.
        out = out.child(el().grow(1.0)).child(line);
    }
    out
}

fn hero_picture(s: &State, hero: &Picture) -> El {
    let shown = hero.clone();
    files::paint(s, &hero.url, el().w(HERO[0]).max_w_full().h(HERO[1]), 4.0)
        .key(format!("hero-{}", hero.url))
        .role("button")
        .label(hero.alt.clone())
        .cursor(Cursor::ZoomIn)
        .on_press(move |s: &mut State, tx: &mut Tx| viewer::open_picture(s, &shown, tx))
}

/// A call in another app, with who is in it.
pub fn call(s: &State, call: &Call) -> El {
    let id = Id::new(&format!("call-{}-{}", call.name, call.started));
    let folded = s.messages.folded.contains(&id);
    let out = col().w_full().mt(4.0).mb(8.0);
    let out = out.child(files::fold(&id, "Call".to_owned(), folded));
    if folded {
        return out;
    }
    let state = if call.ended > 0 {
        format!("Ended {}", when::ago(call.ended))
    } else if call.started > 0 {
        format!("Started {}", when::ago(call.started))
    } else {
        String::new()
    };
    let head = row()
        .w_full()
        .padding(16.0)
        .gap(12.0)
        .items_center()
        .child(
            el().size(36.0, 36.0)
                .center()
                .radius(4.0)
                .fill(CALL)
                .child(Icon::Phone.el(20.0, theme::white(1.0))),
        )
        .child(
            col()
                .grow(1.0)
                .shrink()
                .child(
                    text(call.name.clone())
                        .font(theme::BODY_BOLD)
                        .color(theme::text())
                        .w_full()
                        .truncate(),
                )
                .child(text(state).font(theme::BODY).color(theme::body())),
        );
    let line = |out: El| {
        out.w_full()
            .px(16.0)
            .items_center()
            .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
    };
    let mut card = col()
        .w(440.0)
        .max_w_full()
        .radius(8.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .child(head);
    if !call.number.is_empty() {
        card = card.child(
            line(row().h(43.5)).fill(theme::surface()).child(
                text(format!("Meeting ID: {}", call.number))
                    .font(theme::BODY)
                    .color(theme::muted())
                    .selectable(true),
            ),
        );
    }
    let open = call.join.clone().filter(|_| call.ended == 0);
    if !call.people.is_empty() || open.is_some() {
        let mut foot = line(row().h(69.0)).gap(8.0);
        let store = s.store();
        for id in call.people.iter().take(6) {
            let person = id.clone();
            foot = foot.child(
                ui::avatar(&s.pictures, store.user(id).map(|user| &**user), 36.0)
                    .key(format!("in-call-{id}"))
                    .role("button")
                    .help(s.user_name(id).to_string())
                    .cursor(Cursor::Pointer)
                    .on_press(move |s: &mut State, tx: &mut Tx| s.open_profile(&person, tx)),
            );
        }
        if call.people.len() > 6 {
            let more = format!("+{}", call.people.len() - 6);
            foot = foot.child(text(more).font(theme::LABEL).color(theme::muted()));
        }
        foot = foot.child(el().grow(1.0));
        if let Some(url) = open {
            foot = foot.child(
                ui::button("join-call", "Join", ui::Look::Primary)
                    .help(url.clone())
                    .on_press(move |s: &mut State, tx: &mut Tx| s.open_url(&url, tx)),
            );
        }
        card = card.child(foot);
    }
    out.child(card)
}

/// Slack's blue for calls, in both modes.
const CALL: Color = theme::hex(0x0b_4c_8c);

/// A video on another site. A press plays it there.
pub fn video(s: &State, video: &Video, paint: Paint) -> El {
    let mut source = row().w_full().gap(8.0).items_center();
    if let Some(icon) = &video.icon {
        source = source.child(files::square(s, icon, 16.0, 2.0));
    }
    let [site, author] = &video.by;
    if !site.is_empty() {
        source = source.child(text(site.clone()).font(theme::NAME).color(paint.color));
    }
    if !author.is_empty() {
        let author = if site.is_empty() {
            author.clone()
        } else {
            format!("| {author}")
        };
        source = source.child(text(author).font(theme::BODY).color(theme::faint()));
    }
    let id = Id::new(&video.url);
    let folded = s.messages.folded.contains(&id);
    let mut out = col().w_full().mt(4.0).mb(8.0);
    if !(site.is_empty() && author.is_empty()) {
        out = out.child(source);
    }
    if !video.text.is_empty() {
        out = out.child(
            text(video.text.clone())
                .font(paint.style)
                .color(paint.color)
                .w_full()
                .wrap()
                .selectable(true),
        );
    }
    let title = [Inline::Link {
        url: video.url.clone(),
        label: Some(video.title.clone()),
        style: taut_slack::body::Style::default(),
    }];
    out = out.child(
        row()
            .w_full()
            .items_center()
            .gap(4.0)
            .child(run(s, &title, body::inner(paint)).w_fit().shrink())
            .child(files::fold_button(&id, folded)),
    );
    if folded {
        return out;
    }
    let mut place = el()
        .key(format!("video-{}", video.url))
        .role("button")
        .label(format!("Play {}", video.title))
        .cursor(Cursor::Pointer)
        .self_start()
        .w(360.0)
        .max_w_full()
        .h(283.0)
        .fill(theme::hex(0));
    if let Some(thumb) = video.thumb.as_ref().and_then(|url| s.pictures.get(url)) {
        place = place.pixels_fit(thumb.pixels(), SurfaceFit::Fit);
    }
    let url = video.url.clone();
    out.child(
        place
            .hover_group()
            .child(files::pill(Icon::Play, "Video").pin(Some(16.0), None, None, Some(16.0)))
            .child(video_more(video, paint))
            .on_press(move |s: &mut State, tx: &mut Tx| s.open_url(&url, tx)),
    )
}

/// The button over a video while the pointer is there. Its menu opens the thread or the page.
fn video_more(video: &Video, paint: Paint) -> El {
    let key = format!("video-more-{}", video.url);
    let (anchor, url) = (key.clone(), video.url.clone());
    let spot = match paint.host {
        Some(Host::Message(channel, message)) => Some((channel.clone(), message.ts)),
        _ => None,
    };
    ui::plain_button(key, "More actions")
        .size(36.0, 36.0)
        .radius(8.0)
        .fill(theme::alpha(theme::hex(0x1d_1c_1d), 0.85))
        .child(Icon::More.el(20.0, theme::hex(0xb9_ba_bd)))
        .group_opacity(0.0, 1.0)
        .pin(None, Some(12.0), Some(12.0), None)
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let mut rows: Vec<Row> = Vec::new();
            if let Some((channel, ts)) = spot.clone() {
                let open = move |s: &mut State, tx: &mut Tx| s.open_thread(&channel, ts, tx);
                rows.push(Item::plain("Open in thread", open).into());
            }
            let url = url.clone();
            let open = move |s: &mut State, tx: &mut Tx| s.open_url(&url, tx);
            rows.push(Item::plain("Open in new browser window", open).into());
            menus::show(s, rows, [0.0; 2], tx);
            menus::beside(s, anchor.clone(), Side::Bottom, Align::Start);
        })
}

/// What stands for a part that Ruck cannot draw.
pub fn unknown() -> El {
    row()
        .self_start()
        .w(426.0)
        .max_w_full()
        .h(42.0)
        .mt(4.0)
        .mb(8.0)
        .px(12.0)
        .items_center()
        .radius(12.0)
        .border(1.0, theme::border())
        .child(
            text("This message can’t be fully displayed.")
                .font(theme::LABEL)
                .color(theme::body())
                .shrink()
                .truncate(),
        )
}
