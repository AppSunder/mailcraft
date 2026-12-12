// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The recovery verifier: how a Recovery phrase or file proves itself without the server ever
//! holding it. It is one SLH-DSA-SHAKE-256s key pair (FIPS 205). From the seed the phrase or file
//! gives (the output of its Argon2id), HKDF-SHA-512 (RFC 5869, empty salt, the whole seed as its
//! input) derives FIPS 205's three 32-byte seeds, each with its own label:
//!
//! - `SK.seed`: `"MailCraft recovery verifier v1 SLH-DSA-SHAKE-256s SK.seed"`;
//! - `SK.prf`: `"MailCraft recovery verifier v1 SLH-DSA-SHAKE-256s SK.prf"`;
//! - `PK.seed`: `"MailCraft recovery verifier v1 SLH-DSA-SHAKE-256s PK.seed"`.
//!
//! The key pair is made from them with FIPS 205's `slh_keygen_internal`. The verifier
//! ([`Verifier`]) is the 64-byte public key, `PK.seed || PK.root`; a signature is one
//! SLH-DSA-SHAKE-256s signature, 29,792 bytes, made with FIPS 205's deterministic `slh_sign` and
//! the context string `"MailCraft recovery verifier v1"`. Making one takes about a second
//! natively, longer in the browser; checking one is quick.

use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::Sha512;
use slh_dsa::{Shake256s, Signature, SigningKey, VerifyingKey};
use zeroize::Zeroizing;

use crate::error::Error;

const LABEL_SK_SEED: &[u8] = b"MailCraft recovery verifier v1 SLH-DSA-SHAKE-256s SK.seed";
const LABEL_SK_PRF: &[u8] = b"MailCraft recovery verifier v1 SLH-DSA-SHAKE-256s SK.prf";
const LABEL_PK_SEED: &[u8] = b"MailCraft recovery verifier v1 SLH-DSA-SHAKE-256s PK.seed";
const LABEL_DUMMY: &[u8] = b"MailCraft recovery verifier v1 dummy";
const CONTEXT: &[u8] = b"MailCraft recovery verifier v1";

/// The shortest seed taken, in bytes.
pub const MIN_SEED: usize = 32;
/// A verifier's length: an SLH-DSA-SHAKE-256s public key.
pub const VERIFIER_LEN: usize = 64;
/// A signature's length: an SLH-DSA-SHAKE-256s signature.
pub const SIGNATURE_LEN: usize = 29_792;

/// The secret key, derived from a seed; it never leaves the device that has the phrase.
// lean: `slh-dsa` 0.0.3's key isn't wiped when dropped (its seeds stay in freed memory); wipe it
// when the crate offers `zeroize`.
pub struct VerifierKey {
    key: SigningKey<Shake256s>,
}

impl std::fmt::Debug for VerifierKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("VerifierKey(..)")
    }
}

/// The public key, which the server stores.
#[derive(Clone, PartialEq)]
pub struct Verifier {
    key: VerifyingKey<Shake256s>,
}

impl std::fmt::Debug for Verifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Verifier(..)")
    }
}

/// FIPS 205's three seeds, `SK.seed`, `SK.prf` and `PK.seed`, from `seed` (at least 32 bytes).
/// lean: HKDF's own state, which gives these seeds, isn't wiped, here or in [`DummyVerifiers::new`]:
/// `hkdf` 0.12 has no `zeroize`. Upgrade path: a version that does.
pub(crate) fn seeds(seed: &[u8]) -> Result<[Zeroizing<[u8; 32]>; 3], Error> {
    if seed.len() < MIN_SEED {
        return Err(Error::VerifierFormat);
    }
    let hk = Hkdf::<Sha512>::new(None, seed);
    let mut out = [Zeroizing::new([0u8; 32]), Zeroizing::new([0u8; 32]), Zeroizing::new([0u8; 32])];
    for (label, part) in [LABEL_SK_SEED, LABEL_SK_PRF, LABEL_PK_SEED].into_iter().zip(out.iter_mut()) {
        hk.expand(label, part.as_mut_slice()).map_err(|_| Error::VerifierFormat)?;
    }
    Ok(out)
}

/// Derives the verifier's key pair from `seed` (at least 32 bytes).
pub fn derive(seed: &[u8]) -> Result<VerifierKey, Error> {
    let [sk_seed, sk_prf, pk_seed] = seeds(seed)?;
    Ok(VerifierKey { key: SigningKey::<Shake256s>::slh_keygen_internal(sk_seed.as_slice(), sk_prf.as_slice(), pk_seed.as_slice()) })
}

/// Stand-in verifiers for addresses that have no Recovery phrase, so that an answer doesn't tell
/// whether an address exists. Any 64 bytes are a well-formed SLH-DSA-SHAKE-256s public key, so a
/// stand-in is 64 bytes from HKDF-SHA-512 and no key is made. The set is made once, when the server
/// starts ([`DummyVerifiers::new`]); [`DummyVerifiers::pick`] gives an address the same one every
/// time, by HMAC-SHA-512. The caller must make the unknown address's path otherwise the same as a
/// known one's: the address normalised the same way (case and the rest) before both the lookup and
/// `pick`, the same lookups, then [`Verifier::from_bytes`] and [`Verifier::verify`] on the bytes
/// picked, as on the bytes stored (checking a signature takes the same work whichever key it is).
/// It may call `pick` on every request, known address or not, so that the HMAC costs the same
/// either way.
pub struct DummyVerifiers {
    pick_key: Zeroizing<[u8; 64]>,
    set: Vec<[u8; VERIFIER_LEN]>,
}

impl std::fmt::Debug for DummyVerifiers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DummyVerifiers({})", self.set.len())
    }
}

/// The most stand-in verifiers a set holds.
pub const MAX_DUMMIES: usize = 1024;

impl DummyVerifiers {
    /// Makes `count` stand-in verifiers (1 to [`MAX_DUMMIES`]) from `server_secret`, a secret only
    /// the server knows (at least 32 bytes). The same secret and count give the same set.
    pub fn new(server_secret: &[u8], count: usize) -> Result<DummyVerifiers, Error> {
        if server_secret.len() < MIN_SEED || !(1..=MAX_DUMMIES).contains(&count) {
            return Err(Error::VerifierFormat);
        }
        let hk = Hkdf::<Sha512>::new(Some(LABEL_DUMMY), server_secret);
        let mut pick_key = Zeroizing::new([0u8; 64]);
        hk.expand(b"pick", pick_key.as_mut_slice()).map_err(|_| Error::VerifierFormat)?;
        let mut set = Vec::with_capacity(count);
        for i in 0..count {
            let mut verifier = [0u8; VERIFIER_LEN];
            let index = u32::try_from(i).map_err(|_| Error::VerifierFormat)?.to_be_bytes();
            hk.expand_multi_info(&[b"verifier ", &index], &mut verifier).map_err(|_| Error::VerifierFormat)?;
            set.push(verifier);
        }
        Ok(DummyVerifiers { pick_key, set })
    }

    /// The stored form of the stand-in verifier for `address`: [`VERIFIER_LEN`] bytes, the same
    /// each time for that address.
    pub fn pick(&self, address: &str) -> &[u8] {
        let Ok(mut mac) = Hmac::<Sha512>::new_from_slice(self.pick_key.as_slice()) else { return &[] };
        mac.update(address.as_bytes());
        let tag = mac.finalize().into_bytes();
        let first = tag.as_slice().first_chunk::<8>().copied().unwrap_or_default();
        // lean: a 64-bit value modulo at most 1024 is biased by under 2^-53; unseen.
        let len = u64::try_from(self.set.len()).unwrap_or(1).max(1);
        let index = usize::try_from(u64::from_be_bytes(first) % len).unwrap_or(0);
        self.set.get(index).map_or(&[], |v| v.as_slice())
    }
}

impl VerifierKey {
    /// The public half, for the server.
    pub fn verifier(&self) -> Verifier {
        Verifier { key: self.key.as_ref().clone() }
    }

    /// Signs `challenge`: [`SIGNATURE_LEN`] bytes, the same each time for the same key and
    /// challenge.
    pub fn sign(&self, challenge: &[u8]) -> Result<Vec<u8>, Error> {
        let signature = self.key.try_sign_with_context(challenge, CONTEXT, None).map_err(|_| Error::VerifierFormat)?;
        Ok(signature.to_vec())
    }
}

impl Verifier {
    /// The stored form: [`VERIFIER_LEN`] bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.key.to_vec()
    }

    /// Reads the stored form: any [`VERIFIER_LEN`] bytes.
    pub fn from_bytes(bytes: &[u8]) -> Result<Verifier, Error> {
        if bytes.len() != VERIFIER_LEN {
            return Err(Error::VerifierFormat);
        }
        VerifyingKey::<Shake256s>::try_from(bytes).map(|key| Verifier { key }).map_err(|_| Error::VerifierFormat)
    }

    /// Checks a signature over `challenge`.
    pub fn verify(&self, challenge: &[u8], signature: &[u8]) -> Result<(), Error> {
        if signature.len() != SIGNATURE_LEN {
            return Err(Error::VerifierFormat);
        }
        let signature = Signature::<Shake256s>::try_from(signature).map_err(|_| Error::VerifierFormat)?;
        self.key.try_verify_with_context(challenge, CONTEXT, &signature).map_err(|_| Error::VerifierSignature)
    }
}
