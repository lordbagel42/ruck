//! The log on its way to Ruck's server.

use std::time::{Duration, Instant};

use taut_mock::{Mock, Options};
use taut_slack::privacy::{self, Level, Privacy, Share, Topic};
use taut_slack::trace::{self, Report, What};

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
    privacy::allow(&Privacy::of(Level::Basic));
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

    privacy::allow(&Privacy::of(Level::Reports));
    assert!(
        !folder.exists(),
        "nothing waits once the user takes the leave back"
    );
    trace::measure("later", 1.0);
    trace::finish();
    assert!(!folder.exists());

    // Each topic goes its own way.
    let key = |keys: &str, shortcut| {
        let keys = keys.to_owned();
        trace::note(What::Key { keys, shortcut });
    };
    let kinds = || -> Vec<String> {
        let entries = serde_json::to_value(Report::new().context.entries).unwrap();
        let entries = entries.as_array().unwrap().iter();
        let kind = |entry: &serde_json::Value| match &entry["keys"] {
            serde_json::Value::Null => entry["name"].as_str().unwrap().to_owned(),
            keys => format!("{} {}", keys.as_str().unwrap(), entry["times"]),
        };
        entries.map(kind).collect()
    };
    let mut choice = Privacy::of(Level::Nothing);
    privacy::allow(&choice);
    key("Escape", false);
    assert!(kinds().is_empty(), "nothing stays: {:?}", kinds());
    choice.set(Topic::Shortcuts, Share::Always);
    choice.set(Topic::Keys, Share::Reports);
    privacy::allow(&choice);
    trace::measure("never", 1.0);
    for _ in 0..3 {
        key("Down", false);
    }
    key("Ctrl+K", true);
    assert_eq!(kinds(), ["Down 3", "Ctrl+K null"]);
    trace::finish();
    let files: Vec<_> = std::fs::read_dir(&folder).unwrap().flatten().collect();
    let rest = std::fs::read_to_string(files[0].path()).unwrap();
    assert!(rest.contains("Ctrl+K") && !rest.contains("Down"), "{rest}");

    // What was noted before goes too, once the user says never.
    choice.set(Topic::Shortcuts, Share::Never);
    privacy::allow(&choice);
    assert_eq!(kinds(), ["Down 3"]);
    assert!(!folder.exists());
}
