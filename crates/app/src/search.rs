//! The page with search results.

use std::ops::Range;

use ruck_slack::body::{Block, Body, Inline};
use ruck_slack::engine::{Cmd, Event};
use ruck_slack::model::{ChannelKind, Message, SearchHit};
use ruck_slack::store::Load;
use ruck_slack::{Id, Ts};
use rune::{Align, Cx, El, Side, Tx, col, el, row, text};
use rustc_hash::FxHashSet;

use crate::blocks::Host;
use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::messages::body::{self, Paint};
use crate::messages::{reactions, row as row_parts, when};
use crate::state::{Page, State};
use crate::switcher::{self, Target};
use crate::{details, directory, emoji_picker, files, huddles_page, settings, theme, times, ui};

/// How many searches the search window offers again.
const REMEMBERED: usize = 10;
/// How many people or conversations a filter offers.
const OFFERED: usize = 8;

#[derive(Default)]
pub struct Ui {
    query: String,
    tab: Tab,
    sort: Sort,
    pub hits: Vec<SearchHit>,
    total: u32,
    /// The page whose results are shown.
    page: u32,
    /// How many pages the answer has.
    pages: u32,
    /// The page on its way, while it loads.
    asking: Option<u32>,
    load: Load,
    /// The long results that the user opened to their end.
    whole: FxHashSet<(Id, Ts)>,
    /// Whether Slack leaves out what only means about the same.
    exact: bool,
    /// Who wrote the results and where, to offer as filters. They stay while filters change.
    people: Vec<Id>,
    places: Vec<Id>,
    files: files::List,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Tab {
    #[default]
    Messages,
    Files,
    People,
    Channels,
}

impl Tab {
    const ALL: [Self; 4] = [Self::Messages, Self::Files, Self::People, Self::Channels];

    fn label(self) -> &'static str {
        match self {
            Self::Messages => "Messages",
            Self::Files => "Files",
            Self::People => "People",
            Self::Channels => "Channels",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Messages => Icon::Bubble,
            Self::Files => Icon::Files,
            Self::People => Icon::Person,
            Self::Channels => Icon::Hash,
        }
    }
}

/// Slack's settings for what every search leaves out.
const NO_BOTS: &str = "search_exclude_bots";
const MY_CHANNELS: &str = "search_only_my_channels";

/// Slack's setting for the last order that the user picked.
const LAST_SORT: &str = "search_sort";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Sort {
    #[default]
    Relevant,
    Newest,
    Oldest,
}

impl Sort {
    const ALL: [Self; 3] = [Self::Relevant, Self::Newest, Self::Oldest];

    /// Where a new search begins: the last choice, where the user wants to keep that.
    fn first(s: &State) -> Self {
        let store = s.store();
        let keeps = store.pref_on("stick_user_sort", false);
        let last = store.pref_text(LAST_SORT);
        let known = Self::ALL.into_iter().find(|sort| sort.name() == last);
        known.filter(|_| keeps).unwrap_or_default()
    }

    /// Slack's name for it in [`LAST_SORT`].
    fn name(self) -> &'static str {
        match self {
            Self::Relevant => "score",
            Self::Newest => "timestamp",
            Self::Oldest => "oldest",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Relevant => "Most relevant",
            Self::Newest => "Newest",
            Self::Oldest => "Oldest",
        }
    }

    /// What Slack calls it, and the direction.
    fn params(self) -> (&'static str, &'static str) {
        match self {
            Self::Relevant => ("score", "desc"),
            Self::Newest => ("timestamp", "desc"),
            Self::Oldest => ("timestamp", "asc"),
        }
    }
}

impl Ui {
    pub fn query(&self) -> &str {
        &self.query
    }

    /// How many messages match, once Slack answered.
    pub fn found(&self) -> Option<usize> {
        (self.load == Load::Ready).then_some(self.total as usize)
    }
}

/// How a search names a conversation: `#general` or `@handle`.
pub fn place(s: &State, channel: &Id) -> String {
    let store = s.store();
    let Some(channel) = store.channel(channel) else {
        return String::new();
    };
    match &channel.user {
        Some(user) => {
            let handle = store.user(user).map(|user| user.handle.clone());
            format!("@{}", handle.unwrap_or_default())
        }
        None => format!("#{}", channel.name),
    }
}

/// The start of a search in one conversation.
pub fn scope(s: &State, channel: &Id) -> String {
    format!("in:{} ", place(s, channel))
}

pub fn open(s: &mut State, query: &str, tx: &mut Tx) {
    // Another search from the results keeps what the user chose there.
    let here = s.page == Page::Search;
    let sort = if here { s.search.sort } else { Sort::first(s) };
    let same = here && words(query) == words(&s.search.query);
    let (people, places) = if same {
        let ui = &mut s.search;
        (
            std::mem::take(&mut ui.people),
            std::mem::take(&mut ui.places),
        )
    } else {
        Default::default()
    };
    s.search = Ui {
        people,
        places,
        query: query.to_owned(),
        tab: if here { s.search.tab } else { Tab::default() },
        sort,
        exact: s.search.exact && here,
        page: 1,
        pages: 1,
        load: Load::Loading,
        files: files::List::loading(),
        ..Ui::default()
    };
    s.prefs.searches.retain(|known| known != query);
    s.prefs.searches.insert(0, query.to_owned());
    s.prefs.searches.truncate(REMEMBERED);
    ask(s, 1);
    ask_files(s);
    let words = words(query);
    if words.len() > 1 {
        s.send(Cmd::FindUsers {
            query: words.clone(),
        });
        s.send(Cmd::FindChannels { query: words });
    }
    if s.page != Page::Search {
        s.go(Page::Search, tx);
    }
}

/// Searches files.
pub fn open_files(s: &mut State, query: &str, tx: &mut Tx) {
    open(s, query, tx);
    s.search.tab = Tab::Files;
}

/// What a search leaves out besides its words.
fn only(s: &State) -> Vec<(&'static str, String)> {
    let store = s.store();
    let mut only: Vec<_> = [NO_BOTS, MY_CHANNELS]
        .into_iter()
        .filter(|name| store.pref_on(name, false))
        .map(|name| (name, "1".to_owned()))
        .collect();
    if s.search.exact {
        only.push(("search_exact_matches_only", "1".to_owned()));
        only.push(("query_rewrite_disabled", "0".to_owned()));
    }
    only
}

fn ask(s: &mut State, page: u32) {
    let (sort, direction) = s.search.sort.params();
    s.search.asking = Some(page);
    s.send(Cmd::Search {
        query: s.search.query.clone(),
        page,
        sort,
        direction,
        only: only(s),
    });
}

fn ask_files(s: &mut State) {
    let (sort, direction) = s.search.sort.params();
    let query = s.search.query.clone();
    let mut params = vec![
        ("module", "files".to_owned()),
        ("query", query.clone()),
        ("count", "60".into()),
        ("sort", sort.into()),
        ("sort_dir", direction.into()),
        ("search_context", "desktop_files_tab".into()),
    ];
    params.extend(only(s));
    s.ask("search.modules.files", params, move |s, result, _| {
        if s.search.query == query {
            s.search.files.land(result);
        }
    });
}

/// Searches again for the same words, after something else changed.
fn again(s: &mut State, tx: &mut Tx) {
    let query = s.search.query.clone();
    open(s, &query, tx);
}

/// Adds messages with a reaction to the search. `mine` is for a reaction of the user.
pub fn with_reaction(s: &mut State, name: &str, mine: bool, tx: &mut Tx) {
    let filter = reaction(name, mine);
    if !has(&s.search.query, &filter) {
        toggle(s, Of::Results, &filter, tx);
    }
}

/// A search answer arrived.
pub fn landed(s: &mut State, event: &Event) {
    let Event::Search {
        query,
        page,
        result,
    } = event
    else {
        return;
    };
    if *query != s.search.query {
        return;
    }
    let asked = s.search.asking.take();
    // An answer to a page that the user no longer waits for leaves what is here alone.
    if asked.is_some_and(|asked| asked != *page) {
        return;
    }
    match result {
        Ok(found) => {
            if *page == 1 {
                s.search.whole.clear();
            }
            let hidden = s.store().pref_text("search_exclude_channels").to_owned();
            let hits = found.hits.iter().cloned();
            let shown = hits.filter(|hit| !hidden.split(',').any(|id| id == &*hit.channel));
            s.search.hits.clear();
            s.search.hits.extend(shown);
            let ui = &mut s.search;
            for hit in &ui.hits {
                let author = hit.message.user.as_ref();
                for (list, id) in [
                    (&mut ui.people, author),
                    (&mut ui.places, Some(&hit.channel)),
                ] {
                    if let Some(id) = id
                        && list.len() < OFFERED
                        && !list.contains(id)
                    {
                        list.push(id.clone());
                    }
                }
            }
            s.store_mut().keep_found(s.search.hits.iter());
            s.search.total = found.total;
            s.search.page = *page;
            s.search.pages = found.pages.max(1);
            s.search.load = Load::Ready;
        }
        // The results that are here stay.
        Err(error) if *page == 1 => s.search.load = Load::Failed(error.clone()),
        Err(_) => {}
    }
}

// ---- filters ----

/// The words that a search uses to narrow itself down.
const DATES: [&str; 4] = ["on:", "after:", "before:", "during:"];
const ALL: [&str; 13] = [
    "from:", "in:", "with:", "to:", "on:", "after:", "before:", "during:", "has:", "is:", "hasmy:",
    "type:", "creator:",
];

fn is_part(word: &str, names: &[&str]) -> bool {
    names.iter().any(|name| word.starts_with(name))
}

/// The search without its filters.
pub fn words(query: &str) -> String {
    let words = query.split_whitespace().filter(|word| !is_part(word, &ALL));
    words.collect::<Vec<_>>().join(" ")
}

/// The words in a text that begin with a word of the search.
pub fn matches(query: &str, text: &str) -> Vec<Range<usize>> {
    let words = words(query).to_lowercase();
    let wanted: Vec<&str> = words
        .split_whitespace()
        .filter(|word| !word.starts_with('-'))
        .flat_map(|word| word.split(|c: char| !c.is_alphanumeric()))
        .filter(|word| !word.is_empty())
        .collect();
    let mut found = Vec::new();
    let mut at = 0;
    for piece in text.split_inclusive(|c: char| !c.is_alphanumeric()) {
        let word = piece.trim_end_matches(|c: char| !c.is_alphanumeric());
        let lower = word.to_lowercase();
        if wanted.iter().any(|wanted| lower.starts_with(wanted)) {
            found.push(at..at + word.len());
        }
        at += piece.len();
    }
    found
}

/// The filter of a kind that the search has now.
fn part<'a>(query: &'a str, names: &[&str]) -> Option<&'a str> {
    query.split_whitespace().find(|word| is_part(word, names))
}

/// The search with one filter in place of others of its kind.
fn with(query: &str, names: &[&str], filter: &str) -> String {
    let rest = query
        .split_whitespace()
        .filter(|word| !is_part(word, names));
    let filter = Some(filter).filter(|filter| !filter.is_empty());
    rest.chain(filter).collect::<Vec<_>>().join(" ")
}

/// Whose filters a menu changes.
#[derive(Clone, Copy, PartialEq)]
pub enum Of {
    Results,
    Files,
    Huddles,
}

impl Of {
    fn query(self, s: &State) -> &str {
        match self {
            Self::Results => &s.search.query,
            Self::Files => s.files_page.filters(),
            Self::Huddles => s.huddles.filters(),
        }
    }

    fn change(self, s: &mut State, query: &str, tx: &mut Tx) {
        match self {
            Self::Results => open(s, query, tx),
            Self::Files => files::filter(s, query),
            Self::Huddles => huddles_page::filter(s, query),
        }
    }
}

pub fn has(query: &str, filter: &str) -> bool {
    query.split_whitespace().any(|word| word == filter)
}

/// The search with one more filter, or without it where it is there.
pub fn flipped(query: &str, filter: &str) -> String {
    let mut words: Vec<&str> = query.split_whitespace().collect();
    if has(query, filter) {
        words.retain(|word| *word != filter);
    } else {
        words.push(filter);
    }
    words.join(" ")
}

fn toggle(s: &mut State, of: Of, filter: &str, tx: &mut Tx) {
    let query = flipped(of.query(s), filter);
    of.change(s, &query, tx);
}

/// A checkbox for one filter.
fn tick(s: &State, of: Of, label: impl Into<String>, filter: impl Into<String>) -> Item {
    let filter = filter.into();
    let on = has(of.query(s), &filter);
    Item::plain(label, move |s, tx| toggle(s, of, &filter, tx)).tick(on)
}

/// Opens the search window to type the rest of a filter.
fn ask_more(label: &str, name: &'static str) -> Row {
    Item::plain(label, move |s, tx| {
        let query = with(&s.search.query, &[name], name);
        switcher::open_search(s, &query, tx);
    })
    .into()
}

/// The user's own name in a filter.
pub fn me(s: &State) -> String {
    let store = s.store();
    let me = store.user(&store.me);
    me.map_or_else(String::new, |me| format!("@{}", me.handle))
}

/// The people of the results, the last conversations and the search itself.
pub fn people_rows(s: &State, of: Of, name: &'static str) -> Vec<Row> {
    let words = s.menus.find().trim_start_matches('@').to_lowercase();
    if !words.is_empty() {
        let mut found = switcher::matching(s, &words, |it| matches!(it, Target::User(_)));
        found.truncate(OFFERED + 1);
        let store = s.store();
        let rows = found.iter().filter_map(|it| match it {
            Target::User(id) => store.user(id),
            Target::Channel(_) => None,
        });
        let rows = rows.map(|user| {
            let item = tick(s, of, user.name(), format!("{name}@{}", user.handle));
            item.user(user.id.clone()).into()
        });
        return or_nothing(rows.collect());
    }
    let mut rows = Vec::new();
    let own = if name == "from:" { "me".into() } else { me(s) };
    let you = s.store().me.clone();
    let you = tick(s, of, "You", format!("{name}{own}")).user(you);
    rows.push(you.into());
    let mut people: Vec<(Id, String, String)> = Vec::new();
    {
        let store = s.store();
        let mut add = |user: &Id| {
            if let Some(user) = store.user(user)
                && user.id != store.me
                && people.len() < OFFERED + 1
                && !people.iter().any(|(id, ..)| *id == user.id)
            {
                people.push((user.id.clone(), user.handle.clone(), user.name().to_owned()));
            }
        };
        let picked = of.query(s).split_whitespace();
        for handle in picked.filter_map(|word| word.strip_prefix(name)?.strip_prefix('@')) {
            if let Some(user) = store.users().find(|user| user.handle == handle) {
                add(&user.id);
            }
        }
        match of {
            Of::Results => s.search.people.iter().for_each(&mut add),
            Of::Files => s.files_page.owners().for_each(&mut add),
            Of::Huddles => s.huddles.people().for_each(&mut add),
        }
        for channel in s.recent.iter().filter_map(|id| store.channel(id)) {
            channel.user.iter().for_each(&mut add);
        }
    }
    for (id, handle, label) in people {
        let item = tick(s, of, label, format!("{name}@{handle}"));
        rows.push(item.user(id).into());
    }
    if of == Of::Results && name != "from:" {
        rows.push(Row::Line);
        rows.push(ask_more("Someone else…", name));
    }
    rows
}

/// Says so where a menu has no line for what the user typed.
pub fn or_nothing(rows: Vec<Row>) -> Vec<Row> {
    if rows.is_empty() {
        vec![Row::Heading("Nothing found".into())]
    } else {
        rows
    }
}

pub fn in_rows(s: &State, of: Of) -> Vec<Row> {
    let words = s.menus.find().trim_start_matches('#').to_lowercase();
    let line = |channel: &Id| -> Row {
        let filter = format!("in:{}", place(s, channel));
        tick(s, of, ui::place_name(s, channel), filter).into()
    };
    if !words.is_empty() {
        let mut found = switcher::matching(s, &words, |it| matches!(it, Target::Channel(_)));
        found.truncate(OFFERED + 1);
        let rows = found.iter().filter_map(|it| match it {
            Target::Channel(id) => Some(line(id)),
            Target::User(_) => None,
        });
        return or_nothing(rows.collect());
    }
    let picked: Vec<Id> = {
        let store = s.store();
        let words = of.query(s).split_whitespace();
        let names = words.filter_map(|word| word.strip_prefix("in:#"));
        names
            .filter_map(|name| store.channels().find(|channel| channel.name == name))
            .map(|channel| channel.id.clone())
            .collect()
    };
    let found: Vec<&Id> = match of {
        Of::Results => s.search.places.iter().collect(),
        Of::Files => Vec::new(),
        Of::Huddles => s.huddles.places().collect(),
    };
    let mut seen: Vec<Id> = Vec::new();
    for channel in picked.iter().chain(found).chain(&s.recent) {
        if seen.len() < OFFERED + 1
            && !seen.contains(channel)
            && s.store().channel(channel).is_some()
        {
            seen.push(channel.clone());
        }
    }
    seen.iter().map(line).collect()
}

/// The day `back` days ago, as filters write it.
fn day(back: i64) -> String {
    date(times::day_of(times::now()) - back)
}

/// A day as a filter has it.
pub fn date(day: i64) -> String {
    let (year, month, day) = times::date(day);
    format!("{year}-{month:02}-{day:02}")
}

/// Slack leaves the day itself out.
pub fn last_week() -> String {
    format!("after:{}", day(8))
}

pub fn date_rows(s: &State, of: Of) -> Vec<Row> {
    let choice = |label: &str, filter: String| {
        let on = part(of.query(s), &DATES).unwrap_or_default() == filter;
        Item::plain(label, move |s, tx| {
            let query = with(of.query(s), &DATES, &filter);
            of.change(s, &query, tx);
        })
        .checked(on)
        .into()
    };
    let mut rows = vec![
        choice("Any time", String::new()),
        choice("Today", format!("on:{}", day(0))),
        choice("Yesterday", format!("on:{}", day(1))),
        choice("Last 7 days", last_week()),
        choice("Last 30 days", format!("after:{}", day(31))),
        choice("Last 3 months", format!("after:{}", day(91))),
        choice("Last 12 months", format!("after:{}", day(366))),
    ];
    if of == Of::Results {
        rows.extend([
            Row::Line,
            ask_more("On a date…", "on:"),
            ask_more("Before a date…", "before:"),
            ask_more("After a date…", "after:"),
        ]);
    }
    rows
}

/// Slack's words for the kinds of files in a search.
pub const TYPES: [(&str, &str); 12] = [
    ("Lists", "lists"),
    ("Canvases & Posts", "canvases"),
    ("Documents", "documents"),
    ("Emails", "emails"),
    ("Images", "images"),
    ("PDFs", "pdfs"),
    ("Presentations", "presentations"),
    ("Snippets", "snippets"),
    ("Spreadsheets", "spreadsheets"),
    ("Audio", "audio"),
    ("Videos", "videos"),
    ("Huddle AI Notes", "huddle_notes"),
];

fn type_rows(s: &State) -> Vec<Row> {
    let rows =
        TYPES.map(|(label, kind)| tick(s, Of::Results, label, format!("type:{kind}")).into());
    rows.into()
}

fn reaction(name: &str, mine: bool) -> String {
    format!("{}::{name}:", if mine { "hasmy" } else { "has" })
}

fn reaction_rows(s: &State) -> Vec<Row> {
    let usual = emoji_picker::frequent(&s.store(), 3);
    let mut rows = Vec::new();
    for mine in [true, false] {
        if !mine {
            rows.push(Row::Line);
            rows.push(Row::Heading("From anyone".into()));
        }
        let start = if mine { "hasmy::" } else { "has::" };
        let words = s.search.query.split_whitespace();
        let picked = words.filter_map(|word| word.strip_prefix(start)?.strip_suffix(':'));
        let mut names: Vec<String> = picked.map(str::to_owned).collect();
        names.extend(
            usual
                .iter()
                .filter(|name| !names.contains(name))
                .cloned()
                .collect::<Vec<_>>(),
        );
        rows.extend(names.iter().map(|name| {
            let glyph = ruck_slack::emoji::unicode(name);
            let label =
                glyph.map_or_else(|| format!(":{name}:"), |glyph| format!("{glyph}  :{name}:"));
            tick(s, Of::Results, label, reaction(name, mine)).into()
        }));
        rows.push(
            Item::plain("More reactions", move |s, tx| {
                emoji_picker::open(s, emoji_picker::Target::Search { mine }, "filter-more", tx);
            })
            .into(),
        );
    }
    rows
}

/// How many of these filters the search has, for the end of a line.
fn many(s: &State, names: &[&str]) -> String {
    let words = s.search.query.split_whitespace();
    match words.filter(|word| is_part(word, names)).count() {
        0 => String::new(),
        count => count.to_string(),
    }
}

fn more_rows(s: &State) -> Vec<Row> {
    let saved = |label: &str, name: &'static str| {
        let on = s.store().pref_on(name, false);
        Item::plain(label, move |s, tx| {
            settings::set(s, name, if on { "false" } else { "true" });
            again(s, tx);
        })
        .tick(on)
    };
    let mut rows = vec![
        Row::Heading("Saved preferences".into()),
        saved("Exclude bot messages", NO_BOTS).into(),
        saved("Only my channels", MY_CHANNELS).into(),
        Row::Line,
    ];
    let dates = Item::more("Date", |s| date_rows(s, Of::Results))
        .icon(Icon::Calendar)
        .keys(
            part(&s.search.query, &DATES)
                .map_or("", |part| part.split_once(':').map_or("", |(_, date)| date)),
        );
    let types = Item::more("File type", type_rows)
        .icon(Icon::File)
        .keys(many(s, &["type:"]));
    let exact = Item::plain("Exact matches only", |s, tx| {
        s.search.exact = !s.search.exact;
        again(s, tx);
    });
    let holds = |s: &State| {
        let rows = [
            ("File", "has:file"),
            ("Link", "has:link"),
            ("Action", "has:action"),
        ];
        rows.map(|(label, filter)| tick(s, Of::Results, label, filter).into())
            .into()
    };
    let is = |s: &State| {
        let rows = [
            ("A direct message", "is:dm"),
            ("In a thread", "is:thread"),
            ("Saved", "is:saved"),
            ("Pinned", "has:pin"),
            ("In Activity", "in:activity"),
        ];
        rows.map(|(label, filter)| tick(s, Of::Results, label, filter).into())
            .into()
    };
    rows.extend([
        Row::Heading("Results".into()),
        exact.tick(s.search.exact).into(),
        Row::Line,
        Item::more("With people", |s| people_rows(s, Of::Results, "with:"))
            .icon(Icon::Person)
            .keys(many(s, &["with:"]))
            .into(),
        Item::more("Message has", holds)
            .icon(Icon::Bubble)
            .keys(many(s, &["has:file", "has:link", "has:action"]))
            .into(),
        Item::more("Message is", is)
            .icon(Icon::Bubble)
            .keys(many(s, &["is:", "has:pin", "in:activity"]))
            .into(),
        dates.into(),
        types.into(),
        Item::more("Reactions", reaction_rows)
            .icon(Icon::Smile)
            .keys(many(s, &["hasmy:", "has::"]))
            .into(),
    ]);
    rows
}

/// A chip that opens a menu.
fn menu_chip(
    key: &'static str,
    icon: Option<Icon>,
    label: &str,
    on: bool,
    rows: impl Fn(&State) -> Vec<Row> + Copy + 'static,
) -> El {
    ui::chip(key, icon, label, on, true).on_press(move |s: &mut State, tx: &mut Tx| {
        menus::show_ticks(s, rows, key, Align::Start, tx);
    })
}

/// The chip of a filter that can have more than one value.
pub fn many_chip(
    s: &State,
    of: Of,
    key: &'static str,
    icon: Option<Icon>,
    (label, name): (&str, &'static str),
    hint: Option<&'static str>,
    rows: fn(&State) -> Vec<Row>,
) -> El {
    let words = of.query(s).split_whitespace();
    let mut now = words.filter_map(|word| word.strip_prefix(name));
    let label = match (now.next(), now.count()) {
        (None, _) => label.to_owned(),
        (Some(one), 0) => format!("{label}: {one}"),
        (Some(_), more) => format!("{label}: {}", more + 1),
    };
    let on = of
        .query(s)
        .split_whitespace()
        .any(|word| is_part(word, &[name]));
    ui::chip(key, icon, &label, on, true).on_press(move |s: &mut State, tx: &mut Tx| match hint {
        Some(hint) => menus::show_find(s, rows, key, Align::Start, hint, tx),
        None => menus::show_ticks(s, rows, key, Align::Start, tx),
    })
}

// ---- the page ----

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let ui = &s.search;
    let title = row()
        .w_full()
        .h(56.0)
        .px(26.0)
        .gap(5.0)
        .center_y()
        .child(
            text(if words(&ui.query).is_empty() {
                "Results"
            } else {
                "Results for:"
            })
            .font(theme::SUBTITLE)
            .color(theme::muted()),
        )
        .child(
            text(words(&ui.query))
                .role("heading")
                .font(theme::TITLE)
                .color(theme::text())
                .shrink()
                .truncate(),
        );
    let page = col()
        .key("search")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(title)
        .child(filters(s))
        .child(order(s));
    match ui.tab {
        Tab::Messages => messages(s, page),
        Tab::Files => page.child(
            ui::scroller("found-files")
                .grow(1.0)
                .px(26.0)
                .pb(16.0)
                .child(ui.files.cards(
                    s,
                    "Nothing turned up",
                    "Use other words, or remove a filter.",
                )),
        ),
        Tab::People | Tab::Channels => {
            let list = found(s, ui.tab);
            if list.is_empty() {
                return page.child(ui::notice(
                    Icon::Search,
                    "Nothing turned up",
                    "Check the spelling of the name.",
                ));
            }
            let rows = list.iter().enumerate().map(|(at, target)| match target {
                Target::User(id) => details::person(s, id).px(20.0),
                Target::Channel(id) => directory::channel(s, id, at == 0),
            });
            page.child(
                ui::scroller("found-names")
                    .grow(1.0)
                    .px(6.0)
                    .pb(8.0)
                    .children(rows),
            )
        }
    }
}

/// `980`, or `5.4k`.
fn short(count: usize) -> String {
    if count < 1000 {
        count.to_string()
    } else {
        format!("{:.1}k", count as f64 / 1000.0)
    }
}

/// How many results a kind has, where that is known.
fn count(s: &State, tab: Tab) -> Option<usize> {
    match tab {
        Tab::Messages => s.search.found(),
        Tab::Files => s.search.files.count(),
        Tab::People | Tab::Channels => Some(found(s, tab).len()),
    }
}

/// The people or channels whose names match the words of the search.
fn found(s: &State, tab: Tab) -> Vec<Target> {
    let query = words(&s.search.query).to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let people = tab == Tab::People;
    let found = switcher::matching(s, &query, |target| match target {
        Target::User(_) => people,
        Target::Channel(id) => {
            let store = s.store();
            let person = store.channel(id).map(|channel| channel.user.is_some());
            person == Some(people)
        }
    });
    // A person with an open conversation is a person here.
    found
        .into_iter()
        .map(|target| {
            let user = match &target {
                Target::Channel(id) if people => {
                    let store = s.store();
                    store.channel(id).and_then(|channel| channel.user.clone())
                }
                _ => None,
            };
            user.map_or(target, Target::User)
        })
        .collect()
}

fn filters(s: &State) -> El {
    let query = &s.search.query;
    let now = s.search.tab;
    let kinds = move |s: &State| {
        let rows = Tab::ALL.map(|tab| {
            Item::plain(tab.label(), move |s, _| s.search.tab = tab)
                .icon(tab.icon())
                .keys(count(s, tab).map_or_else(String::new, short))
                .checked(s.search.tab == tab)
                .into()
        });
        rows.into()
    };
    let line = row()
        .w_full()
        .px(26.0)
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(menu_chip(
            "search-kind",
            Some(now.icon()),
            now.label(),
            false,
            kinds,
        ));
    if matches!(now, Tab::People | Tab::Channels) {
        return line;
    }
    let from = |s: &State| people_rows(s, Of::Results, "from:");
    let inside = |s: &State| in_rows(s, Of::Results);
    let people = Some(Icon::Person);
    let line = line
        .child(many_chip(
            s,
            Of::Results,
            "filter-from",
            people,
            ("From", "from:"),
            Some("Ex. Zoe Maxwell"),
            from,
        ))
        .child(many_chip(
            s,
            Of::Results,
            "filter-in",
            Some(Icon::Hash),
            ("In", "in:"),
            Some("Ex. #project-unicorn"),
            inside,
        ));
    let flag = |key: &'static str, icon: Icon, label: &str, filter: String| {
        ui::chip(key, Some(icon), label, has(query, &filter), false)
            .on_press(move |s: &mut State, tx: &mut Tx| toggle(s, Of::Results, &filter, tx))
    };
    let line = if now == Tab::Messages {
        let week = last_week();
        let last = ui::chip(
            "filter-week",
            Some(Icon::Calendar),
            "Last 7 days",
            has(query, &week),
            false,
        );
        let mine = format!("with:{}", me(s));
        line.child(el().w(1.0).h(24.0).mx(3.0).fill(theme::border()))
            .child(flag("filter-me", Icon::Person, "Includes me", mine))
            .child(flag(
                "filter-link",
                Icon::Link,
                "Has a link",
                "has:link".into(),
            ))
            .child(flag(
                "filter-thread",
                Icon::Thread,
                "Threads only",
                "is:thread".into(),
            ))
            .child(last.on_press(move |s: &mut State, tx: &mut Tx| {
                let gone = has(&s.search.query, &week);
                let query = with(&s.search.query, &DATES, if gone { "" } else { &week });
                open(s, &query, tx);
            }))
            .child(menu_chip(
                "filter-more",
                Some(Icon::Filter),
                "More",
                false,
                more_rows,
            ))
    } else {
        let mine = s.store().pref_on(MY_CHANNELS, false);
        let date = part(query, &DATES).is_some();
        let dates = |s: &State| date_rows(s, Of::Results);
        line.child(many_chip(
            s,
            Of::Results,
            "filter-type",
            None,
            ("File type", "type:"),
            None,
            type_rows,
        ))
        .child(menu_chip("filter-date", None, "Date", date, dates))
        .child(
            ui::chip("filter-mine", None, "Only my channels", mine, false).on_press(
                move |s: &mut State, tx: &mut Tx| {
                    settings::set(s, MY_CHANNELS, if mine { "false" } else { "true" });
                    again(s, tx);
                },
            ),
        )
    };
    let changed = *query != words(query) || s.search.exact;
    line.children(changed.then(|| {
        ui::link("filter-reset", "Reset").on_press(|s: &mut State, tx: &mut Tx| {
            s.search.exact = false;
            let query = words(&s.search.query);
            open(s, &query, tx);
        })
    }))
}

/// The line that says in which order the results are, and how many there are.
fn order(s: &State) -> El {
    let quiet = |label: String| text(label).font(theme::LABEL).color(theme::muted());
    let place = col().w_full().px(26.0).pt(10.0).pb(12.0).gap(3.0);
    let count = count(s, s.search.tab).filter(|count| *count > 0);
    let count = count.map(|count| quiet(ui::count(count, "result")));
    if matches!(s.search.tab, Tab::People | Tab::Channels) {
        return place.children(count);
    }
    let label = |sort: Sort| match sort {
        Sort::Relevant => "Most relevant (default)",
        sort => sort.label(),
    };
    let button = row()
        .key("search-sort")
        .role("button")
        .label(format!("Sorted by {}", label(s.search.sort)))
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .gap(4.0)
        .center_y()
        .child(
            text(label(s.search.sort))
                .font(theme::LABEL_BOLD)
                .color(theme::link()),
        )
        .child(Icon::Down.el(14.0, theme::link()))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let rows = Sort::ALL.map(|sort| {
                Item::plain(label(sort), move |s, tx| {
                    settings::set(s, LAST_SORT, sort.name());
                    s.search.sort = sort;
                    again(s, tx);
                })
                .checked(s.search.sort == sort)
                .into()
            });
            menus::show(s, rows.into(), [0.0; 2], tx);
            menus::beside(s, "search-sort", Side::Bottom, Align::Start);
        });
    let line = row()
        .gap(4.0)
        .center_y()
        .child(quiet("Sorted by".into()))
        .child(button);
    place.child(line).children(count)
}

fn messages(s: &State, page: El) -> El {
    let ui = &s.search;
    match &ui.load {
        Load::Empty | Load::Loading => page.child(ui::loading("Searching")),
        Load::Failed(error) => page.child(
            ui::notice(Icon::Offline, "The search did not work", &error.to_string()).child(
                ui::button("retry", "Try again", ui::Look::Plain)
                    .mt(12.0)
                    .on_press(|s: &mut State| {
                        s.search.load = Load::Loading;
                        ask(s, 1);
                    }),
            ),
        ),
        Load::Ready if ui.hits.is_empty() => page.child(ui::notice(
            Icon::Search,
            "Nothing turned up",
            "You may want to use other words, check the spelling, or remove a filter.",
        )),
        Load::Ready => {
            let cards = ui.hits.iter();
            page.child(
                ui::scroller("results")
                    .grow(1.0)
                    .px(26.0)
                    .pb(24.0)
                    .gap(8.0)
                    .children(
                        cards.map(|hit| card(s, &hit.channel, &hit.channel_name, &hit.message)),
                    )
                    .children((ui.pages > 1).then(|| pages_nav(s, ui.page, ui.pages))),
            )
        }
    }
}

/// Turns to another page of results.
fn turn_to(s: &mut State, page: u32, tx: &mut Tx) {
    if s.search.asking.is_some() || page == s.search.page || page < 1 || page > s.search.pages {
        return;
    }
    ask(s, page);
    tx.scroll_to_instant("results", 0.0, 0.0);
}

/// The pages to offer, with `None` for a gap between them.
fn page_numbers(page: u32, pages: u32) -> Vec<Option<u32>> {
    if pages <= 7 {
        return (1..=pages).map(Some).collect();
    }
    let (from, to) = if page <= 4 {
        (2, 5)
    } else if page >= pages - 3 {
        (pages - 4, pages - 1)
    } else {
        (page - 1, page + 1)
    };
    let mut out = vec![Some(1)];
    if from > 2 {
        out.push(None);
    }
    out.extend((from..=to).map(Some));
    if to + 1 < pages {
        out.push(None);
    }
    out.push(Some(pages));
    out
}

/// The numbered pages under the results.
fn pages_nav(s: &State, page: u32, pages: u32) -> El {
    let arrow = |key: &'static str, label: &'static str, icon: Icon, target: u32, on: bool| {
        let button = ui::icon_button(key, label, icon);
        if on && s.search.asking.is_none() {
            button.on_press(move |s: &mut State, tx: &mut Tx| turn_to(s, target, tx))
        } else {
            button.disabled(true).opacity(0.4)
        }
    };
    let numbers = page_numbers(page, pages)
        .into_iter()
        .map(|number| match number {
            None => text("…").font(theme::LABEL).color(theme::faint()).px(4.0),
            Some(n) if n == page => el()
                .key(format!("page-{n}"))
                .role("button")
                .label(format!("Page {n}"))
                .a11y_selected(true)
                .focusable(true)
                .press_on_return()
                .size(32.0, 32.0)
                .center()
                .radius(6.0)
                .fill(theme::selected())
                .child(
                    text(n.to_string())
                        .font(theme::LABEL_BOLD)
                        .color(theme::on_color()),
                ),
            Some(n) => el()
                .key(format!("page-{n}"))
                .role("button")
                .label(format!("Page {n}"))
                .focusable(true)
                .press_on_return()
                .cursor(rune::Cursor::Pointer)
                .size(32.0, 32.0)
                .center()
                .radius(6.0)
                .hover_fill(theme::hover())
                .press_fill(theme::press())
                .child(text(n.to_string()).font(theme::LABEL).color(theme::muted()))
                .on_press(move |s: &mut State, tx: &mut Tx| turn_to(s, n, tx)),
        });
    row()
        .key("search-pages")
        .w_full()
        .justify_center()
        .center_y()
        .gap(4.0)
        .pt(8.0)
        .child(arrow(
            "page-prev",
            "Previous page",
            Icon::Left,
            page.saturating_sub(1),
            page > 1,
        ))
        .children(numbers)
        .child(arrow(
            "page-next",
            "Next page",
            Icon::Right,
            page + 1,
            page < pages,
        ))
}

/// The tallest a long result is while it is not open: five lines.
const SHORT: f32 = 116.0;

/// About how many lines a message takes in a result.
fn lines(content: &Body) -> usize {
    let words = |items: &[Inline]| {
        let text = ruck_slack::body::plain_text(&[Block::Text(items.to_vec())], |_| "name".into());
        text.split('\n').map(|line| 1 + line.len() / 140).sum()
    };
    let block = |block: &Block| match block {
        Block::Text(items) | Block::Quote(items) | Block::Heading { items, .. } => words(items),
        Block::Code(code) => 1 + code.lines().count(),
        Block::List { items, .. } => items.iter().map(|item| words(item)).sum(),
        Block::Header(..) | Block::Divider | Block::Context { .. } => 1,
        Block::Table(rows) => 1 + 2 * rows.len(),
        Block::Image { .. } | Block::Video(_) | Block::Cards(_) => 10,
        _ => 2,
    };
    content.iter().map(block).sum()
}

/// A message in a list that is not its conversation: where it is, who wrote it and when.
/// `name` is what Slack calls the channel, for one that the store does not know.
pub fn card(s: &State, channel: &Id, name: &str, message: &Message) -> El {
    let ts = message.ts;
    let found = s.page == Page::Search;
    // The store hears what changes after the search.
    let now = s.store().message(channel, ts).filter(|_| found).cloned();
    let message = now.as_deref().unwrap_or(message);
    let thread = message.thread_ts.filter(|root| *root != ts);
    let starts = found && thread.is_none() && message.reply_count > 0;
    let user = message.user.as_ref();
    let profile = user.and_then(|user| s.store().user(user).cloned());
    let mine = user == Some(&s.store().me);
    let place = {
        let known = s.store().channel(channel).cloned();
        match known {
            Some(known) if known.user.is_some() && !mine => "Direct Message with you".into(),
            Some(known) if known.user.is_some() => {
                format!("Direct Message with {}", s.channel_name(channel))
            }
            Some(known) if known.kind == ChannelKind::Private || known.is_dm() => {
                s.channel_name(channel).to_string()
            }
            Some(_) => format!("# {}", s.channel_name(channel)),
            None if !mine && (name.is_empty() || channel.starts_with('D')) => {
                "Direct Message with you".into()
            }
            // Slack names a direct message by the ID of the person.
            None if s.store().user(name).is_some() => {
                format!("Direct Message with {}", s.user_name(&Id::new(name)))
            }
            None if name.is_empty() => "Direct Message".into(),
            None => format!("# {name}"),
        }
    };
    let place = match thread {
        Some(_) => format!("Thread in {place}"),
        None => place,
    };
    let author = ui::author(s, message);
    let is_app = user.is_none_or(|user| &**user != "USLACKBOT")
        && (message.bot_id.is_some() || profile.as_ref().is_some_and(|user| user.is_bot));
    let status = profile.as_ref().map(|user| user.status_emoji.clone());
    let quiet = |words: String| text(words).font(theme::LABEL).color(theme::muted());
    let when = when::short(ts.secs(), s.store().prefs.hours_24);
    let head = row()
        .w_full()
        .gap(5.0)
        .center_y()
        .child(text(author.clone()).font(theme::NAME).color(theme::text()))
        .children(is_app.then(|| ui::app_mark(message.is_workflow)))
        .children(
            status
                .filter(|emoji| !emoji.is_empty() && !is_app)
                .map(|emoji| body::emoji(s, &emoji, 16.0)),
        )
        .child(quiet(place.clone()).shrink().truncate())
        .child(rune::spacer())
        .child(quiet(when));
    let paint = Paint {
        found,
        host: Some(Host::Message(channel, message)),
        ..Paint::default()
    };
    let whole = !found || s.search.whole.contains(&(channel.clone(), ts));
    let mut content = col().grow(1.0).shrink().child(head);
    let words = body::draw(s, &message.body, paint);
    if whole || lines(&message.body) <= 5 {
        content = content.children(words);
    } else {
        let fill = theme::raised();
        let fade = el()
            .pin(Some(0.0), None, Some(0.0), Some(0.0))
            .h(48.0)
            .inert()
            .linear_gradient(
                std::f32::consts::PI,
                [(0.0, theme::alpha(fill, 0.0)), (1.0, fill)],
            );
        content = content
            .child(
                col()
                    .w_full()
                    .max_h(SHORT)
                    .clip_rounded(0.0)
                    .children(words)
                    .child(fade),
            )
            .child(
                quiet("... Show more".into())
                    .key(format!("whole-{channel}-{ts}"))
                    .role("button")
                    .label("Show more")
                    .focusable(true)
                    .press_on_return()
                    .cursor(rune::Cursor::Pointer)
                    .self_start()
                    .pl(4.0)
                    .mt(6.0)
                    .on_press(show_whole(channel, ts)),
            );
    }
    // A message without words is only what hangs on it.
    if whole || message.body.is_empty() {
        content = content.children(row_parts::attached(s, channel, message));
    }
    if found {
        if !message.reactions.is_empty() {
            let place = format!("result-{channel}-");
            content = content.child(reactions::view(s, &place, channel, message));
        }
        content = content.children(pills(channel, message, whole));
        if starts {
            let known = s.store().linked(channel, ts).flatten();
            let known = known.filter(|known| known.reply_count > 0);
            let open = channel.clone();
            content = content.child(
                row_parts::replies(s, known.as_deref().unwrap_or(message))
                    .mt(4.0)
                    .on_press(move |s: &mut State, tx: &mut Tx| s.open_start(&open, ts, tx)),
            );
        }
    }
    let open = channel.clone();
    row()
        .key(format!("result-{channel}-{ts}"))
        .role("link")
        .hover_group()
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .w_full()
        .radius(12.0)
        .border(1.0, theme::border())
        .fill(theme::raised())
        .px(16.0)
        .py(14.0)
        .gap(8.0)
        .items_start()
        .hover_border(theme::edge())
        .on_press(move |s: &mut State, tx: &mut Tx| match thread {
            Some(root) => s.open_reply(&open, root, ts, tx),
            None if starts => s.open_start(&open, ts, tx),
            None => s.open_message(&open, ts, tx),
        })
        .child(match &message.icon_url {
            Some(url) => ui::picture(&s.pictures, url, 36.0),
            None => ui::avatar(&s.pictures, profile.as_deref(), 36.0),
        })
        .child(content)
        .children(found.then(|| tools(channel, ts)))
}

fn show_whole(channel: &Id, ts: Ts) -> impl Fn(&mut State) + Clone + 'static {
    let key = (channel.clone(), ts);
    move |s| {
        s.search.whole.insert(key.clone());
    }
}

/// How many files a result has that it does not show.
fn pills(channel: &Id, message: &Message, whole: bool) -> Option<El> {
    let ts = message.ts;
    let pill = |key: &str, label: String| {
        row()
            .key(format!("{key}-{channel}-{ts}"))
            .role("button")
            .label(label.clone())
            .help(label)
            .focusable(true)
            .press_on_return()
            .cursor(rune::Cursor::Pointer)
            .h(24.0)
            .px(8.0)
            .gap(6.0)
            .center_y()
            .radius(12.0)
            .fill(theme::bg())
            .border(1.0, theme::border())
            .hover_border(theme::edge())
    };
    let number = |words: String| text(words).font(theme::LABEL).color(theme::faint());
    let mut out = Vec::new();
    let hanging = message.files.len() + message.attachments.len();
    if hanging > 0 && !whole {
        out.push(
            pill("hanging", ui::count(hanging, "attachment"))
                .child(Icon::Paperclip.el(14.0, theme::faint()))
                .child(number(hanging.to_string()))
                .on_press(show_whole(channel, ts)),
        );
    }
    (!out.is_empty()).then(|| {
        row()
            .w_full()
            .flex_wrap()
            .gap(8.0)
            .mt(8.0)
            .mb(4.0)
            .children(out)
    })
}

/// The buttons over a result under the pointer.
fn tools(channel: &Id, ts: Ts) -> El {
    let tool = |name: &str, label: &str, icon: Icon| {
        row_parts::tool(format!("{name}-{channel}-{ts}"), label).child(icon.el(18.0, theme::time()))
    };
    let (shared, home, more) = (channel.clone(), channel.clone(), channel.clone());
    let anchor = format!("result-more-{channel}-{ts}");
    row()
        .role("toolbar")
        .label("Message actions")
        .pin(None, Some(-1.0), Some(-1.0), None)
        .padding(5.0)
        .radius(12.0)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .cursor(rune::Cursor::Default)
        .group_opacity(0.0, 1.0)
        .child(tool("share", "Share message…", Icon::Forward).on_press(
            move |s: &mut State, tx: &mut Tx| {
                crate::composer::forward::open(s, &shared, ts, tx);
            },
        ))
        .child(tool("home", "Open in home", Icon::Home).on_press(
            move |s: &mut State, tx: &mut Tx| {
                s.tab = crate::state::Tab::Home;
                s.open_message(&home, ts, tx);
            },
        ))
        .child(tool("result-more", "More actions", Icon::More).on_press(
            move |s: &mut State, tx: &mut Tx| {
                menus::more_actions(s, &more, ts, anchor.clone(), tx);
            },
        ))
}

/// The results with the menu of filters open, for a picture of it.
pub fn scene(s: &mut State, tx: &mut Tx) {
    open(s, "the has:link", tx);
    menus::show_ticks(s, more_rows, "filter-more", Align::Start, tx);
}

#[cfg(test)]
mod tests {
    use super::{DATES, matches, page_numbers, part, with, words};

    #[test]
    fn pages_show_their_neighbours_and_the_ends() {
        assert_eq!(page_numbers(1, 1), [Some(1)]);
        assert_eq!(
            page_numbers(1, 5),
            [Some(1), Some(2), Some(3), Some(4), Some(5)]
        );
        assert_eq!(
            page_numbers(1, 135),
            [Some(1), Some(2), Some(3), Some(4), Some(5), None, Some(135)]
        );
        assert_eq!(
            page_numbers(70, 135),
            [Some(1), None, Some(69), Some(70), Some(71), None, Some(135)]
        );
        assert_eq!(
            page_numbers(135, 135),
            [
                Some(1),
                None,
                Some(131),
                Some(132),
                Some(133),
                Some(134),
                Some(135)
            ]
        );
    }

    #[test]
    fn a_filter_takes_the_place_of_the_one_before() {
        let query = "sky from:@rosa shader after:2026-01-02";
        assert_eq!(words(query), "sky shader");
        assert_eq!(part(query, &DATES), Some("after:2026-01-02"));
        let query = with(query, &DATES, "on:2026-03-04");
        assert_eq!(query, "sky from:@rosa shader on:2026-03-04");
        assert_eq!(with(&query, &["from:"], ""), "sky shader on:2026-03-04");
    }

    #[test]
    fn found_words_begin_with_a_searched_word() {
        let marked = |query, text: &'static str| -> Vec<&str> {
            let found = matches(query, text).into_iter();
            found.map(|range| &text[range]).collect()
        };
        let text = "Größe: Shaders, not a reshade (İ shade)";
        assert_eq!(marked("shade in:#code", text), ["Shaders", "shade"]);
        assert_eq!(marked("\"größe not\" -shade", text), ["Größe", "not"]);
        assert!(marked("from:@rosa", text).is_empty());
    }
}
