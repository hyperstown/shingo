//! C API of the Shingo core, declared in Shingo/SourceFiles/core/shingo_core.h.
//!
//! Commands go in and events come out as CBOR, so this surface stays a
//! handful of functions however large the protocol gets. Events are queued
//! on core threads; the UI is woken through `wake` and then drains the queue
//! on its own thread, so no callback ever runs UI code off the main thread.

use std::ffi::c_void;
use std::sync::Arc;

use shingo_core::local_files::FileReader;
use shingo_core::{Command, Core, Event, Waker};

/// libsignal logs its websocket keepalive pings as warnings; only its
/// errors are worth showing. RUST_LOG overrides this.
const LOG_FILTER: &str = "info,libsignal_net_infra::ws=error";

pub struct ShingoCore {
    core: Core,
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

fn encode<T: serde::Serialize>(value: &T) -> Vec<u8> {
    let mut out = Vec::new();
    ciborium::into_writer(value, &mut out).expect("serializing to memory");
    out
}

/// # Safety
/// `data_dir` must point to `data_dir_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn shingo_core_new(
    data_dir: *const u8,
    data_dir_len: usize,
    wake: extern "C" fn(*mut c_void),
    wake_context: *mut c_void,
) -> *mut ShingoCore {
    let _ = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(LOG_FILTER))
        .try_init();
    let data_dir = unsafe { std::slice::from_raw_parts(data_dir, data_dir_len) };
    let Ok(data_dir) = std::str::from_utf8(data_dir) else {
        return std::ptr::null_mut();
    };
    let waker = Arc::new(ForeignWaker {
        wake,
        context: wake_context,
    });
    match Core::start(data_dir.into(), waker) {
        Ok(core) => {
            *FILES.lock().expect("not poisoned") = Some(core.file_reader());
            Box::into_raw(Box::new(ShingoCore { core }))
        }
        Err(error) => {
            log::error!("failed to start core: {error}");
            *START_ERROR.lock().expect("not poisoned") = error.to_string();
            std::ptr::null_mut()
        }
    }
}

static START_ERROR: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// Why `shingo_core_new` failed, as UTF-8; free it with
/// `shingo_buffer_free`.
#[unsafe(no_mangle)]
pub extern "C" fn shingo_core_start_error() -> ShingoBuffer {
    into_buffer(START_ERROR.lock().expect("not poisoned").clone().into_bytes())
}

/// # Safety
/// `core` must come from `shingo_core_new` and not be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn shingo_core_free(core: *mut ShingoCore) {
    if !core.is_null() {
        drop(unsafe { Box::from_raw(core) });
    }
}

/// # Safety
/// `core` must be valid and `data` must point to `len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn shingo_core_send(core: *mut ShingoCore, data: *const u8, len: usize) {
    let core = unsafe { &*core };
    let bytes = unsafe { std::slice::from_raw_parts(data, len) };
    match ciborium::from_reader::<Command, _>(bytes) {
        Ok(command) => core.core.send(command),
        Err(error) => log::error!("bad command from UI: {error}"),
    }
}

/// What reads our files for the UI, kept from the core's start for as
/// long as the process runs, so readers on other threads can't outlive it.
static FILES: std::sync::Mutex<Option<FileReader>> = std::sync::Mutex::new(None);

/// A file of ours whose path the core gave, decrypted; empty when it
/// can't be read. Free it with `shingo_buffer_free`. Any thread.
///
/// # Safety
/// `path` must point to `len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn shingo_read_file(path: *const u8, len: usize) -> ShingoBuffer {
    let path = unsafe { std::slice::from_raw_parts(path, len) };
    let reader = FILES.lock().expect("not poisoned").clone();
    let data = reader.zip(std::str::from_utf8(path).ok()).and_then(|(reader, path)| {
        reader
            .read(std::path::Path::new(path))
            .inspect_err(|error| log::warn!("can't read {path}: {error}"))
            .ok()
    });
    into_buffer(data.unwrap_or_default())
}

/// Returns all queued events as one CBOR array, free it with
/// `shingo_buffer_free`.
///
/// # Safety
/// `core` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn shingo_core_take_events(core: *mut ShingoCore) -> ShingoBuffer {
    let core = unsafe { &*core };
    let events: Vec<Event> = core.core.take_events();
    into_buffer(encode(&events))
}

/// # Safety
/// `buffer` must come from this library and not be freed twice.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn shingo_buffer_free(buffer: ShingoBuffer) {
    if !buffer.data.is_null() {
        drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(buffer.data, buffer.len)) });
    }
}
