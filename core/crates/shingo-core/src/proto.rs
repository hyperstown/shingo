//! Signal service protobufs, copied from Signal-Desktop's `protos/`.

// Generated from the full protocol; most of it is not used yet.
#[allow(dead_code)]
pub mod signalservice {
    include!(concat!(env!("OUT_DIR"), "/signalservice.rs"));
}

pub use signalservice::*;

/// The backup format the phone sends its messages to us in, while linking.
#[allow(dead_code)]
pub mod backups {
    include!(concat!(env!("OUT_DIR"), "/signalbackups.rs"));
}
