//! The page with search results.

use rune::{Cx, El, Tx, col, el, row, text};
use taut_slack::Id;
use taut_slack::engine::{Cmd, Event};
use taut_slack::model::{Message, SearchHit};
use taut_slack::store::Load;

use crate::icons::Icon;
use crate::messages::body;
use crate::state::{Page, State};
use crate::{switcher, theme, ui};

/// How many searches the search window offers again.
const REMEMBERED: usize = 10;

#[derive(Default)]
pub struct Ui {
    query: String,
    hits: Vec<SearchHit>,
    total: u32,
    pages: u32,
    load: Load,
    more: bool,
}

impl Ui {
    pub fn query(&self) -> &str {
        &self.query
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
    query.clone_into(&mut s.search.query);
    s.search.load = Load::Loading;
    s.search.hits.clear();
    s.search.total = 0;
    s.search.pages = 0;
    s.search.more = false;
    s.prefs.searches.retain(|known| known != query);
    s.prefs.searches.insert(0, query.to_owned());
    s.prefs.searches.truncate(REMEMBERED);
    ask(s, 1);
    s.go(Page::Search, tx);
}

fn ask(s: &State, page: u32) {
    s.send(Cmd::Search {
        query: s.search.query.clone(),
        page,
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

pub fn view(s: &State, _: &mut Cx<State>) -> El {
    let ui = &s.search;
    let title = row().w_full().h(49.0).px(20.0).gap(8.0).center_y().child(
        text(format!("Results for “{}”", ui.query))
            .role("heading")
            .font(theme::TITLE)
            .color(theme::text())
            .shrink()
            .truncate(),
    );
    let count = match ui.load {
        Load::Ready => format!("Messages  {}", ui.total),
        _ => "Messages".to_owned(),
    };
    let tabs = ui::tabs([ui::tab("search-messages", &count, true)]);
    let filter = |key: &'static str, label: &'static str, add: &'static str| {
        ui::pill(key, label, ui.query.contains(add)).on_press(move |s: &mut State, tx: &mut Tx| {
            let query = format!("{} {add}", s.search.query);
            switcher::open_search(s, query.trim_start(), tx);
        })
    };
    let filters = row()
        .w_full()
        .px(20.0)
        .py(12.0)
        .gap(8.0)
        .child(filter("filter-from", "From", "from:"))
        .child(filter("filter-in", "In", "in:"))
        .child(filter("filter-has", "Has", "has:"))
        .child(filter("filter-before", "Before", "before:"))
        .child(filter("filter-after", "After", "after:"));
    let page = col()
        .key("search")
        .w_full()
        .h_full()
        .min_h(0.0)
        .child(title)
        .child(tabs)
        .child(filters);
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
            page.child(
                ui::scroller("results")
                    .grow(1.0)
                    .px(20.0)
                    .pb(24.0)
                    .gap(8.0)
                    .children(ui.hits.iter().map(|hit| result(s, hit)))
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
pub fn result(s: &State, hit: &SearchHit) -> El {
    card(s, &hit.channel, &hit.channel_name, &hit.message)
}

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
                        .children(body::view(s, &message.body))
                        .children(message.files.iter().map(|file| {
                            text(file.label().to_owned())
                                .font(theme::LABEL)
                                .color(theme::link())
                                .truncate()
                        })),
                ),
        )
}
