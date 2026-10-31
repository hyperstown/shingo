use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_bytes::ByteBuf;

use crate::endpoint::{Endpoint, Waker};
use crate::messages::{Command, Event, Signal};

struct NoWaker;

impl Waker for NoWaker {
    fn wake(&self) {}
}

struct Side {
    name: &'static str,
    identity_key: [u8; 32],
    endpoint: Endpoint,
    states: Vec<String>,
    frames: usize,
    frame_size: Option<(u32, u32)>,
}

impl Side {
    fn new(name: &'static str, key: u8) -> Self {
        Self {
            name,
            identity_key: [key; 32],
            endpoint: Endpoint::new(Arc::new(NoWaker)).expect("WebRTC starts"),
            states: Vec::new(),
            frames: 0,
            frame_size: None,
        }
    }

    fn handle(&mut self, command: Command) {
        self.endpoint.handle(command).expect("command works");
    }
}

/// Hands one side's signaling to the other and records what it reports.
fn pump(from: &mut Side, to: &mut Side, buffer: &mut [u8]) {
    for event in from.endpoint.take_events() {
        match event {
            Event::SendSignal {
                call_id, signal, ..
            } => {
                from.handle(Command::MessageSent { call_id });
                to.handle(Command::ReceivedSignal {
                    peer: from.name.to_owned(),
                    call_id,
                    sender_device: 1,
                    receiver_device: 1,
                    age_secs: 0,
                    signal,
                    sender_identity_key: ByteBuf::from(from.identity_key.to_vec()),
                    receiver_identity_key: ByteBuf::from(to.identity_key.to_vec()),
                });
            }
            Event::OutgoingCall { call_id, .. } | Event::IncomingCall { call_id, .. } => {
                from.states.push("started".to_owned());
                from.handle(Command::Proceed {
                    call_id,
                    ice_servers: Vec::new(),
                    hide_ip: false,
                });
            }
            Event::CallState { call_id, state, .. } => {
                from.states.push(state.to_owned());
                if state == "ringing" && from.name == "bob" {
                    from.handle(Command::Accept { call_id });
                }
            }
            Event::CallEnded { reason, .. } => from.states.push(reason),
            _ => {}
        }
    }
    if let Some(size) = from.endpoint.receive_video_frame(0, buffer) {
        from.frames += 1;
        from.frame_size = Some(size);
    }
}

/// Passes signaling both ways until `done` holds.
fn run(a: &mut Side, b: &mut Side, done: impl Fn(&Side, &Side) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut buffer = vec![0u8; 1920 * 1080 * 4];
    loop {
        pump(a, b, &mut buffer);
        pump(b, a, &mut buffer);
        if done(a, b) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out: {} {:?} / {} {:?}",
            a.name,
            a.states,
            b.name,
            b.states
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn calls_connect_carry_video_and_hang_up() {
    let _ = env_logger::builder().is_test(true).try_init();
    let mut alice = Side::new("alice", 1);
    let mut bob = Side::new("bob", 2);

    alice.handle(Command::StartCall {
        peer: "bob".to_owned(),
        video: true,
        local_device: 1,
    });
    run(&mut bob, &mut alice, |bob, alice| {
        bob.states.contains(&"connected".to_owned())
            && alice.states.contains(&"connected".to_owned())
    });

    // Alice turns her camera on; Bob should see it.
    alice.handle(Command::SetVideoEnabled { enabled: true });
    let frame = vec![0x80u8; 640 * 480 * 4];
    let deadline = Instant::now() + Duration::from_secs(10);
    while bob.frames < 5 {
        assert!(Instant::now() < deadline, "no video: {:?}", bob.states);
        alice.endpoint.send_video_frame(640, 480, &frame);
        run(&mut alice, &mut bob, |_, _| true);
        std::thread::sleep(Duration::from_millis(33));
    }
    assert_eq!(bob.frame_size, Some((640, 480)));

    alice.handle(Command::Hangup);
    run(&mut alice, &mut bob, |alice, bob| {
        alice.states.contains(&"LocalHangup".to_owned())
            && bob.states.contains(&"RemoteHangup".to_owned())
    });
}

#[test]
fn signals_survive_cbor() {
    let signal = Signal::Hangup {
        hangup_type: 1,
        device: Some(3),
    };
    let mut bytes = Vec::new();
    ciborium::into_writer(&signal, &mut bytes).unwrap();
    let back: Signal = ciborium::from_reader(bytes.as_slice()).unwrap();
    assert_eq!(back, signal);
}

#[test]
fn call_link_keys_go_through_their_links() {
    use crate::links::{Query, answer};
    let made = answer(Query::GenerateCallLink);
    assert_eq!(made.admin_key.as_ref().map(|key| key.len()), Some(16));
    let parsed = answer(Query::ParseCallLink {
        key: made.key.clone().unwrap(),
    });
    assert_eq!(parsed.root_key, made.root_key);
    assert_eq!(parsed.room_id, made.room_id);
    assert!(answer(Query::ParseCallLink { key: "bcdf".into() }).root_key.is_none());

    // The core derives room ids itself, for links our other devices made.
    let old = answer(Query::FormatCallLink {
        root_key: ByteBuf::from((1..=16).collect::<Vec<u8>>()),
    });
    assert_eq!(
        old.room_id.as_deref(),
        Some("f165a23fb6c55fe43a2df7968ee10d67195ee8486929681a30aa06e891d2c6d4")
    );
}
