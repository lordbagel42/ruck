//! A whole session that is bound to this device. The mock ends it at the first request that has no
//! correct proof, and checks proofs on its own.

use std::time::{Duration, Instant};

use taut_mock::{Mock, Options};
use taut_slack::client::{FileKind, NewFile, Session};
use taut_slack::magic::{self, Link};
use taut_slack::{Client, Engine, Error, Event};

fn organization() -> Mock {
    let options = Options {
        messages: 200,
        chatter: false,
        enterprise: true,
        ..Options::default()
    };
    // The mock waits for its own runtime, which a thread of another one must not do.
    let start = std::thread::spawn(move || Mock::start(&options).unwrap());
    start.join().unwrap()
}

async fn sign_in(mock: &Mock) -> Session {
    let link = Link::find(&mock.sign_in_link()).unwrap();
    let mut got = magic::exchange(&link, Some(&mock.url())).await.unwrap();
    got.sessions.remove(0)
}

async fn use_all(client: &Client) {
    client.call("auth.test", &[]).await.unwrap();
    client.find("users", "ada").await.unwrap();
    let photo = client.call_with_file(
        "users.setPhoto",
        &[],
        "image".into(),
        "a.png".into(),
        vec![1; 100],
    );
    photo.await.unwrap();
    let file = NewFile {
        name: "note.txt".into(),
        description: String::new(),
        bytes: b"hello".to_vec(),
        kind: Some(FileKind::Snippet("text".into())),
    };
    let ids = client.upload(vec![file], |_| {}).await.unwrap();
    let info = client
        .call("files.info", &[("file", &ids[0])])
        .await
        .unwrap();
    let url = info["file"]["url_private"].as_str().unwrap();
    assert_eq!(client.download(url, 100).await.unwrap(), b"hello");
}

#[tokio::test(flavor = "multi_thread")]
async fn every_kind_of_request_has_a_proof() {
    let mock = organization();
    let session = sign_in(&mock).await;
    assert!(session.key.is_some());
    let client = Client::new(session.clone()).unwrap();
    use_all(&client).await;

    // The socket too, and many requests at the same time.
    let engine = Engine::start(session.clone(), || {}).unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    let mut connected = false;
    while !connected && Instant::now() < end {
        let event = engine.wait(Duration::from_millis(50));
        connected = matches!(event, Some(Event::Connected { .. }));
        tokio::task::yield_now().await;
    }
    assert!(connected, "the socket opens");
    let calls = (0..50).map(|_| client.call("auth.test", &[]));
    let calls = futures_util::future::join_all(calls).await;
    assert!(calls.iter().all(Result::is_ok), "{calls:?}");
    assert_eq!(mock.ended_sessions(), [""; 0]);
    drop(engine);

    // This is what the test is worth: the same session without its key ends at once, for all.
    let stolen = Session {
        key: None,
        ..session
    };
    let stolen = Client::new(stolen).unwrap();
    let error = stolen.call("auth.test", &[]).await.unwrap_err();
    assert_eq!(error, Error::Slack("invalid_auth".into()));
    assert_eq!(mock.ended_sessions(), ["no proof at POST /api/auth.test"]);
    assert!(client.call("auth.test", &[]).await.is_err());
}

/// Any answer can do it, also the one that opens the socket.
#[tokio::test(flavor = "multi_thread")]
async fn slack_can_take_the_binding_away() {
    for at in ["/api/", "/rtm"] {
        let mock = organization();
        let session = sign_in(&mock).await;
        mock.unbind_sessions(at);
        let engine = Engine::start(session, || {}).unwrap();
        let end = Instant::now() + Duration::from_secs(10);
        let session = loop {
            assert!(Instant::now() < end, "the app must hear of it at {at}");
            if let Some(Event::Session(session)) = engine.wait(Duration::from_millis(50)) {
                break *session;
            }
            tokio::task::yield_now().await;
        };
        assert!(session.key.is_none());
        use_all(engine.client()).await;
        use_all(&Client::new(session).unwrap()).await;
    }
}
