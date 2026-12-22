//! The page that finds people, channels and user groups.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use rune::{Align, Cursor, Cx, El, ScrollSpec, Side, SurfaceFit, TextEdit, Tx, col, el, row, text};
use serde_json::Value;
use taut_slack::Id;
use taut_slack::engine::{Cmd, Event};
use taut_slack::model::{ChannelKind, User, Usergroup};
use taut_slack::store::{Load, natural};

use crate::icons::Icon;
use crate::menus::{self, Item};
use crate::state::{Page, State};
use crate::ui::Look;
use crate::{cards, chrome, connect, sidebar, theme, ui};

pub const ROW: f32 = 74.0;
/// The narrowest picture of a person, and the text under it.
const CARD: f32 = 170.0;
const CARD_TEXT: f32 = 62.0;
const GAP: f32 = 16.0;

#[derive(Default)]
pub struct Ui {
    tab: Tab,
    edit: TextEdit,
    show: Show,
    kind: Kind,
    sort: Sort,
    load: Load,
    cache: RefCell<Cache>,
    who: Who,
    people: RefCell<People>,
    everyone: Everyone,
    group: Option<Group>,
    pub connect: connect::Ui,
}

impl Ui {
    /// The field, where it looks for people whom only Slack knows.
    pub fn typed(&self) -> &TextEdit {
        &self.edit
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Tab {
    People,
    #[default]
    Channels,
    Groups,
    External,
    Invitations,
}

/// The people of the workspace as Slack lists them, page by page.
#[derive(Default)]
struct Everyone {
    load: cards::Load,
    /// Where the next page starts, and the last name of this one. People after it stay out of
    /// the list, because others belong between them.
    next: Option<(String, String)>,
    /// Whether the end of the list shows.
    more: Cell<bool>,
}

/// One user group and the people in it.
struct Group {
    id: Id,
    load: cards::Load,
    people: Vec<Id>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Show {
    #[default]
    All,
    Mine,
    Others,
}

impl Show {
    const ALL: [Self; 3] = [Self::All, Self::Mine, Self::Others];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All channels",
            Self::Mine => "My channels",
            Self::Others => "Other channels",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Kind {
    #[default]
    Any,
    Public,
    Private,
    Archived,
}

impl Kind {
    const ALL: [Self; 4] = [Self::Any, Self::Public, Self::Private, Self::Archived];

    fn label(self) -> &'static str {
        match self {
            Self::Any => "Any channel type",
            Self::Public => "Public",
            Self::Private => "Private",
            Self::Archived => "Archived",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Sort {
    #[default]
    Name,
    Back,
    Members,
    Least,
    Newest,
    Oldest,
}

impl Sort {
    const ALL: [Self; 6] = [
        Self::Name,
        Self::Back,
        Self::Newest,
        Self::Oldest,
        Self::Members,
        Self::Least,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Name => "A to Z",
            Self::Back => "Z to A",
            Self::Members => "Most members",
            Self::Least => "Fewest members",
            Self::Newest => "Newest channel",
            Self::Oldest => "Oldest channel",
        }
    }
}

#[cfg(test)]
impl State {
    /// How many people the page shows, and whether Slack has no more.
    pub fn people_shown(&self) -> (usize, bool) {
        let ui = &self.directory.everyone;
        let done = ui.load == cards::Load::Done && ui.next.is_none();
        (people(self).0.len(), done)
    }
}

/// Which people a list shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Who {
    #[default]
    Everyone,
    Members,
    Guests,
    Apps,
}

impl Who {
    pub const ALL: [Self; 4] = [Self::Everyone, Self::Members, Self::Guests, Self::Apps];

    pub fn label(self) -> &'static str {
        match self {
            Self::Everyone => "Everyone",
            Self::Members => "Members",
            Self::Guests => "Guests",
            Self::Apps => "Apps",
        }
    }

    pub fn holds(self, user: &User) -> bool {
        match self {
            Self::Everyone => true,
            Self::Members => !user.is_bot && !user.is_guest,
            Self::Guests => user.is_guest,
            Self::Apps => user.is_bot,
        }
    }
}

#[derive(Default)]
struct Cache {
    key: Option<(u64, String, Show, Kind, Sort)>,
    list: Rc<[Id]>,
    version: u64,
}

#[derive(Default)]
struct People {
    key: Option<(u64, String, Who, bool, Option<String>)>,
    list: Rc<[Id]>,
    version: u64,
}

pub fn open(s: &mut State, tx: &mut Tx) {
    pick(s, Tab::Channels, tx);
}

pub fn open_people(s: &mut State, tx: &mut Tx) {
    pick(s, Tab::People, tx);
}

pub fn open_groups(s: &mut State, tx: &mut Tx) {
    pick(s, Tab::Groups, tx);
}

pub fn open_external(s: &mut State, tx: &mut Tx) {
    pick(s, Tab::External, tx);
}

pub fn open_invitations(s: &mut State, tx: &mut Tx) {
    pick(s, Tab::Invitations, tx);
}

/// Searches the open tab for `words`.
pub fn type_in(s: &mut State, words: &str) {
    s.directory.edit = TextEdit::default();
    s.directory.edit.insert(words);
}

/// Shows the people of one user group.
pub fn show_group(s: &mut State, id: &Id, tx: &mut Tx) {
    pick(s, Tab::Groups, tx);
    open_group(s, id);
}

fn pick(s: &mut State, tab: Tab, tx: &mut Tx) {
    if s.directory.tab != tab {
        s.directory.edit = TextEdit::default();
        s.directory.sort = Sort::Name;
    }
    s.directory.tab = tab;
    s.directory.group = None;
    match tab {
        Tab::Channels => {
            if s.directory.load != Load::Ready {
                s.directory.load = Load::Loading;
            }
            s.send(Cmd::AllChannels);
        }
        Tab::External => connect::load_orgs(s),
        Tab::Invitations => connect::load_invites(s),
        Tab::People if s.directory.everyone.load != cards::Load::Done => ask_everyone(s),
        Tab::People | Tab::Groups => {}
    }
    if s.page != Page::Browse {
        s.go(Page::Browse, tx);
    }
    tx.focus_when_shown("directory-field", false);
}

/// Asks for the first people of the workspace, or for those after them.
fn ask_everyone(s: &mut State) {
    let full = s.store().prefs.full_names;
    let ui = &mut s.directory.everyone;
    if ui.load == cards::Load::Now {
        return;
    }
    ui.load = cards::Load::Now;
    ui.more.set(false);
    let index = if full {
        "users_by_realname"
    } else {
        "users_by_display_name"
    };
    let mut params = vec![
        ("count", "100".to_owned()),
        ("filter", "everyone".to_owned()),
        ("index", index.to_owned()),
    ];
    if let Some((marker, _)) = &ui.next {
        // As JSON, because a marker can look like a number.
        params.push(("marker", Value::from(marker.as_str()).to_string()));
    }
    s.ask("users/list", params, |s, result, _| {
        let found = match result {
            Ok(found) => found,
            Err(error) => return s.directory.everyone.load = cards::Load::Failed(error),
        };
        let users = found["results"].as_array().into_iter().flatten();
        let users: Vec<User> = users.filter_map(User::from_json).collect();
        let last = users.last().map(|user| user.name().to_lowercase());
        let marker = found["next_marker"].as_str().filter(|to| !to.is_empty());
        s.directory.everyone.next = marker.map(str::to_owned).zip(last);
        s.directory.everyone.load = cards::Load::Done;
        s.store_mut().apply(Event::Users(users), Instant::now());
    });
}

/// The user reached the end of the list. A view cannot ask Slack, so [`tick`] does it.
fn want_more(s: &State) {
    let ui = &s.directory.everyone;
    let has_more = ui.next.is_some() && ui.load == cards::Load::Done;
    if has_more
        && !ui.more.replace(true)
        && let Some(waker) = &s.waker
    {
        waker();
    }
}

pub fn tick(s: &mut State) {
    if s.directory.everyone.more.take() {
        ask_everyone(s);
    }
}

pub fn landed(s: &mut State, event: &Event) {
    if let Event::AllChannels(result) = event {
        s.directory.load = match result {
            Ok(()) => Load::Ready,
            Err(error) => Load::Failed(error.clone()),
        };
    }
}

fn channels(s: &State) -> (Rc<[Id]>, u64) {
    let ui = &s.directory;
    let store = s.store();
    let query = ui.edit.text.trim().trim_start_matches('#').to_lowercase();
    let key = Some((
        store.channels_version(),
        query.clone(),
        ui.show,
        ui.kind,
        ui.sort,
    ));
    let mut cache = ui.cache.borrow_mut();
    if cache.key != key {
        let mut found: Vec<_> = store
            .channels()
            .filter(|channel| !channel.is_dm())
            .filter(|channel| channel.is_archived == (ui.kind == Kind::Archived))
            .filter(|channel| channel.is_member || channel.kind == ChannelKind::Public)
            .filter(|channel| match ui.kind {
                Kind::Any | Kind::Archived => true,
                Kind::Public => channel.kind == ChannelKind::Public,
                Kind::Private => channel.kind == ChannelKind::Private,
            })
            .filter(|channel| match ui.show {
                Show::All => true,
                Show::Mine => channel.is_member,
                Show::Others => !channel.is_member,
            })
            .filter(|channel| {
                query.is_empty()
                    || channel.name.contains(&query)
                    || channel.purpose.to_lowercase().contains(&query)
            })
            .collect();
        found.sort_by(|a, b| {
            let starts = |name: &str| !query.is_empty() && !name.starts_with(&query);
            let by = match ui.sort {
                Sort::Name => starts(&a.name).cmp(&starts(&b.name)),
                Sort::Back => natural(&b.name, &a.name),
                Sort::Members => b.members.cmp(&a.members),
                Sort::Least => a.members.cmp(&b.members),
                Sort::Newest => b.created.cmp(&a.created),
                Sort::Oldest => a.created.cmp(&b.created),
            };
            by.then_with(|| natural(&a.name, &b.name))
        });
        cache.list = found
            .into_iter()
            .map(|channel| channel.id.clone())
            .collect();
        cache.key = key;
        cache.version += 1;
    }
    (cache.list.clone(), cache.version)
}

fn people(s: &State) -> (Rc<[Id]>, u64) {
    let ui = &s.directory;
    let store = s.store();
    let query = ui.edit.text.trim().trim_start_matches('@').to_lowercase();
    let back = ui.sort == Sort::Back;
    let next = ui.everyone.next.as_ref();
    let failed = matches!(ui.everyone.load, cards::Load::Failed(_));
    let last = next.filter(|_| query.is_empty() && !back && !failed);
    let last = last.map(|(_, name)| name.clone());
    let key = Some((
        store.names_version,
        query.clone(),
        ui.who,
        back,
        last.clone(),
    ));
    let mut cache = ui.people.borrow_mut();
    if cache.key != key {
        let mut found: Vec<(bool, String, Id)> = store
            .users()
            .filter(|user| !user.deleted && ui.who.holds(user))
            .filter_map(|user| {
                let names = [
                    user.name(),
                    &user.real_name,
                    &user.handle,
                    &user.title,
                    &user.email,
                ];
                let mut names = names.iter().map(|name| name.to_lowercase());
                let first = names.next()?;
                let starts = first.starts_with(&query);
                let fits = starts || first.contains(&query) || names.any(|n| n.contains(&query));
                let known = last.as_ref().is_none_or(|last| first <= *last);
                (fits && known).then(|| (!starts, first, user.id.clone()))
            })
            .collect();
        found.sort();
        if back {
            found.reverse();
        }
        cache.list = found.into_iter().map(|(_, _, id)| id).collect();
        cache.key = key;
        cache.version += 1;
    }
    (cache.list.clone(), cache.version)
}

/// A small button that opens a menu with choices.
fn choices<T: Copy + PartialEq + 'static>(
    key: &'static str,
    all: &'static [T],
    label: fn(T) -> &'static str,
    now: T,
    side: Align,
    set: fn(&mut State, T),
) -> El {
    ui::drop_pill(key, label(now)).on_press(move |s: &mut State, tx: &mut Tx| {
        let rows = all.iter().map(|&choice| {
            Item::plain(label(choice), move |s, _| set(s, choice))
                .checked(choice == now)
                .into()
        });
        menus::show(s, rows.collect(), [0.0; 2], tx);
        menus::beside(s, key, Side::Bottom, side);
    })
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let ui = &s.directory;
    let tab = |key: &'static str, label: &str, icon: Icon, tab: Tab| {
        ui::page_tab(key, label, icon, ui.tab == tab)
            .on_press(move |s: &mut State, tx: &mut Tx| pick(s, tab, tx))
    };
    let tabs = row()
        .role("tablist")
        .w_full()
        .h(37.0)
        .px(16.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(tab("find-people", "People", Icon::Person, Tab::People))
        .child(tab("find-channels", "Channels", Icon::Hash, Tab::Channels))
        .child(tab("find-groups", "User groups", Icon::People, Tab::Groups))
        .child(tab(
            "find-external",
            "External",
            Icon::Building,
            Tab::External,
        ))
        .child(tab(
            "find-invitations",
            "Invitations",
            Icon::Mail,
            Tab::Invitations,
        ));
    let page = col()
        .key("directory")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(ui::page_title("Directories"))
        .child(tabs);
    if let Some(group) = &ui.group {
        return page.child(group_page(s, group));
    }
    let body = col().w_full().grow(1.0).min_h(0.0).px(16.0).pt(15.0);
    if ui.tab == Tab::Invitations {
        return page.child(connect::invitations(s, body));
    }
    let hint = match ui.tab {
        Tab::People => "Search for people",
        Tab::Channels => "Search for channels",
        Tab::Groups => "Search for user groups",
        Tab::External | Tab::Invitations => {
            "Search for people by their name, company, or email address"
        }
    };
    let field = ui::search_field(&ui.edit, "directory-field", hint, |s| &mut s.directory.edit);
    let body = body.child(field);
    page.child(match ui.tab {
        Tab::People => people_page(s, body, cx),
        Tab::Channels => channel_page(s, body),
        Tab::Groups => group_list(s, body),
        Tab::External | Tab::Invitations => connect::external(s, body),
    })
}

fn tools(left: Vec<El>, right: Option<El>) -> El {
    row()
        .w_full()
        .py(14.0)
        .gap(8.0)
        .center_y()
        .children(left)
        .child(rune::spacer())
        .children(right)
}

fn channel_page(s: &State, body: El) -> El {
    let ui = &s.directory;
    let (list, version) = channels(s);
    let body = body.child(tools(
        vec![
            choices(
                "directory-show",
                &Show::ALL,
                Show::label,
                ui.show,
                Align::Start,
                |s, show| s.directory.show = show,
            ),
            choices(
                "directory-kind",
                &Kind::ALL,
                Kind::label,
                ui.kind,
                Align::Start,
                |s, kind| s.directory.kind = kind,
            ),
        ],
        Some(choices(
            "directory-sort",
            &Sort::ALL,
            Sort::label,
            ui.sort,
            Align::End,
            |s, sort| s.directory.sort = sort,
        )),
    ));
    if let (Load::Failed(error), true) = (&ui.load, list.is_empty()) {
        return body.child(
            ui::notice(
                Icon::Offline,
                "The channels did not load",
                &error.to_string(),
            )
            .child(
                ui::button("retry", "Try again", Look::Plain)
                    .mt(12.0)
                    .on_press(open),
            ),
        );
    }
    if list.is_empty() && ui.load == Load::Loading {
        return body.child(ui::loading("Loading channels"));
    }
    if list.is_empty() {
        return body.child(ui::notice(
            Icon::Hash,
            "No channels match",
            "Check the spelling, or look at all channels.",
        ));
    }
    let count = list.len();
    let (keys, rows) = (list.clone(), list);
    body.child(
        scroll("directory-list").child(
            col()
                .key("directory-rows")
                .role("list")
                .w_full()
                .mb(16.0)
                .radius(8.0)
                .border(1.0, theme::border())
                .growth(Default::default())
                .virtual_rows(
                    count,
                    ROW,
                    move |_: &State, at| keys[at].to_string().into(),
                    move |s: &State, at| channel(s, &rows[at], at == 0),
                )
                .virtual_row_heights(|_: &State, _| ROW)
                .virtual_rows_version(version)
                .virtual_row_heights_version(version),
        ),
    )
}

fn scroll(key: &'static str) -> El {
    col()
        .key(key)
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
}

/// A line with a channel's name and facts. The first has no line over it.
pub fn channel(s: &State, id: &Id, first: bool) -> El {
    let Some(channel) = s.store().channel(id).cloned() else {
        return el().h(ROW);
    };
    let name = s.channel_name(id).to_string();
    let mut facts = Vec::new();
    if let Some(count) = channel.members {
        facts.push(ui::count(count as usize, "member"));
    }
    if !channel.purpose.is_empty() {
        facts.push(channel.purpose.replace('\n', " "));
    } else if !channel.topic.is_empty() {
        facts.push(channel.topic.replace('\n', " "));
    }
    let (open, act) = (id.clone(), id.clone());
    let mark = if channel.kind == ChannelKind::Private {
        Icon::Lock
    } else {
        Icon::Hash
    };
    let action = if channel.is_archived {
        None
    } else if channel.is_member {
        Some(
            ui::button("act", "Leave", Look::Plain)
                .on_press(move |s: &mut State| s.send(Cmd::Leave(act.clone()))),
        )
    } else {
        Some(
            ui::button("act", "Join", Look::Primary)
                .on_press(move |s: &mut State| crate::sections::join(s, &act)),
        )
    };
    row()
        .role("listitem")
        .label(name.clone())
        .hover_group()
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w_full()
        .h(ROW)
        .px(16.0)
        .gap(12.0)
        .center_y()
        .border_sides(
            [if first { 0.0 } else { 1.0 }, 0.0, 0.0, 0.0],
            theme::border(),
        )
        .hover_fill(theme::raised())
        .on_press(move |s: &mut State, tx: &mut Tx| s.open_channel(&open, tx))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .gap(4.0)
                .child(
                    row()
                        .gap(4.0)
                        .center_y()
                        .child(mark.el(16.0, theme::text()))
                        .child(
                            text(name)
                                .font(theme::BODY_BOLD)
                                .color(theme::text())
                                .shrink()
                                .truncate(),
                        ),
                )
                .child(
                    row()
                        .gap(6.0)
                        .center_y()
                        .children(channel.is_member.then(|| {
                            row()
                                .gap(3.0)
                                .center_y()
                                .child(Icon::Check.el(14.0, theme::active()))
                                .child(text("Joined ·").font(theme::LABEL).color(theme::active()))
                        }))
                        .child(
                            text(facts.join(" · "))
                                .font(theme::LABEL)
                                .color(theme::muted())
                                .shrink()
                                .truncate(),
                        ),
                ),
        )
        .children(action.map(|action| action.group_opacity(0.0, 1.0)))
}

// ---- people ----

fn people_page(s: &State, body: El, cx: &Cx<State>) -> El {
    let ui = &s.directory;
    let (list, version) = people(s);
    let body = body.child(tools(
        vec![choices(
            "directory-who",
            &Who::ALL,
            Who::label,
            ui.who,
            Align::Start,
            |s, who| s.directory.who = who,
        )],
        Some(choices(
            "directory-sort",
            &[Sort::Name, Sort::Back],
            Sort::label,
            ui.sort,
            Align::End,
            |s, sort| s.directory.sort = sort,
        )),
    ));
    if ui.everyone.next.is_none() && ui.edit.text.trim().is_empty() {
        match &ui.everyone.load {
            cards::Load::Failed(error) => {
                return body.child(
                    ui::notice(Icon::Offline, "The people did not load", error).child(
                        ui::button("retry", "Try again", Look::Plain)
                            .mt(12.0)
                            .on_press(|s: &mut State, _: &mut Tx| ask_everyone(s)),
                    ),
                );
            }
            cards::Load::Never | cards::Load::Now => {
                return body.child(ui::loading("Loading people"));
            }
            cards::Load::Done => {}
        }
    }
    if list.is_empty() {
        return body.child(ui::notice(
            Icon::People,
            "Nobody matches",
            "Check the spelling, or try a job title.",
        ));
    }
    let left = if sidebar::is_docked(s) {
        sidebar::width(s)
    } else {
        0.0
    };
    let pane = if s.pane.is_some() {
        s.prefs.pane_width
    } else {
        0.0
    };
    let room = (cx.window_width() - chrome::RAIL - 6.0 - left - pane - 32.0).max(CARD);
    let across = ((room + GAP) / (CARD + GAP)).floor().max(1.0);
    let wide = ((room + GAP) / across - GAP).floor();
    let across = across as usize;
    let high = wide + CARD_TEXT + GAP;
    let count = list.len().div_ceil(across);
    let (keys, rows) = (list.clone(), list);
    body.child(
        scroll("people-list").child(
            col()
                .key("people-rows")
                .role("list")
                .w_full()
                .growth(Default::default())
                .virtual_rows(
                    count,
                    high,
                    move |_: &State, at| keys[at * across].to_string().into(),
                    move |s: &State, at| {
                        if at + 2 >= count {
                            want_more(s);
                        }
                        let people = rows[at * across..].iter().take(across);
                        row()
                            .w_full()
                            .h(high)
                            .gap(GAP)
                            .children(people.map(|id| card(s, id, wide)))
                    },
                )
                .virtual_row_heights(move |_: &State, _| high)
                .virtual_rows_version((version, across))
                .virtual_row_heights_version((version, across, high as u32)),
        ),
    )
}

fn card(s: &State, id: &Id, wide: f32) -> El {
    let user = s.store().user(id).cloned();
    let (url, title) = user.map_or_else(Default::default, |user| {
        (
            user.avatar_large.clone().or_else(|| user.avatar.clone()),
            user.title.clone(),
        )
    });
    let name = s.user_name(id).to_string();
    let photo = el().w_full().h(wide - 2.0).fill(theme::raised());
    let photo = match url.and_then(|url| s.pictures.get(&url)) {
        Some(image) => photo.pixels_fit(image.pixels(), SurfaceFit::Fill),
        None => photo,
    };
    let open = id.clone();
    col()
        .key(format!("person-{id}"))
        .role("listitem")
        .label(name.clone())
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w(wide)
        .h(wide + CARD_TEXT)
        .radius(8.0)
        .clip_rounded(8.0)
        .border(1.0, theme::border())
        .hover_fill(theme::raised())
        .on_press(move |s: &mut State, tx: &mut Tx| s.open_profile(&open, tx))
        .child(photo)
        .child(
            col()
                .w_full()
                .px(12.0)
                .pt(8.0)
                .child(
                    row()
                        .w_full()
                        .gap(6.0)
                        .center_y()
                        .child(
                            text(name)
                                .font(theme::BODY_BOLD)
                                .color(theme::text())
                                .shrink()
                                .truncate(),
                        )
                        .child(ui::presence_dot(s.store().is_active(id), 9.0)),
                )
                .child(
                    text(title)
                        .font(theme::LABEL)
                        .color(theme::muted())
                        .w_full()
                        .truncate(),
                ),
        )
}

// ---- user groups ----

fn group_list(s: &State, body: El) -> El {
    let query = s.directory.edit.text.trim().trim_start_matches('@');
    let query = query.to_lowercase();
    let mut groups: Vec<Usergroup> = {
        let store = s.store();
        let fits = |group: &&Usergroup| {
            group.name.to_lowercase().contains(&query) || group.handle.contains(&query)
        };
        store.usergroups.iter().filter(fits).cloned().collect()
    };
    groups.sort_by(|a, b| natural(&a.name.to_lowercase(), &b.name.to_lowercase()));
    let body = body.child(el().h(14.0));
    if groups.is_empty() {
        let detail = if query.is_empty() {
            "An admin of the workspace makes user groups."
        } else {
            "Check the spelling of the name."
        };
        return body.child(ui::notice(Icon::People, "No user groups", detail));
    }
    let rows = groups.into_iter().enumerate().map(|(at, group)| {
        let id = group.id.clone();
        row()
            .key(format!("group-{id}"))
            .role("listitem")
            .label(group.name.clone())
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .w_full()
            .h(ROW)
            .px(16.0)
            .gap(12.0)
            .center_y()
            .border_sides(
                [if at == 0 { 0.0 } else { 1.0 }, 0.0, 0.0, 0.0],
                theme::border(),
            )
            .hover_fill(theme::raised())
            .on_press(move |s: &mut State| open_group(s, &id))
            .child(
                el().size(36.0, 36.0)
                    .radius(8.0)
                    .center()
                    .fill(theme::raised())
                    .child(Icon::People.el(20.0, theme::muted())),
            )
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .child(
                        text(group.name)
                            .font(theme::BODY_BOLD)
                            .color(theme::text())
                            .truncate(),
                    )
                    .child(
                        text(format!(
                            "@{} · {}",
                            group.handle,
                            ui::count(group.count as usize, "member")
                        ))
                        .font(theme::LABEL)
                        .color(theme::muted())
                        .truncate(),
                    ),
            )
            .child(Icon::Right.el(16.0, theme::muted()))
    });
    body.child(
        ui::scroller("group-list").grow(1.0).child(
            col()
                .w_full()
                .radius(8.0)
                .border(1.0, theme::border())
                .children(rows),
        ),
    )
}

fn open_group(s: &mut State, id: &Id) {
    s.directory.group = Some(Group {
        id: id.clone(),
        load: cards::Load::Now,
        people: Vec::new(),
    });
    let params = vec![("usergroup", id.to_string())];
    let id = id.clone();
    s.ask("usergroups.users.list", params, move |s, result, _| {
        let Some(group) = s.directory.group.as_mut().filter(|group| group.id == id) else {
            return;
        };
        match result {
            Ok(found) => {
                let users = found["users"].as_array().into_iter().flatten();
                group.people = users.filter_map(|id| Some(Id::new(id.as_str()?))).collect();
                group.load = cards::Load::Done;
            }
            Err(error) => group.load = cards::Load::Failed(error),
        }
    });
}

fn group_page(s: &State, group: &Group) -> El {
    let known = {
        let store = s.store();
        let mut groups = store.usergroups.iter();
        groups.find(|known| known.id == group.id).cloned()
    };
    let (name, handle) = known.map_or_else(Default::default, |known| (known.name, known.handle));
    let head = row()
        .w_full()
        .gap(10.0)
        .center_y()
        .child(
            ui::icon_button("group-back", "All user groups", Icon::ArrowLeft)
                .on_press(|s: &mut State| s.directory.group = None),
        )
        .child(
            text(name)
                .role("heading")
                .font(theme::TITLE)
                .color(theme::text())
                .shrink()
                .truncate(),
        )
        .child(
            text(format!("@{handle}"))
                .font(theme::BODY)
                .color(theme::muted())
                .shrink()
                .truncate(),
        );
    let list = group.load.view(
        group.people.is_empty(),
        Icon::People,
        "Nobody is in this group",
        "An admin of the workspace adds people to it.",
    );
    let list = list.unwrap_or_else(|| {
        let people = group.people.iter();
        ui::scroller("group-people")
            .grow(1.0)
            .pb(16.0)
            .children(people.map(|id| crate::details::person(s, id)))
    });
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .pt(15.0)
        .gap(10.0)
        .child(head.px(16.0))
        .child(list)
}
