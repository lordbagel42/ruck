//! The way back and forward. As in Slack, each change of what the window shows is one step: another
//! page, tab or workspace, a tab of a channel, a search, and also a side pane that opens or closes.
//! Dialogs, menus and the split card are no steps.

use ruck_slack::Id;
use ruck_slack::engine::Cmd;
use rune::Tx;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::simple::Level;
use crate::state::{Page, Pane, State, Tab};
use crate::{
    activity, canvas, channel_tabs, directory, documents, drafts, files, huddles_page, later,
    lists, profile, search, unreads, workflows,
};

/// Slack keeps as many.
const MOST: usize = 100;

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Trail {
    places: Vec<Place>,
    /// The place that shows now.
    at: usize,
    /// The workspace of that place still loads.
    #[serde(skip)]
    waits: bool,
}

impl Trail {
    /// Goes on with the steps of the last run, unless this one has some.
    pub fn resume(&mut self, saved: Self) {
        if self.places.is_empty() && saved.at < saved.places.len() {
            *self = saved;
        }
    }

    /// The pane that the last step showed on this page.
    pub fn pane_beside(&self, page: &Page) -> Option<Pane> {
        let place = self.places.get(self.at)?;
        place.pane.clone().filter(|_| place.page == *page)
    }
}

/// What the window showed at one step.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Place {
    account: Id,
    tab: Tab,
    page: Page,
    pane: Option<Pane>,
    /// The tab of the channel, where the page is one.
    under: channel_tabs::Tab,
    /// The words of the search, where the page is one.
    query: String,
    /// The open rows of Activity and of the To-dos.
    rows: [Option<String>; 2],
    /// The part that the simple layout shows.
    level: Level,
    /// What the other tabs show when the user goes to them from here.
    others: FxHashMap<Tab, (Page, Option<Pane>)>,
}

fn under(s: &State) -> channel_tabs::Tab {
    match &s.page {
        Page::Channel(id) => s.draw(false, || channel_tabs::here(s, id)),
        _ => channel_tabs::Tab::default(),
    }
}

fn query(s: &State) -> &str {
    match s.page {
        Page::Search => s.search.query(),
        _ => "",
    }
}

fn rows(s: &State) -> [Option<&String>; 2] {
    let of = |tab, row| Option::filter(row, |_| s.tab == tab);
    [
        of(Tab::Activity, s.activity.open.as_ref()),
        of(Tab::Later, s.later.open.as_ref()),
    ]
}

impl Place {
    fn now(s: &State) -> Self {
        Self {
            account: s.link.account.clone(),
            tab: s.tab,
            page: s.page.clone(),
            pane: s.pane.clone(),
            under: under(s),
            query: query(s).to_owned(),
            rows: rows(s).map(|row| row.cloned()),
            level: s.simple.level(s.prefs.simple),
            others: s.tab_pages.clone(),
        }
    }

    /// Whether the window shows this place.
    fn shows(&self, s: &State) -> bool {
        self.tab == s.tab
            && self.page == s.page
            && self.pane == s.pane
            && self.account == s.link.account
            && self.query == query(s)
            && self.rows.each_ref().map(Option::as_ref) == rows(s)
            // Without the simple layout, its levels are all the same page.
            && (!s.prefs.simple || self.level == s.simple.level(true))
            && self.under == under(s)
    }

    /// Whether the user can still go there.
    fn exists(&self, s: &State) -> bool {
        if self.account != s.link.account {
            return s
                .places()
                .iter()
                .any(|one| one.id == self.account && !one.signed_out);
        }
        match &self.page {
            Page::Channel(id) => s.store().channel(id).is_some(),
            _ => true,
        }
    }
}

impl State {
    /// Adds a step if the window shows something else than at the last one.
    pub fn note_place(&mut self, tx: &mut Tx) {
        if self.page == Page::Empty {
            return;
        }
        if self.trail.waits && self.store().booted {
            self.trail.waits = false;
            self.show_place(true, tx);
        }
        let trail = &self.trail;
        if trail.waits
            || trail
                .places
                .get(trail.at)
                .is_some_and(|place| place.shows(self))
        {
            return;
        }
        let place = Place::now(self);
        let trail = &mut self.trail;
        trail.places.truncate(trail.at + 1);
        trail.places.push(place);
        if trail.places.len() > MOST {
            trail.places.remove(0);
        }
        trail.at = trail.places.len() - 1;
        self.link.changed = true;
    }

    /// Shows the place of the last run again. Returns false where it is gone.
    pub fn resume_place(&mut self, tx: &mut Tx) -> bool {
        let place = self.trail.places.get(self.trail.at);
        let here =
            place.is_some_and(|place| place.account == self.link.account && place.exists(self));
        if here {
            self.show_place(true, tx);
        }
        here
    }

    /// The nearest place that differs from what shows now.
    fn next_place(&self, forward: bool, fits: impl Fn(&Page) -> bool) -> Option<usize> {
        let Trail { places, at, .. } = &self.trail;
        // What just opened becomes a step in the next frame, and nothing is after it.
        let new = places.get(*at).is_some_and(|place| !place.shows(self));
        let goes = |at: &usize| {
            let place = &places[*at];
            fits(&place.page) && !place.shows(self) && place.exists(self)
        };
        if !forward {
            (0..at + usize::from(new)).rev().find(goes)
        } else if new {
            None
        } else {
            (at + 1..places.len()).find(goes)
        }
    }

    pub fn can_travel(&self, forward: bool) -> bool {
        self.next_place(forward, |_| true).is_some()
    }

    /// Goes one step back or forward.
    pub fn travel(&mut self, forward: bool, tx: &mut Tx) {
        self.note_place(tx);
        if let Some(at) = self.next_place(forward, |_| true) {
            self.trail.at = at;
            self.show_place(false, tx);
        }
    }

    /// Goes back to the last place with another page than this one.
    pub fn leave_page(&mut self, tx: &mut Tx) {
        self.note_place(tx);
        let left = self.page.clone();
        match self.next_place(false, |page| *page != left) {
            Some(at) => {
                self.trail.at = at;
                self.show_place(false, tx);
            }
            None => self.open_threads(tx),
        }
    }

    /// The page that was there before this one.
    pub fn page_before(&self) -> Option<Page> {
        let at = self.next_place(false, |page| *page != self.page)?;
        let place = &self.trail.places[at];
        (place.account == self.link.account).then(|| place.page.clone())
    }

    /// With `load`, the window has nothing yet of what it showed.
    fn show_place(&mut self, load: bool, tx: &mut Tx) {
        let Some(place) = self.trail.places.get(self.trail.at).cloned() else {
            return;
        };
        tx.instant();
        let other = place.account != self.link.account;
        if other {
            self.enter_workspace(&place.account, false, tx);
            if !self.store().booted {
                self.trail.waits = true;
                return;
            }
        }
        lists::finish(self, tx);
        self.enter_card(false);
        self.tab = place.tab;
        self.tab_pages = place.others;
        self.pane = None;
        [self.activity.open, self.later.open] = place.rows;
        // The page stays in the tab that it was in.
        self.activity.opens = true;
        self.show_page(place.page, place.under, &place.query, load || other, tx);
        self.activity.opens = false;
        if let Some(pane) = place.pane {
            self.show_pane(pane, tx);
        }
        self.simple.go(place.level);
        self.moved();
        self.link.changed = true;
    }

    /// With `load`, the page has nothing yet of what it showed.
    fn show_page(
        &mut self,
        page: Page,
        under: channel_tabs::Tab,
        query: &str,
        load: bool,
        tx: &mut Tx,
    ) {
        if load {
            match self.tab {
                Tab::Dms => self.send(Cmd::Previews),
                Tab::Activity => activity::visit(self),
                Tab::Later => later::visit(self),
                _ => {}
            }
        }
        match page {
            Page::Channel(id) => {
                self.tabs[0].show_next(&id, under);
                self.open_channel(&id, tx);
            }
            Page::Thread { channel, root } => self.open_thread_page(&channel, root, tx),
            Page::Search if self.search.query() != query => search::open(self, query, tx),
            Page::Canvas(id) => {
                canvas::load(self, &id);
                self.go(Page::Canvas(id), tx);
            }
            Page::List(id) => {
                lists::load(self, &id);
                self.go(Page::List(id), tx);
            }
            Page::Threads => self.open_threads(tx),
            Page::Browse if load => directory::open(self, tx),
            Page::Drafts if load => drafts::open(self, tx),
            Page::Files if load => files::open(self, tx),
            Page::Unreads if load => unreads::open(self, tx),
            Page::Huddles if load => huddles_page::open(self, tx),
            Page::Workflows if load => workflows::open(self, tx),
            Page::Saved if load => later::open_saved(self, tx),
            page => self.go(page, tx),
        }
    }

    /// Opens a pane with what it needs, in the card that the user is in.
    pub fn show_pane(&mut self, pane: Pane, tx: &mut Tx) {
        match pane {
            Pane::Channel(channel) => self.open_channel(&channel, tx),
            Pane::Thread { channel, root } => self.open_thread(&channel, root, tx),
            Pane::Profile(user) => self.open_profile(&user, tx),
            Pane::Group(id) => profile::group::open(self, &id, tx),
            Pane::Canvas(id) => canvas::open(self, &id, tx),
            Pane::List(id) => lists::open_beside(self, &id, tx),
            Pane::Item { list, record } => lists::open_item(self, &list, &record, tx),
            Pane::Versions(id) if lists::is_here(self, &id) => lists::history::open(self, &id, tx),
            Pane::Versions(id) => documents::history::open(self, &id, tx),
            pane => self.open_pane(Some(pane), tx),
        }
    }
}

#[cfg(test)]
mod tests {
    use rune::Mods;
    use rune::PointerButton::{Back, Forward};

    use super::*;
    use crate::overlay::Overlay;
    use crate::testing::Window;

    const GENERAL: &str = "C0001GENERAL";
    const RANDOM: &str = "C0002RANDOM";
    const SHIP: &str = "C0003SHIP";
    const CODE: &str = "C0004CODE";

    /// Presses the side button of a mouse and tells what the main window shows.
    fn press(window: &mut Window, forward: bool) -> String {
        let button = if forward { Forward } else { Back };
        window.rt.button_down(700.0, 400.0, button);
        window.rt.button_up(700.0, 400.0, button);
        window.frame();
        shown(&window.rt.state)
    }

    fn shown(s: &State) -> String {
        let page = match &s.page {
            Page::Channel(id) => id.to_string(),
            Page::Search => format!("search {}", s.search.query()),
            page => format!("{page:?}"),
        };
        let under = match under(s) {
            channel_tabs::Tab::Messages => String::new(),
            tab => format!(" {tab:?}"),
        };
        let pane = match &s.pane {
            Some(Pane::Profile(user)) => format!(" + {user}"),
            Some(Pane::Thread { channel, .. }) => format!(" + thread in {channel}"),
            Some(pane) => format!(" + {pane:?}"),
            None => String::new(),
        };
        format!("{:?}: {page}{under}{pane}", s.tab)
    }

    fn open(window: &mut Window, channel: &str) {
        window.run(|s, tx| s.open_channel(&Id::new(channel), tx));
        window.frame();
    }

    fn profile(window: &mut Window, user: &str) {
        window.run(|s, tx| s.open_profile(&Id::new(user), tx));
        window.frame();
    }

    /// Each list of places here is what Slack's own client showed after the same steps.
    #[test]
    fn the_side_buttons_undo_panes_and_pages() {
        let mut window = Window::new();
        window.frame();
        assert!(!window.rt.state.can_travel(false));
        profile(&mut window, "UADA");
        profile(&mut window, "UTOMO");
        assert_eq!(press(&mut window, false), "Home: C0001GENERAL + UADA");
        assert_eq!(press(&mut window, false), "Home: C0001GENERAL");
        assert_eq!(press(&mut window, false), "Home: C0001GENERAL");
        assert_eq!(press(&mut window, true), "Home: C0001GENERAL + UADA");
        assert_eq!(press(&mut window, true), "Home: C0001GENERAL + UTOMO");
        // To close it is a step too.
        window.run(|s, tx| s.open_pane(None, tx));
        window.frame();
        assert_eq!(press(&mut window, false), "Home: C0001GENERAL + UTOMO");
        // A step after the way back ends the way forward. The pane belongs to its page.
        open(&mut window, SHIP);
        assert_eq!(shown(&window.rt.state), "Home: C0003SHIP");
        assert!(!window.rt.state.can_travel(true));
        assert_eq!(press(&mut window, false), "Home: C0001GENERAL + UTOMO");
        assert_eq!(press(&mut window, true), "Home: C0003SHIP");
        // The same channel again keeps the pane and is no step, and neither is a dialog.
        profile(&mut window, "UADA");
        open(&mut window, SHIP);
        window.run(|s, _| s.overlay = Some(Overlay::History));
        window.frame();
        window.run(|s, _| s.overlay = None);
        window.frame();
        assert_eq!(shown(&window.rt.state), "Home: C0003SHIP + UADA");
        assert_eq!(press(&mut window, false), "Home: C0003SHIP");
    }

    /// The primary key with an arrow goes back and forward, as in a browser, unless a text
    /// field has focus: there it moves the caret to the line's edge.
    #[test]
    fn the_primary_key_with_an_arrow_goes_through_history() {
        let mut window = Window::new();
        window.frame();
        profile(&mut window, "UADA");
        profile(&mut window, "UTOMO");
        assert_eq!(shown(&window.rt.state), "Home: C0001GENERAL + UTOMO");
        // The message list has the keyboard, not the message box.
        window.click("messages-C0001GENERAL");
        window.press_with(rune::Key::Left, Mods::CMD);
        assert_eq!(shown(&window.rt.state), "Home: C0001GENERAL + UADA");
        window.press_with(rune::Key::Right, Mods::CMD);
        assert_eq!(shown(&window.rt.state), "Home: C0001GENERAL + UTOMO");

        window.click("composer");
        window.write("hello world");
        window.press_with(rune::Key::Left, Mods::CMD);
        assert_eq!(shown(&window.rt.state), "Home: C0001GENERAL + UTOMO");
        let spot = crate::composer::current(&window.rt.state).unwrap();
        assert_eq!(window.rt.state.composer.text(&spot).unwrap().focus, 0);
        window.press_with(rune::Key::Right, Mods::CMD);
        assert_eq!(window.rt.state.composer.text(&spot).unwrap().focus, 11);
    }

    #[test]
    fn tabs_and_searches_are_steps_and_the_split_card_is_not() {
        let mut window = Window::new();
        window.frame();
        for tab in [Tab::Dms, Tab::Home, Tab::Activity, Tab::Home] {
            window.run(|s, tx| s.open_tab(tab, tx));
            window.frame();
        }
        window.run(|s, _| s.tabs[0].show_next(&Id::new(GENERAL), channel_tabs::Tab::Pins));
        window.frame();
        for words in ["sprint", "printer"] {
            window.run(|s, tx| search::open(s, words, tx));
            window.frame();
        }
        let split = |s: &mut State, tx: &mut Tx| s.open_split(Pane::Channel(Id::new(SHIP)), tx);
        window.run(split);
        window.frame();
        for place in [
            "Home: search sprint",
            "Home: C0001GENERAL Pins",
            "Home: C0001GENERAL",
            "Activity: Blank",
            "Home: C0001GENERAL",
            "Dms: Blank",
            "Home: C0001GENERAL",
        ] {
            assert_eq!(press(&mut window, false), place);
            assert_eq!(window.rt.state.split, [Pane::Channel(Id::new(SHIP))]);
        }
        assert!(!window.rt.state.can_travel(false));
        for place in ["Dms: Blank", "Home: C0001GENERAL", "Activity: Blank"] {
            assert_eq!(press(&mut window, true), place);
        }
    }

    #[test]
    fn the_other_tabs_show_what_they_showed_at_that_step() {
        let mut window = Window::new();
        window.frame();
        open(&mut window, RANDOM);
        profile(&mut window, "UADA");
        window.run(|s, tx| s.open_tab(Tab::Activity, tx));
        window.frame();
        window.run(|s, tx| s.open_tab(Tab::Home, tx));
        window.frame();
        open(&mut window, CODE);
        assert_eq!(press(&mut window, false), "Home: C0002RANDOM + UADA");
        assert_eq!(press(&mut window, false), "Activity: Blank");
        window.run(|s, tx| s.open_tab(Tab::Home, tx));
        assert_eq!(shown(&window.rt.state), "Home: C0002RANDOM + UADA");
    }

    #[test]
    fn the_way_back_leads_to_the_other_workspace() {
        let mut window = Window::pair();
        window.frame();
        let first = window.rt.state.link.account.clone();
        open(&mut window, RANDOM);
        profile(&mut window, "UADA");
        let other = window.rt.state.places();
        let other = other.iter().find(|place| !place.open).unwrap().id.clone();
        window.run(|s, tx| s.open_workspace(&other, tx));
        window.frame();
        let there = shown(&window.rt.state);
        assert_eq!(press(&mut window, false), "Home: C0002RANDOM + UADA");
        assert_eq!(window.rt.state.link.account, first);
        assert_eq!(press(&mut window, true), there);
        assert_eq!(window.rt.state.link.account, other);
    }
}
