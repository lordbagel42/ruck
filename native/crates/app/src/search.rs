//! The page with search results.

use std::ops::Range;

use rune::{Align, Cx, El, Side, Tx, col, el, row, text};
use taut_slack::Id;
use taut_slack::engine::{Cmd, Event};
use taut_slack::model::{Message, SearchHit};
use taut_slack::store::Load;

use crate::icons::Icon;
use crate::menus::{self, Item, Row};
use crate::messages::body::{self, Paint};
use crate::state::{Page, State};
use crate::switcher::{self, Target};
use crate::{details, directory, files, theme, times, ui};

/// How many searches the search window offers again.
const REMEMBERED: usize = 10;

#[derive(Default)]
pub struct Ui {
    query: String,
    tab: Tab,
    sort: Sort,
    hits: Vec<SearchHit>,
    total: u32,
    pages: u32,
    load: Load,
    more: bool,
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
    let sort = Sort::first(s);
    s.search = Ui {
        query: query.to_owned(),
        // Another search from the results stays on the tab.
        tab: if s.page == Page::Search {
            s.search.tab
        } else {
            Tab::default()
        },
        sort,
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

fn ask(s: &State, page: u32) {
    let (sort, direction) = s.search.sort.params();
    s.send(Cmd::Search {
        query: s.search.query.clone(),
        page,
        sort,
        direction,
    });
}

fn ask_files(s: &mut State) {
    let (sort, direction) = s.search.sort.params();
    let query = s.search.query.clone();
    let params = vec![
        ("query", query.clone()),
        ("count", "60".into()),
        ("sort", sort.into()),
        ("sort_dir", direction.into()),
    ];
    s.ask("search.files", params, move |s, result, _| {
        if s.search.query == query {
            s.search.files.land(result.map(|mut found| {
                let files = found["files"]["matches"].take();
                serde_json::json!({"files": files})
            }));
        }
    });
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
    s.search.more = false;
    match result {
        Ok(found) => {
            if *page == 1 {
                s.search.hits.clear();
            }
            let hidden = s.store().pref_text("search_exclude_channels").to_owned();
            let hits = found.hits.iter().cloned();
            let shown = hits.filter(|hit| !hidden.split(',').any(|id| id == &*hit.channel));
            s.search.hits.extend(shown);
            s.search.total = found.total;
            s.search.pages = *page;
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
const HAS: [&str; 2] = ["has:", "is:"];
const ALL: [&str; 10] = [
    "from:", "in:", "with:", "to:", "on:", "after:", "before:", "during:", "has:", "is:",
];

fn is_part(word: &str, names: &[&str]) -> bool {
    names.iter().any(|name| word.starts_with(name))
}

/// The search without its filters.
fn words(query: &str) -> String {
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

fn choice(
    s: &State,
    label: impl Into<String>,
    names: &'static [&'static str],
    filter: impl Into<String>,
) -> Row {
    let filter = filter.into();
    let on = part(&s.search.query, names).unwrap_or_default() == filter;
    Item::plain(label, move |s, tx| {
        let query = with(&s.search.query, names, &filter);
        open(s, &query, tx);
    })
    .checked(on)
    .into()
}

/// Opens the search window to type the rest of a filter.
fn ask_more(label: &str, name: &'static str) -> Row {
    Item::plain(label, move |s, tx| {
        let query = with(&s.search.query, &[name], name);
        switcher::open_search(s, &query, tx);
    })
    .into()
}

fn from_rows(s: &State) -> Vec<Row> {
    let mut rows = vec![
        choice(s, "Anyone", &["from:"], ""),
        choice(s, "You", &["from:"], "from:me"),
    ];
    let mut seen: Vec<Id> = Vec::new();
    for user in s
        .search
        .hits
        .iter()
        .filter_map(|hit| hit.message.user.clone())
    {
        if seen.len() < 8 && !seen.contains(&user) && user != s.store().me {
            seen.push(user);
        }
    }
    for user in seen {
        let handle = s.store().user(&user).map(|user| user.handle.clone());
        if let Some(handle) = handle {
            let name = s.user_name(&user).to_string();
            rows.push(choice(s, name, &["from:"], format!("from:@{handle}")));
        }
    }
    rows.push(Row::Line);
    rows.push(ask_more("Someone else…", "from:"));
    rows
}

fn in_rows(s: &State) -> Vec<Row> {
    let mut rows = vec![choice(s, "Anywhere", &["in:"], "")];
    let found = s.search.hits.iter().map(|hit| &hit.channel);
    let mut seen: Vec<Id> = Vec::new();
    for channel in found.chain(&s.recent) {
        if seen.len() < 8 && !seen.contains(channel) && s.store().channel(channel).is_some() {
            seen.push(channel.clone());
        }
    }
    for channel in seen {
        let name = ui::place_name(s, &channel);
        let filter = format!("in:{}", place(s, &channel));
        rows.push(choice(s, name, &["in:"], filter));
    }
    rows.push(Row::Line);
    rows.push(ask_more("Somewhere else…", "in:"));
    rows
}

fn date_rows(s: &State) -> Vec<Row> {
    let today = times::day_of(times::now());
    let day = |back: i64| {
        let (year, month, day) = times::date(today - back);
        format!("{year}-{month:02}-{day:02}")
    };
    vec![
        choice(s, "Any time", &DATES, ""),
        choice(s, "Today", &DATES, format!("on:{}", day(0))),
        choice(s, "Yesterday", &DATES, format!("on:{}", day(1))),
        // Slack leaves the day itself out.
        choice(s, "Last 7 days", &DATES, format!("after:{}", day(8))),
        choice(s, "Last 30 days", &DATES, format!("after:{}", day(31))),
        choice(s, "Last 3 months", &DATES, format!("after:{}", day(91))),
        Row::Line,
        ask_more("Before a date…", "before:"),
        ask_more("After a date…", "after:"),
    ]
}

fn has_rows(s: &State) -> Vec<Row> {
    vec![
        choice(s, "Anything", &HAS, ""),
        choice(s, "Links", &HAS, "has:link"),
        choice(s, "Files", &HAS, "has:file"),
        choice(s, "Reactions", &HAS, "has:reaction"),
        choice(s, "Pins", &HAS, "has:pin"),
        Row::Line,
        choice(s, "In a thread", &HAS, "is:thread"),
        choice(s, "Saved for later", &HAS, "is:saved"),
    ]
}

fn filter(
    s: &State,
    key: &'static str,
    label: &'static str,
    names: &'static [&'static str],
    rows: fn(&State) -> Vec<Row>,
) -> El {
    let now = part(&s.search.query, names);
    let label = match now.and_then(|part| part.split_once(':')) {
        Some((_, value)) => format!("{label}: {value}"),
        None => label.to_owned(),
    };
    ui::pill(key, &label, now.is_some())
        .child(Icon::Down.el(14.0, theme::muted()))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            menus::show(s, rows(s), [0.0; 2], tx);
            menus::beside(s, key, Side::Bottom, Align::Start);
        })
}

// ---- the page ----

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let ui = &s.search;
    let people = found(s, Tab::People);
    let channels = found(s, Tab::Channels);
    let tab = |key: &'static str, label: &str, count: Option<usize>, icon: Icon, tab: Tab| {
        let label = match count {
            Some(count) => format!("{label} {count}"),
            None => label.to_owned(),
        };
        ui::page_tab(key, &label, icon, ui.tab == tab)
            .on_press(move |s: &mut State| s.search.tab = tab)
    };
    let tabs = row()
        .role("tablist")
        .w_full()
        .h(37.0)
        .px(16.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], theme::border())
        .child(tab(
            "search-messages",
            "Messages",
            ui.found(),
            Icon::BubbleFilled,
            Tab::Messages,
        ))
        .child(tab(
            "search-files",
            "Files",
            ui.files.count(),
            Icon::Files,
            Tab::Files,
        ))
        .child(tab(
            "search-people",
            "People",
            Some(people.len()),
            Icon::Person,
            Tab::People,
        ))
        .child(tab(
            "search-channels",
            "Channels",
            Some(channels.len()),
            Icon::Hash,
            Tab::Channels,
        ));
    let page = col()
        .key("search")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(ui::page_title(&format!("Search: {}", ui.query)))
        .child(tabs);
    match ui.tab {
        Tab::Messages => messages(s, page.child(filters(s))),
        Tab::Files => {
            page.child(filters(s))
                .child(
                    ui::scroller("found-files")
                        .grow(1.0)
                        .pb(16.0)
                        .child(ui.files.view(
                            s,
                            "No files turned up",
                            "Use other words, or remove a filter.",
                        )),
                )
        }
        Tab::People | Tab::Channels => {
            let list = if ui.tab == Tab::People {
                people
            } else {
                channels
            };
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
            page.child(ui::scroller("found-names").grow(1.0).py(8.0).children(rows))
        }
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
    row()
        .w_full()
        .px(20.0)
        .py(12.0)
        .gap(8.0)
        .center_y()
        .flex_wrap()
        .child(filter(s, "filter-from", "From", &["from:"], from_rows))
        .child(filter(s, "filter-in", "In", &["in:"], in_rows))
        .child(filter(s, "filter-date", "Date", &DATES, date_rows))
        .child(filter(s, "filter-has", "Has", &HAS, has_rows))
        .child(rune::spacer())
        .child(
            ui::drop_pill("search-sort", s.search.sort.label()).on_press(
                |s: &mut State, tx: &mut Tx| {
                    let rows = Sort::ALL.map(|sort| {
                        Item::plain(sort.label(), move |s, tx| {
                            s.search.sort = sort;
                            crate::settings::set(s, LAST_SORT, sort.name());
                            let query = s.search.query.clone();
                            open(s, &query, tx);
                        })
                        .checked(s.search.sort == sort)
                        .into()
                    });
                    menus::show(s, rows.into(), [0.0; 2], tx);
                    menus::beside(s, "search-sort", Side::Bottom, Align::End);
                },
            ),
        )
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
            let more = (ui.hits.len() as u32) < ui.total;
            let cards = ui.hits.iter();
            page.child(
                ui::scroller("results")
                    .grow(1.0)
                    .px(20.0)
                    .pb(24.0)
                    .gap(8.0)
                    .children(
                        cards.map(|hit| card(s, &hit.channel, &hit.channel_name, &hit.message)),
                    )
                    .children(more.then(|| {
                        let label = if ui.more {
                            "Loading…"
                        } else {
                            "Show more results"
                        };
                        ui::button("more", label, ui::Look::Plain).mt(8.0).on_press(
                            |s: &mut State| {
                                if !s.search.more {
                                    s.search.more = true;
                                    ask(s, s.search.pages + 1);
                                }
                            },
                        )
                    })),
            )
        }
    }
}

/// A message in a list that is not its conversation: where it is, who wrote it and when.
/// `name` is what Slack calls the channel, for one that the store does not know.
pub fn card(s: &State, channel: &Id, name: &str, message: &Message) -> El {
    let (channel, ts) = (channel.clone(), message.ts);
    let place = {
        let store = s.store();
        match store.channel(&channel) {
            Some(known) if known.is_dm() => {
                drop(store);
                s.channel_name(&channel).to_string()
            }
            Some(_) => {
                drop(store);
                format!("# {}", s.channel_name(&channel))
            }
            // Slack names a direct message by the ID of the person.
            None if name.is_empty() || store.user(name).is_some() => "Direct message".to_owned(),
            None => format!("# {name}"),
        }
    };
    let (thread, open) = (
        message.thread_ts.filter(|root| *root != ts),
        channel.clone(),
    );
    let author = ui::author(s, message);
    let user = message.user.as_ref();
    col()
        .key(format!("result-{channel}-{ts}"))
        .role("link")
        .label(format!("{author} in {place}"))
        .focusable(true)
        .press_on_return()
        .cursor(rune::Cursor::Pointer)
        .w_full()
        .radius(8.0)
        .border(1.0, theme::border())
        .px(16.0)
        .py(12.0)
        .gap(8.0)
        .hover_fill(theme::raised())
        .on_press(move |s: &mut State, tx: &mut Tx| match thread {
            Some(root) => {
                s.open_channel(&open, tx);
                s.open_thread(&open, root, tx);
            }
            None => s.open_message(&open, ts, tx),
        })
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text(place)
                        .font(theme::LABEL_BOLD)
                        .color(theme::muted())
                        .shrink()
                        .truncate(),
                )
                .children(thread.map(|_| text("Thread").font(theme::LABEL).color(theme::faint())))
                .child(rune::spacer())
                .child(text(ui::when(ts)).font(theme::SMALL).color(theme::faint())),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .items_start()
                .child(match (&message.icon_url, user) {
                    (Some(url), _) => ui::picture(&s.pictures, url, 36.0),
                    (None, Some(user)) => {
                        ui::avatar(&s.pictures, s.store().user(user).map(|user| &**user), 36.0)
                    }
                    (None, None) => el().size(36.0, 36.0).radius(8.0).fill(theme::raised()),
                })
                .child(
                    col()
                        .grow(1.0)
                        .shrink()
                        .child(text(author).font(theme::NAME).color(theme::text()))
                        .children(body::draw(
                            s,
                            &message.body,
                            Paint {
                                found: s.page == Page::Search,
                                ..Paint::default()
                            },
                        ))
                        .children(message.files.iter().map(|file| {
                            text(file.label().to_owned())
                                .font(theme::LABEL)
                                .color(theme::link())
                                .truncate()
                        })),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::{DATES, matches, part, with, words};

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
