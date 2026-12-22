//! A shared screen, large, with the people beside it.

use rune::{Cursor, Drag, El, Phase, SurfaceFit, Tx, WheelEvent, col, el, row, spacer, text};
use taut_slack::Id;

use super::video::Share;
use super::window::{self, Face};
use super::{Live, drawing};
use crate::icons::Icon;
use crate::state::State;
use crate::{theme, ui};

/// The height of the line over the screen, and the width of the people beside it.
const HEAD: f32 = 52.0;
pub const STRIP: f32 = 160.0;
const TILE: f32 = 150.0;
const GAP: f32 = 6.0;
/// The people over the thread.
const ROW: f32 = 126.0;
const ROW_GAP: f32 = 4.0;
const ROW_WIDTH: f32 = 316.0;
const MOST_ZOOM: f32 = 4.0;

/// How the user looks at the shared screens.
#[derive(Default)]
pub struct Look {
    /// The screen that the user chose. The inner `None` is their own.
    chosen: Option<Option<u32>>,
    /// The people are large again, and the screen is one of the tiles.
    pub grid: bool,
    pub full: bool,
    /// How much larger the screen is than its place, from 0.
    near: f32,
    pan: [f32; 2],
    held: [f32; 2],
    /// The place of the screen, and the screen in it without zoom.
    sides: std::cell::Cell<[f32; 4]>,
}

impl Look {
    fn zoom(&self) -> f32 {
        1.0 + self.near
    }

    /// Zooms while the point `at`, measured from the middle, stays where it is.
    fn zoom_to(&mut self, zoom: f32, at: [f32; 2]) {
        let zoom = zoom.clamp(1.0, MOST_ZOOM);
        let change = zoom / self.zoom();
        for (pan, at) in self.pan.iter_mut().zip(at) {
            *pan = at - (at - *pan) * change;
        }
        self.near = zoom - 1.0;
        self.hold();
    }

    /// Keeps the screen over its place, so that the user cannot lose it.
    fn hold(&mut self) {
        let [wide, high, w, h] = self.sides.get();
        let zoom = self.zoom();
        for (pan, (place, side)) in self.pan.iter_mut().zip([(wide, w), (high, h)]) {
            let most = ((side * zoom - place) / 2.0).max(0.0);
            *pan = pan.clamp(-most, most);
        }
    }
}

fn change(s: &mut State, run: impl FnOnce(&mut Look)) {
    if let Some(live) = &mut s.huddle.live {
        run(&mut live.look);
    }
}

/// The screen that shows large now.
pub fn active<'a>(live: &'a Live, me: &Id) -> Option<Share<'a>> {
    if live.look.grid {
        return None;
    }
    let mut shares = live.videos.shares(me);
    let chosen = shares
        .iter()
        .position(|share| live.look.chosen == Some(share.stream));
    // The newest one of somebody else, or else the user's own.
    let newest = shares.iter().rposition(|share| share.stream.is_some());
    let at = chosen.or(newest).or(shares.len().checked_sub(1))?;
    Some(shares.swap_remove(at))
}

pub fn show(s: &mut State, stream: Option<u32>) {
    change(s, |look| {
        *look = Look {
            chosen: Some(stream),
            ..Look::default()
        };
    });
}

/// Forgets how the user looked at the screens when there are none left.
pub fn tidy(live: &mut Live, me: &Id, tx: &mut Tx) {
    if live.videos.shares(me).is_empty() {
        if live.look.full {
            tx.set_full_screen(false);
        }
        live.look = Look::default();
    }
}

pub fn set_full(s: &mut State, full: bool, tx: &mut Tx) {
    change(s, |look| {
        *look = Look {
            chosen: look.chosen,
            full,
            ..Look::default()
        };
    });
    tx.instant();
    tx.set_full_screen(full);
}

/// The video in its own shape, in the middle of a place.
fn picture(
    s: &State,
    live: &Live,
    share: &Share,
    [wide, high]: [f32; 2],
    radius: f32,
    draws: bool,
) -> El {
    let place = share.place;
    // The words stay until the video covers them.
    let waits = (!place.is_live()).then(|| {
        text("Waiting for the screen…")
            .role("status")
            .font(theme::BODY)
            .color(theme::muted())
    });
    let area = el().size(wide, high).center().children(waits);
    let Some((w, h)) = place.size() else {
        // The call sends the video once a view shows its place.
        let film = place.el(wide, high, live.videos.scale.get(), SurfaceFit::Fit);
        return area.child(film.pin(Some(0.0), Some(0.0), None, None));
    };
    let fits = (wide / w).min(high / h);
    let (w, h) = (w * fits, h * fits);
    let look = &live.look;
    look.sides.set([wide, high, w, h]);
    let zoom = look.zoom();
    let (w, h) = (w * zoom, h * zoom);
    let film = place
        .el(w, h, live.videos.scale.get(), SurfaceFit::Fill)
        .radius(radius)
        .clip_rounded(radius);
    let ink = drawing::view(s, live, share.stream, [w, h]);
    let ink = if draws {
        drawing::paper(ink)
    } else {
        ink.inert()
    };
    let film = film.child(ink.pin(Some(0.0), Some(0.0), None, None));
    area.clip_soft(0.0).child(film.pin(
        Some((wide - w) / 2.0 + look.pan[0]),
        Some((high - h) / 2.0 + look.pan[1]),
        None,
        None,
    ))
}

/// The screen with its line of controls. In the full window the line hides until the pointer is
/// near it.
pub fn view(s: &State, live: &Live, share: &Share, width: f32, height: f32) -> El {
    let full = live.look.full;
    let place = if full {
        [width, height]
    } else {
        [width, height - HEAD - 8.0]
    };
    let near = live.look.near > 0.0;
    let name = share.name(s);
    let draws = drawing::is_on(live, share.stream);
    let screen = picture(s, live, share, place, 0.0, draws)
        .key("huddle-screen")
        .role("img")
        .label(format!("The screen of {name}"))
        .cursor(match (near, full) {
            (true, _) => Cursor::Grab,
            (_, true) => Cursor::ZoomOut,
            _ => Cursor::ZoomIn,
        })
        .on_wheel(|s: &mut State, wheel: WheelEvent, _| {
            change(s, |look| {
                look.zoom_to(look.zoom() * (wheel.dy / 240.0).exp(), [0.0; 2]);
            });
            true
        })
        .on_drag(|s: &mut State, drag: &mut Drag, tx: &mut Tx| {
            let Some(live) = &mut s.huddle.live else {
                return;
            };
            let look = &mut live.look;
            if drag.phase == Phase::Down {
                look.held = look.pan;
            } else if look.near > 0.0 {
                look.pan = [look.held[0] + drag.dx, look.held[1] + drag.dy];
                look.hold();
            } else if drag.phase == Phase::Up && drag.dx.abs().max(drag.dy.abs()) < 4.0 {
                let full = !look.full;
                set_full(s, full, tx);
            }
        });
    let head = head(s, live, share, &name);
    let out = el()
        .key("huddle-stage")
        .role("region")
        .label(format!("The screen of {name}"))
        .size(width, height)
        .fill(theme::raised());
    if full {
        return out.child(screen).child(
            el().hover_group()
                .pin(Some(0.0), Some(0.0), Some(0.0), None)
                .h(HEAD + 24.0)
                .child(head.fill(theme::raised()).group_opacity(0.0, 1.0)),
        );
    }
    out.child(col().w_full().child(head).child(screen))
}

fn head(s: &State, live: &Live, share: &Share, name: &str) -> El {
    let face = {
        let store = s.store();
        let user = store.user(&share.user).map(|user| &**user);
        ui::avatar(&s.pictures, user, 36.0).radius(8.0)
    };
    let tool = |key: &'static str, label: &str, icon: Icon| {
        ui::plain_button(key, label)
            .size(36.0, 36.0)
            .radius(8.0)
            .hover_fill(theme::hover())
            .child(icon.el(20.0, theme::muted()))
    };
    let zoom = live.look.near / (MOST_ZOOM - 1.0);
    let step = |by: f32| {
        move |s: &mut State, _: &mut Tx| {
            change(s, |look| look.zoom_to(look.zoom() * by, [0.0; 2]));
        }
    };
    let slider = el()
        .key("huddle-zoom")
        // The buttons beside it do the same.
        .a11y_hidden()
        .size(40.0, 36.0)
        .items_center()
        .cursor(Cursor::Pointer)
        .on_drag(|s: &mut State, drag: &mut Drag, tx: &mut Tx| {
            tx.instant();
            let part = (drag.x / drag.w.max(1.0)).clamp(0.0, 1.0);
            change(s, |look| {
                look.zoom_to(1.0 + part * (MOST_ZOOM - 1.0), [0.0; 2]);
            });
        })
        .child(el().w_full().h(2.0).radius(1.0).fill(theme::muted()).child(
            el().size(12.0, 12.0).radius(6.0).fill(theme::text()).pin(
                Some(zoom * 28.0),
                Some(-5.0),
                None,
                None,
            ),
        ));
    let full = live.look.full;
    let mut line = row()
        .w_full()
        .h(HEAD)
        .pl(8.0)
        .pr(12.0)
        .pb(4.0)
        .center_y()
        .child(face)
        .child(
            col()
                .ml(12.0)
                .shrink()
                .min_w(0.0)
                .child(
                    text(name.to_owned())
                        .font(theme::BODY_BOLD)
                        .color(theme::text())
                        .truncate(),
                )
                .child(
                    text("Screen share")
                        .font(theme::LABEL)
                        .color(theme::muted()),
                ),
        )
        .child(spacer())
        .child(tool("huddle-zoom-out", "Zoom out", Icon::Minus).on_press(step(1.0 / 1.5)))
        .child(slider)
        .child(tool("huddle-zoom-in", "Zoom in", Icon::Plus).on_press(step(1.5)))
        .child(el().w(1.0).h(18.0).mx(3.0).fill(theme::border()))
        .child(drawing::button(live, share.stream));
    if share.stream.is_none() {
        line = line.child(
            ui::small_button("huddle-stop", "Stop sharing", ui::Look::Danger)
                .mx(6.0)
                .on_press(super::video::toggle_screen),
        );
    }
    line.child(
        tool(
            "huddle-full",
            if full {
                "Exit fullscreen"
            } else {
                "Fullscreen"
            },
            if full { Icon::Shrink } else { Icon::Grow },
        )
        .on_press(move |s: &mut State, tx: &mut Tx| set_full(s, !full, tx)),
    )
    .child(
        tool("huddle-to-grid", "Back to grid", Icon::Close).on_press(
            |s: &mut State, tx: &mut Tx| {
                set_full(s, false, tx);
                change(s, |look| look.grid = true);
            },
        ),
    )
}

/// The small window: the screen, and one person over its corner.
pub fn small(s: &State, live: &Live, share: &Share, width: f32, height: f32) -> El {
    let place = [width - 16.0, height - 4.0];
    let me = s.store().me.clone();
    let speaker = live
        .people
        .iter()
        .find(|person| person.user != me && !person.muted && live.is_speaking(&person.user));
    let user = speaker.map_or(me, |person| person.user.clone());
    let face = window::face(s, live, &user, 90.0, 8.0);
    let label = format!("The screen of {}", share.name(s));
    el().key("huddle-screen")
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover_group()
        .mx(8.0)
        .size(place[0], place[1])
        .child(picture(s, live, share, place, 4.0, false))
        .child(face.pin(Some(8.0), None, None, Some(8.0)))
        .child(
            el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .center()
                .radius(4.0)
                .fill(theme::alpha(s.prefs.chrome().window, 0.4))
                .group_opacity(0.0, 1.0)
                .child(
                    el().h(36.0)
                        .px(28.0)
                        .center()
                        .radius(8.0)
                        .fill(s.prefs.chrome().window)
                        .child(
                            text("View shared screen")
                                .font(theme::BODY_BOLD)
                                .color(s.prefs.chrome().on_window),
                        ),
                ),
        )
        .on_press(|s: &mut State, tx: &mut Tx| super::resize(s, true, tx))
}

/// The people beside the screen, from top to bottom.
pub fn column(s: &State, live: &Live, share: &Share, height: f32) -> El {
    let faces = window::faces(s, live, Some(share.stream));
    let fits = (((height - 60.0 + GAP) / (TILE + GAP)) as usize).max(1);
    let page = window::Page::new(faces.len(), fits, live.page);
    let shown = faces[page.range()]
        .iter()
        .map(|face| window::tile(s, live, face, TILE, 12.0));
    col()
        .key("huddle-people")
        .role("list")
        .label("People in the huddle")
        .w(STRIP)
        .h_full()
        .gap(GAP)
        .center()
        .children(page.arrow(false, true))
        .children(shown)
        .children(page.arrow(true, true))
}

/// The people over the thread, from left to right.
pub fn line(s: &State, live: &Live, share: &Share) -> El {
    let faces = window::faces(s, live, Some(share.stream));
    let page = window::Page::new(faces.len(), 3, live.page);
    let shown = &faces[page.range()];
    let count = shown.len().clamp(1, 3) as f32;
    let most = ROW - 24.0;
    let size = ((ROW_WIDTH - ROW_GAP * (count - 1.0)) / count).min(most);
    row()
        .key("huddle-people")
        .role("list")
        .label("People in the huddle")
        .w_full()
        .h(ROW)
        .gap(ROW_GAP)
        .center()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .children(
            shown
                .iter()
                .map(|face| window::tile(s, live, face, size, 8.0)),
        )
        .children(
            page.arrow(false, false)
                .map(|arrow| arrow.pin(Some(0.0), Some(ROW / 2.0 - 14.0), None, None)),
        )
        .children(
            page.arrow(true, false)
                .map(|arrow| arrow.pin(None, Some(ROW / 2.0 - 14.0), Some(0.0), None)),
        )
}

/// A shared screen as one tile among the people. It opens the screen.
pub fn tile(s: &State, live: &Live, share: &Share, size: f32, radius: f32) -> El {
    let name = share.name(s);
    let stream = share.stream;
    let film = share
        .place
        .el(size, size, live.videos.scale.get(), SurfaceFit::Fill)
        .radius(radius)
        .clip_rounded(radius);
    let footer = (size >= TILE).then(|| {
        let store = s.store();
        let user = store.user(&share.user).map(|user| &**user);
        row()
            .px(12.0)
            .py(12.0)
            .gap(12.0)
            .center_y()
            .fill(theme::WHITE)
            .child(ui::avatar(&s.pictures, user, 36.0).radius(8.0))
            .child(
                col()
                    .shrink()
                    .min_w(0.0)
                    .child(
                        text(name.clone())
                            .font(theme::BODY_BOLD)
                            .color(theme::BLACK)
                            .truncate(),
                    )
                    .child(
                        text("Screen share")
                            .font(theme::LABEL)
                            .color(theme::hex(0x61_60_61)),
                    ),
            )
            .pin(Some(0.0), None, Some(0.0), Some(0.0))
    });
    let mark = (size < TILE).then(|| {
        el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .center()
            .fill(theme::OVERLAY)
            .child(Icon::Screen.el(20.0, theme::WHITE))
    });
    let label = format!("View {name}’s screen");
    let key = stream.map_or_else(|| "own".to_owned(), |stream| stream.to_string());
    el().key(format!("huddle-share-{key}"))
        .role("button")
        .label(label.clone())
        .help(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .size(size, size)
        .radius(radius)
        .clip_rounded(radius)
        .outline(1.0, 0.0, s.prefs.chrome().edge())
        .fill(theme::raised())
        .child(film)
        .children(footer)
        .children(mark)
        .on_press(move |s: &mut State, _: &mut Tx| show(s, stream))
}

/// The screens as tiles, all but the one that shows large.
pub fn others(live: &Live, me: &Id, large: Option<Option<u32>>) -> Vec<Face> {
    let shares = live.videos.shares(me).into_iter();
    shares
        .filter(|share| Some(share.stream) != large)
        .map(|share| Face::Screen(share.stream))
        .collect()
}
