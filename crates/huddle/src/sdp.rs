//! Offers and answers in the form that Chime's server and str0m each want.
//!
//! The server gets what Amazon's own client sends it from a browser: lines that are named by their
//! place, and no track on a line that sends nothing. str0m has random names for its lines, so
//! [`Places`] translates them, also in the packets.

use std::{
    collections::HashSet,
    sync::{Arc, Mutex, MutexGuard},
};

use str0m::{
    media::Mid,
    rtp::{Extension, ExtensionSerializer, ExtensionValues},
};

/// The URI and the number of the part of a packet that names its line.
const NAME: (&str, u8) = ("urn:ietf:params:rtp-hdrext:sdes:mid", 4);

/// str0m's names of the lines of a connection, in the order of the offer.
#[derive(Clone, Debug, Default)]
pub struct Places(Arc<Mutex<Vec<Mid>>>);

impl Places {
    fn lock(&self) -> MutexGuard<'_, Vec<Mid>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Each new line of the offer comes after the others.
    pub fn add(&self, mid: Mid) {
        self.lock().push(mid);
    }

    fn name(&self, place: &str) -> Option<Mid> {
        self.lock().get(place.parse::<usize>().ok()?).copied()
    }

    /// The part of a packet that names its line, for str0m's own number of it.
    pub fn extension(&self) -> (u8, Extension) {
        (NAME.1, Extension::with_serializer(NAME.0, self.clone()))
    }
}

impl ExtensionSerializer for Places {
    fn write_to(&self, buffer: &mut [u8], values: &ExtensionValues) -> usize {
        let lines = self.lock();
        let place = lines.iter().position(|mid| Some(*mid) == values.mid);
        let text = place.map(|place| place.to_string()).unwrap_or_default();
        buffer[..text.len()].copy_from_slice(text.as_bytes());
        text.len()
    }

    fn parse_value(&self, bytes: &[u8], values: &mut ExtensionValues) -> bool {
        values.mid = std::str::from_utf8(bytes).ok().and_then(|at| self.name(at));
        values.mid.is_some()
    }

    fn is_video(&self) -> bool {
        true
    }

    fn is_audio(&self) -> bool {
        true
    }
}

/// An offer of str0m as a browser would write it. `version` grows with each offer of a connection.
pub fn offer(ours: &str, version: u32) -> String {
    let (session, media) = parts(ours);
    let bundle: String = (0..media.len()).map(|at| format!(" {at}")).collect();
    let mut streams = String::new();
    let mut rest = Vec::new();
    for (at, lines) in media.into_iter().enumerate() {
        let sends = !lines.contains(&"a=recvonly") && !lines.contains(&"a=inactive");
        for line in lines {
            let track = line.strip_prefix("a=msid:");
            if !sends && (track.is_some() || line.starts_with("a=ssrc")) {
                continue;
            }
            if let Some(track) = track {
                streams.push(' ');
                streams.push_str(track.split(' ').next().unwrap_or_default());
            }
            rest.push(match line.strip_prefix("a=mid:") {
                Some(_) => format!("a=mid:{at}"),
                None => line.to_owned(),
            });
        }
    }
    let session = session.into_iter().map(|line| {
        if line.starts_with("o=") {
            let id = line.split(' ').nth(1).unwrap_or_default();
            format!("o=mozilla-chrome {id} {version} IN IP4 0.0.0.0")
        } else if line.starts_with("a=group:BUNDLE") {
            format!("a=group:BUNDLE{bundle}")
        } else if line.starts_with("a=msid-semantic:") {
            format!("a=msid-semantic: WMS{streams}")
        } else {
            line.to_owned()
        }
    });
    join(session.chain(rest))
}

/// An answer of the server in a form that str0m takes, with str0m's names of the lines.
///
/// Chime repeats a payload type and its lines when a stream has more than one codec setting, which
/// a strict SDP parser refuses. This keeps the first of each.
pub fn answer(theirs: &str, places: &Places) -> String {
    let own = |place: &str| {
        let name = places.name(place);
        name.map_or_else(|| place.to_owned(), |mid| mid.to_string())
    };
    let mut seen = HashSet::new();
    let lines = theirs.lines().filter_map(|line| {
        if line.starts_with("m=") {
            seen.clear();
            let mut types = HashSet::new();
            let parts = line.split(' ').enumerate();
            let kept: Vec<_> = parts
                .filter(|(at, part)| *at < 3 || types.insert(*part))
                .map(|(_, part)| part)
                .collect();
            return Some(kept.join(" "));
        }
        if let Some(place) = line.strip_prefix("a=mid:") {
            return Some(format!("a=mid:{}", own(place)));
        }
        if let Some(bundle) = line.strip_prefix("a=group:BUNDLE") {
            let names = bundle
                .split_whitespace()
                .map(|place| format!(" {}", own(place)));
            return Some(format!("a=group:BUNDLE{}", names.collect::<String>()));
        }
        let repeats = ["a=rtpmap:", "a=fmtp:", "a=rtcp-fb:"]
            .iter()
            .any(|start| line.starts_with(start))
            && !seen.insert(line);
        (!repeats).then(|| line.to_owned())
    });
    join(lines)
}

/// The lines about the whole session, and those of each medium.
fn parts(sdp: &str) -> (Vec<&str>, Vec<Vec<&str>>) {
    let mut session = Vec::new();
    let mut media: Vec<Vec<&str>> = Vec::new();
    for line in sdp.lines() {
        if line.starts_with("m=") {
            media.push(vec![line]);
        } else {
            media.last_mut().unwrap_or(&mut session).push(line);
        }
    }
    (session, media)
}

fn join(lines: impl Iterator<Item = String>) -> String {
    lines.flat_map(|line| [line, "\r\n".to_owned()]).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_offer_names_its_lines_by_place_and_only_the_tracks_that_it_sends() {
        let ours = "v=0\r\no=str0m-0.26.0 77 2 IN IP4 0.0.0.0\r\na=group:BUNDLE xY z0 9\r\n\
            a=msid-semantic: WMS voice face other\r\n\
            m=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=mid:xY\r\na=sendrecv\r\na=msid:voice t1\r\n\
            a=ssrc:5 cname:t1\r\n\
            m=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:z0\r\na=inactive\r\na=msid:face t2\r\n\
            a=ssrc:6 cname:t2\r\na=ssrc-group:FID 6 7\r\n\
            m=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:9\r\na=recvonly\r\na=msid:other t3\r\n";
        assert_eq!(
            super::offer(ours, 3),
            "v=0\r\no=mozilla-chrome 77 3 IN IP4 0.0.0.0\r\na=group:BUNDLE 0 1 2\r\n\
            a=msid-semantic: WMS voice\r\n\
            m=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=mid:0\r\na=sendrecv\r\na=msid:voice t1\r\n\
            a=ssrc:5 cname:t1\r\n\
            m=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:1\r\na=inactive\r\n\
            m=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:2\r\na=recvonly\r\n"
        );
    }

    #[test]
    fn an_answer_gets_the_own_names_back_and_one_of_each_payload_line() {
        let places = super::Places::default();
        // A name of str0m can look like a place.
        for name in ["xY", "2", "1"] {
            places.add(name.into());
        }
        let answer = "v=0\r\na=group:BUNDLE 0 1 2\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=mid:0\r\n\
            a=rtpmap:111 opus/48000/2\r\n\
            m=video 9 UDP/TLS/RTP/SAVPF 96 97 97\r\na=mid:1\r\na=rtpmap:97 rtx/90000\r\n\
            a=rtpmap:97 rtx/90000\r\na=sendonly\r\n\
            m=video 9 UDP/TLS/RTP/SAVPF 96 97\r\na=mid:2\r\na=rtpmap:97 rtx/90000\r\n";
        assert_eq!(
            super::answer(answer, &places),
            "v=0\r\na=group:BUNDLE xY 2 1\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=mid:xY\r\n\
            a=rtpmap:111 opus/48000/2\r\n\
            m=video 9 UDP/TLS/RTP/SAVPF 96 97\r\na=mid:2\r\na=rtpmap:97 rtx/90000\r\n\
            a=sendonly\r\n\
            m=video 9 UDP/TLS/RTP/SAVPF 96 97\r\na=mid:1\r\na=rtpmap:97 rtx/90000\r\n"
        );
    }
}
