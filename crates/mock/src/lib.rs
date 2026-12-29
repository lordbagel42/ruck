//! A Slack workspace on this computer. It answers the same Web API methods and the same socket
//! events as Slack, so the client runs its real code against it and nobody has to sign in.
//!
//! The control endpoints under `/mock/` make things happen: see `AGENTS.md`.

mod activity;
mod apps;
pub mod art;
mod bound;
mod builder;
mod canvas;
mod channel_admin;
mod chime;
mod collections;
mod connect;
mod crowd;
mod documents;
mod enterprise;
mod huddles;
mod list_history;
mod lists;
mod org;
mod pages;
mod relay;
mod requests;
mod runs;
mod saved;
mod seed;
mod server;
mod sign_in;
mod weather;
mod workflows;
mod world;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

pub use enterprise::refused as refused_in_an_organization;
pub use seed::ME;

#[derive(Clone, Debug)]
pub struct Options {
    /// Zero picks a free port.
    pub port: u16,
    pub seed: u64,
    /// Messages in `#general`. Other channels get a share of it.
    pub messages: usize,
    /// Other people talk, type and react on their own.
    pub chatter: bool,
    /// How many things other people do in a second, to test long use. Zero turns it off.
    pub rush: u32,
    /// The newest message's time in Unix seconds. `None` means now.
    pub now: Option<u64>,
    /// 100,000 people, 30,000 channels, 15,000 emoji, and a channel where somebody writes this many
    /// times a second. `None` keeps the workspace small.
    pub large: Option<u32>,
    /// Another, smaller workspace, for a client that is in two of them.
    pub second: bool,
    /// The workspace belongs to an Enterprise organization.
    pub enterprise: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            port: 0,
            seed: 7,
            messages: 3_000,
            chatter: true,
            rush: 0,
            now: None,
            large: None,
            second: false,
            enterprise: false,
        }
    }
}

/// A running server. It stops when this is dropped.
pub struct Mock {
    address: SocketAddr,
    state: server::State,
    runtime: Option<tokio::runtime::Runtime>,
}

impl Mock {
    pub fn start(options: &Options) -> std::io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("ruck-mock")
            .enable_all()
            .build()?;
        let listener =
            runtime.block_on(tokio::net::TcpListener::bind(("127.0.0.1", options.port)))?;
        let address = listener.local_addr()?;
        let base = format!("http://{address}");
        let world = seed::world(
            &seed::Options {
                seed: options.seed,
                second: options.second,
                large: options.large.is_some(),
                messages: options.messages,
                now: options.now.map_or_else(world::now, |secs| secs * 1_000_000),
            },
            &base,
        );
        let org = options.enterprise.then(|| enterprise::Org::new(&world));
        let state = server::State::new(Arc::new(Mutex::new(world)), base, org);
        if options.chatter {
            runtime.spawn(server::chatter(state.clone(), options.seed));
            runtime.spawn(chime::company(state.clone()));
        }
        if options.rush > 0 {
            runtime.spawn(server::rush(state.clone(), options.seed, options.rush));
        }
        if let Some(rate) = options.large.filter(|rate| *rate > 0) {
            runtime.spawn(crowd::write(state.clone(), options.seed, rate));
        }
        runtime.spawn(server::serve(listener, state.clone()));
        Ok(Self {
            address,
            state,
            runtime: Some(runtime),
        })
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    /// Somebody writes in a channel. `message` holds any field that a message has.
    /// Returns the time of the message.
    pub fn say(&self, channel: &str, message: serde_json::Value) -> String {
        let message = self.state.change(|world| world.post(channel, message));
        let message = message.expect("the message arrives");
        message["ts"].as_str().unwrap_or_default().to_owned()
    }

    /// Somebody reacts to a message.
    pub fn react(&self, channel: &str, ts: &str, user: &str, name: &str) {
        let at = world::micros(ts).unwrap_or(0);
        let _ = self
            .state
            .change(|world| world.react(channel, at, user, name, true));
    }

    /// Breaks or repairs the network, with the fields of `/mock/network`.
    pub fn set_network(&self, input: &serde_json::Value) {
        self.state.set_network(input);
    }

    /// The time of the message with this many older ones in its channel.
    pub fn oldest(&self, channel: &str, older: usize) -> String {
        let world = self.state.lock();
        let at = world.channels[channel].messages.keys().nth(older);
        world::ts(*at.expect("the channel has that many messages"))
    }

    /// Whether the user has read everything in a channel, as far as the server knows.
    pub fn has_read(&self, user: &str, channel: &str) -> bool {
        let world = self.state.lock();
        let read = world.last_read(user, channel);
        let newest = world.channels[channel].messages.keys().next_back();
        newest.is_none_or(|newest| read >= *newest)
    }

    /// Lets a made-up person come into the huddle of a channel.
    pub fn come(&self, user: &str, channel: &str, voice: ruck_huddle::Voice, muted: bool) {
        let _ = self.state.join_as(user, channel, None, voice, muted);
    }

    /// Lets two people wait in a huddle with somebody who has no account. Returns its place.
    pub fn open_outside(&self) -> &'static str {
        self.state.open_outside()
    }

    /// Lets a person ask the user into the huddle of a channel.
    pub fn call(&self, user: &str, channel: &str) {
        self.state.ask_in(user, channel);
    }

    /// Sends data to everybody in the call of a huddle, as a made-up person.
    pub fn tell(&self, user: &str, topic: &str, data: &[u8]) {
        self.state.tell(user, topic, data);
    }

    /// Changes fields of a channel's huddle, as another person.
    pub fn change_huddle(&self, user: &str, channel: &str, fields: &serde_json::Value) {
        self.state.change(|world| {
            let Some(id) = world.huddle_in(channel).map(str::to_owned) else {
                return;
            };
            world.change_room(&id, "sh_room_update", user, |info| {
                for (key, value) in fields.as_object().into_iter().flatten() {
                    info[key] = value.clone();
                }
            });
        });
    }

    /// Turns the camera of a made-up person on or off, or their shared screen.
    pub fn film(&self, user: &str, screen: bool, on: bool) {
        self.state.film(user, screen, on);
    }

    /// A canvas as Slack's HTML.
    pub fn canvas(&self, id: &str) -> Option<String> {
        self.state.lock().canvases.get(id).map(canvas::Canvas::html)
    }

    /// The people in a channel.
    pub fn members(&self, channel: &str) -> Vec<String> {
        let world = self.state.lock();
        let members = world.channels.get(channel).map(|known| &known.members);
        members.into_iter().flatten().cloned().collect()
    }

    /// What the client sent with its last invitations.
    pub fn invited(&self) -> std::collections::HashMap<String, String> {
        self.state.lock().pages.invited.clone()
    }

    /// Changes cells of a list, as if somebody else did it.
    pub fn set_cells(&self, user: &str, list: &str, cells: &serde_json::Value) {
        self.state
            .change(|world| world.set_cells(user, list, cells))
            .expect("the cells change");
    }

    /// Lets another device change all drafts of the user, a minute ahead of this clock. No event
    /// tells about it. Without words, only the time is new.
    pub fn change_drafts(&self, words: Option<&str>) {
        let mut world = self.state.lock();
        for draft in world.drafts.values_mut() {
            draft["last_updated_ts"] = crate::world::ts(crate::world::now() + 60_000_000).into();
            if let Some(words) = words {
                draft["blocks"] = serde_json::json!([{"type": "rich_text", "elements": [
                    {"type": "rich_text_section", "elements": [{"type": "text", "text": words}]}]}]);
            }
        }
    }

    /// The words of the drafts that the server has.
    pub fn drafts(&self) -> Vec<String> {
        let world = self.state.lock();
        let drafts = world.drafts.values();
        drafts.map(|draft| draft["blocks"].to_string()).collect()
    }

    /// The words of the drafts that other devices show in a message box.
    pub fn boxed_drafts(&self) -> Vec<String> {
        let world = self.state.lock();
        let drafts = world.drafts.values();
        let boxed = drafts.filter(|draft| draft["is_from_composer"] == false);
        boxed.map(|draft| draft["blocks"].to_string()).collect()
    }

    /// Another device has a draft in the message box of a conversation. No event tells about it.
    pub fn draft_elsewhere(&self, user: &str, channel: &str, words: &str) {
        let id = "DrELSEWHERE";
        let draft = serde_json::json!({
            "id": id, "destinations": [{"channel_id": channel}], "is_from_composer": false,
            "last_updated_ts": crate::world::ts(crate::world::now()), "date_scheduled": 0,
            "blocks": [{"type": "rich_text", "elements": [
                {"type": "rich_text_section", "elements": [{"type": "text", "text": words}]}]}],
        });
        let key = (user.to_owned(), id.to_owned());
        self.state.lock().drafts.insert(key, draft);
    }

    /// Another person replaces the section of a canvas that holds this text.
    pub fn edit_canvas(&self, id: &str, text: &str, markdown: &str) {
        let section = self
            .state
            .lock()
            .canvases
            .get(id)
            .and_then(|canvas| canvas.section(text));
        let change = serde_json::json!({
            "operation": "replace", "section_id": section,
            "document_content": {"type": "markdown", "markdown": markdown},
        });
        self.state
            .change(|world| world.edit_canvas(id, &change))
            .expect("the canvas has this section");
    }

    /// Lets each answer take this many milliseconds.
    pub fn delay(&self, ms: u64) {
        self.state.delay(ms);
    }

    /// Sends files with this many bytes in a second. 0 sends them at once.
    pub fn trickle(&self, rate: u64) {
        self.state.trickle(rate);
    }

    /// What clients asked since the last call, without what differs between two runs. The first
    /// call starts the record.
    pub fn requests(&self) -> Vec<serde_json::Value> {
        self.state.record().take()
    }

    /// The batches of the log that came.
    pub fn log(&self) -> Vec<serde_json::Value> {
        let log = self.state.log.lock().unwrap_or_else(|p| p.into_inner());
        log.clone()
    }

    /// The batches of traces that came, as gzip.
    pub fn traces(&self) -> Vec<Vec<u8>> {
        let traces = self.state.traces.lock().unwrap_or_else(|p| p.into_inner());
        traces.iter().map(|batch| batch.to_vec()).collect()
    }

    /// The bug reports that came, each with its screenshot or no bytes.
    pub fn reports(&self) -> Vec<(serde_json::Value, Vec<u8>)> {
        let reports = self.state.reports.lock().unwrap_or_else(|p| p.into_inner());
        reports.values().cloned().collect()
    }

    /// The organization that the workspace belongs to, and the ID of the workspace.
    pub fn organization(&self) -> Option<(&'static str, String)> {
        let team = || self.state.lock().team["id"].as_str().map(str::to_owned);
        self.state
            .has_org()
            .then(|| Some((enterprise::ORG, team()?)))?
    }

    /// The link that a browser opens after the default user signed in there.
    pub fn sign_in_link(&self) -> String {
        self.state.sign_in_link(&self.me())
    }

    /// The link that a browser opens after another user of the workspace signed in there.
    pub fn sign_in_link_for(&self, user: &str) -> String {
        self.state.sign_in_link(user)
    }

    /// Why bound sessions ended. A client that proves each request ends none.
    pub fn ended_sessions(&self) -> Vec<String> {
        self.state.bound().ended.clone()
    }

    /// Takes the binding from all sessions, with the next answer that each of them gets for a path
    /// with this start.
    pub fn unbind_sessions(&self, at: &'static str) {
        self.state.bound().unbind(at);
    }

    /// The user that a client signs in as by default.
    pub fn me(&self) -> String {
        self.state.lock().me.clone()
    }

    /// The token for a user. Every user of the workspace has one.
    pub fn token(user: &str) -> String {
        format!("xoxc-mock-{user}")
    }

    /// The token for a user that is for all of the organization.
    pub fn org_token(user: &str) -> String {
        format!("xoxc-mock-org-{user}")
    }

    /// The `d` cookie for a user.
    pub fn cookie(user: &str) -> String {
        format!("xoxd-mock-{user}")
    }
}

impl Drop for Mock {
    fn drop(&mut self) {
        if let Some(runtime) = self.runtime.take() {
            runtime.shutdown_background();
        }
    }
}
