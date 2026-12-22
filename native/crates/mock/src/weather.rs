//! The network between a client and the workspace, as bad as a test wants it.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use axum::body::{Body, Bytes, to_bytes};
use axum::extract::{Request, State as Shared};
use axum::http::header;
use axum::middleware::Next;
use axum::response::Response;
use futures_util::StreamExt;
use serde_json::Value;

use crate::server::State;

#[derive(Default)]
struct Net {
    /// Every request breaks before the workspace sees it.
    offline: bool,
    /// The workspace does what this method asks, and the answer gets lost, this often.
    lost: Option<(String, u64)>,
    /// A file breaks after this many bytes, this often.
    cut: Option<(usize, u64)>,
}

#[derive(Clone, Default)]
pub struct Weather(Arc<Mutex<Net>>);

impl Weather {
    fn net(&self) -> MutexGuard<'_, Net> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn is_offline(&self) -> bool {
        self.net().offline
    }

    /// `{"offline": true}`, `{"lose": "chat.postMessage", "times": 1}` or
    /// `{"cut": 1000, "times": 1}`.
    pub fn change(&self, input: &Value) {
        let mut net = self.net();
        let times = input["times"].as_u64().unwrap_or(1);
        if let Some(offline) = input["offline"].as_bool() {
            net.offline = offline;
        }
        if let Some(method) = input["lose"].as_str() {
            net.lost = Some((method.to_owned(), times));
        }
        if let Some(bytes) = input["cut"].as_u64() {
            net.cut = Some((bytes as usize, times));
        }
    }

    fn loses(&self, path: &str) -> bool {
        let mut net = self.net();
        let hit = net.lost.as_mut().filter(|(method, times)| {
            *times > 0 && path.strip_prefix("/api/") == Some(method.as_str())
        });
        hit.map(|(_, times)| *times -= 1).is_some()
    }

    fn cuts(&self, path: &str) -> Option<usize> {
        if !path.starts_with("/files/") && !path.starts_with("/public/") {
            return None;
        }
        let mut net = self.net();
        let (bytes, times) = net.cut.as_mut().filter(|(_, times)| *times > 0)?;
        *times -= 1;
        Some(*bytes)
    }
}

/// Stands between the client and every route.
pub async fn pass(Shared(state): Shared<State>, request: Request, next: Next) -> Response {
    let path = request.uri().path().to_owned();
    if path.starts_with("/mock/") {
        return next.run(request).await;
    }
    if state.weather.is_offline() {
        return broken(Response::new(Body::empty()), Bytes::new());
    }
    let response = next.run(request).await;
    if state.weather.loses(&path) {
        return broken(Response::new(Body::empty()), Bytes::new());
    }
    let Some(bytes) = state.weather.cuts(&path) else {
        return response;
    };
    let (head, body) = response.into_parts();
    let all = to_bytes(body, usize::MAX).await.unwrap_or_default();
    let start = all.slice(..bytes.min(all.len()));
    let mut response = Response::from_parts(head, Body::empty());
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_LENGTH, all.len().into());
    broken(response, start)
}

/// An answer that breaks after some bytes, because the connection closes.
fn broken(response: Response, start: Bytes) -> Response {
    let (mut head, _) = response.into_parts();
    let headers = &mut head.headers;
    if !headers.contains_key(header::CONTENT_LENGTH) {
        headers.insert(header::CONTENT_LENGTH, 1_000.into());
    }
    let end = std::io::Error::other("the network is gone");
    let parts = futures_util::stream::iter([Ok(start), Err(end)]);
    // The start leaves the computer before the connection breaks.
    let parts = parts.then(|part| async {
        if part.is_err() {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        part
    });
    Response::from_parts(head, Body::from_stream(parts))
}
