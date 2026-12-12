// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Public-key Key Locks, format version 1: one generation's secret key, encrypted to a recipient's
//! `p1` key and signed by the locking key, for every lock made to a key (an organisation's, a
//! member's, a device's, an admin's copy, an older generation's).
//!
//! ```text
//! size       field
//!    1       format version (1)
//!    1 + n   profile id: its length, then its ASCII bytes ("p1")
//!    1       lock kind (PublicKind)
//!    2 + n   mailbox: its length (big-endian), then its UTF-8 bytes
//!    4       generation (big-endian)
//!   32       recipient: the fingerprint of the recipient's primary key
//!    4 + n   message: its length, then an OpenPGP message (v6 PKESK to the recipient's
//!            subkey, SEIPD v2) holding the locked transferable secret key
//!    2 + n   signature: its length, then one v6 OpenPGP signature packet: type 0x00 (binary),
//!            SLH-DSA-SHAKE-256s (34) over SHA3-512 (14), whose subpackets are exactly a Signature
//!            Creation Time, then the signer's fingerprint as an Issuer Fingerprint, both
//!            hashed and neither critical
//! ```
//!
//! The signature is over the bound fields: `"MailCraft public-key lock v1\0"`, then everything
//! above from the version to the recipient, then the SHA3-512 hash of the message (the same Keccak
//! family as the signature). Writer and reader use the one hash; a reader refuses any other.
//! Opening verifies the signature, against a signer the caller accepts (its roster), before the
//! message is read at all. A signature with any other subpacket, hashed or not, or anything
//! else in its packet, is refused (`LockSignature`), so the form is canonical.
//!
//! The whole lock is at most its profile's [`Limits::lock_bytes`](crate::Limits) (128 KiB for
//! `p1`), and its signature packet at most [`Limits::signature_bytes`](crate::Limits) (32 KiB).

use pgp::composed::{Deserializable, DetachedSignature, SubpacketConfig};
use pgp::packet::{SignatureType, Subpacket, SubpacketData};
use pgp::types::{KeyDetails, Password, Timestamp};
use rand_core::{CryptoRng, RngCore};
use sha3::{Digest, Sha3_512};

use crate::error::{Error, KeyRefusal};
use crate::key::{PublicKey, SIGNATURE_HASH, SecretKey, check_secret_key};
use crate::packets::{self, Reader, tag};
use crate::profile::{Profile, ids};
use crate::symmetric::check_address;
use crate::{Fingerprint, Limits, guard};

/// The only format version written and read.
pub const VERSION: u8 = 1;
const LABEL: &[u8] = b"MailCraft public-key lock v1\0";

/// Whom a public-key lock is to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum PublicKind {
    Organisation,
    Member,
    Device,
    AdminCopy,
    OlderGeneration,
}

impl PublicKind {
    /// The byte stored in the lock.
    pub fn code(self) -> u8 {
        match self {
            PublicKind::Organisation => 1,
            PublicKind::Member => 2,
            PublicKind::Device => 3,
            PublicKind::AdminCopy => 4,
            PublicKind::OlderGeneration => 5,
        }
    }

    /// The kind stored as `code`, if it is one.
    pub fn from_code(code: u8) -> Option<PublicKind> {
        Some(match code {
            1 => PublicKind::Organisation,
            2 => PublicKind::Member,
            3 => PublicKind::Device,
            4 => PublicKind::AdminCopy,
            5 => PublicKind::OlderGeneration,
            _ => return None,
        })
    }
}

/// A lock's fields, read without verifying or decrypting anything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fields {
    pub profile: Profile,
    pub kind: PublicKind,
    pub mailbox: String,
    pub generation: u32,
    pub recipient: Fingerprint,
}

/// What the opener expects the lock to be.
#[derive(Clone, Copy, Debug)]
pub struct Expected<'a> {
    pub kind: PublicKind,
    pub mailbox: &'a str,
    /// `None` takes any generation (the lock says which).
    pub generation: Option<u32>,
    /// The fingerprint of the key the lock must hold (the generation's primary key, as the caller
    /// knows it): a lock that holds any other key is refused, even if properly signed.
    pub locked: Fingerprint,
}

/// An opened lock: the locked key, its generation, and who signed the lock.
#[derive(Debug)]
pub struct Opened {
    pub key: SecretKey,
    pub generation: u32,
    pub signer: Fingerprint,
}

/// Locks `locked` (one generation's secret key) to `recipient`, signed by `signer` at `created`
/// (seconds since 1970). `mailbox` is bound byte for byte: the caller normalises it (case and the
/// rest) the same way here and in [`open`], or a lock made for one spelling will not open for another.
pub fn seal<R: RngCore + CryptoRng>(
    rng: &mut R,
    kind: PublicKind,
    mailbox: &str,
    generation: u32,
    locked: &SecretKey,
    recipient: &PublicKey,
    signer: &SecretKey,
    created: u32,
) -> Result<Vec<u8>, Error> {
    check_address(mailbox)?;
    let fields = Fields { profile: Profile::CURRENT, kind, mailbox: mailbox.to_owned(), generation, recipient: recipient.fingerprint() };
    let plain = bytes::Bytes::from_owner(locked.to_bytes()?);
    let mut local = crate::key::local_rng(rng)?;
    let rng = &mut local;
    let message = crate::message::encrypt(rng, &[recipient], plain)?;
    let head = fields_bytes(&fields);
    let bound = bound_bytes(&head, &message);
    let w = |e: pgp::errors::Error| Error::Write(e.to_string());
    let hashed = vec![
        Subpacket::regular(SubpacketData::SignatureCreationTime(Timestamp::from_secs(created))).map_err(w)?,
        Subpacket::regular(SubpacketData::IssuerFingerprint(signer.key.primary_key.fingerprint())).map_err(w)?,
    ];
    let signature = DetachedSignature::sign_binary_data_with_subpackets(
        &mut *rng,
        &signer.key.primary_key,
        &Password::empty(),
        SIGNATURE_HASH,
        bound.as_slice(),
        SubpacketConfig::UserDefined { hashed, unhashed: vec![] },
    )
    .map_err(w)?;
    // The whole signature packet, header and all (one OpenPGP-format packet, tag 2).
    let packet = pgp::ser::Serialize::to_bytes(&signature).map_err(w)?;

    let mut lock = head;
    lock.extend_from_slice(&u32::try_from(message.len()).map_err(|_| Error::TooLarge)?.to_be_bytes());
    lock.extend_from_slice(&message);
    lock.extend_from_slice(&u16::try_from(packet.len()).map_err(|_| Error::TooLarge)?.to_be_bytes());
    lock.extend_from_slice(&packet);
    if lock.len() > Profile::CURRENT.limits().lock_bytes {
        return Err(Error::TooLarge);
    }
    Ok(lock)
}

/// Reads a lock's fields and checks its shape (version, a known profile and kind, sizes) without
/// verifying or decrypting anything: what a server does on upload.
pub fn inspect(lock: &[u8]) -> Result<Fields, Error> {
    split(lock).map(|parts| parts.fields)
}

/// Opens a lock (`expected.mailbox` is compared byte for byte with the lock's: the caller must
/// normalise addresses the same way as when sealing): checks it is what `expected` says and is to `recipient`, verifies its signature
/// against the key `signer` gives for the issuer's fingerprint (`None` if that signer is not
/// accepted, e.g. not on the roster), and only then reads the message (exactly one PKESK, to the
/// recipient's subkey), decrypts the locked key and checks it is the `p1` secret key
/// `expected.locked` names.
pub fn open<R: RngCore + CryptoRng>(
    lock: &[u8],
    expected: Expected<'_>,
    recipient: &SecretKey,
    signer: impl FnOnce(&Fingerprint) -> Option<PublicKey>,
    rng: &mut R,
) -> Result<Opened, Error> {
    let parts = split(lock)?;
    let f = &parts.fields;
    if f.kind != expected.kind
        || f.mailbox != expected.mailbox
        || expected.generation.is_some_and(|g| g != f.generation)
        || f.recipient != recipient.public().fingerprint()
    {
        return Err(Error::LockMismatch);
    }

    // The signature: its header read here first, as for a key.
    let mut reader = Reader::new(parts.signature, |_| false);
    let packet = reader.next_packet().ok_or(Error::LockSignature)?.map_err(|_| Error::LockSignature)?;
    if packet.tag != tag::SIGNATURE || !reader.at_end() {
        return Err(Error::LockSignature);
    }
    match packets::signature_header(packet.content) {
        Some((6, 0x00, ids::SLH_DSA_SHAKE256S, ids::SHA3_512)) => {}
        _ => return Err(Error::LockSignature),
    }
    let signature = guard(|| DetachedSignature::from_bytes(parts.signature)).ok_or(Error::LockSignature)?.map_err(|_| Error::LockSignature)?;
    if signature.signature.typ() != Some(SignatureType::Binary) {
        return Err(Error::LockSignature);
    }
    let issuer = signed_issuer(&signature.signature).ok_or(Error::LockSignature)?;
    let signer_key = signer(&issuer).ok_or(Error::LockSigner)?;
    if signer_key.fingerprint() != issuer {
        return Err(Error::LockSigner);
    }
    let bound = bound_bytes(parts.head, parts.message);
    guard(|| signature.verify(&signer_key.key.primary_key, &bound)).ok_or(Error::LockSignature)?.map_err(|_| Error::LockSignature)?;

    // Verified: now the message may be read. It is to the recipient alone.
    let named = crate::message::scan(parts.message, Some(&[recipient.public().encryption_fingerprint()]))?;
    if named.len() != 1 {
        return Err(Error::LockFormat("a message to more than the recipient"));
    }
    let plain = crate::message::decrypt(recipient, parts.message, f.profile.limits().key_bytes)?;
    let key = check_secret_key(&plain, Some(&expected.locked), rng).map_err(|e| match e {
        KeyRefusal::WrongFingerprint => Error::LockMismatch,
        e => Error::Key(e),
    })?;
    Ok(Opened { key, generation: f.generation, signer: issuer })
}

/// The issuer of a lock signature, if its subpackets are exactly the two that [`seal`] writes.
fn signed_issuer(signature: &pgp::packet::Signature) -> Option<Fingerprint> {
    let config = signature.config()?;
    let ([created, issuer], []) = (config.hashed_subpackets.as_slice(), config.unhashed_subpackets.as_slice()) else {
        return None;
    };
    // Not critical, and the length written the one way `seal` writes it.
    let as_written = |p: &Subpacket| Subpacket::regular(p.data.clone()).is_ok_and(|r| r == *p);
    match (&created.data, &issuer.data) {
        (SubpacketData::SignatureCreationTime(_), SubpacketData::IssuerFingerprint(fp)) if as_written(created) && as_written(issuer) => {
            Fingerprint::from_pgp(fp)
        }
        _ => None,
    }
}

struct Parts<'a> {
    fields: Fields,
    head: &'a [u8],
    message: &'a [u8],
    signature: &'a [u8],
}

fn split(lock: &[u8]) -> Result<Parts<'_>, Error> {
    if lock.len() > Limits::largest().lock_bytes {
        return Err(Error::TooLarge);
    }
    let mut at = Cursor { buf: lock, pos: 0 };
    let version = at.byte()?;
    if version != VERSION {
        return Err(Error::LockVersion(version));
    }
    let profile_len = usize::from(at.byte()?);
    let profile = std::str::from_utf8(at.take(profile_len)?).map_err(|_| Error::LockProfile)?;
    let profile = Profile::from_id(profile).ok_or(Error::LockProfile)?;
    let limits = profile.limits();
    if lock.len() > limits.lock_bytes {
        return Err(Error::TooLarge);
    }
    let kind = PublicKind::from_code(at.byte()?).ok_or(Error::LockFormat("an unknown kind"))?;
    let mailbox_len = usize::from(at.u16()?);
    let mailbox = std::str::from_utf8(at.take(mailbox_len)?).map_err(|_| Error::LockFormat("a mailbox that isn't UTF-8"))?;
    check_address(mailbox)?;
    let generation = at.u32()?;
    let recipient = <[u8; 32]>::try_from(at.take(32)?).map(Fingerprint).map_err(|_| Error::LockFormat("short"))?;
    let head = lock.get(..at.pos).ok_or(Error::LockFormat("short"))?;
    let message_len = usize::try_from(at.u32()?).map_err(|_| Error::TooLarge)?;
    let message = at.take(message_len)?;
    let signature_len = usize::from(at.u16()?);
    if signature_len > limits.signature_bytes {
        return Err(Error::LockFormat("a signature that is too long"));
    }
    let signature = at.take(signature_len)?;
    if message.is_empty() || signature.is_empty() {
        return Err(Error::LockFormat("an empty message or signature"));
    }
    if at.pos != lock.len() {
        return Err(Error::LockFormat("trailing bytes"));
    }
    let fields = Fields { profile, kind, mailbox: mailbox.to_owned(), generation, recipient };
    Ok(Parts { fields, head, message, signature })
}

fn fields_bytes(f: &Fields) -> Vec<u8> {
    let id = f.profile.id().as_bytes();
    let mut out = Vec::with_capacity(48 + id.len() + f.mailbox.len());
    out.push(VERSION);
    out.push(u8::try_from(id.len()).unwrap_or(u8::MAX));
    out.extend_from_slice(id);
    out.push(f.kind.code());
    out.extend_from_slice(&u16::try_from(f.mailbox.len()).unwrap_or(u16::MAX).to_be_bytes());
    out.extend_from_slice(f.mailbox.as_bytes());
    out.extend_from_slice(&f.generation.to_be_bytes());
    out.extend_from_slice(&f.recipient.0);
    out
}

/// What the signature covers: the label, the fields from the version to the recipient, and the
/// SHA3-512 hash of the message.
pub(crate) fn bound_bytes(head: &[u8], message: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(LABEL.len() + head.len() + 64);
    out.extend_from_slice(LABEL);
    out.extend_from_slice(head);
    out.extend_from_slice(&Sha3_512::digest(message));
    out
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], Error> {
        let end = self.pos.checked_add(n).ok_or(Error::LockFormat("a length overflows"))?;
        let out = self.buf.get(self.pos..end).ok_or(Error::LockFormat("a field runs past the end"))?;
        self.pos = end;
        Ok(out)
    }
    fn byte(&mut self) -> Result<u8, Error> {
        self.take(1)?.first().copied().ok_or(Error::LockFormat("short"))
    }
    fn u16(&mut self) -> Result<u16, Error> {
        <[u8; 2]>::try_from(self.take(2)?).map(u16::from_be_bytes).map_err(|_| Error::LockFormat("short"))
    }
    fn u32(&mut self) -> Result<u32, Error> {
        <[u8; 4]>::try_from(self.take(4)?).map(u32::from_be_bytes).map_err(|_| Error::LockFormat("short"))
    }
}
