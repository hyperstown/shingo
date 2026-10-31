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

/// A group member as the call server knows them: their ACI as 16 bytes and
/// that ACI encrypted for the group (a UuidCiphertext).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GroupMember {
    pub user_id: ByteBuf,
    pub member_id: ByteBuf,
}

/// What we want to see of someone's video in a group call.
#[derive(Debug, Clone, Deserialize)]
pub struct VideoRequest {
    pub demux_id: u32,
    pub width: u16,
    pub height: u16,
}

/// Someone's device in a group call.
#[derive(Debug, Clone, Serialize)]
pub struct RemoteDevice {
    pub demux_id: u32,
    pub user_id: ByteBuf,
    pub media_keys_received: bool,
    pub audio_muted: Option<bool>,
    pub video_muted: Option<bool>,
    pub presenting: Option<bool>,
    pub sharing_screen: Option<bool>,
    /// When they came, for a stable order, in milliseconds.
    pub added_time: u64,
    /// When they last were the main speaker, 0 if never.
    pub speaker_time: u64,
    pub forwarding_video: Option<bool>,
}

/// Who is in a group call, from the call server.
#[derive(Debug, Clone, Default, Serialize)]
pub struct PeekInfo {
    pub devices: Vec<PeekDevice>,
    /// Who waits for an admin to let them into a call link's call.
    pub pending_devices: Vec<PeekDevice>,
    pub creator: Option<ByteBuf>,
    pub era_id: Option<String>,
    /// The call's id in the call history, derived from the era.
    pub call_id: Option<i64>,
    pub max_devices: Option<u32>,
    /// A call link's, as it is now.
    pub call_link: Option<CallLinkState>,
}

/// A call link as the call server has it.
#[derive(Debug, Clone, Serialize)]
pub struct CallLinkState {
    pub name: String,
    /// "none", "admin_approval" or "unknown".
    pub restrictions: &'static str,
    pub revoked: bool,
    /// When the server drops it, in milliseconds.
    pub expiration: u64,
    /// The key as the server knows it: a new link's gets its epoch.
    pub root_key: ByteBuf,
}

#[derive(Debug, Clone, Serialize)]
pub struct PeekDevice {
    pub demux_id: u32,
    pub user_id: Option<ByteBuf>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AudioLevel {
    pub demux_id: u32,
    pub level: u16,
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
    /// Our ACI as 16 bytes, which group calls need.
    SetSelf {
        uuid: ByteBuf,
    },
    /// A group's call, answered with `group_call_created`.
    CreateGroupCall {
        group_id: ByteBuf,
        sfu_url: String,
    },
    Connect {
        client_id: u32,
    },
    Join {
        client_id: u32,
    },
    Leave {
        client_id: u32,
    },
    Disconnect {
        client_id: u32,
    },
    DeleteGroupCall {
        client_id: u32,
    },
    /// The token from /v2/groups/token, as bytes.
    SetMembershipProof {
        client_id: u32,
        proof: ByteBuf,
    },
    SetGroupMembers {
        client_id: u32,
        members: Vec<GroupMember>,
    },
    SetGroupAudioMuted {
        client_id: u32,
        muted: bool,
    },
    SetGroupVideoMuted {
        client_id: u32,
        muted: bool,
    },
    /// Sharing our screen in a group call.
    SetGroupScreenShare {
        client_id: u32,
        enabled: bool,
    },
    RequestVideo {
        client_id: u32,
        resolutions: Vec<VideoRequest>,
        active_speaker_height: u16,
    },
    /// Rings the group's members, or one of them.
    GroupRing {
        client_id: u32,
        recipient: Option<ByteBuf>,
    },
    /// Stops ringing for a ring we got: declined by us if `declined`, or
    /// turned away as we're `busy` in another call.
    CancelGroupRing {
        group_id: ByteBuf,
        ring_id: i64,
        #[serde(default)]
        declined: bool,
        #[serde(default)]
        busy: bool,
    },
    React {
        client_id: u32,
        value: String,
    },
    RaiseHand {
        client_id: u32,
        raise: bool,
    },
    /// A group call's message from someone (CallMessage.opaque).
    ReceivedCallMessage {
        sender: ByteBuf,
        sender_device: u32,
        local_device: u32,
        data: ByteBuf,
        age_secs: u64,
    },
    /// Who is in a group's call without joining it, answered with
    /// `peek_result`.
    PeekGroupCall {
        request_id: u32,
        sfu_url: String,
        proof: ByteBuf,
        members: Vec<GroupMember>,
    },
    /// What the call server has of a call link, answered with
    /// `call_link_result`. `auth` is the core's presentation.
    ReadCallLink {
        request_id: u32,
        sfu_url: String,
        auth: ByteBuf,
        root_key: ByteBuf,
    },
    /// Makes a new link on the call server with the core's create
    /// presentation, answered with `call_link_result`.
    CreateCallLink {
        request_id: u32,
        sfu_url: String,
        presentation: ByteBuf,
        root_key: ByteBuf,
        admin_key: ByteBuf,
        public_params: ByteBuf,
        restrictions: String,
    },
    /// Renames a link we're the admin of, changes who may join without
    /// asking or revokes it; answered with `call_link_result`.
    UpdateCallLink {
        request_id: u32,
        sfu_url: String,
        auth: ByteBuf,
        root_key: ByteBuf,
        admin_key: ByteBuf,
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        restrictions: Option<String>,
        #[serde(default)]
        revoked: Option<bool>,
    },
    DeleteCallLink {
        request_id: u32,
        sfu_url: String,
        auth: ByteBuf,
        root_key: ByteBuf,
        admin_key: ByteBuf,
    },
    /// A call link's call, answered with `group_call_created` for its
    /// room id; then it goes on like a group's.
    CreateCallLinkCall {
        sfu_url: String,
        endorsement_key: ByteBuf,
        auth: ByteBuf,
        root_key: ByteBuf,
        #[serde(default)]
        admin_key: Option<ByteBuf>,
    },
    PeekCallLinkCall {
        request_id: u32,
        sfu_url: String,
        auth: ByteBuf,
        root_key: ByteBuf,
    },
    /// Lets someone waiting into a call link's call we're the admin of.
    ApproveUser {
        client_id: u32,
        user_id: ByteBuf,
    },
    DenyUser {
        client_id: u32,
        user_id: ByteBuf,
    },
    RemoveClient {
        client_id: u32,
        demux_id: u32,
    },
    /// Removes them and keeps them out.
    BlockClient {
        client_id: u32,
        demux_id: u32,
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
    /// The first of each list is the system's default, as "default (…)".
    AudioDevices {
        inputs: Vec<AudioDevice>,
        outputs: Vec<AudioDevice>,
    },
    /// A device came or went; `list_audio_devices` lists them again.
    AudioDevicesChanged,
    /// The core should send this group call message to someone, as
    /// CallMessage.opaque; `urgent` ones should wake their phone.
    SendCallMessage {
        recipient: ByteBuf,
        message: ByteBuf,
        urgent: bool,
    },
    /// The same to every member of a group, or only to `recipients`.
    SendCallMessageToGroup {
        group_id: ByteBuf,
        message: ByteBuf,
        urgent: bool,
        recipients: Vec<ByteBuf>,
    },
    /// The same to everyone in a call link's call; as Shingo has no
    /// sender keys, to each of them.
    SendCallMessageToAdhocGroup {
        message: ByteBuf,
        urgent: bool,
        recipients: Vec<ByteBuf>,
    },
    GroupCallCreated {
        group_id: ByteBuf,
        client_id: u32,
    },
    /// `state` is missing when the call server answered with `status`;
    /// deleting a link has none either way.
    CallLinkResult {
        request_id: u32,
        status: u16,
        state: Option<CallLinkState>,
    },
    RequestMembershipProof {
        client_id: u32,
    },
    RequestGroupMembers {
        client_id: u32,
    },
    /// "not_connected", "connecting", "connected" or "reconnecting".
    GroupConnectionState {
        client_id: u32,
        state: &'static str,
    },
    /// "not_joined", "joining", "pending" or "joined", with our demux id
    /// once we have one.
    GroupJoinState {
        client_id: u32,
        state: &'static str,
        demux_id: Option<u32>,
    },
    GroupRemoteDevices {
        client_id: u32,
        devices: Vec<RemoteDevice>,
    },
    GroupPeek {
        client_id: u32,
        info: PeekInfo,
    },
    /// `info` is missing when the peek failed with `status`.
    PeekResult {
        request_id: u32,
        status: u16,
        info: Option<PeekInfo>,
    },
    GroupCallEnded {
        client_id: u32,
        reason: String,
    },
    /// Someone rings a group, or that ring is over; `update` is RingRTC's
    /// RingUpdate, like "Requested".
    GroupRing {
        group_id: ByteBuf,
        ring_id: i64,
        sender: ByteBuf,
        update: String,
    },
    GroupAudioLevels {
        client_id: u32,
        captured: u16,
        received: Vec<AudioLevel>,
    },
    GroupReactions {
        client_id: u32,
        reactions: Vec<(u32, String)>,
    },
    GroupRaisedHands {
        client_id: u32,
        demux_ids: Vec<u32>,
    },
    GroupNetworkRoute {
        client_id: u32,
        relayed: bool,
    },
}
