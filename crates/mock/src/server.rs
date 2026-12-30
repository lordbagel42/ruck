//! The HTTP and socket face of the workspace.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::ws::{Message as Frame, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, Path, Query, State as Shared};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{Html, IntoResponse, Json, Response};
use axum::routing::{any, get, post, put};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{broadcast, watch};
use tokio::time::sleep;

use crate::art::{self, Rng};
use crate::canvas::Canvas;
use crate::enterprise::Org;
use crate::requests::Record;
use crate::seed::CHATTER;
use crate::sign_in;
use crate::weather::{self, Weather};
use crate::world::{Audience, Broadcast, Content, World, micros, now, ts};

type Answer = Result<Value, &'static str>;
type Params = HashMap<String, String>;

/// A header of requests that no client made, which the record leaves out.
const UNSEEN: &str = "x-mock-unseen";

/// A failure that a test asked for.
#[derive(Clone)]
struct Fault {
    error: String,
    /// Answers HTTP 429 with this `Retry-After` instead of an error.
    retry_after: Option<u64>,
    times: u64,
}

#[derive(Clone)]
pub struct State {
    world: Arc<Mutex<World>>,
    pub(crate) base: String,
    events: broadcast::Sender<Broadcast>,
    /// Counts up when every socket must close.
    kick: watch::Sender<u64>,
    faults: Arc<Mutex<HashMap<String, Fault>>>,
    latency: Arc<AtomicU64>,
    /// How many bytes of a file go out in a second. 0 is all at once.
    trickle: Arc<AtomicU64>,
    pub(crate) weather: Weather,
    calls: Arc<Mutex<HashMap<String, u64>>>,
    record: Arc<Mutex<Record>>,
    pub(crate) meetings: crate::chime::Meetings,
    pub(crate) guests: Arc<Mutex<Vec<crate::chime::Guest>>>,
    org: Option<Arc<Org>>,
    links: Arc<Mutex<crate::sign_in::Links>>,
    bound: Arc<Mutex<crate::bound::Bound>>,
    /// Bug reports with their pictures, by ID.
    pub(crate) reports: Arc<Mutex<Reports>>,
    /// What came to the log, each batch as it is.
    pub(crate) log: Arc<Mutex<Vec<Value>>>,
    /// The batches of traces, compressed as they came. This server trusts every device.
    pub(crate) traces: Arc<Mutex<Vec<Bytes>>>,
}

type Reports = BTreeMap<String, (Value, Vec<u8>)>;

impl State {
    pub fn delay(&self, ms: u64) {
        self.latency.store(ms, Ordering::Relaxed);
    }

    pub fn trickle(&self, rate: u64) {
        self.trickle.store(rate, Ordering::Relaxed);
    }

    pub fn new(world: Arc<Mutex<World>>, base: String, org: Option<Org>) -> Self {
        Self {
            world,
            base,
            events: broadcast::channel(4096).0,
            kick: watch::channel(0).0,
            faults: Arc::default(),
            latency: Arc::default(),
            trickle: Arc::default(),
            weather: Weather::default(),
            calls: Arc::default(),
            record: Arc::default(),
            meetings: Default::default(),
            guests: Arc::default(),
            org: org.map(Arc::new),
            links: Arc::default(),
            bound: Arc::default(),
            reports: Arc::default(),
            log: Arc::default(),
            traces: Arc::default(),
        }
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, World> {
        self.world
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub(crate) fn record(&self) -> MutexGuard<'_, Record> {
        self.record.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(crate) fn links(&self) -> MutexGuard<'_, crate::sign_in::Links> {
        self.links.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(crate) fn bound(&self) -> MutexGuard<'_, crate::bound::Bound> {
        self.bound.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub(crate) fn has_org(&self) -> bool {
        self.org.is_some()
    }

    /// The user of a token, and whether the token is for all of the organization.
    fn who(&self, token: &str) -> Option<(String, bool)> {
        let user = token.strip_prefix("xoxc-mock-")?;
        match user.strip_prefix("org-") {
            Some(user) => self.org.as_ref().map(|_| (user.to_owned(), true)),
            None => Some((user.to_owned(), false)),
        }
    }

    /// Breaks or repairs the network, as [`Weather::change`] reads it.
    pub fn set_network(&self, input: &Value) {
        self.weather.change(input);
        if self.weather.is_offline() {
            self.kick.send_modify(|count| *count += 1);
        }
    }

    /// Runs a change and sends the events it caused.
    pub(crate) fn change<T>(&self, change: impl FnOnce(&mut World) -> T) -> T {
        let mut world = self.lock();
        let out = change(&mut world);
        let news = world.activity_news();
        world.outbox.extend(news);
        for event in world.outbox.drain(..) {
            // No one is listening until a client connects.
            self.events.send(event).ok();
        }
        out
    }
}

pub async fn serve(listener: tokio::net::TcpListener, state: State) {
    let app = Router::new()
        .route("/", get(page))
        .route("/ssb/redirect", get(page))
        .route("/ssb/signin", get(sign_in::start))
        .route("/ssb/signin_redirect", get(sign_in::start))
        .route("/company", get(sign_in::company))
        .route("/ssb/signed_in", get(sign_in::done))
        .route("/api/auth.loginMagicBulk", get(sign_in::exchange))
        .route("/api/{method}", any(api))
        .route("/cache/{team}/{*what}", post(edge))
        .route("/rtm", get(socket))
        .route("/chime/{meeting}", any(crate::chime::socket))
        .route("/upload/{id}", post(upload))
        .route("/files/{id}/{name}", get(file))
        .route("/public/{kind}/{name}", get(public))
        .route("/v1/log", post(log))
        .route("/v1/device", get(device))
        .route("/v1/traces/{session}/{number}", put(traces))
        .route("/v1/reports", post(report))
        .route("/v1/reports/{id}/screenshot", put(screenshot))
        .route("/mock/{action}", post(control))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            weather::pass,
        ))
        .layer(DefaultBodyLimit::max(200 << 20))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::bound::check,
        ))
        .with_state(state);
    if let Err(error) = axum::serve(listener, app).await {
        eprintln!("ruck-mock: {error}");
    }
}

fn cookie(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::COOKIE)?
        .to_str()
        .ok()?
        .split("; ")
        .find_map(|cookie| cookie.strip_prefix("d="))
}

/// The page that Slack's own client loads, which holds the user's token.
async fn page(Shared(state): Shared<State>, headers: HeaderMap) -> Html<String> {
    let name = state.lock().team["name"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let user = cookie(&headers).and_then(|cookie| cookie.strip_prefix("xoxd-mock-"));
    let user = user.filter(|user| state.lock().users.contains_key(*user));
    Html(match user {
        Some(user) => {
            let mut data = json!({"team_id": state.lock().team["id"]});
            if let Some(org) = &state.org {
                data = org.page(user);
            }
            data["api_token"] = format!("xoxc-mock-{user}").into();
            format!("<!doctype html><title>{name}</title><script>var boot_data = {data};</script>")
        }
        // The page for signing in has more fields. These tell why a client sees it.
        None => {
            let data = r#"{"loggedInTeams":[],"isSigninRateLimited":false}"#;
            let data = data.replace('"', "&quot;");
            format!("<!doctype html><title>Sign in</title><div data-props=\"{data}\"></div>")
        }
    })
}

async fn api(
    Shared(state): Shared<State>,
    Path(method): Path<String>,
    Query(mut params): Query<Params>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let latency = state.latency.load(Ordering::Relaxed);
    if latency > 0 {
        sleep(Duration::from_millis(latency)).await;
    }
    match boundary(&headers) {
        Some(boundary) => params.extend(parts(&state, &body, boundary)),
        None => params.extend(form(&body)),
    }
    if let Some(org) = &state.org {
        for value in params.values_mut() {
            *value = org.read(value);
        }
    }
    if !headers.contains_key(UNSEEN) {
        let params: serde_json::Map<_, _> = params
            .iter()
            .map(|(name, value)| (name.clone(), value.as_str().into()))
            .collect();
        state.record().add(&method, &params);
    }
    *state
        .calls
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .entry(method.clone())
        .or_default() += 1;
    {
        let mut faults = state.faults.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(fault) = faults.get_mut(&method)
            && fault.times > 0
        {
            fault.times -= 1;
            if let Some(after) = fault.retry_after {
                let headers = [(header::RETRY_AFTER, after.to_string())];
                let body = Json(json!({"ok": false, "error": "ratelimited"}));
                return (StatusCode::TOO_MANY_REQUESTS, headers, body).into_response();
            }
            return Json(json!({"ok": false, "error": fault.error})).into_response();
        }
    }
    let who = params.get("token").and_then(|token| state.who(token));
    let whole = who.as_ref().is_some_and(|(_, whole)| *whole);
    let user = who.map(|(user, _)| user);
    // Slack rejects a browser token without its cookie, so this does too.
    let signed_in = user.as_deref().is_some_and(|user| {
        cookie(&headers) == Some(&format!("xoxd-mock-{user}"))
            && state.lock().users.contains_key(user)
    });
    let org = state.org.as_deref();
    let refused = org.and_then(|org| org.refuses(&method, whole, &params));
    let answer = match (user, refused) {
        (Some(_), Some(refused)) if signed_in => Err(refused),
        (Some(user), _) if signed_in => call(&state, &method, &user, &params),
        _ => Err("invalid_auth"),
    };
    Json(match answer {
        Ok(mut value) => {
            if let Some(org) = org {
                if whole {
                    org.whole(&method, &mut value);
                }
                org.show(&mut value);
            }
            // A method can refuse and still say more than an error code.
            if value["ok"] != json!(false) {
                value["ok"] = json!(true);
            }
            value
        }
        Err(error) => json!({"ok": false, "error": error}),
    })
    .into_response()
}

/// What separates the parts of a form with files.
fn boundary(headers: &HeaderMap) -> Option<&str> {
    let kind = headers.get(header::CONTENT_TYPE)?.to_str().ok()?;
    kind.strip_prefix("multipart/form-data")?
        .split_once("boundary=")
        .map(|(_, boundary)| boundary.trim_matches('"'))
}

/// The name, the file name and the content of each part of a form.
fn fields<'a>(body: &'a [u8], boundary: &str) -> Vec<(String, Option<String>, &'a [u8])> {
    let find = |body: &[u8], what: &[u8]| body.windows(what.len()).position(|part| part == what);
    let (start, end) = (format!("--{boundary}\r\n"), format!("\r\n--{boundary}"));
    let mut out = Vec::new();
    let mut rest = body;
    while let Some(at) = find(rest, start.as_bytes()) {
        rest = &rest[at + start.len()..];
        let Some(blank) = find(rest, b"\r\n\r\n") else {
            break;
        };
        let head = String::from_utf8_lossy(&rest[..blank]).into_owned();
        rest = &rest[blank + 4..];
        let Some(size) = find(rest, end.as_bytes()) else {
            break;
        };
        let named = |key: &str| {
            let (_, name) = head.split_once(&format!("; {key}=\""))?;
            Some(name.split_once('"')?.0.to_owned())
        };
        if let Some(field) = named("name") {
            out.push((field, named("filename"), &rest[..size]));
        }
        rest = &rest[size + 2..];
    }
    out
}

/// Reads a form with files. It keeps a file, and gives its address as the value.
fn parts(state: &State, body: &[u8], boundary: &str) -> Params {
    let keep = |(field, name, content): (String, Option<String>, &[u8])| {
        let Some(name) = name else {
            return (field, String::from_utf8_lossy(content).into_owned());
        };
        let mut world = state.lock();
        let id = format!("FORM{}", world.files.len());
        world
            .files
            .insert(id.clone(), Content::Bytes(content.to_vec()));
        (field, format!("{}/files/{id}/{name}", state.base))
    };
    fields(body, boundary).into_iter().map(keep).collect()
}

fn form(body: &[u8]) -> Params {
    let decode = |text: &str| {
        let bytes = text.as_bytes();
        let mut out = Vec::with_capacity(bytes.len());
        let mut at = 0;
        while at < bytes.len() {
            let hex = |at: usize| {
                text.get(at + 1..at + 3)
                    .and_then(|hex| u8::from_str_radix(hex, 16).ok())
            };
            match (bytes[at], hex(at)) {
                (b'+', _) => out.push(b' '),
                (b'%', Some(byte)) => {
                    out.push(byte);
                    at += 2;
                }
                (byte, _) => out.push(byte),
            }
            at += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    };
    String::from_utf8_lossy(body)
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(key, value)| (decode(key), decode(value)))
        .collect()
}

/// Slack keeps a workspace admin's rights in `team_user` of `users.info`, not in the user.
fn as_client(mut user: Value) -> Value {
    user["is_admin"] = json!(false);
    user
}

fn call(state: &State, method: &str, me: &str, params: &Params) -> Answer {
    // Slack's client writes messages and commands as blocks, and Slack makes the text of them.
    let writes = matches!(method, "chat.postMessage" | "chat.update" | "chat.command");
    if writes && !params.contains_key("text") && params.contains_key("blocks") {
        let blocks = serde_json::from_str(&params["blocks"]).map_err(|_| "invalid_blocks")?;
        let mut params = params.clone();
        params.insert("text".into(), said(&blocks).trim_end().to_owned());
        return call(state, method, me, &params);
    }
    let text = |key: &str| params.get(key).map_or("", String::as_str);
    let need = |key: &'static str| {
        params
            .get(key)
            .filter(|value| !value.is_empty())
            .map(String::as_str)
            .ok_or("invalid_arguments")
    };
    let limit = |default: usize| text("limit").parse().unwrap_or(default).clamp(1, 1000);
    let at = |key: &'static str| micros(need(key)?).ok_or("invalid_ts");
    // The user must be able to read a conversation to do anything with it.
    let visible = |world: &World, channel: &str| {
        let state = world.channels.get(channel).ok_or("channel_not_found")?;
        let hidden = state.info["is_private"] == true || state.info["is_im"] == true;
        if hidden && !state.members.contains(me) {
            return Err("channel_not_found");
        }
        Ok(())
    };
    match method {
        "auth.test" => {
            let world = state.lock();
            Ok(
                json!({"url": state.base, "team": world.team["name"], "team_id": world.team["id"], "user": world.users[me]["name"], "user_id": me}),
            )
        }
        "client.init" => {
            let world = state.lock();
            let mut prefs = json!({
                "preferred_skin_tone": "",
                "jumbomoji": true,
                // The page of saved items is only there for a user who saved something once.
                "has_starred_item": true,
                // Slack sends true to most people. It would stand before each huddle of a test.
                "huddles_show_join_preview": false,
                "user_customized_quick_reactions_display_feature": 1,
            });
            if me == world.me {
                prefs["muted_channels"] = world.muted.join(",").into();
                prefs["all_notifications_prefs"] = world.notifications().into();
                for (name, value) in &world.prefs {
                    prefs[name] = value.clone();
                }
            }
            Ok(json!({
                "self": as_client(world.users[me].clone()), "team": world.team, "teams": [world.team],
                "default_workspace": world.team["id"], "slack_route": world.team["id"],
                "prefs": prefs,
            }))
        }
        "client.channels" => {
            let world = state.lock();
            let mut out = json!({"channels": [], "ims": [], "mpims": [], "is_open": []});
            for id in world.channels.keys() {
                if !world.channels[id].members.contains(me)
                    || world.channels[id].info["is_list"] == true
                {
                    continue;
                }
                let Some(info) = world.channel_info(me, id) else {
                    continue;
                };
                let kind = if info["is_im"] == true {
                    "ims"
                } else if info["is_mpim"] == true {
                    "mpims"
                } else {
                    "channels"
                };
                if kind != "channels" {
                    push(&mut out["is_open"], json!(id));
                }
                push(&mut out[kind], info);
            }
            // Here Slack lists a section's channels directly, and gives the sections in order.
            let sections: Vec<Value> = world
                .sections
                .as_array()
                .into_iter()
                .flatten()
                .filter(|_| me == world.me)
                .map(|section| {
                    let mut section = section.clone();
                    let page = section["channel_ids_page"].take();
                    section["channel_ids"] = page["channel_ids"].clone();
                    section
                })
                .collect();
            Ok(json!({"channels": out, "sections": {"channel_sections": sections, "entities": []}}))
        }
        "experiments.getByUser" => Ok(json!({"assignments": {}})),
        "api.getFlannelHttpUrl" => Ok(json!({
            "url": format!("{}/cache/{}", state.base, state.lock().team["id"].as_str().unwrap_or_default()), "ttl_seconds": 86_400,
        })),
        "client.getWebSocketURL" => {
            let url = format!("{}/rtm", state.base.replacen("http", "ws", 1));
            Ok(json!({
                "primary_websocket_url": url, "fallback_websocket_url": url, "ttl_seconds": 86_400,
                "routing_context": state.lock().team["id"],
            }))
        }
        "client.counts" => {
            let world = state.lock();
            let mut out = json!({"channels": [], "mpims": [], "ims": []});
            for (id, channel) in &world.channels {
                if !channel.members.contains(me) || channel.info["is_list"] == true {
                    continue;
                }
                let (unread, mentions, newest) = world.unread(me, id);
                let kind = if channel.info["is_im"] == true {
                    "ims"
                } else if channel.info["is_mpim"] == true {
                    "mpims"
                } else {
                    "channels"
                };
                let entry = json!({"id": id, "last_read": ts(world.last_read(me, id)), "latest": ts(newest), "mention_count": mentions, "has_unreads": unread > 0});
                push(&mut out[kind], entry);
            }
            let mut by_channel = BTreeMap::<String, u32>::new();
            for thread in threads(&world, me) {
                if thread["unread_replies"] != json!([]) {
                    let channel = thread["root_msg"]["channel"].as_str().unwrap_or_default();
                    *by_channel.entry(channel.to_owned()).or_default() += 1;
                }
            }
            let unread: u32 = by_channel.values().sum();
            out["threads"] = json!({"has_unreads": unread > 0, "mention_count": 0, "unread_count": unread,
                "unread_count_by_channel": by_channel, "mention_count_by_channel": {}});
            out["activity_v2"] = world.activity_counts(me);
            Ok(out)
        }
        "client.dms" => {
            let world = state.lock();
            // Slack has another form of this answer without `priority_mode`.
            let mut dms = Vec::new();
            for (id, channel) in &world.channels {
                if channel.info["is_im"] != true && channel.info["is_mpim"] != true {
                    continue;
                }
                let newest = channel.messages.values().next_back();
                if let (true, Some(message)) = (channel.members.contains(me), newest) {
                    let latest = message["ts"].clone();
                    let info = world.channel_info(me, id);
                    dms.push(
                        json!({"id": id, "message": message, "latest": latest, "channel": info}),
                    );
                }
            }
            dms.sort_by(|a, b| b["latest"].as_str().cmp(&a["latest"].as_str()));
            let from: usize = text("cursor").parse().unwrap_or(0);
            let next = from + 50;
            let marker = (next < dms.len()).then(|| next.to_string());
            let page: Vec<Value> = dms.into_iter().skip(from).take(50).collect();
            Ok(json!({
                "ims": [], "mpims": [], "dms": page,
                "response_metadata": {"next_cursor": marker.unwrap_or_default()},
            }))
        }
        "users.channelSections.list" => {
            let world = state.lock();
            let sections = if me == world.me {
                world.sections.clone()
            } else {
                json!([])
            };
            Ok(json!({"channel_sections": sections}))
        }
        "emoji.add" => {
            let (name, image) = (need("name")?, need("image")?);
            state.change(|world| {
                if world.emoji.contains_key(name) {
                    return Err("error_name_taken");
                }
                world.emoji.insert(name.to_owned(), image.to_owned());
                let event = json!({
                    "type": "emoji_changed", "subtype": "add", "name": name, "value": image,
                });
                world.emit(Audience::Everyone, event);
                Ok(json!({}))
            })
        }
        "gif.featured" | "gif.search" => {
            let words = text("query").trim().to_lowercase();
            let gifs = if words == "nothing" { 0 } else { 50 };
            let gifs: Vec<Value> = (0..gifs).map(|at| gif(&state.base, &words, at)).collect();
            Ok(json!({"gifs": gifs}))
        }
        "emoji.list" => Ok(json!({"emoji": state.lock().emoji})),
        "users.info" => {
            let world = state.lock();
            if text("self") == "true" && !text("team").is_empty() {
                let known = world.person(me).ok_or("user_not_found")?;
                let admin = known["is_admin"] == true;
                let mut user = as_client(known);
                user["team_user"] = json!({
                    "team_id": text("team"), "user_id": me,
                    "is_admin": admin, "is_owner": false, "is_primary_owner": false,
                });
                return Ok(json!({"user": user}));
            }
            if let Some(ids) = params.get("users") {
                let users: Vec<_> = ids
                    .split(',')
                    .filter_map(|id| world.person(id))
                    .map(as_client)
                    .collect();
                return Ok(json!({"users": users}));
            }
            let user = world.person(need("user")?).ok_or("user_not_found")?;
            Ok(json!({"user": as_client(user)}))
        }
        "users.list" => {
            let world = state.lock();
            let members: Vec<_> = world
                .users
                .values()
                .filter(|user| !world.is_stranger(user))
                .map(|user| as_client(user.clone()))
                .collect();
            Ok(json!({"members": members, "response_metadata": {"next_cursor": ""}}))
        }
        "users.getPresence" => {
            let active = state.lock().active.contains(need("user")?);
            Ok(json!({"presence": if active { "active" } else { "away" }}))
        }
        "presence.set" => {
            state.change(|world| world.set_presence(me, text("presence") != "away"));
            Ok(json!({}))
        }
        "users.profile.get" => {
            let world = state.lock();
            let user = world
                .person(params.get("user").map_or(me, String::as_str))
                .ok_or("user_not_found")?;
            Ok(json!({"profile": user["profile"]}))
        }
        "apps.profile.get" => {
            let app = need("app")?.to_owned();
            let world = state.lock();
            let bot = world
                .users
                .values()
                .find(|user| user["profile"]["api_app_id"].as_str() == Some(app.as_str()));
            let id = bot.and_then(|user| user["id"].as_str()).unwrap_or_default();
            let name = bot
                .and_then(|user| user["profile"]["real_name"].as_str())
                .unwrap_or_default();
            let active = world
                .channels
                .values()
                .filter(|channel| channel.members.contains(id))
                .count();
            let (about, actions, information) = match (id, app.as_str()) {
                ("UDEPLOY", _) => (
                    "Shares build updates in channels.",
                    vec![
                        "Perform actions in channels & conversations",
                        "Post messages in channels & conversations",
                    ],
                    vec!["Content and info about channels & conversations"],
                ),
                ("UISSUES", _) => (
                    "Tracks issues and answers questions about them.",
                    vec!["Perform actions in channels & conversations"],
                    vec![
                        "Content and info about channels & conversations",
                        "Basic information about people in channels & conversations",
                    ],
                ),
                _ => ("", Vec::new(), Vec::new()),
            };
            let domain = world.team["domain"].as_str().unwrap_or("test-workspace");
            Ok(json!({"ok": true, "profile": {
                "id": app, "name": name, "description": about,
                "active_channels": active,
                "permissions": {"actions": actions, "information": information},
                "permissions_url": format!("https://{domain}.slack.com/apps/{app}"),
            }}))
        }
        "users.profile.getSections" => {
            let world = state.lock();
            let id = params.get("user").map_or(me, String::as_str);
            let user = world.person(id).ok_or("user_not_found")?;
            let (said, file) = world.said.get(id).cloned().unwrap_or_default();
            let element = |id: &str, key: &str, kind: &str| {
                json!({
                    "__typename": kind, "elementId": id, "elementKey": key, "label": key,
                    "isHidden": false, "permissions": {"ui": true, "api": true, "scim": false},
                })
            };
            let mut title = element("Pe0TITLE", "title", "ProfileTextElement");
            title["text"] = user["profile"]["title"].clone();
            let mut words = element("Pe0WORDS", "Name Pronunciation", "ProfileTextElement");
            words["text"] = said.into();
            let mut sound = element("Pe0SOUND", "Name Recording", "ProfileFileElement");
            sound["fileId"] = file.into();
            let header = json!({
                "sectionId": "Ps0HEADER", "type": "HEADER", "label": "", "order": 0,
                "isHidden": false, "profileElements": [title, words, sound],
            });
            let fields = profile_fields();
            let values = &user["profile"]["fields"];
            let elements: Vec<Value> = fields
                .iter()
                .filter(|field| field["section_id"] == "Ps0ABOUT")
                .filter_map(|field| {
                    let id = field["id"].as_str()?;
                    let value = &values[id];
                    if value["value"].as_str().is_none_or(str::is_empty) {
                        return None;
                    }
                    let mut element = json!({
                        "__typename": "ProfileTextElement", "elementId": format!("Pe0{id}"),
                        "elementKey": id, "label": field["label"], "isHidden": false,
                        "permissions": {"ui": false, "api": false, "scim": false},
                    });
                    match field["type"].as_str() {
                        Some("date") => {
                            element["type"] = json!("DATE");
                            element["date"] = value["value"].clone();
                        }
                        Some("link") => {
                            element["type"] = json!("LINK");
                            element["uri"] = value["value"].clone();
                            element["displayText"] = value["alt"].clone();
                        }
                        _ => {
                            element["type"] = json!("TEXT");
                            element["text"] = value["value"].clone();
                        }
                    }
                    Some(element)
                })
                .collect();
            let about = json!({
                "sectionId": "Ps0ABOUT", "type": "ADDITIONAL_INFO", "label": "About me", "order": 4,
                "isHidden": false, "profileElements": elements,
            });
            let contact = json!({
                "sectionId": "Ps0CONTACT", "type": "CONTACT", "label": "Contact information",
                "order": 2, "isHidden": false, "profileElements": [],
            });
            let sections = json!([header, contact, crate::org::section(id), about]);
            Ok(json!({"result": {"data": {"user": {"id": id, "profileSections": sections}}}}))
        }
        "users.profile.setSections" => {
            if need("user")? != me || need("section")? != "Ps0HEADER" {
                return Err("not_authorized");
            }
            let elements: Vec<Value> =
                serde_json::from_str(need("elements")?).map_err(|_| "invalid_arguments")?;
            state.change(|world| {
                for element in elements {
                    let words = element["text"]["text"].as_str().unwrap_or_default();
                    match element["element_id"].as_str() {
                        Some("Pe0TITLE") => {
                            world.update_user(me, |user| user["profile"]["title"] = words.into());
                        }
                        Some("Pe0WORDS") => {
                            world.said.entry(me.into()).or_default().0 = words.into();
                        }
                        Some("Pe0SOUND") => {
                            let file = element["file"]["fileId"].as_str().map(str::to_owned);
                            if file
                                .as_ref()
                                .is_some_and(|id| !world.file_info.contains_key(id))
                            {
                                return Err("file_not_found");
                            }
                            world.said.entry(me.into()).or_default().1 = file;
                        }
                        _ => return Err("element_not_found"),
                    }
                }
                Ok(json!({}))
            })
        }
        "team.profile.get" => Ok(json!({"profile": {"sections": [], "fields": profile_fields()}})),
        "users.priority.add" | "users.priority.remove" => {
            let user = need("user")?.to_owned();
            if user == me {
                return Err("no_self_vip");
            }
            state.change(|world| {
                let known = world.prefs.get("vip_users").and_then(Value::as_str);
                let known = known.unwrap_or_default().split(',');
                let mut people: Vec<&str> = known
                    .filter(|known| !known.is_empty() && *known != user)
                    .collect();
                if method == "users.priority.add" {
                    people.push(&user);
                }
                let value = Value::from(people.join(","));
                world.outbox.push(Broadcast {
                    audience: Audience::User(me.into()),
                    event: json!({"type": "pref_change", "name": "vip_users", "value": value}),
                });
                world.prefs.insert("vip_users".into(), value);
            });
            Ok(json!({}))
        }
        "users.setPhoto" => {
            let photo = need("image")?;
            state.change(|world| {
                world.update_user(me, |user| {
                    for size in ["48", "72", "192", "512"] {
                        user["profile"][format!("image_{size}")] = photo.into();
                    }
                });
            });
            Ok(json!({}))
        }
        "users.profile.set" => {
            let profile: Value =
                serde_json::from_str(need("profile")?).map_err(|_| "invalid_profile")?;
            let fields = profile.as_object().cloned().ok_or("invalid_profile")?;
            state.change(|world| {
                world.update_user(me, |user| {
                    for (key, value) in fields {
                        if key != "fields" {
                            user["profile"][&key] = value;
                            continue;
                        }
                        for (id, value) in value.as_object().cloned().unwrap_or_default() {
                            user["profile"]["fields"][&id] = value;
                        }
                    }
                    let real = user["profile"]["real_name"].clone();
                    user["real_name"] = real;
                });
            });
            Ok(json!({}))
        }
        "users.prefs.setNotifications" => {
            let (name, value) = (need("name")?.to_owned(), need("value")?);
            if text("global") == "true" {
                let value = typed(value);
                state.change(|world| {
                    world.notify.insert(name, value);
                    let all = world.notifications();
                    world.outbox.push(Broadcast {
                        audience: Audience::User(me.into()),
                        event: json!({"type": "pref_change", "name": "all_notifications_prefs", "value": all}),
                    });
                });
                return Ok(json!({}));
            }
            let channel = need("channel_id")?;
            if name == "muted" {
                state.change(|world| world.mute(me, channel, value == "true"));
                return Ok(json!({}));
            }
            let value = typed(value);
            state.change(|world| {
                let own = world.channel_notify.entry(channel);
                let own = own.or_insert_with(|| json!({}));
                if text("sync") == "true" {
                    own["mobile"] = value.clone();
                }
                own[&name] = value;
                let all = world.notifications();
                world.outbox.push(Broadcast {
                    audience: Audience::User(me.into()),
                    event: json!({"type": "pref_change", "name": "all_notifications_prefs", "value": all}),
                });
            });
            Ok(json!({}))
        }
        "users.channelSections.channels.bulkUpdate" => {
            let list = |key: &str| serde_json::from_str::<Value>(text(key)).unwrap_or(json!([]));
            state.change(|world| world.move_channels(me, &list("remove"), &list("insert")))?;
            Ok(json!({}))
        }
        "conversations.list" => {
            let world = state.lock();
            let types = params.get("types").map_or("public_channel", String::as_str);
            let start: usize = text("cursor").parse().unwrap_or(0);
            let limit = limit(100);
            let all: Vec<&String> = world
                .channels
                .iter()
                .filter(|(_, channel)| {
                    let private = channel.info["is_private"] == true;
                    let im = channel.info["is_im"] == true;
                    let kind = if im {
                        "im"
                    } else if private {
                        "private_channel"
                    } else {
                        "public_channel"
                    };
                    types.split(',').any(|wanted| wanted == kind)
                        && channel.info["is_list"] != true
                        && (kind == "public_channel" || channel.members.contains(me))
                })
                .map(|(id, _)| id)
                .collect();
            let page: Vec<_> = all
                .iter()
                .skip(start)
                .take(limit)
                .filter_map(|id| world.channel_info(me, id))
                .collect();
            let next = if start + limit < all.len() {
                (start + limit).to_string()
            } else {
                String::new()
            };
            Ok(json!({"channels": page, "response_metadata": {"next_cursor": next}}))
        }
        "conversations.info" => {
            let world = state.lock();
            let channel = need("channel")?;
            visible(&world, channel)?;
            let info = world.channel_info(me, channel).unwrap_or_default();
            let mut out = if info["user"] == "UDEPLOY" && !text("return_app_home").is_empty() {
                drop(world);
                state.lock().app_home(me)
            } else {
                json!({})
            };
            out["channel"] = info;
            Ok(out)
        }
        // The versions of the channels that a client has. It gets the ones that are newer.
        "conversations.genericInfo" => {
            let world = state.lock();
            let wanted: Value =
                serde_json::from_str(need("updated_channels")?).map_err(|_| "invalid_arguments")?;
            let wanted = wanted.as_object().into_iter().flatten().map(|(id, _)| id);
            let seen = wanted.filter(|id| visible(&world, id).is_ok());
            let channels: Vec<_> = seen.filter_map(|id| world.channel_info(me, id)).collect();
            Ok(json!({"channels": channels, "unchanged_channel_ids": []}))
        }
        "conversations.members" => {
            let world = state.lock();
            let channel = need("channel")?;
            visible(&world, channel)?;
            let channel = &world.channels[channel];
            let start: usize = text("cursor").parse().unwrap_or(0);
            let limit = limit(100);
            let all = channel.members.iter().cloned();
            let page: Vec<_> = all
                .chain(world.crowd.ids(channel.crowd))
                .skip(start)
                .take(limit)
                .collect();
            let more = start + limit < channel.members.len() + channel.crowd;
            let next = more.then(|| (start + limit).to_string());
            Ok(
                json!({"members": page, "response_metadata": {"next_cursor": next.unwrap_or_default()}}),
            )
        }
        "conversations.history" => {
            let world = state.lock();
            let channel = need("channel")?;
            visible(&world, channel)?;
            let inclusive = matches!(text("inclusive"), "true" | "1");
            let latest = micros(text("latest")).filter(|at| *at > 0);
            let oldest = micros(text("oldest")).filter(|at| *at > 0);
            let limit = limit(100);
            let shown = world.channels[channel]
                .messages
                .iter()
                .filter(|(at, message)| {
                    let reply =
                        !message["thread_ts"].is_null() && message["thread_ts"] != message["ts"];
                    let edge = |bound: u64| inclusive && **at == bound;
                    (!reply || message["subtype"] == "thread_broadcast")
                        && latest.is_none_or(|latest| **at < latest || edge(latest))
                        && oldest.is_none_or(|oldest| **at > oldest || edge(oldest))
                });
            // With only `oldest`, Slack starts from that end.
            let mut page: Vec<&Value> = if oldest.is_some() && latest.is_none() {
                shown.map(|(_, message)| message).take(limit + 1).collect()
            } else {
                shown
                    .map(|(_, message)| message)
                    .rev()
                    .take(limit + 1)
                    .collect()
            };
            let more = page.len() > limit;
            page.truncate(limit);
            if oldest.is_some() && latest.is_none() {
                page.reverse();
            }
            let page: Vec<_> = page
                .into_iter()
                .map(|message| world.personal(me, channel, message))
                .collect();
            Ok(json!({"messages": page, "has_more": more}))
        }
        "conversations.replies" => {
            let channel = need("channel")?;
            // The thread of a section in a canvas, which may not have started yet.
            let root = match need("ts")?.strip_prefix("Qpc:") {
                Some(section) => {
                    let words: Value =
                        serde_json::from_str(text("content_snippet")).unwrap_or_default();
                    let words = words["mrkdwn"].as_str().unwrap_or_default();
                    state.change(|world| {
                        visible(world, channel)?;
                        let now = world.next_ts();
                        world.section_thread(channel, section, words, now)
                    })?
                }
                None => at("ts")?,
            };
            let world = state.lock();
            visible(&world, channel)?;
            let messages = &world.channels[channel].messages;
            let first = messages.get(&root).ok_or("thread_not_found")?;
            let name = ts(root);
            let inclusive = u64::from(text("inclusive") == "true");
            let after = at("oldest").map_or(root, |ts| ts - inclusive).max(root);
            let before = at("latest").unwrap_or(u64::MAX).max(after + 1);
            // The first message counts too.
            let limit = limit(200).saturating_sub(1).max(1);
            let mut replies: Vec<_> = messages
                .range(after + 1..=before)
                .filter(|(_, m)| m["thread_ts"] == name.as_str())
                .map(|(_, m)| m.clone())
                .collect();
            let more = limit < replies.len();
            // The replies next to the bound, and the newest ones where there is no older bound.
            // Slack can leave the cursor out.
            if more && at("oldest").is_err() {
                replies.drain(..replies.len() - limit);
            }
            replies.truncate(limit);
            let mut all = vec![world.personal(me, channel, first)];
            all.extend(replies);
            Ok(json!({"messages": all, "has_more": more}))
        }
        "conversations.mark" => {
            let (channel, at) = (need("channel")?, at("ts")?);
            state.change(|world| world.mark(me, channel, at));
            Ok(json!({}))
        }
        "conversations.join" => {
            let channel = need("channel")?;
            state.change(|world| world.join(me, channel))?;
            Ok(json!({"channel": state.lock().channel_info(me, channel)}))
        }
        "conversations.leave" => {
            let channel = need("channel")?;
            state.change(|world| {
                let state = world.channels.get_mut(channel).ok_or("channel_not_found")?;
                if state.info["is_general"] == true {
                    return Err("cant_leave_general");
                }
                state.members.remove(me);
                Ok(json!({}))
            })
        }
        "conversations.close" => {
            let channel = need("channel")?.to_owned();
            state.change(|world| {
                visible(world, &channel)?;
                world.outbox.push(Broadcast {
                    audience: Audience::User(me.into()),
                    event: json!({"type": "im_close", "channel": channel, "user": me}),
                });
                Ok(json!({}))
            })
        }
        "drafts.list" => {
            let world = state.lock();
            let drafts = world.drafts.iter().filter(|((user, _), _)| user == me);
            let drafts: Vec<&Value> = drafts.map(|(_, draft)| draft).collect();
            Ok(json!({"drafts": drafts, "has_more": false}))
        }
        "drafts.create" | "drafts.update" => {
            let parse = |name| serde_json::from_str::<Value>(text(name));
            let blocks = parse("blocks").map_err(|_| "invalid_blocks")?;
            let to = parse("destinations").map_err(|_| "invalid_destinations")?;
            let due: i64 = text("date_scheduled").parse().unwrap_or(0);
            let new = method == "drafts.create";
            if due > 0 && due <= (crate::world::now() / 1_000_000) as i64 {
                return Err("time_in_past");
            }
            state.change(|world| {
                let id = if new {
                    format!("Dr{:X}", crate::world::now())
                } else {
                    need("draft_id")?.to_owned()
                };
                let key = (me.to_owned(), id.clone());
                if !new {
                    newer_draft(world, &key, text("client_last_updated_ts"))?;
                }
                // Slack keeps one draft of a conversation in its message box.
                let loose = text("is_from_composer") == "true";
                let place = |to: &Value| (to[0]["channel_id"].clone(), to[0]["thread_ts"].clone());
                let in_box = |(known, draft): (&(String, String), &Value)| {
                    known.0 == me
                        && known.1 != id
                        && draft["is_from_composer"] == false
                        && place(&draft["destinations"]) == place(&to)
                };
                if !loose && world.drafts.iter().any(in_box) {
                    return Err("attached_draft_exists");
                }
                let draft = json!({
                    "id": id, "user_id": me, "team_id": world.team["id"], "blocks": blocks,
                    "client_msg_id": text("client_msg_id"), "destinations": to,
                    "file_ids": parse("file_ids").unwrap_or(json!([])),
                    "file_permissions": parse("file_permissions").unwrap_or(json!([])),
                    "date_created": (crate::world::now() / 1_000_000) as i64, "date_scheduled": due,
                    "attachments": parse("attachments").unwrap_or(json!([])),
                    "last_updated_ts": ts(crate::world::now()), "is_from_composer": loose,
                    "is_deleted": false, "is_sent": false,
                });
                world.drafts.insert(key.clone(), draft.clone());
                if due > 0 {
                    tokio::spawn(send_later(state.clone(), key, due));
                }
                let kind = if new { "draft_create" } else { "draft_update" };
                world.outbox.push(Broadcast {
                    audience: Audience::User(me.into()),
                    event: json!({"type": kind, "draft": draft}),
                });
                Ok(json!({"draft": draft}))
            })
        }
        "drafts.delete" => {
            let id = need("draft_id")?.to_owned();
            state.change(|world| {
                let key = (me.to_owned(), id.clone());
                newer_draft(world, &key, text("client_last_updated_ts"))?;
                let gone = world.drafts.remove(&(me.to_owned(), id.clone()));
                world.outbox.push(Broadcast {
                    audience: Audience::User(me.into()),
                    event: json!({"type": "draft_delete", "draft_id": id}),
                });
                gone.map(|_| json!({})).ok_or("draft_not_found")
            })
        }
        "users.prefs.get" => {
            // Slack sends large settings only to a client that names them.
            let picked = [
                ("E1f44d", 42),
                ("E1f389", 31),
                ("E1f440", 24),
                ("E2764-fe0f", 19),
                ("Eblob-yay", 12),
                ("E1f602", 9),
                ("E1f680", 7),
                ("E1f914", 5),
                ("E1f44b-1f3fd", 3),
            ];
            let picked = picked.map(|(id, count)| {
                (
                    id.to_owned(),
                    json!({"id": id, "count": count, "visits": []}),
                )
            });
            let mut frecency = serde_json::Map::from_iter(picked);
            frecency.insert(
                "eyes".into(),
                json!([{"id": "E1f440", "count": 3, "visits": []}]),
            );
            let large = [
                ("frecency", Value::Object(frecency).to_string()),
                ("emoji_use", json!({"+1": 2, "rocket": 90}).to_string()),
            ];
            let names: Vec<&str> = params
                .get("prefs")
                .map(|names| names.split(',').collect())
                .unwrap_or_default();
            let world = state.lock();
            let mut found = serde_json::Map::new();
            for name in names {
                if let Some((_, text)) = large.iter().find(|(large, _)| *large == name) {
                    found.insert(name.to_owned(), json!(text));
                } else if let Some(value) = world.prefs.get(name) {
                    found.insert(name.to_owned(), value.clone());
                }
            }
            Ok(json!({"prefs": found}))
        }
        "users.prefs.set" => {
            // One preference by name, or many as JSON.
            let many = serde_json::from_str::<Value>(text("prefs")).ok();
            let many = many.as_ref().and_then(Value::as_object);
            let all = match many {
                Some(many) => many
                    .iter()
                    .map(|(name, one)| (name.clone(), one.clone()))
                    .collect(),
                None => vec![(need("name")?.to_owned(), typed(need("value")?))],
            };
            state.change(|world| {
                for (name, value) in all {
                    world.outbox.push(Broadcast {
                        audience: Audience::User(me.into()),
                        event: json!({"type": "pref_change", "name": name, "value": value}),
                    });
                    world.prefs.insert(name, value);
                }
            });
            Ok(json!({}))
        }
        "users.emailtoken.get" => state.change(|world| match &world.email_token {
            Some(token) => Ok(json!({"email_forwarding_addresses": [token]})),
            None => Err("no_emailtoken"),
        }),
        "users.emailtoken.create" => {
            let token = json!({
                "token_id": 7, "token": "k3x9", "email_address": "k3x9@test.example.com",
            });
            state.change(|world| world.email_token = Some(token.clone()));
            Ok(token)
        }
        "users.emailtoken.delete" => {
            need("email_token_id")?;
            let gone = state.change(|world| world.email_token.take());
            gone.map(|_| json!({})).ok_or("no_emailtoken")
        }
        "search.team" => Ok(json!({"items": usergroups(), "next_cursor_mark": ""})),
        "usergroups.list" => Ok(json!({"usergroups": usergroups()})),
        "subteams.info" => {
            let wanted: Vec<&str> = need("usergroups")?.split(',').collect();
            let mut groups = usergroups();
            groups.retain(|group| wanted.iter().any(|id| group["id"] == **id));
            Ok(json!({"subteams": groups}))
        }
        "usergroups.users.list" => {
            let id = need("usergroup")?;
            let mut groups = usergroups().into_iter();
            let group = groups
                .find(|group| group["id"] == id)
                .ok_or("no_such_subteam")?;
            Ok(json!({"users": group["users"]}))
        }
        "chat.shareMessage" => {
            let (channel, to) = (need("channel")?, need("share_channel")?);
            let at = at("timestamp")?;
            let mut message =
                json!({"user": me, "text": text("text"), "client_msg_id": need("client_msg_id")?});
            if let Some(blocks) = params.get("blocks") {
                message["blocks"] = serde_json::from_str(blocks).map_err(|_| "invalid_blocks")?;
            }
            let sent = state.change(|world| {
                visible(world, channel)?;
                visible(world, to)?;
                let url = format!("{}/archives/{channel}/p{at}", state.base);
                message["attachments"] = json!([quoted(world, &url).ok_or("message_not_found")?]);
                world.post(to, message)
            })?;
            Ok(json!({"ts": sent["ts"]}))
        }
        "chat.command" => match need("command")? {
            "/shrug" => {
                let words = format!("{} ¯\\_(ツ)_/¯", text("text"));
                let message = json!({"user": me, "text": words.trim_start()});
                state.change(|world| {
                    visible(world, need("channel")?)?;
                    world.post(need("channel")?, message)
                })?;
                Ok(json!({}))
            }
            "/me" => {
                let channel = need("channel")?;
                let mut message =
                    json!({"user": me, "text": text("text"), "subtype": "me_message"});
                if let Some(blocks) = params.get("blocks") {
                    message["blocks"] =
                        serde_json::from_str(blocks).map_err(|_| "invalid_blocks")?;
                }
                state.change(|world| {
                    visible(world, channel)?;
                    world.post(channel, message)
                })?;
                Ok(json!({}))
            }
            "/away" => {
                state.change(|world| world.set_presence(me, false));
                Ok(json!({"response": "You are now marked as *away*."}))
            }
            "/topic" => {
                let (channel, topic) = (need("channel")?, text("text").to_owned());
                state.change(|world| {
                    let state = world.channels.get_mut(channel).ok_or("channel_not_found")?;
                    state.info["topic"] = json!({"value": topic, "creator": me, "last_set": 0});
                    let line = json!({"user": me, "subtype": "channel_topic", "topic": topic, "text": format!("set the channel topic: {topic}")});
                    world.post(channel, line)
                })?;
                Ok(json!({}))
            }
            "/deploy" | "/poll" => state.change(|world| world.app_command(me, params)),
            "/remind" | "/invite" => {
                Ok(json!({"response": format!("{} heard: {}", need("command")?, text("text"))}))
            }
            // at-channel, which pings for people who cannot.
            kind @ ("/channel" | "/here") => {
                let blocks: Value =
                    serde_json::from_str(need("blocks")?).map_err(|_| "invalid_blocks")?;
                let message = json!({"user": "UISSUES", "bot_id": "B08G06U6SJG", "app_id": "A08FPGU02A2",
                    "username": "Umina", "text": format!("<!{}> {}", &kind[1..], text("text")), "blocks": blocks,
                    "metadata": {"event_type": "ping", "event_payload": {"source_user_id": me}}});
                state.change(|world| world.post(need("channel")?, message))?;
                Ok(json!({}))
            }
            _ => Err("unknown_command"),
        },
        "conversations.open" => {
            let mut people: BTreeSet<String> =
                need("users")?.split(',').map(str::to_owned).collect();
            people.insert(me.into());
            state.change(|world| {
                let id = world.direct_message(&people)?;
                Ok(json!({"channel": world.channel_info(me, &id)}))
            })
        }
        "chat.postMessage" => {
            let channel = need("channel")?;
            let body = text("text");
            let attached: Value = serde_json::from_str(text("attachments")).unwrap_or_default();
            if body.trim().is_empty() && text("blocks").is_empty() && attached[0].is_null() {
                return Err("no_text");
            }
            let mut message = json!({"user": me, "text": body});
            if let Some(root) = params.get("thread_ts").and_then(|root| micros(root)) {
                let world = state.lock();
                let root = world
                    .channels
                    .get(channel)
                    .and_then(|it| it.messages.get(&root));
                if root.is_some_and(|root| root["is_locked"] == true) {
                    return Err("thread_locked");
                }
            }
            if attached[0].is_object() {
                message["attachments"] = attached;
            }
            if let Ok(blocks) = serde_json::from_str::<Value>(text("blocks")) {
                message["blocks"] = blocks;
            }
            if let Some(id) = params.get("client_msg_id") {
                message["client_msg_id"] = json!(id);
            }
            if let Some(thread) = params.get("thread_ts") {
                message["thread_ts"] = json!(thread);
                if text("reply_broadcast") == "true" {
                    message["subtype"] = json!("thread_broadcast");
                }
            }
            if let Some(name) = params.get("username") {
                message["username"] = json!(name);
            }
            let message = state.change(|world| {
                visible(world, channel)?;
                if !world.channels[channel].members.contains(me) {
                    return Err("not_in_channel");
                }
                // Slack's own client lists the links. Others leave it to Slack.
                let listed: Value = serde_json::from_str(text("unfurl")).unwrap_or_default();
                let listed: Vec<&str> = match listed.as_array() {
                    Some(listed) => listed
                        .iter()
                        .filter_map(|one| one["url"].as_str())
                        .collect(),
                    None if text("unfurl_links") == "true" => links(text("text")).collect(),
                    None => Vec::new(),
                };
                let seen = listed
                    .into_iter()
                    .filter_map(|url| quoted(world, url).or_else(|| unfurl(&state.base, url)));
                let seen: Vec<Value> = seen.collect();
                if let Some(own) = message["attachments"].as_array_mut() {
                    own.extend(seen);
                } else if !seen.is_empty() {
                    message["attachments"] = seen.into();
                }
                world.post(channel, message)
            })?;
            tokio::spawn(answer(
                state.clone(),
                channel.to_owned(),
                me.to_owned(),
                message.clone(),
            ));
            Ok(json!({"channel": channel, "ts": message["ts"], "message": message}))
        }
        "chat.unfurlLink" => {
            let url = need("url")?;
            if url.split('/').nth(2) == Some("github.com") {
                return Ok(json!({"attachments": {url: {
                    "is_preview_pending": true, "is_app_unfurl": true,
                    "app_unfurl_url": url, "app_id": "A0MOCKAPP",
                }}}));
            }
            let found = unfurl(&state.base, url).ok_or("cannot_unfurl_url")?;
            Ok(json!({"attachments": {url: found}}))
        }
        "chat.update" => {
            let (channel, at) = (need("channel")?, at("ts")?);
            let blocks = serde_json::from_str(text("blocks")).ok();
            state.change(|world| world.edit(channel, at, me, text("text"), blocks))?;
            Ok(json!({"channel": channel, "ts": ts(at), "text": text("text")}))
        }
        "chat.delete" => {
            let (channel, at) = (need("channel")?, at("ts")?);
            state.change(|world| world.delete(channel, at, Some(me)))?;
            Ok(json!({}))
        }
        "moderation.locks.create" | "moderation.locks.remove" | "moderation.thread.hide" => {
            let (channel, at) = (need("channel_id")?, at("thread_ts")?);
            state.change(|world| {
                if world
                    .users
                    .get(me)
                    .is_none_or(|user| user["is_admin"] != true)
                {
                    return Err("not_allowed");
                }
                if method == "moderation.thread.hide" {
                    return world.delete(channel, at, None);
                }
                world.lock(channel, at, method == "moderation.locks.create")
            })?;
            Ok(json!({}))
        }
        "pins.add" | "pins.remove" => {
            let (channel, at) = (need("channel")?, at("timestamp")?);
            state.change(|world| world.pin(channel, at, me, method == "pins.add"))?;
            Ok(json!({}))
        }
        "chat.deleteAttachment" => {
            let (channel, at) = (need("channel")?, at("ts")?);
            let id: u64 = need("attachment")?
                .parse()
                .map_err(|_| "invalid_arguments")?;
            state.change(|world| world.delete_attachment(channel, at, me, id))?;
            Ok(json!({}))
        }
        "chat.removeFile" => {
            let (channel, at) = (need("channel")?, at("ts")?);
            let file = need("file")?;
            state.change(|world| world.remove_file(channel, at, me, file))?;
            Ok(json!({}))
        }
        "chat.getPermalink" => {
            let (channel, at) = (need("channel")?, at("message_ts")?);
            Ok(json!({"permalink": format!("{}/archives/{channel}/p{at}", state.base)}))
        }
        "reactions.add" | "reactions.remove" => {
            let (channel, at, name) = (need("channel")?, at("timestamp")?, need("name")?);
            let base = name.split("::").next().unwrap_or(name);
            if base.is_empty() || base.contains(char::is_whitespace) {
                return Err("invalid_name");
            }
            state.change(|world| world.react(channel, at, me, name, method == "reactions.add"))?;
            Ok(json!({}))
        }
        "search.modules.messages" => Ok(search(&state.lock(), me, need("query")?, params)),
        "subscriptions.thread.getView" => {
            let world = state.lock();
            let mut found = threads(&world, me);
            if let Some(before) = params.get("current_ts") {
                let latest = |thread: &Value| {
                    thread["root_msg"]["latest_reply"]
                        .as_str()
                        .map(str::to_owned)
                };
                found.retain(|thread| latest(thread).is_some_and(|ts| ts < *before));
            }
            let limit = params
                .get("limit")
                .and_then(|limit| limit.parse().ok())
                .unwrap_or(10);
            let more = found.len() > limit;
            found.truncate(limit);
            Ok(json!({"threads": found, "has_more": more}))
        }
        "subscriptions.thread.mark" => {
            let (channel, root, at) = (need("channel")?.to_owned(), at("thread_ts")?, at("ts")?);
            state.change(|world| {
                let key = (me.to_owned(), channel.clone(), root);
                world.subscriptions.entry(key).or_default().last_read = at;
                world.outbox.push(Broadcast {
                    audience: Audience::User(me.into()),
                    event: json!({"type": "thread_marked", "subscription": {"type": "thread", "channel": channel, "thread_ts": ts(root), "last_read": ts(at), "active": true}}),
                });
            });
            Ok(json!({}))
        }
        "subscriptions.thread.add" | "subscriptions.thread.remove" => {
            let (channel, root) = (need("channel")?.to_owned(), at("thread_ts")?);
            let on = method == "subscriptions.thread.add";
            state.change(|world| {
                let key = (me.to_owned(), channel.clone(), root);
                if on {
                    world.subscriptions.entry(key).or_default().last_read =
                        micros(text("last_read")).unwrap_or(0);
                } else {
                    world.subscriptions.remove(&key);
                }
                let kind = if on { "thread_subscribed" } else { "thread_unsubscribed" };
                world.outbox.push(Broadcast {
                    audience: Audience::User(me.into()),
                    event: json!({"type": kind, "subscription": {"type": "thread", "channel": channel, "thread_ts": ts(root), "active": on}}),
                });
            });
            Ok(json!({}))
        }
        "files.info" => {
            let world = state.lock();
            let info = world.file_info.get(need("file")?).ok_or("file_not_found")?;
            Ok(json!({"file": info, "comments": []}))
        }
        "search.modules.people" => Ok(search_people(&state.lock(), text("query"), params)),
        "search.modules.channels" => Ok(search_channels(&state.lock(), me, text("query"), params)),
        "search.modules.files" => Ok(search_files(&state.lock(), me, text("query"), params)),
        "files.list" => {
            let world = state.lock();
            let types = text("types");
            let query = text("query").to_lowercase();
            let mut files: Vec<&Value> = world
                .file_info
                .values()
                .filter(|file| {
                    let canvas = file["filetype"] == "quip";
                    let kind = types.is_empty()
                        || types.split(',').any(|kind| match kind {
                            "all" => true,
                            "canvas" | "spaces" => canvas,
                            "list" | "lists" => file["filetype"] == "list",
                            "images" => file["mimetype"]
                                .as_str()
                                .is_some_and(|m| m.starts_with("image/")),
                            _ => false,
                        });
                    let ids = text("files");
                    let named = ids.is_empty() || ids.split(',').any(|id| file["id"] == id);
                    kind && named
                        && file["title"]
                            .as_str()
                            .is_some_and(|title| title.to_lowercase().contains(&query))
                        && (text("user").is_empty() || file["user"] == text("user"))
                        && (text("channel").is_empty()
                            || file["channels"].as_array().is_some_and(|channels| {
                                channels.iter().any(|channel| channel == text("channel"))
                            }))
                })
                .collect();
            files.sort_by_key(|file| {
                std::cmp::Reverse((file["created"].as_u64(), file["id"].as_str()))
            });
            Ok(
                json!({"files": files, "paging": {"count": files.len(), "total": files.len(), "page": 1, "pages": 1}}),
            )
        }
        "files.delete" | "canvases.delete" => {
            let id = params
                .get("file")
                .or_else(|| params.get("canvas_id"))
                .ok_or("invalid_arguments")?;
            state.change(|world| {
                world.file_info.remove(id).ok_or("file_not_found")?;
                world.canvases.remove(id);
                world.lists.remove(id);
                world.files.remove(id);
                for channel in world.channels.values_mut() {
                    if channel.info["properties"]["canvas"]["file_id"] == id.as_str() {
                        channel.info["properties"] = json!({});
                    }
                }
                world.outbox.push(Broadcast {
                    audience: Audience::Everyone,
                    event: json!({"type": "file_deleted", "file_id": id}),
                });
                Ok(json!({}))
            })
        }
        "canvases.create" | "conversations.canvases.create" => Err("not_allowed_token_type"),
        "files.createCanvas" => {
            let content = need("markdown")?.trim();
            state.change(|world| {
                let id = world.add_canvas(me, None, Canvas::new(text("title"), content));
                Ok(json!({"file_id": id}))
            })
        }
        "canvases.edit" => {
            let changes: Value =
                serde_json::from_str(need("changes")?).map_err(|_| "invalid_arguments")?;
            // Slack takes one change in each call.
            let [change] = changes.as_array().ok_or("invalid_arguments")?.as_slice() else {
                return Err("invalid_arguments");
            };
            let id = need("canvas_id")?;
            state.change(|world| {
                world.edit_canvas(id, change)?;
                world.keep_version(id, me, crate::world::now());
                Ok(json!({}))
            })
        }
        "files.getUploadURL" => {
            let name = need("filename")?;
            let kind = [text("snippet_type"), text("subtype")].concat();
            let id = state.change(|world| {
                let id = world.next_file();
                world.uploads.insert(id.clone(), (name.to_owned(), kind));
                id
            });
            Ok(json!({"upload_url": format!("{}/upload/{id}", state.base), "file": id}))
        }
        "files.completeUpload" => {
            let done: Value =
                serde_json::from_str(need("files")?).map_err(|_| "invalid_arguments")?;
            state.change(|world| {
                let mut files = Vec::new();
                for file in done.as_array().into_iter().flatten() {
                    let id = file["id"].as_str().ok_or("invalid_arguments")?;
                    let (name, kind) = world.uploads.remove(id).ok_or("file_not_found")?;
                    let content = world.files.remove(id).ok_or("file_not_found")?;
                    let preview: String = match &content {
                        Content::Bytes(bytes) => {
                            String::from_utf8_lossy(bytes).chars().take(400).collect()
                        }
                        Content::Scene { .. } => String::new(),
                    };
                    let mut added =
                        world.add_file_as(id, &name, mimetype(&name), content, &state.base);
                    if matches!(&*kind, "slack_audio" | "slack_name_pronunciation") {
                        added["subtype"] = kind.into();
                        added["mimetype"] = "audio/mp4".into();
                        added["aac"] = added["url_private"].clone();
                    } else if kind == "slack_video" {
                        added["subtype"] = kind.into();
                        added["mp4"] = added["url_private"].clone();
                    } else if !kind.is_empty() {
                        added["mode"] = "snippet".into();
                        added["filetype"] = kind.into();
                        added["preview"] = preview.into();
                    }
                    world.file_info.insert(id.to_owned(), added.clone());
                    world.making.insert(id.to_owned());
                    tokio::spawn(make_file(state.clone(), id.to_owned(), me.to_owned()));
                    files.push(added);
                }
                Ok(json!({"files": files}))
            })
        }
        // Ends a huddle with outsiders for everyone, or sends one of them away for good.
        "huddles.external.end" | "huddles.external.kick" => {
            let channel = text("channel_id");
            let id = {
                let world = state.lock();
                if world.users[me]["is_restricted"] == true {
                    return Err("permission_denied");
                }
                world.huddle_in(channel).map(str::to_owned)
            };
            let id = id.ok_or("huddle_not_found")?;
            if method == "huddles.external.end" {
                state.meetings.stop(&id, None, Some(410));
                state.dismiss(&id, None);
                state.change(|world| world.close_huddle(&id));
            } else {
                let user = text("user_id");
                state.meetings.stop(&id, Some(user), Some(411));
                state.dismiss(&id, Some(user));
                state.change(|world| world.exit_huddle(&id, user));
            }
            Ok(json!({}))
        }
        _ if method.starts_with("rooms.")
            || method.starts_with("screenhero.")
            || method.starts_with("huddles.") =>
        {
            state.change(|world| world.huddle_call(me, method, params, &state.base))
        }
        _ if crate::documents::takes(method) => {
            state.change(|world| world.document_call(me, method, params))
        }
        _ => state.change(|world| world.page(me, method, params)),
    }
}

/// The fields that the workspace adds to every profile, in the sections they belong to.
fn profile_fields() -> Vec<Value> {
    vec![
        json!({"id": "Xf0ABOUT", "ordering": 0, "label": "What I do", "hint": "Ask me about…", "type": "text", "possible_values": null, "is_hidden": false, "section_id": "Ps0ABOUT"}),
        json!({"id": "Xf0TEAM", "ordering": 1, "label": "Shirt size", "hint": "", "type": "options_list", "possible_values": ["S", "M", "L", "XL"], "is_hidden": false, "section_id": "Ps0ABOUT"}),
        json!({"id": "Xf0START", "ordering": 2, "label": "Start date", "hint": "", "type": "date", "possible_values": null, "is_hidden": false, "section_id": "Ps0ABOUT"}),
        json!({"id": "Xf0SITE", "ordering": 3, "label": "Website", "hint": "", "type": "link", "possible_values": null, "is_hidden": false, "section_id": "Ps0ABOUT"}),
        json!({"id": "Xf0OFFICE", "ordering": 0, "label": "Office", "hint": "", "type": "text", "possible_values": null, "is_hidden": false, "section_id": "Ps0CONTACT"}),
        json!({"id": "Xf0MANAGER", "ordering": 4, "label": "Manager", "hint": "", "type": "user", "possible_values": null, "is_hidden": false, "section_id": "Ps0PEOPLE"}),
    ]
}

/// The text of rich text.
fn said(blocks: &Value) -> String {
    let part = |key: &str| blocks[key].as_str().unwrap_or_default();
    let words = match blocks {
        Value::Array(items) => items.iter().map(said).collect(),
        Value::Object(_) => match part("type") {
            "text" => part("text")
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;"),
            "user" => format!("<@{}>", part("user_id")),
            "channel" => format!("<#{}>", part("channel_id")),
            "broadcast" => format!("<!{}>", part("range")),
            "emoji" => format!(":{}:", part("name")),
            "link" if part("text").is_empty() => format!("<{}>", part("url")),
            "link" => format!("<{}|{}>", part("url"), part("text")),
            "rich_text_preformatted" => format!("```{}```\n", said(&blocks["elements"])),
            "rich_text_quote" => {
                let lines = said(&blocks["elements"]);
                lines.lines().map(|line| format!("&gt; {line}\n")).collect()
            }
            "rich_text_section" | "rich_text_header" => said(&blocks["elements"]) + "\n",
            _ => said(&blocks["elements"]),
        },
        _ => String::new(),
    };
    let signs = [
        ("bold", '*'),
        ("italic", '_'),
        ("strike", '~'),
        ("code", '`'),
    ];
    let signs = signs
        .iter()
        .filter(|(name, _)| blocks["style"][name] == true);
    signs.fold(words, |words, (_, sign)| format!("{sign}{words}{sign}"))
}

/// The addresses in a text of Slack.
fn links(text: &str) -> impl Iterator<Item = &str> {
    let parts = text.split('<').skip(1);
    let parts = parts.filter_map(|part| part.split(['|', '>']).next());
    parts.filter(|url| url.starts_with("http"))
}

/// The message that a link points at, as Slack shows it under the link.
fn quoted(world: &World, url: &str) -> Option<Value> {
    let (_, path) = url.split_once("/archives/")?;
    let (channel, at) = path.split_once("/p")?;
    let at: u64 = at.split('?').next()?.parse().ok()?;
    let place = world.channels.get(channel)?;
    let message = place.messages.get(&at)?;
    let author = message["user"].as_str()?;
    Some(json!({
        "is_msg_unfurl": true, "is_share": true, "color": "D0D0D0", "from_url": url,
        "channel_id": channel, "ts": message["ts"], "author_id": author,
        "author_name": world.users.get(author)?["name"], "text": message["text"],
        "footer": format!("Posted in #{}", place.info["name"].as_str().unwrap_or_default()),
    }))
}

/// What Slack shows under a message about a page that it links to.
fn unfurl(base: &str, url: &str) -> Option<Value> {
    let host = url.split('/').nth(2)?;
    if [".png", ".jpg", ".gif"]
        .iter()
        .any(|end| url.ends_with(end))
    {
        return Some(json!({
            "from_url": url, "original_url": url, "fallback": "[no preview available]",
            "image_url": format!("{base}/public/scene/{}", url.rsplit('/').next()?),
            "image_width": 480, "image_height": 270, "image_bytes": 48_213,
        }));
    }
    let page = url
        .split('/')
        .skip(3)
        .last()
        .filter(|page| !page.is_empty())?;
    let title = page.replace('-', " ");
    (host == "example.com").then(|| {
        json!({
            "from_url": url, "original_url": url, "title_link": url, "fallback": title,
            "service_name": "Example Blog", "service_icon": format!("{base}/public/scene/icon.png"),
            "title": title, "text": "A page that Slack looked at, and what it says about itself.",
            "thumb_url": format!("{base}/public/scene/blog.png"), "thumb_width": 480, "thumb_height": 270,
        })
    })
}

fn push(list: &mut Value, item: Value) {
    if let Some(list) = list.as_array_mut() {
        list.push(item);
    }
}

/// Slack's lookup service for people and channels, which its own code calls Flannel.
/// The groups of people that a message can mention.
pub fn usergroups() -> Vec<Value> {
    let group = |id: &str, handle: &str, name: &str, about: &str, users: &[&str]| {
        json!({
            "id": id, "team_id": "T0MOCK0001", "is_usergroup": true, "is_subteam": true,
            "handle": handle, "name": name, "description": about, "users": users,
            "user_count": users.len(), "date_create": 1_700_000_000, "date_update": 1_700_000_000,
            "date_delete": 0, "is_external": false, "auto_type": null, "created_by": "UADA",
            "updated_by": "UADA", "deleted_by": null, "enterprise_subteam_id": "",
            "is_visible": true, "is_section": false, "is_idp_group": false, "channel_count": 1,
            "prefs": {"channels": ["C0007DESIGN"], "groups": []},
        })
    };
    let design = ["UCHIYO", "UMINA", "UZOE", "UROSA"];
    let about = "Ask us about posters, icons and colours";
    vec![
        group("S00DESIGN", "design", "Design team", about, &design),
        group(
            "S00ONCALL",
            "on-call",
            "On-call engineers",
            "",
            &["UADA", "UBRAM", "U0ME"],
        ),
    ]
}

async fn edge(
    Shared(state): Shared<State>,
    Path((_, what)): Path<(String, String)>,
    headers: HeaderMap,
    body: Bytes,
) -> Json<Value> {
    let text = String::from_utf8_lossy(&body).into_owned();
    let Some(org) = &state.org else {
        return lookup(&state, &what, &headers, &text);
    };
    // Slack's client always sends it. That Slack needs it is a guess.
    if !text.contains("\"enterprise_token\"") {
        return Json(json!({"ok": false, "error": "invalid_auth"}));
    }
    let Json(mut answer) = lookup(&state, &what, &headers, &org.read(&text));
    org.show(&mut answer);
    Json(answer)
}

fn lookup(state: &State, what: &str, headers: &HeaderMap, body: &str) -> Json<Value> {
    let refuse = |error: &str| Json(json!({"ok": false, "error": error}));
    let Ok(input) = serde_json::from_str::<Value>(body) else {
        return refuse("invalid_json");
    };
    if let Some(input) = input.as_object() {
        state.record().add(what, input);
    }
    let who = input["token"].as_str().and_then(|token| state.who(token));
    let user = who.map(|(user, _)| user).unwrap_or_default();
    let user = user.as_str();
    let world = state.lock();
    if cookie(headers) != Some(&format!("xoxd-mock-{user}")) || !world.users.contains_key(user) {
        return refuse("invalid_auth");
    }
    if let "huddles/list" | "huddles/info" = what {
        let channels = input["channel_ids"].as_array().map(Vec::as_slice);
        return Json(json!({"ok": true, "huddles": world.huddles(user, channels)}));
    }
    let wanted = || input["updated_ids"].as_object().into_iter().flatten();
    let query = input["query"].as_str().unwrap_or_default().to_lowercase();
    let most = input["count"].as_u64().unwrap_or(30) as usize;
    let holds = |value: &Value| {
        value
            .as_str()
            .is_some_and(|text| text.to_lowercase().contains(&query))
    };
    if let Some(answer) = world.connect_find(what, &input) {
        return Json(answer);
    }
    let found: Vec<Value> = match what {
        "users/info" => wanted()
            .filter_map(|(id, _)| world.person(id))
            .map(as_client)
            .collect(),
        "usergroups/info" => usergroups()
            .into_iter()
            .filter(|group| {
                let mut ids = input["ids"].as_array().into_iter().flatten();
                ids.any(|id| group["id"] == *id)
            })
            .collect(),
        "usergroups/search" => usergroups()
            .into_iter()
            .filter(|group| holds(&group["handle"]) || holds(&group["name"]))
            .collect(),
        "channels/info" => wanted()
            .filter(|(id, _)| {
                world.channels.get(*id).is_some_and(|channel| {
                    channel.info["is_private"] != true || channel.members.contains(user)
                })
            })
            .filter_map(|(id, _)| world.channel_info(user, id))
            .collect(),
        "users/list" => {
            let member = |id: &str| {
                let channels = input["channels"].as_array();
                channels.is_none_or(|channels| {
                    channels.iter().all(|channel| {
                        let channel = channel.as_str().and_then(|id| world.channels.get(id));
                        channel.is_some_and(|channel| channel.members.contains(id))
                    })
                })
            };
            let users = world.users.iter().filter(|(id, _)| member(id));
            let mut users: Vec<Value> = users.map(|(_, user)| as_client(user.clone())).collect();
            {
                // Small pages, so that a test workspace has more than one.
                let page = if input["channels"].is_array() { 20 } else { 12 };
                users.sort_by_key(|user| {
                    let shown = user["profile"]["display_name"].as_str();
                    let shown = shown.filter(|name| !name.is_empty());
                    shown.or(user["real_name"].as_str()).map(str::to_lowercase)
                });
                let from = input["marker"].as_str().and_then(|at| at.parse().ok());
                let from: usize = from.unwrap_or(0);
                let known = users.len();
                let crowd = match input["channels"].as_array() {
                    Some(channels) => {
                        let crowd = |id: &Value| Some(world.channels.get(id.as_str()?)?.crowd);
                        channels.iter().filter_map(crowd).min().unwrap_or(0)
                    }
                    None => world.crowd.len(),
                };
                let next = Some(from + page).filter(|next| *next < known + crowd);
                let mut found: Vec<Value> = users.into_iter().skip(from).take(page).collect();
                let more = page - found.len();
                let from = from.saturating_sub(known);
                found.extend(world.crowd.page(from, more.min(crowd.saturating_sub(from))));
                let page = found;
                let next = next.map(|next| next.to_string()).unwrap_or_default();
                return Json(json!({"ok": true, "results": page, "next_marker": next}));
            }
        }
        "users/search" => world
            .users
            .values()
            .filter(|user| {
                holds(&user["name"])
                    || holds(&user["real_name"])
                    || holds(&user["profile"]["display_name"])
            })
            .cloned()
            .chain(world.crowd.named(&query).take(most))
            .collect(),
        "channels/search" => world
            .channels
            .iter()
            .filter(|(_, channel)| {
                channel.info["is_channel"] == true
                    && channel.info["is_list"] != true
                    && holds(&channel.info["name"])
                    && (channel.info["is_private"] != true || channel.members.contains(user))
            })
            .filter_map(|(id, _)| world.channel_info(user, id))
            .take(most)
            .collect(),
        // Nobody may call everyone in #random.
        "permissions/info" => {
            let admin = world.users[user]["is_admin"] == true;
            let channel = input["channel_id"].as_str();
            let channel = channel.and_then(|id| world.channels.get(id));
            let limited = channel.is_none_or(|channel| channel.info["name"] == "random");
            let wanted = input["permissions"].as_array().into_iter().flatten();
            let allowed: Vec<_> = wanted
                .filter(|id| !limited || *id != "CAN_AT_CHANNEL")
                .filter(|id| {
                    admin
                        || !["LOCK_THREADS", "REVIEW_FLAGGED_CONTENT"]
                            .contains(&id.as_str().unwrap_or(""))
                })
                .collect();
            return Json(json!({"ok": true, "allowed": allowed}));
        }
        _ => return refuse("unknown_method"),
    };
    let failed: Vec<&String> = wanted()
        .map(|(id, _)| id)
        .filter(|id| !found.iter().any(|item| item["id"] == id.as_str()))
        .collect();
    let mut answer = json!({"ok": true, "results": found, "failed_ids": failed, "pending_ids": []});
    let results = answer["results"].as_array_mut().into_iter().flatten();
    let mut mine = Vec::new();
    // Slack says apart from the channels which ones the user is in, and leaves the addresses of
    // pictures out.
    for item in results.filter_map(Value::as_object_mut) {
        if item.remove("is_member") == Some(true.into()) {
            mine.push(item["id"].clone());
        }
        if let Some(profile) = item.get_mut("profile").and_then(Value::as_object_mut) {
            profile.retain(|name, _| !name.starts_with("image_"));
        }
    }
    if input["check_membership"] == true {
        answer["member_channels"] = mine.into();
    }
    Json(answer)
}

fn mimetype(name: &str) -> &'static str {
    match name.rsplit_once('.').map_or("", |(_, extension)| extension) {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        "mp4" => "video/mp4",
        "m4a" => "audio/mp4",
        "vtt" => "text/vtt",
        "txt" | "md" | "rs" | "ts" | "log" => "text/plain",
        _ => "application/octet-stream",
    }
}

fn threads(world: &World, me: &str) -> Vec<Value> {
    let mut out: Vec<Value> = world
        .subscriptions
        .iter()
        .filter(|((user, _, _), _)| user == me)
        .filter_map(|((_, channel, root), subscription)| {
            let messages = &world.channels.get(channel)?.messages;
            let mut first = world.personal(me, channel, messages.get(root)?);
            first["channel"] = json!(channel);
            let name = ts(*root);
            let replies: Vec<(&u64, &Value)> = messages
                .range(root + 1..)
                .filter(|(_, message)| message["thread_ts"] == name.as_str())
                .collect();
            let unread: Vec<_> = replies
                .iter()
                .filter(|(at, message)| **at > subscription.last_read && message["user"] != me)
                .map(|(_, message)| message)
                .collect();
            let latest: Vec<_> = replies
                .iter()
                .rev()
                .take(3)
                .rev()
                .map(|(_, message)| message)
                .collect();
            Some(json!({"root_msg": first, "unread_replies": unread, "latest_replies": latest}))
        })
        .collect();
    out.sort_by_key(|thread| {
        std::cmp::Reverse(
            thread["root_msg"]["latest_reply"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
        )
    });
    out
}

/// Whether a message passes a filter of a search, such as `has:link`.
fn fits(message: &Value, at: u64, name: &str, value: &str) -> bool {
    let some = |key: &str| message[key].as_array().is_some_and(|list| !list.is_empty());
    let day = || {
        let mut parts = value
            .split('-')
            .map(|part| part.parse::<i64>().unwrap_or(0));
        let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
        // Days since 1970, with March as the first month.
        let (year, month) = if month > 2 {
            (year, month - 3)
        } else {
            (year - 1, month + 9)
        };
        let days = year * 365 + year / 4 - year / 100 + year / 400;
        Some(days + (month * 153 + 2) / 5 + day - 1 - 719_468)
    };
    let sent = (at / 86_400_000_000) as i64;
    match (name, value) {
        ("has", "link") => message["text"]
            .as_str()
            .is_some_and(|text| text.contains("http")),
        ("has", "file") => some("files"),
        ("has", "reaction") => some("reactions"),
        ("has", "pin") => some("pinned_to"),
        ("has", value) if value.len() > 2 && value.starts_with(':') => {
            let name = value.trim_matches(':');
            let list = message["reactions"].as_array().into_iter().flatten();
            list.into_iter().any(|one| one["name"] == name)
        }
        ("is", "thread") => !message["thread_ts"].is_null(),
        ("on", _) => day().is_some_and(|day| sent == day),
        ("after", _) => day().is_some_and(|day| sent > day),
        ("before", _) => day().is_some_and(|day| sent < day),
        _ => false,
    }
}

/// Whether a file is of a kind, in the words that a search has for them.
fn is_kind(file: &Value, kind: &str) -> bool {
    let type_of = file["filetype"].as_str().unwrap_or_default();
    let mime = file["mimetype"].as_str().unwrap_or_default();
    match kind {
        "all" => true,
        "lists" | "list" => type_of == "list",
        "canvases" | "canvas" | "spaces" | "quip" => matches!(type_of, "quip" | "canvas"),
        "images" => mime.starts_with("image/"),
        "videos" => mime.starts_with("video/"),
        "audio" => mime.starts_with("audio/"),
        "pdfs" => type_of == "pdf",
        "emails" => type_of == "email",
        "spreadsheets" => matches!(type_of, "csv" | "xls" | "xlsx" | "gsheet"),
        "presentations" => matches!(type_of, "ppt" | "pptx" | "key" | "gpres"),
        "documents" => matches!(
            type_of,
            "doc" | "docx" | "text" | "markdown" | "gdoc" | "rtf"
        ),
        "snippets" => file["mode"] == "snippet",
        _ => false,
    }
}

/// Finds files by their title, with the filters `type:`, `from:` and `in:`.
/// One page of what a search found, and the facts about the pages.
fn page_of(
    module: &str,
    params: &Params,
    found: impl ExactSizeIterator<Item = Value>,
    most: usize,
) -> Value {
    let number = |name: &str| params.get(name).and_then(|text| text.parse().ok());
    let count = number("count").unwrap_or(20).clamp(1, most);
    let page = number("page").unwrap_or(1).max(1);
    let total = found.len();
    let items: Vec<_> = found
        .into_iter()
        .skip((page - 1) * count)
        .take(count)
        .collect();
    json!({
        "module": module,
        "items": items,
        "pagination": {"total_count": total, "page": page, "per_page": count, "page_count": total.div_ceil(count)},
    })
}

/// Where a user lives. Some keep it to themselves.
fn home_town(user: &Value) -> String {
    let towns = ["", "Amsterdam", "Lisbon", "Nairobi", "Osaka", "Porto"];
    let id = user["id"].as_str().unwrap_or_default();
    let sum: usize = id.bytes().map(usize::from).sum();
    towns[sum % towns.len()].to_owned()
}

fn search_people(world: &World, query: &str, params: &Params) -> Value {
    let query = query.to_lowercase();
    let list = |name: &str| -> Vec<String> {
        let list = params.get(name).map_or("", String::as_str).split(',');
        list.filter(|one| !one.is_empty())
            .map(str::to_lowercase)
            .collect()
    };
    let (titles, towns) = (list("profile_title"), list("profile_location"));
    let (kinds, teams) = (list("account_type"), list("external_shared_team_ids"));
    let days = list("profile_celebration");
    let word = |value: &Value| value.as_str().unwrap_or_default().to_lowercase();
    let fits = |all: &[String], own: &str| all.is_empty() || all.iter().any(|one| own == one);
    let kind = |user: &Value| {
        let kinds = [
            ("deleted", "6"),
            ("is_ultra_restricted", "5"),
            ("is_restricted", "4"),
            ("is_owner", "1"),
            ("is_admin", "2"),
        ];
        let known = kinds.iter().find(|(flag, _)| user[*flag] == true);
        known.map_or("3", |(_, kind)| kind)
    };
    let mut found: Vec<&Value> = world
        .users
        .values()
        .filter(|user| {
            let profile = &user["profile"];
            let names = [
                &user["name"],
                &user["real_name"],
                &profile["display_name"],
                &profile["title"],
            ];
            names.into_iter().any(|name| word(name).contains(&query))
                && fits(&titles, &word(&profile["title"]))
                && fits(&towns, &home_town(user).to_lowercase())
                && fits(&kinds, kind(user))
                && fits(&teams, &word(&user["team_id"]))
                && (days.is_empty() || profile["start_date"].is_string())
        })
        .filter(|user| user["deleted"] != true || !kinds.is_empty())
        .collect();
    let shown = |user: &Value| {
        let name = word(&user["profile"]["display_name"]);
        if name.is_empty() {
            word(&user["real_name"])
        } else {
            name
        }
    };
    found.sort_by_key(|user| {
        // Slack recommends people whom the user knows. Here those are the ones online.
        let known = world
            .active
            .contains(user["id"].as_str().unwrap_or_default());
        let best = params.get("sort").is_some_and(|sort| sort != "name");
        (best && !known, shown(user))
    });
    if params.get("sort_dir").is_some_and(|dir| dir == "desc")
        && params.get("sort").is_some_and(|sort| sort == "name")
    {
        found.reverse();
    }
    let count = |of: &dyn Fn(&Value) -> String| {
        let mut all = std::collections::BTreeMap::new();
        for user in world.users.values() {
            *all.entry(of(user)).or_insert(0) += 1;
        }
        all.remove("");
        let mut all: Vec<_> = all.into_iter().collect();
        all.sort_by_key(|(_, count)| std::cmp::Reverse(*count));
        let all = all.into_iter().take(10);
        all.map(|(value, count)| json!({"value": value, "facet_count": count, "checked": false}))
            .collect::<Vec<_>>()
    };
    let everyone = [&titles, &towns, &kinds, &teams]
        .iter()
        .all(|list| list.is_empty());
    let titles = count(&|user| {
        let title = user["profile"]["title"].as_str();
        title.unwrap_or_default().to_owned()
    });
    let hints = json!({"title": titles, "location": count(&home_town)});
    let mut found: Vec<Value> = found.into_iter().cloned().collect();
    if everyone {
        found.extend(world.crowd.named(&query).take(600));
    }
    // Small pages, so that a test workspace has more than one.
    let mut page = page_of("people", params, found.into_iter(), 12);
    page["filter_suggestions"] = hints;
    page
}

fn search_channels(world: &World, me: &str, query: &str, params: &Params) -> Value {
    let query = query.to_lowercase();
    let text = |name: &str| params.get(name).map_or("", String::as_str);
    let kind = text("channel_type");
    let teams = text("external_shared_team_ids");
    let mut found: Vec<(&Value, usize, bool)> = world
        .channels
        .values()
        .filter(|channel| {
            let info = &channel.info;
            let flag = |name: &str| info[name] == true;
            let mine = channel.members.contains(me);
            let known = |name: &str| {
                let words = info[name]["value"].as_str().or(info[name].as_str());
                words.is_some_and(|words| words.to_lowercase().contains(&query))
            };
            let shared = info["connected_team_ids"].as_array().into_iter().flatten();
            let mut shared = shared.filter_map(Value::as_str);
            flag("is_channel")
                && !flag("is_list")
                && (mine || !flag("is_private"))
                && (known("name") || known("purpose"))
                && match kind {
                    "public" => !flag("is_private") && !flag("is_archived"),
                    "private" => flag("is_private") && !flag("is_archived"),
                    "archived" => flag("is_archived"),
                    "external_shared" => flag("is_ext_shared"),
                    _ => !flag("is_archived"),
                }
                && (teams.is_empty() || teams.split(',').any(|team| shared.any(|one| one == team)))
                && (text("exclude_my_channels") != "1" || !mine)
                && (text("search_only_my_channels") != "true" || mine)
        })
        .map(|channel| {
            let mine = channel.members.contains(me);
            (&channel.info, channel.members.len() + channel.crowd, mine)
        })
        .collect();
    found.sort_by_key(|(info, members, _)| {
        let name = info["name"].as_str().unwrap_or_default();
        let created = info["created"].as_u64().unwrap_or_default();
        let number = match text("sort") {
            "name" => 0,
            "created" => created,
            "relevant" => u64::from(name.starts_with(&query)),
            _ => *members as u64,
        };
        let up = text("sort_dir") == "asc" || number == 0;
        (if up { number } else { u64::MAX - number }, name)
    });
    if text("sort") == "name" && text("sort_dir") == "desc" {
        found.reverse();
    }
    let found = found.into_iter().map(|(info, members, mine)| {
        let mut item = info.clone();
        item["member_count"] = json!(members);
        item["is_member"] = json!(mine);
        item
    });
    page_of("channels", params, found, 100)
}

fn search_files(world: &World, me: &str, query: &str, params: &Params) -> Value {
    let query = query.to_lowercase();
    let text = |name: &str| params.get(name).map_or("", String::as_str);
    let (mut kinds, mut from, mut inside, mut words) = (vec![], vec![], vec![], vec![]);
    for word in query.split_whitespace() {
        match word.split_once(':') {
            Some(("type", kind)) => kinds.push(kind),
            Some(("from" | "creator", name)) => from.push(name.trim_start_matches('@')),
            Some(("in", name)) => inside.push(name.trim_start_matches('#')),
            Some(_) => {}
            None => words.push(word),
        }
    }
    let mut files: Vec<&Value> = world.file_info.values().collect();
    files.retain(|file| {
        // The words of a recording are a file that nobody shared.
        if file["user"].is_null() {
            return false;
        }
        let title = file["title"].as_str().unwrap_or_default().to_lowercase();
        let user = file["user"].as_str().unwrap_or_default();
        let handle = world
            .users
            .get(user)
            .map_or(&Value::Null, |user| &user["name"]);
        let channels = file["channels"].as_array().into_iter().flatten();
        let mut names = channels
            .filter_map(|id| world.channels.get(id.as_str()?))
            .map(|channel| &channel.info["name"]);
        (kinds.is_empty() || kinds.iter().any(|kind| is_kind(file, kind)))
            && (from.is_empty()
                || from
                    .iter()
                    .any(|name| handle == name || *name == "me" && user == me))
            && (inside.is_empty() || names.any(|name| inside.iter().any(|one| name == one)))
            && (text("shared_with_you") != "1" || user != me)
            && words.iter().all(|word| title.contains(word))
    });
    files.sort_by_key(|file| (file["created"].as_u64(), file["id"].as_str()));
    if text("sort_dir") != "asc" {
        files.reverse();
    }
    let total = files.len();
    let page = text("page").parse().unwrap_or(1).max(1);
    let count = text("count").parse().unwrap_or(20);
    let items: Vec<_> = files
        .into_iter()
        .skip((page - 1) * count)
        .take(count)
        .collect();
    json!({
        "module": "files",
        "query": query,
        "items": items,
        "pagination": {
            "total_count": total,
            "page": page,
            "per_page": count,
            "page_count": total.div_ceil(count.max(1)),
        },
    })
}

/// Finds messages that hold every word. Understands `from:@name`, `with:@name`, `in:#name`,
/// `in:@name` and what [`fits`] knows. More than one of `from:` or `in:` means any of them.
fn search(world: &World, me: &str, query: &str, params: &Params) -> Value {
    let query = query.to_lowercase();
    let text = |name: &str| params.get(name).map_or("", String::as_str);
    let page = text("page").parse().unwrap_or(1).max(1);
    let count = text("count").parse().unwrap_or(20);
    let on = |name: &str| matches!(text(name), "1" | "true");
    let person = |name: &str| {
        let handle = name.trim_start_matches('@');
        let handle = if handle == "me" { "you" } else { handle };
        let mut users = world.users.iter();
        let found = users.find(|(id, user)| {
            user["name"] == handle || format!("<@{}>", id.to_lowercase()) == name
        });
        found.map_or("", |(id, _)| id.as_str())
    };
    let (mut words, mut filters) = (Vec::new(), Vec::new());
    let (mut from, mut inside, mut with) = (Vec::new(), Vec::new(), Vec::new());
    for word in query.split_whitespace() {
        match word.split_once(':') {
            Some(("from", name)) => from.push(person(name)),
            Some(("with", name)) => with.push(person(name)),
            Some(("in", name)) => inside.push(name),
            Some((name @ ("on" | "after" | "before" | "has" | "is" | "hasmy"), value)) => {
                filters.push((name, value));
            }
            _ => words.push(word),
        }
    }
    let mut hits: Vec<(u64, Value)> = Vec::new();
    for (id, channel) in &world.channels {
        let named = |name: &&str| match name.strip_prefix('@') {
            Some(handle) => {
                channel.info["is_im"] == true
                    && channel.members.iter().any(|user| {
                        user != me && world.users.get(user).is_some_and(|u| u["name"] == handle)
                    })
            }
            None => channel.info["name"] == name.trim_start_matches('#'),
        };
        let public = channel.info["is_private"] != true
            && channel.info["is_im"] != true
            && channel.info["is_mpim"] != true;
        let open = channel.members.contains(me) || public && !on("search_only_my_channels");
        if !open || !inside.is_empty() && !inside.iter().any(named) {
            continue;
        }
        for (at, message) in &channel.messages {
            let text = message["text"].as_str().unwrap_or_default().to_lowercase();
            let author = message["user"].as_str().unwrap_or_default();
            let bot = !message["bot_id"].is_null()
                || world
                    .users
                    .get(author)
                    .is_some_and(|user| user["is_bot"] == true);
            let there = |user: &&str| {
                author == *user
                    || text.contains(&format!("<@{}>", user.to_lowercase()))
                    || channel.info["is_im"] == true && channel.members.contains(*user)
            };
            let fits = filters.iter().all(|(name, value)| match (*name, *value) {
                ("is", "dm") => channel.info["is_im"] == true || channel.info["is_mpim"] == true,
                ("is", "saved") => world.saved_message(me, id, *at).is_some(),
                ("hasmy", value) => {
                    let list = message["reactions"].as_array().into_iter().flatten();
                    list.into_iter().any(|one| {
                        let mine = one["users"].as_array().into_iter().flatten();
                        one["name"] == value.trim_matches(':') && mine.into_iter().any(|u| u == me)
                    })
                }
                _ => fits(message, *at, name, value),
            });
            if fits
                && !(bot && on("search_exclude_bots"))
                && (from.is_empty() || from.contains(&author))
                && with.iter().all(there)
                && message["subtype"].is_null()
                && words
                    .iter()
                    .all(|word| text.contains(word.trim_matches('"')))
            {
                // Slack says how many replied, and not who.
                let mut message = message.clone();
                if let Some(message) = message.as_object_mut() {
                    message.remove("reply_users");
                    message.remove("reply_users_count");
                    if message.get("thread_ts") == message.get("ts") {
                        message.remove("thread_ts");
                    }
                    // Slack's search names the author by handle in every result.
                    if message.get("username").is_none()
                        && let Some(user) = world.users.get(author)
                    {
                        message.insert("username".into(), user["name"].clone());
                    }
                }
                let hit = json!({
                    "iid": format!("{id}-{at}"),
                    "channel": channel.info,
                    "messages": [message],
                });
                hits.push((*at, hit));
            }
        }
    }
    hits.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    if text("sort_dir") == "asc" {
        hits.reverse();
    }
    let total = hits.len();
    let items = hits.into_iter().skip((page - 1) * count).take(count);
    let items: Vec<_> = items.map(|(_, hit)| hit).collect();
    json!({
        "module": "messages",
        "query": query,
        "items": items,
        "pagination": {
            "total_count": total,
            "page": page,
            "per_page": count,
            "page_count": total.div_ceil(count.max(1)),
        },
    })
}

/// The other side of a conversation answers, so that a direct message is not a dead end.
async fn answer(state: State, channel: String, me: String, message: Value) {
    let text = message["text"].as_str().unwrap_or_default().to_owned();
    let other = {
        let world = state.lock();
        let Some(info) = world.channels.get(&channel) else {
            return;
        };
        if info.info["is_im"] == true {
            info.members
                .iter()
                .find(|user| **user != me && !user.starts_with("USLACK"))
                .cloned()
        } else {
            info.members
                .iter()
                .find(|user| text.contains(&format!("<@{user}>")))
                .cloned()
        }
    };
    let Some(other) = other else { return };
    // Two clients can be signed in to one mock. A person answers for themselves.
    if state.lock().active.contains(&format!("client:{other}")) {
        return;
    }
    let thread = message["thread_ts"].as_str().map(str::to_owned);
    sleep(Duration::from_millis(700)).await;
    state.change(|world| world.typing(&channel, &other, thread.as_deref()));
    sleep(Duration::from_millis(1800)).await;
    let replies = [
        "got it, thanks!",
        "haha, yes",
        "Let me check and get back to you.",
        "I was about to write the same thing :eyes:",
        "sounds good to me :+1:",
    ];
    let text = replies[(art::hash(&text) % replies.len() as u64) as usize];
    let mut reply = json!({"user": other, "text": text});
    if let Some(thread) = thread {
        reply["thread_ts"] = json!(thread);
    }
    state.change(|world| world.post(&channel, reply)).ok();
}

/// Slack needs a moment for a new file. Its client shares the file when it hears this.
async fn make_file(state: State, id: String, me: String) {
    sleep(Duration::from_millis(200)).await;
    state.change(|world| {
        world.making.remove(&id);
        world.emit(
            Audience::User(me.clone()),
            json!({"type": "file_created", "file_id": id, "file": {"id": id}, "user_id": me}),
        );
    });
}

/// Posts a scheduled message when its time comes, if it still waits for that time.
async fn send_later(state: State, key: (String, String), due: i64) {
    let left = due.saturating_mul(1_000_000) as u64;
    sleep(Duration::from_micros(left.saturating_sub(now()))).await;
    let sent = state.change(|world| {
        let waits = |draft: &Value| draft["date_scheduled"] == due;
        if !world.drafts.get(&key).is_some_and(waits) {
            return Err("draft_not_found");
        }
        let draft = world.drafts.remove(&key).ok_or("draft_not_found")?;
        let to = &draft["destinations"][0];
        let mut message = json!({"user": key.0, "text": "", "blocks": draft["blocks"]});
        if draft["attachments"][0].is_object() {
            message["attachments"] = draft["attachments"].clone();
        }
        let files = draft["file_ids"].as_array().into_iter().flatten();
        let files = files.filter_map(|id| world.file_info.get(id.as_str()?).cloned());
        let files: Vec<Value> = files.collect();
        if !files.is_empty() {
            message["files"] = files.into();
        }
        if to["thread_ts"].is_string() {
            message["thread_ts"] = to["thread_ts"].clone();
        }
        world.outbox.push(Broadcast {
            audience: Audience::User(key.0.clone()),
            event: json!({"type": "draft_send", "draft_id": key.1}),
        });
        world.post(to["channel_id"].as_str().unwrap_or_default(), message)
    });
    sent.ok();
}

/// A person who can do something in a channel where someone else has written.
fn speaker(world: &World, rng: &mut Rng) -> (String, String) {
    let open: Vec<&String> = world
        .channels
        .iter()
        .filter(|(id, channel)| {
            id.starts_with('C')
                && !channel.messages.is_empty()
                && channel.members.iter().any(|user| *user != world.me)
        })
        .map(|(id, _)| id)
        .collect();
    // The first channel is where someone who just opened the app looks.
    let channel = if rng.chance(40) {
        open[0]
    } else {
        *rng.pick(&open)
    };
    let people: Vec<&String> = world.channels[channel]
        .members
        .iter()
        .filter(|user| **user != world.me)
        .collect();
    (channel.clone(), (*rng.pick(&people)).clone())
}

/// One of the newest messages of a channel.
fn recent(world: &World, rng: &mut Rng, channel: &str) -> Option<u64> {
    let newest = world.channels.get(channel)?.messages.keys().rev().take(6);
    let newest: Vec<u64> = newest.copied().collect();
    (!newest.is_empty()).then(|| *rng.pick(&newest))
}

const FACES: [&str; 5] = ["+1", "heart", "tada", "eyes", "blob-yay"];

/// Other people talk, type and react.
pub async fn chatter(state: State, seed: u64) {
    let mut rng = Rng(seed ^ now());
    loop {
        sleep(Duration::from_millis(3_000 + rng.draw() % 6_000)).await;
        let (channel, author) = speaker(&state.lock(), &mut rng);
        if rng.chance(30) {
            let name = *rng.pick(&FACES);
            state.change(|world| {
                if let Some(at) = recent(world, &mut rng, &channel) {
                    // The person may have reacted already.
                    world.react(&channel, at, &author, name, true).ok();
                }
            });
            continue;
        }
        state.change(|world| world.typing(&channel, &author, None));
        sleep(Duration::from_millis(1_200 + rng.draw() % 1_500)).await;
        let text = *rng.pick(CHATTER);
        state
            .change(|world| world.post(&channel, json!({"user": author, "text": text})))
            .ok();
    }
}

/// Everything that people do in channels, this many times a second. An hour of a busy workspace
/// passes in a minute that way.
pub async fn rush(state: State, seed: u64, rate: u32) {
    let mut rng = Rng(seed);
    let mut beat = tokio::time::interval(Duration::from_secs(1) / rate.max(1));
    loop {
        beat.tick().await;
        let text = *rng.pick(CHATTER);
        let name = *rng.pick(&FACES);
        state.change(|world| {
            let (channel, user) = speaker(world, &mut rng);
            let Some(at) = recent(world, &mut rng, &channel) else {
                return;
            };
            let message = json!({"user": user, "text": text});
            match rng.below(100) {
                0..20 => world.typing(&channel, &user, None),
                20..40 => {
                    world.react(&channel, at, &user, name, true).ok();
                }
                40..45 => {
                    world.react(&channel, at, &user, name, false).ok();
                }
                45..55 => {
                    let author = world.channels[&channel].messages[&at]["user"].clone();
                    let text = format!("{text} {text}");
                    let author = author.as_str().unwrap_or_default();
                    world.edit(&channel, at, author, &text, None).ok();
                }
                // One of several always stays, so there is something to talk about.
                55..58 if world.channels[&channel].messages.len() > 6 => {
                    world.delete(&channel, at, None).ok();
                }
                58..65 => {
                    let root = &world.channels[&channel].messages[&at];
                    let root = root["thread_ts"]
                        .as_str()
                        .map_or_else(|| ts(at), str::to_owned);
                    let reply = json!({"user": user, "text": text, "thread_ts": root});
                    world.post(&channel, reply).ok();
                }
                _ => {
                    world.post(&channel, message).ok();
                }
            }
        });
    }
}

async fn socket(
    Shared(state): Shared<State>,
    Query(params): Query<Params>,
    headers: HeaderMap,
    upgrade: WebSocketUpgrade,
) -> Response {
    let who = params.get("token").and_then(|token| state.who(token));
    let user = who.map(|(user, _)| user).unwrap_or_default();
    if cookie(&headers) != Some(&format!("xoxd-mock-{user}")) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let kept = params
        .iter()
        .map(|(name, value)| (name.clone(), json!(value)));
    state
        .record()
        .add("socket", &kept.collect::<serde_json::Map<_, _>>());
    upgrade.on_upgrade(move |socket| connected(state, user, socket))
}

async fn connected(state: State, user: String, socket: WebSocket) {
    let (mut sink, mut stream) = socket.split();
    let mut events = state.events.subscribe();
    let mut kick = state.kick.subscribe();
    kick.mark_unchanged();
    let mut presence: BTreeSet<String> = BTreeSet::new();
    // The people and lists whose changes this client asked for.
    let mut watched: BTreeSet<String> = BTreeSet::from([user.clone()]);
    let org = state.org.clone();
    let text = |mut value: Value| {
        if let Some(org) = &org {
            org.show(&mut value);
        }
        Frame::text(value.to_string())
    };
    if sink.send(text(json!({"type": "hello"}))).await.is_err() {
        return;
    }
    state.change(|world| {
        world.active.insert(format!("client:{user}"));
        world.set_presence(&user, true);
    });
    loop {
        tokio::select! {
            event = events.recv() => {
                let Ok(Broadcast { audience, event }) = event else { break };
                if event["type"] == "presence_change" && !event["user"].as_str().is_some_and(|user| presence.contains(user)) {
                    continue;
                }
                let about = match event["type"].as_str().unwrap_or_default() {
                    "user_change" => event["user"]["id"].as_str(),
                    kind if kind.starts_with("list_") => event["list_id"].as_str(),
                    _ => None,
                };
                if about.is_some_and(|id| !watched.contains(id)) {
                    continue;
                }
                let mine = match &audience {
                    Audience::Everyone => true,
                    Audience::User(target) => *target == user,
                    // The sender's own typing is not sent back.
                    Audience::Channel(_) if event["type"] == "user_typing" && event["user"] == user.as_str() => false,
                    Audience::Channel(channel) => state.lock().channels.get(channel).is_some_and(|channel| channel.members.contains(&user)),
                };
                if mine && sink.send(text(event)).await.is_err() {
                    break;
                }
            }
            frame = stream.next() => {
                let Some(Ok(frame)) = frame else { break };
                let Frame::Text(frame) = frame else { continue };
                let frame = match &org {
                    Some(org) => serde_json::from_str::<Value>(&org.read(&frame)),
                    None => serde_json::from_str::<Value>(&frame),
                };
                let Ok(frame) = frame else { continue };
                let kind = frame["type"].as_str().unwrap_or_default();
                if let (Some(fields), true) = (frame.as_object(), kind != "ping") {
                    state.record().add(&format!("socket {kind}"), fields);
                }
                match frame["type"].as_str().unwrap_or_default() {
                    "ping" => {
                        if sink.send(text(json!({"type": "pong", "reply_to": frame["id"]}))).await.is_err() {
                            break;
                        }
                    }
                    "subscription_update" if frame["subtype"] == "user_change_subscribe_request" => {
                        let ids = frame["ids"].as_array().into_iter().flatten();
                        watched.extend(ids.filter_map(|id| id.as_str().map(str::to_owned)));
                    }
                    "subscription_update" if frame["subtype"] == "user_change_unsubscribe_request" => {
                        for id in frame["ids"].as_array().into_iter().flatten().filter_map(|id| id.as_str()) {
                            watched.remove(id);
                        }
                    }
                    "temp_channel_sub" => {
                        watched.extend(frame["channel_id"].as_str().map(str::to_owned));
                    }
                    "user_typing" => {
                        let channel = frame["channel"].as_str().unwrap_or_default().to_owned();
                        let thread = frame["thread_ts"].as_str().map(str::to_owned);
                        state.change(|world| world.typing(&channel, &user, thread.as_deref()));
                    }
                    "presence_sub" => {
                        presence = frame["ids"].as_array().into_iter().flatten().filter_map(|id| id.as_str().map(str::to_owned)).collect();
                        let active: Vec<String> = presence.intersection(&state.lock().active).cloned().collect();
                        let known = json!({"type": "presence_change", "presence": "active", "users": active});
                        if sink.send(text(known)).await.is_err() {
                            break;
                        }
                    }
                    _ => {}
                }
            }
            _ = kick.changed() => {
                sink.send(text(json!({"type": "goodbye"}))).await.ok();
                break;
            }
        }
    }
    state.change(|world| {
        world.active.remove(&format!("client:{user}"));
        world.set_presence(&user, false);
    });
}

async fn upload(
    Shared(state): Shared<State>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> StatusCode {
    let Some(boundary) = boundary(&headers) else {
        return StatusCode::BAD_REQUEST;
    };
    let Some((field, _, content)) = fields(&body, boundary).into_iter().next() else {
        return StatusCode::BAD_REQUEST;
    };
    let seen = serde_json::Map::from_iter([(field, json!(content.len()))]);
    state.record().add("upload", &seen);
    let mut world = state.lock();
    if !world.uploads.contains_key(&id) {
        return StatusCode::NOT_FOUND;
    }
    world.files.insert(id, Content::Bytes(content.to_vec()));
    StatusCode::OK
}

async fn file(
    Shared(state): Shared<State>,
    Path((id, name)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    // Slack answers a request without credentials with its sign-in page.
    if cookie(&headers).is_none() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let canvas = state.lock().canvases.get(&id).map(Canvas::html);
    if let Some(html) = canvas {
        let mut html = Value::String(html);
        if let Some(org) = &state.org {
            org.show(&mut html);
        }
        return Html(html.as_str().unwrap_or_default().to_owned()).into_response();
    }
    let content = state.lock().files.get(&id).cloned();
    let bytes = match content {
        Some(Content::Bytes(bytes)) => bytes.into(),
        Some(Content::Scene {
            seed,
            width,
            height,
        }) => {
            let name = format!("{seed} {width}x{height}");
            art::aside(name, move || art::scene(&seed, width, height)).await
        }
        None => return StatusCode::NOT_FOUND.into_response(),
    };
    let kind = [(header::CONTENT_TYPE, mimetype(&name))];
    let total = bytes.len();
    let Some((from, to)) = part(&headers, total) else {
        let length = [(header::CONTENT_LENGTH, total)];
        return (kind, length, body(&state, bytes)).into_response();
    };
    if from >= total {
        return StatusCode::RANGE_NOT_SATISFIABLE.into_response();
    }
    let range = [(header::CONTENT_RANGE, format!("bytes {from}-{to}/{total}"))];
    let bytes = bytes.slice(from..=to);
    let length = [(header::CONTENT_LENGTH, bytes.len())];
    let body = body(&state, bytes);
    (StatusCode::PARTIAL_CONTENT, kind, range, length, body).into_response()
}

/// A file that goes out as slowly as `trickle` says.
fn body(state: &State, bytes: Bytes) -> Body {
    const STEPS: usize = 20;
    let rate = state.trickle.load(Ordering::Relaxed) as usize;
    if rate == 0 {
        return bytes.into();
    }
    let step = (rate / STEPS).max(1);
    Body::from_stream(futures_util::stream::unfold(
        bytes,
        move |mut rest| async move {
            if rest.is_empty() {
                return None;
            }
            sleep(Duration::from_secs(1) / STEPS as u32).await;
            let part = rest.split_to(step.min(rest.len()));
            Some((Ok::<_, std::convert::Infallible>(part), rest))
        },
    ))
}

/// One film that a search for `words` finds.
fn gif(base: &str, words: &str, at: usize) -> Value {
    let words = if words.is_empty() { "popular" } else { words };
    let slug: String = words.chars().filter(char::is_ascii_alphanumeric).collect();
    let (wide, high) = [(220, 220), (220, 124), (165, 220), (220, 160)][at % 4];
    let form = |scale: u32| {
        let (wide, high) = (wide * scale, high * scale);
        json!({
            "url": format!("{base}/public/gif/{slug}-{at}-{wide}x{high}.gif"),
            "dims": [wide, high],
            "size": wide * high * 5,
        })
    };
    json!({
        "id": format!("{slug}{at}"),
        "content_description": format!("{words} {}", at + 1),
        "media_formats": {
            "tinygif": form(1), "tinygifpreview": form(1), "gif": form(2), "gifpreview": form(2),
        },
    })
}

/// The first and last byte that a request asks for, where it asks for a part.
fn part(headers: &HeaderMap, total: usize) -> Option<(usize, usize)> {
    let range = headers.get(header::RANGE)?.to_str().ok()?;
    let (from, to) = range.strip_prefix("bytes=")?.split_once('-')?;
    let last = total.saturating_sub(1);
    Some((from.parse().ok()?, to.parse().unwrap_or(last).min(last)))
}

async fn public(Path((kind, name)): Path<(String, String)>) -> Response {
    let mimetype = mimetype(&name);
    let bytes = art::aside(format!("{kind}/{name}"), move || drawn(&kind, &name)).await;
    if bytes.is_empty() {
        return StatusCode::NOT_FOUND.into_response();
    }
    ([(header::CONTENT_TYPE, mimetype)], bytes).into_response()
}

fn drawn(kind: &str, name: &str) -> Vec<u8> {
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    // `cat-3-220x140` has that size.
    let sides = stem.rsplit_once('-').and_then(|(_, size)| {
        let (wide, high) = size.split_once('x')?;
        Some([wide.parse::<u16>().ok()?, high.parse::<u16>().ok()?])
    });
    let sides = sides.map(|sides| sides.map(|side| side.clamp(1, 1024)));
    match kind {
        "avatar" => art::avatar(stem),
        // The emoji of the crowd are as large as people make them.
        "emoji" if name.ends_with(".gif") && stem.contains('-') => art::spinner(128, 24),
        // Slack gives some emoji that move an address that does not say so.
        "emoji" if name.starts_with("moving-") => art::spinner(64, 16),
        "emoji" if name.ends_with(".gif") => art::spinner(64, 16),
        "emoji" => art::emoji(stem),
        "gif" => art::jump(stem, sides.unwrap_or([220, 140]), 12),
        "film" => art::jump(stem, sides.unwrap_or([480, 480]), 60),
        "scene" if name.ends_with(".gif") => art::spinner(64, 16),
        "scene" => {
            let [wide, high] = sides.unwrap_or([320, 200]);
            art::scene(stem, wide.into(), high.into())
        }
        "gradient" => art::gradient(stem, 320, 200),
        _ => Vec::new(),
    }
}

/// Makes things happen, for tests and for agents that need a certain state.
async fn log(Shared(state): Shared<State>, Json(batch): Json<Value>) -> StatusCode {
    let mut log = state.log.lock().unwrap_or_else(|p| p.into_inner());
    log.push(batch);
    StatusCode::NO_CONTENT
}

async fn device() -> Json<Value> {
    Json(json!({"traces": true}))
}

async fn traces(Shared(state): Shared<State>, batch: Bytes) -> StatusCode {
    let mut traces = state.traces.lock().unwrap_or_else(|p| p.into_inner());
    traces.push(batch);
    StatusCode::NO_CONTENT
}

/// Takes a bug report, as Ruck's own server does. Keeps the key of the device with it.
async fn report(
    Shared(state): Shared<State>,
    headers: HeaderMap,
    Json(mut report): Json<Value>,
) -> Response {
    let Some(id) = report["id"].as_str().filter(|_| report["v"] == 1) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    let (id, answer) = (id.to_owned(), json!({"id": id}));
    let key = headers.get("Taut-Key").and_then(|key| key.to_str().ok());
    report["key"] = key.into();
    let mut reports = state.reports.lock().unwrap_or_else(|p| p.into_inner());
    reports.entry(id).or_default().0 = report;
    (StatusCode::ACCEPTED, Json(answer)).into_response()
}

async fn screenshot(
    Shared(state): Shared<State>,
    Path(id): Path<String>,
    body: Bytes,
) -> StatusCode {
    let mut reports = state.reports.lock().unwrap_or_else(|p| p.into_inner());
    reports.entry(id).or_default().1 = body.to_vec();
    StatusCode::NO_CONTENT
}

async fn control(
    Shared(state): Shared<State>,
    Path(action): Path<String>,
    body: Bytes,
) -> Response {
    let input: Value = if body.is_empty() {
        Value::Null
    } else {
        match serde_json::from_slice(&body) {
            Ok(input) => input,
            Err(error) => return (StatusCode::BAD_REQUEST, error.to_string()).into_response(),
        }
    };
    let text = |key: &str| input[key].as_str().unwrap_or_default().to_owned();
    // People write `general`, Slack writes an ID.
    let channel = {
        let world = state.lock();
        let wanted = text("channel");
        let found = world
            .channels
            .iter()
            .find(|(_, channel)| channel.info["name"] == wanted.as_str());
        found.map_or(wanted.clone(), |(id, _)| id.clone())
    };
    let answer: Answer = match action.as_str() {
        "say" => {
            let mut message = input.clone();
            if let Some(message) = message.as_object_mut() {
                message.remove("channel");
            }
            if message["user"].is_null() {
                message["user"] = json!("UADA");
            }
            state.change(|world| world.post(&channel, message))
        }
        "react" => {
            let at = micros(&text("ts")).unwrap_or(0);
            let add = input["remove"] != true;
            state
                .change(|world| world.react(&channel, at, &text("user"), &text("name"), add))
                .map(|()| json!({}))
        }
        "edit" => {
            let at = micros(&text("ts")).unwrap_or(0);
            state
                .change(|world| world.edit(&channel, at, &text("user"), &text("text"), None))
                .map(|()| json!({}))
        }
        "delete" => {
            let at = micros(&text("ts")).unwrap_or(0);
            state
                .change(|world| world.delete(&channel, at, None))
                .map(|()| json!({}))
        }
        "typing" => {
            let thread = input["thread_ts"].as_str();
            state.change(|world| world.typing(&channel, &text("user"), thread));
            Ok(json!({}))
        }
        "presence" => {
            state.change(|world| world.set_presence(&text("user"), input["active"] != false));
            Ok(json!({}))
        }
        // Somebody comes into a channel's huddle. A new one can belong to a `thread`.
        "huddle" if input["action"] == "join" => {
            let voice = match input["tone"].as_f64() {
                Some(hz) => ruck_huddle::Voice::Tone(hz as f32),
                None if input["silent"] == true => ruck_huddle::Voice::Silence,
                None => ruck_huddle::Voice::Mumble(150.0),
            };
            let user = text("user");
            let (thread, muted) = (input["thread"].as_str(), input["muted"] == true);
            let answer = state.join_as(&user, &channel, thread, voice, muted);
            answer.map(|()| json!({}))
        }
        // Two people wait in a huddle with somebody who has no account.
        "huddle" if input["action"] == "outside" => {
            let channel = state.open_outside();
            Ok(json!({"channel": channel}))
        }
        // Turns the camera or the shared screen of a guest on, or off with `"on": false`.
        "huddle" if input["action"] == "camera" || input["action"] == "share" => {
            let screen = input["action"] == "share";
            state.film(&text("user"), screen, input["on"] != false);
            Ok(json!({}))
        }
        // Ends a channel's huddle, or cuts the connection of one user in it.
        "huddle" => {
            let id = state.lock().huddle_in(&channel).map(str::to_owned);
            match (id, input["action"].as_str()) {
                (Some(id), Some("end")) => {
                    state.meetings.stop(&id, None, Some(410));
                    state.dismiss(&id, None);
                    Ok(json!({}))
                }
                (Some(id), Some("drop")) => {
                    state.meetings.stop(&id, input["user"].as_str(), None);
                    Ok(json!({}))
                }
                (Some(id), Some("hang")) => {
                    state.meetings.hang(&id);
                    Ok(json!({}))
                }
                (Some(id), Some("leave")) => {
                    state.dismiss(&id, input["user"].as_str());
                    Ok(json!({}))
                }
                // Asks the user to come.
                (Some(id), Some("invite")) => {
                    state.ask_in(&text("user"), &channel);
                    let _ = id;
                    Ok(json!({}))
                }
                (Some(id), Some("remove")) => {
                    state.meetings.stop(&id, input["user"].as_str(), Some(411));
                    Ok(json!({}))
                }
                _ => Err("no_huddle"),
            }
        }
        // Any socket event, as it is.
        "event" => {
            state.change(|world| {
                world.outbox.push(Broadcast {
                    audience: Audience::Everyone,
                    event: input.clone(),
                })
            });
            Ok(json!({}))
        }
        "fail" => {
            let fault = Fault {
                error: input["error"].as_str().unwrap_or("fatal_error").to_owned(),
                retry_after: input["retry_after"].as_u64(),
                times: input["times"].as_u64().unwrap_or(1),
            };
            state
                .faults
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(text("method"), fault);
            Ok(json!({}))
        }
        "latency" => {
            state
                .latency
                .store(input["ms"].as_u64().unwrap_or(0), Ordering::Relaxed);
            Ok(json!({}))
        }
        // How many bytes of a file go out in a second, so that a download takes its time.
        "trickle" => {
            state.trickle(input["rate"].as_u64().unwrap_or(0));
            Ok(json!({}))
        }
        // Breaks the network, or repairs it.
        "network" => {
            state.set_network(&input);
            Ok(json!({}))
        }
        "disconnect" => {
            state.kick.send_modify(|count| *count += 1);
            Ok(json!({}))
        }
        // What clients asked since the last call of this action.
        "requests" => Ok(json!({"requests": state.record().take()})),
        // How often each method was called, and the channels with their sizes.
        "state" => {
            let calls = state
                .calls
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            let world = state.lock();
            let channels: Vec<_> = world.channels.iter().map(|(id, channel)| json!({"id": id, "name": channel.info["name"], "members": channel.members.len(), "messages": channel.messages.len()})).collect();
            Ok(
                json!({"calls": calls, "channels": channels, "users": world.users.keys().collect::<Vec<_>>()}),
            )
        }
        _ => Err("unknown_action"),
    };
    match answer {
        Ok(value) => Json(value).into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error).into_response(),
    }
}

/// A setting as Slack sends it back: `true` and not `"true"`.
fn typed(value: &str) -> Value {
    match value {
        "true" => true.into(),
        "false" => false.into(),
        text => text.into(),
    }
}

/// Refuses a change of a draft that is older than the one that the server has. The client gives
/// its time in milliseconds.
fn newer_draft(world: &World, key: &(String, String), at: &str) -> Result<(), &'static str> {
    let draft = world.drafts.get(key).ok_or("draft_not_found")?;
    let known = draft["last_updated_ts"].as_str().unwrap_or_default();
    let known = crate::world::micros(known).unwrap_or(0) as f64 / 1000.0;
    match at.parse::<f64>() {
        Ok(at) if at >= known.floor() => Ok(()),
        Ok(_) => Err("draft_has_conflict"),
        Err(_) => Err("invalid_arguments"),
    }
}
