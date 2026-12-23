//! What people draw on a shared screen. Each client gets the lines over the call and draws them
//! itself, so they are not in the video. A line fades soon after its end.

use rune::{Cursor, Drag, El, LineCap, Path, Phase, PointerEvent, Shape, Tx, el, row, text};
use rustc_hash::FxHashSet;
use taut_slack::Id;
use taut_slack::huddles::{self, Draw, DrawKind, Peer};

use super::{Live, clock};
use crate::icons::Icon;
use crate::state::State;
use crate::{theme, ui};

const WIDTH: f32 = 7.0;
/// The outline of [`Icon::Pen`].
const PENCIL: &str =
    "M2.500 17.500L3.900 12.200L13.200 2.900L15 2.400L17.100 4.100L17.600 5.500L7.800 16.100z";
/// How many seconds a line stays after its end, or without news of it, and how long it fades.
const RESTS: f64 = 0.7;
const FORGOTTEN: f64 = 5.0;
const FADES: f64 = 3.0;
/// The media server takes 100 messages each second.
const PACE: f64 = 1.0 / 60.0;

#[derive(Default)]
pub struct Drawing {
    pub on: bool,
    /// The colour of the user's own lines, from 0 to 359.
    hue: i32,
    /// The attendees who let the others draw on their screens.
    open: FxHashSet<String>,
    lines: Vec<Line>,
    /// The last place of the pointer while the user draws, and the end of the line so far.
    held: Option<[[f64; 2]; 2]>,
    sent_at: f64,
    /// The time of the last look.
    now: f64,
}

/// The lines of one person on one screen.
struct Line {
    from: String,
    user: Id,
    /// The attendee who shares the screen.
    on: String,
    hue: i32,
    /// Bézier curves in parts of the width and height.
    curves: Vec<[[f64; 2]; 4]>,
    /// When the line starts to fade.
    until: f64,
    /// Where the pen is, and when to forget it.
    pen: Option<([f64; 2], f64)>,
}

impl Line {
    /// How far the line is faded, from 0 to 1.
    fn faded(&self, now: f64) -> f32 {
        ((now - self.until) / FADES).clamp(0.0, 1.0) as f32
    }
}

/// Slack names a screen by the attendee who shares it, without the mark of the second call.
fn owner(attendee: &str) -> &str {
    let end = attendee.strip_suffix(taut_huddle::signal::CONTENT);
    end.unwrap_or(attendee)
}

impl Drawing {
    /// Whether the owner of a screen lets the others draw on it.
    fn is_open(&self, attendee: &str) -> bool {
        self.open.contains(owner(attendee))
    }

    pub fn allow(&mut self, attendee: &str, on: bool) {
        if on {
            self.open.insert(attendee.to_owned());
        } else {
            self.open.remove(attendee);
        }
    }

    pub fn take(&mut self, from: &str, user: &Id, news: &Draw, now: f64) {
        let known = self.lines.iter().position(|line| line.from == from);
        let at = known.unwrap_or_else(|| {
            self.lines.push(Line {
                from: from.to_owned(),
                user: user.clone(),
                on: String::new(),
                hue: 0,
                curves: Vec::new(),
                until: now,
                pen: None,
            });
            self.lines.len() - 1
        });
        let line = &mut self.lines[at];
        if line.on != news.on {
            line.on.clone_from(&news.on);
            line.curves.clear();
        }
        let kind = DrawKind::try_from(news.kind).unwrap_or(DrawKind::Unknown);
        match (kind, news.points()) {
            (DrawKind::New, Some(points)) => {
                line.curves.push(points);
                line.pen = Some((points[3], now + FORGOTTEN));
            }
            (DrawKind::Edit, Some(points)) => {
                line.curves.pop();
                line.curves.push(points);
                line.pen = Some((points[3], now + FORGOTTEN));
            }
            (DrawKind::Position, _) => {
                line.pen = Some(([news.x, news.y], now + FORGOTTEN));
                return;
            }
            (DrawKind::End, _) => {
                line.pen = None;
                line.until = now + RESTS;
                return;
            }
            (DrawKind::Hue, _) => line.hue = news.hue,
            _ => return,
        }
        line.until = now + FORGOTTEN;
    }

    /// Lets go of what is gone. Returns whether that shows, and when to look again.
    pub fn tick(&mut self, now: f64) -> (bool, Option<f64>) {
        self.now = now;
        let mut changed = false;
        for line in &mut self.lines {
            changed |= line.pen.take_if(|(_, until)| *until <= now).is_some();
            changed |= line.until <= now && !line.curves.is_empty();
            if line.faded(now) >= 1.0 {
                line.curves.clear();
            }
        }
        self.lines
            .retain(|line| line.pen.is_some() || !line.curves.is_empty());
        let ink = self.lines.iter().filter(|line| !line.curves.is_empty());
        let ink = ink.map(|line| line.until.max(now + PACE));
        let pens = self.lines.iter().filter_map(|line| line.pen);
        let next = ink.chain(pens.map(|(_, until)| until)).reduce(f64::min);
        (changed, next)
    }
}

#[cfg(test)]
impl Drawing {
    /// Who drew each line, and its ends.
    pub fn shown(&self) -> Vec<(Id, [f64; 2], [f64; 2])> {
        let lines = self.lines.iter().filter(|line| !line.curves.is_empty());
        let ends = |line: &Line| {
            let last = line.curves[line.curves.len() - 1];
            (line.user.clone(), line.curves[0][0], last[3])
        };
        lines.map(ends).collect()
    }
}

/// Who can still draw is gone with the people who left.
pub fn left(live: &mut Live) {
    let here = |attendee: &str| {
        let mut people = live.people.iter();
        people.any(|person| person.attendees.iter().any(|one| one == attendee))
    };
    live.drawing.open.retain(|attendee| here(attendee));
    live.drawing.lines.retain(|line| here(&line.from));
}

/// Tells the others that they can draw on the user's screen.
pub fn offer(live: &Live) {
    if live.videos.screen.is_some() {
        live.tell(huddles::MOMENTS, &Peer::shares(&live.attendee));
        live.tell(huddles::MOMENTS, &Peer::lets_draw(&live.attendee, true));
    }
}

/// The screen of `stream`, as Slack names it. None is the user's own.
fn screen_of(live: &Live, stream: Option<u32>) -> &str {
    let mut others = live.videos.others.iter();
    let found = others.find(|other| Some(other.video.stream) == stream);
    found.map_or(&live.attendee, |other| owner(&other.video.attendee))
}

/// Whether the user can draw on a screen, and whether they do.
fn state(live: &Live, stream: Option<u32>) -> (bool, bool) {
    let can = stream.is_some() && live.drawing.is_open(screen_of(live, stream));
    (can, can && live.drawing.on)
}

#[cfg(test)]
pub fn can(live: &Live, stream: Option<u32>) -> bool {
    state(live, stream).0
}

pub fn is_on(live: &Live, stream: Option<u32>) -> bool {
    state(live, stream).1
}

/// The pencil over a shared screen.
pub fn button(live: &Live, stream: Option<u32>) -> El {
    let (can, on) = state(live, stream);
    let label = match (can, on) {
        (false, _) if stream.is_none() => "You cannot draw on your own screen",
        (false, _) => "You can only draw when someone shares from the desktop app",
        (true, false) => "Turn on drawing",
        (true, true) => "Turn off drawing",
    };
    let color = theme::muted();
    let mut icon = el()
        .size(20.0, 20.0)
        .child(
            Icon::Pencil
                .el(20.0, color)
                .opacity(if can { 1.0 } else { 0.4 }),
        );
    if !on {
        let slash = Shape::new()
            .line(
                [15.5, 2.5],
                [2.5, 17.0],
                5.0,
                LineCap::Butt,
                theme::raised(),
            )
            .line(
                [16.0, 2.0],
                [2.0, 17.5],
                1.6,
                LineCap::Round,
                theme::danger(),
            );
        icon = icon.child(
            el().size(20.0, 20.0)
                .shape(slash)
                .pin(Some(0.0), Some(0.0), None, None),
        );
    }
    ui::plain_button("huddle-draw", label)
        .size(36.0, 36.0)
        .radius(8.0)
        .hover_fill(theme::hover())
        .child(icon)
        .on_press(move |s: &mut State, _: &mut Tx| {
            let Some(live) = s.huddle.live.as_mut().filter(|_| can) else {
                return;
            };
            live.drawing.on = !on;
            live.drawing.held = None;
            if !on && live.drawing.hue == 0 {
                live.drawing.hue = (super::unix_ms() % 360) as i32;
            }
        })
}

/// The lines and the pens over a screen of this size.
pub fn view(s: &State, live: &Live, stream: Option<u32>, [w, h]: [f32; 2]) -> El {
    let now = live.drawing.now;
    let screen = screen_of(live, stream);
    let lines = live.drawing.lines.iter();
    let lines: Vec<&Line> = lines.filter(|line| line.on == screen).collect();
    let at = |[x, y]: [f64; 2]| [x as f32 * w, y as f32 * h];
    let mut shape = Shape::new();
    for line in &lines {
        let mut path = Path::new();
        let mut end = None;
        for [a, b, c, d] in &line.curves {
            if end != Some(a) {
                path = path.move_to(at(*a));
            }
            // A point without a length is a dot.
            let tip = at(*d);
            let tip = if a == d { [tip[0] + 0.1, tip[1]] } else { tip };
            path = path.cubic_to(at(*b), at(*c), tip);
            end = Some(d);
        }
        let faded = line.faded(now);
        let width = WIDTH - 3.0 * faded;
        let ink = |light: f32, seen: f32| theme::hsl(line.hue as f32, 1.0, light, seen);
        // Slack's lines have a soft edge.
        for (more, seen) in [(6.0, 0.12), (3.0, 0.25)] {
            let edge = ink(0.5, seen * (1.0 - faded));
            shape = shape.stroke_path(&path, width + more, LineCap::Round, edge);
        }
        shape = shape.stroke_path(&path, width, LineCap::Round, ink(0.75, 1.0 - faded));
    }
    let pens = lines.iter().filter_map(|line| {
        let [x, y] = at(line.pen?.0);
        Some(pen(s, line).pin(Some(x), Some(y), None, None))
    });
    el().size(w, h).shape(shape).children(pens)
}

/// A pencil with the name of its owner.
fn pen(s: &State, line: &Line) -> El {
    let store = s.store();
    let user = store.user(&line.user).map(|user| &**user);
    let name = if line.user == store.me {
        "You".to_owned()
    } else {
        user.map_or_else(String::new, |user| user.name().to_owned())
    };
    let color = theme::hsl(line.hue as f32, 1.0, 0.75, 1.0);
    let tag = row()
        .pr(8.0)
        .items_center()
        .radius(2.0)
        .fill(color)
        .child(ui::avatar(&s.pictures, user, 24.0).radius(2.0))
        .child(
            text(name)
                .font(theme::LABEL_BOLD)
                .color(theme::BLACK)
                .ml(4.0)
                .max_w(125.0)
                .truncate(),
        );
    // The tip of the pencil is at the point.
    let pencil = Shape::new().fill_svg(PENCIL, theme::WHITE);
    el().size(1.0, 1.0)
        .inert()
        .child(
            el().size(20.0, 20.0)
                .shape(pencil)
                .child(Icon::Pen.el(20.0, theme::BLACK))
                .pin(Some(-2.5), Some(-17.5), None, None),
        )
        .child(tag.pin(Some(6.0), Some(6.0), None, None))
}

/// Lets the user draw on what `view` shows.
pub fn paper(over: El) -> El {
    over.key("huddle-paper")
        .role("img")
        .label("Draw on the screen")
        .cursor(Cursor::Hidden)
        .on_hover_change(|s: &mut State, on, _: &mut Tx| {
            let news: fn(&Live) -> Draw = if on { hue } else { |_| Draw::of(DrawKind::End) };
            say(s, news);
        })
        .on_pointer_move_local(|s: &mut State, event: PointerEvent, _: &mut Tx| {
            let now = clock(s);
            if let Some(live) = &mut s.huddle.live
                && live.drawing.held.is_none()
                && now - live.drawing.sent_at >= PACE
            {
                live.drawing.sent_at = now;
                let at = part([event.x, event.y], [event.w, event.h]);
                say(s, move |_| Draw::pen(at));
            }
        })
        .on_drag(|s: &mut State, drag: &mut Drag, _: &mut Tx| {
            let now = clock(s);
            let at = part([drag.x, drag.y], [drag.w, drag.h]);
            let Some(live) = &mut s.huddle.live else {
                return;
            };
            let drawing = &mut live.drawing;
            match (drag.phase, drawing.held) {
                (Phase::Down, _) => {
                    drawing.held = Some([at, at]);
                    drawing.sent_at = now;
                    say(s, hue);
                    say(s, move |_| Draw::curve([at; 4]));
                }
                (Phase::Up, Some([last, end])) => {
                    drawing.held = None;
                    if last != at || last != end {
                        say(s, move |_| Draw::curve([end, last, last, at]));
                    }
                    say(s, |_| Draw::of(DrawKind::End));
                }
                (_, Some([last, end])) if last != at && now - drawing.sent_at >= PACE => {
                    // The curve goes through the middle between two points, so that it has no
                    // corners.
                    let middle = mix(last, at, 0.5);
                    drawing.held = Some([at, middle]);
                    drawing.sent_at = now;
                    let bend = |from| mix(from, last, 2.0 / 3.0);
                    let curve = [end, bend(end), bend(middle), middle];
                    say(s, move |_| Draw::curve(curve));
                }
                _ => {}
            }
        })
}

fn hue(live: &Live) -> Draw {
    Draw {
        hue: live.drawing.hue,
        ..Draw::of(DrawKind::Hue)
    }
}

fn mix(a: [f64; 2], b: [f64; 2], by: f64) -> [f64; 2] {
    [a[0] + (b[0] - a[0]) * by, a[1] + (b[1] - a[1]) * by]
}

fn part(at: [f32; 2], size: [f32; 2]) -> [f64; 2] {
    let part = |at: f32, size: f32| f64::from((at / size.max(1.0)).clamp(0.0, 1.0));
    [part(at[0], size[0]), part(at[1], size[1])]
}

/// Draws on the screen that shows large, here and for the others.
fn say(s: &mut State, news: impl FnOnce(&Live) -> Draw) {
    let now = clock(s);
    let me = s.store().me.clone();
    let Some(live) = &mut s.huddle.live else {
        return;
    };
    let Some(share) = super::stage::active(live, &me) else {
        return;
    };
    let news = Draw {
        on: screen_of(live, share.stream).to_owned(),
        ..news(live)
    };
    let own = live.attendee.clone();
    live.drawing.take(&own, &me, &news, now);
    live.tell(huddles::MOMENTS, &Peer::draws(&own, news));
}
