//! Fills a workspace. The same seed and start time give the same workspace, so screenshots and
//! tests repeat.

use serde_json::{Value, json};

use crate::art::{self, Rng};
use crate::canvas::Canvas;
use crate::world::{Channel, Content, World, ts};

/// The user that a client signs in as by default.
pub const ME: &str = "U0ME";
/// The same person in the second workspace.
pub const ME_TOO: &str = "U1ME";
const DAY: u64 = 86_400_000_000;
const MINUTE: u64 = 60_000_000;

const PEOPLE: &[(&str, &str, &str, &str)] = &[
    ("ada", "Ada Okafor", "Compiler wrangler", "she/her"),
    ("bram", "Bram de Vries", "Infra", "he/him"),
    ("chiyo", "Chiyo Tanaka", "Design", "she/they"),
    ("dmitri", "Dmitri Volkov", "Embedded", "he/him"),
    ("esme", "Esmé Laurent", "Community", "she/her"),
    ("farid", "Farid Haddad", "Games", "he/him"),
    ("grace", "Grace Kim", "PCB club lead", "she/her"),
    ("hugo", "Hugo Martins", "Frontend", "he/they"),
    ("ines", "Inés Romero", "Security", "she/her"),
    ("jonas", "Jonas Berg", "Audio", "he/him"),
    ("kavya", "Kavya Rao", "Data", "she/her"),
    ("leo", "Leo Fischer", "Rust evangelist", "he/him"),
    ("mina", "Mina Park", "Docs", "they/them"),
    ("noor", "Noor Aziz", "Mobile", "she/her"),
    ("oskar", "Oskar Nowak", "Robotics", "he/him"),
    ("priya", "Priya Nair", "Accessibility", "she/her"),
    ("quinn", "Quinn Murphy", "Events", "they/them"),
    ("rosa", "Rosa Silva", "Graphics", "she/her"),
    ("sam", "Sam Rivera", "Backend", "he/him"),
    ("tomo", "Tomo Sato", "3D printing", "he/they"),
    ("uma", "Uma Joshi", "Research", "she/her"),
    ("viktor", "Viktor Lindqvist", "Networking", "he/him"),
    ("wren", "Wren Adler", "Writing", "they/them"),
    ("xiao", "Xiao Chen", "Shaders", "she/her"),
    ("yusuf", "Yusuf Demir", "Ops", "he/him"),
    ("zoe", "Zoe Bennett", "Zine editor", "she/her"),
];

const CHANNELS: &[(&str, &str, &str)] = &[
    (
        "general",
        "Announcements and everything that has no better home",
        ":blob-yay: Be kind. Ask <@UADA> in <#C0003SHIP|ship>. <https://example.com|Ship things>.",
    ),
    ("random", "Anything at all", ""),
    (
        "ship",
        "Show what you made",
        "Post a picture, a link and one sentence",
    ),
    (
        "code",
        "Programming help and code talk",
        "Ask in public, answer in threads",
    ),
    (
        "rust",
        "The language, not the oxide",
        "Current book: Rust Atomics and Locks",
    ),
    (
        "hardware",
        "Boards, solder and smoke",
        "Next board order: Friday",
    ),
    ("design", "Pixels, type and critique", ""),
    (
        "gamedev",
        "Engines, jams and juice",
        "Jam theme vote is open",
    ),
    ("music", "What are you listening to?", ""),
    ("3d-printing", "First layers and last hopes", ""),
    (
        "infra",
        "Servers and the people who miss them",
        "On call: Bram",
    ),
    ("infra-alerts", "Automatic messages", ""),
    (
        "events",
        "Meetups and hackathons",
        "Venue walk-through on Thursday",
    ),
    ("cats", "Cats", "Cats"),
    ("a11y", "Accessibility", ""),
    ("books", "Reading group", ""),
    ("help", "Ask for help here", "Say what you tried"),
    ("team-1", "Team one", ""),
    ("team-2", "Team two", ""),
    ("team-10", "Team ten", ""),
];

const LINES: &[&str] = &[
    "morning everyone :wave:",
    "does anyone have a spare USB-C cable at the space?",
    "I finally got the parser to accept nested comments. It only took *three* rewrites.",
    "that is a really good point",
    "lunch?",
    "ok this is the best thing I have seen all week",
    "The build is green again. It was a missing `Cargo.lock` entry.",
    "can someone review my change when they have a minute? It is about 40 lines, mostly tests",
    ":eyes:",
    "I tried that and it still crashes, but in a _different_ place now",
    "+1",
    "Wait, how does that even work? The docs say the callback runs once, but I get it twice for every click.",
    "I will bring the good soldering iron tomorrow",
    "shipped it :rocket: :rocket: :rocket:",
    "Honestly the hardest part was naming it",
    "does this look aligned to you or have I been staring at it for too long",
    "TIL that `git worktree` exists and my life is different now",
    "we should write this down somewhere",
    "Reminder: the room is booked from 4 to 6, so please pack up before then.",
    "my cat has opinions about the new keyboard",
    "it works on my machine :shrug:",
    "~I think it is DNS~ it was DNS",
    "I made a small tool that turns a folder of photos into a zine. It is rough but it works!",
    "What is everyone using for charts these days?",
    "thanks, that fixed it! :blob-yay:",
    "Can we move the meeting to 3 pm? I have a dentist appointment that I forgot about.",
    "the first layer did *not* stick",
    "I benchmarked both: the hash map is faster under 50 entries, and after that the sorted vector wins by a lot.",
    "oh no",
    "Good news: the parts came. Bad news: they are 0402.",
    "is it possible to learn this power",
    "https://www.rust-lang.org has the install steps",
    "Here is the write-up: <https://example.com/blog/how-we-made-it-fast|How we made it fast>",
    "`cargo test` passes, `cargo clippy` does not",
    "I keep rereading this and I still do not get why the lock is needed there.",
    "someone left a very nice jacket in the lab",
    "no worries at all!",
    "Can confirm, same thing here on Linux.",
    "I'd love to help with that. When do you want to start?",
    "the demo gods were with us today",
    "10:30:45 is when the server restarted, for the record",
    "1 &lt; 2 &amp;&amp; 3 &gt; 2, that part is fine",
    "This took me far too long to figure out, so I am writing it here for whoever finds it next: the sensor needs 5 ms after power-on before the first read, and if you read it earlier it returns the last value from before the reset. It never returns an error. I lost two evenings to this.",
];

const THREAD_LINES: &[&str] = &[
    "Agreed.",
    "Do you have a link?",
    "I can take a look tonight",
    "That fixed it for me, thanks!",
    "Same here. It started after the last update.",
    "Could it be the cache?",
    "It was the cache.",
    "Adding <@U0ME> because they wrote the first version",
    ":this:",
    "What does the log say?",
    "```\nthread 'main' panicked at src/main.rs:42:17:\nindex out of bounds: the len is 3 but the index is 3\n```",
    "Off by one, a classic",
    "I opened an issue for it",
];

const REACTIONS: &[&str] = &[
    "+1",
    "heart",
    "tada",
    "eyes",
    "rocket",
    "joy",
    "100",
    "blob-yay",
    "this",
    "fire",
    "raised_hands",
    "thinking_face",
    "party-ring",
    "wave::skin-tone-4",
];

pub const CHATTER: &[&str] = &[
    "anyone around?",
    "I am about to deploy, please hold your messages :rocket:",
    "ok that worked",
    "just saw this, looks great!",
    "does the projector in room 2 work?",
    "found it: the timeout was in *seconds*, not milliseconds",
    "coffee is ready :coffee:",
    "new blog post is up: <https://example.com/blog/tiny-allocators|Tiny allocators>",
    "I will be 10 minutes late",
    ":blob-yay: :blob-yay:",
    "who changed the wifi password",
    "merged, thank you!",
];

pub struct Options {
    pub seed: u64,
    /// Make the second workspace.
    pub second: bool,
    pub large: bool,
    /// Messages in `#general`. Other channels get a share of it.
    pub messages: usize,
    /// The time of the newest message, in microseconds.
    pub now: u64,
}

/// Zones that keep one offset all year, so that a name and its offset agree.
const ZONES: [(&str, &str, i64); 4] = [
    ("Africa/Lagos", "West Africa Time", 3600),
    ("America/Phoenix", "Mountain Standard Time", -25_200),
    ("Asia/Kolkata", "India Standard Time", 19_800),
    ("Asia/Tokyo", "Japan Standard Time", 32_400),
];

pub fn user(id: &str, handle: &str, name: &str, title: &str, pronouns: &str, base: &str) -> Value {
    let avatar = format!("{base}/public/avatar/{id}.png");
    let (zone, label, offset) = ZONES[art::hash(id) as usize % ZONES.len()];
    json!({
        "id": id, "team_id": "T0MOCK0001", "name": handle, "real_name": name, "deleted": false,
        "color": format!("{:06x}", art::hash(id) & 0xff_ffff),
        "tz": zone, "tz_label": label, "tz_offset": offset, "is_bot": false,
        "is_admin": handle == "esme", "updated": 1_700_000_000,
        "profile": {
            "real_name": name, "display_name": handle, "title": title, "pronouns": pronouns,
            "email": format!("{handle}@example.com"), "phone": "", "status_text": "", "status_emoji": "",
            "team": "T0MOCK0001", "avatar_hash": format!("m{}", id.to_lowercase()), "image_48": avatar, "image_72": avatar, "image_192": avatar, "image_512": avatar,
        },
    })
}

pub fn world(options: &Options, base: &str) -> World {
    if options.second {
        return second(options, base);
    }
    let mut rng = Rng(options.seed);
    let mut world = World {
        team: json!({"id": "T0MOCK0001", "name": "Test Workspace", "domain": "test-workspace", "url": base, "plan": "std", "prefs": prefs(),
            "icon": {"image_88": format!("{base}/public/avatar/T0MOCK0001.png"), "image_132": format!("{base}/public/avatar/T0MOCK0001.png")}}),
        me: ME.into(),
        ..World::default()
    };
    let mut ids: Vec<String> = Vec::new();
    world.users.insert(
        ME.into(),
        user(ME, "you", "You (test user)", "Tester", "they/them", base),
    );
    for (handle, name, title, pronouns) in PEOPLE {
        let id = format!("U{}", handle.to_uppercase());
        let mut info = user(&id, handle, name, title, pronouns, base);
        match *handle {
            "bram" => set_status(&mut info, ":pager:", "On call"),
            "quinn" => set_status(&mut info, ":palm_tree:", "Back on Monday"),
            "rosa" => {
                set_status(&mut info, ":headphones:", "Deep work until 15:00");
                info["profile"]["phone"] = json!("+351 21 555 0142");
                info["profile"]["fields"] = json!({
                    "Xf0MANAGER": {"value": "UESME", "alt": ""},
                    "Xf0OFFICE": {"value": "Lisbon HQ", "alt": ""},
                    "Xf0START": {"value": "2024-03-18", "alt": ""},
                    "Xf0SITE": {"value": "https://example.com/rosa", "alt": "example.com/rosa"},
                    "Xf0ABOUT": {"value": "Shaders, water and skies", "alt": ""},
                });
            }
            // Some people have no display name.
            "uma" | "viktor" => info["profile"]["display_name"] = json!(""),
            _ => {}
        }
        world.users.insert(id.clone(), info);
        if rng.chance(55) {
            world.active.insert(id.clone());
        }
        ids.push(id);
    }
    for (id, name, app, bot) in [
        ("UDEPLOY", "Deploy Bot", "ADEPLOY", "BDEPLOY"),
        ("UISSUES", "Issue Tracker", "AISSUES", "BISSUES"),
    ] {
        let mut info = user(
            id,
            &name.to_lowercase().replace(' ', "_"),
            name,
            "",
            "",
            base,
        );
        info["is_bot"] = json!(true);
        info["profile"]["api_app_id"] = json!(app);
        info["profile"]["bot_id"] = json!(bot);
        world.users.insert(id.into(), info);
    }
    let mut slackbot = user("USLACKBOT", "slackbot", "Slackbot", "", "", base);
    slackbot["profile"]["display_name"] = json!("Slackbot");
    world.users.insert("USLACKBOT".into(), slackbot);

    for name in [
        "blob-yay",
        "this",
        "blob-think",
        "blob-sad",
        "gopher-ish",
        "ferris-ish",
    ] {
        world
            .emoji
            .insert(name.into(), format!("{base}/public/emoji/{name}.png"));
    }
    world.emoji.insert(
        "party-ring".into(),
        format!("{base}/public/emoji/party-ring.gif"),
    );
    world.emoji.insert("yay".into(), "alias:blob-yay".into());
    world.emoji.insert("shipit".into(), "alias:rocket".into());

    let start = options.now - 120 * DAY;
    for (index, (name, purpose, topic)) in CHANNELS.iter().enumerate() {
        let id = format!("C{:04}{}", index + 1, name.to_uppercase().replace('-', ""));
        let mut members: std::collections::BTreeSet<String> = ids
            .iter()
            .filter(|_| index == 0 || rng.chance(60))
            .cloned()
            .collect();
        // Three channels are left for the user to find and join.
        if !matches!(*name, "books" | "team-10" | "a11y") {
            members.insert(ME.into());
        }
        world.channels.insert(
            id.clone(),
            Channel {
                info: json!({
                    "id": id, "name": name, "is_channel": true, "is_private": *name == "team-1", "is_archived": false,
                    "is_general": index == 0, "created": start / 1_000_000, "creator": "UESME",
                    "topic": {"value": topic}, "purpose": {"value": purpose},
                }),
                members,
                ..Channel::default()
            },
        );
        let count = if index == 0 {
            options.messages
        } else {
            options.messages / (3 + index)
        };
        if *name == "infra-alerts" {
            alerts(&mut world, &id, count, options.now, &mut rng);
        } else {
            chat(&mut world, &id, count, options.now, &mut rng, base);
        }
    }
    showcase(&mut world, "C0001GENERAL", options.now, base);
    let design = CHANNELS.iter().position(|(name, ..)| *name == "design");
    let design = design.map_or(1, |index| index + 1);
    parts(
        &mut world,
        &format!("C{design:04}DESIGN"),
        options.now,
        base,
    );

    for (index, other) in [
        "UADA",
        "ULEO",
        "UCHIYO",
        "UESME",
        "UPRIYA",
        "USAM",
        "UQUINN",
        "USLACKBOT",
        "UDEPLOY",
    ]
    .into_iter()
    .enumerate()
    {
        let id = format!("D{:04}DIRECT", index + 1);
        world.channels.insert(
            id.clone(),
            Channel {
                info: json!({"id": id, "is_im": true, "created": start / 1_000_000}),
                members: [ME.to_owned(), other.to_owned()].into(),
                ..Channel::default()
            },
        );
        let last = options.now - (index as u64 * 7 + 2) * 60 * MINUTE;
        let count = if other.starts_with("USLACK") || other == "UDEPLOY" {
            1
        } else {
            24
        };
        for step in 0..count {
            let author = if rng.chance(45) && count > 1 {
                ME
            } else {
                other
            };
            let text = if other == "USLACKBOT" {
                "Hello, I am Slackbot. This is a local test workspace, so nothing here leaves your computer."
            } else {
                *rng.pick(LINES)
            };
            put(
                &mut world,
                &id,
                author,
                text,
                last - (count - 1 - step) as u64 * 11 * MINUTE - rng.draw() % MINUTE,
            );
        }
        let read = if index < 2 {
            last - 12 * MINUTE
        } else {
            options.now
        };
        world.reads.insert((ME.into(), id), read);
    }
    links(
        &mut world,
        &format!("C{design:04}DESIGN"),
        options.now,
        base,
    );
    let mut controls = crate::apps::controls();
    controls["ts"] = json!(ts(options.now - 49 * MINUTE));
    controls["type"] = json!("message");
    world.insert("D0009DIRECT", controls).ok();
    let mut controls = crate::apps::old_controls();
    controls["ts"] = json!(ts(options.now - 50 * MINUTE));
    controls["type"] = json!("message");
    world.insert("D0009DIRECT", controls).ok();
    for line in lines_of_slack(options.now - 3 * DAY) {
        world.insert("C0009MUSIC", line).expect("a seeded channel");
    }
    let group = "G0001GROUP";
    let members = [ME, "UGRACE", "UTOMO", "UDMITRI"].map(str::to_owned).into();
    world.channels.insert(
        group.into(),
        Channel {
            info: json!({"id": group, "name": "mpdm-dmitri--grace--tomo--you-1", "is_mpim": true, "is_private": true, "created": start / 1_000_000}),
            members,
            ..Channel::default()
        },
    );
    for step in 0..12 {
        let author = *rng.pick(&["UGRACE", "UTOMO", "UDMITRI"]);
        let text = *rng.pick(LINES);
        put(
            &mut world,
            group,
            author,
            text,
            options.now - (14 - step) * 37 * MINUTE,
        );
    }
    world.reads.insert((ME.into(), group.into()), options.now);

    // Most channels are read; a few are not.
    let channels: Vec<String> = world
        .channels
        .keys()
        .filter(|id| id.starts_with('C'))
        .cloned()
        .collect();
    for id in channels {
        let name = world.channels[&id].info["name"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let read = match name.as_str() {
            "ship" | "rust" | "cats" => options.now - 5 * 60 * MINUTE,
            "general" => options.now - 175 * MINUTE,
            _ => options.now,
        };
        world.reads.insert((ME.into(), id), read);
    }
    put(
        &mut world,
        "C0005RUST",
        "ULEO",
        "<@U0ME> can you look at the lifetime question above? You explained it so well last time.",
        options.now - 9 * MINUTE,
    );
    world.muted = vec!["C0012INFRAALERTS".into()];
    world.sections = json!([
        {"channel_section_id": "S1", "name": "", "type": "stars", "next_channel_section_id": "S2",
         "channel_ids_page": {"channel_ids": ["C0001GENERAL", "C0003SHIP"], "count": 2}},
        {"channel_section_id": "S2", "name": "Making", "emoji": "hammer_and_wrench", "type": "standard", "next_channel_section_id": "S3",
         "channel_ids_page": {"channel_ids": ["C0004CODE", "C0005RUST", "C0006HARDWARE", "C00103DPRINTING"], "count": 4}},
        {"channel_section_id": "S3", "name": "Channels", "type": "channels", "next_channel_section_id": "S4", "channel_ids_page": {"channel_ids": []}},
        {"channel_section_id": "S4", "name": "Direct Messages", "type": "direct_messages", "next_channel_section_id": null, "channel_ids_page": {"channel_ids": []}},
    ]);
    canvases(&mut world, options.now);
    crate::lists::seed(&mut world, options.now);
    talk_about_picture(&mut world, "C0003SHIP", options.now, base);
    world.outbox.clear();
    keep(&mut world, options.now);
    world.seed_connect(options.now);
    world.seed_admin();
    world.seed_collections();
    world.seed_workflows(|minutes| ts(options.now - minutes * MINUTE));
    past_huddles(&mut world, options.now);
    if options.large {
        crate::crowd::fill(&mut world, options.now, base);
    }
    world
}

fn past_huddles(world: &mut World, now: u64) {
    let mut add = |channel: &str, ago: u64, took: u64, people: &[&str], thread: &[&str], topic| {
        world.add_past_huddle(channel, (now - ago * MINUTE, took), people, thread, topic);
    };
    let day = 24 * 60;
    add("D0001DIRECT", 3 * 60, 14, &["UADA", ME], &[], "");
    add(
        "C0005RUST",
        day + 200,
        42,
        &["ULEO", ME, "USAM", "UKAVYA"],
        &[
            "Notes: the parser moves to its own crate on Friday.",
            "I will write the tests for it.",
        ],
        "Parser plan",
    );
    add("D0004DIRECT", 2 * day, 1, &["UESME"], &[], "");
    add(
        "C0005RUST",
        4 * day,
        25,
        &["USAM", ME, "ULEO"],
        &["Thanks everyone"],
        "",
    );
    add(
        "C0006HARDWARE",
        6 * day + 90,
        63,
        &[ME, "UGRACE", "UOSKAR", "UTOMO", "UVIKTOR", "UDMITRI"],
        &[],
        "",
    );
    add(
        "G0001GROUP",
        11 * day,
        31,
        &["UGRACE", ME, "UTOMO"],
        &[],
        "Board order",
    );
    add(
        "C0007DESIGN",
        40 * day,
        8,
        &["UCHIYO", ME],
        &["The new icons are in the file"],
        "",
    );
}

/// A small workspace with other people, for a client that has two of them.
/// The settings of a workspace that change what a client offers.
fn prefs() -> Value {
    json!({"allow_workflow_export": true, "allow_video_clips": true, "allow_audio_clips": true, "allow_media_transcriptions": true,
        "allow_native_gif_picker": true, "atlas_profiles_access": "everyone",
        "atlas_org_charts_access": "everyone_except_guest_external", "workflow_builder_enabled": true, "who_can_create_workflows": {"type": ["regular"]}})
}

fn second(options: &Options, base: &str) -> World {
    const TEAM: &str = "T0MOCK0002";
    let mut rng = Rng(options.seed);
    let icon = format!("{base}/public/avatar/{TEAM}.png");
    let mut world = World {
        team: json!({"id": TEAM, "name": "Second Workspace", "domain": "second-workspace", "url": base, "prefs": prefs(),
            "icon": {"image_88": icon, "image_132": icon}}),
        me: ME_TOO.into(),
        ..World::default()
    };
    let people = [
        (ME_TOO, "you", "You (test user)"),
        ("U1ALBA", "alba", "Alba Conti"),
        ("U1BORIS", "boris", "Boris Petrov"),
        ("U1CLEO", "cleo", "Cleo Martin"),
        ("U1DIEGO", "diego", "Diego Cruz"),
    ];
    for (id, handle, name) in people {
        let mut info = user(id, handle, name, "", "", base);
        info["team_id"] = json!(TEAM);
        info["profile"]["team"] = json!(TEAM);
        world.users.insert(id.into(), info);
    }
    world.active.insert("U1ALBA".into());
    let start = options.now - 120 * DAY;
    let everyone = || people.map(|(id, ..)| id.to_owned()).into();
    let topics = [
        ("C1LOBBY", "lobby", "Where everything starts"),
        ("C1GARDEN", "garden", "Beds, bees and compost"),
        ("C1KITCHEN", "kitchen", "Who cooks tonight?"),
    ];
    for (index, (id, name, purpose)) in topics.into_iter().enumerate() {
        let info = json!({
            "id": id, "name": name, "is_channel": true, "is_private": false, "is_archived": false,
            "is_general": index == 0, "created": start / 1_000_000, "creator": "U1ALBA",
            "topic": {"value": ""}, "purpose": {"value": purpose},
        });
        let channel = Channel {
            info,
            members: everyone(),
            ..Channel::default()
        };
        world.channels.insert(id.into(), channel);
        let count = options.messages.min(200) / (index + 1);
        chat(&mut world, id, count, options.now, &mut rng, base);
        // The garden has news, and the rest is read.
        let read = options.now - if index == 1 { 6 * 60 * MINUTE } else { 0 };
        world.reads.insert((ME_TOO.into(), id.into()), read);
    }
    let direct = "D1ALBA";
    let channel = Channel {
        info: json!({"id": direct, "is_im": true, "created": start / 1_000_000}),
        members: [ME_TOO.to_owned(), "U1ALBA".to_owned()].into(),
        ..Channel::default()
    };
    world.channels.insert(direct.into(), channel);
    for (minutes, author, text) in [
        (90, ME_TOO, "I can water the tomatoes on Friday"),
        (31, "U1ALBA", "Perfect, thank you!"),
        (30, "U1ALBA", "The key is under the blue pot :potted_plant:"),
    ] {
        let at = options.now - minutes * MINUTE;
        put(&mut world, direct, author, text, at);
    }
    let read = options.now - 60 * MINUTE;
    world.reads.insert((ME_TOO.into(), direct.into()), read);
    world.sections = json!([]);
    world.outbox.clear();
    world
}

/// A channel canvas in `#code`, and one that Mina shared in `#ship`.
fn canvases(world: &mut World, now: u64) {
    let guide = "Everything a new person needs. Ask ![](@UADA) when something is missing.\n\n\
        ## Set up\n\n1. Clone the repository\n2. Run `cargo test`\n3. Read the [guide](https://example.com/guide)\n\n\
        ## Rules\n\n- **Small** changes\n    - One idea in each\n- *Every* fix has a test\n- ~~Force pushes~~\n\n\
        > Ask in public, answer in threads.\n\n\
        ## This week\n\n- [x] Move the parser :tada:\n- [ ] Measure the scroll\n- [ ] Write to ![](#C0005RUST)\n\n\
        ```\nfn main() {\n    println!(\"hello\");\n}\n```\n\n\
        ## Who does what\n\n| Area | Person | State |\n|---|---|---|\n| Parser | ![](@UADA) | **done** |\n| Scroll | ![](@ULEO) | open |\n\n---\n\n\
        ![](https://example.com/blog/how-we-made-it-fast)\n";
    let id = world.add_canvas("UADA", Some("C0004CODE"), Canvas::new("How we work", guide));
    let section = world.canvases[&id]
        .section("Ask in public")
        .unwrap_or_default();
    let place = crate::documents::comments(&id);
    let root = world
        .section_thread(
            &place,
            &section,
            "Ask in public, answer in threads.",
            now - 60 * MINUTE,
        )
        .expect("a seeded thread");
    for (user, text, age) in [
        ("ULEO", "Does this go for on-call questions too?", 50),
        ("UADA", "Yes, but page somebody first.", 42),
    ] {
        let reply = json!({"type": "message", "user": user, "text": text, "thread_ts": ts(root), "ts": ts(now - age * MINUTE)});
        world.insert(&place, reply).expect("a seeded thread");
    }
    world.documents.forget(&id);
    for (user, days) in [("UWREN", 6), ("ULEO", 3), ("UADA", 1)] {
        world.keep_version(&id, user, now - days * 24 * 60 * MINUTE);
    }
    templates(world);
    let plan = "Doors open at 19:00. Bring something that moves.\n\n\
        ::: {.callout}\n:bulb: The projector takes **HDMI only**, so bring an adapter.\n\n- Ask Quinn for the spare one\n:::\n\n\
        ::: {.layout}\n::: {.column}\n## Talks\n\n- Ada: a compiler in a weekend\n- Leo: sorting, but wrong\n:::\n\
        ::: {.column}\n## Games\n\n- Wren: a maze in 1 KB\n- Sam: chess for 3 people\n:::\n:::\n\n## To do\n\n- [ ] Order pizza\n- [ ] Test the projector\n";
    let id = world.add_canvas("UMINA", None, Canvas::new("Demo night", plan));
    let file = world.file_info[&id].clone();
    let message = json!({"type": "message", "user": "UMINA", "text": "The plan for demo night, please add your talk:", "files": [file], "ts": ts(now - 4 * 60 * MINUTE)});
    world
        .insert("C0003SHIP", message)
        .expect("a seeded channel");
}

/// Talk about the newest picture in a channel, with a later one.
fn talk_about_picture(world: &mut World, channel: &str, now: u64, base: &str) {
    let mut messages = world.channels[channel].messages.iter().rev();
    let found = messages.find(|(_, message)| message["text"] == "here is what it looks like now");
    let Some(root) = found.map(|(_, message)| message["ts"].clone()) else {
        return;
    };
    let scene = Content::Scene {
        seed: "ship-later".into(),
        width: 1280,
        height: 800,
    };
    let later = world.add_file("evening.png", "image/png", scene, base);
    for (age, user, text, files) in [
        (
            30,
            "UADA",
            "The sky is so good. Is that one gradient?",
            json!([]),
        ),
        (24, "UWREN", "Two, and some noise on top", json!([])),
        (
            18,
            "UWREN",
            "This is the evening one, in full size",
            json!([later]),
        ),
        (5, "ULEO", "I want this as a poster", json!([])),
    ] {
        let reply = json!({"type": "message", "user": user, "text": text, "thread_ts": root, "ts": ts(now - age * MINUTE), "files": files});
        world.insert(channel, reply).expect("a seeded thread");
    }
}

fn set_status(user: &mut Value, emoji: &str, text: &str) {
    user["profile"]["status_emoji"] = json!(emoji);
    user["profile"]["status_text"] = json!(text);
}

/// What Slack itself writes in a conversation, from the time of the user's own arrival on.
fn lines_of_slack(from: u64) -> Vec<Value> {
    let person = |user: &str, subtype: &str, words: &str| json!({"type": "message", "user": user, "subtype": subtype, "text": words});
    let step = |user: &str, subtype: &str, by: Option<&str>| {
        let verb = if subtype == "channel_join" {
            "joined"
        } else {
            "left"
        };
        let mut line = person(user, subtype, &format!("<@{user}> has {verb} the channel"));
        if let Some(by) = by {
            line["inviter"] = json!(by);
        }
        line
    };
    let mut topic = person(
        "UYUSUF",
        "channel_topic",
        "set the channel topic: Loud, but *kind*. :wave:",
    );
    topic["topic"] = json!("Loud, but *kind*. :wave:");
    let mut name = person(
        "UYUSUF",
        "channel_name",
        "has renamed the channel from \"noise\" to \"music\"",
    );
    (name["old_name"], name["name"]) = (json!("noise"), json!("music"));
    let said = |user: &str, text: &str| json!({"type": "message", "user": user, "text": text});
    let mut lines = vec![
        step(ME, "channel_join", Some("UMINA")),
        said("UADA", "Welcome! The playlist is in the canvas."),
        step("UZOE", "channel_join", Some("UADA")),
        step("UTOMO", "channel_join", Some("UADA")),
        step("UBRAM", "channel_join", None),
        step("UWREN", "channel_leave", None),
        step("UZOE", "channel_leave", None),
        step("UZOE", "channel_join", Some("UADA")),
        topic,
        name,
        said("UYUSUF", "Same people, better name."),
        person("UYUSUF", "channel_archive", "archived the channel"),
        person("UYUSUF", "channel_unarchive", "un-archived the channel"),
        person(
            "UYUSUF",
            "channel_posting_permissions",
            "set posting permissions",
        ),
    ];
    for (line, at) in lines.iter_mut().zip(0..) {
        line["ts"] = json!(ts(from + at * 1_000_000));
    }
    lines
}

fn put(world: &mut World, channel: &str, user: &str, text: &str, at: u64) {
    let message = json!({"type": "message", "user": user, "text": text, "ts": ts(at)});
    world.insert(channel, message).expect("a seeded channel");
}

/// Ordinary talk: bursts by a few people, with threads, reactions, joins and pictures.
fn chat(world: &mut World, channel: &str, count: usize, now: u64, rng: &mut Rng, base: &str) {
    let people: Vec<String> = world.channels[channel]
        .members
        .iter()
        .filter(|user| **user != world.me)
        .cloned()
        .collect();
    let mut at = now - 100 * DAY;
    let step = (now - at) / count.max(1) as u64;
    let mut author = people[0].clone();
    for index in 0..count {
        // Bursts: most messages follow the one before them closely.
        at = now - (count - index) as u64 * step + rng.draw() % (step / 3).max(1);
        if !rng.chance(35) {
            author.clone_from(rng.pick(&people));
        }
        let mut message =
            json!({"type": "message", "user": author, "ts": ts(at), "text": *rng.pick(LINES)});
        match rng.below(100) {
            0..=2 => {
                message["subtype"] = json!("channel_join");
                message["text"] = json!(format!("<@{author}> has joined the channel"));
            }
            3..=5 => {
                let name = format!("picture-{index}.png");
                let size = *rng.pick(&[(480, 320), (640, 360), (320, 420)]);
                let scene = Content::Scene {
                    seed: format!("{channel}{index}"),
                    width: size.0,
                    height: size.1,
                };
                message["files"] = json!([world.add_file(&name, "image/png", scene, base)]);
                message["text"] = json!("here is what it looks like now");
            }
            6..=8 => {
                message["text"] = json!(format!("<@{}> what do you think?", rng.pick(&people)))
            }
            9 => message["edited"] = json!({"user": author, "ts": ts(at + MINUTE)}),
            _ => {}
        }
        if rng.chance(22) && message["subtype"].is_null() {
            let mut reactions = Vec::new();
            for _ in 0..=rng.below(3) {
                let name = *rng.pick(REACTIONS);
                if reactions.iter().any(|known: &Value| known["name"] == name) {
                    continue;
                }
                let mut users: Vec<&String> = people.iter().filter(|_| rng.chance(18)).collect();
                if users.is_empty() {
                    users.push(rng.pick(&people));
                }
                reactions.push(json!({"name": name, "count": users.len(), "users": users}));
            }
            message["reactions"] = json!(reactions);
        }
        let threaded = rng.chance(9) && message["subtype"].is_null();
        world.insert(channel, message).expect("a seeded channel");
        if threaded {
            let root = ts(at);
            for reply in 0..=rng.below(7) as u64 {
                let reply_at = at + (reply + 1) * 20_000_000 + rng.draw() % 9_000_000;
                if reply_at < now {
                    let message = json!({"type": "message", "user": rng.pick(&people), "thread_ts": root, "ts": ts(reply_at), "text": *rng.pick(THREAD_LINES)});
                    world.insert(channel, message).expect("a seeded thread");
                }
            }
            // The user follows some of them and has read those.
            if at.is_multiple_of(5) {
                let key = (ME.to_owned(), channel.to_owned(), at);
                world.subscriptions.entry(key).or_default().last_read = now;
            }
        }
    }
}

fn alerts(world: &mut World, channel: &str, count: usize, now: u64, rng: &mut Rng) {
    for index in 0..count {
        let at = now - (count - index) as u64 * 47 * MINUTE;
        let failed = rng.chance(20);
        let (color, word) = if failed {
            ("e01e5a", "failed")
        } else {
            ("2eb67d", "succeeded")
        };
        let number = 4_000 + index;
        world
            .insert(channel, json!({
                "type": "message", "subtype": "bot_message", "bot_id": "BDEPLOY", "app_id": "ADEPLOY", "username": "Deploy Bot", "text": "", "ts": ts(at),
                "bot_profile": {"id": "BDEPLOY", "name": "Deploy Bot", "app_id": "ADEPLOY"},
                "icons": {"emoji": ":package:"},
                "attachments": [{
                    "color": color, "title": format!("Deploy #{number} {word}"), "title_link": format!("https://example.com/deploys/{number}"),
                    "text": format!("`main` to *production* in {} s", 40 + rng.below(90)),
                    "fields": [{"title": "Branch", "value": "main", "short": true}, {"title": "Author", "value": *rng.pick(&["Bram", "Yusuf"]), "short": true}],
                    "footer": "deploys",
                }],
            }))
            .expect("a seeded channel");
    }
}

/// One message for each thing the client must draw, at the end of `#general`.
fn showcase(world: &mut World, channel: &str, now: u64, base: &str) {
    let mut at = now - 170 * MINUTE;
    let mut add = |world: &mut World, mut message: Value| {
        at += 4 * MINUTE;
        message["type"] = json!("message");
        message["ts"] = json!(ts(at));
        world.insert(channel, message).expect("a seeded channel");
        ts(at)
    };
    add(
        world,
        json!({"user": "UESME", "text": "Welcome to the test workspace", "blocks": [{"type": "rich_text", "elements": [
        {"type": "rich_text_section", "elements": [
            {"type": "text", "text": "Welcome! ", "style": {"bold": true}}, {"type": "emoji", "name": "tada"},
            {"type": "text", "text": " This week:\n"}]},
        {"type": "rich_text_list", "style": "bullet", "indent": 0, "elements": [
            {"type": "rich_text_section", "elements": [{"type": "text", "text": "Demo night is on "}, {"type": "text", "text": "Thursday", "style": {"bold": true}}]},
            {"type": "rich_text_section", "elements": [{"type": "text", "text": "Board orders close on Friday, details in "}, {"type": "channel", "channel_id": "C0006HARDWARE"}]}]},
        {"type": "rich_text_list", "style": "bullet", "indent": 1, "elements": [
            {"type": "rich_text_section", "elements": [{"type": "text", "text": "ask "}, {"type": "user", "user_id": "UGRACE"}, {"type": "text", "text": " for a coupon"}]}]},
        {"type": "rich_text_list", "style": "bullet", "indent": 0, "elements": [
            {"type": "rich_text_section", "elements": [{"type": "text", "text": "The lab opens at "}, {"type": "text", "text": "09:00", "style": {"code": true}}]}]},
    ]}], "reactions": [
        {"name": "tada", "count": 5, "users": ["UADA", "UBRAM", "UCHIYO", "ULEO", "UROSA"]},
        {"name": "blob-yay", "count": 2, "users": [ME, "UHUGO"]},
        {"name": "party-ring", "count": 1, "users": ["UXIAO"]}]}),
    );
    add(
        world,
        json!({"user": "UADA", "text": "The hot loop now fits in one cache line:\n```\nfn sum(values: &[f32]) -> f32 {\n    values.chunks_exact(8)\n        .map(|chunk| chunk.iter().sum::&lt;f32&gt;())\n        .sum()\n}\n```\nIt is about *3 times* faster than the version from `main`."}),
    );
    let root = add(
        world,
        json!({"user": "ULEO", "text": "&gt; It is about 3 times faster\nHow did you measure that? I would like to run the same thing on my laptop."}),
    );
    for (index, (user, text)) in [
        ("UADA", "`cargo bench`, 200 samples, on AC power"),
        (
            "ULEO",
            "Thanks! I get 2.7 times on a six-year-old machine, so that holds up.",
        ),
        ("UKAVYA", "Could you add the numbers to the write-up?"),
        (ME, "I can do that this afternoon."),
        ("UADA", "Perfect :heart: The raw data is in the repo."),
    ]
    .into_iter()
    .enumerate()
    {
        let reply = json!({"type": "message", "user": user, "text": text, "thread_ts": root, "ts": ts(now - (40 - index as u64 * 6) * MINUTE)});
        world.insert(channel, reply).expect("a seeded thread");
    }
    if let Some(subscription) = world
        .subscriptions
        .iter_mut()
        .find(|((user, _, at), _)| user == ME && ts(*at) == root)
    {
        subscription.1.last_read = now - 21 * MINUTE;
    }
    let scene = Content::Scene {
        seed: "showcase".into(),
        width: 960,
        height: 540,
    };
    let picture = world.add_file("sunset-render.png", "image/png", scene, base);
    add(
        world,
        json!({"user": "UROSA", "text": "The new sky shader is done. No textures, only maths.", "files": [picture],
        "reactions": [{"name": "fire", "count": 4, "users": ["UXIAO", "UFARID", "UADA", ME]}, {"name": "heart", "count": 3, "users": ["UCHIYO", "UZOE", "UWREN"]}]}),
    );
    let notes = world.add_file(
        "meeting-notes.txt",
        "text/plain",
        Content::Bytes(b"1. Demo night\n2. Board order\n3. Snacks\n".to_vec()),
        base,
    );
    let schematic = world.add_file(
        "badge-v2.pdf",
        "application/pdf",
        Content::Bytes(b"%PDF-1.4 test".to_vec()),
        base,
    );
    add(
        world,
        json!({"user": "UGRACE", "text": "Notes and the badge schematic", "files": [notes, schematic]}),
    );
    add(
        world,
        json!({"user": "UHUGO", "text": "Good read: <https://example.com/blog/how-we-made-it-fast>", "attachments": [{
        "service_name": "Example Blog", "title": "How we made it fast", "title_link": "https://example.com/blog/how-we-made-it-fast", "from_url": "https://example.com/blog/how-we-made-it-fast",
        "text": "Most of the time went into work that nobody needed. This is the story of how we stopped doing it, one flame graph at a time.",
        "thumb_url": format!("{base}/public/scene/blog.png")}]}),
    );
    add(
        world,
        json!({"user": "UISSUES", "bot_id": "BISSUES", "app_id": "AISSUES", "bot_profile": {"id": "BISSUES", "name": "Issue Tracker"}, "text": "New issue", "blocks": [
        {"type": "header", "text": {"type": "plain_text", "text": ":bug: Scroll position jumps on resize"}},
        {"type": "section", "text": {"type": "mrkdwn", "text": "*#218* opened by <@UPRIYA>\nThe list moves by one row when the window gets narrower."},
         "fields": [{"type": "mrkdwn", "text": "*Priority*\nHigh"}, {"type": "mrkdwn", "text": "*Component*\nMessage list"}]},
        {"type": "actions", "elements": [
            {"type": "button", "text": {"type": "plain_text", "text": "Open issue"}, "action_id": "open", "url": "https://example.com/issues/218", "style": "primary"},
            {"type": "button", "text": {"type": "plain_text", "text": "Assign to me"}, "action_id": "take"}]},
        {"type": "context", "elements": [{"type": "mrkdwn", "text": "Tracker • today"}]}]}),
    );
    let mut group = Vec::new();
    for (name, width, height) in [
        ("front.png", 800, 600),
        ("side.png", 480, 640),
        ("wiring.png", 1200, 500),
        ("loading.gif", 64, 64),
    ] {
        let (seed, kind) = (
            name.to_owned(),
            name.rsplit_once('.').unwrap_or(("", "png")).1,
        );
        let content = if kind == "gif" {
            Content::Bytes(crate::art::spinner(64, 16))
        } else {
            Content::Scene {
                seed,
                width,
                height,
            }
        };
        let mut file = world.add_file(name, &format!("image/{kind}"), content, base);
        file["original_w"] = json!(width);
        file["original_h"] = json!(height);
        group.push(file);
    }
    add(
        world,
        json!({"user": "UBRAM", "text": "The prototype from every side", "files": group}),
    );
    let source = "use std::collections::HashMap;\n\n/// Counts words.\npub fn count(text: &str) -> HashMap<&str, usize> {\n    let mut out = HashMap::new();\n    for word in text.split_whitespace() {\n        // One entry for each word.\n        *out.entry(word).or_default() += 1;\n    }\n    out\n}\n\nfn main() {\n    println!(\"{:?}\", count(\"a b a\"));\n}\n";
    let mut snippet = world.add_file(
        "count.rs",
        "text/plain",
        Content::Bytes(source.as_bytes().to_vec()),
        base,
    );
    let first: Vec<&str> = source.lines().take(12).collect();
    merge(
        &mut snippet,
        json!({"mode": "snippet", "filetype": "rust", "pretty_type": "Rust", "preview": first.join("\n"), "lines": 15, "lines_more": 3}),
    );
    add(
        world,
        json!({"user": "UXIAO", "text": "Is there a shorter way to write this?", "files": [snippet]}),
    );
    let quoted = ts(at_of(world, channel, "fits in one cache line"));
    add(
        world,
        json!({"user": "UTOMO", "text": "This is the one I meant", "attachments": [{
            "is_msg_unfurl": true, "is_share": true, "channel_id": channel, "ts": quoted, "author_id": "UADA", "author_name": "Ada", "color": "D0D0D0",
            "from_url": format!("https://test-workspace.slack.com/archives/{channel}/p{}", quoted.replace('.', "")),
            "text": "The hot loop now fits in one cache line. It is about *3 times* faster than the version from `main`.", "footer": "Posted in #general"}]}),
    );
    let private = world
        .channels
        .iter()
        .find_map(|(id, channel)| (channel.info["name"] == "team-1").then(|| id.clone()));
    let line = |text: &str| json!({"type": "rich_text_section", "elements": [{"type": "text", "text": text}]});
    let items = [
        "$75 for each person who comes",
        "T-shirts",
        "Lanyards",
        "Pins",
        "Stickers",
        "Prizes",
    ];
    let blocks = json!([{"type": "rich_text", "elements": [
        line("So that it is written down, this is what you get:"),
        {"type": "rich_text_list", "style": "bullet", "indent": 0, "elements": items.map(line)},
        line("All that is more has to come from sponsors.")]}]);
    let reply = quoted.clone();
    add(
        world,
        json!({"user": "UTOMO", "text": "Saving this", "attachments": [{
            "is_msg_unfurl": true, "is_share": true, "is_reply_unfurl": true, "channel_id": private, "ts": reply, "author_id": "UGRACE", "author_name": "Grace", "color": "D0D0D0",
            "from_url": format!("https://test-workspace.slack.com/archives/{}/p{}?thread_ts={quoted}", private.as_deref().unwrap_or_default(), reply.replace('.', "")),
            "text": "So that it is written down, this is what you get:", "message_blocks": [{"team": "T0001TEST", "channel": private, "ts": reply, "message": {"blocks": blocks}}],
            "footer": "From a thread in team-1"}]}),
    );
    add(
        world,
        json!({"user": "UPRIYA", "text": "Release plan", "blocks": [
            {"type": "rich_text", "elements": [
                {"type": "rich_text_section", "elements": [{"type": "text", "text": "Release plan", "style": {"bold": true}}, {"type": "text", "text": ", "}, {"type": "text", "text": "not final", "style": {"italic": true, "strike": true}}, {"type": "text", "text": " agreed", "style": {"underline": true}}]},
                {"type": "rich_text_header", "level": 2, "elements": [{"type": "text", "text": "What comes "}, {"type": "text", "text": "first", "style": {"italic": true}}],
                    "fallback": {"type": "rich_text_section", "elements": [{"type": "text", "text": "What comes first", "style": {"bold": true}}]}},
                {"type": "rich_text_list", "style": "ordered", "indent": 0, "elements": [
                    {"type": "rich_text_section", "elements": [{"type": "text", "text": "Freeze the branch"}]},
                    {"type": "rich_text_section", "elements": [{"type": "text", "text": "Build and test on every system that we support, also the slow one in the corner of the lab"}]}]},
                {"type": "rich_text_list", "style": "ordered", "indent": 1, "elements": [
                    {"type": "rich_text_section", "elements": [{"type": "text", "text": "Linux"}]},
                    {"type": "rich_text_section", "elements": [{"type": "text", "text": "macOS"}]}]},
                {"type": "rich_text_quote", "elements": [{"type": "text", "text": "Ship when it is ready, and not before."}]},
                {"type": "rich_text_divider"},
                {"type": "rich_text_section", "elements": [{"type": "text", "text": "Sign-off is on Friday."}]}]},
            {"type": "table", "rows": [
                [{"type": "raw_text", "text": "System"}, {"type": "raw_text", "text": "Owner"}, {"type": "raw_text", "text": "State"}],
                [{"type": "raw_text", "text": "Linux"}, {"type": "rich_text", "elements": [{"type": "rich_text_section", "elements": [{"type": "user", "user_id": "UBRAM"}]}]}, {"type": "raw_text", "text": "Done"}],
                [{"type": "raw_text", "text": "macOS"}, {"type": "rich_text", "elements": [{"type": "rich_text_section", "elements": [{"type": "user", "user_id": "UGRACE"}]}]}, {"type": "raw_text", "text": "Waits for signing"}]]},
            {"type": "divider"},
            {"type": "image", "image_url": format!("{base}/public/scene/plan.png"), "alt_text": "The plan as a picture", "image_width": 320, "image_height": 200, "title": {"type": "plain_text", "text": "The road ahead"}}]}),
    );
    add(
        world,
        json!({"user": "UQUINN", "subtype": "me_message", "text": "waves from the train"}),
    );
    let topic = root.clone();
    add(
        world,
        json!({"user": "UADA", "subtype": "thread_broadcast", "thread_ts": topic, "text": "The write-up is online now."}),
    );
    add(
        world,
        json!({"user": "USLACKBOT", "subtype": "tombstone", "text": "This message was deleted.", "hidden": true}),
    );
    add(
        world,
        json!({"user": "USLACKBOT", "is_ephemeral": true, "text": "I will remind you “to order the boards” at 9:00 AM tomorrow."}),
    );
    add(
        world,
        json!({"user": "UFARID", "text": ":blob-yay::party-ring::rocket:", "blocks": [{"type": "rich_text", "elements": [{"type": "rich_text_section", "elements": [{"type": "emoji", "name": "blob-yay"}, {"type": "emoji", "name": "party-ring"}, {"type": "emoji", "name": "rocket", "unicode": "1f680"}]}]}]}),
    );
    add(
        world,
        json!({"user": "UZOE", "text": "_whispers_ the zine is at the printer", "edited": {"user": "UZOE", "ts": ts(now - 30 * MINUTE)}}),
    );
    add(
        world,
        json!({"user": "UYUSUF", "subtype": "channel_topic", "text": "set the channel topic: Be kind. Ship things.", "topic": "Be kind. Ship things."}),
    );
    add(
        world,
        json!({"user": "UNOOR", "text": "שלום לכולם · مرحبا بالجميع · こんにちは · Grüße an alle"}),
    );
    add(
        world,
        json!({"user": "UADA", "text": "Read this before you buy pens: <https://blog.example.org/pens>", "attachments": [{
            "id": 1, "from_url": "https://blog.example.org/pens", "original_url": "https://blog.example.org/pens", "title_link": "https://blog.example.org/pens", "fallback": "Which pens a plotter likes",
            "service_name": "Example Blog", "service_icon": format!("{base}/public/emoji/blob-yay.png"), "title": "Which pens a plotter likes",
            "text": "We drew the same spiral with 40 pens and looked at every line under a microscope. Gel pens skip, ballpoints drag, and the cheapest felt pen in the shop was better than all of them. This is the full table, with the speeds that we used.",
            "fields": [{"title": "Reading time", "value": "6 minutes", "short": true}, {"title": "Pens", "value": "40", "short": true}],
            "thumb_url": format!("{base}/public/scene/pens.png"), "thumb_width": 480, "thumb_height": 300}]}),
    );
    add(
        world,
        json!({"user": "UMINA", "text": "<!here> the docs sprint starts in 10 minutes in <#C0013EVENTS>. <@U0ME> you are on the list :sparkles:",
        "reactions": [{"name": "wave::skin-tone-4", "count": 2, "users": ["UPRIYA", "UQUINN"]}]}),
    );
}

/// The words of the recording in `#design`.
const WORDS: &str = "WEBVTT

00:00:00.000 --> 00:00:03.000
Hey, I tried the new sensor board

00:00:03.000 --> 00:00:06.000
and the readings are much more stable now.

00:00:06.000 --> 00:00:09.000
The only thing left is the case. Can somebody print it on Thursday?
";

/// An email as Slack gives it: HTML of all sorts, of which the message shows the first part.
const EMAIL: &str = r#"<div>Hi Zoe!<div><br></div>
<div>The proofs are ready &ndash; have a look at <a href="https://print.example.com/proofs" rel="noopener noreferrer">the
page</a>. We <b>must</b> know <i>before Friday</i>:</div>
<ul>
<li>which paper you want</li>
<li>how many copies</li>
</ul>
</div>
<br><div>
<div>On Mon, Dec 21, 2026 at 9:51&#8239;PM Zoe &lt;<a href="mailto:zoe@example.com" rel="noopener noreferrer">zoe@example.com</a>&gt; wrote:<br>
</div>
<blockquote style="margin: 0px 0px 0px 0.8ex; padding-left: 1ex;">
<div>Is there news?</div>
<blockquote><p>We print on Tuesday.</p></blockquote>
<div><br></div>
<span>-- </span><br><div>Zoe</div>
</blockquote>
</div>
<!-- more -->
<p>Paper &amp; Ink, Harbour Street 4</p>
"#;

/// The parts of messages that are rarer than those in `#general`, at the end of `#design`.
fn parts(world: &mut World, channel: &str, now: u64, base: &str) {
    let mut at = now - 60 * MINUTE;
    let mut add = |world: &mut World, mut message: Value| {
        at += 4 * MINUTE;
        message["type"] = json!("message");
        message["ts"] = json!(ts(at));
        world.insert(channel, message).expect("a seeded channel");
    };
    let scene = |name: &str| format!("{base}/public/scene/{name}.png");
    let mut voice = world.add_file(
        "audio_message.m4a",
        "audio/mp4",
        Content::Bytes(include_bytes!("../assets/voice.m4a").to_vec()),
        base,
    );
    let words = world.add_file(
        "audio_message.vtt",
        "text/vtt",
        Content::Bytes(WORDS.as_bytes().to_vec()),
        base,
    );
    let wave: Vec<u32> = (0..100_u32)
        .map(|at| 12 + (at * at * 7 + at * 13) % 71 + (at % 9) * 2)
        .collect();
    let url = voice["url_private"].clone();
    merge(
        &mut voice,
        json!({"subtype": "slack_audio", "duration_ms": 9000, "aac": url, "vtt": words["url_private"], "audio_wave_samples": wave, "media_display_type": "audio",
            "transcription": {"status": "complete", "locale": "en-US", "preview": {"content": "Hey, I tried the new sensor board and the readings are much more stable now. The only thing left is the case", "has_more": true}}}),
    );
    let sound = voice["id"].as_str().map(str::to_owned);
    for (id, words, sound) in [
        ("UGRACE", "GRAY-ss", sound),
        ("UADA", "AY-duh oh-KAH-for", None),
    ] {
        world.said.insert(id.into(), (words.into(), sound));
    }
    add(
        world,
        json!({"user": "UGRACE", "text": "", "files": [voice]}),
    );
    let mut clip = world.add_file(
        "colour-test.mp4",
        "video/mp4",
        Content::Bytes(include_bytes!("../assets/clip.mp4").to_vec()),
        base,
    );
    let url = clip["url_private"].clone();
    merge(
        &mut clip,
        json!({"duration_ms": 6000, "mp4": url, "thumb_video": scene("clip"), "thumb_video_w": 480, "thumb_video_h": 270, "original_w": 480, "original_h": 270, "media_display_type": "video"}),
    );
    add(
        world,
        json!({"user": "UMINA", "text": "The first test of the colours", "files": [clip]}),
    );
    let mut paper = world.add_file(
        "zine-layout.pdf",
        "application/pdf",
        Content::Bytes(b"%PDF-1.4 test".to_vec()),
        base,
    );
    merge(
        &mut paper,
        json!({"thumb_pdf": scene("zine"), "thumb_pdf_w": 320, "thumb_pdf_h": 200}),
    );
    add(
        world,
        json!({"user": "UZOE", "text": "Page one is ready to print", "files": [paper]}),
    );
    add(
        world,
        json!({"user": "UBRAM", "text": "Worth 4 minutes", "blocks": [{"type": "video", "block_id": "v1",
            "title": {"type": "plain_text", "text": "How a plotter draws curves"}, "title_url": "https://example.com/watch/plotter",
            "description": {"type": "plain_text", "text": "Two motors, one pen, and a lot of small straight lines."},
            "video_url": "https://example.com/embed/plotter", "thumbnail_url": scene("plotter"), "alt_text": "A plotter",
            "author_name": "Making Things", "provider_name": "ExampleTube", "provider_icon_url": format!("{base}/public/emoji/blob-yay.png")}]}),
    );
    add(
        world,
        json!({"user": "UWREN", "text": "This one is longer: <https://video.example.com/watch?v=loom>", "attachments": [{
            "id": 1, "from_url": "https://video.example.com/watch?v=loom", "original_url": "https://video.example.com/watch?v=loom", "fallback": "ExampleTube Video: Weaving on a small loom",
            "service_name": "ExampleTube", "service_url": "https://video.example.com/", "service_icon": format!("{base}/public/emoji/blob-yay.png"),
            "title": "Weaving on a small loom", "title_link": "https://video.example.com/watch?v=loom", "author_name": "Making Things", "author_link": "https://video.example.com/@making",
            "thumb_url": scene("loom"), "thumb_width": 480, "thumb_height": 360,
            "video_html": "<iframe width=\"400\" height=\"225\" src=\"https://video.example.com/embed/loom\"></iframe>", "video_html_width": 400, "video_html_height": 225}]}),
    );
    add(
        world,
        json!({"user": "UISSUES", "bot_id": "BISSUES", "app_id": "AISSUES", "bot_profile": {"id": "BISSUES", "name": "Issue Tracker"}, "text": "A call started", "blocks": [
            {"type": "call", "block_id": "c1", "call_id": "R0001CALL", "api_decoration_available": false, "call": {"v1": {"id": "R0001CALL", "app_id": "AISSUES", "name": "Design review",
                "date_start": now / 1_000_000 - 1500, "date_end": 0, "display_id": "705-292-868", "join_url": "https://example.com/call/705292868", "desktop_app_join_url": "", "has_ended": false,
                "active_participants": [{"slack_id": "UADA"}, {"slack_id": "UZOE"}], "all_participants": [{"slack_id": "UADA"}, {"slack_id": "UZOE"}, {"slack_id": "UBRAM"}]}}}]}),
    );
    let card = |name: &str, words: &str| {
        json!({"type": "card", "block_id": name, "hero_image": {"type": "image", "image_url": scene(name), "alt_text": name, "image_width": 320, "image_height": 200},
            "title": {"type": "mrkdwn", "text": format!("*{name}*")}, "subtitle": {"type": "mrkdwn", "text": "Open until Friday"}, "body": {"type": "mrkdwn", "text": words},
            "actions": [{"type": "button", "text": {"type": "plain_text", "text": "Vote"}, "url": "https://example.com/vote", "style": "primary", "action_id": "vote"}]})
    };
    add(
        world,
        json!({"user": "UISSUES", "bot_id": "BISSUES", "app_id": "AISSUES", "bot_profile": {"id": "BISSUES", "name": "Issue Tracker"}, "text": "Pick a cover", "blocks": [
            {"type": "alert", "block_id": "a1", "level": "warning", "text": {"type": "mrkdwn", "text": "The vote ends on *Friday*. You did not vote yet."}},
            {"type": "carousel", "block_id": "k1", "elements": [
                card("Hills", "Calm colours. It prints well in two inks."), card("Harbour", "More contrast, but it needs four inks."), card("Night", "The dark one.")]}]}),
    );
    add(
        world,
        json!({"user": "UISSUES", "bot_id": "BISSUES", "app_id": "AISSUES", "bot_profile": {"id": "BISSUES", "name": "Issue Tracker"}, "text": "Lunch?", "blocks": [
            {"type": "section", "block_id": "p0", "text": {"type": "mrkdwn", "text": "*Where do we have lunch?* Poll by <@UESME>"}},
            {"type": "divider", "block_id": "p1"},
            {"type": "section", "block_id": "p2", "text": {"type": "mrkdwn", "text": ":sushi: *Ace Wasabi Rock-n-Roll*\nThe best roll in the area"}, "accessory": {"type": "button", "text": {"type": "plain_text", "emoji": true, "text": "Vote"}, "value": "1", "action_id": "v1"}},
            {"type": "context", "block_id": "p3", "elements": [
                {"type": "image", "image_url": format!("{base}/public/avatar/UADA.png"), "alt_text": "ada"}, {"type": "image", "image_url": format!("{base}/public/avatar/UBRAM.png"), "alt_text": "bram"},
                {"type": "plain_text", "emoji": true, "text": "2 votes"}]},
            {"type": "section", "block_id": "p4", "text": {"type": "mrkdwn", "text": ":hamburger: *Super Hungryman*\nBurgers for a crowd"}, "accessory": {"type": "button", "text": {"type": "plain_text", "emoji": true, "text": "Vote"}, "value": "2", "action_id": "v2"}},
            {"type": "context", "block_id": "p5", "elements": [{"type": "mrkdwn", "text": "No votes"}]},
            {"type": "markdown", "block_id": "p6", "text": "Written in **Markdown**, with a [link](https://example.com) and `code`."}]}),
    );
    let icon = |name: &str| json!({"type": "image", "block_id": format!("icon-{name}"), "image_url": scene(name), "alt_text": "Taskbox", "image_width": 36, "image_height": 36, "image_bytes": 1024, "fallback": "Taskbox", "is_animated": false});
    let words = |text: &str| json!({"type": "rich_text", "block_id": "rt", "elements": [{"type": "rich_text_section", "elements": [{"type": "text", "text": text}]}]});
    let cover = json!({"type": "image", "block_id": "c1", "image_url": scene("plan"), "alt_text": "The plan", "image_width": 320, "image_height": 200, "image_bytes": 2048, "fallback": "The plan", "is_animated": false});
    let fields = json!({"type": "fields", "elements": [
        {"type": "field", "field_name": "description", "label": "Description", "field_type": "rich_text", "text": "Make every Work Object look like Slack's card.", "rich_text": words("Make every Work Object look like Slack's card.")},
        {"type": "field", "field_name": "status", "label": "Status", "field_type": "rich_text", "text": "In progress", "rich_text": words("In progress")},
        {"type": "field", "field_name": "cover", "label": "Cover", "field_type": "image", "image": [cover]}
    ]});
    let actions = json!({"primary_actions": [], "overflow_actions": {"app_actions": [], "slack_actions": [{"type": "open-in-app", "style": "primary"}]}});
    let layout = json!({"title": {"text": "Ship the preview"}, "subtitle": {"text": "Open task"}, "header_title": {"text": "Task"}, "hover_subtitle": {"text": "Taskbox"}, "product_icon": icon("plan"), "layout_type": "expanded", "fields": fields, "actions": actions, "updated_at": now / 1_000_000 - 3600});
    let work = json!({"work_object_type": "external", "external_url": "https://example.com/tasks/42", "entity_id": "task-42", "app_id": "AISSUES", "app_name": "Taskbox", "product_name": "Taskbox", "display_type": "Task", "work_object_entity_type": "slack#/entities/item", "status": "published", "full_size_preview": {"is_supported": false}, "app_icons": {"image_36": icon("plan"), "image_128": icon("plan")}, "layouts": {"expanded": layout}});
    let attachment = json!({"id": 1, "fallback": "Ship the preview\nIn progress", "title": "Ship the preview", "text": "In progress", "title_link": "https://example.com/tasks/42", "is_app_unfurl": true, "app_unfurl_url": "https://example.com/tasks/42", "service_name": "Taskbox", "service_icon": format!("{base}/public/emoji/blob-yay.png"), "work_object_entity": work});
    add(
        world,
        json!({"user": "UISSUES", "bot_id": "BISSUES", "app_id": "AISSUES", "bot_profile": {"id": "BISSUES", "name": "Issue Tracker"}, "text": "A task is ready", "attachments": [attachment]}),
    );
    add(
        world,
        json!({"user": "UADA", "bot_id": "BRELAY", "app_id": "ARELAY",
            "bot_profile": {"id": "BRELAY", "name": "Relay App", "app_id": "ARELAY",
                "icons": {"image_72": format!("{base}/public/avatar/ARELAY.png")}},
            "text": "An app sent this for a person"}),
    );
    let mut email = world.add_file_as(
        "F0000EMAIL",
        "re__proofs_of_the_zine",
        "text/html",
        Content::Bytes(EMAIL.as_bytes().to_vec()),
        base,
    );
    let subject = "Re: Proofs of the zine";
    let person = |name: &str, at: &str| json!({"name": name, "address": at, "original": format!("{name} <{at}>")});
    let seconds = now / 1_000_000 - 1200;
    let shown = EMAIL.split("<!-- more -->").next();
    let words = "Hi Zoe!\n\nThe proofs are ready \u{2013} have a look at the page. We *must* know *before Friday*:\n\n- which paper you want\n- how many copies";
    merge(
        &mut email,
        json!({"mode": "email", "filetype": "email", "pretty_type": "Email", "name": subject, "title": subject, "subject": subject, "user": "USLACKBOT", "editable": true,
            "created": seconds, "timestamp": seconds, "from": [person("Paper & Ink", "hello@print.example.com")],
            "to": [person("", "zine@example.com")], "cc": [person("Zoe", "zoe@example.com")],
            "attachments": [{"filename": "prices.txt", "size": 2048, "mimetype": "text/plain", "url": scene("prices"), "metadata": null}],
            "original_attachment_count": 1, "inline_attachment_count": 0, "preview": shown, "has_more": true,
            "plain_text": words, "preview_plain_text": words, "headers": {"date": "Tue, 22 Dec 2026 10:00:00 +0000", "in_reply_to": null, "reply_to": null, "message_id": "<1@print.example.com>"}}),
    );
    world.file_info.insert("F0000EMAIL".into(), email.clone());
    add(
        world,
        json!({"user": "USLACKBOT", "text": "", "upload": true, "display_as_bot": true, "files": [email]}),
    );
    let mut portrait = world.add_file_as(
        "F0000PORTRAIT",
        "portrait.mp4",
        "video/mp4",
        Content::Bytes(include_bytes!("../assets/portrait.mp4").to_vec()),
        base,
    );
    let url = portrait["url_private"].clone();
    merge(
        &mut portrait,
        json!({"duration_ms": 6000, "mp4": url, "thumb_video": scene("clip"), "thumb_video_w": 180, "thumb_video_h": 320, "original_w": 180, "original_h": 320, "media_display_type": "video"}),
    );
    add(
        world,
        json!({"user": "UMINA", "text": "The vertical cut", "files": [portrait]}),
    );
}

/// What the user keeps: links on a channel, saved messages and pins.
fn keep(world: &mut World, now: u64) {
    let named = |world: &World, name: &str| {
        let found = world
            .channels
            .iter()
            .find(|(_, channel)| channel.info["name"] == name);
        found.map(|(id, _)| id.clone()).unwrap_or_default()
    };
    let ship = named(world, "ship");
    let link = |id: &str, title: &str, link: &str, emoji: &str| json!({"id": id, "channel_id": ship, "title": title, "link": link, "emoji": emoji, "type": "link"});
    let within = |id: &str, title: &str, link: &str| json!({"id": id, "channel_id": ship, "title": title, "link": link, "type": "link", "parent_id": "Bk00003"});
    let links = vec![
        link(
            "Bk00001",
            "Roadmap",
            "https://example.com/roadmap",
            ":world_map:",
        ),
        link("Bk00002", "Status page", "https://example.com/status", ""),
        json!({"id": "Bk00003", "channel_id": ship, "title": "Press kit", "type": "local_folder"}),
        within("Bk00004", "Logos", "https://example.com/logos"),
        within("Bk00005", "Release text", "https://example.com/text"),
    ];
    world.pages.bookmarks.insert(ship.clone(), links);
    keep_items(world, now);
    let first = world.channels[&ship].messages.keys().nth_back(6).copied();
    if let Some(at) = first {
        world.pin(&ship, at, "UADA", true).ok();
    }
    world.outbox.clear();
}

/// To-dos and saved items of each kind: late, due soon, without a reminder, done and archived.
fn keep_items(world: &mut World, now: u64) {
    const HOUR: i64 = 3600;
    let now = (now / 1_000_000) as i64;
    // The channel or the words, when it was kept, when it is due, and what became of it.
    let messages = [
        ("general", 2, 0, "to_do"),
        ("code", 5, HOUR * 3 / 4, "to_do"),
        ("music", 30, -HOUR * 8 / 5, "to_do"),
        ("rust", 60, -26 * HOUR, "to_do"),
        ("hardware", 90, 0, "completed"),
        ("infra", 120, 0, "archived"),
        ("design", 7, 0, "saved"),
        ("random", 50, 0, "saved"),
    ];
    for (name, ago, due, state) in messages {
        let of_name = |(_, one): &(&String, &crate::world::Channel)| one.info["name"] == name;
        let Some(id) = world
            .channels
            .iter()
            .find(of_name)
            .map(|(id, _)| id.clone())
        else {
            continue;
        };
        let said = world.channels[&id].messages.iter().rev();
        let by_others = said.filter(|(_, one)| one["subtype"].is_null() && one["user"] != ME);
        let Some(at) = by_others.map(|(at, _)| *at).nth(2) else {
            continue;
        };
        keep_one(
            world,
            ("message", &id, &ts(at)),
            now - ago * HOUR,
            due,
            state,
            "",
        );
    }
    let notes = [
        ("Book the train to Hamburg", 1, 28 * HOUR, "to_do"),
        ("Water the plants in the office", 20, 0, "to_do"),
        ("Send the invoice", 100, 0, "completed"),
    ];
    for (nth, (words, ago, due, state)) in notes.into_iter().enumerate() {
        let id = format!("Sa0NOTE{nth}");
        keep_one(
            world,
            ("reminder", &id, ""),
            now - ago * HOUR,
            due,
            state,
            words,
        );
    }
    let files = world.file_info.values();
    let snippet = files
        .filter(|file| file["filetype"] == "rust")
        .find_map(|file| Some(file["id"].as_str()?.to_owned()));
    if let Some(id) = snippet {
        keep_one(world, ("file", &id, ""), now - 9 * HOUR, 0, "to_do", "");
    }
    let task = world.lists.iter().find_map(|(list, items)| {
        let id = items.records.get(3)?["id"].as_str()?;
        Some((list.clone(), id.to_owned()))
    });
    if let Some((list, id)) = task {
        keep_one(
            world,
            ("list_record", &list, &id),
            now - 11 * HOUR,
            0,
            "to_do",
            "",
        );
    }
}

fn keep_one(
    world: &mut World,
    item: (&str, &str, &str),
    created: i64,
    due: i64,
    state: &str,
    words: &str,
) {
    let (kind, id, detail) = item;
    let now = (crate::world::now() / 1_000_000) as i64;
    let is_todo = matches!(state, "to_do" | "completed");
    let text = json!([{"type": "rich_text", "elements": [{"type": "rich_text_section", "elements": [{"type": "text", "text": words}]}]}]);
    let saved = crate::saved::Saved {
        kind: kind.into(),
        description: if words.is_empty() { Value::Null } else { text },
        due: match due {
            0 if is_todo => created,
            0 => 0,
            due => now + due,
        },
        created,
        updated: created,
        completed: if state == "completed" {
            created + 3600
        } else {
            0
        },
        is_archived: state == "archived",
        is_todo,
    };
    world
        .saved
        .insert((ME.into(), id.into(), detail.into()), saved);
}

fn merge(into: &mut Value, from: Value) {
    if let (Value::Object(into), Value::Object(from)) = (into, from) {
        into.extend(from);
    }
}

/// When the first message with these words was said.
fn at_of(world: &World, channel: &str, words: &str) -> u64 {
    world.channels[channel]
        .messages
        .iter()
        .find(|(_, message)| {
            message["text"]
                .as_str()
                .is_some_and(|text| text.contains(words))
        })
        .map_or(0, |(at, _)| *at)
}

/// Links to messages, as Slack's own message box writes them: in a public and a private channel, in
/// a direct message, in a thread and in a place that the user cannot see.
fn links(world: &mut World, channel: &str, now: u64, base: &str) {
    let first = |channel: &str| {
        let messages = &world.channels.get(channel)?.messages;
        let mut plain = messages
            .iter()
            .filter(|(_, message)| message["subtype"].is_null() && message["thread_ts"].is_null());
        plain.next().map(|(at, _)| *at)
    };
    let private = world
        .channels
        .iter()
        .find_map(|(id, channel)| (channel.info["name"] == "team-1").then(|| id.clone()));
    let private = private.expect("a seeded channel");
    let link = |channel: &str, at: u64| {
        json!({"type": "message_mention", "channel_id": channel, "message_ts": ts(at), "author_id": "UADA",
            "url": format!("{base}/archives/{channel}/p{at}"), "text": format!("{base}/archives/{channel}/p{at}")})
    };
    let words = |text: &str| json!({"type": "text", "text": text});
    let hidden = link("C0404HIDDEN", now - 9 * DAY);
    let mut elements = vec![words("These say it better than I can: ")];
    let public = at_of(world, "C0001GENERAL", "fits in one cache line");
    elements.push(link("C0001GENERAL", public));
    for other in [private.as_str(), "D0001DIRECT"] {
        elements.push(words(", "));
        elements.extend(first(other).map(|at| link(other, at)));
    }
    let url = format!("{base}/archives/C0001GENERAL/p{public}");
    let labeled = json!({"type": "link", "url": url, "text": "said it before"});
    elements.extend([words(" and "), hidden, words(". Ada "), labeled]);
    let message = json!({"type": "message", "user": "UTOMO", "ts": ts(now - 61 * MINUTE), "text": "These say it better than I can",
        "blocks": [{"type": "rich_text", "elements": [{"type": "rich_text_section", "elements": elements}]}]});
    world.insert(channel, message).expect("a seeded channel");
}

/// Canvases that people can start from.
fn templates(world: &mut World) {
    let weekly = "Fill this in before we meet.\n\n## Agenda\n\n- [ ] First topic\n- [ ] Second topic\n\n## Notes\n\n- \n\n## Next steps\n\n| What | Who | When |\n|---|---|---|\n|  |  |  |\n";
    let project = "One sentence about what this is for.\n\n## Goals\n\n- \n\n## People\n\n| Role | Person |\n|---|---|\n| Lead |  |\n\n## Links\n\n- \n";
    let onboarding = "Welcome! Work through this in your first week.\n\n## Day one\n\n- [ ] Say hello\n- [ ] Set up your computer\n\n## This week\n\n- [ ] Ship something small\n";
    for (user, title, text, kind) in [
        ("USLACKBOT", "Weekly meeting", weekly, "canned_templates"),
        ("USLACKBOT", "Project overview", project, "canned_templates"),
        ("USLACKBOT", "New here", onboarding, "canned_templates"),
        (
            "UADA",
            "Release checklist",
            "## Before\n\n- [ ] Tests pass\n- [ ] Notes written\n\n## After\n\n- [ ] Tell everyone\n",
            "shared_with_user",
        ),
    ] {
        let id = world.add_canvas(user, None, Canvas::new(title, text));
        if let Some(info) = world.file_info.get_mut(&id) {
            info["is_template"] = true.into();
        }
        world.documents.templates.push((id, kind));
    }
}
