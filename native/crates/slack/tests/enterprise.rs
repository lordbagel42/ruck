//! The client in a workspace of an Enterprise organization, where Slack refuses some methods for
//! some tokens.

use std::time::{Duration, Instant};

use taut_mock::{ME, Mock, Options};
use taut_slack::client::{Session, sign_in};
use taut_slack::{Client, Cmd, Engine, Error, Id, Store, report};

const LIMIT: Duration = Duration::from_secs(10);
/// The user, whose ID starts with `W` in the organization.
const MINE: &str = "W0ME";

fn organization() -> Mock {
    Mock::start(&Options {
        messages: 200,
        chatter: false,
        enterprise: true,
        ..Options::default()
    })
    .unwrap()
}

fn signed_in(mock: &Mock) -> Session {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let session = runtime.block_on(sign_in(&mock.url(), &Mock::cookie(ME)));
    session.unwrap()
}

struct App {
    engine: Engine,
    store: Store,
}

impl App {
    fn new(session: Session) -> Self {
        let mut app = Self {
            engine: Engine::start(session, || {}).unwrap(),
            store: Store::default(),
        };
        app.until("the workspace loads", |store| {
            store.booted && store.connected
        });
        app
    }

    /// Applies events, and asks for what the store wants, until a condition holds.
    fn until(&mut self, what: &str, done: impl Fn(&Store) -> bool) {
        let end = Instant::now() + LIMIT;
        while !done(&self.store) {
            assert!(Instant::now() < end, "timed out waiting until {what}");
            if let Some(cmd) = self.store.take_wanted() {
                self.engine.send(cmd);
            }
            if let Some(event) = self.engine.wait(Duration::from_millis(50)) {
                self.store.apply(event, Instant::now());
            }
        }
    }
}

/// Everything that the app needs from the start on works with the token of the organization
/// alone, without a second try with another token.
#[test]
fn an_organization_opens_with_its_token_alone() {
    let mock = organization();
    let session = Session {
        workspace: None,
        ..signed_in(&mock)
    };
    assert!(session.token.contains("-org-"));
    let mut app = App::new(session);
    assert_eq!(&*app.store.me, MINE);
    assert!(app.store.team.id.starts_with('E'), "{:?}", app.store.team);
    assert_eq!(&**app.store.team.workspace(), "T0MOCK0001");
    let me = app.store.user(MINE).cloned().unwrap();
    assert!(!me.is_from_outside(&app.store.home()));

    let general = Id::from("C0001GENERAL");
    let open = app.store.open(&general);
    app.engine.send(open.unwrap());
    app.until("the messages come", |store| {
        store
            .timeline("C0001GENERAL")
            .is_some_and(|timeline| !timeline.messages.is_empty())
    });
    app.engine.send(Cmd::ChannelInfo(general.clone()));
    app.engine.send(Cmd::Members(general));
    app.until("the people of a channel come", |store| {
        let members = store.members("C0001GENERAL").unwrap_or_default();
        let count = store.channel("C0001GENERAL").and_then(|it| it.members);
        let ada = members.iter().any(|id| **id == *"WADA");
        ada && members.len() > 20 && count == Some(members.len() as u32)
    });
    app.until("an emoji comes when a view names it", |store| {
        let url = store.custom_emoji("blob-yay");
        url.is_some_and(|url| url.contains("/emoji/"))
    });
    app.engine.send(Cmd::FindEmoji {
        query: "ferris".into(),
    });
    app.until("a search finds emoji", |store| {
        store.emoji.contains_key("ferris-ish")
    });
    let mut pages = 0;
    while let Some(cmd) = app.store.more_emoji() {
        app.engine.send(cmd);
        pages += 1;
        let known = app.store.emoji.len();
        app.until("a page of emoji comes", |store| {
            store.emoji.len() > known || store.emoji.len() == 9
        });
        while let Some(event) = app.engine.wait(Duration::from_millis(100)) {
            app.store.apply(event, Instant::now());
        }
    }
    assert_eq!((pages, app.store.emoji.len()), (2, 9));
    app.engine.send(Cmd::FindGroups {
        query: String::new(),
    });
    app.until("the user groups come", |store| !store.usergroups.is_empty());
    let refused = report::problems();
    let refused = refused.iter().filter(|p| p.code.ends_with("_restricted"));
    // The other test asks for this one.
    let refused: Vec<_> = refused.filter(|p| p.what != "users.list").collect();
    assert!(refused.is_empty(), "{refused:?}");
}

#[test]
fn a_method_that_refuses_one_token_gets_the_other() {
    let mock = organization();
    let session = signed_in(&mock);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(async {
        let client = Client::new(session.clone()).unwrap();
        mock.requests();
        for _ in 0..3 {
            let found = client.call("users.list", &[]).await.unwrap();
            assert!(found["members"].to_string().contains("WADA"));
        }
        // The first call finds out which token it takes.
        assert_eq!(mock.requests().len(), 4);

        let alone = Client::new(Session {
            workspace: None,
            ..session
        });
        let error = alone.unwrap().call("users.list", &[]).await.unwrap_err();
        assert_eq!(error, Error::Slack("enterprise_is_restricted".into()));
    });
}
