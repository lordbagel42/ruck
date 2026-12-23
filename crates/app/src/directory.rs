//! The page that finds people, channels and user groups.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use rune::{Align, Cursor, Cx, El, ScrollSpec, Side, SurfaceFit, TextEdit, Tx, col, el, row, text};
use serde_json::Value;
use taut_slack::Id;
use taut_slack::engine::{Cmd, Event};
use taut_slack::model::{Channel, ChannelKind, User, Usergroup};
use taut_slack::store::natural;

use crate::cards::Load;
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::state::{Page, State};
use crate::ui::Look;
use crate::{
    chrome, connect, create, invite, org_chart, profile, search, settings, sidebar, theme, ui,
};

pub const ROW: f32 = 74.0;
/// The narrowest picture of a person, and the text under it.
const CARD: f32 = 170.0;
const CARD_TEXT: f32 = 62.0;
const GAP: f32 = 16.0;
/// How many seconds the user must pause before Slack searches.
const PAUSE: f64 = 0.25;
/// The settings that say that the user closed Slack's advice.
const SEEN_PEOPLE: &str = "browsers_seen_initial_people_education";
const SEEN_CHANNELS: &str = "browsers_seen_initial_channels_education";
/// How many values of a filter its menu offers.
const OFFERED: usize = 5;

#[derive(Default)]
pub struct Ui {
    tab: Tab,
    edit: TextEdit,
    people: Found,
    channels: Found,
    /// The job titles and the places that Slack offers as filters.
    titles: Vec<String>,
    places: Vec<String>,
    pub connect: connect::Ui,
    pub org: org_chart::Ui,
}

/// What Slack found for the tab of people or of channels, page by page.
#[derive(Default)]
struct Found {
    /// What the user chose. The words come from the field.
    want: Ask,
    asked: Option<Ask>,
    /// When to ask for the words that the user types.
    due: Option<(String, f64)>,
    list: Rc<[Id]>,
    version: u64,
    page: u64,
    pages: u64,
    load: Load,
    /// Whether the end of the list shows.
    more: Cell<bool>,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Ask {
    query: String,
    sort: Sort,
    /// Other companies that the people belong to or the channels are shared with.
    orgs: Vec<String>,
    /// Only what belongs to this workspace, where the company has more than one.
    here: bool,
    // Of channels:
    show: Show,
    kind: Kind,
    // Of people:
    titles: Vec<String>,
    places: Vec<String>,
    account: Account,
    days: Vec<&'static str>,
}

impl Ui {
    pub fn typed(&self) -> &TextEdit {
        &self.edit
    }

    /// The field, where it looks for people of other companies.
    pub fn outside(&self) -> Option<&TextEdit> {
        (self.tab == Tab::External).then_some(&self.edit)
    }

    fn query(&self) -> String {
        let words = self.edit.text.trim().trim_start_matches(['#', '@']);
        words.to_owned()
    }

    fn of_mut(&mut self, tab: Tab) -> Option<&mut Found> {
        match tab {
            Tab::People => Some(&mut self.people),
            Tab::Channels => Some(&mut self.channels),
            Tab::Groups | Tab::OrgChart | Tab::External | Tab::Invitations => None,
        }
    }

    fn found(&self) -> Option<&Found> {
        match self.tab {
            Tab::People => Some(&self.people),
            Tab::Channels => Some(&self.channels),
            Tab::Groups | Tab::OrgChart | Tab::External | Tab::Invitations => None,
        }
    }

    /// What Slack found for the open tab.
    fn found_mut(&mut self) -> Option<&mut Found> {
        self.of_mut(self.tab)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Tab {
    People,
    #[default]
    Channels,
    Groups,
    OrgChart,
    External,
    Invitations,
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
            Self::Mine => "Channels you’ve joined",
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
    External,
}

impl Kind {
    const ALL: [Self; 5] = [
        Self::Any,
        Self::Public,
        Self::Private,
        Self::Archived,
        Self::External,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Any => "Any channel type",
            Self::Public => "Public",
            Self::Private => "Private",
            Self::Archived => "Archived",
            Self::External => "External",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Sort {
    /// What Slack recommends, or what fits the words best.
    #[default]
    Best,
    Name,
    Back,
    Members,
    Least,
    Newest,
    Oldest,
}

impl Sort {
    const ALL: [Self; 7] = [
        Self::Best,
        Self::Name,
        Self::Back,
        Self::Newest,
        Self::Oldest,
        Self::Members,
        Self::Least,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Best => "Most recommended",
            Self::Name => "A to Z",
            Self::Back => "Z to A",
            Self::Members => "Most members",
            Self::Least => "Fewest members",
            Self::Newest => "Newest channel",
            Self::Oldest => "Oldest channel",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Account {
    #[default]
    Any,
    Owners,
    Admins,
    Members,
    Guests,
    Deactivated,
}

impl Account {
    /// The words for each kind, and the numbers that Slack has for it.
    const ALL: [(Self, &'static str, &'static str); 6] = [
        (Self::Any, "Any account type", ""),
        (Self::Owners, "Owners", "0,1"),
        (Self::Admins, "Admins", "0,1,2"),
        (Self::Members, "Regular members", "0,1,2,3,7"),
        (Self::Guests, "Guests", "4,5,8"),
        (Self::Deactivated, "Deactivated", "6"),
    ];
}

const DAYS: [(&str, &str); 2] = [
    ("new_hire", "New hire"),
    ("anniversary", "Work anniversary"),
];

/// A filter with values that Slack or the workspace knows.
#[derive(Clone, Copy, PartialEq)]
enum Facet {
    Title,
    Place,
    Org,
}

impl Facet {
    fn of(self, ask: &Ask) -> &Vec<String> {
        match self {
            Self::Title => &ask.titles,
            Self::Place => &ask.places,
            Self::Org => &ask.orgs,
        }
    }

    fn of_mut(self, ask: &mut Ask) -> &mut Vec<String> {
        match self {
            Self::Title => &mut ask.titles,
            Self::Place => &mut ask.places,
            Self::Org => &mut ask.orgs,
        }
    }

    /// The values and their names.
    fn known(self, s: &State) -> Vec<(String, String)> {
        let twice = |value: &String| (value.clone(), value.clone());
        match self {
            Self::Title => s.directory.titles.iter().map(twice).collect(),
            Self::Place => s.directory.places.iter().map(twice).collect(),
            Self::Org => s.directory.connect.names(),
        }
    }
}

#[cfg(test)]
impl State {
    /// How many people the page shows, and whether Slack has no more.
    pub fn people_shown(&self) -> (usize, bool) {
        let people = &self.directory.people;
        let done = people.load == Load::Done && people.page >= people.pages;
        (people.list.len(), done)
    }

    /// The names of the channels that the page shows, or nothing while Slack searches.
    pub fn channels_shown(&self) -> Option<Vec<String>> {
        let channels = &self.directory.channels;
        let done = channels.load == Load::Done && channels.due.is_none();
        let names = channels.list.iter().map(|id| self.channel_name(id));
        done.then(|| names.map(|name| name.to_string()).collect())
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

pub fn open(s: &mut State, tx: &mut Tx) {
    pick(s, Tab::Channels, tx);
}

pub fn open_people(s: &mut State, tx: &mut Tx) {
    pick(s, Tab::People, tx);
}

/// The people with the menu of job titles, for the snapshots.
pub fn scene(s: &mut State, tx: &mut Tx) {
    settings::set(s, SEEN_PEOPLE, "true");
    open_people(s, tx);
    const KEY: &str = "directory-title";
    let rows = |s: &State| facet_rows(s, Facet::Title);
    menus::show_find(s, rows, KEY, Align::Start, "Ex. Director", tx);
}

pub fn open_groups(s: &mut State, tx: &mut Tx) {
    pick(s, Tab::Groups, tx);
}

/// Opens the chart around a person.
pub fn open_org_chart(s: &mut State, user: &Id, tx: &mut Tx) {
    s.directory.org.user = Some(user.clone());
    pick(s, Tab::OrgChart, tx);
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

fn pick(s: &mut State, tab: Tab, tx: &mut Tx) {
    if s.directory.tab != tab {
        s.directory.edit = TextEdit::default();
    }
    s.directory.tab = tab;
    match tab {
        Tab::External => connect::load_orgs(s),
        Tab::Invitations => connect::load_invites(s),
        Tab::OrgChart => org_chart::load(s),
        Tab::People | Tab::Channels => {
            // The filters offer the companies.
            connect::load_orgs(s);
            let query = s.directory.query();
            if let Some(found) = s.directory.found_mut() {
                found.want.query = query;
            }
            ask(s, 1);
        }
        Tab::Groups => s.send(Cmd::FindGroups {
            query: String::new(),
        }),
    }
    if s.page != Page::Browse {
        s.go(Page::Browse, tx);
    }
    tx.focus_when_shown("directory-field", false);
}

impl Ask {
    fn params(&self, tab: Tab, team: &Id, page: u64) -> Vec<(&'static str, String)> {
        let people = tab == Tab::People;
        let flag = |on: bool| u8::from(on).to_string();
        let mut params = vec![
            ("module", if people { "people" } else { "channels" }.into()),
            ("query", self.query.clone()),
            ("page", page.to_string()),
            ("count", "50".into()),
            ("extracts", "0".into()),
            ("highlight", "0".into()),
            ("extra_message_data", flag(people)),
            ("no_user_profile", "1".into()),
            ("max_filter_suggestions", "10".into()),
        ];
        let [context, source] = if people {
            ["desktop_people_browser", "people-browser"]
        } else {
            ["desktop_channel_browser", "channel-browser"]
        };
        params.push(("search_context", context.into()));
        if self.query.is_empty() {
            params.push(("browse", "standard".into()));
        }
        let [sort, dir] = match self.sort {
            Sort::Best if self.query.is_empty() => {
                params.push(("recommend_source", source.into()));
                ["recommended", ""]
            }
            Sort::Best => ["relevant", "desc"],
            Sort::Name => ["name", "asc"],
            Sort::Back => ["name", "desc"],
            Sort::Newest => ["created", "desc"],
            Sort::Oldest => ["created", "asc"],
            Sort::Members => ["member_count", "desc"],
            Sort::Least => ["member_count", "asc"],
        };
        params.push(("sort", sort.into()));
        if !dir.is_empty() {
            params.push(("sort_dir", dir.into()));
        }
        if !self.orgs.is_empty() {
            params.push(("external_shared_team_ids", self.orgs.join(",")));
        }
        if self.here {
            params.push(("search_only_team", team.to_string()));
        }
        if people {
            let gone = self.account == Account::Deactivated;
            params.push(("hide_deactivated_users", flag(!gone)));
            params.push(("custom_fields", "{}".into()));
            let kind = Account::ALL.iter().find(|(kind, ..)| *kind == self.account);
            let days = self.days.join(",");
            let lists = [
                ("account_type", kind.map_or("", |kind| kind.2).to_owned()),
                ("profile_title", self.titles.join(",")),
                ("profile_location", self.places.join(",")),
                ("profile_celebration", days),
            ];
            params.extend(lists.into_iter().filter(|(_, list)| !list.is_empty()));
        } else {
            let shared = !self.orgs.is_empty();
            let kind = match self.kind {
                Kind::External => "external_shared",
                Kind::Archived if shared => "external_shared_archived",
                Kind::Private if shared => "external_shared_private",
                _ if shared => "external_shared",
                Kind::Any if self.query.is_empty() => "exclude_archived",
                Kind::Any => "all",
                Kind::Public => "public",
                Kind::Private => "private",
                Kind::Archived => "archived",
            };
            params.push(("channel_type", kind.into()));
            params.push(("exclude_my_channels", flag(self.show == Show::Others)));
            let mine = self.show == Show::Mine;
            params.push(("search_only_my_channels", mine.to_string()));
        }
        params
    }

    /// Whether a filter hides something.
    fn is_plain(&self) -> bool {
        let Self { query, sort, .. } = self.clone();
        *self
            == Self {
                query,
                sort,
                ..Self::default()
            }
    }
}

/// Asks for one page of what the user wants to see.
fn ask(s: &mut State, page: u64) {
    let tab = s.directory.tab;
    let team = s.store().team.id.clone();
    let Some(found) = s.directory.found_mut() else {
        return;
    };
    let want = found.want.clone();
    found.due = None;
    found.more.set(false);
    found.load = Load::Now;
    found.asked = Some(want.clone());
    let method = if tab == Tab::People {
        "search.modules.people"
    } else {
        "search.modules.channels"
    };
    s.ask(
        method,
        want.params(tab, &team, page),
        move |s, result, _| {
            let found = s.directory.of_mut(tab);
            // The user may want something else by now.
            if found.is_none_or(|found| found.asked.as_ref() != Some(&want)) {
                return;
            }
            let result = result.map(|answer| {
                let ids = if tab == Tab::People {
                    hints(s, &answer["filter_suggestions"]);
                    keep_people(s, &answer["items"])
                } else {
                    keep_channels(s, &answer["items"])
                };
                (ids, answer["pagination"]["page_count"].as_u64())
            });
            let Some(found) = s.directory.of_mut(tab) else {
                return;
            };
            found.version += 1;
            match result {
                Ok((ids, pages)) => {
                    let old: &[Id] = if page > 1 { &found.list } else { &[] };
                    let new = ids.into_iter().filter(|id| !old.contains(id));
                    found.list = old.iter().cloned().chain(new).collect();
                    found.page = page;
                    found.pages = pages.unwrap_or(1);
                    found.load = Load::Done;
                }
                // The first pages stay, and the list ends after them.
                Err(_) if page > 1 => {
                    found.pages = found.page;
                    found.load = Load::Done;
                }
                Err(error) => {
                    found.list = Rc::default();
                    found.load = Load::Failed(error);
                }
            }
        },
    );
}

/// Keeps the values that Slack offers for the filters.
fn hints(s: &mut State, all: &Value) {
    let ui = &mut s.directory;
    for (name, list) in [("title", &mut ui.titles), ("location", &mut ui.places)] {
        let found = all[name].as_array().into_iter().flatten();
        let found: Vec<_> = found
            .filter_map(|one| one["value"].as_str())
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .collect();
        if !found.is_empty() {
            *list = found;
        }
    }
}

fn keep_people(s: &mut State, items: &Value) -> Vec<Id> {
    let users = items.as_array().into_iter().flatten();
    let users: Vec<User> = users.filter_map(User::from_json).collect();
    let ids = users.iter().map(|user| user.id.clone()).collect();
    s.store_mut().apply(Event::Users(users), Instant::now());
    ids
}

fn keep_channels(s: &mut State, items: &Value) -> Vec<Id> {
    let mut ids = Vec::new();
    let mut channels = Vec::new();
    for item in items.as_array().into_iter().flatten() {
        let Some(id) = item["id"].as_str().map(Id::new) else {
            continue;
        };
        let members = item["member_count"].as_u64().map(|count| count as u32);
        let known = s.store().channel(&id).cloned();
        // The results leave out what only the user's own list has, such as the topic.
        let channel = known.or_else(|| Channel::from_json(item));
        if let Some(mut channel) = channel {
            channel.members = members.or(channel.members);
            channels.push(channel);
            ids.push(id);
        }
    }
    s.store_mut()
        .apply(Event::Channels(channels), Instant::now());
    ids
}

/// The user reached the end of the list. A view cannot ask Slack, so [`tick`] does it.
fn want_more(s: &State, found: &Found) {
    let has_more = found.page < found.pages && found.load == Load::Done;
    if has_more
        && !found.more.replace(true)
        && let Some(waker) = &s.waker
    {
        waker();
    }
}

/// Asks Slack after the user changed a filter, stopped typing, or reached the end.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) {
    if s.page != Page::Browse {
        return;
    }
    let query = s.directory.query();
    let Some(found) = s.directory.found_mut() else {
        return;
    };
    // The first question comes when the page opens.
    let Some(asked) = &found.asked else { return };
    if query != asked.query {
        match &found.due {
            Some((waiting, at)) if *waiting == query => {
                if now < *at {
                    return;
                }
            }
            _ => {
                found.due = Some((query, now + PAUSE));
                return tx.wake_at(now + PAUSE);
            }
        }
    }
    found.want.query = query;
    if found.want != *asked {
        ask(s, 1);
    } else {
        found.due = None;
        if found.more.take() {
            let next = found.page + 1;
            ask(s, next);
        }
    }
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let ui = &s.directory;
    let tab = |key: &'static str, label: &str, icon: Icon, tab: Tab| {
        ui::page_tab(s, key, label, icon, ui.tab == tab)
            .on_press(move |s: &mut State, tx: &mut Tx| pick(s, tab, tx))
    };
    let tabs = row()
        .role("tablist")
        .focus_group()
        .w_full()
        .h(37.0)
        .px(16.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(tab("find-people", "People", Icon::Person, Tab::People))
        .child(tab("find-channels", "Channels", Icon::Hash, Tab::Channels))
        .child(tab("find-groups", "User groups", Icon::People, Tab::Groups))
        .children(
            org_chart::is_on(s)
                .then(|| tab("find-org", "Org Chart", Icon::OrgChart, Tab::OrgChart)),
        )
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
    let body = col().w_full().grow(1.0).min_h(0.0).px(16.0).pt(15.0);
    match ui.tab {
        Tab::Invitations => return page.child(connect::invitations(s, body)),
        Tab::OrgChart => return page.child(org_chart::view(s, cx)),
        _ => {}
    }
    let hint = match ui.tab {
        Tab::People => "Search for people",
        Tab::Channels => "Search for channels",
        Tab::Groups => "Search for user groups",
        Tab::OrgChart | Tab::External | Tab::Invitations => {
            "Search for people by their name, company, or email address"
        }
    };
    let field = ui::search_field(&ui.edit, "directory-field", hint, |s| &mut s.directory.edit);
    let (found, label, run): (_, _, fn(&mut State, &mut Tx)) = match ui.tab {
        Tab::People => (&ui.people, "Invite People", invite::open),
        Tab::Channels => (&ui.channels, "Create Channel", create::open),
        Tab::Groups => return page.child(group_list(s, body.child(field))),
        Tab::OrgChart | Tab::External | Tab::Invitations => {
            let field = row().w_full().px(16.0).child(field);
            return page.child(connect::external(s, body.px(0.0).child(field)));
        }
    };
    let line = row()
        .w_full()
        .px(16.0)
        .py(15.0)
        .gap(14.0)
        .center_y()
        .child(field.grow(1.0).shrink())
        .child(ui::button("directory-new", label, Look::Plain).on_press(run));
    let filters = if ui.tab == Tab::People {
        people_filters(s, &found.want)
    } else {
        channel_filters(s, &found.want)
    };
    let list = match &found.load {
        Load::Failed(error) => {
            let what = if ui.tab == Tab::People {
                "The people did not load"
            } else {
                "The channels did not load"
            };
            ui::notice(Icon::Offline, what, error).child(
                ui::button("retry", "Try again", Look::Plain)
                    .mt(12.0)
                    .on_press(|s: &mut State, _: &mut Tx| ask(s, 1)),
            )
        }
        Load::Never | Load::Now if found.list.is_empty() => ui::loading("Loading"),
        _ if found.list.is_empty() => nothing(s),
        _ if ui.tab == Tab::People => people_grid(s, found, cx),
        _ => channel_list(found),
    };
    page.child(line).child(
        col()
            .key(if ui.tab == Tab::People {
                "people-list"
            } else {
                "directory-list"
            })
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .border_sides([1.0, 0.0, 0.0, 0.0], theme::border())
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .children(banner(s))
            .child(
                col()
                    .key("directory-body")
                    .w_full()
                    .px(16.0)
                    .child(filters.key("directory-tools"))
                    .child(list),
            ),
    )
}

/// Slack's advice over the first visits, until the user closes it.
fn banner(s: &State) -> Option<El> {
    let people = s.directory.tab == Tab::People;
    let seen = if people { SEEN_PEOPLE } else { SEEN_CHANNELS };
    if s.store().pref_on(seen, false) || !s.directory.query().is_empty() {
        return None;
    }
    let (title, words, label, run): (_, _, _, fn(&mut State, &mut Tx)) = if people {
        (
            "Invite your team to Slack",
            "Bring your team members into Slack to start working better together. Send invites via email, or get a handy link to share.",
            "Invite people",
            invite::open,
        )
    } else {
        (
            "Organize your team’s conversations",
            "Channels are spaces for gathering all the right people, messages, files and tools. Organize them by any project, group, initiative or topic of your choosing.",
            "Create a channel",
            create::open,
        )
    };
    let close = ui::icon_button("directory-advice-close", "Close", Icon::Close)
        .on_press(move |s: &mut State, _: &mut Tx| settings::set(s, seen, "true"))
        .pin(None, Some(18.0), Some(18.0), None);
    let words = col()
        .max_w(460.0)
        .items_start()
        .child(
            text(title)
                .role("heading")
                .font(theme::HEADING)
                .color(theme::text())
                .wrap(),
        )
        .child(
            text(words)
                .font(theme::BODY)
                .color(theme::muted())
                .wrap()
                .mt(8.0)
                .mb(16.0),
        )
        .child(ui::button("directory-advice", label, Look::Plain).on_press(run));
    Some(
        el().key("directory-banner")
            .w_full()
            .px(48.0)
            .py(58.0)
            .fill(theme::blue_wash())
            .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
            .child(words)
            .child(close),
    )
}

fn nothing(s: &State) -> El {
    let query = s.directory.query();
    let (icon, what) = if s.directory.tab == Tab::People {
        (Icon::People, "people")
    } else {
        (Icon::Hash, "channels")
    };
    let title = if query.is_empty() {
        "No results".to_owned()
    } else {
        format!("No {what} found for “{query}”")
    };
    let page = ui::notice(icon, &title, "You may want to try adjusting your filters.");
    let filtered = s.directory.found().is_some_and(|it| !it.want.is_plain());
    page.children(filtered.then(|| {
        ui::button("directory-reset", "Reset Filters", Look::Plain)
            .mt(12.0)
            .on_press(|s: &mut State, _: &mut Tx| {
                if let Some(found) = s.directory.found_mut() {
                    found.want = Ask {
                        sort: found.want.sort,
                        ..Ask::default()
                    };
                }
            })
    }))
}

// ---- filters ----

fn change(s: &mut State, with: impl FnOnce(&mut Ask)) {
    if let Some(found) = s.directory.found_mut() {
        with(&mut found.want);
    }
}

fn want(s: &State) -> Ask {
    let found = s.directory.found();
    found.map(|found| found.want.clone()).unwrap_or_default()
}

fn order(s: &State, all: &'static [Sort]) -> El {
    let label = |s: &State, sort: Sort| {
        if sort == Sort::Best && !s.directory.query().is_empty() {
            "Most relevant"
        } else {
            sort.label()
        }
    };
    let now = want(s).sort;
    const KEY: &str = "directory-sort";
    let button = ui::chip(KEY, None, label(s, now), false, true).radius(4.0);
    button.on_press(move |s: &mut State, tx: &mut Tx| {
        let rows = all.iter().map(|&sort| {
            let choose = move |s: &mut State, _: &mut Tx| change(s, |ask| ask.sort = sort);
            let item = Item::plain(label(s, sort), choose);
            item.checked(sort == now).into()
        });
        menus::show(s, rows.collect(), [0.0; 2], tx);
        menus::beside(s, KEY, Side::Bottom, Align::End);
    })
}

/// A chip with a few choices, of which one holds.
fn choices<T: Copy + PartialEq + Default + 'static>(
    key: &'static str,
    all: &'static [T],
    label: fn(T) -> &'static str,
    now: T,
    set: fn(&mut Ask, T),
) -> El {
    let on = now != T::default();
    ui::chip(key, None, label(now), on, true).on_press(move |s: &mut State, tx: &mut Tx| {
        let rows = all.iter().map(|&choice| {
            Item::plain(label(choice), move |s, _| change(s, |ask| set(ask, choice)))
                .checked(choice == now)
                .into()
        });
        menus::show(s, rows.collect(), [0.0; 2], tx);
        menus::beside(s, key, Side::Bottom, Align::Start);
    })
}

/// The values of a filter that the user picked, and others to pick.
fn facet_rows(s: &State, facet: Facet) -> Vec<Row> {
    let ask = want(s);
    let picked = facet.of(&ask);
    let known = facet.known(s);
    let line = |value: &str, name: &str| -> Row {
        let own = value.to_owned();
        let flip = move |s: &mut State, _: &mut Tx| {
            change(s, |ask| {
                let list = facet.of_mut(ask);
                match list.iter().position(|one| *one == own) {
                    Some(at) => drop(list.remove(at)),
                    None => list.push(own.clone()),
                }
            });
        };
        let on = picked.iter().any(|one| one == value);
        Item::plain(name, flip).tick(on).into()
    };
    let typed = s.menus.find();
    if !typed.is_empty() {
        let words = typed.to_lowercase();
        let mut rows = Vec::new();
        // Slack takes any title or place, and not only the ones that it offers.
        let same = |(_, name): &(String, String)| name.to_lowercase() == words;
        if facet != Facet::Org && !known.iter().any(same) {
            rows.push(line(typed, typed));
        }
        let fits = known
            .iter()
            .filter(|(_, name)| name.to_lowercase().contains(&words));
        rows.extend(fits.map(|(value, name)| line(value, name)));
        return search::or_nothing(rows);
    }
    let mut rows: Vec<Row> = picked
        .iter()
        .map(|value| {
            let name = known.iter().find(|(known, _)| known == value);
            line(value, name.map_or(value, |(_, name)| name))
        })
        .collect();
    let mut others = known.iter().filter(|(value, _)| !picked.contains(value));
    if let Some(first) = others.next() {
        rows.push(Row::Heading("Suggestions".into()));
        let more = [first].into_iter().chain(others).take(OFFERED);
        rows.extend(more.map(|(value, name)| line(value, name)));
    }
    search::or_nothing(rows)
}

fn facet_chip(
    s: &State,
    key: &'static str,
    label: &str,
    hint: &'static str,
    facet: Facet,
    ask: &Ask,
) -> El {
    let picked = facet.of(ask);
    let label = match picked.as_slice() {
        [] => label.to_owned(),
        [one] => {
            let known = facet.known(s);
            let name = known.iter().find(|(value, _)| value == one);
            format!("{label}: {}", name.map_or(one, |(_, name)| name))
        }
        more => format!("{label}: {}", more.len()),
    };
    let rows = move |s: &State| facet_rows(s, facet);
    ui::chip(key, None, &label, !picked.is_empty(), true).on_press(
        move |s: &mut State, tx: &mut Tx| {
            menus::show_find(s, rows, key, Align::Start, hint, tx);
        },
    )
}

fn tools(left: Vec<El>, right: El) -> El {
    row()
        .w_full()
        .py(20.0)
        .gap(8.0)
        .items_start()
        .child(row().grow(1.0).shrink().gap(8.0).flex_wrap().children(left))
        .child(right)
}

fn channel_filters(s: &State, ask: &Ask) -> El {
    let here = |s: &State| {
        let store = s.store();
        let name = store.team.name.clone();
        let now = want(s).here;
        [("All workspaces".to_owned(), false), (name, true)]
            .map(|(label, here)| {
                let choose = move |s: &mut State, _: &mut Tx| change(s, |ask| ask.here = here);
                Item::plain(label, choose).checked(now == here).into()
            })
            .into()
    };
    let label = if ask.here {
        s.store().team.name.clone()
    } else {
        "Workspaces".to_owned()
    };
    let workspaces = ui::chip("directory-here", None, &label, ask.here, true);
    tools(
        vec![
            choices(
                "directory-show",
                &Show::ALL,
                Show::label,
                ask.show,
                |ask, show| ask.show = show,
            ),
            choices(
                "directory-kind",
                &Kind::ALL,
                Kind::label,
                ask.kind,
                |ask, kind| ask.kind = kind,
            ),
            workspaces.on_press(move |s: &mut State, tx: &mut Tx| {
                let rows = here(s);
                menus::show(s, rows, [0.0; 2], tx);
                menus::beside(s, "directory-here", Side::Bottom, Align::Start);
            }),
            facet_chip(
                s,
                "directory-orgs",
                "Organizations",
                "Ex. Acme Inc",
                Facet::Org,
                ask,
            ),
        ],
        order(s, &Sort::ALL),
    )
}

fn people_filters(s: &State, ask: &Ask) -> El {
    let count = [
        ask.account != Account::Any,
        !ask.days.is_empty(),
        !ask.orgs.is_empty(),
    ];
    let count = count.iter().filter(|on| **on).count();
    let label = match count {
        0 => "More".to_owned(),
        count => format!("More: {count}"),
    };
    let more = Some(Icon::Filter);
    let more = ui::chip("directory-more", more, &label, count > 0, true);
    tools(
        vec![
            facet_chip(
                s,
                "directory-title",
                "Title",
                "Ex. Director",
                Facet::Title,
                ask,
            ),
            facet_chip(
                s,
                "directory-place",
                "Location",
                "Ex. New York",
                Facet::Place,
                ask,
            ),
            more.on_press(|s: &mut State, tx: &mut Tx| {
                menus::show_ticks(s, more_rows, "directory-more", Align::Start, tx);
                menus::width(s, 240.0);
            }),
        ],
        order(s, &[Sort::Best, Sort::Name, Sort::Back]),
    )
}

fn more_rows(s: &State) -> Vec<Row> {
    let ask = want(s);
    let many = |count: usize| match count {
        0 => String::new(),
        count => count.to_string(),
    };
    let accounts = |s: &State| {
        let now = want(s).account;
        Account::ALL
            .map(|(kind, label, _)| {
                let choose = move |s: &mut State, _: &mut Tx| change(s, |ask| ask.account = kind);
                Item::plain(label, choose).checked(now == kind).into()
            })
            .into()
    };
    let days = |s: &State| {
        let now = want(s).days;
        DAYS.map(|(day, label)| {
            let flip = move |s: &mut State, _: &mut Tx| {
                change(s, |ask| match ask.days.iter().position(|it| *it == day) {
                    Some(at) => drop(ask.days.remove(at)),
                    None => ask.days.push(day),
                });
            };
            Item::plain(label, flip).tick(now.contains(&day)).into()
        })
        .into()
    };
    vec![
        Item::more("Account type", accounts)
            .icon(Icon::Person)
            .keys(many(usize::from(ask.account != Account::Any)))
            .into(),
        Item::more("Celebration", days)
            .icon(Icon::Gift)
            .keys(many(ask.days.len()))
            .into(),
        Item::more("Organization", |s| facet_rows(s, Facet::Org))
            .icon(Icon::Building)
            .keys(many(ask.orgs.len()))
            .into(),
    ]
}

fn channel_list(found: &Found) -> El {
    let count = found.list.len();
    let (keys, rows) = (found.list.clone(), found.list.clone());
    let version = found.version;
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
            move |s: &State, at| {
                if at + 5 >= count {
                    want_more(s, &s.directory.channels);
                }
                channel(s, &rows[at], at == 0)
            },
        )
        .virtual_row_heights(|_: &State, _| ROW)
        .virtual_rows_version(version)
        .virtual_row_heights_version(version)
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

/// The width of the page.
pub fn width(s: &State, cx: &Cx<State>) -> f32 {
    let left = if sidebar::is_docked(s) {
        sidebar::width(s)
    } else {
        0.0
    };
    let pane = if s.pane.is_some() {
        s.card_width[2].get()
    } else {
        0.0
    };
    cx.window_width() - chrome::RAIL - 6.0 - left - pane
}

fn people_grid(s: &State, found: &Found, cx: &Cx<State>) -> El {
    let (list, version) = (found.list.clone(), found.version);
    let room = (width(s, cx) - 32.0).max(CARD);
    let across = ((room + GAP) / (CARD + GAP)).floor().max(1.0);
    let wide = ((room + GAP) / across - GAP).floor();
    let across = across as usize;
    let high = wide + CARD_TEXT + GAP;
    let count = list.len().div_ceil(across);
    let (keys, rows) = (list.clone(), list);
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
                    want_more(s, &s.directory.people);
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
        .virtual_row_heights_version((version, across, high as u32))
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
    let photo = el()
        .w_full()
        .h(wide - 2.0)
        .fill(theme::raised())
        .a11y_hidden();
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
            .on_press(move |s: &mut State, tx: &mut Tx| profile::group::open(s, &id, tx))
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
