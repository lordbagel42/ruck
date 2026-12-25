//! The menu of a right-click on the words of a message on a Mac. Slack leaves it to the system
//! there, so it has what every Mac app has for a text, and not the actions of the message. Slack
//! shows the menu of the message where a character is not under the pointer, so that menu opens
//! beside the words.

use std::io::Write;
use std::process::{Child, Command, Stdio};

use reqwest::Url;
use rune::{El, PopupEntry, PopupItem, PopupMenu, SelectionMenuContext, Tx};

use crate::keys;
use crate::menus::Target;
use crate::state::State;

/// macOS cuts the words in the name of an item too.
const SHOWN: usize = 30;

#[cfg(test)]
thread_local! {
    static AS_MAC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Gives this menu to all text in `part`. Elsewhere the menu of the message opens, because these
/// systems have none for a text without a selection.
pub fn on(part: El, message: Target) -> El {
    if !keys::MAC && !as_mac() {
        return part;
    }
    part.selection_menu(
        move |s: &State, on: &SelectionMenuContext, system: PopupMenu| {
            build(s, &message, on, system)
        },
        pick,
    )
}

#[cfg(not(test))]
fn as_mac() -> bool {
    false
}

#[cfg(test)]
fn as_mac() -> bool {
    AS_MAC.with(std::cell::Cell::get)
}

/// Lets a test on another system act as a Mac in [`on`], while this lives.
#[cfg(test)]
pub(super) fn as_a_mac() -> AsMac {
    AS_MAC.with(|as_mac| as_mac.set(true));
    AsMac
}

#[cfg(test)]
pub(super) struct AsMac;

#[cfg(test)]
impl Drop for AsMac {
    fn drop(&mut self) {
        AS_MAC.with(|as_mac| as_mac.set(false));
    }
}

/// Whether the press is beside the word that Rune picked. Rune gives a press in the empty part
/// of a line the nearest word, which is the last one there.
fn beside(on: &SelectionMenuContext) -> bool {
    let at = on.point();
    let [x, y, width, height] = on.anchor_rect();
    at.x < x || at.x > x + width || at.y < y || at.y > y + height
}

fn build(s: &State, message: &Target, on: &SelectionMenuContext, system: PopupMenu) -> PopupMenu {
    if beside(on) {
        let at = on.point();
        s.messages
            .beside_words
            .replace(Some((message.clone(), [at.x, at.y])));
        // An empty menu shows nothing. The next poll opens the menu of the message.
        return PopupMenu::new();
    }
    let words = on.text().trim();
    if words.is_empty() {
        return system;
    }
    let mut shown: String = words.chars().take(SHOWN).collect();
    if shown.len() < words.len() {
        shown.push('…');
    }
    let shown = shown.replace('\n', " ");
    let mut menu = PopupMenu::new()
        .item(PopupItem::new("look-up", format!("Look Up “{shown}”")))
        .item(PopupItem::new("google", "Search with Google"))
        .separator();
    for entry in system.entries() {
        menu = match entry {
            PopupEntry::Item(item) => menu.item(item.clone()),
            _ => menu.separator(),
        };
    }
    let speech = PopupMenu::new()
        .item(PopupItem::new("speak", "Start Speaking"))
        .item(PopupItem::new("quiet", "Stop Speaking").enabled(s.messages.voice.is_some()));
    menu.separator().submenu("Speech", speech)
}

fn pick(s: &mut State, item: &str, on: &SelectionMenuContext, tx: &mut Tx) {
    let words = on.text().trim();
    match item {
        "look-up" => tx.look_up(words, on),
        "google" => {
            let url = Url::parse_with_params("https://www.google.com/search", [("q", words)]);
            s.browse(url.expect("a fixed address").as_str(), tx);
        }
        "speak" => {
            hush(s);
            s.messages.voice = speak(words);
        }
        "quiet" => hush(s),
        _ => {}
    }
}

/// Reads the words aloud with the voice of the system.
fn speak(words: &str) -> Option<Child> {
    let mut say = Command::new("/usr/bin/say");
    let mut voice = say.args(["-f", "-"]).stdin(Stdio::piped()).spawn().ok()?;
    // It starts to read when the pipe closes.
    voice.stdin.take()?.write_all(words.as_bytes()).ok()?;
    Some(voice)
}

fn hush(s: &mut State) {
    if let Some(mut voice) = s.messages.voice.take() {
        voice.kill().ok();
        voice.wait().ok();
    }
}
