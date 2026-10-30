//! Commands from the UI and events for it, as CBOR maps with a `type`
//! field like the core's. Call ids travel as i64 because Qt's CBOR has no
//! unsigned 64-bit integers; they are the same bits as RingRTC's u64.

use serde::{Deserialize, Serialize};
use serde_bytes::ByteBuf;

/// A 1:1 call's signaling, which the core carries in Signal's CallMessage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Signal {
    Offer {
        video: bool,
        opaque: ByteBuf,
    },
    Answer {
        opaque: ByteBuf,
    },
    Ice {
        candidates: Vec<ByteBuf>,
    },
    /// `hangup_type` is CallMessage.Hangup.Type, `device` the device that
    /// accepted, declined or was busy, if any.
    Hangup {
        hangup_type: i32,
        device: Option<u32>,
    },
    Busy,
}

/// A TURN relay from the chat server's /v2/calling/relays.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IceServer {
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub hostname: String,
    pub urls: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AudioDevice {
    pub name: String,
    pub id: String,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Command {
    /// Calls `peer` (their ACI). An `outgoing_call` event follows with the
    /// call's id, then the UI proceeds with the relays.
    StartCall {
        peer: String,
        video: bool,
        local_device: u32,
    },
    /// Lets a call that started or came in go on, through these relays.
    /// `hide_ip` sends everything through them.
    Proceed {
        call_id: i64,
        ice_servers: Vec<IceServer>,
        hide_ip: bool,
    },
    Accept {
        call_id: i64,
    },
    /// Drops an incoming call without telling the caller, as when it
    /// can't be shown.
    Ignore {
        call_id: i64,
    },
    /// Ends the active call, or declines the one ringing.
    Hangup,
    /// The core sent the last `send_signal`, or failed to.
    MessageSent {
        call_id: i64,
    },
    MessageSendFailed {
        call_id: i64,
    },
    /// Signaling the core received from `peer`. The identity keys are the
    /// 32 bytes without the type byte, as Signal-Desktop passes them
    /// (calling.preload.ts).
    ReceivedSignal {
        peer: String,
        call_id: i64,
        sender_device: u32,
        receiver_device: u32,
        age_secs: u64,
        signal: Signal,
        sender_identity_key: ByteBuf,
        receiver_identity_key: ByteBuf,
    },
    SetAudioEnabled {
        enabled: bool,
    },
    SetVideoEnabled {
        enabled: bool,
    },
    /// Whether the video we send is a screen rather than a camera.
    SetScreenShare {
        enabled: bool,
    },
    ListAudioDevices,
    SetAudioInput {
        index: u16,
    },
    SetAudioOutput {
        index: u16,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    /// The core should send this to `peer`, to `device` only if given, and
    /// answer with `message_sent` or `message_send_failed`.
    SendSignal {
        peer: String,
        call_id: i64,
        device: Option<u32>,
        signal: Signal,
    },
    OutgoingCall {
        peer: String,
        call_id: i64,
    },
    IncomingCall {
        peer: String,
        call_id: i64,
        video: bool,
    },
    /// "ringing", "connecting" or "connected".
    CallState {
        peer: String,
        call_id: i64,
        state: &'static str,
    },
    /// `reason` is RingRTC's CallEndReason, like "RemoteHangup".
    CallEnded {
        peer: String,
        call_id: i64,
        reason: String,
    },
    /// An offer we didn't take: it came while busy, too late or in glare.
    CallRejected {
        peer: String,
        call_id: i64,
        reason: String,
        age_secs: u64,
    },
    /// No more events will come for this call.
    CallConcluded {
        peer: String,
        call_id: i64,
    },
    RemoteAudio {
        peer: String,
        enabled: bool,
    },
    RemoteVideo {
        peer: String,
        enabled: bool,
    },
    RemoteSharingScreen {
        peer: String,
        enabled: bool,
    },
    /// Whether the call goes through a relay rather than directly.
    NetworkRoute {
        peer: String,
        relayed: bool,
    },
    /// 0 to 32767.
    AudioLevels {
        peer: String,
        captured: u16,
        received: u16,
    },
    LowBandwidthForVideo {
        peer: String,
        recovered: bool,
    },
    AudioDevices {
        inputs: Vec<AudioDevice>,
        outputs: Vec<AudioDevice>,
    },
}
