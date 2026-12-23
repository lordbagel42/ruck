//! A workspace as large as the largest ones. Nobody can look at 100,000 people, so they are only
//! numbers here, and a person is made up when a client asks for one.

use serde_json::{Value, json};
use tokio::time::Duration;

use crate::art::Rng;
use crate::seed::{CHATTER, ME, user};
use crate::server::State;
use crate::world::{Channel, World, ts};

const PEOPLE: usize = 100_000;
const CHANNELS: usize = 30_000;
/// The channels that the user is in.
const JOINED: usize = 300;
const DIRECT: usize = 80;
const EMOJI: usize = 15_000;
const REPLIES: u64 = 1_000;
/// Where people write all the time.
pub const BUSY: &str = "CXBUSY";
const MINUTE: u64 = 60_000_000;

const FIRST: [&str; 40] = [
    "Aaliyah", "Bao", "Carla", "Diego", "Elif", "Femi", "Gita", "Hana", "Ivan", "Jules", "Kofi",
    "Lena", "Mateo", "Nadia", "Omar", "Paloma", "Ravi", "Sofia", "Tariq", "Ulla", "Vera", "Wei",
    "Ximena", "Yara", "Zane", "Alma", "Boris", "Celia", "Dario", "Edith", "Finn", "Greta",
    "Hassan", "Iris", "Jamal", "Katya", "Luca", "Maren", "Nils", "Oona",
];
const LAST: [&str; 37] = [
    "Abadi",
    "Becker",
    "Costa",
    "Duarte",
    "Eriksen",
    "Fofanah",
    "Garcia",
    "Horvat",
    "Ito",
    "Jansen",
    "Kaya",
    "Lopez",
    "Moreau",
    "Ndiaye",
    "Olsen",
    "Petit",
    "Quist",
    "Rossi",
    "Singh",
    "Tran",
    "Usman",
    "Vargas",
    "Weber",
    "Xu",
    "Yilmaz",
    "Zhang",
    "Andersson",
    "Bauer",
    "Chen",
    "Dubois",
    "Evans",
    "Fischer",
    "Gupta",
    "Hansen",
    "Ivanov",
    "Jones",
    "Kowalski",
];
const TOPICS: [&str; 24] = [
    "robotics",
    "poetry",
    "minecraft",
    "pcb",
    "climbing",
    "baking",
    "cycling",
    "synths",
    "typing",
    "webring",
    "roblox",
    "kernel",
    "lego",
    "chess",
    "orbits",
    "zines",
    "trains",
    "math",
    "ferris",
    "sewing",
    "radio",
    "maps",
    "birds",
    "tea",
];
const PLACES: [&str; 16] = [
    "help",
    "chat",
    "oslo",
    "boston",
    "toronto",
    "mumbai",
    "nairobi",
    "berlin",
    "lounge",
    "memes",
    "events",
    "ship",
    "log",
    "meta",
    "beginners",
    "dev",
];
const FACES: [&str; 20] = [
    "blob", "cat", "parrot", "duck", "frog", "party", "sad", "loading", "ghost", "dino", "yay",
    "think", "sponge", "crab", "orpheus", "nod", "melt", "spin", "salute", "bread",
];

/// How many made-up people a workspace has, and where their pictures are.
#[derive(Default)]
pub struct Crowd {
    size: usize,
    base: String,
}

fn id(at: usize) -> String {
    format!("UX{at:06}")
}

fn names(at: usize) -> (String, String) {
    let (first, last) = (FIRST[at % FIRST.len()], LAST[at % LAST.len()]);
    let handle = format!("{}{at}", first.to_lowercase());
    (handle, format!("{first} {last}"))
}

impl Crowd {
    fn make(&self, at: usize) -> Value {
        let (handle, name) = names(at);
        let mut person = user(&id(at), &handle, &name, "", "", &self.base);
        // Accounts of a large workspace go away all the time, and robots talk in it.
        person["deleted"] = json!(at % 23 == 7);
        person["is_bot"] = json!(at % 97 == 5);
        if at.is_multiple_of(3) {
            person["profile"]["display_name"] = json!("");
        }
        person
    }

    pub fn person(&self, id: &str) -> Option<Value> {
        let at = id.strip_prefix("UX")?.parse().ok()?;
        (at < self.size).then(|| self.make(at))
    }

    /// The IDs of the first people. A channel holds as many as it says.
    pub fn ids(&self, count: usize) -> impl Iterator<Item = String> + use<> {
        (0..count.min(self.size)).map(id)
    }

    pub fn page(&self, from: usize, count: usize) -> impl Iterator<Item = Value> {
        (from..self.size).take(count).map(|at| self.make(at))
    }

    /// People whose name holds some words in lower case.
    pub fn named(&self, words: &str) -> impl Iterator<Item = Value> {
        let holds = move |at: &usize| {
            let (handle, name) = names(*at);
            handle.contains(words) || name.to_lowercase().contains(words)
        };
        (0..self.size).filter(holds).map(|at| self.make(at))
    }

    /// Whether somebody is one of the first people.
    pub fn holds(&self, id: &str, count: usize) -> bool {
        let at: Option<usize> = id.strip_prefix("UX").and_then(|at| at.parse().ok());
        at.is_some_and(|at| at < count.min(self.size))
    }

    pub fn len(&self) -> usize {
        self.size
    }

    fn any(&self, rng: &mut Rng) -> String {
        id(rng.below(self.size))
    }
}

/// Makes a workspace large.
pub fn fill(world: &mut World, now: u64, base: &str) {
    let mut rng = Rng(11);
    world.crowd = Crowd {
        size: PEOPLE,
        base: base.to_owned(),
    };
    for (id, channel) in &mut world.channels {
        if id.starts_with('C') && channel.info["is_private"] != true {
            channel.crowd = PEOPLE;
        }
    }
    for at in 0..CHANNELS {
        let topic = TOPICS[at % TOPICS.len()];
        let place = PLACES[at / TOPICS.len() % PLACES.len()];
        let mut channel = Channel {
            info: json!({
                "id": format!("CX{at:06}"), "name": format!("{topic}-{place}-{at}"), "is_channel": true,
                "is_private": false, "is_archived": at % 11 == 3, "is_general": false,
                "created": 1_600_000_000 + at, "creator": id(at),
                "topic": {"value": ""}, "purpose": {"value": format!("All about {topic}")},
            }),
            crowd: 3 + rng.below(1 + PEOPLE / (at + 1)),
            ..Channel::default()
        };
        // The user is in every 100th channel.
        let mine = at.is_multiple_of(CHANNELS / JOINED);
        if mine {
            channel.info["is_archived"] = json!(false);
            channel.members.insert(ME.into());
        }
        let key = format!("CX{at:06}");
        world.channels.insert(key.clone(), channel);
        if mine {
            talk(world, &key, 40, now, 9 * MINUTE, &mut rng);
            let read = if rng.chance(70) {
                now
            } else {
                now - 60 * MINUTE
            };
            world.reads.insert((ME.into(), key), read);
        }
    }
    let info = json!({"id": BUSY, "name": "busy", "is_channel": true, "is_private": false,
        "is_archived": false, "is_general": false, "created": 1_600_000_000, "creator": id(1),
        "topic": {"value": "Everybody writes here"}, "purpose": {"value": ""}});
    let channel = Channel {
        info,
        members: [ME.to_owned()].into(),
        crowd: PEOPLE,
        ..Channel::default()
    };
    world.channels.insert(BUSY.into(), channel);
    let root = now - 4 * MINUTE;
    let question = json!({"type": "message", "user": id(12), "ts": ts(root), "text": "Say hello and where you are from!"});
    world.insert(BUSY, question).expect("a seeded channel");
    for at in 1..=REPLIES {
        let reply = json!({"type": "message", "user": world.crowd.any(&mut rng), "thread_ts": ts(root),
            "ts": ts(root + at * MINUTE / 300), "text": format!("Hello number {at} :blob-yay:")});
        world.insert(BUSY, reply).expect("a seeded channel");
    }
    talk(world, BUSY, 2_000, now, MINUTE / 6, &mut rng);
    world.reads.insert((ME.into(), BUSY.into()), now);
    for at in 0..DIRECT {
        let (key, other) = (format!("DX{at:04}"), id(at * 7 + 1));
        let channel = Channel {
            info: json!({"id": key, "is_im": true, "created": 1_600_000_000}),
            members: [ME.to_owned(), other.clone()].into(),
            ..Channel::default()
        };
        world.channels.insert(key.clone(), channel);
        let time = now - (at as u64 + 1) * 600 * MINUTE;
        let hello = json!({"type": "message", "user": other, "ts": ts(time), "text": "hi! :wave:"});
        world.insert(&key, hello).expect("a seeded channel");
        world.reads.insert((ME.into(), key), now);
    }
    for at in 0..EMOJI {
        let name = format!(
            "{}-{}-{at}",
            FACES[at % FACES.len()],
            FACES[at / FACES.len() % FACES.len()]
        );
        let address = match at % 10 {
            0 if at > 0 => format!("alias:{}-{}-{}", FACES[1], FACES[0], 1),
            1 | 2 => format!("{base}/public/emoji/{name}.gif"),
            _ => format!("{base}/public/emoji/{name}.png"),
        };
        world.emoji.insert(name, address);
    }
}

/// Talk of people from the crowd, with some of the many emoji.
fn talk(world: &mut World, channel: &str, count: u64, now: u64, step: u64, rng: &mut Rng) {
    for at in 0..count {
        let time = now - (count - at) * step - rng.draw() % (step / 2);
        let mut message = said(world, rng);
        message["type"] = json!("message");
        message["ts"] = json!(ts(time));
        if rng.chance(15) {
            let users: Vec<_> = (0..1 + rng.below(9))
                .map(|_| world.crowd.any(rng))
                .collect();
            message["reactions"] = json!([{"name": *rng.pick(&["+1", "tada", "blob-yay"]), "count": users.len(), "users": users}]);
        }
        world.insert(channel, message).expect("a seeded channel");
    }
}

fn said(world: &World, rng: &mut Rng) -> Value {
    let text = *rng.pick(CHATTER);
    let text = match rng.below(10) {
        0 => format!("<@{}> {text}", world.crowd.any(rng)),
        1 => format!("{text} <#CX{:06}>", rng.below(CHANNELS)),
        2 | 3 => {
            let at = rng.below(EMOJI);
            let (one, two) = (at % FACES.len(), at / FACES.len() % FACES.len());
            format!("{text} :{}-{}-{at}:", FACES[one], FACES[two])
        }
        _ => text.to_owned(),
    };
    let mut message = json!({"user": world.crowd.any(rng), "text": text});
    match rng.below(100) {
        0..6 => message["files"] = json!([picture(world, rng, "scene", "png", [720, 480])]),
        6..9 => message["files"] = json!([picture(world, rng, "film", "gif", [480, 480])]),
        _ => {}
    }
    message
}

/// A photo or a film that nobody posted before.
fn picture(world: &World, rng: &mut Rng, kind: &str, end: &str, [wide, high]: [u32; 2]) -> Value {
    let at = rng.below(1_000_000_000);
    let url = format!(
        "{}/public/{kind}/{at}-{wide}x{high}.{end}",
        world.crowd.base
    );
    json!({
        "id": format!("FX{at:09}"), "name": format!("{at}.{end}"), "title": format!("{at}.{end}"),
        "mimetype": format!("image/{end}"), "filetype": end, "mode": "hosted", "size": wide * high,
        "url_private": url, "url_private_download": url, "permalink": url,
        "original_w": wide, "original_h": high,
        "thumb_360": url, "thumb_360_w": 360, "thumb_360_h": 360 * high / wide,
        "thumb_720": url, "thumb_720_w": wide, "thumb_720_h": high,
    })
}

/// People write in one channel, this many times a second.
pub async fn write(state: State, seed: u64, rate: u32) {
    let mut rng = Rng(seed);
    let mut beat = tokio::time::interval(Duration::from_secs(1) / rate.max(1));
    loop {
        beat.tick().await;
        state.change(|world| {
            let message = said(world, &mut rng);
            world.post(BUSY, message).ok();
        });
    }
}
