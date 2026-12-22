//! Windows over the app, and toasts.

use std::rc::Rc;

use rune::{Cx, El, Tx, el, text};
use taut_plugins::Modal;

use crate::state::State;
use crate::{chrome, details, emoji_picker, menus, settings, switcher, theme};

pub enum Overlay {
    Switcher,
    Settings,
    EmojiPicker,
    Menu,
    /// The menus of the rail, the top bar and the workspace's name.
    Switch,
    Workspace,
    Account,
    More,
    Create,
    History,
    Shortcuts,
    Details,
    /// A window that a plugin opened.
    Plugin {
        plugin: Rc<str>,
        modal: Modal,
    },
}

#[derive(Default)]
pub struct Ui {
    pub toast: Option<String>,
}

pub fn toast(s: &mut State, text: String, _: &mut Tx) {
    s.overlays.toast = Some(text);
}

pub fn view(s: &State, cx: &mut Cx<State>) -> Vec<El> {
    let mut out = Vec::new();
    out.extend(s.overlay.as_ref().map(|overlay| {
        match overlay {
            Overlay::Switcher => switcher::view(s, cx),
            Overlay::Settings => settings::view(s, cx),
            Overlay::EmojiPicker => emoji_picker::view(s, cx),
            Overlay::Menu => menus::view(s, cx),
            Overlay::Switch => chrome::switch_menu(s),
            Overlay::Workspace => chrome::workspace_menu(s),
            Overlay::Account => chrome::account_menu(s),
            Overlay::More => chrome::more_menu(s),
            Overlay::Create => chrome::create_menu(s),
            Overlay::History => chrome::history_menu(s),
            Overlay::Details => details::view(s, cx),
            Overlay::Shortcuts => chrome::shortcuts(s),
            Overlay::Plugin { plugin, modal } => el()
                .key("plugin-modal")
                .children(s.plugins.render_modal::<State>(plugin, &modal.render)),
        }
    }));
    out.extend(s.overlays.toast.as_ref().map(|toast| {
        el().key("toast")
            .role("status")
            .pin(None, None, Some(24.0), Some(24.0))
            .px(14.0)
            .py(10.0)
            .radius(8.0)
            .fill(theme::raised())
            .border(1.0, theme::border())
            .child(text(toast.clone()).font(theme::LABEL).color(theme::text()))
    }));
    out
}
