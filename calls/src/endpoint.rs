//! One RingRTC call manager with our audio and video, driven by commands
//! and reporting events, like RingRTC's own CallEndpoint for Electron
//! (src/rust/src/electron.rs), which Signal-Desktop uses.

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use ringrtc::common::{CallConfig, CallId, CallMediaType, DeviceId};
use ringrtc::core::call_manager::CallManager;
use ringrtc::core::group_call::{self, GroupId};
use ringrtc::core::signaling;
use ringrtc::lite::http;
use ringrtc::lite::sfu::{DemuxId, UserId};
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

use crate::messages::{AudioDevice, Command, Event, IceServer, Signal};

// What camera video is scaled down to before sending, as in electron.rs.
const MAX_VIDEO_WIDTH: u16 = 960;
const MAX_VIDEO_HEIGHT: u16 = 720;
const MAX_VIDEO_FPS: u8 = 30;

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
        _recipient_id: UserId,
        _message: Vec<u8>,
        _urgency: group_call::SignalingMessageUrgency,
    ) -> ringrtc::common::Result<()> {
        log::warn!("group call messages aren't supported yet");
        Ok(())
    }

    fn send_call_message_to_group(
        &self,
        _group_id: GroupId,
        _message: Vec<u8>,
        _urgency: group_call::SignalingMessageUrgency,
        _recipients_override: HashSet<UserId>,
    ) -> ringrtc::common::Result<()> {
        log::warn!("group call messages aren't supported yet");
        Ok(())
    }

    fn send_call_message_to_adhoc_group(
        &self,
        _message: Vec<u8>,
        _urgency: group_call::SignalingMessageUrgency,
        _expiration: u64,
        _recipients_to_endorsements: HashMap<UserId, Vec<u8>>,
    ) -> ringrtc::common::Result<()> {
        log::warn!("call link messages aren't supported yet");
        Ok(())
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

impl GroupUpdateHandler for Reporter {
    fn handle_group_update(&self, _update: GroupUpdate) -> ringrtc::common::Result<()> {
        Ok(())
    }
}

impl http::Delegate for Reporter {
    fn send_request(&self, request_id: u32, _request: http::Request) {
        log::warn!("HTTP request {request_id} for group calls isn't supported yet");
    }
}

/// Lists devices again when they come and go.
#[derive(Debug)]
struct DeviceObserver;

impl AudioDeviceObserver for DeviceObserver {
    fn output_changed(&self, _devices: Vec<Option<pcf::AudioDevice>>) {}
    fn input_changed(&self, _devices: Vec<Option<pcf::AudioDevice>>) {}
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
            Some(Box::new(DeviceObserver)),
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
        let call_manager = CallManager::new(platform, http::DelegatingClient::new(reporter.clone()))?;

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
        }
        Ok(())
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
