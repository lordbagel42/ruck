//! Windows over the app, and toasts.

use std::rc::Rc;

use ruck_plugins::Modal;
use ruck_slack::{Id, Ts, otel};
use rune::{Cx, El, Tx, col, el, row, text};

use crate::state::State;
use crate::ui::{self, Look};
use crate::{
    blocks, builder, chrome, composer, details, documents, downloads, emoji_add, emoji_picker,
    header, huddle, lists, menus, messages, profile, settings, switcher, theme, times,
};

/// How many seconds a toast stays.
const TOAST_LASTS: f64 = 5.0;
const MAX_TOASTS: usize = 3;

/// Something to do later, such as a menu item's action.
pub type Run = Rc<dyn Fn(&mut State, &mut Tx)>;

pub enum Overlay {
    Switcher,
    Settings,
    Welcome(usize),
    EmojiPicker,
    Menu,
    /// The workspaces, from the rail.
    Switch,
    /// Invites people to the workspace.
    Invite,
    /// Signs the user in on their phone.
    Mobile,
    /// The files that came to this computer.
    Downloads,
    /// Adds people to a channel.
    AddPeople,
    History,
    /// What this build of Ruck changed.
    News,
    /// Makes or changes a section of the sidebar.
    Section,
    CreateChannel,
    /// Leaves quiet channels.
    Sweep,
    /// Sends a section of the sidebar to somebody.
    ShareSection,
    /// Adds a link to the tabs of a channel.
    ChannelLink,
    /// Adds a workflow to a channel.
    AddWorkflow,
    /// What is known about a workflow.
    Workflow,
    /// A window of the workflow builder.
    Builder(builder::Window),
    Details,
    /// The advanced notification settings of a conversation, and whether the ones for the phone
    /// are open.
    Notifications(Id, bool),
    /// Changes who may do what in a channel.
    ChannelAdmin(crate::channel_admin::Window),
    /// Asks before something happens.
    Confirm(Confirm),
    /// The same with another word on the button that closes it.
    Ask(Confirm, String),
    /// The same with a box that stops the question for good.
    Prompt(Confirm, Never),
    /// Asks before it takes a message out of the pins.
    Unpin(Id, Ts),
    /// A window that an app opened.
    App,
    /// The list of a control in an app's block.
    AppList,
    /// Takes files for a field of an app's window.
    AppFiles,
    /// Finds a shortcut of an app for a message.
    Shortcuts,
    /// Adds a link to the message, or changes one.
    Link,
    /// Picks a colour of the user's theme, beside its field.
    Color(String),
    ThemeImport,
    /// Gives the user's choice for screen readers to other workspaces.
    VerbositySync,
    /// The user's accounts at another service.
    Account(settings::Account),
    /// The first steps in the simplified layout.
    Simple,
    /// Sets the user's own status.
    Status,
    /// Changes the user's own profile.
    Profile,
    /// Asks before it hides a person.
    Hide(Id),
    /// Changes the name of a file before it is sent.
    FileName,
    AddEmoji,
    /// Sends a message on to another conversation.
    Forward,
    /// Records a video clip.
    Film,
    /// Writes a text file.
    Snippet,
    /// Asks for a day and a time.
    Time,
    /// The text of a message that waits for its time.
    Scheduled,
    Calendar,
    /// The menu on a day line.
    Dates(Ts),
    /// Chooses labels, people or channels for a list.
    ListPick,
    /// Shares a canvas or list.
    Share,
    /// Finds a canvas for a tab of a channel.
    CanvasPick,
    /// Asks before a channel gets a canvas as a tab.
    CanvasShare,
    /// The canvases that a new one can start from.
    Templates,
    /// The views, filters and sorts of a list.
    ListMenu,
    /// Makes or changes a field of a list.
    ListField,
    /// Makes a view of a list, or renames one.
    ListView,
    /// What a list is, and who made it.
    ListDetails,
    /// Asks before an old version of a list comes back.
    ListRestore,
    /// Where a new list starts.
    ListTemplates,
    /// A new list from a CSV file.
    ListImport,
    /// Asks for the list that a message goes to.
    ListKeep,
    /// A panel over a button of the huddle's window.
    Huddle(huddle::Panel),
    /// A window of the page with all huddles.
    Huddles(crate::huddles_page::Window),
    /// The filters of the Activity page, or the window for a view of them.
    Activity(crate::activity::Window),
    /// A picture over the whole window.
    Viewer,
    /// The words of a recording.
    Words,
    /// A text file over the window.
    Source,
    /// A window that a plugin opened.
    Plugin {
        plugin: Rc<str>,
        modal: Modal,
    },
}

impl Overlay {
    /// Its name in the log.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Switcher => "switcher",
            Self::Settings => "settings",
            Self::Welcome(_) => "welcome",
            Self::EmojiPicker => "emoji_picker",
            Self::Menu => "menu",
            Self::Switch => "switch",
            Self::Invite => "invite",
            Self::Mobile => "mobile",
            Self::Downloads => "downloads",
            Self::AddPeople => "add_people",
            Self::History => "history",
            Self::News => "news",
            Self::Section => "section",
            Self::CreateChannel => "create_channel",
            Self::Sweep => "sweep",
            Self::ShareSection => "share_section",
            Self::ChannelLink => "channel_link",
            Self::AddWorkflow => "add_workflow",
            Self::Workflow => "workflow",
            Self::Builder(..) => "builder",
            Self::Details => "details",
            Self::Notifications(..) => "notifications",
            Self::ChannelAdmin(..) => "channel_admin",
            Self::Confirm(..) => "confirm",
            Self::Ask(..) => "ask",
            Self::Prompt(..) => "prompt",
            Self::Unpin(..) => "unpin",
            Self::App => "app",
            Self::AppList => "app_list",
            Self::AppFiles => "app_files",
            Self::Shortcuts => "shortcuts",
            Self::Link => "link",
            Self::Color(..) => "color",
            Self::ThemeImport => "theme_import",
            Self::VerbositySync => "verbosity_sync",
            Self::Account(..) => "account",
            Self::Simple => "simple",
            Self::Status => "status",
            Self::Profile => "profile",
            Self::Hide(..) => "hide",
            Self::FileName => "file_name",
            Self::AddEmoji => "add_emoji",
            Self::Forward => "forward",
            Self::Film => "film",
            Self::Snippet => "snippet",
            Self::Time => "time",
            Self::Scheduled => "scheduled",
            Self::Calendar => "calendar",
            Self::Dates(..) => "dates",
            Self::ListPick => "list_pick",
            Self::Share => "share",
            Self::CanvasPick => "canvas_pick",
            Self::CanvasShare => "canvas_share",
            Self::Templates => "templates",
            Self::ListMenu => "list_menu",
            Self::ListField => "list_field",
            Self::ListView => "list_view",
            Self::ListDetails => "list_details",
            Self::ListRestore => "list_restore",
            Self::ListTemplates => "list_templates",
            Self::ListImport => "list_import",
            Self::ListKeep => "list_keep",
            Self::Huddle(..) => "huddle",
            Self::Huddles(..) => "huddles",
            Self::Activity(..) => "activity",
            Self::Viewer => "viewer",
            Self::Words => "words",
            Self::Source => "source",
            Self::Plugin { .. } => "plugin",
        }
    }
}

pub struct Confirm {
    pub title: String,
    pub text: String,
    /// The label of the button that runs it.
    pub ok: String,
    pub danger: bool,
    pub run: Run,
}

/// The box in a question that never wants to be asked again: the setting that it changes.
#[derive(Clone, Copy)]
pub struct Never {
    pub label: &'static str,
    /// The word on the button that closes the question.
    pub cancel: &'static str,
    pub pref: &'static str,
    pub value: &'static str,
}

struct Toast {
    id: u64,
    text: String,
    /// Says that there is no connection, in bold words before the text.
    offline: bool,
    /// A button that does more, such as take it back.
    button: Option<(&'static str, Run)>,
    until: f64,
}

#[derive(Default)]
pub struct Ui {
    /// The windows that stay open under the current one, such as a dialog under its menu.
    below: Vec<Overlay>,
    toasts: Vec<Toast>,
    count: u64,
    /// Whether the box of [`Never`] is on.
    never: bool,
    /// Whether they show in the huddle's window, not in the main one. They follow the user.
    in_huddle: bool,
}

pub fn toast(s: &mut State, text: String, tx: &mut Tx) {
    toast_with(s, text, None, tx);
}

/// Says that there is no connection, and what that means here.
pub fn offline_toast(s: &mut State, text: String, tx: &mut Tx) {
    toast_with(s, text, None, tx);
    if let Some(toast) = s.overlays.toasts.last_mut() {
        toast.offline = true;
    }
}

/// Shows news with a button.
pub fn toast_with(s: &mut State, text: String, button: Option<(&'static str, Run)>, tx: &mut Tx) {
    otel::event("toast", |span| {
        span.set("text", &text);
    });
    let ui = &mut s.overlays;
    // The same news twice is one toast that stays longer.
    ui.toasts.retain(|toast| toast.text != text);
    if ui.toasts.len() >= MAX_TOASTS {
        ui.toasts.remove(0);
    }
    ui.count += 1;
    let until = tx.clock() + TOAST_LASTS;
    ui.toasts.push(Toast {
        id: ui.count,
        text,
        offline: false,
        button,
        until,
    });
    tx.wake_at(until);
}

/// What the toasts say.
#[cfg(test)]
pub fn news(s: &State) -> String {
    let toasts = s.overlays.toasts.iter();
    toasts
        .map(|toast| &*toast.text)
        .collect::<Vec<_>>()
        .join("\n")
}

/// Removes old toasts, and opens the card over a name. Returns whether anything changed.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    if s.overlay.is_none() {
        s.overlays.below.clear();
    }
    if !is_open(s, |overlay| matches!(overlay, Overlay::Viewer)) {
        messages::viewer::let_go(s, tx);
    }
    crate::sidebar::tick(s, now, tx);
    let card = profile::tick(s, now)
        | profile::app_tick(s)
        | profile::said::tick(s, now, tx)
        | crate::peek::tick(s, now)
        | crate::focus::tick(s, now, tx)
        | crate::messages::glance::tick(s, now);
    let toasts = &mut s.overlays.toasts;
    let before = toasts.len();
    toasts.retain(|toast| toast.until > now);
    if let Some(next) = toasts.iter().map(|toast| toast.until).reduce(f64::min) {
        tx.wake_at(next);
    }
    card || toasts.len() != before
}

pub fn confirm(s: &mut State, confirm: Confirm) {
    push(s, Overlay::Confirm(confirm));
}

/// Opens a window over the one that is open. [`close`] goes back to it.
pub fn push(s: &mut State, overlay: Overlay) {
    s.overlays.never = false;
    match s.overlay.replace(overlay) {
        // A menu never stays under what it opens.
        None | Some(Overlay::Menu) => {}
        Some(below) => s.overlays.below.push(below),
    }
}

/// Whether something lies over the messages. The viewer has messages of its own.
pub fn covers_messages(s: &State) -> bool {
    !matches!(s.overlay, None | Some(Overlay::Viewer))
}

/// Whether one of the open windows fits.
pub fn is_open(s: &State, fits: impl Fn(&Overlay) -> bool) -> bool {
    s.overlay.iter().chain(&s.overlays.below).any(fits)
}

/// Closes the window on top.
pub fn close(s: &mut State, tx: &mut Tx) {
    tx.instant();
    s.overlay = s.overlays.below.pop();
}

/// Whether the user is in the huddle's window.
pub fn in_huddle(s: &State) -> bool {
    s.overlays.in_huddle
}

/// The user went to the huddle's window or to the main one.
pub fn moved(s: &mut State, in_huddle: bool) {
    if s.overlays.in_huddle == in_huddle {
        return;
    }
    s.overlays.in_huddle = in_huddle;
    if in_huddle {
        s.enter_card(false);
    }
    // These hang on a button of the window that the user left.
    let hangs = |overlay: &Overlay| {
        matches!(
            overlay,
            Overlay::Menu | Overlay::EmojiPicker | Overlay::Switch | Overlay::History
        ) || matches!(
            overlay,
            Overlay::Huddle(_) | Overlay::ListPick | Overlay::ListMenu
        )
    };
    if s.overlay.as_ref().is_some_and(hangs) {
        s.overlay = s.overlays.below.pop();
    }
}

/// The place over all windows for lists that belong to a field in a dialog.
pub const POPUPS: &str = "popups";

pub fn view(s: &State, cx: &mut Cx<State>) -> Vec<El> {
    if s.overlays.in_huddle != huddle::is_window(s, cx) {
        return Vec::new();
    }
    let mut out = Vec::new();
    // A box can show in two windows. The user writes in one of them.
    let mut suggestions = match s.windows.is_empty() || s.window_focused {
        true => composer::suggestions(s, cx),
        false => None,
    };
    // They lie over a dialog only where the user writes in one.
    if !composer::has_note(s) && messages::viewer::thread(s).is_none() {
        out.extend(suggestions.take());
    }
    out.extend(crate::peek::view(s));
    out.extend(crate::focus::card(s));
    out.extend(profile::card_view(s, cx));
    out.extend(crate::messages::glance::view(s));
    if let Some(top) = &s.overlay {
        let below = s.overlays.below.iter().chain([top]);
        out.extend(below.map(|overlay| window(s, overlay, cx)));
        out.push(
            el().key(POPUPS)
                .pin(None, None, None, None)
                .size(0.0, 0.0)
                .overlay_target(POPUPS),
        );
        out.extend(suggestions);
    }
    let cards = match s.overlays.in_huddle {
        true => Vec::new(),
        false => downloads::cards(s),
    };
    if !s.overlays.toasts.is_empty() || !cards.is_empty() {
        out.push(toasts(s, cards));
    }
    out
}

fn window(s: &State, overlay: &Overlay, cx: &mut Cx<State>) -> El {
    match overlay {
        Overlay::Switcher => switcher::view(s, cx),
        Overlay::Settings => settings::view(s, cx),
        Overlay::Welcome(step) => settings::welcome::view(s, *step),
        Overlay::EmojiPicker => emoji_picker::view(s, cx),
        Overlay::Menu => menus::view(s, cx),
        Overlay::Switch => chrome::switch_menu(s),
        Overlay::Invite => crate::invite::view(s),
        Overlay::Mobile => crate::mobile::view(s),
        Overlay::Downloads => crate::downloads::view(s),
        Overlay::AddPeople => crate::invite::people_view(s),
        Overlay::History => chrome::history_menu(s),
        Overlay::News => crate::whats_new::view(s),
        Overlay::Details => details::view(s, cx),
        Overlay::ChannelAdmin(window) => crate::channel_admin::view(s, *window),
        Overlay::Notifications(id, phone) => header::notify_view(s, id, *phone),
        Overlay::Section => crate::sections::edit_view(s),
        Overlay::ChannelLink => crate::channel_tabs::link_view(s),
        Overlay::AddWorkflow => crate::workflows::add_view(s),
        Overlay::Workflow => crate::workflows::details_view(s),
        Overlay::Builder(window) => builder::window(s, *window, cx),
        Overlay::Sweep => crate::sweep::view(s),
        Overlay::ShareSection => crate::section_share::view(s),
        Overlay::CreateChannel => crate::create::view(s),
        Overlay::Confirm(confirm) => confirm_view(s, confirm, "Cancel", None),
        Overlay::Ask(confirm, cancel) => confirm_view(s, confirm, cancel, None),
        Overlay::Prompt(confirm, never) => confirm_view(s, confirm, never.cancel, Some(never)),
        Overlay::Unpin(channel, ts) => menus::unpin_view(s, channel, *ts),
        Overlay::App => blocks::window(s, cx),
        Overlay::AppList => blocks::list_view(s, cx),
        Overlay::Link => composer::link::view(s, cx),
        Overlay::Color(anchor) => settings::color_view(s, anchor),
        Overlay::ThemeImport => settings::import_view(s),
        Overlay::Account(window) => settings::account_view(s, window),
        Overlay::VerbositySync => settings::sync_view(s),
        Overlay::Simple => crate::simple::tour(s),
        Overlay::Status => profile::status_view(s, cx),
        Overlay::Profile => profile::edit_view(s, cx),
        Overlay::Hide(user) => profile::hide_view(s, user),
        Overlay::AppFiles => blocks::files_view(s),
        Overlay::Shortcuts => blocks::shortcuts::view(s),
        Overlay::FileName => composer::rename_view(s),
        Overlay::AddEmoji => emoji_add::view(s),
        Overlay::Forward => composer::forward::view(s, cx),
        Overlay::Film => composer::film::view(s, cx),
        Overlay::Snippet => composer::snippet::view(s, cx),
        Overlay::Time => times::view(s, cx),
        Overlay::Scheduled => crate::drafts::edit_view(s),
        Overlay::Calendar => times::calendar_view(s, cx),
        Overlay::Dates(ts) => messages::dates::view(s, *ts),
        Overlay::ListPick => lists::pick_view(s, cx),
        Overlay::Share => documents::share::view(s),
        Overlay::CanvasPick => documents::existing::view(s),
        Overlay::CanvasShare => documents::existing::share_view(s),
        Overlay::Templates => documents::templates::view(s, cx),
        Overlay::ListMenu => lists::menu_view(s, cx),
        Overlay::ListField => lists::field_view(s, cx),
        Overlay::ListView => lists::form_view(s, cx),
        Overlay::ListDetails => lists::details_view(s),
        Overlay::ListRestore => lists::history::restore_view(s),
        Overlay::ListTemplates => lists::templates::view(s),
        Overlay::ListImport => lists::import::view(s),
        Overlay::ListKeep => lists::keep::view(s),
        Overlay::Huddle(panel) => huddle::panel_view(s, *panel, cx),
        Overlay::Huddles(window) => crate::huddles_page::window(s, window),
        Overlay::Activity(window) => crate::activity::window(s, *window),
        Overlay::Viewer => messages::viewer::view(s, cx),
        Overlay::Words => messages::media::words(s),
        Overlay::Source => messages::source::view(s),
        Overlay::Plugin { plugin, modal } => plugin_view(s, plugin, modal),
    }
}

/// Slack's words for a missing connection, with what the user can do.
pub fn offline_words(rest: &str) -> El {
    let start = "No connection.";
    let bold = rune::Span::new(0, start.len()).weight(700.0);
    rune::rich(format!("{start} {rest}"), vec![bold])
}

fn toasts(s: &State, cards: Vec<El>) -> El {
    let toasts = col().key("toasts").gap(8.0);
    // The toolbar of a huddle stays free, because its window is small.
    let toasts = if s.overlays.in_huddle {
        let low = huddle::TOOLBAR + 12.0;
        toasts.pin(Some(12.0), None, None, Some(low)).items_start()
    } else {
        toasts.pin(None, None, Some(24.0), Some(24.0)).items_end()
    };
    toasts
        .children(cards)
        .children(s.overlays.toasts.iter().map(|toast| {
            let id = toast.id;
            let button = toast.button.clone().map(|(label, run)| {
                ui::small_button("toast-button", label, Look::Plain).on_press(
                    move |s: &mut State, tx: &mut Tx| {
                        s.overlays.toasts.retain(|toast| toast.id != id);
                        run(s, tx);
                    },
                )
            });
            ui::surface(row())
                .key(format!("toast-{id}"))
                .role("status")
                .max_w(380.0)
                .pl(14.0)
                .pr(6.0)
                .py(6.0)
                .gap(8.0)
                .center_y()
                .children(toast.offline.then(|| {
                    let icon = crate::icons::Icon::Offline;
                    icon.el(20.0, theme::text())
                }))
                .child(
                    if toast.offline {
                        offline_words(&toast.text)
                    } else {
                        text(toast.text.clone())
                    }
                    .font(theme::LABEL)
                    .color(theme::text())
                    .shrink()
                    .wrap(),
                )
                .children(button)
                .child(
                    ui::icon_button("toast-close", "Dismiss", crate::icons::Icon::Close).on_press(
                        move |s: &mut State, _: &mut Tx| {
                            s.overlays.toasts.retain(|toast| toast.id != id);
                        },
                    ),
                )
        }))
}

fn confirm_view(s: &State, confirm: &Confirm, cancel: &str, never: Option<&Never>) -> El {
    let run = confirm.run.clone();
    let look = if confirm.danger {
        Look::Danger
    } else {
        Look::Primary
    };
    let never = never.copied();
    let stop = never.map(|never| {
        settings::option("never", never.label, "", s.overlays.never, false)
            .on_press(|s: &mut State| s.overlays.never = !s.overlays.never)
    });
    let body = (!confirm.text.is_empty()).then(|| {
        text(confirm.text.clone())
            .font(theme::BODY)
            .color(theme::text())
            .w_full()
            .wrap()
    });
    ui::modal(
        "confirm",
        &confirm.title,
        480.0,
        body.into_iter().chain(stop).collect(),
        vec![
            ui::button("confirm-cancel", cancel, Look::Plain).on_press(close),
            ui::button("confirm-ok", &confirm.ok, look)
                .autofocus()
                .default_button()
                .on_press(move |s: &mut State, tx: &mut Tx| {
                    close(s, tx);
                    if let Some(never) = never.filter(|_| s.overlays.never) {
                        settings::set(s, never.pref, never.value);
                    }
                    run(s, tx);
                }),
        ],
        close,
    )
}

fn plugin_view(s: &State, plugin: &Rc<str>, modal: &Modal) -> El {
    let buttons = match &modal.submit {
        None => Vec::new(),
        Some(label) => {
            let look = if modal.danger {
                Look::Danger
            } else {
                Look::Primary
            };
            vec![
                ui::button("plugin-cancel", "Cancel", Look::Plain).on_press(close),
                ui::button("plugin-submit", label, look)
                    .default_button()
                    .on_press(submit),
            ]
        }
    };
    ui::modal(
        "plugin-modal",
        &modal.title,
        520.0,
        vec![
            el().w_full()
                .children(s.plugins.render_modal::<State>(plugin, &modal.render)),
        ],
        buttons,
        close,
    )
}

/// Gives the plugin what its fields hold. The `taut` module closes the window, unless the plugin
/// wants to keep it open.
fn submit(s: &mut State, tx: &mut Tx) {
    let Some(Overlay::Plugin { plugin, modal }) = &s.overlay else {
        return;
    };
    match (plugin.clone(), modal.on_submit.clone()) {
        (plugin, Some(submit)) => s.plugins.submit(&plugin, &submit, tx),
        (_, None) => close(s, tx),
    }
}
