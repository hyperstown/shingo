//! C API of the calls library, declared in
//! Shingo/SourceFiles/calls/calls_api.h.
//!
//! Like the core's: commands go in and events come out as CBOR, events are
//! queued on RingRTC's threads and the UI drains them on its own after
//! `wake`. Video frames have functions of their own, as they are too big
//! and too frequent for CBOR.

mod endpoint;
mod http;
mod links;
mod messages;
#[cfg(test)]
mod tests;

use std::ffi::c_void;
use std::sync::{Arc, Mutex};

use endpoint::{Endpoint, Waker};
use messages::Command;

/// WebRTC's own logs are mostly noise; RUST_LOG overrides this.
const LOG_FILTER: &str = "info,ringrtc=warn";

pub struct ShingoCalls {
    endpoint: Mutex<Endpoint>,
}

#[repr(C)]
pub struct ShingoBuffer {
    data: *mut u8,
    len: usize,
}

struct ForeignWaker {
    wake: extern "C" fn(*mut c_void),
    context: *mut c_void,
}

// The UI side promises `wake` is callable from any thread.
unsafe impl Send for ForeignWaker {}
unsafe impl Sync for ForeignWaker {}

impl Waker for ForeignWaker {
    fn wake(&self) {
        (self.wake)(self.context);
    }
}

fn into_buffer(bytes: Vec<u8>) -> ShingoBuffer {
    let mut boxed = bytes.into_boxed_slice();
    let buffer = ShingoBuffer {
        data: boxed.as_mut_ptr(),
        len: boxed.len(),
    };
    std::mem::forget(boxed);
    buffer
}

/// Null if WebRTC couldn't start, as without any audio system.
#[unsafe(no_mangle)]
pub extern "C" fn shingo_calls_new(
    wake: extern "C" fn(*mut c_void),
    wake_context: *mut c_void,
) -> *mut ShingoCalls {
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(LOG_FILTER))
        .try_init();
    ringrtc::webrtc::logging::set_logger(log::LevelFilter::Warn);
    let waker = Arc::new(ForeignWaker {
        wake,
        context: wake_context,
    });
    match Endpoint::new(waker) {
        Ok(endpoint) => Box::into_raw(Box::new(ShingoCalls {
            endpoint: Mutex::new(endpoint),
        })),
        Err(error) => {
            log::error!("failed to start calls: {error}");
            std::ptr::null_mut()
        }
    }
}

/// # Safety
/// `calls` must come from `shingo_calls_new` and not be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn shingo_calls_free(calls: *mut ShingoCalls) {
    if !calls.is_null() {
        drop(unsafe { Box::from_raw(calls) });
    }
}

/// # Safety
/// `calls` must be live and `data` point to `len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn shingo_calls_send(calls: *mut ShingoCalls, data: *const u8, len: usize) {
    let calls = unsafe { &*calls };
    let data = unsafe { std::slice::from_raw_parts(data, len) };
    let command: Command = match ciborium::from_reader(data) {
        Ok(command) => command,
        Err(error) => {
            log::error!("malformed calls command: {error}");
            return;
        }
    };
    if let Err(error) = calls.endpoint.lock().unwrap().handle(command) {
        log::error!("calls command failed: {error}");
    }
}

/// Answers a call link query (`links::Query`) right away, as a CBOR map;
/// free it with `shingo_calls_buffer_free`. Needs no endpoint.
///
/// # Safety
/// `data` must point to `len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn shingo_calls_query(data: *const u8, len: usize) -> ShingoBuffer {
    let data = unsafe { std::slice::from_raw_parts(data, len) };
    let reply = match ciborium::from_reader(data) {
        Ok(query) => links::answer(query),
        Err(error) => {
            log::error!("malformed calls query: {error}");
            links::Reply::default()
        }
    };
    let mut out = Vec::new();
    ciborium::into_writer(&reply, &mut out).expect("serializing to memory");
    into_buffer(out)
}

/// The events since the last call, as a CBOR array; free it with
/// `shingo_calls_buffer_free`.
///
/// # Safety
/// `calls` must be live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn shingo_calls_take_events(calls: *mut ShingoCalls) -> ShingoBuffer {
    let calls = unsafe { &*calls };
    let events = calls.endpoint.lock().unwrap().take_events();
    let mut out = Vec::new();
    ciborium::into_writer(&events, &mut out).expect("serializing to memory");
    into_buffer(out)
}

/// # Safety
/// `buffer` must come from this library and not be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn shingo_calls_buffer_free(buffer: ShingoBuffer) {
    if !buffer.data.is_null() {
        drop(unsafe {
            Box::from_raw(std::ptr::slice_from_raw_parts_mut(buffer.data, buffer.len))
        });
    }
}

/// Sends a camera or screen frame as `width` × `height` RGBA.
///
/// # Safety
/// `calls` must be live and `rgba` point to `width * height * 4` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn shingo_calls_send_video_frame(
    calls: *mut ShingoCalls,
    width: u32,
    height: u32,
    rgba: *const u8,
) {
    let calls = unsafe { &*calls };
    let len = width as usize * height as usize * 4;
    let rgba = unsafe { std::slice::from_raw_parts(rgba, len) };
    calls
        .endpoint
        .lock()
        .unwrap()
        .send_video_frame(width, height, rgba);
}

/// Writes the newest frame of a remote video (demux id 0 in 1:1 calls)
/// as RGBA into `rgba` and its size into `width` and `height`. False if
/// there's no new frame or it doesn't fit into `capacity` bytes.
///
/// # Safety
/// `calls` must be live, `rgba` point to `capacity` writable bytes and
/// `width` and `height` be writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn shingo_calls_receive_video_frame(
    calls: *mut ShingoCalls,
    demux_id: u32,
    rgba: *mut u8,
    capacity: usize,
    width: *mut u32,
    height: *mut u32,
) -> bool {
    let calls = unsafe { &*calls };
    let rgba = unsafe { std::slice::from_raw_parts_mut(rgba, capacity) };
    match calls
        .endpoint
        .lock()
        .unwrap()
        .receive_video_frame(demux_id, rgba)
    {
        Some((w, h)) => {
            unsafe {
                *width = w;
                *height = h;
            }
            true
        }
        None => false,
    }
}
