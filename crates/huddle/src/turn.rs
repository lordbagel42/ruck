//! The relay of a call: the part of TURN (RFC 8656) that a WebRTC connection over UDP needs.
//!
//! Amazon's own clients reach Chime's media servers only through its relays. Nothing here touches
//! a socket: bytes from the relay go in, and bytes for it wait in [`Relay::out`].

use std::{
    collections::{HashMap, hash_map::Entry},
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant},
};

use openssl::{error::ErrorStack, hash::MessageDigest, pkey::PKey, sign::Signer};

const COOKIE: [u8; 4] = [0x21, 0x12, 0xa4, 0x42];
const HEADER: usize = 20;
/// The part that proves who sent a message, with its own head.
const PROOF: usize = 24;

/// What a message is, as its first two bytes say.
pub mod kind {
    pub const PERMIT: u16 = 0x0008;
    pub const ALLOCATE: u16 = 0x0003;
    pub const REFRESH: u16 = 0x0004;
    pub const SEND: u16 = 0x0016;
    pub const DATA: u16 = 0x0017;
    /// Added to a request in the answer to it.
    pub const DONE: u16 = 0x0100;
    pub const REFUSED: u16 = 0x0110;
}

/// The parts of a message.
pub mod part {
    pub const USER: u16 = 0x0006;
    pub const PROOF: u16 = 0x0008;
    pub const ERROR: u16 = 0x0009;
    pub const LIFETIME: u16 = 0x000d;
    pub const PEER: u16 = 0x0012;
    pub const DATA: u16 = 0x0013;
    pub const REALM: u16 = 0x0014;
    pub const NONCE: u16 = 0x0015;
    pub const RELAYED: u16 = 0x0016;
    pub const TRANSPORT: u16 = 0x0019;
}

/// What pairs an answer with its request.
pub type Id = [u8; 12];

/// How long the relay is asked to stay without a renewal.
const LIFETIME: u32 = 600;
/// A permission lasts 5 minutes.
const PERMISSION: Duration = Duration::from_secs(240);
/// The wait before a request goes out again. It doubles each time.
const AGAIN: Duration = Duration::from_millis(250);
const TRIES: u32 = 7;

/// A message as it arrived.
pub struct Read<'a> {
    pub kind: u16,
    pub id: Id,
    parts: Vec<(u16, &'a [u8])>,
}

impl<'a> Read<'a> {
    /// Nothing if this is not a STUN message.
    pub fn new(bytes: &'a [u8]) -> Option<Self> {
        let (head, mut rest) = bytes.split_at_checked(HEADER)?;
        let size = usize::from(u16::from_be_bytes([head[2], head[3]]));
        if head[0] & 0xc0 != 0 || head[4..8] != COOKIE || size != rest.len() {
            return None;
        }
        let mut parts = Vec::new();
        while let Some((head, after)) = rest.split_at_checked(4) {
            let size = usize::from(u16::from_be_bytes([head[2], head[3]]));
            parts.push((u16::from_be_bytes([head[0], head[1]]), after.get(..size)?));
            rest = after.get(size.next_multiple_of(4)..).unwrap_or_default();
        }
        Some(Self {
            kind: u16::from_be_bytes([head[0], head[1]]),
            id: head[8..].try_into().ok()?,
            parts,
        })
    }

    pub fn part(&self, kind: u16) -> Option<&'a [u8]> {
        let mut parts = self.parts.iter();
        parts.find(|part| part.0 == kind).map(|part| part.1)
    }

    pub fn address(&self, kind: u16) -> Option<SocketAddr> {
        let mut bytes = self.part(kind)?.to_vec();
        let family = *bytes.get(1)?;
        mask(&mut bytes, self.id);
        let port = u16::from_be_bytes([*bytes.get(2)?, *bytes.get(3)?]);
        let ip = match family {
            1 => IpAddr::from(<[u8; 4]>::try_from(&bytes[4..]).ok()?),
            2 => IpAddr::from(<[u8; 16]>::try_from(&bytes[4..]).ok()?),
            _ => return None,
        };
        Some(SocketAddr::new(ip, port))
    }

    fn number(&self, kind: u16) -> Option<u32> {
        Some(u32::from_be_bytes(self.part(kind)?.try_into().ok()?))
    }

    /// The code and the words of a refusal.
    fn error(&self) -> (u16, String) {
        match self.part(part::ERROR) {
            Some([_, _, hundreds, rest, words @ ..]) => (
                u16::from(hundreds & 7) * 100 + u16::from(*rest),
                String::from_utf8_lossy(words).into_owned(),
            ),
            _ => (0, String::new()),
        }
    }
}

/// Hides an address from routers that rewrite the ones they find, or shows it again.
fn mask(bytes: &mut [u8], id: Id) {
    let port = bytes.iter_mut().skip(2).take(2).zip(COOKIE);
    port.for_each(|(byte, mask)| *byte ^= mask);
    let ip = bytes.iter_mut().skip(4).zip(COOKIE.into_iter().chain(id));
    ip.for_each(|(byte, mask)| *byte ^= mask);
}

/// The value of a part that holds an address.
pub fn address(address: SocketAddr, id: Id) -> Vec<u8> {
    let mut bytes = vec![0, if address.is_ipv4() { 1 } else { 2 }];
    bytes.extend(address.port().to_be_bytes());
    match address.ip() {
        IpAddr::V4(ip) => bytes.extend(ip.octets()),
        IpAddr::V6(ip) => bytes.extend(ip.octets()),
    }
    mask(&mut bytes, id);
    bytes
}

/// The key that a user, a realm and a password make.
pub fn key(user: &str, realm: &str, password: &str) -> Result<Vec<u8>, ErrorStack> {
    let text = format!("{user}:{realm}:{password}");
    Ok(openssl::hash::hash(MessageDigest::md5(), text.as_bytes())?.to_vec())
}

pub fn id() -> Result<Id, ErrorStack> {
    let mut id = Id::default();
    openssl::rand::rand_bytes(&mut id)?;
    Ok(id)
}

/// Writes a message, with a proof at its end if there is a key.
pub fn write(
    kind: u16,
    id: Id,
    parts: &[(u16, &[u8])],
    key: Option<&[u8]>,
) -> Result<Vec<u8>, ErrorStack> {
    let mut out = Vec::with_capacity(HEADER + 64);
    out.extend(kind.to_be_bytes());
    out.extend([0, 0]);
    out.extend(COOKIE);
    out.extend(id);
    let add = |out: &mut Vec<u8>, kind: u16, value: &[u8]| {
        out.extend(kind.to_be_bytes());
        out.extend((value.len() as u16).to_be_bytes());
        out.extend(value);
        out.resize(out.len().next_multiple_of(4), 0);
    };
    for (kind, value) in parts {
        add(&mut out, *kind, value);
    }
    // The proof covers a length that counts the proof, too.
    let size = out.len() - HEADER + if key.is_some() { PROOF } else { 0 };
    out[2..4].copy_from_slice(&(size as u16).to_be_bytes());
    if let Some(key) = key {
        let key = PKey::hmac(key)?;
        let proof = Signer::new(MessageDigest::sha1(), &key)?.sign_oneshot_to_vec(&out)?;
        add(&mut out, part::PROOF, &proof);
    }
    Ok(out)
}

/// Whether the proof at the end of a request fits the key.
pub fn proves(bytes: &[u8], key: &[u8]) -> bool {
    let Some(read) = Read::new(bytes) else {
        return false;
    };
    let mut parts = read.parts.clone();
    let last = parts.pop();
    let again = write(read.kind, read.id, &parts, Some(key));
    last.is_some_and(|last| last.0 == part::PROOF) && again.is_ok_and(|again| again == bytes)
}

/// The host and the port of the first relay that takes UDP.
pub fn server(uris: &[String]) -> Option<(String, u16)> {
    uris.iter().find_map(|uri| {
        let (place, query) = uri
            .strip_prefix("turn:")?
            .split_once('?')
            .unwrap_or((uri.strip_prefix("turn:")?, "transport=udp"));
        let (host, port) = place.rsplit_once(':').unwrap_or((place, "3478"));
        let host = host.trim_matches(['[', ']']);
        (query == "transport=udp").then_some((host.to_owned(), port.parse().ok()?))
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wish {
    Allocate,
    /// Stay for so many more seconds.
    Refresh(u32),
    /// Let packets of this address through.
    Permit(IpAddr),
}

/// A request without an answer yet.
struct Ask {
    wish: Wish,
    id: Id,
    bytes: Vec<u8>,
    at: Instant,
    wait: Duration,
    tries: u32,
    /// How often the relay wanted another proof.
    proofs: u32,
}

/// What the relay says.
#[derive(Debug, PartialEq, Eq)]
pub enum News<'a> {
    /// Others reach us at this address now.
    Ready(SocketAddr),
    Data(SocketAddr, &'a [u8]),
}

/// Our place on a relay.
pub struct Relay {
    pub server: SocketAddr,
    /// The bytes that the relay has to get.
    pub out: Vec<Vec<u8>>,
    /// Where others reach us, once the relay said so.
    pub address: Option<SocketAddr>,
    /// The last address that the relay does not reach, and why.
    pub refused: Option<String>,
    user: String,
    password: String,
    realm: Vec<u8>,
    nonce: Vec<u8>,
    key: Option<Vec<u8>>,
    asks: Vec<Ask>,
    renew: Option<Instant>,
    /// Whose packets the relay lets through, and when that needs a renewal.
    allowed: HashMap<IpAddr, Instant>,
}

impl Relay {
    /// Asks a relay for a place.
    pub fn new(
        server: SocketAddr,
        user: String,
        password: String,
        now: Instant,
    ) -> Result<Self, String> {
        let mut relay = Self {
            server,
            out: Vec::new(),
            address: None,
            refused: None,
            user,
            password,
            realm: Vec::new(),
            nonce: Vec::new(),
            key: None,
            asks: Vec::new(),
            renew: None,
            allowed: HashMap::new(),
        };
        relay.ask(Wish::Allocate, 0, now)?;
        Ok(relay)
    }

    fn ask(&mut self, wish: Wish, proofs: u32, now: Instant) -> Result<(), String> {
        let id = id().map_err(|error| error.to_string())?;
        let (kind, mut parts) = match wish {
            // 17 is the number of UDP.
            Wish::Allocate => (
                kind::ALLOCATE,
                vec![
                    (part::TRANSPORT, vec![17, 0, 0, 0]),
                    (part::LIFETIME, LIFETIME.to_be_bytes().to_vec()),
                ],
            ),
            Wish::Refresh(secs) => (
                kind::REFRESH,
                vec![(part::LIFETIME, secs.to_be_bytes().to_vec())],
            ),
            Wish::Permit(ip) => (
                kind::PERMIT,
                vec![(part::PEER, address(SocketAddr::new(ip, 0), id))],
            ),
        };
        if self.key.is_some() {
            parts.push((part::USER, self.user.clone().into_bytes()));
            parts.push((part::REALM, self.realm.clone()));
            parts.push((part::NONCE, self.nonce.clone()));
        }
        let parts: Vec<_> = parts
            .iter()
            .map(|(kind, value)| (*kind, &value[..]))
            .collect();
        let bytes = write(kind, id, &parts, self.key.as_deref()).map_err(|e| e.to_string())?;
        self.out.push(bytes.clone());
        self.asks.push(Ask {
            wish,
            id,
            bytes,
            at: now + AGAIN,
            wait: AGAIN,
            tries: 1,
            proofs,
        });
        Ok(())
    }

    /// Passes a packet on to somebody.
    pub fn send(&mut self, to: SocketAddr, data: &[u8], now: Instant) -> Result<(), String> {
        if let Entry::Vacant(place) = self.allowed.entry(to.ip()) {
            place.insert(now + PERMISSION);
            self.ask(Wish::Permit(to.ip()), 0, now)?;
        }
        let id = id().map_err(|error| error.to_string())?;
        let parts: [(u16, &[u8]); 2] = [(part::PEER, &address(to, id)), (part::DATA, data)];
        let bytes = write(kind::SEND, id, &parts, None).map_err(|error| error.to_string())?;
        self.out.push(bytes);
        Ok(())
    }

    /// Reads what came from the relay. An error means that the place is gone.
    pub fn receive<'a>(
        &mut self,
        bytes: &'a [u8],
        now: Instant,
    ) -> Result<Option<News<'a>>, String> {
        let Some(read) = Read::new(bytes) else {
            return Ok(None);
        };
        if read.kind == kind::DATA {
            let from = read.address(part::PEER);
            return Ok(from
                .zip(read.part(part::DATA))
                .map(|it| News::Data(it.0, it.1)));
        }
        let Some(at) = self.asks.iter().position(|ask| ask.id == read.id) else {
            return Ok(None);
        };
        let Ask { wish, proofs, .. } = self.asks.swap_remove(at);
        if read.kind & kind::REFUSED == kind::REFUSED {
            let (code, words) = read.error();
            // The first request has no proof, and a nonce gets old.
            if proofs < 3 && (code == 438 || code == 401 && self.key.is_none()) {
                if let Some(realm) = read.part(part::REALM) {
                    self.realm = realm.to_vec();
                }
                self.nonce = read.part(part::NONCE).unwrap_or_default().to_vec();
                let realm = String::from_utf8_lossy(&self.realm);
                let key = key(&self.user, &realm, &self.password);
                self.key = Some(key.map_err(|error| error.to_string())?);
                self.ask(wish, proofs + 1, now)?;
                return Ok(None);
            }
            let error = format!("the relay refused {wish:?} ({code} {words})");
            // The server may have other addresses that the relay does reach.
            if let Wish::Permit(_) = wish {
                self.refused = Some(error);
                return Ok(None);
            }
            return Err(error);
        }
        if let Wish::Allocate | Wish::Refresh(_) = wish {
            let secs = read.number(part::LIFETIME).unwrap_or(LIFETIME);
            self.renew = Some(now + Duration::from_secs(secs.into()) / 2);
        }
        if wish == Wish::Allocate {
            self.address = read.address(part::RELAYED);
            let address = self.address.ok_or("the relay gave no address")?;
            return Ok(Some(News::Ready(address)));
        }
        Ok(None)
    }

    /// Repeats what got no answer and renews what ends soon.
    pub fn tick(&mut self, now: Instant) -> Result<(), String> {
        for ask in self.asks.iter_mut().filter(|ask| now >= ask.at) {
            if ask.tries == TRIES {
                return Err(format!("the relay did not answer {:?}", ask.wish));
            }
            ask.tries += 1;
            ask.wait *= 2;
            ask.at = now + ask.wait;
            self.out.push(ask.bytes.clone());
        }
        if self.renew.is_some_and(|at| now >= at) {
            self.renew = None;
            self.ask(Wish::Refresh(LIFETIME), 0, now)?;
        }
        let old = self.allowed.iter_mut().filter(|(_, at)| now >= **at);
        let old: Vec<_> = old
            .map(|(ip, at)| {
                *at = now + PERMISSION;
                *ip
            })
            .collect();
        for ip in old {
            self.ask(Wish::Permit(ip), 0, now)?;
        }
        Ok(())
    }

    /// Gives the place back.
    pub fn leave(&mut self, now: Instant) {
        // Without this message the place ends by itself.
        let _ = self.ask(Wish::Refresh(0), 0, now);
    }
}
