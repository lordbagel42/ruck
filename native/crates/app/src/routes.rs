//! Where an address of Slack leads in Taut: a link in a message, one that another program opens,
//! or one that a second start of Taut hands over.

use rune::Tx;
use taut_slack::body::{Inline, Style};
use taut_slack::model::File;
use taut_slack::{Id, Ts};

use crate::state::{State, Tab};
use crate::{documents, files, huddle, later, settings, sign_in, workflows};

/// How long a conversation may take to load before the user hears that it is not there.
const PATIENCE: f64 = 6.0;

#[derive(Clone, Debug, PartialEq)]
enum Team {
    /// The open one.
    Here,
    Id(Id),
    /// The name of its site, such as `acme.slack.com`.
    Site(String),
}

#[derive(Clone, Debug, PartialEq)]
enum Goal {
    Workspace,
    Channel(Id),
    Message {
        channel: Id,
        ts: Ts,
        root: Option<Ts>,
    },
    /// The direct message with a person.
    Person(Id),
    Profile(Id),
    File(Id),
    Huddle(Id),
    Later,
    Preferences,
    /// A canvas, a list or a workflow. Their own modules read the address.
    Document,
}

#[derive(Clone, Debug, PartialEq)]
struct Route {
    team: Team,
    goal: Goal,
}

/// A place that the main window goes to as soon as it can.
struct Trip {
    team: Id,
    goal: Goal,
    url: String,
    /// The main window changed to the workspace.
    entered: bool,
    until: Option<f64>,
}

#[derive(Default)]
pub struct Ui {
    trip: Option<Trip>,
}

impl Route {
    fn parse(url: &str) -> Option<Self> {
        let (scheme, rest) = url.trim().split_once("://")?;
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let query = query.split('#').next().unwrap_or_default();
        let path = path.split('#').next().unwrap_or_default();
        let get = |key: &str| {
            let mut fields = query.split('&').filter_map(|field| field.split_once('='));
            let found = fields.find(|(name, value)| *name == key && !value.is_empty());
            found.map(|(_, value)| value)
        };
        let id = |key: &str| get(key).and_then(id);
        let mut parts = path.split('/').filter(|part| !part.is_empty());
        let first = parts.next()?;
        let parts: Vec<&str> = parts.collect();
        if scheme.eq_ignore_ascii_case("slack") {
            let message = get("message").and_then(Ts::parse);
            let goal = match first {
                "open" => Goal::Workspace,
                "channel" => at(id("id")?, message, get("thread_ts").and_then(Ts::parse)),
                "user" => Goal::Person(id("id")?),
                "file" | "share-file" => Goal::File(id("id")?),
                "huddle" => Goal::Huddle(id("id")?),
                "saved-for-later" => Goal::Later,
                "settings" => Goal::Preferences,
                _ => return None,
            };
            let team = id("team").map_or(Team::Here, Team::Id);
            return Some(Self { team, goal });
        }
        if !matches!(scheme, "https" | "http") {
            return None;
        }
        if first == "app.slack.com" {
            let (team, goal) = match *parts.as_slice() {
                ["client", team] => (team, Goal::Workspace),
                ["client", team, "later", ..] => (team, Goal::Later),
                ["client", team, channel, "thread", thread, ..] => {
                    let (_, root) = thread.split_once('-')?;
                    let root = Ts::parse(root)?;
                    (team, at(self::id(channel)?, Some(root), Some(root)))
                }
                ["client", team, _, "user_profile", user] => (team, Goal::Profile(self::id(user)?)),
                ["client", team, channel, ..] => (team, at(self::id(channel)?, None, None)),
                ["huddle", team, channel] => (team, Goal::Huddle(self::id(channel)?)),
                _ => return None,
            };
            return Some(Self {
                team: Team::Id(self::id(team)?),
                goal,
            });
        }
        let goal = match *parts.as_slice() {
            ["archives" | "messages", channel] => at(self::id(channel)?, None, None),
            ["archives" | "messages", channel, ts, ..] => {
                let ts = Ts(ts.strip_prefix('p')?.parse().ok()?);
                let root = get("thread_ts").and_then(Ts::parse);
                at(self::id(channel)?, Some(ts), root)
            }
            ["team", user] => Goal::Profile(self::id(user)?),
            ["files", _, file, ..] => Goal::File(self::id(file)?),
            ["docs" | "lists", _, _, ..] => Goal::Document,
            _ => return None,
        };
        let team = Team::Site(first.to_ascii_lowercase());
        Some(Self { team, goal })
    }
}

/// An ID as Slack writes it. Anybody can write a link, so nothing else gets through.
fn id(text: &str) -> Option<Id> {
    let fits = (2..=32).contains(&text.len())
        && text.starts_with(|c: char| c.is_ascii_uppercase())
        && text.bytes().all(|byte| byte.is_ascii_alphanumeric());
    fits.then(|| Id::new(text))
}

fn at(channel: Id, ts: Option<Ts>, root: Option<Ts>) -> Goal {
    match ts {
        Some(ts) => Goal::Message { channel, ts, root },
        None if channel.starts_with('U') || channel.starts_with('W') => Goal::Person(channel),
        None => Goal::Channel(channel),
    }
}

/// The workspace of a route, if the user is signed in to it.
fn team(s: &State, team: &Team) -> Option<Id> {
    match team {
        Team::Here => s.engine.is_some().then(|| s.link.account.clone()),
        Team::Id(id) => {
            let mut places = s.places();
            places.retain(|place| place.team == *id);
            let open = places.iter().position(|place| place.open);
            (!places.is_empty()).then(|| places.swap_remove(open.unwrap_or(0)).id)
        }
        Team::Site(site) => {
            let base = s.engine.as_ref().and_then(|engine| {
                let base = &engine.client().session().base_url;
                Some(base.split_once("://")?.1 == site)
            });
            if base == Some(true) {
                return Some(s.link.account.clone());
            }
            let found = s.places().into_iter().find(|place| place.address == *site);
            found.map(|place| place.id)
        }
    }
}

/// The link to a message that an address is.
pub fn message(url: &str, style: Style) -> Option<Inline> {
    match Route::parse(url)?.goal {
        Goal::Message { channel, ts, root } => Some(Inline::Message {
            channel,
            ts,
            root,
            url: url.to_owned(),
            style,
        }),
        _ => None,
    }
}

/// The same for a message of the open workspace. Slack shows only those by their author.
pub fn own_message(s: &State, url: &str, style: Style) -> Option<Inline> {
    let link = message(url, style)?;
    (team(s, &Route::parse(url)?.team)? == s.link.account).then_some(link)
}

/// Goes where the address leads, if that is in a workspace of the user. Returns whether it is.
pub fn open(s: &mut State, url: &str, tx: &mut Tx) -> bool {
    let Some(route) = Route::parse(url) else {
        return false;
    };
    let Some(team) = team(s, &route.team) else {
        return false;
    };
    let here = s.engine.is_some() && s.link.account == team;
    if !here || !go(s, &route.goal, url, tx) {
        s.routes.trip = Some(Trip {
            team,
            goal: route.goal,
            url: url.to_owned(),
            entered: here,
            until: None,
        });
        if s.in_window() {
            tx.focus_window("main");
        }
        // The main window goes there in its own turn.
        if let Some(waker) = &s.waker {
            waker();
        }
    }
    true
}

/// Opens an address that another program gave to Taut.
pub fn arrive(s: &mut State, url: &str, tx: &mut Tx) {
    if sign_in::take_link(s, url, tx) || open(s, url, tx) || workflows::open_link(s, url, None, tx)
    {
        return;
    }
    let news = match Route::parse(url) {
        Some(_) => "You are not signed in to the workspace of this link.",
        None => "Taut Native cannot open this link.",
    };
    s.toast(news.into(), tx);
}

/// Goes on with a trip to another workspace, or to a conversation that must load first.
pub fn tick(s: &mut State, now: f64, tx: &mut Tx) -> bool {
    let Some(mut trip) = s.routes.trip.take() else {
        return false;
    };
    let here = s.engine.is_some() && s.link.account == trip.team;
    if !here {
        if trip.entered {
            // The user went somewhere else in the meantime.
            return false;
        }
        trip.entered = true;
        let whole = trip.goal == Goal::Workspace;
        let team = trip.team.clone();
        s.enter_workspace(&team, whole, tx);
        if !whole {
            s.routes.trip = Some(trip);
            tx.wake_after(std::time::Duration::ZERO);
        }
        return true;
    }
    if go(s, &trip.goal, &trip.url, tx) {
        return true;
    }
    if !s.store().booted {
        s.routes.trip = Some(trip);
        return false;
    }
    let until = *trip.until.get_or_insert(now + PATIENCE);
    if now < until {
        s.routes.trip = Some(trip);
        tx.wake_at(until);
        return false;
    }
    s.first_page(tx);
    let news = "This conversation does not exist, or you cannot see it.";
    s.toast(news.into(), tx);
    true
}

/// Goes there if everything for it is loaded.
fn go(s: &mut State, goal: &Goal, url: &str, tx: &mut Tx) -> bool {
    if let Goal::Channel(channel) | Goal::Message { channel, .. } | Goal::Huddle(channel) = goal
        && s.store().channel(channel).is_none()
    {
        s.store().want(channel);
        return false;
    }
    match goal {
        Goal::Workspace => s.first_page(tx),
        Goal::Channel(channel) => s.open_channel(channel, tx),
        Goal::Message { channel, ts, root } => match root {
            Some(root) if root != ts => s.open_reply(channel, *root, *ts, tx),
            // The address of a thread as the browser shows it.
            Some(root) if url.contains("/thread/") => {
                s.open_channel(channel, tx);
                s.open_thread(channel, *root, tx);
            }
            _ => s.open_message(channel, *ts, tx),
        },
        // These need the answers of the workspace itself.
        _ if !s.store().booted => return false,
        Goal::Person(user) => s.message_people(std::slice::from_ref(user), tx),
        Goal::Profile(user) => {
            s.first_page(tx);
            s.open_profile(user, tx);
        }
        Goal::File(file) => {
            s.first_page(tx);
            let params = vec![("file", file.to_string())];
            s.ask("files.info", params, |s, answer, tx| {
                let file = answer.and_then(|mut answer| {
                    serde_json::from_value::<File>(answer["file"].take())
                        .map_err(|error| error.to_string())
                });
                match file {
                    Ok(file) => files::show(s, &file, tx),
                    Err(error) => s.toast(format!("Could not open the file. {error}"), tx),
                }
            });
        }
        Goal::Huddle(channel) => {
            s.open_channel(channel, tx);
            huddle::enter(s, channel, tx);
        }
        Goal::Later => {
            s.open_tab(Tab::Later, tx);
            later::open(s);
        }
        Goal::Preferences => {
            s.first_page(tx);
            settings::open(s, "");
        }
        Goal::Document => {
            s.first_page(tx);
            if !documents::open_link(s, url, tx) {
                s.browse(url, tx);
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_of_slack_name_a_place() {
        let route = |url: &str| Route::parse(url).map(|route| (route.team, route.goal));
        let team = |id: &str| Team::Id(Id::new(id));
        let acme = || Team::Site("acme.slack.com".into());
        let c = || Id::new("C0123ABCD");
        let (ts, root) = (Ts(1_712_345_678_123_456), Ts(1_712_345_000_000_100));
        let message = |root| Goal::Message {
            channel: c(),
            ts,
            root,
        };
        for (url, expected) in [
            ("slack://open", (Team::Here, Goal::Workspace)),
            ("slack://open?team=T01", (team("T01"), Goal::Workspace)),
            (
                "slack://channel?team=T01&id=C0123ABCD",
                (team("T01"), Goal::Channel(c())),
            ),
            (
                "slack://channel?id=C0123ABCD&message=1712345678.123456&team=T01&thread_ts=1712345000.000100",
                (team("T01"), message(Some(root))),
            ),
            (
                "slack://user?team=T01&id=U0ANN",
                (team("T01"), Goal::Person("U0ANN".into())),
            ),
            (
                "https://acme.slack.com/archives/C0123ABCD",
                (acme(), Goal::Channel(c())),
            ),
            (
                "https://ACME.slack.com/archives/C0123ABCD/p1712345678123456",
                (acme(), message(None)),
            ),
            (
                "https://acme.slack.com/archives/C0123ABCD/p1712345678123456?thread_ts=1712345000.000100&cid=C0123ABCD#top",
                (acme(), message(Some(root))),
            ),
            (
                "https://acme.slack.com/team/U0ANN",
                (acme(), Goal::Profile("U0ANN".into())),
            ),
            (
                "https://acme.slack.com/files/U0ANN/F0PLAN/plan.pdf",
                (acme(), Goal::File("F0PLAN".into())),
            ),
            (
                "https://acme.slack.com/docs/T01/F0PLAN",
                (acme(), Goal::Document),
            ),
            (
                "https://app.slack.com/client/T01/C0123ABCD",
                (team("T01"), Goal::Channel(c())),
            ),
            (
                "https://app.slack.com/client/T01/C0123ABCD/thread/C0123ABCD-1712345678.123456",
                (team("T01"), message(Some(ts))),
            ),
            (
                "https://app.slack.com/huddle/T01/C0123ABCD",
                (team("T01"), Goal::Huddle(c())),
            ),
        ] {
            assert_eq!(route(url), Some(expected), "{url}");
        }
    }

    #[test]
    fn other_addresses_lead_nowhere() {
        for url in [
            "https://acme.slack.com",
            "https://acme.slack.com/account/settings",
            "https://acme.slack.com/archives/../../etc",
            "https://acme.slack.com/archives/C0123ABCD/p17x",
            "https://slack.com/help/articles/201355156",
            "https://app.slack.com/workflow-builder/T01/workflow/Wf01",
            "slack://channel?team=T01",
            "slack://channel?id=c%2F..&team=T01",
            "slack://T01/magic-login/123",
            "javascript:alert(1)",
            "file:///archives/C0123ABCD",
            "",
        ] {
            assert_eq!(Route::parse(url), None, "{url}");
        }
    }
}
