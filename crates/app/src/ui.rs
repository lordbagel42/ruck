//! Small parts that every view uses.

use ruck_plugins::Tag;
use ruck_slack::model::{Message, User};
use ruck_slack::{Id, Ts};
use rune::{
    Align, Color, Cursor, Cx, El, IntoMemoKey, LineCap, LocalTime, ScrollSpec, Shape, Side,
    SurfaceFit, TextEdit, Tx, canvas, col, el, row, spacer, text, text_input,
};

use crate::icons::Icon;
use crate::images::Pictures;
use crate::state::State;
use crate::{lang, theme};

/// How round a picture of a person, an app or a workspace is.
pub fn corner(size: f32) -> f32 {
    (size * 2.0 / 9.0).clamp(4.0, 12.0)
}

pub fn avatar(pictures: &Pictures, user: Option<&User>, size: f32) -> El {
    let square = el()
        .size(size, size)
        .radius(corner(size))
        .fill(theme::raised())
        .a11y_hidden();
    let url = user.and_then(|user| {
        let large = user.avatar_large.as_deref().filter(|_| size > 48.0);
        large.or(user.avatar.as_deref())
    });
    match url.and_then(|url| pictures.get(url)) {
        Some(image) => square.pixels_fit(image.pixels(), SurfaceFit::Fill),
        None => square,
    }
}

/// A person's picture with the dot that says whether they are there.
pub fn avatar_with_presence(s: &State, user: &str, size: f32) -> El {
    avatar_on(s, user, size, [theme::active(), theme::muted()])
}

/// The same in a place with its own text colour.
pub fn avatar_on(s: &State, user: &str, size: f32, inks: [Color; 2]) -> El {
    let store = s.store();
    let picture = avatar(&s.pictures, store.user(user).map(|user| &**user), size);
    let dot = (size * 0.27).clamp(8.0, 12.0);
    let at = size - dot * 0.4;
    let hole = dot / 2.0 + 1.5;
    let active = store.is_active(user);
    let corner = at - dot / 2.0;
    let mark = if *user == *store.me && crate::notify::is_paused(s, crate::times::now()) {
        let up = dot * 0.3;
        snooze_mark(active, dot, inks).pin(Some(corner), Some(corner - up), None, None)
    } else {
        presence_dot_on(active, dot, inks).pin(Some(corner), Some(corner), None, None)
    };
    el().size(size, size)
        .child(picture.cutout_circle([at, at], hole, hole))
        .child(mark)
}

/// How many mentions wait.
pub fn badge(s: &State, count: u32) -> El {
    if theme::is_focus() {
        let dot = el().size(8.0, 8.0).radius(4.0);
        return dot.mr(7.0).fill(s.prefs.chrome().badge);
    }
    let label = if count > 99 {
        "99+".to_owned()
    } else {
        count.to_string()
    };
    row()
        .h(18.0)
        .min_w(25.0)
        .px(8.0)
        .center()
        .radius(9.0)
        .fill(s.prefs.chrome().badge)
        .child(
            text(label)
                .font(theme::SMALL_BOLD)
                .color(s.prefs.chrome().on_badge),
        )
}

/// A plugin's label beside a name.
pub fn tag(tag: &Tag) -> El {
    let color = tag.color.as_deref().and_then(theme::color);
    let label = text(tag.text.clone()).font(theme::SMALL);
    let label = if tag.chip {
        label
            .color(theme::text())
            .px(5.0)
            .radius(4.0)
            .fill(color.unwrap_or(theme::press()))
    } else {
        label.color(color.unwrap_or(theme::muted()))
    };
    match &tag.help {
        Some(help) => label.help(help.clone()),
        None => label,
    }
}

/// A small grey label beside a name, such as `Guest`.
pub fn label_tag(label: &str) -> El {
    text(label)
        .font(theme::TINY_BOLD)
        .color(theme::muted())
        .px(4.0)
        .py(2.0)
        .radius(3.0)
        .fill(theme::surface())
}

/// A one-line text field. Add `on_edit` to it.
pub fn field(edit: &TextEdit, key: &'static str, label: &str, placeholder: &str) -> El {
    text_input(edit, theme::BODY)
        .key(key)
        .label(label)
        .single_line()
        .placeholder(placeholder, theme::muted())
        .color(theme::text())
        .w_full()
        .h(38.0)
        .px(12.0)
        .py(7.0)
        .radius(8.0)
        .border(1.0, theme::border())
        .focus_within_ring(2.0, 0.0, theme::link())
}

/// The soft light around a text field while it has the keyboard. It goes into the frame of the
/// field with this key, and the frame has a [`El::focus_within_ring`] for the line inside it.
pub fn glow(key: impl Into<String>) -> El {
    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .radius(8.0)
        .focus_ring_for(key, 4.0, 0.0, theme::alpha(theme::link(), 0.3))
        .focus_ring_always()
}

/// What a list shows in place of its content: nothing found, or an error.
pub fn notice(icon: Icon, title: &str, detail: &str) -> El {
    col()
        .w_full()
        .items_center()
        .gap(6.0)
        .px(32.0)
        .py(48.0)
        .child(icon.el(32.0, theme::muted()).mb(6.0))
        .child(text(title).font(theme::BODY_BOLD).color(theme::text()))
        .child(
            text(detail)
                .font(theme::LABEL)
                .color(theme::muted())
                .max_w(420.0)
                .align(Align::Center)
                .wrap(),
        )
}

/// A dark layer over the window with one dialog on it. Escape and a press outside close it.
pub fn dialog(
    key: &'static str,
    label: &str,
    width: f32,
    content: impl IntoIterator<Item = El>,
) -> El {
    el().key(format!("{key}-scrim"))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(theme::scrim())
        .center()
        .child(
            col()
                .key(key)
                .role("dialog")
                .label(label)
                .modal(true, |s: &mut State| s.overlay = None)
                .w(width)
                .max_w_frac(0.94)
                .max_h_frac(0.88)
                .min_h(0.0)
                .radius(8.0)
                .clip_rounded(8.0)
                .fill(theme::bg())
                .border(1.0, theme::border())
                .shadow(8.0, 40.0, theme::shadow())
                .children(content),
        )
}

/// A column that scrolls when its content is taller than its place.
pub fn scroller(key: impl IntoMemoKey) -> El {
    col()
        .key(key)
        .w_full()
        .min_h(0.0)
        .shrink()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
}

/// Whether a thread is all that its window shows.
pub fn fills_window(s: &State) -> bool {
    s.pane.is_none() && matches!(s.page, crate::state::Page::Thread { .. })
}

/// Whether the pane that is drawn now leads back to something.
pub fn has_back(s: &State) -> bool {
    if fills_window(s) {
        false
    } else if s.is_split() {
        s.split.len() > 1
    } else {
        s.pane_alone.get()
    }
}

/// The way back at the start of a pane: to what the split card showed before, or to the page that
/// has no room beside the pane.
pub fn back(s: &State) -> Option<El> {
    // A thread in place of the page leads back to the page before it.
    let page = fills_window(s) && !s.in_window() && s.can_travel(false);
    (page || has_back(s)).then(|| {
        plain_button("pane-back", "Back")
            .size(28.0, 28.0)
            .ml(1.0)
            .mr(8.0)
            .hover_fill(theme::hover())
            .child(Icon::Left.el(20.0, theme::muted()))
            .on_press(|s: &mut State, tx: &mut Tx| {
                if fills_window(s) {
                    s.travel(false, tx);
                } else if s.in_split {
                    s.split_back(tx);
                } else {
                    s.open_pane(None, tx);
                }
            })
    })
}

/// Whether the side pane is under the header of a channel. That header is as wide as both, as in
/// Slack.
pub fn is_low(s: &State) -> bool {
    let beside = !s.is_split() && s.pane.is_some() && !s.pane_alone.get() && !s.prefs.simple;
    beside && matches!(s.page, crate::state::Page::Channel(_))
}

/// The bar at the top of a pane, with the way back and the title.
pub fn pane_bar(s: &State, title: &str) -> El {
    let bar = row().w_full().h(50.0).pl(16.0).pr(12.0).center_y();
    let words = text(title.to_owned()).role("heading").shrink().truncate();
    if is_low(s) {
        let words = words.font(theme::NAME).color(theme::body());
        return bar.h(49.0).child(words);
    }
    bar.border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .children(back(s))
        .child(words.font(theme::TITLE).color(theme::text()))
}

/// Closes a pane that has another way out than [`back`].
pub fn pane_close(s: &State, key: &'static str) -> Option<El> {
    let shown = !fills_window(s) && (s.is_split() || !s.pane_alone.get());
    shown.then(|| {
        icon_button(key, "Close", Icon::Close)
            .on_press(|s: &mut State, tx: &mut Tx| s.open_pane(None, tx))
    })
}

/// Puts something beside the element with the key `anchor`, in the card where the user opened it.
/// The two cards can show the same keys.
pub fn beside(
    s: &State,
    cx: &Cx<State>,
    float: El,
    anchor: &str,
    side: Side,
    align: Align,
    gap: f32,
) -> El {
    let place = s.in_split.then(|| cx.window_layout_in("split", anchor));
    match place.flatten() {
        Some(place) => float.anchored_rect_fit(place, side, align, gap),
        None => float.anchored_fit(anchor, side, align, gap),
    }
}

/// A menu that opens beside the element with the key `anchor`.
pub fn popover(key: &'static str, label: &str, anchor: &str, side: Side, align: Align) -> El {
    col()
        .key(key)
        .role("menu")
        .label(label)
        .focus_group()
        .modal(true, |s: &mut State| s.overlay = None)
        .anchored(anchor, side, align, 6.0)
        .py(12.0)
        .radius(4.0)
        .fill(theme::raised())
        .border(1.0, theme::border())
        .shadow(4.0, 24.0, theme::shadow())
}

/// One line of a menu, without content.
pub fn menu_row(key: impl IntoMemoKey, label: &str) -> El {
    row()
        .key(key)
        .role("menuitem")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .h(28.0)
        .px(24.0)
        .gap(8.0)
        .center_y()
        .focus_highlight(theme::selected())
}

pub fn menu_item(key: impl IntoMemoKey, icon: Option<Icon>, label: &str) -> El {
    menu_row(key, label)
        .children(icon.map(|icon| icon.el(18.0, theme::muted())))
        .child(
            text(label)
                .font(theme::BODY)
                .color(theme::text())
                .grow(1.0)
                .shrink()
                .truncate(),
        )
}

/// A shortcut in a frame.
pub fn presence_dot(active: bool, size: f32) -> El {
    presence_dot_on(active, size, [theme::active(), theme::muted()])
}

/// The dot in a place with its own colours, for who is there and who is away.
pub fn presence_dot_on(active: bool, size: f32, [here, away]: [Color; 2]) -> El {
    let dot = el().size(size, size).radius(size / 2.0);
    if active {
        dot.fill(here)
    } else {
        dot.border(1.5, away)
    }
}

/// The dot of somebody who gets no notifications: a moon with a "z".
fn snooze_mark(active: bool, size: f32, [here, away]: [Color; 2]) -> El {
    let shape = Shape::new().view_box(13.0, 13.0);
    let shape = if active {
        let moon = "M5.200 3.500A4.700 4.700 0 1 0 9.500 8.300L7.200 8.300A2 2 0 0 1 5.200 6.300z";
        shape.fill_svg(moon, here)
    } else {
        let ring = "M4.800 4.300A3.900 3.900 0 1 0 8.700 8.500";
        shape.stroke_svg(ring, 1.700, LineCap::Round, away)
    };
    let ink = if active { here } else { away };
    let letter = "M8 1.700H11.700L8 5.600H11.700";
    canvas(shape.stroke_svg(letter, 1.500, LineCap::Butt, ink))
        .size(size * 1.3, size * 1.3)
        .a11y_hidden()
}

/// A button without a look of its own.
pub fn plain_button(key: impl IntoMemoKey, label: &str) -> El {
    el().key(key)
        .role("button")
        .label(label)
        .help(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .center()
        .radius(6.0)
}

pub fn separator() -> El {
    el().w_full().h(1.0).my(8.0).fill(theme::border())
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
        .radius(8.0)
        .hover_fill(theme::hover())
        .press_fill(theme::press())
        .child(icon.el(18.0, theme::muted()))
}

/// A small square button with a fill, for a choice that ends something.
pub fn tile_button(key: impl IntoMemoKey, label: &str, icon: Icon, fill: Color) -> El {
    el().key(key)
        .role("button")
        .label(label)
        .help(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .size(28.0, 28.0)
        .center()
        .radius(4.0)
        .fill(fill)
        .child(icon.el(16.0, theme::on_color()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Plain,
    Primary,
    Danger,
}

pub fn button(key: impl IntoMemoKey, label: &str, look: Look) -> El {
    face(key, label, look)
        .h(36.0)
        .min_w(80.0)
        .child(text(label).font(theme::BODY_BOLD).color(look.text()))
}

impl Look {
    fn text(self) -> Color {
        match self {
            Self::Plain => theme::text(),
            Self::Primary | Self::Danger => theme::on_color(),
        }
    }
}

/// A [`button`] that cannot be pressed yet.
pub fn off_button(key: impl IntoMemoKey, label: &str) -> El {
    face(key, label, Look::Plain)
        .h(36.0)
        .min_w(80.0)
        .disabled(true)
        .border(0.0, theme::CLEAR)
        .fill(theme::off())
        .child(text(label).font(theme::BODY_BOLD).color(theme::muted()))
}

/// Any other button that cannot be pressed yet.
pub fn off(button: El) -> El {
    let button = button.disabled(true);
    if theme::is_light() {
        button.opacity(0.4)
    } else {
        button.fill(theme::canvas())
    }
}

fn face(key: impl IntoMemoKey, label: &str, look: Look) -> El {
    let button = row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .px(12.0)
        .center()
        .radius(8.0);
    match look {
        Look::Plain => button
            .fill(theme::bg())
            .border(1.0, theme::edge())
            .hover_fill(theme::raised()),
        Look::Primary => button.fill(theme::green()).hover_brightness(1.1),
        Look::Danger => button.fill(theme::red()).hover_brightness(1.1),
    }
}

/// A [`button`] with an icon before its label, at the size of [`button`].
pub fn icon_label_button(key: impl IntoMemoKey, icon: Icon, label: &str, look: Look) -> El {
    face(key, label, look)
        .h(36.0)
        .min_w(80.0)
        .gap(6.0)
        .child(icon.el(18.0, look.text()))
        .child(text(label).font(theme::BODY_BOLD).color(look.text()))
}

/// A [`button`] with an icon before its label, which gives way where the place is tight.
pub fn icon_text_button(key: impl IntoMemoKey, icon: Icon, label: &str) -> El {
    face(key, label, Look::Plain)
        .h(36.0)
        .gap(4.0)
        .shrink()
        .child(icon.el(18.0, theme::text()))
        .child(
            text(label)
                .font(theme::LABEL_BOLD)
                .color(theme::text())
                .shrink()
                .truncate(),
        )
}

/// Text that does something when the user presses it.
pub fn link(key: impl IntoMemoKey, label: &str) -> El {
    text(label)
        .key(key)
        .role("link")
        .font(theme::BODY)
        .color(theme::link())
        .cursor(Cursor::Pointer)
        .focusable(true)
        .press_on_return()
        .truncate()
}

/// Why something did not work, in a dialog.
pub fn alert(error: &str) -> El {
    row()
        .role("alert")
        .gap(6.0)
        .center_y()
        .child(Icon::Alert.el(16.0, theme::danger()))
        .child(
            text(error)
                .font(theme::LABEL)
                .color(theme::danger())
                .shrink()
                .wrap(),
        )
}

/// A [`button`] for tight places, such as the footer of the message box.
pub fn small_button(key: impl IntoMemoKey, label: &str, look: Look) -> El {
    small_face(key, label, look).child(text(label).font(theme::LABEL_BOLD).color(look.text()))
}

pub fn small_face(key: impl IntoMemoKey, label: &str, look: Look) -> El {
    face(key, label, look).h(28.0).min_w(56.0).radius(4.0)
}

/// A one-line text field in a dialog, with its label above.
pub fn labeled_field(
    key: &str,
    label: &str,
    hint: &str,
    edit: &TextEdit,
    of: impl for<'a> Fn(&'a mut State) -> Option<&'a mut TextEdit> + 'static,
) -> El {
    col()
        .w_full()
        .gap(8.0)
        .children(
            (!label.is_empty()).then(|| text(label).font(theme::BODY_BOLD).color(theme::body())),
        )
        .child(
            el().w_full()
                .child(
                    text_input(edit, theme::BODY)
                        .key(key)
                        .label(if label.is_empty() { hint } else { label })
                        .single_line()
                        .color(theme::text())
                        .placeholder(hint, theme::faint())
                        .w_full()
                        .h(36.0)
                        .px(12.0)
                        .align_y(rune::Align::Center)
                        .radius(8.0)
                        .fill(theme::bg())
                        .border(1.0, theme::input_edge())
                        .focus_ring(1.0, -1.0, theme::link())
                        .focus_ring_always()
                        .on_edit_opt(of),
                )
                .child(glow(key)),
        )
}

/// A field that opens a menu of choices.
pub fn select(key: &str, value: &str) -> El {
    select_in(key, value, theme::text())
}

/// A [`select`] without a value yet, with words that say so.
pub fn select_empty(key: &str, hint: &str) -> El {
    select_in(key, hint, theme::faint())
}

fn select_in(key: &str, value: &str, color: Color) -> El {
    row()
        .key(key)
        .role("combobox")
        .label(value)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .h(36.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .radius(8.0)
        .border(1.0, theme::input_edge())
        .hover_fill(theme::surface())
        .child(
            text(value)
                .font(theme::BODY)
                .color(color)
                .grow(1.0)
                .shrink()
                .truncate(),
        )
        .child(Icon::Down.el(16.0, theme::muted()))
}

/// A [`select`] with an icon before its value.
pub fn picker(key: &str, icon: Icon, value: &str) -> El {
    row()
        .key(key)
        .role("combobox")
        .label(value)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .h(36.0)
        .px(12.0)
        .gap(6.0)
        .center_y()
        .radius(8.0)
        .border(1.0, theme::input_edge())
        .hover_fill(theme::surface())
        .child(icon.el(16.0, theme::muted()))
        .child(
            text(value)
                .font(theme::BODY)
                .color(theme::text())
                .grow(1.0)
                .shrink()
                .truncate(),
        )
        .child(Icon::Down.el(16.0, theme::text()))
}

/// The surface of menus, pickers and suggestion lists.
pub fn surface(surface: El) -> El {
    surface
        .radius(6.0)
        .fill(theme::raised())
        .border(1.0, theme::border())
        .shadow(4.0, 12.0, Color::BLACK.alpha(0.3))
}

/// A window in the middle of the dimmed app. It holds the keyboard until `close` runs, which the
/// Escape key, the cross and a press beside it do. The body scrolls where it is too tall. Give
/// the field or button to start on `.autofocus()`, and the main button `.default_button()`.
pub fn modal(
    key: &str,
    title: &str,
    width: f32,
    body: Vec<El>,
    buttons: Vec<El>,
    close: impl Fn(&mut State, &mut Tx) + Clone + 'static,
) -> El {
    modal_about(key, title, None, width, body, buttons, close)
}

/// A [`modal`] with a line under its title.
pub fn modal_about(
    key: &str,
    title: &str,
    about: Option<El>,
    width: f32,
    body: Vec<El>,
    buttons: Vec<El>,
    close: impl Fn(&mut State, &mut Tx) + Clone + 'static,
) -> El {
    let mut window = surface(col())
        .key(key)
        .role("dialog")
        .label(title)
        .modal_tx(true, close.clone())
        .w(width)
        .shrink()
        .min_h(0.0)
        // As in Slack, up to 80 % of the window, whose edges the backdrop keeps free.
        .max_h_frac(0.87)
        .radius(8.0)
        .fill(theme::bg())
        .shadow(18.0, 48.0, Color::BLACK.alpha(0.35))
        .child(
            row()
                .w_full()
                .min_h(70.0)
                .pl(28.0)
                .pr(20.0)
                .py(14.0)
                .gap(6.0)
                .center_y()
                .child(
                    col()
                        .shrink()
                        .child(
                            text(title)
                                .role("heading")
                                .font(theme::HEADING)
                                .color(theme::body())
                                .truncate(),
                        )
                        .children(about),
                )
                .child(spacer())
                .child(
                    plain_button("dialog-close", "Close")
                        .size(36.0, 36.0)
                        .radius(8.0)
                        .hover_fill(theme::hover())
                        .child(Icon::Close.el(24.0, theme::muted()))
                        .on_press(close),
                ),
        )
        .child(
            col()
                .key("dialog-body")
                .w_full()
                .shrink()
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    col()
                        .w_full()
                        .px(28.0)
                        .pb(if buttons.is_empty() { 28.0 } else { 20.0 })
                        .gap(14.0)
                        .children(body),
                ),
        );
    if !buttons.is_empty() {
        window = window.child(
            row()
                .w_full()
                .px(28.0)
                .py(24.0)
                .gap(12.0)
                .justify_end()
                .children(buttons),
        );
    }
    el().key(format!("{key}-backdrop"))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .padding(36.0)
        .center()
        .fill(theme::scrim())
        .child(window)
}

/// The mark behind the name of an app or of a workflow.
pub fn app_mark(workflow: bool) -> El {
    mark(if workflow { "WORKFLOW" } else { "APP" })
}

/// A small mark behind a name.
pub fn mark(label: &str) -> El {
    el().h(14.0)
        .px(3.0)
        .center()
        .radius(2.0)
        .fill(theme::surface())
        .child(text(label).font(theme::BADGE).color(theme::muted()))
}

/// Quiet words before the buttons of a [`modal`], such as "Step 1 of 2".
pub fn step(words: Option<&str>) -> El {
    let words = words.map(|words| text(words).font(theme::BODY).color(theme::muted()));
    row().h(36.0).grow(1.0).center_y().children(words)
}

/// A small button that shows a choice and opens a menu with the others.
pub fn drop_pill(key: impl IntoMemoKey, label: &str) -> El {
    pill(key, label, false).child(Icon::Down.el(14.0, theme::muted()))
}

/// The title of a page without a bar.
pub fn page_title(title: &str) -> El {
    row().w_full().h(50.0).px(20.0).center_y().child(
        text(title)
            .role("heading")
            .font(theme::TITLE)
            .color(theme::text())
            .shrink()
            .truncate(),
    )
}

/// A wide field over a list that it filters.
pub fn search_field(
    edit: &TextEdit,
    key: &'static str,
    placeholder: &str,
    of: fn(&mut State) -> &mut TextEdit,
) -> El {
    row()
        .w_full()
        .h(36.0)
        .pl(12.0)
        .gap(4.0)
        .center_y()
        .radius(8.0)
        .border(1.0, theme::input_edge())
        .focus_within_ring(1.0, -1.0, theme::link())
        .child(glow(key))
        .child(Icon::Search.el(18.0, theme::muted()))
        .child(
            text_input(edit, theme::BODY)
                .key(key)
                .label(placeholder)
                .single_line()
                .placeholder(placeholder, theme::faint())
                .color(theme::text())
                .grow(1.0)
                .shrink()
                .h(34.0)
                .px(8.0)
                .align_y(Align::Center)
                .on_edit(of),
        )
}

/// The bar with a page's title.
pub fn page_header(title: &str) -> El {
    row()
        .w_full()
        .h(49.0)
        .pl(18.0)
        .pr(16.0)
        .gap(8.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(
            text(title)
                .role("heading")
                .font(theme::TITLE)
                .color(theme::text())
                .shrink()
                .truncate(),
        )
}

/// A page's tabs under its title.
pub fn tabs(tabs: impl IntoIterator<Item = El>) -> El {
    row()
        .role("tablist")
        .focus_group()
        .w_full()
        .h(36.0)
        .px(12.0)
        .gap(4.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .children(tabs)
}

/// A tab with an icon, over a page.
pub fn page_tab(s: &State, key: impl IntoMemoKey, label: &str, icon: Icon, here: bool) -> El {
    let color = if here { theme::text() } else { theme::muted() };
    let line = el()
        .pin(Some(0.0), None, Some(0.0), Some(-1.0))
        .h(2.0)
        .fill(s.prefs.chrome().line);
    row()
        .key(key)
        .role("tab")
        .label(label)
        .focus_selected(here)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .hover_group()
        .h_full()
        .shrink()
        .child(
            row()
                .shrink()
                .h(28.0)
                .mt(5.0)
                .px(8.0)
                .gap(4.0)
                .center_y()
                .radius(6.0)
                .group_fill(theme::hover())
                .child(icon.el(16.0, color))
                .child(
                    text(label)
                        .font(theme::LABEL_BOLD)
                        .color(color)
                        .max_w(180.0)
                        .shrink()
                        .truncate(),
                ),
        )
        .children(here.then_some(line))
}

pub fn tab(key: impl IntoMemoKey, label: &str, here: bool) -> El {
    let (font, color) = if here {
        (theme::LABEL_BOLD, theme::text())
    } else {
        (theme::LABEL_BOLD, theme::muted())
    };
    let line = el()
        .pin(Some(8.0), None, Some(8.0), Some(0.0))
        .h(2.0)
        .radius(1.0)
        .fill(theme::text());
    row()
        .key(key)
        .role("tab")
        .label(label)
        .focus_selected(here)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .h(36.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(6.0)
        .hover_fill(theme::hover())
        .child(text(label).font(font).color(color))
        .children(here.then_some(line))
}

/// A filter that is on or off.
pub fn pill(key: impl IntoMemoKey, label: &str, on: bool) -> El {
    let pill = row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .h(28.0)
        .px(10.0)
        .gap(6.0)
        .center_y()
        .radius(8.0);
    let (pill, color) = if on {
        (pill.fill(theme::selected()), theme::white(1.0))
    } else {
        (
            pill.border(1.0, theme::border()).hover_fill(theme::hover()),
            theme::muted(),
        )
    };
    pill.child(text(label).font(theme::LABEL).color(color))
}

/// A filter over a list of results, as in Slack's search. `drops` marks a menu.
pub fn chip(key: impl IntoMemoKey, icon: Option<Icon>, label: &str, on: bool, drops: bool) -> El {
    let color = if on { theme::bg() } else { theme::text() };
    let chip = row()
        .key(key)
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .h(28.0)
        .px(9.0)
        .gap(6.0)
        .center_y()
        .radius(8.0);
    let chip = if on {
        chip.fill(theme::link())
    } else {
        chip.border(1.0, theme::border()).hover_fill(theme::hover())
    };
    let chip = chip
        .children(icon.map(|icon| icon.el(16.0, color)))
        .child(text(label).font(theme::LABEL_BOLD).color(color));
    if drops {
        chip.child(Icon::Down.el(14.0, color))
    } else {
        chip.a11y_selected(on)
    }
}

/// A ring that turns while something starts.
pub fn spinner(size: f32, color: Color) -> El {
    static RING: rune::Icon = rune::Icon {
        name: "ruck-spinner",
        view: 24.0,
        body: r#"<path d="M12 2.5a9.5 9.5 0 0 1 9.5 9.5" fill="none" stroke="currentColor" stroke-width="2.4" stroke-linecap="round"><animateTransform attributeName="transform" type="rotate" from="0 12 12" to="360 12 12" dur="1s" repeatCount="indefinite"/></path>"#,
    };
    rune::icon(&RING, size).color(color).role("status")
}

/// Grey lines in place of a list that loads.
pub fn loading(label: &str) -> El {
    col()
        .key("loading")
        .role("status")
        .label(label)
        .w_full()
        .px(20.0)
        .py(20.0)
        .gap(24.0)
        .children([0.7, 0.5, 0.8, 0.6, 0.45].map(|width| {
            row()
                .w_full()
                .gap(12.0)
                .child(el().size(36.0, 36.0).radius(8.0).fill(theme::hover()))
                .child(
                    col()
                        .grow(1.0)
                        .gap(8.0)
                        .py(4.0)
                        .child(el().w(140.0).h(10.0).radius(5.0).fill(theme::press()))
                        .child(el().w_frac(width).h(10.0).radius(5.0).fill(theme::hover())),
                )
        }))
}

/// A square picture from an address. The name beside it says what it is.
pub fn picture(pictures: &Pictures, url: &str, size: f32) -> El {
    let square = el()
        .size(size, size)
        .radius(corner(size))
        .fill(theme::raised())
        .a11y_hidden();
    match pictures.get(url) {
        Some(image) => square.pixels_fit(image.pixels(), SurfaceFit::Fill),
        None => square,
    }
}

/// The name to show for the author of a message.
pub fn author(s: &State, message: &Message) -> String {
    let bot = {
        let store = s.store();
        message.bot_id.is_some()
            || message.subtype.as_deref() == Some("bot_message")
            || message
                .user
                .as_ref()
                .and_then(|user| store.user(user))
                .is_some_and(|user| user.is_bot)
    };
    if let Some(name) = message.username.as_ref().filter(|_| bot) {
        return name.clone();
    }
    match &message.user {
        Some(user) => s.user_name(user).to_string(),
        None => message.app_name.clone().unwrap_or_default(),
    }
}

/// `#general`, or the names of the people in a direct message.
pub fn place_name(s: &State, channel: &Id) -> String {
    let bare = s
        .store()
        .channel(channel)
        .is_some_and(|channel| channel.is_dm() || channel.is_huddle);
    let mark = if bare { "" } else { "#" };
    format!("{mark}{}", s.channel_name(channel))
}

/// `1 member`, `2 members`, `1,200 members`.
pub fn count(count: usize, noun: &str) -> String {
    let digits = count.to_string();
    let mut out = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    let plural = if count == 1 { "" } else { "s" };
    format!("{out} {noun}{plural}")
}

/// A short time for a list: the hour today, else the day.
pub fn when(ts: Ts) -> String {
    let then = LocalTime::at(ts.secs() * 1000);
    let now = Ts::now().secs();
    let days = |at: i64, offset: i32| (at + i64::from(offset)).div_euclid(86_400);
    let ago = days(now, then.offset) - days(ts.secs(), then.offset);
    let half = if then.hour < 12 { "AM" } else { "PM" };
    match ago {
        ..=0 => format!("{}:{:02} {half}", (then.hour + 11) % 12 + 1, then.minute),
        1 => lang::open().near(-1).unwrap_or_default().to_owned(),
        2..=6 => {
            let day = days(ts.secs(), then.offset);
            lang::open().weekday(day).to_owned()
        }
        _ => {
            let this_year = LocalTime::at(now * 1000).year == then.year;
            let year = (!this_year).then_some(then.year);
            lang::open().date(then.month, then.day, year, true, false)
        }
    }
}

/// As Slack says it: minutes in the last hour, and then the time.
pub fn ago(ts: Ts) -> String {
    match Ts::now().secs() - ts.secs() {
        ..60 => "Just now".to_owned(),
        // 59 and a half are an hour.
        seconds @ 60..3570 => match (seconds + 30) / 60 {
            1 => "1 min".to_owned(),
            minutes => format!("{minutes} mins"),
        },
        _ => when(ts),
    }
}

/// The switch over a list that leaves only what is unread. `ink` is for both of its parts, and
/// `lit` for the track and the handle while it is on.
pub fn unreads_switch(
    key: impl IntoMemoKey,
    label: &str,
    on: bool,
    ink: Color,
    lit: [Color; 2],
) -> El {
    let track = row().w(28.0).h(18.0).px(3.0).center_y().radius(9.0);
    let track = if on {
        track.fill(lit[0])
    } else {
        track.border(1.0, ink)
    };
    let handle = el().size(12.0, 12.0).radius(6.0);
    row()
        .key(key)
        .role("switch")
        .label("Show only unread messages")
        .checked(on)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .h(28.0)
        .gap(8.0)
        .center_y()
        .child(text(label).font(theme::SMALL_BOLD).color(ink))
        .child(track.child(if on {
            handle.ml(10.0).fill(lit[1])
        } else {
            handle.fill(ink)
        }))
}

/// A switch with its label.
pub fn switch(s: &State, key: impl IntoMemoKey, label: &str, on: bool) -> El {
    let track = row()
        .w(28.0)
        .h(16.0)
        .px(2.0)
        .center_y()
        .radius(8.0)
        .fill(if on {
            theme::active()
        } else {
            theme::white(0.3)
        })
        .child(
            el().size(12.0, 12.0)
                .radius(6.0)
                .ml(if on { 12.0 } else { 0.0 })
                .fill(theme::text()),
        );
    row()
        .key(key)
        .role("switch")
        .label(label)
        .checked(on)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .h(28.0)
        .gap(6.0)
        .center_y()
        .child(text(label).font(theme::LABEL).color(s.prefs.chrome().text))
        .child(track)
}

/// The box of a list or a reply, which Slack leaves to the browser. `None` stands for some of them.
pub fn check_mark(size: f32, on: Option<bool>) -> El {
    let mark = el().size(size, size).center().radius(2.5);
    let icon = match on {
        Some(false) => {
            return mark
                .fill(theme::check_empty())
                .border(1.0, theme::check_edge());
        }
        Some(true) => Icon::Check,
        None => Icon::Minus,
    };
    mark.fill(theme::check_fill())
        .child(icon.el(size - 2.0, theme::check_mark()))
}

/// A green switch with a mark. The row or button around it takes the press.
pub fn track(on: bool) -> El {
    let knob = el().size(16.0, 16.0).radius(8.0).fill(theme::on_color());
    let track = row().w(34.0).h(20.0).px(2.0).center_y().radius(10.0);
    if on {
        track
            .fill(theme::green())
            .child(Icon::Check.el(14.0, theme::on_color()))
            .child(knob)
    } else {
        track.fill(theme::input_edge()).child(knob)
    }
}

/// The larger switch of a dialog, an outline while it is off.
pub fn wide_track(on: bool) -> El {
    let knob = el().size(20.0, 20.0).radius(10.0);
    let track = row().w(54.0).h(30.0).px(6.0).center_y().radius(15.0);
    if on {
        track
            .fill(theme::green())
            .gap(6.0)
            .child(Icon::Check.el(16.0, theme::on_color()))
            .child(knob.fill(theme::on_color()))
    } else {
        track
            .border(1.0, theme::input_edge())
            .child(knob.fill(theme::muted()))
    }
}

/// The buttons over a row of a list.
pub fn row_tools(key: &'static str) -> El {
    row()
        .key(key)
        .role("toolbar")
        .label("Actions")
        .padding(3.0)
        .radius(12.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .shadow(1.0, 2.0, theme::shadow())
        .cursor(Cursor::Default)
        // A press between the buttons is not one on the row.
        .on_press(|_: &mut State| {})
}

/// One of the [`row_tools`].
pub fn row_tool(key: impl IntoMemoKey, label: &str, icon: Icon) -> El {
    plain_button(key, label)
        .size(32.0, 32.0)
        .radius(8.0)
        .hover_fill(theme::hover())
        .child(icon.el(18.0, theme::text()))
}

/// The pictures of two people of a group, one over the other.
pub fn faces(s: &State, people: &[Id], size: f32) -> El {
    let store = s.store();
    let mut others = people.iter().filter(|id| **id != store.me);
    let small = size * 0.67;
    let face = |id: Option<&Id>| {
        let user = id.and_then(|id| store.user(id));
        avatar(&s.pictures, user.map(|user| &**user), small)
    };
    let (first, second) = (others.next(), others.next());
    el().size(size, size)
        .child(face(second).pin(Some(0.0), Some(0.0), None, None))
        .child(
            face(first)
                .border(1.5, theme::white(0.25))
                .pin(None, None, Some(0.0), Some(0.0)),
        )
}
