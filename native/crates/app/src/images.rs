//! Pictures from Slack: avatars, custom emoji, files and previews.

use std::cell::RefCell;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

use rune::{Image, ImageCache, ImageError, Waker};
use rustc_hash::{FxHashMap, FxHasher};
use taut_slack::Engine;
use taut_slack::engine::Source;

/// How many pictures stay decoded when no view shows them.
const KEEP: usize = 600;

/// Loads each address once and keeps the result while the app shows it.
#[derive(Default)]
pub struct Pictures {
    cache: RefCell<Option<ImageCache>>,
    network: RefCell<Option<(taut_slack::client::Client, tokio::runtime::Handle)>>,
    loaded: RefCell<FxHashMap<String, Image>>,
}

impl Pictures {
    pub fn set_waker(&self, waker: Waker) {
        *self.cache.borrow_mut() = Some(ImageCache::new(waker));
    }

    /// Uses this connection from now on and forgets the pictures of the one before.
    pub fn connect(&self, engine: &Engine) {
        self.loaded.borrow_mut().clear();
        *self.network.borrow_mut() = engine
            .spawner()
            .map(|handle| (engine.client().clone(), handle));
    }

    /// A picture that the user is about to upload. `id` names it in this run of the app.
    pub fn local(&self, id: u64, source: &Source) -> Option<Image> {
        let name = format!("local:{id}");
        if let Some(image) = self.loaded.borrow().get(&name) {
            return Some(image.clone());
        }
        let source = source.clone();
        let image = self
            .cache
            .borrow()
            .as_ref()?
            .fetch_keyed(key(&name), move |_| match source {
                Source::Bytes(bytes) => Ok(bytes),
                Source::Path(path) => std::fs::read(path)
                    .map(Arc::from)
                    .map_err(|error| ImageError(error.to_string())),
            });
        self.loaded.borrow_mut().insert(name, image.clone());
        Some(image)
    }

    /// The picture at an address. It starts to load on the first call.
    pub fn get(&self, url: &str) -> Option<Image> {
        if url.is_empty() {
            return None;
        }
        if let Some(image) = self.loaded.borrow().get(url) {
            return Some(image.clone());
        }
        let (client, handle) = self.network.borrow().clone()?;
        let address = url.to_owned();
        let image = self
            .cache
            .borrow()
            .as_ref()?
            .fetch_keyed(key(url), move |limit| {
                handle
                    .block_on(client.download(&address, limit))
                    .map(Arc::from)
                    .map_err(|error| ImageError(error.to_string()))
            });
        let mut loaded = self.loaded.borrow_mut();
        if loaded.len() >= KEEP {
            loaded.clear();
        }
        loaded.insert(url.to_owned(), image.clone());
        Some(image)
    }
}

fn key(url: &str) -> [u8; 32] {
    let mut key = [0; 32];
    for (part, seed) in key.chunks_exact_mut(8).zip(0_u64..) {
        let mut hasher = FxHasher::default();
        (seed, url).hash(&mut hasher);
        part.copy_from_slice(&hasher.finish().to_le_bytes());
    }
    key
}
