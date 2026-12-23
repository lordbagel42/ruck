//! The frames of Chime's signaling socket.
//!
//! The field numbers come from `SignalingProtocol.proto` in Amazon's Chime SDK for JavaScript
//! (Apache-2.0). Only the fields that a call uses are here; the decoder skips the others.

use prost::Message as _;

/// The socket protocol names itself with this subprotocol; the join token is the second one.
pub const SUBPROTOCOL: &str = "_aws_wt_session";
/// The end of the attendee ID and join token of a screen share.
pub const CONTENT: &str = "#content";

const FRAME: u8 = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum Kind {
    Join = 1,
    JoinAck = 2,
    Subscribe = 3,
    SubscribeAck = 4,
    Index = 5,
    Pause = 7,
    Resume = 8,
    Leave = 9,
    LeaveAck = 10,
    Bitrates = 13,
    AudioControl = 16,
    AudioMetadata = 17,
    AudioStreamIdInfo = 18,
    PingPong = 19,
    AudioStatus = 20,
    ClientMetric = 21,
    DataMessage = 22,
    RemoteVideoUpdate = 24,
    Notification = 34,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Frame {
    #[prost(uint64, required, tag = "1")]
    pub timestamp_ms: u64,
    #[prost(enumeration = "Kind", required, tag = "2")]
    pub kind: i32,
    #[prost(message, optional, tag = "3")]
    pub error: Option<Error>,
    #[prost(message, optional, tag = "4")]
    pub join: Option<Join>,
    #[prost(message, optional, tag = "5")]
    pub join_ack: Option<JoinAck>,
    #[prost(message, optional, tag = "6")]
    pub subscribe: Option<Subscribe>,
    #[prost(message, optional, tag = "7")]
    pub subscribe_ack: Option<SubscribeAck>,
    #[prost(message, optional, tag = "8")]
    pub index: Option<Index>,
    #[prost(message, optional, tag = "10")]
    pub pause: Option<PauseResume>,
    #[prost(message, optional, tag = "11")]
    pub leave: Option<Empty>,
    #[prost(message, optional, tag = "12")]
    pub leave_ack: Option<Empty>,
    #[prost(message, optional, tag = "14")]
    pub bitrates: Option<Bitrates>,
    #[prost(message, optional, tag = "17")]
    pub audio_control: Option<AudioControl>,
    #[prost(message, optional, tag = "18")]
    pub audio_metadata: Option<AudioMetadata>,
    #[prost(message, optional, tag = "19")]
    pub audio_streams: Option<AudioStreams>,
    #[prost(message, optional, tag = "20")]
    pub ping_pong: Option<PingPong>,
    #[prost(message, optional, tag = "21")]
    pub audio_status: Option<AudioStatus>,
    #[prost(message, optional, tag = "23")]
    pub data: Option<Data>,
    #[prost(message, optional, tag = "25")]
    pub video_update: Option<VideoUpdate>,
    #[prost(message, optional, tag = "35")]
    pub notification: Option<Notification>,
}

impl Frame {
    /// A frame of this kind, sent now.
    pub fn new(kind: Kind) -> Self {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        Self {
            timestamp_ms: now.map_or(0, |now| now.as_millis() as u64),
            kind: kind as i32,
            ..Default::default()
        }
    }

    pub fn ping(kind: PingKind, id: u32) -> Self {
        Self {
            ping_pong: Some(PingPong {
                kind: kind as i32,
                id,
            }),
            ..Self::new(Kind::PingPong)
        }
    }

    pub fn encode_frame(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(1 + self.encoded_len());
        bytes.push(FRAME);
        // Encoding into a growing buffer cannot run out of room.
        let _ = self.encode(&mut bytes);
        bytes
    }

    /// Reads one socket message. The first byte is the message type, 2 or 5 for a frame.
    pub fn decode_frame(bytes: &[u8]) -> Option<Self> {
        match bytes.split_first()? {
            (2 | &FRAME, rest) => Self::decode(rest).ok(),
            _ => None,
        }
    }
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Empty {}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Error {
    #[prost(uint32, optional, tag = "1")]
    pub status: Option<u32>,
    #[prost(string, optional, tag = "2")]
    pub description: Option<String>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct ClientDetails {
    #[prost(string, optional, tag = "1")]
    pub app_name: Option<String>,
    #[prost(string, optional, tag = "2")]
    pub app_version: Option<String>,
    #[prost(string, optional, tag = "5")]
    pub platform_name: Option<String>,
    #[prost(string, optional, tag = "7")]
    pub client_source: Option<String>,
    #[prost(string, optional, tag = "8")]
    pub sdk_version: Option<String>,
    #[prost(string, optional, tag = "10")]
    pub os_name: Option<String>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Join {
    #[prost(uint32, optional, tag = "1")]
    pub protocol_version: Option<u32>,
    #[prost(uint32, optional, tag = "3")]
    pub flags: Option<u32>,
    #[prost(message, optional, tag = "4")]
    pub client_details: Option<ClientDetails>,
    #[prost(uint64, optional, tag = "6")]
    pub audio_session_id: Option<u64>,
    #[prost(bool, optional, tag = "7")]
    pub wants_compressed_sdp: Option<bool>,
    /// How the server fits the videos to our network. 2 is not at all.
    #[prost(int32, optional, tag = "10")]
    pub adaption: Option<i32>,
    #[prost(int32, repeated, packed = "false", tag = "11")]
    pub adaptions: Vec<i32>,
    /// The server does not ask a shared screen for a whole picture again and again.
    #[prost(bool, optional, tag = "13")]
    pub no_periodic_refresh: Option<bool>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct JoinAck {
    #[prost(message, optional, tag = "1")]
    pub turn: Option<Turn>,
    #[prost(uint32, optional, tag = "2")]
    pub video_subscription_limit: Option<u32>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Turn {
    #[prost(string, optional, tag = "1")]
    pub username: Option<String>,
    #[prost(string, optional, tag = "2")]
    pub password: Option<String>,
    #[prost(uint32, optional, tag = "3")]
    pub ttl: Option<u32>,
    #[prost(string, repeated, tag = "4")]
    pub uris: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum Duplex {
    Rx = 1,
    Tx = 2,
    Both = 3,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum Media {
    Audio = 1,
    Video = 2,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Subscribe {
    #[prost(enumeration = "Duplex", optional, tag = "1")]
    pub duplex: Option<i32>,
    #[prost(message, repeated, tag = "2")]
    pub send: Vec<Stream>,
    /// One stream for each video line of the offer, in order. 0 is a line that receives nothing.
    #[prost(uint32, repeated, packed = "false", tag = "3")]
    pub receive: Vec<u32>,
    #[prost(string, optional, tag = "4")]
    pub offer: Option<String>,
    #[prost(string, optional, tag = "5")]
    pub audio_host: Option<String>,
    #[prost(bool, optional, tag = "6")]
    pub audio_checkin: Option<bool>,
    #[prost(bool, optional, tag = "7")]
    pub audio_muted: Option<bool>,
    #[prost(message, repeated, tag = "9")]
    pub videos: Vec<VideoSubscription>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct SubscribeAck {
    #[prost(enumeration = "Duplex", optional, tag = "1")]
    pub duplex: Option<i32>,
    #[prost(message, repeated, tag = "2")]
    pub allocations: Vec<Allocation>,
    #[prost(string, optional, tag = "3")]
    pub answer: Option<String>,
    #[prost(message, repeated, tag = "4")]
    pub tracks: Vec<Track>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Allocation {
    #[prost(string, optional, tag = "1")]
    pub track_label: Option<String>,
    #[prost(uint32, optional, tag = "2")]
    pub stream_id: Option<u32>,
    #[prost(uint32, optional, tag = "3")]
    pub group_id: Option<u32>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Track {
    #[prost(uint32, optional, tag = "1")]
    pub stream_id: Option<u32>,
    #[prost(uint32, optional, tag = "2")]
    pub ssrc: Option<u32>,
    #[prost(string, optional, tag = "3")]
    pub track_label: Option<String>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Index {
    #[prost(bool, optional, tag = "1")]
    pub at_capacity: Option<bool>,
    #[prost(message, repeated, tag = "2")]
    pub sources: Vec<Stream>,
    #[prost(uint32, repeated, packed = "false", tag = "3")]
    pub paused_at_source: Vec<u32>,
    #[prost(uint32, optional, tag = "4")]
    pub participants: Option<u32>,
    #[prost(int32, repeated, packed = "false", tag = "5")]
    pub codecs: Vec<i32>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Stream {
    #[prost(uint32, optional, tag = "1")]
    pub stream_id: Option<u32>,
    #[prost(uint32, optional, tag = "2")]
    pub framerate: Option<u32>,
    #[prost(uint32, optional, tag = "3")]
    pub max_bitrate_kbps: Option<u32>,
    #[prost(string, optional, tag = "4")]
    pub track_label: Option<String>,
    #[prost(uint32, optional, tag = "6")]
    pub group_id: Option<u32>,
    #[prost(uint32, optional, tag = "7")]
    pub avg_bitrate_bps: Option<u32>,
    #[prost(string, optional, tag = "8")]
    pub attendee_id: Option<String>,
    #[prost(enumeration = "Media", optional, tag = "9")]
    pub media: Option<i32>,
    #[prost(string, optional, tag = "10")]
    pub external_user_id: Option<String>,
    #[prost(uint32, optional, tag = "11")]
    pub width: Option<u32>,
    #[prost(uint32, optional, tag = "12")]
    pub height: Option<u32>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct PauseResume {
    #[prost(uint32, repeated, packed = "false", tag = "1")]
    pub stream_ids: Vec<u32>,
    #[prost(uint32, repeated, packed = "false", tag = "2")]
    pub group_ids: Vec<u32>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Bitrates {
    #[prost(message, repeated, tag = "1")]
    pub bitrates: Vec<Bitrate>,
    #[prost(uint32, optional, tag = "2")]
    pub outgoing: Option<u32>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Bitrate {
    #[prost(uint32, optional, tag = "1")]
    pub stream_id: Option<u32>,
    #[prost(uint32, optional, tag = "2")]
    pub avg_bitrate_bps: Option<u32>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct AudioControl {
    #[prost(bool, optional, tag = "1")]
    pub muted: Option<bool>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct AudioMetadata {
    #[prost(message, repeated, tag = "1")]
    pub states: Vec<AudioState>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct AudioState {
    #[prost(uint32, optional, tag = "1")]
    pub stream_id: Option<u32>,
    /// How far below full scale the voice is, in dB. 0 is the loudest.
    #[prost(uint32, optional, tag = "2")]
    pub volume: Option<u32>,
    #[prost(bool, optional, tag = "3")]
    pub muted: Option<bool>,
    #[prost(uint32, optional, tag = "4")]
    pub signal: Option<u32>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct AudioStreams {
    #[prost(message, repeated, tag = "1")]
    pub streams: Vec<AudioStream>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct AudioStream {
    #[prost(uint32, optional, tag = "1")]
    pub stream_id: Option<u32>,
    #[prost(string, optional, tag = "2")]
    pub attendee_id: Option<String>,
    #[prost(bool, optional, tag = "3")]
    pub muted: Option<bool>,
    #[prost(string, optional, tag = "4")]
    pub external_user_id: Option<String>,
    #[prost(bool, optional, tag = "5")]
    pub dropped: Option<bool>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, prost::Enumeration)]
#[repr(i32)]
pub enum PingKind {
    Ping = 1,
    Pong = 2,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct PingPong {
    #[prost(enumeration = "PingKind", required, tag = "1")]
    pub kind: i32,
    #[prost(uint32, required, tag = "2")]
    pub id: u32,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct AudioStatus {
    #[prost(uint32, optional, tag = "1")]
    pub status: Option<u32>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Data {
    #[prost(message, repeated, tag = "1")]
    pub messages: Vec<DataMessage>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct DataMessage {
    #[prost(string, optional, tag = "1")]
    pub topic: Option<String>,
    #[prost(bytes = "vec", optional, tag = "2")]
    pub data: Option<Vec<u8>>,
    #[prost(uint32, optional, tag = "3")]
    pub lifetime_ms: Option<u32>,
    #[prost(string, optional, tag = "4")]
    pub sender: Option<String>,
    #[prost(int64, optional, tag = "5")]
    pub ingest_time_ns: Option<i64>,
    #[prost(string, optional, tag = "6")]
    pub sender_user: Option<String>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct VideoUpdate {
    #[prost(message, repeated, tag = "1")]
    pub changed: Vec<VideoSubscription>,
    #[prost(string, repeated, tag = "2")]
    pub removed: Vec<String>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct VideoSubscription {
    #[prost(string, required, tag = "1")]
    pub mid: String,
    #[prost(string, optional, tag = "2")]
    pub attendee_id: Option<String>,
    #[prost(uint32, optional, tag = "3")]
    pub stream_id: Option<u32>,
    #[prost(uint32, optional, tag = "4")]
    pub priority: Option<u32>,
    #[prost(uint32, optional, tag = "5")]
    pub target_bitrate_kbps: Option<u32>,
    #[prost(uint32, optional, tag = "6")]
    pub group_id: Option<u32>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub struct Notification {
    #[prost(int32, optional, tag = "1")]
    pub level: Option<i32>,
    #[prost(string, optional, tag = "2")]
    pub message: Option<String>,
}
