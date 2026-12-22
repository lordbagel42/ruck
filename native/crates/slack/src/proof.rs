//! Proofs that a session stays on this device.
//!
//! Slack can bind the session of a desktop app to a key that never leaves the device. A stolen
//! cookie is then worth nothing, and Slack ends a session that is used without a proof.
//!
//! Read in Slack's desktop app 4.53, which does what RFC 9449 (DPoP) describes, with less in it:
//!
//! - A sign-in link says `dpop=1`. The app makes an ES256 key, and sends a proof with the public
//!   key as it exchanges the link.
//! - Each later request to Slack has a proof of its own, without the key: the Web API, the lookups,
//!   files, uploads, pages and the start of the socket. A redirect is a new request.
//! - A proof names the method, the address without its query, the time and a random ID. It says
//!   nothing about the token, and Slack gives no nonce.
//! - The header is `Dpop`. An answer with `Dpop-Unbind: true` ends the binding, and the app deletes
//!   the key.
//! - The app keeps the key encrypted by the system. Where the system cannot do that, it makes no
//!   key and goes on without a proof. Taut never goes on without one.

use std::fmt;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD as BASE64;
use reqwest::Url;
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{Error, report};

pub(crate) const HEADER: &str = "Dpop";
/// Slack says here that a session needs no proofs any longer.
pub(crate) const UNBIND: &str = "Dpop-Unbind";
/// Taut cannot make a proof, so it must not use the session.
pub(crate) const NO_KEY: &str = "key_of_session_missing";

/// The name of Taut in the key store of the system.
const SERVICE: &str = "Taut";

/// Where the key of a session is.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kept {
    /// In the key store of the system, under this name.
    System(String),
    /// Here, because this system has no key store. Only the user can read Taut's files.
    Here(String),
}

impl fmt::Debug for Kept {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::System(_) => "System(…)",
            Self::Here(_) => "Here(…)",
        })
    }
}

#[derive(Clone)]
pub struct Key(Arc<EcdsaKeyPair>);

fn missing<E>(_: E) -> Error {
    Error::Slack(NO_KEY.into())
}

fn encoded(value: &Value) -> String {
    BASE64.encode(value.to_string())
}

impl Key {
    fn read(bytes: &[u8]) -> Result<Self, Error> {
        let kind = &ECDSA_P256_SHA256_FIXED_SIGNING;
        let pair = EcdsaKeyPair::from_pkcs8(kind, bytes, &SystemRandom::new()).map_err(missing)?;
        Ok(Self(Arc::new(pair)))
    }

    /// Makes a key and keeps it, best in the key store of the `system`. The user may have to unlock
    /// that first.
    pub(crate) async fn make(system: bool) -> Result<(Self, Kept), Error> {
        away(move || {
            let random = SystemRandom::new();
            let bytes = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &random)
                .map_err(missing)?;
            let key = Self::read(bytes.as_ref())?;
            let text = BASE64.encode(bytes.as_ref());
            if !system {
                return Ok((key, Kept::Here(text)));
            }
            let name = format!("session-{}", id()?);
            let stored = store(&name).and_then(|entry| {
                entry.set_password(&text)?;
                entry.get_password()
            });
            let kept = match stored {
                Ok(stored) if stored == text => Kept::System(name),
                _ => {
                    report::note("key_store", "not_available");
                    Kept::Here(text)
                }
            };
            Ok((key, kept))
        })
        .await
    }

    pub(crate) async fn load(kept: Kept) -> Result<Self, Error> {
        away(move || {
            let text = match kept {
                Kept::System(name) => store(&name)
                    .and_then(|entry| entry.get_password())
                    .map_err(missing)?,
                Kept::Here(text) => text,
            };
            Self::read(&BASE64.decode(text).map_err(missing)?)
        })
        .await
    }

    /// The proof for one request. The exchange of a link also shows the public key.
    pub(crate) fn prove(&self, method: &str, url: &Url, show_key: bool) -> Result<String, Error> {
        let mut head = json!({"typ": "dpop+jwt", "alg": "ES256"});
        if show_key {
            // 4, and then both halves of the point.
            let point = &self.0.public_key().as_ref()[1..];
            let (x, y) = point.split_at(32);
            let (x, y) = (BASE64.encode(x), BASE64.encode(y));
            head["jwk"] = json!({"kty": "EC", "crv": "P-256", "x": x, "y": y});
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let body = json!({
            "jti": id()?,
            "htm": method.to_ascii_uppercase(),
            "htu": place(url),
            "iat": now.map_or(0, |now| now.as_secs()),
        });
        let text = format!("{}.{}", encoded(&head), encoded(&body));
        let signed = self.0.sign(&SystemRandom::new(), text.as_bytes());
        let signed = BASE64.encode(signed.map_err(missing)?.as_ref());
        Ok(format!("{text}.{signed}"))
    }
}

/// Deletes a key that no session needs. It can wait for the user, so it takes a thread.
pub fn forget(kept: Kept) -> Option<std::thread::JoinHandle<()>> {
    let Kept::System(name) = kept else {
        return None;
    };
    Some(std::thread::spawn(move || {
        // A key that stays is of no use without its cookie.
        store(&name)
            .and_then(|entry| entry.delete_credential())
            .ok();
    }))
}

/// The address of a request as a proof names it. A socket starts as an HTTP request.
fn place(url: &Url) -> String {
    let scheme = match url.scheme() {
        "wss" => "https",
        "ws" => "http",
        other => other,
    };
    let host = url.host_str().unwrap_or_default();
    let port = url.port().map(|port| format!(":{port}"));
    format!(
        "{scheme}://{host}{}{}",
        port.unwrap_or_default(),
        url.path()
    )
}

/// A random UUID.
fn id() -> Result<String, Error> {
    let mut bytes = [0; 16];
    SystemRandom::new().fill(&mut bytes).map_err(missing)?;
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let (a, b, c, d, e) = (
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..],
    );
    Ok(format!("{a}-{b}-{c}-{d}-{e}"))
}

fn store(name: &str) -> keyring::Result<keyring::Entry> {
    keyring::Entry::new(SERVICE, name)
}

/// Runs something that can wait for the user, on a thread of its own.
async fn away<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    let (send, receive) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || send.send(work()).ok());
    receive.await.map_err(missing)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "uses the key store of this computer; run it after a change of `keyring`"]
    async fn the_key_store_keeps_a_key_until_taut_forgets_it() {
        let (key, kept) = Key::make(true).await.unwrap();
        println!("{kept:?}");
        let Kept::System(name) = kept.clone() else {
            panic!("the system has no key store");
        };
        let again = Key::load(kept.clone()).await.unwrap();
        assert_eq!(key.0.public_key().as_ref(), again.0.public_key().as_ref());
        forget(kept.clone()).unwrap().join().unwrap();
        assert!(store(&name).unwrap().get_password().is_err());
        assert!(Key::load(kept).await.is_err());
    }
}
