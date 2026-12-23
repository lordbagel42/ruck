//! The relay between an attendee and the media server, as Chime has one: TURN over UDP. Each
//! attendee gets one of their own.

use std::{collections::HashSet, net::SocketAddr};

use taut_huddle::{
    signal::Turn,
    turn::{self, Read, kind, part},
};
use tokio::{net::UdpSocket, task::JoinHandle};

const USER: &str = "taut";
const PASSWORD: &str = "relay";
const REALM: &str = "chime.test";

pub struct Relay {
    pub turn: Turn,
    task: JoinHandle<()>,
}

impl Drop for Relay {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Relay {
    pub async fn start() -> std::io::Result<Self> {
        let front = UdpSocket::bind("127.0.0.1:0").await?;
        let back = UdpSocket::bind("127.0.0.1:0").await?;
        let turn = Turn {
            username: Some(USER.into()),
            password: Some(PASSWORD.into()),
            ttl: Some(300),
            uris: vec![format!("turn:{}?transport=udp", front.local_addr()?)],
        };
        let own = back.local_addr()?;
        let mut place = Place {
            front,
            own,
            client: None,
            allowed: HashSet::new(),
            nonce: 0,
        };
        let task = tokio::spawn(async move {
            let (mut here, mut there) = (vec![0; 2048], vec![0; 2048]);
            loop {
                tokio::select! {
                    Ok((count, from)) = place.front.recv_from(&mut here) => {
                        place.front(&here[..count], from, &back).await;
                    }
                    Ok((count, from)) = back.recv_from(&mut there) => {
                        place.back(&there[..count], from).await;
                    }
                    else => return,
                }
            }
        });
        Ok(Self { turn, task })
    }
}

struct Place {
    front: UdpSocket,
    /// Where the media server sees the client.
    own: SocketAddr,
    client: Option<SocketAddr>,
    allowed: HashSet<SocketAddr>,
    /// Each answer to a client without an account makes the numbers before it old.
    nonce: u32,
}

impl Place {
    async fn front(&mut self, bytes: &[u8], from: SocketAddr, back: &UdpSocket) {
        let Some(read) = Read::new(bytes) else {
            return;
        };
        if read.kind == kind::SEND {
            let to = read.address(part::PEER);
            if let Some((to, data)) = to.zip(read.part(part::DATA))
                && self.allowed.iter().any(|peer| peer.ip() == to.ip())
            {
                let _ = back.send_to(data, to).await;
            }
            return;
        }
        let key = turn::key(USER, REALM, PASSWORD).unwrap_or_default();
        let proven = turn::proves(bytes, &key);
        let nonce = self.nonce.to_string();
        let fresh = read.part(part::NONCE) == Some(nonce.as_bytes());
        let (what, parts) = if !proven || !fresh {
            let code: &[u8] = if proven {
                &[0, 0, 4, 38]
            } else {
                &[0, 0, 4, 1]
            };
            self.nonce += 1;
            let parts = vec![
                (part::ERROR, code.to_vec()),
                (part::REALM, REALM.into()),
                (part::NONCE, self.nonce.to_string().into_bytes()),
            ];
            (kind::REFUSED, parts)
        } else {
            let mut parts = Vec::new();
            match read.kind {
                kind::ALLOCATE => {
                    self.client = Some(from);
                    parts.push((part::RELAYED, turn::address(self.own, read.id)));
                    parts.push((part::LIFETIME, 600_u32.to_be_bytes().to_vec()));
                    // The next request has to ask for a new number, as after some minutes.
                    self.nonce += 1;
                }
                kind::PERMIT => self.allowed.extend(read.address(part::PEER)),
                _ => {}
            }
            (kind::DONE, parts)
        };
        let parts: Vec<_> = parts
            .iter()
            .map(|(kind, value)| (*kind, &value[..]))
            .collect();
        if let Ok(answer) = turn::write(read.kind | what, read.id, &parts, None) {
            let _ = self.front.send_to(&answer, from).await;
        }
    }

    async fn back(&self, bytes: &[u8], from: SocketAddr) {
        let (Some(client), Ok(id)) = (self.client, turn::id()) else {
            return;
        };
        if !self.allowed.iter().any(|peer| peer.ip() == from.ip()) {
            return;
        }
        let parts: [(u16, &[u8]); 2] =
            [(part::PEER, &turn::address(from, id)), (part::DATA, bytes)];
        if let Ok(message) = turn::write(kind::DATA, id, &parts, None) {
            let _ = self.front.send_to(&message, client).await;
        }
    }
}
