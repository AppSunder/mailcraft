// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Symmetric Key Locks, format version 1: a secret (a password, a Recovery phrase or file, an app
//! password, a passkey's PRF output, an invite secret) locks one generation's `p1` secret key with
//! Argon2id (RFC 9106) and AES-256-GCM. The whole header (the format version, the key's profile,
//! the lock kind, the Argon2id parameters, salt and nonce) and the address are in the associated
//! data, so none of them can be changed without the lock failing.
//!
//! ```text
//! size       field
//!    1       format version (1)
//!    1 + n   profile id: its length, then its ASCII bytes ("p1")
//!    1       lock kind (SymmetricKind)
//!    4       Argon2id memory, KiB (big-endian)
//!    4       Argon2id passes
//!    4       Argon2id lanes
//!   16       salt
//!   12       AES-256-GCM nonce
//!    -       ciphertext (the transferable secret key, unprotected), then the 16-byte tag
//! ```
//!
//! Associated data: `"MailCraft key lock v1\0"`, the header bytes (everything before the
//! ciphertext: 45 for `p1`), the address's length as two bytes big-endian, the address. A server
//! that stores locks reads the header with [`inspect`] and never the secret. The whole lock is at
//! most its profile's [`Limits::lock_bytes`](crate::Limits) (128 KiB for `p1`).

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use rand_core::{CryptoRng, RngCore};
use zeroize::Zeroizing;

use crate::error::{Error, KeyRefusal};
use crate::key::{SecretKey, check_secret_key};
use crate::profile::Profile;
use crate::{Fingerprint, Limits};

/// The only format version written and read.
pub const VERSION: u8 = 1;
/// The header's bytes after the profile id: kind, Argon2id parameters, salt and nonce.
const FIXED: usize = 1 + 12 + 16 + 12;
const TAG: usize = 16;
const LABEL: &[u8] = b"MailCraft key lock v1\0";
/// The longest address a lock is made for, in bytes.
pub const MAX_ADDRESS: usize = 320;

/// What a symmetric lock is opened with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum SymmetricKind {
    Password,
    RecoveryPhrase,
    RecoveryFile,
    AppPassword,
    PasskeyPrf,
    Invite,
}

impl SymmetricKind {
    /// The byte stored in the lock.
    pub fn code(self) -> u8 {
        match self {
            SymmetricKind::Password => 1,
            SymmetricKind::RecoveryPhrase => 2,
            SymmetricKind::RecoveryFile => 3,
            SymmetricKind::AppPassword => 4,
            SymmetricKind::PasskeyPrf => 5,
            SymmetricKind::Invite => 6,
        }
    }

    /// The kind stored as `code`, if it is one.
    pub fn from_code(code: u8) -> Option<SymmetricKind> {
        Some(match code {
            1 => SymmetricKind::Password,
            2 => SymmetricKind::RecoveryPhrase,
            3 => SymmetricKind::RecoveryFile,
            4 => SymmetricKind::AppPassword,
            5 => SymmetricKind::PasskeyPrf,
            6 => SymmetricKind::Invite,
            _ => return None,
        })
    }
}

/// Argon2id's cost parameters (RFC 9106 §3.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Argon2Params {
    /// Memory, KiB.
    pub memory_kib: u32,
    /// Passes.
    pub passes: u32,
    /// Lanes.
    pub lanes: u32,
}

impl Argon2Params {
    /// RFC 9106 §4's second recommended option: 64 MiB, 3 passes, 4 lanes.
    pub const RECOMMENDED: Argon2Params = Argon2Params { memory_kib: 64 * 1024, passes: 3, lanes: 4 };

    /// In range: at least 19 MiB and 2 passes, so a lock is never cheap to guess at; at most
    /// 256 MiB (four times the recommended), 16 passes and 16 lanes, so a hostile lock can neither
    /// run a phone out of memory nor make opening it take forever. The ceiling limits the work of one
    /// call, nothing more: a lock at it (256 MiB, 16 passes) makes `open` use 256 MiB and about
    /// 4 GiB of memory traffic before it can authenticate the lock. It does not promise that a
    /// device has the memory or that the call is quick; callers account for their device's capacity
    /// and for opens that run at the same time, and open only locks they hold for their own mailbox.
    pub fn check(self) -> Result<(), Error> {
        let ok = (19 * 1024..=256 * 1024).contains(&self.memory_kib) && (2..=16).contains(&self.passes) && (1..=16).contains(&self.lanes);
        if ok { Ok(()) } else { Err(Error::Argon2Params) }
    }
}

/// What a lock's header says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub profile: Profile,
    pub kind: SymmetricKind,
    pub params: Argon2Params,
}

/// Locks `locked` (one generation's secret key) under `secret`, for `address`. The address is bound
/// byte for byte: the caller normalises it (case and the rest) the same way here and in [`open`],
/// or a lock made for one spelling will not open for another.
pub fn seal<R: RngCore + CryptoRng>(
    rng: &mut R,
    kind: SymmetricKind,
    address: &str,
    secret: &[u8],
    params: Argon2Params,
    locked: &SecretKey,
) -> Result<Vec<u8>, Error> {
    let mut salt_nonce = [0u8; 28];
    // Fallible, so a generator with no entropy is an error here, not a panic.
    rng.try_fill_bytes(&mut salt_nonce).map_err(|e| Error::Write(format!("random salt and nonce: {e}")))?;
    seal_with(kind, address, secret, params, locked.public().profile(), &salt_nonce, &locked.to_bytes()?)
}

/// [`seal`] of any bytes, with the salt (16 bytes) and nonce (12 bytes) given: for known-answer
/// tests.
pub(crate) fn seal_with(
    kind: SymmetricKind,
    address: &str,
    secret: &[u8],
    params: Argon2Params,
    profile: Profile,
    salt_nonce: &[u8; 28],
    plaintext: &[u8],
) -> Result<Vec<u8>, Error> {
    params.check()?;
    check_address(address)?;
    let id = profile.id().as_bytes();
    let header = 2 + id.len() + FIXED;
    let total = header.saturating_add(plaintext.len()).saturating_add(TAG);
    if total > profile.limits().lock_bytes {
        return Err(Error::TooLarge);
    }
    let mut lock = Vec::with_capacity(total);
    lock.push(VERSION);
    lock.push(u8::try_from(id.len()).map_err(|_| Error::LockProfile)?);
    lock.extend_from_slice(id);
    lock.push(kind.code());
    lock.extend_from_slice(&params.memory_kib.to_be_bytes());
    lock.extend_from_slice(&params.passes.to_be_bytes());
    lock.extend_from_slice(&params.lanes.to_be_bytes());
    lock.extend_from_slice(salt_nonce);
    let parsed = parse(&lock)?;
    let key = derive(secret, parsed.salt, params)?;
    let aad = associated_data(&lock, address)?;
    let cipher = Aes256Gcm::new_from_slice(key.as_slice()).map_err(|_| Error::LockOpen)?;
    let sealed =
        cipher.encrypt(Nonce::from_slice(parsed.nonce), Payload { msg: plaintext, aad: &aad }).map_err(|_| Error::Write("AES-256-GCM".into()))?;
    lock.extend_from_slice(&sealed);
    Ok(lock)
}

/// Opens a lock of the `kind` expected, for `address`, with `secret`, and checks that what it holds
/// is a `p1` secret key of the lock's profile with the fingerprint `expected` (the generation's
/// key, as the caller knows it). `rng` is for the key check's trials. `address` is compared byte
/// for byte with the one sealed: the caller must normalise addresses the same way for both.
pub fn open<R: RngCore + CryptoRng>(
    lock: &[u8],
    kind: SymmetricKind,
    address: &str,
    secret: &[u8],
    expected: &Fingerprint,
    rng: &mut R,
) -> Result<SecretKey, Error> {
    let profile = inspect(lock)?.profile;
    let plain = open_bytes(lock, kind, address, secret)?;
    let key = check_secret_key(&plain, Some(expected), rng).map_err(|e| match e {
        KeyRefusal::WrongFingerprint => Error::LockMismatch,
        e => Error::Key(e),
    })?;
    if key.public().profile() != profile {
        return Err(Error::LockProfile);
    }
    Ok(key)
}

/// The bytes a lock holds, unchecked: for [`open`] and the known-answer tests.
pub(crate) fn open_bytes(lock: &[u8], kind: SymmetricKind, address: &str, secret: &[u8]) -> Result<Zeroizing<Vec<u8>>, Error> {
    let parsed = parse(lock)?;
    if parsed.header.kind != kind {
        return Err(Error::LockMismatch);
    }
    let aad = associated_data(lock, address)?;
    // Before the Argon2id work, which costs seconds at the ceiling.
    let body = lock.get(parsed.len..).ok_or(Error::LockFormat("short"))?;
    if body.len() <= TAG {
        return Err(Error::LockFormat("no ciphertext after its header"));
    }
    let key = derive(secret, parsed.salt, parsed.header.params)?;
    let cipher = Aes256Gcm::new_from_slice(key.as_slice()).map_err(|_| Error::LockOpen)?;
    cipher.decrypt(Nonce::from_slice(parsed.nonce), Payload { msg: body, aad: &aad }).map(Zeroizing::new).map_err(|_| Error::LockOpen)
}

/// Reads and checks a lock's header without its secret: the format version (only 1), a known
/// profile and kind, Argon2id parameters in range, and a size within the cap. What a server does
/// on upload.
pub fn inspect(lock: &[u8]) -> Result<Header, Error> {
    let parsed = parse(lock)?;
    // At least one byte of ciphertext and the tag: a tag alone can't hold a key.
    if lock.len() <= parsed.len.saturating_add(TAG) {
        return Err(Error::LockFormat("no ciphertext after its header"));
    }
    Ok(parsed.header)
}

/// The associated data of a lock for `address`: the label, the lock's header bytes, the
/// address's length and the address.
pub fn associated_data(lock: &[u8], address: &str) -> Result<Vec<u8>, Error> {
    check_address(address)?;
    let header = lock.get(..parse(lock)?.len).ok_or(Error::LockFormat("shorter than its header"))?;
    let len = u16::try_from(address.len()).map_err(|_| Error::Address)?;
    let mut aad = Vec::with_capacity(LABEL.len() + header.len() + 2 + address.len());
    aad.extend_from_slice(LABEL);
    aad.extend_from_slice(header);
    aad.extend_from_slice(&len.to_be_bytes());
    aad.extend_from_slice(address.as_bytes());
    Ok(aad)
}

/// A lock's header, read.
struct Parsed<'a> {
    header: Header,
    salt: &'a [u8],
    nonce: &'a [u8],
    /// The header's length in bytes: where the ciphertext starts.
    len: usize,
}

/// Reads the header, whatever follows it.
fn parse(lock: &[u8]) -> Result<Parsed<'_>, Error> {
    if lock.len() > Limits::largest().lock_bytes {
        return Err(Error::TooLarge);
    }
    let version = *lock.first().ok_or(Error::LockFormat("empty"))?;
    if version != VERSION {
        return Err(Error::LockVersion(version));
    }
    let id_len = usize::from(*lock.get(1).ok_or(Error::LockFormat("short"))?);
    let id = lock.get(2..2 + id_len).ok_or(Error::LockFormat("short"))?;
    let profile = std::str::from_utf8(id).ok().and_then(Profile::from_id).ok_or(Error::LockProfile)?;
    if lock.len() > profile.limits().lock_bytes {
        return Err(Error::TooLarge);
    }
    let at = 2 + id_len;
    let fixed = lock.get(at..at + FIXED).ok_or(Error::LockFormat("shorter than its header"))?;
    let (kind, rest) = fixed.split_first().ok_or(Error::LockFormat("short"))?;
    let kind = SymmetricKind::from_code(*kind).ok_or(Error::LockFormat("an unknown kind"))?;
    let (words, rest) = rest.split_at_checked(12).ok_or(Error::LockFormat("short"))?;
    let (words, _) = words.as_chunks::<4>();
    let [memory_kib, passes, lanes] = <[[u8; 4]; 3]>::try_from(words).map_err(|_| Error::LockFormat("short"))?.map(u32::from_be_bytes);
    let params = Argon2Params { memory_kib, passes, lanes };
    params.check()?;
    let (salt, nonce) = rest.split_at_checked(16).ok_or(Error::LockFormat("short"))?;
    Ok(Parsed { header: Header { profile, kind, params }, salt, nonce, len: at + FIXED })
}

pub(crate) fn check_address(address: &str) -> Result<(), Error> {
    if address.is_empty() || address.len() > MAX_ADDRESS {
        return Err(Error::Address);
    }
    Ok(())
}

/// Argon2id over `secret` with the lock's salt to a 32-byte AES-256 key.
pub(crate) fn derive(secret: &[u8], salt: &[u8], params: Argon2Params) -> Result<Zeroizing<[u8; 32]>, Error> {
    let argon_params = argon2::Params::new(params.memory_kib, params.passes, params.lanes, Some(32)).map_err(|_| Error::Argon2Params)?;
    let blocks = argon_params.block_count();
    let argon = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, argon_params);
    // The workspace is ours, so it is wiped when dropped (it holds blocks derived from the secret),
    // and an allocation that fails is an error, not an abort.
    let mut memory = Zeroizing::new(Vec::new());
    memory.try_reserve_exact(blocks).map_err(|_| Error::Argon2Params)?;
    memory.resize(blocks, argon2::Block::default());
    let mut key = Zeroizing::new([0u8; 32]);
    argon.hash_password_into_with_memory(secret, salt, key.as_mut_slice(), memory.as_mut_slice()).map_err(|_| Error::Argon2Params)?;
    Ok(key)
}
