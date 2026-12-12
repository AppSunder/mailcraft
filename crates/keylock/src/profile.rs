// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The key profiles: what a mailbox key is made of, and how large its keys, locks and signatures
//! may be. `p1` is the only one; a later profile comes as a new key generation, and keys of an
//! older one stay readable.

/// A key profile. Every Key Lock stores its id (among the signed fields of a public-key lock). A
/// key's own bytes hold no id: they are plain OpenPGP packets, and the key checks recognise the
/// profile from those.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Profile {
    /// OpenPGP v6; primary SLH-DSA-SHAKE-256s (RFC 9980, algorithm 34), which certifies and signs;
    /// one encryption subkey ML-KEM-1024+X448 (algorithm 36), whose protection is ML-KEM-1024's
    /// alone (the X448 half is there because OpenPGP has no ML-KEM-only algorithm, and is counted
    /// as worth nothing; an ML-KEM-only subkey, once OpenPGP and rPGP have one, would be a new
    /// profile); every signature over SHA3-512; no expiry; messages are v6 PKESK and SEIPD
    /// v2 with AES-256-OCB.
    P1,
}

/// Every profile this version knows, the current one last. A key or lock whose profile is not here
/// is refused.
pub const PROFILES: &[Profile] = &[Profile::P1];

/// How large a profile's pieces may be, in decoded bytes. A reader refuses anything over them
/// before it parses it; a host sizes its request bodies and stored columns from them (the
/// largest over every profile it accepts: [`Limits::largest`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Limits {
    /// A transferable public or secret key: a Mailbox Key upload, or the key inside a lock.
    pub key_bytes: usize,
    /// A stored Key Lock, symmetric or public-key.
    pub lock_bytes: usize,
    /// One OpenPGP signature packet, header and all: a public-key lock's signature field.
    pub signature_bytes: usize,
}

impl Limits {
    /// The largest of each limit over every profile in [`PROFILES`]: what a host must allow when it
    /// doesn't yet know which profile a key or lock is.
    pub const fn largest() -> Limits {
        let mut out = Limits { key_bytes: 0, lock_bytes: 0, signature_bytes: 0 };
        let mut i = 0;
        while i < PROFILES.len() {
            let l = PROFILES[i].limits();
            if l.key_bytes > out.key_bytes {
                out.key_bytes = l.key_bytes;
            }
            if l.lock_bytes > out.lock_bytes {
                out.lock_bytes = l.lock_bytes;
            }
            if l.signature_bytes > out.signature_bytes {
                out.signature_bytes = l.signature_bytes;
            }
            i += 1;
        }
        out
    }
}

impl Profile {
    /// The profile a new key is made to.
    pub const CURRENT: Profile = Profile::P1;

    /// The id a Key Lock stores: `"p1"`. Exported key bytes don't hold it.
    pub fn id(self) -> &'static str {
        match self {
            Profile::P1 => "p1",
        }
    }

    /// The profile with this id, if it is in [`PROFILES`].
    pub fn from_id(id: &str) -> Option<Profile> {
        PROFILES.iter().copied().find(|p| p.id() == id)
    }

    /// How large this profile's keys, locks and signatures may be.
    ///
    /// `p1`: an SLH-DSA-SHAKE-256s signature is 29,792 bytes and a key made here carries two, so a key is
    /// about 62 KB and a public-key lock (a locked key, its message framing and one more
    /// signature) about 94 KB. Keys and locks are capped at 128 KiB, a lock's signature
    /// packet at 32 KiB.
    pub const fn limits(self) -> Limits {
        match self {
            Profile::P1 => Limits { key_bytes: 128 * 1024, lock_bytes: 128 * 1024, signature_bytes: 32 * 1024 },
        }
    }
}

/// RFC 9580 §9.1 and RFC 9980 algorithm ids, and the other numbers of the profile.
pub(crate) mod ids {
    /// SLH-DSA-SHAKE-256s (RFC 9980 §6).
    pub const SLH_DSA_SHAKE256S: u8 = 34;
    /// ML-KEM-1024+X448 (RFC 9980 §4).
    pub const ML_KEM1024_X448: u8 = 36;
    /// AES-256 (RFC 9580 §9.3).
    pub const AES256: u8 = 9;
    /// OCB (RFC 9580 §9.6).
    pub const OCB: u8 = 2;
    /// SHA3-512 (RFC 9580 §9.5): the one hash a `p1` signature uses. SLH-DSA-SHAKE-256s is built on
    /// SHAKE-256, so the whole signature rests on one hash family (Keccak).
    pub const SHA3_512: u8 = 14;
}
