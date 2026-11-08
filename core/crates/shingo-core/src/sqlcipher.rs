//! The crypto SQLCipher encrypts our database with. SQLCipher normally
//! takes it from OpenSSL, which can't be linked next to libsignal's
//! BoringSSL, so it's built with `SQLCIPHER_CRYPTO_CUSTOM` (see
//! core/.cargo/config.toml) and gets this provider instead: AES-256-CBC,
//! HMAC and PBKDF2 from the RustCrypto crates the rest of the core uses.
//! The functions follow `struct sqlcipher_provider` in SQLCipher 4.

use std::ffi::{c_char, c_int, c_void};

use aes::Aes256;
use aes::cipher::block_padding::NoPadding;
use aes::cipher::{BlockModeDecrypt as _, BlockModeEncrypt as _, KeyIvInit as _};
use hmac::{Hmac, Mac};
use rand::RngCore as _;
use sha1::Sha1;
use sha2::{Sha256, Sha512};

const SQLITE_OK: c_int = 0;
const SQLITE_ERROR: c_int = 1;

const CIPHER_ENCRYPT: c_int = 1;

const HMAC_SHA1: c_int = 0;
const HMAC_SHA256: c_int = 1;
const HMAC_SHA512: c_int = 2;

const KEY_SIZE: usize = 32;
const IV_SIZE: usize = 16;
const BLOCK_SIZE: usize = 16;

#[repr(C)]
pub struct Provider {
    init: Option<extern "C" fn() -> c_int>,
    shutdown: Option<extern "C" fn()>,
    get_provider_name: Option<extern "C" fn(*mut c_void) -> *const c_char>,
    add_random: Option<extern "C" fn(*mut c_void, *const c_void, c_int) -> c_int>,
    random: Option<unsafe extern "C" fn(*mut c_void, *mut c_void, c_int) -> c_int>,
    hmac: Option<
        unsafe extern "C" fn(
            *mut c_void,
            c_int,
            *const u8,
            c_int,
            *const u8,
            c_int,
            *const u8,
            c_int,
            *mut u8,
        ) -> c_int,
    >,
    kdf: Option<
        unsafe extern "C" fn(
            *mut c_void,
            c_int,
            *const u8,
            c_int,
            *const u8,
            c_int,
            c_int,
            c_int,
            *mut u8,
        ) -> c_int,
    >,
    cipher: Option<
        unsafe extern "C" fn(
            *mut c_void,
            c_int,
            *const u8,
            c_int,
            *const u8,
            *const u8,
            c_int,
            *mut u8,
        ) -> c_int,
    >,
    get_cipher: Option<extern "C" fn(*mut c_void) -> *const c_char>,
    get_key_sz: Option<extern "C" fn(*mut c_void) -> c_int>,
    get_iv_sz: Option<extern "C" fn(*mut c_void) -> c_int>,
    get_block_sz: Option<extern "C" fn(*mut c_void) -> c_int>,
    get_hmac_sz: Option<extern "C" fn(*mut c_void, c_int) -> c_int>,
    ctx_init: Option<unsafe extern "C" fn(*mut *mut c_void) -> c_int>,
    ctx_free: Option<unsafe extern "C" fn(*mut *mut c_void) -> c_int>,
    fips_status: Option<extern "C" fn(*mut c_void) -> c_int>,
    get_provider_version: Option<extern "C" fn(*mut c_void) -> *const c_char>,
    next: *mut Provider,
}

/// Called by SQLCipher for its provider, as `SQLCIPHER_CRYPTO_CUSTOM`.
///
/// # Safety
/// `provider` must point to a `struct sqlcipher_provider`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn shingo_sqlcipher_setup(provider: *mut Provider) -> c_int {
    let Some(provider) = (unsafe { provider.as_mut() }) else {
        return SQLITE_ERROR;
    };
    provider.init = Some(init);
    provider.shutdown = Some(shutdown);
    provider.get_provider_name = Some(name);
    provider.add_random = Some(add_random);
    provider.random = Some(random);
    provider.hmac = Some(hmac);
    provider.kdf = Some(kdf);
    provider.cipher = Some(cipher);
    provider.get_cipher = Some(cipher_name);
    provider.get_key_sz = Some(key_size);
    provider.get_iv_sz = Some(iv_size);
    provider.get_block_sz = Some(block_size);
    provider.get_hmac_sz = Some(hmac_size);
    provider.ctx_init = Some(ctx_init);
    provider.ctx_free = Some(ctx_free);
    provider.fips_status = Some(fips_status);
    provider.get_provider_version = Some(version);
    SQLITE_OK
}

/// SQLCipher calls `shingo_sqlcipher_setup` from code linked after ours;
/// referring to it keeps it in binaries that link the core as a library.
pub fn link() {
    std::hint::black_box(shingo_sqlcipher_setup as unsafe extern "C" fn(*mut Provider) -> c_int);
}

extern "C" fn init() -> c_int {
    SQLITE_OK
}

extern "C" fn shutdown() {}

extern "C" fn name(_: *mut c_void) -> *const c_char {
    c"shingo".as_ptr()
}

extern "C" fn version(_: *mut c_void) -> *const c_char {
    c"1".as_ptr()
}

extern "C" fn cipher_name(_: *mut c_void) -> *const c_char {
    c"aes-256-cbc".as_ptr()
}

extern "C" fn add_random(_: *mut c_void, _: *const c_void, _: c_int) -> c_int {
    SQLITE_OK
}

extern "C" fn key_size(_: *mut c_void) -> c_int {
    KEY_SIZE as c_int
}

extern "C" fn iv_size(_: *mut c_void) -> c_int {
    IV_SIZE as c_int
}

extern "C" fn block_size(_: *mut c_void) -> c_int {
    BLOCK_SIZE as c_int
}

extern "C" fn hmac_size(_: *mut c_void, algorithm: c_int) -> c_int {
    match algorithm {
        HMAC_SHA1 => 20,
        HMAC_SHA256 => 32,
        HMAC_SHA512 => 64,
        _ => 0,
    }
}

extern "C" fn fips_status(_: *mut c_void) -> c_int {
    0
}

unsafe extern "C" fn ctx_init(ctx: *mut *mut c_void) -> c_int {
    if let Some(ctx) = unsafe { ctx.as_mut() } {
        *ctx = std::ptr::null_mut();
    }
    SQLITE_OK
}

unsafe extern "C" fn ctx_free(ctx: *mut *mut c_void) -> c_int {
    unsafe { ctx_init(ctx) }
}

/// The bytes a pointer and a size from SQLCipher stand for.
unsafe fn bytes<'a>(pointer: *const u8, size: c_int) -> Option<&'a [u8]> {
    match usize::try_from(size) {
        Ok(0) => Some(&[]),
        Ok(size) if !pointer.is_null() => Some(unsafe { std::slice::from_raw_parts(pointer, size) }),
        _ => None,
    }
}

unsafe fn bytes_mut<'a>(pointer: *mut u8, size: usize) -> Option<&'a mut [u8]> {
    (!pointer.is_null()).then(|| unsafe { std::slice::from_raw_parts_mut(pointer, size) })
}

unsafe extern "C" fn random(_: *mut c_void, buffer: *mut c_void, length: c_int) -> c_int {
    let Ok(length) = usize::try_from(length) else {
        return SQLITE_ERROR;
    };
    let Some(buffer) = (unsafe { bytes_mut(buffer.cast(), length) }) else {
        return SQLITE_ERROR;
    };
    rand::rng().fill_bytes(buffer);
    SQLITE_OK
}

fn mac<M: Mac + hmac::KeyInit>(key: &[u8], parts: &[&[u8]], out: &mut [u8]) -> bool {
    let Ok(mut mac) = <M as hmac::KeyInit>::new_from_slice(key) else {
        return false;
    };
    for part in parts {
        mac.update(part);
    }
    let result = mac.finalize().into_bytes();
    out.copy_from_slice(&result);
    true
}

fn hmac_of(algorithm: c_int, key: &[u8], parts: &[&[u8]], out: &mut [u8]) -> bool {
    match algorithm {
        HMAC_SHA1 => mac::<Hmac<Sha1>>(key, parts, out),
        HMAC_SHA256 => mac::<Hmac<Sha256>>(key, parts, out),
        HMAC_SHA512 => mac::<Hmac<Sha512>>(key, parts, out),
        _ => false,
    }
}

#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn hmac(
    _: *mut c_void,
    algorithm: c_int,
    key: *const u8,
    key_size: c_int,
    input: *const u8,
    input_size: c_int,
    input2: *const u8,
    input2_size: c_int,
    out: *mut u8,
) -> c_int {
    let size = hmac_size(std::ptr::null_mut(), algorithm) as usize;
    let key = unsafe { bytes(key, key_size) };
    let input = unsafe { bytes(input, input_size) };
    let input2 = unsafe { bytes(input2, input2_size) };
    let out = unsafe { bytes_mut(out, size) };
    let (Some(key), Some(input), Some(input2), Some(out)) = (key, input, input2, out) else {
        return SQLITE_ERROR;
    };
    if size == 0 || !hmac_of(algorithm, key, &[input, input2], out) {
        return SQLITE_ERROR;
    }
    SQLITE_OK
}

/// PBKDF2 with HMAC of `algorithm` (RFC 8018), which SQLCipher derives
/// its keys with.
fn pbkdf2(algorithm: c_int, password: &[u8], salt: &[u8], rounds: u32, out: &mut [u8]) -> bool {
    let size = hmac_size(std::ptr::null_mut(), algorithm) as usize;
    if size == 0 || rounds == 0 {
        return false;
    }
    let mut block = vec![0u8; size];
    let mut u = vec![0u8; size];
    for (index, chunk) in out.chunks_mut(size).enumerate() {
        let counter = (index as u32 + 1).to_be_bytes();
        if !hmac_of(algorithm, password, &[salt, &counter], &mut u) {
            return false;
        }
        block.copy_from_slice(&u);
        for _ in 1..rounds {
            let previous = u.clone();
            if !hmac_of(algorithm, password, &[&previous], &mut u) {
                return false;
            }
            block.iter_mut().zip(&u).for_each(|(b, u)| *b ^= u);
        }
        chunk.copy_from_slice(&block[..chunk.len()]);
    }
    true
}

#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn kdf(
    _: *mut c_void,
    algorithm: c_int,
    password: *const u8,
    password_size: c_int,
    salt: *const u8,
    salt_size: c_int,
    rounds: c_int,
    key_size: c_int,
    key: *mut u8,
) -> c_int {
    let (Some(password), Some(salt), Ok(rounds), Ok(key_size)) = (
        unsafe { bytes(password, password_size) },
        unsafe { bytes(salt, salt_size) },
        u32::try_from(rounds),
        usize::try_from(key_size),
    ) else {
        return SQLITE_ERROR;
    };
    let Some(key) = (unsafe { bytes_mut(key, key_size) }) else {
        return SQLITE_ERROR;
    };
    if !pbkdf2(algorithm, password, salt, rounds, key) {
        return SQLITE_ERROR;
    }
    SQLITE_OK
}

/// AES-256-CBC without padding: SQLCipher hands over whole pages.
#[allow(clippy::too_many_arguments)]
unsafe extern "C" fn cipher(
    _: *mut c_void,
    mode: c_int,
    key: *const u8,
    key_size: c_int,
    iv: *const u8,
    input: *const u8,
    input_size: c_int,
    out: *mut u8,
) -> c_int {
    let (Some(key), Some(iv), Some(input)) = (
        unsafe { bytes(key, key_size) },
        unsafe { bytes(iv, IV_SIZE as c_int) },
        unsafe { bytes(input, input_size) },
    ) else {
        return SQLITE_ERROR;
    };
    let Some(out) = (unsafe { bytes_mut(out, input.len()) }) else {
        return SQLITE_ERROR;
    };
    if key.len() != KEY_SIZE || input.len() % BLOCK_SIZE != 0 {
        return SQLITE_ERROR;
    }
    let done = if mode == CIPHER_ENCRYPT {
        cbc::Encryptor::<Aes256>::new_from_slices(key, iv)
            .is_ok_and(|cipher| cipher.encrypt_padded_b2b::<NoPadding>(input, out).is_ok())
    } else {
        cbc::Decryptor::<Aes256>::new_from_slices(key, iv)
            .is_ok_and(|cipher| cipher.decrypt_padded_b2b::<NoPadding>(input, out).is_ok())
    };
    if done { SQLITE_OK } else { SQLITE_ERROR }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pbkdf2_matches_rfc_6070() {
        // RFC 6070's second PBKDF2-HMAC-SHA1 vector.
        let mut out = [0u8; 20];
        assert!(pbkdf2(HMAC_SHA1, b"password", b"salt", 2, &mut out));
        assert_eq!(hex::encode(out), "ea6c014dc72d6f8ccd1ed92ace1d41f0d8de8957");

        let mut out = [0u8; 32];
        assert!(pbkdf2(HMAC_SHA256, b"password", b"salt", 1, &mut out));
        assert_eq!(
            hex::encode(out),
            "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b"
        );
    }
}
