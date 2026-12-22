//! The app's side of plugins: the bundled ones, their colours and the app's own `ui` nodes.

use std::rc::Rc;

use rune::{
    Align, Color, Cursor, El, ImageFilter, PixelsWrap, Side, SurfaceFit, TextEdit, Tx, el, row,
    text, text_input,
};
use rune_psychoscript::{Data, HostNode, NodeArgs, ScriptOptions};
use rustc_hash::FxHashMap;
use taut_plugins::{Blur, Bundled, Choice, Entry, Hook, Owner, Shared, Target, field_key};
use taut_slack::{Id, emoji};

use crate::icons::Icon;
use crate::images::{self, Pictures};
use crate::state::State;
use crate::{menus, theme, ui};

/// How much of a conversation the plugins blur.
pub fn blur_of(s: &State, channel: &Id) -> Blur {
    if !s.plugins.draws(Hook::ChannelBlur) {
        return Blur::default();
    }
    match s.store().channel(channel) {
        Some(known) => s.plugins.channel_blur(known),
        None => Blur::default(),
    }
}

/// Blurs an element until the pointer is over the hover group around it.
pub fn blurred(content: El, strength: f32) -> El {
    if strength <= 0.0 {
        return content;
    }
    let edge = Some(-3.0);
    el().shrink().min_w(0.0).child(content).child(
        el().pin(edge, edge, edge, edge)
            .radius(4.0)
            .backdrop_blur(strength)
            .group_opacity(1.0, 0.0),
    )
}

/// Every plugin in `native/plugins`, which `build.rs` compiled.
pub const BUNDLED: &[Bundled] = include!(concat!(env!("OUT_DIR"), "/plugins.rs"));

/// The inputs in plugin interfaces that someone edited. [`Shared`] has a copy of each, because
/// a node is built without the app's state.
#[derive(Default)]
pub struct Ui {
    inputs: FxHashMap<String, TextEdit>,
    /// The plugin's button that the user pressed last.
    pressed: String,
}

/// Runs what a plugin's button does. Its menu opens at the element with this key.
pub fn press(s: &mut State, key: &str, entry: &Entry, target: Target<'_>, tx: &mut Tx) {
    key.clone_into(&mut s.plugin_ui.pressed);
    s.plugins.run(&entry.plugin, &entry.item, target, tx);
}

/// Opens a plugin's menu.
pub fn menu(s: &mut State, plugin: &Rc<str>, choices: Vec<Choice>, tx: &mut Tx) {
    let rows = choices.into_iter().map(|choice| {
        let (plugin, emoji) = (plugin.clone(), choice.emoji.clone());
        let label = choice.label.clone();
        let run = move |s: &mut State, tx: &mut Tx| s.plugins.choose(&plugin, &choice, tx);
        menus::Row::Item(menus::Item::plain(label, run).emoji(&emoji))
    });
    menus::show(s, rows.collect(), s.shared.pointer.get(), tx);
    let key = std::mem::take(&mut s.plugin_ui.pressed);
    if !key.is_empty() {
        menus::beside(s, key, Side::Bottom, Align::Start);
    }
}

/// Gives plugins the newest carets and window size. The window calls this before it draws them.
pub fn sync(s: &State, size: (f32, f32)) {
    s.shared.window.set([size.0, size.1]);
    let mut fields = s.shared.fields.borrow_mut();
    for (key, edit) in &s.plugin_ui.inputs {
        if let Some(field) = fields.get_mut(key)
            && field.edit.same_model(edit)
            && field.edit != *edit
        {
            field.edit = edit.clone();
        }
    }
}

fn input_of<'a>(s: &'a mut State, key: &str) -> Option<&'a mut TextEdit> {
    let fields = s.shared.fields.borrow();
    let inputs = &mut s.plugin_ui.inputs;
    let Some(field) = fields.get(key) else {
        inputs.remove(key);
        return None;
    };
    let edit = inputs
        .entry(key.to_owned())
        .or_insert_with(|| field.edit.clone());
    if !edit.same_model(&field.edit) {
        *edit = field.edit.clone();
    }
    Some(edit)
}

/// What a new plugin VM draws with.
pub fn options(shared: Rc<Shared>, pictures: Rc<Pictures>) -> impl Fn(Owner) -> ScriptOptions {
    move |owner| {
        let (input, avatar, image, icon_shared) =
            (owner.clone(), shared.clone(), owner, shared.clone());
        let (avatars, images, emojis) = (pictures.clone(), pictures.clone(), pictures.clone());
        let input_shared = shared.clone();
        ScriptOptions::new()
            .text(theme::BODY, [400.0, 500.0, 600.0, 700.0])
            .palette(Rc::new(|name, _| palette(name)))
            .node(HostNode::new("input", move |args| {
                build_input(args, &input, &input_shared)
            }))
            .node(HostNode::new("button", build_button))
            .node(HostNode::new("icon", |args| {
                let name = args.string("name").ok_or("needs a name")?;
                let icon = Icon::named(name).ok_or_else(|| format!("there is no icon {name}"))?;
                Ok(icon.el(number(args, "size", 18.0), color(args, "color")))
            }))
            .node(HostNode::new("avatar", move |args| {
                let size = number(args, "size", 20.0);
                let user = args.string("user").ok_or("needs a user ID")?;
                let user = avatar.store.borrow().user(user).cloned();
                let picture = ui::avatar(&avatars, user.as_deref(), size);
                Ok(if args.flag("round") {
                    picture.radius(size / 2.0)
                } else {
                    picture
                })
            }))
            .node(HostNode::new("image", move |args| {
                build_image(args, &image, &images)
            }))
            .node(HostNode::new("emoji", move |args| {
                let name = args.string("name").ok_or("needs a name")?;
                let size = number(args, "size", 18.0);
                Ok(build_emoji(name, size, &icon_shared, &emojis))
            }))
    }
}

/// The colour names of `ui` props.
fn palette(name: &str) -> Option<Color> {
    Some(match name {
        "bg" => theme::bg(),
        "raised" | "card" => theme::raised(),
        "text" => theme::text(),
        "strong" => theme::text(),
        "text-secondary" => theme::muted(),
        "border" | "separator" | "card-border" => theme::border(),
        "hover" | "control-off" => theme::hover(),
        "press" | "control-track" => theme::press(),
        "selected" | "indicator" => theme::selected(),
        "primary" => theme::green(),
        "danger" => theme::red(),
        // Hex colours are Rune's own.
        name if name.starts_with('#') => return None,
        name => return theme::color(name),
    })
}

fn number(args: &NodeArgs, name: &str, default: f32) -> f32 {
    args.number(name).map_or(default, |value| value as f32)
}

fn color(args: &NodeArgs, name: &str) -> Color {
    args.color(name).unwrap_or(theme::muted())
}

fn build_input(args: &mut NodeArgs, owner: &Owner, shared: &Rc<Shared>) -> Result<El, String> {
    let name = args.string("key").ok_or("needs a key")?.to_owned();
    let key = field_key(&owner.id, &name);
    let edit = shared.field(&key, args.string("value").unwrap_or_default());
    let label = args
        .string("label")
        .or_else(|| args.string("placeholder"))
        .unwrap_or_default();
    let lines = number(args, "lines", 1.0);
    let mut input = text_input(&edit, theme::BODY)
        .key(name)
        .label(label)
        .color(theme::text())
        .w_full()
        .px(12.0)
        .radius(8.0)
        .fill(theme::bg())
        .border(1.0, theme::input_edge())
        .focus_within_ring(1.0, 0.0, theme::link());
    input = if lines > 1.0 {
        input
            .py(8.0)
            .min_h(lines * theme::BODY.line_height + 16.0)
            .return_inserts_newline(true)
    } else {
        input.h(36.0).py(6.0).single_line()
    };
    if let Some(hint) = args.string("placeholder") {
        input = input.placeholder(hint, theme::faint());
    }
    if args.flag("secret") {
        input = input.secure();
    }
    if args.flag("autofocus") {
        input = input.autofocus();
    }
    let (change, submit) = (args.press_later("onChange"), args.press_later("onSubmit"));
    let blur = args.press_later("onBlur");
    let lens = key.clone();
    let changed = key.clone();
    let input = input
        .on_edit_opt(move |s: &mut State| input_of(s, &lens))
        .on_input_change(move |s: &mut State, tx: &mut Tx| {
            let Some(text) = input_of(s, &changed).map(|edit| edit.text.clone()) else {
                return;
            };
            if let Some(field) = s.shared.fields.borrow_mut().get_mut(&changed) {
                field.edit = s.plugin_ui.inputs[&changed].clone();
            }
            if let Some(change) = &change {
                change.run(s, tx, vec![("text", Data::String(text))]);
            }
        });
    let tell = |press: rune_psychoscript::Press, key: String| {
        move |s: &mut State, tx: &mut Tx| {
            let text = input_of(s, &key).map(|edit| edit.text.clone());
            let text = Data::String(text.unwrap_or_default());
            press.run(s, tx, vec![("text", text)]);
        }
    };
    let input = match submit {
        Some(submit) => input.on_submit(tell(submit, key.clone())),
        None => input,
    };
    Ok(match blur {
        Some(blur) => input.on_focus_lost(tell(blur, key)),
        None => input,
    })
}

fn build_button(args: &mut NodeArgs) -> Result<El, String> {
    let words = args.content().unwrap_or_default().to_owned();
    let icon = match args.string("icon") {
        Some(name) => Some(Icon::named(name).ok_or_else(|| format!("there is no icon {name}"))?),
        None => None,
    };
    let label = args.string("label").unwrap_or(&words).to_owned();
    let (small, off) = (args.flag("small"), args.flag("disabled"));
    // Slack's `c-button--small` and `c-button--medium`.
    let (height, width, radius, font) = if small {
        (28.0, 56.0, 4.0, theme::LABEL_BOLD)
    } else {
        (36.0, 80.0, 8.0, theme::BODY_BOLD)
    };
    let mut button = row()
        .role("button")
        .label(label.clone())
        .h(height)
        .gap(6.0)
        .center()
        .radius(radius);
    button = if words.is_empty() {
        button.w(height).help(label)
    } else {
        button.min_w(width).px(12.0)
    };
    button = match args.string("look") {
        _ if off => button.fill(theme::raised()),
        None | Some("plain") if args.flag("active") => button.fill(theme::selected()),
        None | Some("plain") if words.is_empty() => {
            button.hover_fill(theme::hover()).press_fill(theme::press())
        }
        None | Some("plain") => button
            .border(1.0, theme::edge())
            .hover_fill(theme::hover())
            .press_fill(theme::press()),
        Some("ghost") => button.hover_fill(theme::hover()).press_fill(theme::press()),
        Some("primary") => button.fill(theme::green()).hover_brightness(1.1),
        Some("danger") => button.fill(theme::red()).hover_brightness(1.1),
        Some(other) => return Err(format!("there is no look {other}")),
    };
    let ink = if off || (words.is_empty() && !args.flag("active")) {
        theme::muted()
    } else {
        theme::text()
    };
    if let Some(icon) = icon {
        button = button.child(icon.el(if small { 16.0 } else { 18.0 }, ink));
    }
    if !words.is_empty() {
        button = button.child(text(words).font(font).color(ink));
    }
    button = button.children(std::mem::take(&mut args.children));
    if off {
        return Ok(button);
    }
    let button = button
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .focus_ring(1.0, 0.0, theme::link());
    Ok(args.on_press(button, "onPress"))
}

fn build_image(args: &mut NodeArgs, owner: &Owner, pictures: &Pictures) -> Result<El, String> {
    let url = args.string("url").ok_or("needs a url")?;
    if !owner.may_show(url) {
        return Err(format!("{url} is not in this plugin's `hosts` list"));
    }
    let (w, h) = (number(args, "w", 24.0), number(args, "h", 24.0));
    let square = el()
        .size(w, h)
        .label(args.string("label").unwrap_or_default());
    let Some(image) = pictures.get(url) else {
        return Ok(square);
    };
    let square = if args.flag("pixelated") {
        square.image_filter(ImageFilter::Nearest)
    } else {
        square
    };
    // `crop` shows one part of a sheet of pictures: its left, top, width and height.
    let crop = match args.data("crop") {
        Some(Data::List(crop)) => {
            let at = |at: usize| crop.get(at).and_then(Data::as_f64).unwrap_or(0.0) as f32;
            Some([at(0), at(1), at(2), at(3)])
        }
        _ => None,
    };
    let Some([left, top, part_w, part_h]) = crop.filter(|crop| crop[2] > 0.0 && crop[3] > 0.0)
    else {
        return Ok(square.pixels_fit(image.pixels(), SurfaceFit::Fill));
    };
    let (sheet_w, sheet_h) = image.pixels().size();
    let (x, y) = (w / part_w, h / part_h);
    let sheet = [-left * x, -top * y, sheet_w as f32 * x, sheet_h as f32 * y];
    Ok(square.pixels_wrap(image.pixels(), sheet, PixelsWrap::Repeat))
}

fn build_emoji(name: &str, size: f32, shared: &Shared, pictures: &Pictures) -> El {
    let mut name = name.trim_matches(':').to_owned();
    let store = shared.store.borrow();
    for _ in 0..4 {
        if let Some(glyph) = emoji::unicode(&name) {
            let mut style = theme::BODY;
            style.size = size;
            style.line_height = size * 1.2;
            return text(glyph).font(style);
        }
        let Some(url) = store.custom_emoji(&name) else {
            break;
        };
        if let Some(other) = url.strip_prefix("alias:") {
            name = other.to_owned();
            continue;
        }
        let square = el().size(size, size);
        let image = match size {
            ..=images::EMOJI => pictures.emoji(url),
            _ => pictures.get(url),
        };
        return match image {
            Some(image) => square.pixels_fit(image.pixels(), SurfaceFit::Fit),
            None => square,
        };
    }
    text(format!(":{name}:"))
        .font(theme::LABEL)
        .color(theme::muted())
}

#[cfg(test)]
#[path = "plugin_tests.rs"]
mod tests;
