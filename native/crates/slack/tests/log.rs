//! The log on its way to Taut's server.

use std::time::{Duration, Instant};

use taut_mock::{Mock, Options};
use taut_slack::trace;

/// The names of all measures in the batches, in order.
fn names(batches: &[serde_json::Value]) -> Vec<&str> {
    let entries = batches
        .iter()
        .flat_map(|batch| batch["entries"].as_array().unwrap());
    entries
        .map(|entry| entry["name"].as_str().unwrap())
        .collect()
}

#[test]
fn a_run_sends_its_log_and_what_the_last_one_left() {
    let mock = Mock::start(&Options {
        messages: 50,
        chatter: false,
        ..Options::default()
    })
    .unwrap();
    let folder = std::env::temp_dir().join(format!("taut-log-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let left = r#"{"v":1,"source":{},"entries":[{"seq":1,"at":1,"kind":"measure","name":"left"}]}"#;
    std::fs::write(folder.join("old.json"), left).unwrap();

    trace::measure("without_leave", 1.0);
    trace::share(true);
    trace::measure("with_leave", 1.0);
    trace::upload(mock.url(), Some(folder.clone()));
    let end = Instant::now() + Duration::from_secs(10);
    while mock.log().len() < 2 {
        assert!(Instant::now() < end, "came: {:?}", mock.log());
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(names(&mock.log()), ["left", "with_leave"]);
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);

    // The rest of a run waits in the folder.
    trace::measure("at_the_end", 1.0);
    trace::finish();
    let files: Vec<_> = std::fs::read_dir(&folder).unwrap().flatten().collect();
    let rest = std::fs::read(files[0].path()).unwrap();
    assert_eq!(
        names(&[serde_json::from_slice(&rest).unwrap()]),
        ["at_the_end"]
    );

    trace::share(false);
    assert!(
        !folder.exists(),
        "nothing waits once the user takes the leave back"
    );
    trace::measure("later", 1.0);
    trace::finish();
    assert!(!folder.exists());
}
