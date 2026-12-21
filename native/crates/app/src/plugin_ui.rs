//! The app's side of plugins: the bundled ones, their colours and the app's own `ui` nodes.

use rune_psychoscript::ScriptOptions;

use crate::theme;

/// `(plugin ID, source)` of every plugin in `native/plugins`.
pub const BUNDLED: &[(&str, &str)] = &[];

pub fn options() -> ScriptOptions {
    ScriptOptions::new().text(theme::BODY, [400.0, 500.0, 600.0, 700.0])
}
