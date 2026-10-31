//! One RingRTC call manager with our audio and video, driven by commands
//! and reporting events, like RingRTC's own CallEndpoint for Electron
//! (src/rust/src/electron.rs), which Signal-Desktop uses.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use ringrtc::common::{CallConfig, CallId, CallMediaType, DeviceId};
use ringrtc::core::call_manager::{CallManager, CreateCallLinkCallParams, CreateGroupCallParams};
use ringrtc::core::group_call::{self, GroupId, RingId};
use ringrtc::core::signaling;
use ringrtc::lite::sfu::{self, DemuxId, UserId};
use ringrtc::lite::{call_links, http};
use ringrtc::native::{
    CallState, CallStateHandler, GroupUpdate, GroupUpdateHandler, NativeCallContext,
    NativePlatform, RejectReason, SignalingSender,
};
use ringrtc::webrtc::media::{
    AudioTrack, VideoFrame, VideoPixelFormat, VideoSink, VideoSource, VideoTrack,
};
use ringrtc::webrtc::peer_connection::AudioLevel;
use ringrtc::webrtc::peer_connection_factory::{
    self as pcf, AudioDeviceObserver, PeerConnectionFactory,
};
use ringrtc::webrtc::peer_connection_observer::NetworkRoute;
use serde_bytes::ByteBuf;

use crate::messages::{
    AudioDevice, AudioLevel as Level, Command, Event, IceServer, PeekDevice, PeekInfo,
    RemoteDevice, Signal,
};

// What camera video is scaled down to before sending, as in electron.rs.
const MAX_VIDEO_WIDTH: u16 = 960;
const MAX_VIDEO_HEIGHT: u16 = 720;
const MAX_VIDEO_FPS: u8 = 30;
const GROUP_CALL_MAX_VIDEO_WIDTH: u16 = 640;
const GROUP_CALL_MAX_VIDEO_HEIGHT: u16 = 480;

// How often the call reports both sides' audio levels.
const AUDIO_LEVELS_INTERVAL: Duration = Duration::from_millis(200);

/// Tells the UI there are events to take; callable from any thread.
pub trait Waker: Send + Sync {
    fn wake(&self);
}

/// Hands RingRTC's callbacks, which come on its own threads, to the UI.
#[derive(Clone)]
struct Reporter {
    sender: Sender<Event>,
    waker: Arc<dyn Waker>,
}

impl Reporter {
    fn send(&self, event: Event) -> ringrtc::common::Result<()> {
        self.sender.send(event)?;
        self.waker.wake();
        Ok(())
    }
}

fn call_id(id: CallId) -> i64 {
    id.as_u64() as i64
}

fn signal(message: signaling::Message) -> Signal {
    match message {
        signaling::Message::Offer(offer) => Signal::Offer {
            video: offer.call_media_type == CallMediaType::Video,
            opaque: ByteBuf::from(offer.opaque),
        },
        signaling::Message::Answer(answer) => Signal::Answer {
            opaque: ByteBuf::from(answer.opaque),
        },
        signaling::Message::Ice(ice) => Signal::Ice {
            candidates: ice
                .candidates
                .into_iter()
                .map(|candidate| ByteBuf::from(candidate.opaque))
                .collect(),
        },
        signaling::Message::Hangup(hangup) => {
            let (hangup_type, device) = hangup.to_type_and_device_id();
            Signal::Hangup {
                hangup_type: hangup_type as i32,
                device,
            }
        }
        signaling::Message::Busy => Signal::Busy,
    }
}

impl SignalingSender for Reporter {
    fn send_signaling(
        &self,
        recipient_id: &str,
        call_id: CallId,
        receiver_device_id: Option<DeviceId>,
        message: signaling::Message,
    ) -> ringrtc::common::Result<()> {
        self.send(Event::SendSignal {
            peer: recipient_id.to_owned(),
            call_id: self::call_id(call_id),
            device: receiver_device_id,
            signal: signal(message),
        })
    }

    fn send_call_message(
        &self,
        recipient_id: UserId,
        message: Vec<u8>,
        urgency: group_call::SignalingMessageUrgency,
    ) -> ringrtc::common::Result<()> {
        self.send(Event::SendCallMessage {
            recipient: ByteBuf::from(recipient_id),
            message: ByteBuf::from(message),
            urgent: urgency == group_call::SignalingMessageUrgency::HandleImmediately,
        })
    }

    fn send_call_message_to_group(
        &self,
        group_id: GroupId,
        message: Vec<u8>,
        urgency: group_call::SignalingMessageUrgency,
        recipients_override: HashSet<UserId>,
    ) -> ringrtc::common::Result<()> {
        self.send(Event::SendCallMessageToGroup {
            group_id: ByteBuf::from(group_id),
            message: ByteBuf::from(message),
            urgent: urgency == group_call::SignalingMessageUrgency::HandleImmediately,
            recipients: recipients_override.into_iter().map(ByteBuf::from).collect(),
        })
    }

    fn send_call_message_to_adhoc_group(
        &self,
        message: Vec<u8>,
        urgency: group_call::SignalingMessageUrgency,
        _expiration: u64,
        recipients_to_endorsements: HashMap<UserId, Vec<u8>>,
    ) -> ringrtc::common::Result<()> {
        self.send(Event::SendCallMessageToAdhocGroup {
            message: ByteBuf::from(message),
            urgent: urgency == group_call::SignalingMessageUrgency::HandleImmediately,
            recipients: recipients_to_endorsements
                .into_keys()
                .map(ByteBuf::from)
                .collect(),
        })
    }
}

impl CallStateHandler for Reporter {
    fn handle_call_state(
        &self,
        remote_peer_id: &str,
        id: CallId,
        state: CallState,
    ) -> ringrtc::common::Result<()> {
        let peer = remote_peer_id.to_owned();
        let call_id = call_id(id);
        self.send(match state {
            CallState::Incoming(media) => Event::IncomingCall {
                peer,
                call_id,
                video: media == CallMediaType::Video,
            },
            CallState::Outgoing(_) => Event::OutgoingCall { peer, call_id },
            CallState::Ringing => Event::CallState {
                peer,
                call_id,
                state: "ringing",
            },
            CallState::Connecting => Event::CallState {
                peer,
                call_id,
                state: "connecting",
            },
            CallState::Connected => Event::CallState {
                peer,
                call_id,
                state: "connected",
            },
            CallState::Ended(reason, _summary) => Event::CallEnded {
                peer,
                call_id,
                reason: format!("{reason:?}"),
            },
            CallState::Rejected(reason) => Event::CallRejected {
                peer,
                call_id,
                age_secs: match reason {
                    RejectReason::ReceivedOfferExpired { age } => age.as_secs(),
                    _ => 0,
                },
                reason: reason.to_string(),
            },
            CallState::Concluded => Event::CallConcluded { peer, call_id },
        })
    }

    fn handle_remote_audio_state(
        &self,
        remote_peer_id: &str,
        enabled: bool,
    ) -> ringrtc::common::Result<()> {
        self.send(Event::RemoteAudio {
            peer: remote_peer_id.to_owned(),
            enabled,
        })
    }

    fn handle_remote_video_state(
        &self,
        remote_peer_id: &str,
        enabled: bool,
    ) -> ringrtc::common::Result<()> {
        self.send(Event::RemoteVideo {
            peer: remote_peer_id.to_owned(),
            enabled,
        })
    }

    fn handle_remote_sharing_screen(
        &self,
        remote_peer_id: &str,
        enabled: bool,
    ) -> ringrtc::common::Result<()> {
        self.send(Event::RemoteSharingScreen {
            peer: remote_peer_id.to_owned(),
            enabled,
        })
    }

    fn handle_network_route(
        &self,
        remote_peer_id: &str,
        route: NetworkRoute,
    ) -> ringrtc::common::Result<()> {
        self.send(Event::NetworkRoute {
            peer: remote_peer_id.to_owned(),
            relayed: route.local_relayed || route.remote_relayed,
        })
    }

    fn handle_audio_levels(
        &self,
        remote_peer_id: &str,
        captured_level: AudioLevel,
        received_level: AudioLevel,
    ) -> ringrtc::common::Result<()> {
        self.send(Event::AudioLevels {
            peer: remote_peer_id.to_owned(),
            captured: captured_level,
            received: received_level,
        })
    }

    fn handle_low_bandwidth_for_video(
        &self,
        remote_peer_id: &str,
        recovered: bool,
    ) -> ringrtc::common::Result<()> {
        self.send(Event::LowBandwidthForVideo {
            peer: remote_peer_id.to_owned(),
            recovered,
        })
    }
}

fn peek_info(info: sfu::PeekInfo) -> PeekInfo {
    let device = |device: sfu::PeekDeviceInfo| PeekDevice {
        demux_id: device.demux_id,
        user_id: device.user_id.map(ByteBuf::from),
    };
    PeekInfo {
        call_id: info
            .era_id
            .as_deref()
            .map(|era| i64::from(RingId::from_era_id(era))),
        devices: info.devices.into_iter().map(device).collect(),
        pending_devices: info.pending_devices.into_iter().map(device).collect(),
        creator: info.creator.map(ByteBuf::from),
        era_id: info.era_id,
        max_devices: info.max_devices,
        call_link: info.call_link_state.map(crate::links::state),
    }
}

impl GroupUpdateHandler for Reporter {
    fn handle_group_update(&self, update: GroupUpdate) -> ringrtc::common::Result<()> {
        use group_call::{ConnectionState, JoinState};
        let event = match update {
            GroupUpdate::RequestMembershipProof(client_id) => {
                Event::RequestMembershipProof { client_id }
            }
            GroupUpdate::RequestGroupMembers(client_id) => Event::RequestGroupMembers { client_id },
            GroupUpdate::ConnectionStateChanged(client_id, state) => Event::GroupConnectionState {
                client_id,
                state: match state {
                    ConnectionState::NotConnected => "not_connected",
                    ConnectionState::Connecting => "connecting",
                    ConnectionState::Connected => "connected",
                    ConnectionState::Reconnecting => "reconnecting",
                },
            },
            GroupUpdate::JoinStateChanged(client_id, state) => {
                let (state, demux_id) = match state {
                    JoinState::NotJoined(_) => ("not_joined", None),
                    JoinState::Joining => ("joining", None),
                    JoinState::Pending(demux_id) => ("pending", Some(demux_id)),
                    JoinState::Joined(demux_id) => ("joined", Some(demux_id)),
                };
                Event::GroupJoinState {
                    client_id,
                    state,
                    demux_id,
                }
            }
            GroupUpdate::RemoteDeviceStatesChanged(client_id, states) => {
                Event::GroupRemoteDevices {
                    client_id,
                    devices: states
                        .iter()
                        .map(|state| RemoteDevice {
                            demux_id: state.demux_id,
                            user_id: ByteBuf::from(state.user_id.clone()),
                            media_keys_received: state.media_keys_received,
                            audio_muted: state.heartbeat_state.audio_muted,
                            video_muted: state.heartbeat_state.video_muted,
                            presenting: state.heartbeat_state.presenting,
                            sharing_screen: state.heartbeat_state.sharing_screen,
                            added_time: state.added_time_as_unix_millis(),
                            speaker_time: state.speaker_time_as_unix_millis(),
                            forwarding_video: state.forwarding_video,
                        })
                        .collect(),
                }
            }
            GroupUpdate::PeekChanged {
                client_id,
                peek_info: info,
            } => Event::GroupPeek {
                client_id,
                info: peek_info(info),
            },
            GroupUpdate::PeekResult {
                request_id,
                peek_result,
            } => match peek_result {
                Ok(info) => Event::PeekResult {
                    request_id,
                    status: 200,
                    info: Some(peek_info(info)),
                },
                Err(status) => Event::PeekResult {
                    request_id,
                    status: status.code,
                    info: None,
                },
            },
            GroupUpdate::Ended(client_id, reason, _summary) => Event::GroupCallEnded {
                client_id,
                reason: format!("{reason:?}"),
            },
            GroupUpdate::Ring {
                group_id,
                ring_id,
                sender_id,
                update,
            } => Event::GroupRing {
                group_id: ByteBuf::from(group_id),
                ring_id: i64::from(ring_id),
                sender: ByteBuf::from(sender_id),
                update: format!("{update:?}"),
            },
            GroupUpdate::AudioLevels(client_id, captured, received) => Event::GroupAudioLevels {
                client_id,
                captured,
                received: received
                    .into_iter()
                    .map(|level| Level {
                        demux_id: level.demux_id,
                        level: level.level,
                    })
                    .collect(),
            },
            GroupUpdate::NetworkRouteChanged(client_id, route) => Event::GroupNetworkRoute {
                client_id,
                relayed: route.local_relayed || route.remote_relayed,
            },
            GroupUpdate::Reactions(client_id, reactions) => Event::GroupReactions {
                client_id,
                reactions: reactions
                    .into_iter()
                    .map(|reaction| (reaction.demux_id, reaction.value))
                    .collect(),
            },
            GroupUpdate::RaisedHands(client_id, demux_ids) => Event::GroupRaisedHands {
                client_id,
                demux_ids,
            },
            _ => return Ok(()),
        };
        self.send(event)
    }
}

/// Tells the UI to list devices again when they come and go.
struct DeviceObserver {
    reporter: Reporter,
}

impl std::fmt::Debug for DeviceObserver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DeviceObserver")
    }
}

impl AudioDeviceObserver for DeviceObserver {
    fn output_changed(&self, _devices: Vec<Option<pcf::AudioDevice>>) {
        let _ = self.reporter.send(Event::AudioDevicesChanged);
    }
    fn input_changed(&self, _devices: Vec<Option<pcf::AudioDevice>>) {
        let _ = self.reporter.send(Event::AudioDevicesChanged);
    }
}

/// The newest frame from each remote video, until the UI takes it.
#[derive(Clone, Default)]
struct LastFrames {
    frames: Arc<Mutex<HashMap<DemuxId, VideoFrame>>>,
}

impl VideoSink for LastFrames {
    fn on_video_frame(&self, demux_id: DemuxId, frame: VideoFrame) {
        self.frames.lock().unwrap().insert(demux_id, frame);
    }

    fn box_clone(&self) -> Box<dyn VideoSink> {
        Box::new(self.clone())
    }
}

impl LastFrames {
    fn take(&self, demux_id: DemuxId) -> Option<VideoFrame> {
        self.frames.lock().unwrap().remove(&demux_id)
    }

    fn clear(&self) {
        self.frames.lock().unwrap().clear();
    }
}

pub struct Endpoint {
    call_manager: CallManager<NativePlatform>,
    events: Receiver<Event>,
    reporter: Reporter,
    audio_track: AudioTrack,
    video_source: VideoSource,
    video_track: VideoTrack,
    incoming_video: LastFrames,
    factory: PeerConnectionFactory,
}

impl Endpoint {
    pub fn new(waker: Arc<dyn Waker>) -> Result<Self> {
        let (sender, events) = channel();
        let reporter = Reporter { sender, waker };

        let factory = PeerConnectionFactory::new(
            &pcf::AudioConfig::default(),
            false,
            "",
            Some(Box::new(DeviceObserver {
                reporter: reporter.clone(),
            })),
        )?;
        let audio_track = factory.create_outgoing_audio_track()?;
        audio_track.set_enabled(false);
        let video_source = factory.create_outgoing_video_source()?;
        let video_track = factory.create_outgoing_video_track(&video_source)?;
        video_track.set_enabled(false);
        log::info!("calls use the {:?} audio backend", factory.audio_backend());

        let platform = NativePlatform::new(
            factory.clone(),
            Box::new(reporter.clone()),
            false,
            Box::new(reporter.clone()),
            Box::new(reporter.clone()),
        );
        let (requests, http_requests) = crate::http::requests();
        let call_manager = CallManager::new(platform, http::DelegatingClient::new(requests))?;
        crate::http::start(call_manager.clone(), http_requests);

        Ok(Self {
            call_manager,
            events,
            reporter,
            audio_track,
            video_source,
            video_track,
            incoming_video: LastFrames::default(),
            factory,
        })
    }

    pub fn take_events(&self) -> Vec<Event> {
        self.events.try_iter().collect()
    }

    pub fn handle(&mut self, command: Command) -> Result<()> {
        match command {
            Command::StartCall {
                peer,
                video,
                local_device,
            } => {
                let media = if video {
                    CallMediaType::Video
                } else {
                    CallMediaType::Audio
                };
                self.call_manager
                    .create_outgoing_call(peer, CallId::random(), media, local_device);
            }
            Command::Proceed {
                call_id,
                ice_servers,
                hide_ip,
            } => self.proceed(call_id, ice_servers, hide_ip),
            Command::Accept { call_id } => self.call_manager.accept_call(id(call_id)),
            Command::Ignore { call_id } => self.call_manager.drop_call(id(call_id)),
            Command::Hangup => self.call_manager.hangup(),
            Command::MessageSent { call_id } => self.call_manager.message_sent(id(call_id)),
            Command::MessageSendFailed { call_id } => {
                self.call_manager.message_send_failure(id(call_id))
            }
            Command::ReceivedSignal {
                peer,
                call_id,
                sender_device,
                receiver_device,
                age_secs,
                signal,
                sender_identity_key,
                receiver_identity_key,
            } => self.received(
                peer,
                id(call_id),
                sender_device,
                receiver_device,
                Duration::from_secs(age_secs),
                signal,
                sender_identity_key.into_vec(),
                receiver_identity_key.into_vec(),
            )?,
            Command::SetAudioEnabled { enabled } => {
                self.audio_track.set_enabled(enabled);
                // Before the call connects there's no one to tell yet.
                if let Ok(mut connection) = self.call_manager.active_connection() {
                    connection.update_sender_status(signaling::SenderStatus {
                        audio_enabled: Some(enabled),
                        ..Default::default()
                    })?;
                }
            }
            Command::SetVideoEnabled { enabled } => {
                self.video_track.set_enabled(enabled);
                if let Ok(mut connection) = self.call_manager.active_connection() {
                    connection.update_sender_status(signaling::SenderStatus {
                        video_enabled: Some(enabled),
                        ..Default::default()
                    })?;
                }
            }
            Command::SetScreenShare { enabled } => {
                self.video_track.set_content_hint(enabled);
                let (width, height, fps) = if enabled {
                    (0, 0, 0)
                } else {
                    (MAX_VIDEO_WIDTH, MAX_VIDEO_HEIGHT, MAX_VIDEO_FPS)
                };
                self.video_source.adapt_output_format(width, height, fps);
                if let Ok(mut connection) = self.call_manager.active_connection() {
                    connection.send_is_screenshare_update(enabled)?;
                }
            }
            Command::ListAudioDevices => {
                let list = |devices: Vec<pcf::AudioDevice>| {
                    devices
                        .into_iter()
                        .map(|device| AudioDevice {
                            name: device.name,
                            id: device.unique_id,
                        })
                        .collect()
                };
                let inputs = list(self.factory.get_audio_recording_devices()?);
                let outputs = list(self.factory.get_audio_playout_devices()?);
                self.reporter.send(Event::AudioDevices { inputs, outputs })?;
            }
            Command::SetAudioInput { index } => {
                self.factory.set_audio_recording_device(index.into())?;
            }
            Command::SetAudioOutput { index } => {
                self.factory.set_audio_playout_device(index.into())?;
            }
            command => self.handle_group(command)?,
        }
        Ok(())
    }

    /// Call links on the call server, like electron.rs's.
    fn handle_link(&mut self, command: Command) -> Result<()> {
        let reporter = self.reporter.clone();
        let answer = move |request_id: u32| {
            let reporter = reporter.clone();
            Box::new(move |result| {
                let (status, state) = crate::links::result(result);
                let _ = reporter.send(Event::CallLinkResult {
                    request_id,
                    status,
                    state,
                });
            })
        };
        let invalid = |request_id: u32| {
            self.reporter.send(Event::CallLinkResult {
                request_id,
                status: http::ResponseStatus::CALL_LINK_INVALID.code,
                state: None,
            })
        };
        let client = self.call_manager.http_client();
        match command {
            Command::ReadCallLink {
                request_id,
                sfu_url,
                auth,
                root_key,
            } => match crate::links::root_key(&root_key) {
                Some(root_key) => call_links::read_call_link(
                    client,
                    &sfu_url,
                    root_key,
                    &auth,
                    answer(request_id),
                ),
                None => invalid(request_id)?,
            },
            Command::CreateCallLink {
                request_id,
                sfu_url,
                presentation,
                root_key,
                admin_key,
                public_params,
                restrictions,
            } => match crate::links::root_key(&root_key) {
                Some(root_key) => call_links::create_call_link(
                    client,
                    &sfu_url,
                    root_key,
                    &presentation,
                    &admin_key,
                    &public_params,
                    crate::links::restrictions(&restrictions),
                    answer(request_id),
                ),
                None => invalid(request_id)?,
            },
            Command::UpdateCallLink {
                request_id,
                sfu_url,
                auth,
                root_key,
                admin_key,
                name,
                restrictions,
                revoked,
            } => match crate::links::root_key(&root_key) {
                Some(root_key) => {
                    let encrypted_name = name.map(|name| {
                        if name.is_empty() {
                            Vec::new()
                        } else {
                            root_key.encrypt(
                                name.as_bytes(),
                                rand::rand_core::UnwrapErr(rand::rngs::SysRng),
                            )
                        }
                    });
                    call_links::update_call_link(
                        client,
                        &sfu_url,
                        root_key,
                        &auth,
                        &call_links::CallLinkUpdateRequest {
                            admin_passkey: &admin_key,
                            encrypted_name: encrypted_name.as_deref(),
                            restrictions: restrictions
                                .as_deref()
                                .and_then(crate::links::restrictions),
                            revoked,
                        },
                        answer(request_id),
                    )
                }
                None => invalid(request_id)?,
            },
            Command::DeleteCallLink {
                request_id,
                sfu_url,
                auth,
                root_key,
                admin_key,
            } => match crate::links::root_key(&root_key) {
                Some(root_key) => {
                    let reporter = self.reporter.clone();
                    call_links::delete_call_link(
                        client,
                        &sfu_url,
                        root_key,
                        &auth,
                        &call_links::CallLinkDeleteRequest {
                            admin_passkey: &admin_key,
                        },
                        Box::new(move |result| {
                            let _ = reporter.send(Event::CallLinkResult {
                                request_id,
                                status: result.map_or_else(|status| status.code, |_| 200),
                                state: None,
                            });
                        }),
                    )
                }
                None => invalid(request_id)?,
            },
            Command::PeekCallLinkCall {
                request_id,
                sfu_url,
                auth,
                root_key,
            } => {
                let Some(root_key) = crate::links::root_key(&root_key) else {
                    return Ok(self.reporter.send(Event::PeekResult {
                        request_id,
                        status: http::ResponseStatus::CALL_LINK_INVALID.code,
                        info: None,
                    })?);
                };
                let reporter = self.reporter.clone();
                sfu::peek(
                    client,
                    &sfu_url,
                    sfu::PeekArgs {
                        room_id_header: None,
                        auth_header: call_links::auth_header_from_auth_credential(&auth),
                        member_resolver: Arc::new(call_links::CallLinkMemberResolver::from(
                            &root_key,
                        )),
                        call_link_root_key: Some(root_key),
                    },
                    Box::new(move |result| {
                        let _ = reporter.send(match result {
                            Ok(info) => Event::PeekResult {
                                request_id,
                                status: 200,
                                info: Some(peek_info(info)),
                            },
                            Err(status) => Event::PeekResult {
                                request_id,
                                status: status.code,
                                info: None,
                            },
                        });
                    }),
                );
            }
            Command::CreateCallLinkCall {
                sfu_url,
                endorsement_key,
                auth,
                root_key,
                admin_key,
            } => {
                let Some(root_key) = crate::links::root_key(&root_key) else {
                    anyhow::bail!("can't join a call link with a malformed key");
                };
                self.video_source.adapt_output_format(
                    GROUP_CALL_MAX_VIDEO_WIDTH,
                    GROUP_CALL_MAX_VIDEO_HEIGHT,
                    MAX_VIDEO_FPS,
                );
                let client_id =
                    self.call_manager
                        .create_call_link_call_client(CreateCallLinkCallParams {
                            sfu_url,
                            endorsement_public_key: &endorsement_key,
                            auth_presentation: &auth,
                            root_key,
                            admin_passkey: admin_key.map(ByteBuf::into_vec),
                            hkdf_extra_info: Vec::new(),
                            audio_levels_interval: Some(AUDIO_LEVELS_INTERVAL),
                            dred_duration: 0,
                            svc_config: None,
                            peer_connection_factory: Some(self.factory.clone()),
                            outgoing_audio_track: self.audio_track.clone(),
                            outgoing_video_track: self.video_track.clone(),
                            incoming_video_sink: Some(Box::new(self.incoming_video.clone())),
                        })?;
                self.reporter.send(Event::GroupCallCreated {
                    group_id: ByteBuf::from(root_key.derive_room_id()),
                    client_id,
                })?;
            }
            Command::ApproveUser { client_id, user_id } => {
                self.call_manager.approve_user(client_id, user_id.into_vec())
            }
            Command::DenyUser { client_id, user_id } => {
                self.call_manager.deny_user(client_id, user_id.into_vec())
            }
            Command::RemoveClient {
                client_id,
                demux_id,
            } => self.call_manager.remove_client(client_id, demux_id),
            Command::BlockClient {
                client_id,
                demux_id,
            } => self.call_manager.block_client(client_id, demux_id),
            _ => unreachable!("only call link commands come here"),
        }
        Ok(())
    }

    /// Group calls and call links, after RingRTC's Electron endpoint.
    fn handle_group(&mut self, command: Command) -> Result<()> {
        let cm = &mut self.call_manager;
        match command {
            Command::SetSelf { uuid } => cm.set_self_uuid(uuid.into_vec())?,
            Command::CreateGroupCall { group_id, sfu_url } => {
                self.video_source.adapt_output_format(
                    GROUP_CALL_MAX_VIDEO_WIDTH,
                    GROUP_CALL_MAX_VIDEO_HEIGHT,
                    MAX_VIDEO_FPS,
                );
                let client_id = cm.create_group_call_client(CreateGroupCallParams {
                    group_id: group_id.to_vec(),
                    sfu_url,
                    hkdf_extra_info: Vec::new(),
                    audio_levels_interval: Some(AUDIO_LEVELS_INTERVAL),
                    dred_duration: 0,
                    svc_config: None,
                    peer_connection_factory: Some(self.factory.clone()),
                    outgoing_audio_track: self.audio_track.clone(),
                    outgoing_video_track: self.video_track.clone(),
                    incoming_video_sink: Some(Box::new(self.incoming_video.clone())),
                })?;
                self.reporter.send(Event::GroupCallCreated {
                    group_id,
                    client_id,
                })?;
            }
            Command::Connect { client_id } => cm.connect(client_id),
            Command::Join { client_id } => {
                self.video_track.set_content_hint(false);
                cm.join(client_id);
            }
            Command::Leave { client_id } => {
                self.stop_sending();
                self.call_manager.leave(client_id);
            }
            Command::Disconnect { client_id } => {
                self.stop_sending();
                self.call_manager.disconnect(client_id);
            }
            Command::DeleteGroupCall { client_id } => {
                cm.delete_group_call_client(client_id);
                self.incoming_video.clear();
            }
            Command::SetMembershipProof { client_id, proof } => {
                cm.set_membership_proof(client_id, proof.into_vec())
            }
            Command::SetGroupMembers { client_id, members } => cm.set_group_members(
                client_id,
                members
                    .into_iter()
                    .map(|member| sfu::GroupMember {
                        user_id: member.user_id.into_vec(),
                        member_id: member.member_id.into_vec(),
                    })
                    .collect(),
            ),
            Command::SetGroupAudioMuted { client_id, muted } => {
                self.audio_track.set_enabled(!muted);
                self.call_manager.set_outgoing_audio_muted(client_id, muted);
            }
            Command::SetGroupVideoMuted { client_id, muted } => {
                self.video_track.set_enabled(!muted);
                self.call_manager.set_outgoing_video_muted(client_id, muted);
            }
            Command::SetGroupScreenShare { client_id, enabled } => {
                cm.reconfigure_video_encoder_for_screenshare(
                    client_id,
                    self.video_track.clone(),
                    enabled,
                );
                let (width, height, fps) = if enabled {
                    (0, 0, 0)
                } else {
                    (
                        GROUP_CALL_MAX_VIDEO_WIDTH,
                        GROUP_CALL_MAX_VIDEO_HEIGHT,
                        MAX_VIDEO_FPS,
                    )
                };
                self.video_source.adapt_output_format(width, height, fps);
                let cm = &mut self.call_manager;
                cm.set_sharing_screen(client_id, enabled);
                cm.set_presenting(client_id, enabled);
            }
            Command::RequestVideo {
                client_id,
                resolutions,
                active_speaker_height,
            } => cm.request_video(
                client_id,
                resolutions
                    .into_iter()
                    .map(|request| group_call::VideoRequest {
                        demux_id: request.demux_id,
                        width: request.width,
                        height: request.height,
                        framerate: None,
                    })
                    .collect(),
                active_speaker_height,
            ),
            Command::GroupRing {
                client_id,
                recipient,
            } => cm.group_ring(client_id, recipient.map(ByteBuf::into_vec)),
            Command::CancelGroupRing {
                group_id,
                ring_id,
                declined,
                busy,
            } => cm.cancel_group_ring(
                group_id.into_vec(),
                RingId::from(ring_id),
                if declined {
                    Some(group_call::RingCancelReason::DeclinedByUser)
                } else if busy {
                    Some(group_call::RingCancelReason::Busy)
                } else {
                    None
                },
            )?,
            Command::React { client_id, value } => cm.react(client_id, value),
            Command::RaiseHand { client_id, raise } => cm.raise_hand(client_id, raise),
            Command::ReceivedCallMessage {
                sender,
                sender_device,
                local_device,
                data,
                age_secs,
            } => cm.received_call_message(
                sender.into_vec(),
                sender_device,
                local_device,
                data.into_vec(),
                Duration::from_secs(age_secs),
            ),
            Command::PeekGroupCall {
                request_id,
                sfu_url,
                proof,
                members,
            } => cm.peek_group_call(
                request_id,
                sfu_url,
                proof.into_vec(),
                members
                    .into_iter()
                    .map(|member| sfu::GroupMember {
                        user_id: member.user_id.into_vec(),
                        member_id: member.member_id.into_vec(),
                    })
                    .collect(),
            ),
            command => self.handle_link(command)?,
        }
        Ok(())
    }

    /// Leaving a group call stops sending at once, like electron.rs.
    fn stop_sending(&self) {
        self.audio_track.set_enabled(false);
        self.video_track.set_enabled(false);
        self.video_track.set_content_hint(false);
    }

    fn proceed(&mut self, call_id: i64, ice_servers: Vec<IceServer>, hide_ip: bool) {
        let ice_servers = ice_servers
            .into_iter()
            .map(|server| {
                pcf::IceServer::new(server.username, server.password, server.hostname, server.urls)
            })
            .collect();
        let context = NativeCallContext::new(
            hide_ip,
            ice_servers,
            self.audio_track.clone(),
            self.video_track.clone(),
            Box::new(self.incoming_video.clone()),
        );
        self.video_track.set_content_hint(false);
        self.incoming_video.clear();
        self.video_source
            .adapt_output_format(MAX_VIDEO_WIDTH, MAX_VIDEO_HEIGHT, MAX_VIDEO_FPS);
        self.call_manager.proceed(
            id(call_id),
            context,
            CallConfig::default(),
            Some(AUDIO_LEVELS_INTERVAL),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn received(
        &mut self,
        peer: String,
        call_id: CallId,
        sender_device: DeviceId,
        receiver_device: DeviceId,
        age: Duration,
        signal: Signal,
        sender_identity_key: Vec<u8>,
        receiver_identity_key: Vec<u8>,
    ) -> Result<()> {
        match signal {
            Signal::Offer { video, opaque } => {
                let media = if video {
                    CallMediaType::Video
                } else {
                    CallMediaType::Audio
                };
                self.call_manager.received_offer(
                    peer,
                    call_id,
                    signaling::ReceivedOffer {
                        offer: signaling::Offer::new(media, opaque.into_vec())?,
                        age,
                        sender_device_id: sender_device,
                        receiver_device_id: receiver_device,
                        sender_identity_key,
                        receiver_identity_key,
                    },
                );
            }
            Signal::Answer { opaque } => self.call_manager.received_answer(
                peer,
                call_id,
                signaling::ReceivedAnswer {
                    answer: signaling::Answer::new(opaque.into_vec())?,
                    sender_device_id: sender_device,
                    sender_identity_key,
                    receiver_identity_key,
                },
            ),
            Signal::Ice { candidates } => self.call_manager.received_ice(
                peer,
                call_id,
                signaling::ReceivedIce {
                    ice: signaling::Ice {
                        candidates: candidates
                            .into_iter()
                            .map(|opaque| signaling::IceCandidate::new(opaque.into_vec()))
                            .collect(),
                    },
                    sender_device_id: sender_device,
                },
            ),
            Signal::Hangup {
                hangup_type,
                device,
            } => {
                let hangup_type = signaling::HangupType::from_i32(hangup_type)
                    .unwrap_or(signaling::HangupType::Normal);
                // Like the apps, a missing device is 0 (signaling.rs).
                let hangup =
                    signaling::Hangup::from_type_and_device_id(hangup_type, device.unwrap_or(0));
                self.call_manager.received_hangup(
                    peer,
                    call_id,
                    signaling::ReceivedHangup {
                        hangup,
                        sender_device_id: sender_device,
                    },
                );
            }
            Signal::Busy => self.call_manager.received_busy(
                peer,
                call_id,
                signaling::ReceivedBusy {
                    sender_device_id: sender_device,
                },
            ),
        }
        Ok(())
    }

    /// Sends a frame of RGBA from our camera or screen.
    pub fn send_video_frame(&self, width: u32, height: u32, rgba: &[u8]) {
        self.video_source.push_frame(VideoFrame::copy_from_slice(
            width,
            height,
            VideoPixelFormat::Rgba,
            rgba,
        ));
    }

    /// The newest remote frame as RGBA into `rgba`, with its size, if
    /// there is one and it fits.
    pub fn receive_video_frame(&self, demux_id: DemuxId, rgba: &mut [u8]) -> Option<(u32, u32)> {
        let frame = self.incoming_video.take(demux_id)?.apply_rotation();
        let size = frame.width() as usize * frame.height() as usize * 4;
        if size > rgba.len() || !frame.to_rgba(&mut rgba[..size]) {
            return None;
        }
        Some((frame.width(), frame.height()))
    }
}

fn id(call_id: i64) -> CallId {
    CallId::new(call_id as u64)
}
