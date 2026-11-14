//! Moving the phone's message history here while linking, which Signal
//! calls "link and sync": when the QR code says we can take it, the phone
//! offers to transfer its messages, uploads them as an encrypted backup
//! for us and tells the server where. Mirrors `downloadAndImport` and
//! `importBackup` in Signal-Desktop's `ts/services/backups/index.preload.ts`
//! and `getTransferArchive` in `ts/textsecure/WebAPI.preload.ts`.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use cbc::cipher::{BlockModeDecrypt as _, KeyIvInit as _};
use hkdf::Hkdf;
use hmac::{Hmac, KeyInit as _, Mac as _};
use http::Method;
use libsignal_account_keys::BackupKey;
use libsignal_bridge_types::net::chat::{AuthenticatedChatConnection, BridgeChatConnection as _};
use libsignal_core::Aci;
use prost::Message as _;
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use subtle::ConstantTimeEq as _;

use crate::account::{Account, base64_bytes};
use crate::backup_import::{Counts, ImportError, Importer, OwnProfile};
use crate::https::{self, HttpsError};
use crate::net::{NetError, Network};
use crate::proto::backups;
use crate::store::{Store, StoreError};

const PENDING_ITEM: &str = "message_transfer";
const ARCHIVE_FILE: &str = "transfer.bin";
/// How long the server holds each wait for the phone's upload.
const WAIT_STEP: Duration = Duration::from_secs(5 * 60);
/// Desktop waits an hour for the phone, then gives up.
const MAX_WAIT: Duration = Duration::from_secs(60 * 60);
const MAX_ARCHIVE_SIZE: u64 = 4 * 1024 * 1024 * 1024;
/// No frame comes near this; it keeps a broken length from eating memory.
const MAX_FRAME_SIZE: usize = 64 * 1024 * 1024;
const IV_LEN: usize = 16;
const MAC_LEN: usize = 32;
/// From libsignal's `MessageBackupKey::derive`, for backups without a
/// forward secrecy token, which the transferred ones are.
const MESSAGE_BACKUP_KEY_INFO: &[u8] = b"20241007_SIGNAL_BACKUP_ENCRYPT_MESSAGE_BACKUP:";
/// Processing progress is reported this many times at most.
const PROGRESS_STEPS: u64 = 200;

/// Held while an archive is imported, so that canceling can wait for the
/// import to stop before it forgets everything.
static IMPORTING: Mutex<()> = Mutex::new(());

#[derive(Debug, thiserror::Error)]
pub enum TransferError {
    #[error("canceled")]
    Canceled,
    #[error("the phone asked to link again")]
    Relink,
    #[error("the phone didn't send the messages in time")]
    Timeout,
    #[error("network: {0}")]
    Network(String),
    #[error("archive: {0}")]
    Archive(String),
    #[error(transparent)]
    Import(#[from] ImportError),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl TransferError {
    /// Whether trying again can help, rather than linking again. Like
    /// Desktop, a download can be retried; processing can't.
    pub fn retriable(&self) -> bool {
        matches!(self, Self::Timeout | Self::Network(_))
    }
}

impl From<NetError> for TransferError {
    fn from(error: NetError) -> Self {
        Self::Network(error.to_string())
    }
}

impl From<HttpsError> for TransferError {
    fn from(error: HttpsError) -> Self {
        Self::Network(error.to_string())
    }
}

impl From<io::Error> for TransferError {
    fn from(error: io::Error) -> Self {
        Self::Archive(error.to_string())
    }
}

type Result<T> = std::result::Result<T, TransferError>;

/// A transfer that linking started and that isn't over yet. It survives
/// restarts, so that we never run without the messages the phone sent.
#[derive(Clone, Serialize, Deserialize)]
pub struct Pending {
    /// The key the phone encrypts the archive with, from linking.
    #[serde(with = "base64_bytes")]
    key: Vec<u8>,
    /// Where the phone put the archive, once it said.
    #[serde(default)]
    archive: Option<Archive>,
    #[serde(default)]
    downloaded: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Archive {
    cdn: u32,
    key: String,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ArchiveResponse {
    Ready { cdn: u32, key: String },
    Error { error: String },
}

impl Pending {
    pub fn new(key: Vec<u8>) -> Self {
        Self {
            key,
            archive: None,
            downloaded: false,
        }
    }

    pub fn load(store: &Store) -> std::result::Result<Option<Self>, StoreError> {
        store.item(PENDING_ITEM)
    }

    pub fn save(&self, store: &Store) -> std::result::Result<(), StoreError> {
        store.put_item(PENDING_ITEM, self)
    }
}

/// Forgets a transfer and its archive.
pub fn discard(store: &Store) -> std::result::Result<(), StoreError> {
    remove_archive(store);
    store.remove_item(PENDING_ITEM)
}

/// Forgets the account and all a canceled transfer brought, once its
/// import stopped.
pub fn forget(store: &Store) -> std::result::Result<(), StoreError> {
    let _importing = IMPORTING.lock().unwrap_or_else(PoisonError::into_inner);
    remove_archive(store);
    store.clear()
}

fn archive_path(store: &Store) -> PathBuf {
    store.file_path(ARCHIVE_FILE)
}

fn remove_archive(store: &Store) {
    if let Err(error) = std::fs::remove_file(archive_path(store))
        && error.kind() != io::ErrorKind::NotFound
    {
        log::warn!("failed to remove the transferred archive: {error}");
    }
}

/// Where a transfer is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// The phone is still making the archive.
    Waiting,
    Downloading,
    Processing,
}

pub type Progress = Arc<dyn Fn(Step, u64, u64) + Send + Sync>;

/// How a transfer ended.
pub enum Outcome {
    Imported {
        counts: Counts,
        profile: Option<OwnProfile>,
    },
    /// The phone decided not to send anything after all.
    Skipped,
}

/// Runs the transfer from wherever it stopped: waits for the phone,
/// downloads its archive and imports it, until `stop` is set.
pub async fn run(
    network: &Network,
    store: Arc<Store>,
    account: &Account,
    progress: Progress,
    stop: Arc<AtomicBool>,
) -> Result<Outcome> {
    let Some(mut pending) = Pending::load(&store)? else {
        return Ok(Outcome::Skipped);
    };
    let aci = Aci::parse_from_service_id_string(&account.aci)
        .ok_or_else(|| TransferError::Archive("bad stored ACI".into()))?;
    let path = archive_path(&store);
    let archive = match pending.archive.clone() {
        Some(archive) => archive,
        None => {
            progress(Step::Waiting, 0, 0);
            stay_offline().await;
            let connection = network.authenticated(account).await?;
            let archive = wait_for_archive(&connection).await;
            connection.disconnect().await;
            let Some(archive) = archive? else {
                log::warn!("the phone decided not to send its messages");
                return Ok(Outcome::Skipped);
            };
            pending.archive = Some(archive.clone());
            pending.save(&store)?;
            archive
        }
    };
    if !pending.downloaded {
        progress(Step::Downloading, 0, 0);
        stay_offline().await;
        let target = format!("/attachments/{}", crate::attachments::encode_component(&archive.key));
        let downloaded = https::download_to_file(
            crate::attachments::cdn_host(archive.cdn),
            &target,
            &path,
            MAX_ARCHIVE_SIZE,
            crate::attachments::DOWNLOAD_WAITS,
            |done, total| progress(Step::Downloading, done, total),
        )
        .await;
        match downloaded {
            Err(HttpsError::Status(status)) if status == http::StatusCode::NOT_FOUND => {
                // Desktop links without the messages when they aren't there.
                log::warn!("the phone's archive isn't on the CDN");
                return Ok(Outcome::Skipped);
            }
            result => result?,
        }
        pending.downloaded = true;
        pending.save(&store)?;
    }
    progress(Step::Processing, 0, 0);
    let keys = MessageBackupKeys::derive(&pending.key, &aci)
        .ok_or_else(|| TransferError::Archive("bad key".into()))?;
    let (counts, profile) = tokio::task::spawn_blocking(move || {
        let _importing = IMPORTING.lock().unwrap_or_else(PoisonError::into_inner);
        let mut importer = Importer::new(&store, crate::messages::now_millis());
        read_archive(&path, &keys, &mut importer, &stop, |done, total| {
            progress(Step::Processing, done, total)
        })?;
        importer.finish().map_err(TransferError::from)
    })
    .await
    .map_err(|error| TransferError::Archive(error.to_string()))??;
    Ok(Outcome::Imported { counts, profile })
}

/// `SHINGO_OFFLINE` keeps us off the network here too: the transfer then
/// waits for good, which is for working on the UI.
async fn stay_offline() {
    if std::env::var_os("SHINGO_OFFLINE").is_some() {
        log::warn!("SHINGO_OFFLINE is set, not connecting");
        std::future::pending::<()>().await;
    }
}

/// Long-polls until the phone says where it put the archive, or that it
/// won't send one. Mirrors `getTransferArchive`.
async fn wait_for_archive(chat: &AuthenticatedChatConnection) -> Result<Option<Archive>> {
    let deadline = tokio::time::Instant::now() + MAX_WAIT;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(TransferError::Timeout);
        }
        let seconds = remaining.min(WAIT_STEP).as_secs().max(1);
        let request = libsignal_net::chat::Request {
            method: Method::GET,
            path: format!("/v1/devices/transfer_archive?timeout={seconds}")
                .parse()
                .expect("valid request path"),
            headers: http::HeaderMap::new(),
            body: None,
        };
        // A little leeway for the server to answer, like Desktop.
        let response = chat
            .send(request, Duration::from_secs(seconds + 15))
            .await
            .map_err(|error| TransferError::Network(error.to_string()))?;
        match response.status {
            http::StatusCode::OK => {}
            http::StatusCode::NO_CONTENT => continue,
            status => return Err(TransferError::Network(format!("server replied {status}"))),
        }
        let body = response.body.unwrap_or_default();
        let parsed: ArchiveResponse = serde_json::from_slice(&body)
            .map_err(|error| TransferError::Network(error.to_string()))?;
        return match parsed {
            ArchiveResponse::Ready { cdn, key } => Ok(Some(Archive { cdn, key })),
            ArchiveResponse::Error { error } if error == "CONTINUE_WITHOUT_UPLOAD" => Ok(None),
            ArchiveResponse::Error { error } if error == "RELINK_REQUESTED" => {
                Err(TransferError::Relink)
            }
            ArchiveResponse::Error { error } => {
                Err(TransferError::Network(format!("the phone says {error}")))
            }
        };
    }
}

/// The keys of an archive, from libsignal's `MessageBackupKey`.
pub struct MessageBackupKeys {
    hmac: [u8; 32],
    aes: [u8; 32],
}

impl MessageBackupKeys {
    pub fn derive(backup_key: &[u8], aci: &Aci) -> Option<Self> {
        let key: BackupKey = BackupKey(backup_key.try_into().ok()?);
        let id = key.derive_backup_id(aci);
        let mut bytes = [0u8; 64];
        Hkdf::<Sha256>::new(None, &key.0)
            .expand_multi_info(&[MESSAGE_BACKUP_KEY_INFO, &id.0], &mut bytes)
            .expect("64 bytes is a valid HKDF length");
        let (hmac, aes) = bytes.split_at(32);
        Some(Self {
            hmac: hmac.try_into().expect("32 bytes"),
            aes: aes.try_into().expect("32 bytes"),
        })
    }
}

/// Counts what's read of the file, for the progress.
struct Counting<R, F> {
    inner: R,
    done: u64,
    reported: u64,
    total: u64,
    progress: F,
}

impl<R: Read, F: FnMut(u64, u64)> Read for Counting<R, F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buf)?;
        self.done += read as u64;
        if self.done - self.reported >= self.total / PROGRESS_STEPS || self.done == self.total {
            self.reported = self.done;
            (self.progress)(self.done, self.total);
        }
        Ok(read)
    }
}

/// AES-256-CBC decryption as the ciphertext is read. The padding at the
/// end is left in: gzip stops before it.
struct Decrypting<R> {
    inner: R,
    decryptor: cbc::Decryptor<aes::Aes256>,
    buffer: Vec<u8>,
    position: usize,
}

impl<R: Read> Decrypting<R> {
    fn new(inner: R, key: &[u8; 32], iv: &[u8; IV_LEN]) -> Self {
        Self {
            inner,
            decryptor: cbc::Decryptor::new(&(*key).into(), &(*iv).into()),
            buffer: Vec::new(),
            position: 0,
        }
    }
}

impl<R: Read> Read for Decrypting<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        const CHUNK: usize = 64 * 1024;
        if self.position == self.buffer.len() {
            self.buffer.resize(CHUNK, 0);
            let mut filled = 0;
            while filled == 0 || filled % IV_LEN != 0 {
                let read = self.inner.read(&mut self.buffer[filled..])?;
                if read == 0 {
                    break;
                }
                filled += read;
            }
            if filled % IV_LEN != 0 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "truncated ciphertext"));
            }
            self.buffer.truncate(filled);
            let (blocks, _) = cbc::cipher::array::Array::slice_as_chunks_mut(&mut self.buffer);
            self.decryptor.decrypt_blocks(blocks);
            self.position = 0;
        }
        let count = buf.len().min(self.buffer.len() - self.position);
        buf[..count].copy_from_slice(&self.buffer[self.position..self.position + count]);
        self.position += count;
        Ok(count)
    }
}

/// A varint-prefixed frame, or `None` at the end.
fn read_frame(reader: &mut impl BufRead, frame: &mut Vec<u8>) -> io::Result<bool> {
    let mut length: u64 = 0;
    for shift in (0..64).step_by(7) {
        let mut byte = [0u8];
        if reader.read(&mut byte)? == 0 {
            if shift == 0 {
                return Ok(false);
            }
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        length |= u64::from(byte[0] & 0x7F) << shift;
        if byte[0] & 0x80 == 0 {
            break;
        }
    }
    let length = usize::try_from(length)
        .ok()
        .filter(|length| *length <= MAX_FRAME_SIZE)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "frame too large"))?;
    frame.resize(length, 0);
    reader.read_exact(frame)?;
    Ok(true)
}

/// Checks the archive's MAC, then decrypts, decompresses and imports its
/// frames. The archive is the IV, the ciphertext of the gzipped frames
/// and an HMAC-SHA256 of both.
fn read_archive(
    path: &Path,
    keys: &MessageBackupKeys,
    importer: &mut Importer<'_>,
    stop: &AtomicBool,
    progress: impl FnMut(u64, u64),
) -> Result<()> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    if length < (IV_LEN + MAC_LEN) as u64 {
        return Err(TransferError::Archive("too short".into()));
    }
    let body_length = length - MAC_LEN as u64;
    let mut mac = Hmac::<Sha256>::new_from_slice(&keys.hmac).expect("HMAC accepts any key size");
    io::copy(&mut (&mut file).take(body_length), &mut MacWriter(&mut mac))?;
    let mut theirs = [0u8; MAC_LEN];
    file.read_exact(&mut theirs)?;
    if !bool::from(mac.finalize().into_bytes().as_slice().ct_eq(&theirs)) {
        return Err(TransferError::Archive("bad MAC".into()));
    }

    file.seek(SeekFrom::Start(0))?;
    let mut body = Counting {
        inner: file.take(body_length),
        done: 0,
        reported: 0,
        total: body_length,
        progress,
    };
    let mut iv = [0u8; IV_LEN];
    body.read_exact(&mut iv)?;
    let decrypted = BufReader::new(Decrypting::new(body, &keys.aes, &iv));
    let mut frames = BufReader::new(flate2::bufread::GzDecoder::new(decrypted));
    let mut frame = Vec::new();
    if !read_frame(&mut frames, &mut frame)? {
        return Err(TransferError::Archive("empty".into()));
    }
    let info = backups::BackupInfo::decode(frame.as_slice())
        .map_err(|error| TransferError::Archive(error.to_string()))?;
    importer.info(&info)?;
    while read_frame(&mut frames, &mut frame)? {
        if stop.load(Ordering::Relaxed) {
            return Err(TransferError::Canceled);
        }
        match backups::Frame::decode(frame.as_slice()) {
            Ok(frame) => importer.frame(frame)?,
            Err(error) => log::warn!("skipping a frame that doesn't decode: {error}"),
        }
    }
    Ok(())
}

struct MacWriter<'a>(&'a mut Hmac<Sha256>);

impl io::Write for MacWriter<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.update(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// An archive as the phone makes it, from frames.
#[cfg(any(test, feature = "dev"))]
pub(crate) fn encrypt_archive(keys: &MessageBackupKeys, frames: &[Vec<u8>]) -> Vec<u8> {
    use std::io::Write as _;

    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    for frame in frames {
        let mut length = Vec::new();
        prost::encoding::encode_varint(frame.len() as u64, &mut length);
        gzip.write_all(&length).unwrap();
        gzip.write_all(frame).unwrap();
    }
    let mut plaintext = gzip.finish().unwrap();
    // Padding after the gzip stream, like libsignal's.
    plaintext.extend_from_slice(&[0; 100]);
    let iv = [7u8; IV_LEN];
    let mut data = iv.to_vec();
    data.extend(signal_crypto::aes_256_cbc_encrypt(&plaintext, &keys.aes, &iv).unwrap());
    let mac = crate::crypto::hmac_sha256(&keys.hmac, &data);
    data.extend_from_slice(&mac);
    data
}

/// A transfer whose archive, of the sample history, is downloaded
/// already, or with `waiting` one the phone hasn't sent yet.
#[cfg(feature = "dev")]
pub fn seed(
    store: &Store,
    aci: &Aci,
    waiting: bool,
    now: u64,
) -> std::result::Result<(), StoreError> {
    let key = [7u8; 32];
    let mut pending = Pending::new(key.to_vec());
    if !waiting {
        let keys = MessageBackupKeys::derive(&key, aci).expect("valid key");
        let info = backups::BackupInfo {
            version: 1,
            backup_time_ms: now,
            ..Default::default()
        };
        let frames: Vec<Vec<u8>> = std::iter::once(info.encode_to_vec())
            .chain(
                crate::backup_import::sample::frames(now)
                    .iter()
                    .map(|frame| frame.encode_to_vec()),
            )
            .collect();
        std::fs::write(archive_path(store), encrypt_archive(&keys, &frames))
            .expect("archive written");
        pending.archive = Some(Archive {
            cdn: 0,
            key: "dev".into(),
        });
        pending.downloaded = true;
    }
    pending.save(store)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archives_decrypt_and_import() {
        use crate::backup_import::sample::ALICE;
        use crate::backup_import::tests::{NOW, sample, store};

        let (store, _) = store();
        let aci = Aci::from_uuid_bytes([0xEE; 16]);
        let keys = MessageBackupKeys::derive(&[4; 32], &aci).unwrap();
        let info = backups::BackupInfo {
            version: 1,
            backup_time_ms: NOW,
            ..Default::default()
        };
        let frames: Vec<Vec<u8>> = std::iter::once(info.encode_to_vec())
            .chain(sample().iter().map(|frame| frame.encode_to_vec()))
            .collect();
        let data = encrypt_archive(&keys, &frames);
        let path = std::env::temp_dir().join(format!(
            "shingo-transfer-{}.bin",
            hex::encode(rand::random::<[u8; 8]>())
        ));
        std::fs::write(&path, &data).unwrap();

        let stop = AtomicBool::new(false);
        let mut reported = Vec::new();
        let mut importer = Importer::new(&store, NOW);
        read_archive(&path, &keys, &mut importer, &stop, |done, total| {
            reported.push((done, total))
        })
        .unwrap();
        let (counts, _) = importer.finish().unwrap();
        assert_eq!(counts.messages, 8);
        let length = data.len() as u64 - MAC_LEN as u64;
        assert_eq!(reported.last(), Some(&(length, length)));
        let alice = Aci::from_uuid_bytes(ALICE).service_id_string();
        assert_eq!(store.messages(&alice, None, 50).unwrap().len(), 6);

        // A different key, or a changed byte, fails before anything is read.
        let other = MessageBackupKeys::derive(&[5; 32], &aci).unwrap();
        let mut importer = Importer::new(&store, NOW);
        let result = read_archive(&path, &other, &mut importer, &stop, |_, _| {});
        assert!(matches!(result, Err(TransferError::Archive(_))), "{result:?}");
        let mut tampered = data.clone();
        tampered[40] ^= 1;
        std::fs::write(&path, &tampered).unwrap();
        let result = read_archive(&path, &keys, &mut importer, &stop, |_, _| {});
        assert!(matches!(result, Err(TransferError::Archive(_))), "{result:?}");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn archive_responses_parse() {
        let ready: ArchiveResponse = serde_json::from_str(r#"{"cdn":3,"key":"abc"}"#).unwrap();
        assert!(matches!(ready, ArchiveResponse::Ready { cdn: 3, ref key } if key == "abc"));
        let error: ArchiveResponse =
            serde_json::from_str(r#"{"error":"CONTINUE_WITHOUT_UPLOAD"}"#).unwrap();
        assert!(matches!(error, ArchiveResponse::Error { ref error } if error == "CONTINUE_WITHOUT_UPLOAD"));
    }

    #[test]
    fn keys_match_libsignal() {
        // libsignal's `message_backup_key_legacy` test, whose backup key
        // comes from its account entropy pool.
        let backup_key = libsignal_account_keys::BackupKey::derive_from_account_entropy_pool(
            &"dtjs858asj6tv0jzsqrsmj0ubp335pisj98e9ssnss8myoc08drhtcktyawvx45l"
                .parse()
                .unwrap(),
        );
        let aci = Aci::from_uuid_bytes(
            hex::decode("659aa5f4a28dfcc11ea1b997537a3d95").unwrap().try_into().unwrap(),
        );
        let keys = MessageBackupKeys::derive(&backup_key.0, &aci).unwrap();
        assert_eq!(
            hex::encode(keys.hmac),
            "f425e22a607c529717e1e1b29f9fe139f9d1c7e7d01e371c7753c544a3026649"
        );
        assert_eq!(
            hex::encode(keys.aes),
            "e143f4ad5668d8bfed2f88562f0693f53bda2c0e55c9d71730f30e24695fd6df"
        );
    }
}
