//! Who reports to whom, as Slack's Org Chart in the directories.

use rune::{Align, Cursor, Cx, El, Side, SurfaceFit, Tx, col, el, row, text};
use rustc_hash::FxHashMap;
use serde_json::Value;
use taut_slack::Id;

use crate::cards::{self, Load};
use crate::icons::Icon;
use crate::menus::{self, Item};
use crate::state::State;
use crate::{directory, theme, ui};

/// The narrowest card, and how much more than its picture a card is high.
const CARD: f32 = 108.0;
const CARD_TEXT: f32 = 96.0;
const GAP: f32 = 12.0;
/// The room for the arrows and the edges.
const SIDES: f32 = 57.0;
const LINE: f32 = 2.0;
/// The length of the line from a card to the row under it.
const TICK: f32 = 50.0;

#[derive(Clone, Debug, PartialEq)]
struct Card {
    user: Id,
    /// How many people report to this one.
    reports: u64,
}

impl Card {
    fn new(value: &Value) -> Option<Self> {
        let user = value["user_id"].as_str()?;
        Some(Self {
            user: Id::new(user),
            reports: value["report_count"].as_u64().unwrap_or(0),
        })
    }
}

/// People who report to the same person.
#[derive(Debug)]
struct Level {
    /// The one on the way to the chosen person.
    focus: Option<Card>,
    peers: Vec<Card>,
}

#[derive(Default)]
pub struct Ui {
    /// Around whom the chart is. Empty is the user.
    pub user: Option<Id>,
    load: Load,
    /// The top of the company is last.
    levels: Vec<Level>,
    /// How far the user moved a long row.
    first: FxHashMap<usize, usize>,
}

pub fn is_on(s: &State) -> bool {
    let store = s.store();
    let me = store.user(&store.me);
    store.team.org_chart && !me.is_some_and(|me| me.is_guest)
}

fn chosen(s: &State) -> Id {
    let user = s.directory.org.user.clone();
    user.unwrap_or_else(|| s.store().me.clone())
}

pub fn load(s: &mut State) {
    let user = chosen(s);
    if s.directory.org.levels.is_empty() {
        s.directory.org.load = Load::Now;
    }
    let method = "users.profile.relationships.getOrgChart";
    s.ask(
        method,
        vec![("user", user.to_string())],
        move |s, result, tx| {
            // The user may look at somebody else by now.
            if chosen(s) != user {
                return;
            }
            let org = &mut s.directory.org;
            match result {
                Ok(found) => {
                    let levels = found["levels"].as_array().into_iter().flatten();
                    let levels = levels.map(|level| Level {
                        focus: Card::new(&level["focus"]),
                        peers: level["peers"]
                            .as_array()
                            .into_iter()
                            .flatten()
                            .filter_map(Card::new)
                            .collect(),
                    });
                    org.levels = levels
                        .filter(|level| level.focus.is_some() || !level.peers.is_empty())
                        .collect();
                    org.first.clear();
                    org.load = Load::Done;
                    tx.scroll_center(key(&user));
                }
                Err(error) => {
                    org.levels.clear();
                    org.load = Load::Failed(error);
                }
            }
        },
    );
}

fn key(user: &Id) -> String {
    format!("org-{user}")
}

/// Puts a person in the middle of the chart, and opens the profile.
fn pick(s: &mut State, user: &Id, tx: &mut Tx) {
    s.directory.org.user = Some(user.clone());
    load(s);
    s.open_profile(user, tx);
}

/// How many cards a row holds, and how wide they are. The number is odd, so that one is in the
/// middle.
fn fit(wide: f32) -> (usize, f32) {
    let count = ((wide - SIDES - GAP) / (CARD + GAP / 2.0)).floor().max(3.0) as usize;
    let count = count - usize::from(count.is_multiple_of(2));
    let card = (wide - SIDES) / count as f32 - GAP;
    (count, card.max(CARD))
}

/// The cards of a level by last name, with the focus in the middle.
fn cards(s: &State, level: &Level, fits: usize) -> Vec<Card> {
    let store = s.store();
    let by_name = |card: &Card| {
        let user = store.user(&card.user);
        let name = user.map_or("", |user| &user.real_name).to_lowercase();
        name.rsplit(' ').next().unwrap_or_default().to_owned()
    };
    let mut cards = level.peers.clone();
    cards.sort_by_cached_key(by_name);
    if let Some(focus) = &level.focus {
        cards.retain(|card| card.user != focus.user);
        let middle = if fits <= cards.len() {
            fits / 2
        } else {
            cards.len().div_ceil(2)
        };
        cards.insert(middle, focus.clone());
    }
    cards
}

pub fn view(s: &State, cx: &mut Cx<State>) -> El {
    let org = &s.directory.org;
    let notice = org.load.view(
        org.levels.is_empty(),
        Icon::OrgChart,
        "Nobody is in the chart yet",
        "The people who manage this workspace decide who reports to whom.",
    );
    if let Some(notice) = notice {
        return cards::retry(notice, &org.load, load);
    }
    let wide = directory::width(s, cx);
    let (fits, card) = fit(wide);
    let last = org.levels.len() - 1;
    let rows = org.levels.iter().enumerate().rev().map(|(at, level)| {
        let cards = cards(s, level, fits);
        // The last row holds everybody who reports to the chosen person.
        if at == 0 && level.focus.is_none() {
            reports(s, &cards, fits, card)
        } else {
            line(s, at, level, &cards, [fits, usize::from(at == last)], card)
        }
    });
    ui::scroller("org-chart")
        .grow(1.0)
        .min_h(0.0)
        .fill(theme::canvas())
        .role("tree")
        .label("Org chart")
        .children(rows)
}

fn reports(s: &State, cards: &[Card], fits: usize, wide: f32) -> El {
    let rows = cards.chunks(fits).map(|people| {
        row()
            .gap(GAP)
            .children(people.iter().map(|one| card(s, one, false, wide)))
            // Without it, no card is under the line.
            .children(pad(cards.len(), fits, wide))
    });
    col()
        .w_full()
        .items_center()
        .gap(GAP)
        .pt(24.0)
        .pb(24.0)
        .border_sides(
            [LINE, 0.0, 0.0, 0.0],
            theme::alpha(theme::input_edge(), 0.6),
        )
        .children(rows)
}

/// An empty place that makes the number of cards odd.
fn pad(count: usize, fits: usize, wide: f32) -> Option<El> {
    (count <= fits && count.is_multiple_of(2)).then(|| el().size(wide, 1.0))
}

fn line(s: &State, at: usize, level: &Level, cards: &[Card], row_of: [usize; 2], wide: f32) -> El {
    let [fits, top] = row_of;
    let first = s.directory.org.first.get(&at).copied().unwrap_or(0);
    let first = first.min(cards.len().saturating_sub(fits));
    let shown = &cards[first..(first + fits).min(cards.len())];
    let on = |card: &Card| level.focus.as_ref() == Some(card);
    let people = shown.iter().map(|one| {
        let on = on(one);
        let below = on && at > 0;
        col()
            .items_center()
            .child(card(s, one, on, wide))
            .child(el().size(LINE, TICK).fill(theme::alpha(
                theme::input_edge(),
                if below { 0.6 } else { 0.0 },
            )))
    });
    let arrow = |key: &'static str, label: &str, icon: Icon, to: usize| {
        ui::plain_button(format!("{key}-{at}"), label)
            .size(34.0, 32.0)
            .radius(4.0)
            .fill(theme::white(1.0))
            .shadow(1.0, 2.0, theme::shadow())
            .child(icon.el(20.0, theme::hex(0x1d_1c_1d)))
            .on_press(move |s: &mut State| {
                s.directory.org.first.insert(at, to);
            })
    };
    let middle = Some(24.0 + wide / 2.0);
    let left = (first > 0).then(|| {
        arrow("org-left", "People before", Icon::ArrowLeft, first - 1).pin(
            Some(-17.0),
            middle,
            None,
            None,
        )
    });
    let right = (first + fits < cards.len()).then(|| {
        arrow("org-right", "More people", Icon::ArrowRight, first + 1).pin(
            None,
            middle,
            Some(-17.0),
            None,
        )
    });
    row().w_full().justify_center().child(
        row()
            .role("group")
            .gap(GAP)
            .pt(24.0)
            .border_sides(
                [if top == 1 { 0.0 } else { LINE }, 0.0, 0.0, 0.0],
                theme::alpha(theme::input_edge(), 0.6),
            )
            .children(people)
            .children(pad(cards.len(), fits, wide))
            .children(left)
            .children(right),
    )
}

fn card(s: &State, card: &Card, on_the_way: bool, wide: f32) -> El {
    let id = &card.user;
    let here = chosen(s) == *id;
    let title = s.store().user(id).map(|user| user.title.clone());
    let title = title.unwrap_or_default();
    let name = s.user_name(id).to_string();
    let name = s
        .store()
        .user(id)
        .map(|user| user.real_name.clone())
        .filter(|real| !real.is_empty())
        .unwrap_or(name);
    let image = s.store().user(id).and_then(|user| {
        let url = user.avatar_large.as_ref().or(user.avatar.as_ref())?;
        s.pictures.get(url)
    });
    let photo = el().w_full().h(wide).fill(theme::surface()).a11y_hidden();
    let photo = match image {
        Some(image) => photo.pixels_fit(image.pixels(), SurfaceFit::Fill),
        None => photo,
    };
    let count = (card.reports > 0).then(|| {
        row()
            .pin(None, None, Some(8.0), Some(8.0))
            .h(25.0)
            .px(5.0)
            .gap(2.0)
            .center_y()
            .radius(4.0)
            .fill(theme::bg())
            .border(1.0, theme::border())
            .child(Icon::Person.el(12.0, theme::text()))
            .child(
                text(card.reports.to_string())
                    .font(theme::SMALL)
                    .color(theme::text()),
            )
    });
    let button = format!("org-more-{id}");
    let link = id.clone();
    let more = ui::plain_button(button.clone(), "More actions")
        .size(28.0, 28.0)
        .pin(None, Some(8.0), Some(8.0), None)
        .fill(theme::bg())
        .border(1.0, theme::border())
        .group_opacity(0.0, 1.0)
        .child(Icon::More.el(16.0, theme::text()))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            let link = link.clone();
            let copy = Item::plain("Copy link to org chart", move |s, tx| {
                let url = format!(
                    "https://{}.slack.com/org_chart/{link}",
                    s.store().team.domain
                );
                menus::copy(s, url, "the link", tx);
            });
            menus::show(s, vec![copy.into()], [0.0; 2], tx);
            menus::beside(s, button.clone(), Side::Bottom, Align::End);
        });
    let ink = if here {
        theme::white(1.0)
    } else {
        theme::text()
    };
    let line = |words: String, font| {
        text(words)
            .font(font)
            .color(ink)
            .w_full()
            .wrap()
            .max_lines(2)
    };
    let open = id.clone();
    let shape = col()
        .key(key(id))
        .role("treeitem")
        .label(format!("{name} {title}"))
        .a11y_selected(here)
        .hover_group()
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .w(wide)
        .h(wide + CARD_TEXT)
        .radius(8.0)
        .clip_rounded(8.0)
        .on_press(move |s: &mut State, tx: &mut Tx| pick(s, &open, tx))
        .child(el().w_full().child(photo).children(count).child(more))
        .child(
            col()
                .w_full()
                .px(12.0)
                .pt(12.0)
                .child(line(name, theme::LABEL_BOLD))
                .child(line(title, theme::SMALL)),
        );
    let shape = if here {
        shape.fill(theme::highlight())
    } else {
        shape.fill(theme::bg()).hover_fill(theme::hover())
    };
    if here || on_the_way {
        shape.border(2.0, theme::highlight())
    } else {
        shape.border(1.0, theme::border())
    }
}
