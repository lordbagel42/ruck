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
//!   key and goes on without a proof. Ruck never goes on without one.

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
/// Ruck cannot make a proof, so it must not use the session.
pub(crate) const NO_KEY: &str = "key_of_session_missing";

/// The name of Ruck in the key store of the system.
const SERVICE: &str = "Taut";

/// Where the key of a session is.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kept {
    /// In the key store of the system, under this name.
    System(String),
    /// Here, but sealed by the Secure Enclave of this Mac.
    Enclave(String),
    /// Here, because this system has no key store. Only the user can read Ruck's files.
    Here(String),
}

impl fmt::Debug for Kept {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::System(_) => "System(…)",
            Self::Enclave(_) => "Enclave(…)",
            Self::Here(_) => "Here(…)",
        })
    }
}

#[derive(Clone)]
pub struct Key(Signer);

#[derive(Clone)]
enum Signer {
    Own(Arc<EcdsaKeyPair>),
    Enclave(taut_enclave::Key),
}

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
        Ok(Self(Signer::Own(Arc::new(pair))))
    }

    fn sealed(sealed: taut_enclave::Key) -> Self {
        Self(Signer::Enclave(sealed))
    }

    /// Makes a key and keeps it in the best place: the Secure Enclave of a Mac, or the key store of
    /// the `system`. The user may have to unlock the key store first.
    ///
    /// Not in the Keychain of a Mac, which asks for the password after each update of Ruck.
    pub(crate) async fn make(system: bool) -> Result<(Self, Kept), Error> {
        away(move || {
            if let Some(sealed) = taut_enclave::Key::make() {
                let kept = Kept::Enclave(BASE64.encode(sealed.sealed()));
                return Ok((Self::sealed(sealed), kept));
            }
            let random = SystemRandom::new();
            let bytes = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &random)
                .map_err(missing)?;
            let key = Self::read(bytes.as_ref())?;
            let text = BASE64.encode(bytes.as_ref());
            if !system || cfg!(target_os = "macos") {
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

    /// Also gives the new place of a key that has to move. An older Ruck kept keys in the Keychain
    /// of a Mac, which would ask again after each update.
    pub(crate) async fn load(kept: Kept) -> Result<(Self, Option<Kept>), Error> {
        away(move || {
            let mut moved = None;
            let text = match kept {
                Kept::System(name) => {
                    let text = store(&name)
                        .and_then(|entry| entry.get_password())
                        .map_err(missing)?;
                    moved = cfg!(target_os = "macos").then(|| Kept::Here(text.clone()));
                    text
                }
                Kept::Enclave(text) => {
                    let sealed = BASE64.decode(text).map_err(missing)?;
                    let sealed = taut_enclave::Key::open(sealed).ok_or(()).map_err(missing)?;
                    return Ok((Self::sealed(sealed), None));
                }
                Kept::Here(text) => text,
            };
            let key = Self::read(&BASE64.decode(text).map_err(missing)?)?;
            Ok((key, moved))
        })
        .await
    }

    /// The public key: 4, and then both halves of the point.
    fn public(&self) -> Result<Vec<u8>, Error> {
        match &self.0 {
            Signer::Own(pair) => Ok(pair.public_key().as_ref().to_vec()),
            Signer::Enclave(key) => key.public().map(Vec::from).ok_or(()).map_err(missing),
        }
    }

    fn sign(&self, text: &[u8]) -> Result<Vec<u8>, Error> {
        match &self.0 {
            Signer::Own(pair) => {
                let signed = pair.sign(&SystemRandom::new(), text).map_err(missing)?;
                Ok(signed.as_ref().to_vec())
            }
            Signer::Enclave(key) => key.sign(text).map(Vec::from).ok_or(()).map_err(missing),
        }
    }

    /// The proof for one request. The exchange of a link also shows the public key.
    pub(crate) fn prove(&self, method: &str, url: &Url, show_key: bool) -> Result<String, Error> {
        let mut head = json!({"typ": "dpop+jwt", "alg": "ES256"});
        if show_key {
            let point = self.public()?;
            let (x, y) = point[1..].split_at(32);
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
        let signed = BASE64.encode(self.sign(text.as_bytes())?);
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
    use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};

    use super::*;

    #[tokio::test]
    #[ignore = "uses the key store of this computer; run it after a change of `keyring` or `enclave`"]
    async fn the_system_keeps_a_key_until_taut_forgets_it() {
        let (key, kept) = Key::make(true).await.unwrap();
        assert!(!matches!(kept, Kept::Here(_)), "this system can do more");
        let (again, _) = Key::load(kept.clone()).await.unwrap();
        assert_eq!(key.public().unwrap(), again.public().unwrap());
        let start = std::time::Instant::now();
        for _ in 0..100 {
            let signed = again.sign(b"hello").unwrap();
            let public = UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, key.public().unwrap());
            public.verify(b"hello", &signed).unwrap();
        }
        println!("{kept:?}, 100 signatures in {:?}", start.elapsed());
        if let Some(gone) = forget(kept.clone()) {
            gone.join().unwrap();
            assert!(Key::load(kept).await.is_err());
        }
    }
}
