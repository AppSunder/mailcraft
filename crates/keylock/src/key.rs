// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `p1` keys: making one, and the strict check of a public or secret key against the profile.
//!
//! The check runs in this order, and stops at the first refusal:
//! 1. the size and the framing, and every packet's header, read here (`packets`): version 6, the
//!    primary SLH-DSA-SHAKE-256s (34), exactly one ML-KEM-1024+X448 subkey (36), every signature
//!    v6 by algorithm 34 over SHA3-512, no packet a `p1` key doesn't have. Any other algorithm
//!    (ML-DSA's 30 and 31, ML-KEM-768+X25519's 35, anything classical) is refused here, so nothing
//!    is verified before this passes;
//! 2. rPGP parses it, and writing it back must give the same bytes, so that nothing it skipped
//!    or mended goes unnoticed;
//! 3. no revocation, no expiry, exactly one direct-key signature and one subkey binding, each saying
//!    exactly what [`make_key`] writes there and nothing in its unhashed area (which no signature
//!    covers); then both verify. So a key has one form: nobody can change its bytes and keep it valid;
//! 4. the fingerprint the caller expects, and a trial encryption to the subkey. For a secret key,
//!    the trial message is decrypted again with it, and the primary key's SLH-DSA public key is
//!    derived again from its secret seeds (FIPS 205 `slh_keygen_internal`) and compared: rPGP
//!    doesn't check that a key's secret half belongs to its public one, so these two prove it. No
//!    signature is made.
//!
//! Everything after step 1 runs inside one `guard`, so a panic in rPGP on any of it is a refusal.
//!
//! lean: what this crate can't wipe or silence is inside its dependencies. rPGP 0.21.1 writes a
//! secret key packet's remaining secret fields, hex, to its `log` debug records while it parses
//! them, so a host must not enable debug-level logging for `pgp` in production (a library can't
//! cap that for the host: Cargo unifies `log`'s level features across the whole build); and `slh-dsa` 0.0.3's `SigningKey` (the
//! temporary in `slh_public_from_secret`, and rPGP's own) is not wiped when dropped. Upgrade path:
//! rPGP dropping that record and both crates wiping their secret keys, then bump the pins.

use pgp::composed::{Deserializable, KeyType, SignedKeyDetails, SignedPublicKey, SignedSecretKey, SignedSecretSubKey};
use pgp::crypto::aead::AeadAlgorithm;
use pgp::crypto::hash::HashAlgorithm;
use pgp::crypto::sym::SymmetricKeyAlgorithm;
use pgp::packet::PacketTrait;
use pgp::packet::{KeyFlags, PubKeyInner, Signature, SignatureConfig, SignatureType, Subpacket, SubpacketData};
use pgp::ser::Serialize;
use pgp::types::{KeyDetails, KeyVersion, Password, PlainSecretParams, PublicParams, SecretParams, Timestamp};
use rand_core::{CryptoRng, RngCore};
use slh_dsa::{Shake256s, SigningKey as SlhSigningKey};
use zeroize::Zeroizing;

use crate::error::{Error, KeyRefusal};
use crate::packets::{self, Reader, tag};
use crate::profile::{Profile, ids};
use crate::{Fingerprint, guard};

/// The hash every `p1` signature uses: SHA3-512.
pub(crate) const SIGNATURE_HASH: HashAlgorithm = HashAlgorithm::Sha3_512;

/// A public `p1` key that passed [`check_public_key`] (or was made here).
#[derive(Clone, Debug)]
pub struct PublicKey {
    pub(crate) key: SignedPublicKey,
    fingerprint: Fingerprint,
    subkey: Fingerprint,
}

/// A secret `p1` key: made by [`make_key`], or one that passed [`check_secret_key`]. Its secret
/// halves are held unprotected in memory; `Debug` shows only the fingerprint.
#[derive(Clone)]
pub struct SecretKey {
    pub(crate) key: SignedSecretKey,
    public: PublicKey,
}

impl std::fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SecretKey({})", self.public.fingerprint)
    }
}

impl PublicKey {
    /// The primary key's fingerprint: the key's identity.
    pub fn fingerprint(&self) -> Fingerprint {
        self.fingerprint
    }

    /// The encryption subkey's fingerprint: the recipient named in a v6 PKESK.
    pub fn encryption_fingerprint(&self) -> Fingerprint {
        self.subkey
    }

    /// The key's profile.
    pub fn profile(&self) -> Profile {
        Profile::P1
    }

    /// The transferable public key, unarmoured (RFC 9580 §10.1).
    pub fn to_bytes(&self) -> Result<Vec<u8>, Error> {
        self.key.to_bytes().map_err(|e| Error::Write(e.to_string()))
    }

    fn from_signed(key: SignedPublicKey) -> Result<PublicKey, KeyRefusal> {
        let fingerprint = Fingerprint::from_pgp(&key.primary_key.fingerprint()).ok_or(KeyRefusal::NotV6)?;
        let sub = key.public_subkeys.first().ok_or(KeyRefusal::SubkeyCount)?;
        let subkey = Fingerprint::from_pgp(&sub.key.fingerprint()).ok_or(KeyRefusal::NotV6)?;
        Ok(PublicKey { key, fingerprint, subkey })
    }
}

impl SecretKey {
    /// The public half.
    pub fn public(&self) -> &PublicKey {
        &self.public
    }

    /// The transferable secret key, unarmoured and unprotected (RFC 9580 §10.2): the primary and
    /// subkey secret-key packets, the direct-key signature and the subkey binding. This is what a
    /// Key Lock holds. The caller must never store or send it unencrypted: wiping covers this buffer
    /// only, not a copy.
    pub fn to_bytes(&self) -> Result<Zeroizing<Vec<u8>>, Error> {
        self.key.to_bytes().map(Zeroizing::new).map_err(|e| Error::Write(e.to_string()))
    }
}

/// Makes a `p1` key: an OpenPGP v6 key, SLH-DSA-SHAKE-256s primary that certifies and signs, one
/// ML-KEM-1024+X448 subkey for encryption, no expiry and no User ID, created at `created`
/// (seconds since 1970). Its two self-signatures use SHA3-512 and say it takes SEIPD v2 with
/// AES-256-OCB only. Each SLH-DSA-SHAKE-256s signature takes a while (about a second natively,
/// longer in the browser).
pub fn make_key<R: RngCore + CryptoRng>(rng: &mut R, created: u32) -> Result<SecretKey, Error> {
    let key = build(&mut local_rng(rng)?, created, &Shape::p1())?;
    let public = PublicKey::from_signed(key.to_public_key())?;
    Ok(SecretKey { key, public })
}

/// What [`build`] makes: `p1` by default; the tests change it to make keys the check refuses.
pub(crate) struct Shape {
    pub primary: KeyType,
    pub subkeys: Vec<KeyType>,
    pub hash: HashAlgorithm,
    pub direct_extra: Vec<SubpacketData>,
    pub binding_extra: Vec<SubpacketData>,
    pub user_id: Option<String>,
    pub revoke_key: bool,
    pub revoke_subkey: bool,
    /// Signatures of this type have no creation time.
    pub undated: Option<SignatureType>,
    /// The subkey's own creation time, if not the primary key's.
    pub subkey_created: Option<u32>,
}

impl Shape {
    pub(crate) fn p1() -> Shape {
        Shape {
            primary: KeyType::SlhDsaShake256s,
            subkeys: vec![KeyType::MlKem1024X448],
            hash: SIGNATURE_HASH,
            direct_extra: vec![],
            binding_extra: vec![],
            user_id: None,
            revoke_key: false,
            revoke_subkey: false,
            undated: None,
            subkey_created: None,
        }
    }
}

/// A generator of our own, seeded by one fallible draw from `rng`. rPGP's builders draw from the
/// generator they are given with no way to fail, so one that can fail (`OsRng` with no entropy)
/// would panic inside them; the draw is made here, where a failure is an error.
/// lean: the seed is wiped here, the generator's own state is not (`rand_chacha` 0.3 has no
/// `zeroize`). Upgrade path: a generator on this `rand_core` that wipes itself.
pub(crate) fn local_rng<R: RngCore + CryptoRng>(rng: &mut R) -> Result<rand_chacha::ChaCha20Rng, Error> {
    use rand_core::SeedableRng;
    let mut seed = Zeroizing::new([0u8; 32]);
    rng.try_fill_bytes(seed.as_mut_slice()).map_err(|e| Error::Write(format!("random numbers: {e}")))?;
    Ok(rand_chacha::ChaCha20Rng::from_seed(*seed))
}

/// Makes a v6 key of `shape`: rPGP makes the key material, and the packets and signatures are
/// put together here, with the shape's hash and the caller's time (rPGP's own builder signs with
/// SHA3-256 and reads the clock).
pub(crate) fn build<R: RngCore + CryptoRng>(rng: &mut R, created: u32, shape: &Shape) -> Result<SignedSecretKey, Error> {
    let w = |e: pgp::errors::Error| Error::Write(e.to_string());
    let at = Timestamp::from_secs(created);
    let (public, secret) = shape.primary.generate(&mut *rng).map_err(w)?;
    let inner = PubKeyInner::new(KeyVersion::V6, shape.primary.to_alg(), at, None, public).map_err(w)?;
    let primary = pgp::packet::SecretKey::new(pgp::packet::PublicKey::from_inner(inner).map_err(w)?, secret).map_err(w)?;
    let mut made_subkeys = vec![];
    for sub in &shape.subkeys {
        let (public, secret) = sub.generate(&mut *rng).map_err(w)?;
        let inner = PubKeyInner::new(KeyVersion::V6, sub.to_alg(), shape.subkey_created.map_or(at, Timestamp::from_secs), None, public).map_err(w)?;
        made_subkeys.push(pgp::packet::SecretSubkey::new(pgp::packet::PublicSubkey::from_inner(inner).map_err(w)?, secret).map_err(w)?);
    }
    let regular = |d: SubpacketData| Subpacket::regular(d).map_err(w);
    let config = |rng: &mut R, typ: SignatureType, hashed: Vec<SubpacketData>| -> Result<SignatureConfig, Error> {
        let mut c = SignatureConfig::v6(&mut *rng, typ, primary.algorithm(), shape.hash).map_err(w)?;
        let mut all = p1_subpackets(typ, at, primary.fingerprint());
        if shape.undated == Some(typ) {
            all.remove(0);
        }
        all.extend(hashed);
        c.hashed_subpackets = all.into_iter().map(regular).collect::<Result<_, Error>>()?;
        Ok(c)
    };

    let direct =
        config(rng, SignatureType::Key, shape.direct_extra.clone())?.sign_key(&primary, &Password::empty(), primary.public_key()).map_err(w)?;
    let mut revocations = vec![];
    if shape.revoke_key {
        revocations.push(config(rng, SignatureType::KeyRevocation, vec![])?.sign_key(&primary, &Password::empty(), primary.public_key()).map_err(w)?);
    }
    let mut users = vec![];
    if let Some(id) = &shape.user_id {
        let id = pgp::packet::UserId::from_str(Default::default(), id).map_err(w)?;
        let sig = config(rng, SignatureType::CertPositive, vec![])?
            .sign_certification(&primary, primary.public_key(), &Password::empty(), id.tag(), &id)
            .map_err(w)?;
        users.push(id.into_signed(sig));
    }

    let mut subkeys = vec![];
    for sub in made_subkeys {
        let mut sigs = vec![
            config(rng, SignatureType::SubkeyBinding, shape.binding_extra.clone())?
                .sign_subkey_binding(&primary, primary.public_key(), &Password::empty(), sub.public_key())
                .map_err(w)?,
        ];
        if shape.revoke_subkey {
            sigs.push(
                config(rng, SignatureType::SubkeyRevocation, vec![])?
                    .sign_subkey_binding(&primary, primary.public_key(), &Password::empty(), sub.public_key())
                    .map_err(w)?,
            );
        }
        subkeys.push(SignedSecretSubKey::new(sub, sigs));
    }
    let details = SignedKeyDetails::new(revocations, vec![direct], users, vec![]);
    Ok(SignedSecretKey::new(primary, details, vec![], subkeys))
}

/// What each signature of a `p1` key made at `at` says, in order: the one definition of it, for the
/// writer and the check. Every one is hashed and not marked critical.
fn p1_subpackets(typ: SignatureType, at: Timestamp, primary: pgp::types::Fingerprint) -> Vec<SubpacketData> {
    let mut all = vec![SubpacketData::SignatureCreationTime(at), SubpacketData::IssuerFingerprint(primary)];
    let mut flags = KeyFlags::default();
    match typ {
        SignatureType::Key => {
            flags.set_certify(true);
            flags.set_sign(true);
            let mut features = pgp::packet::Features::default();
            features.set_seipd_v2(true);
            all.extend([
                SubpacketData::KeyFlags(flags),
                SubpacketData::Features(features),
                SubpacketData::PreferredSymmetricAlgorithms(vec![SymmetricKeyAlgorithm::AES256].into()),
                SubpacketData::PreferredHashAlgorithms(vec![HashAlgorithm::Sha3_512].into()),
                SubpacketData::PreferredAeadAlgorithms(vec![(SymmetricKeyAlgorithm::AES256, AeadAlgorithm::Ocb)].into()),
            ]);
        }
        SignatureType::SubkeyBinding => {
            flags.set_encrypt_comms(true);
            flags.set_encrypt_storage(true);
            all.push(SubpacketData::KeyFlags(flags));
        }
        _ => {}
    }
    all
}

/// Checks that `bytes` is exactly a `p1` public key (a transferable public key, unarmoured) and,
/// when `expected` is given, that it has that fingerprint. A User ID or User Attribute is refused (a
/// `p1` key names no one), and so is anything else a `p1` key doesn't have. `rng` is for the trial encryption.
pub fn check_public_key<R: RngCore + CryptoRng>(bytes: &[u8], expected: Option<&Fingerprint>, rng: &mut R) -> Result<PublicKey, KeyRefusal> {
    prescan(bytes, Kind::Public)?;
    guard(|| {
        let key = SignedPublicKey::from_bytes(bytes).map_err(|_| KeyRefusal::Unreadable)?;
        same_bytes(&key, bytes)?;
        let subkey = key.public_subkeys.first().ok_or(KeyRefusal::SubkeyCount)?;
        // Made together: a subkey dated otherwise (in the future, say) is one others may not use.
        if subkey.key.created_at() != key.primary_key.created_at() {
            return Err(KeyRefusal::SignatureContent);
        }
        check_details(&key.details, &subkey.signatures, key.primary_key.created_at(), key.primary_key.fingerprint())?;
        key.verify_bindings().map_err(|_| KeyRefusal::BadSignature)?;
        let public = PublicKey::from_signed(key)?;
        if expected.is_some_and(|e| *e != public.fingerprint) {
            return Err(KeyRefusal::WrongFingerprint);
        }
        crate::message::encrypt(rng, &[&public], TRIAL).map_err(|_| KeyRefusal::TrialEncryption)?;
        Ok(public)
    })
    .ok_or(KeyRefusal::Unreadable)?
}

/// Checks that `bytes` is exactly an unprotected `p1` secret key with no User ID or User Attribute, as a Key Lock
/// holds one, and, when `expected` is given, that it has that fingerprint. The secret halves are
/// proven by a trial encryption to the subkey and decryption with it, and by deriving the primary
/// key's public halves from its secret seeds again.
pub fn check_secret_key<R: RngCore + CryptoRng>(bytes: &[u8], expected: Option<&Fingerprint>, rng: &mut R) -> Result<SecretKey, KeyRefusal> {
    prescan(bytes, Kind::Secret)?;
    guard(|| {
        let key = SignedSecretKey::from_bytes(bytes).map_err(|_| KeyRefusal::Unreadable)?;
        same_bytes(&key, bytes)?;
        let subkey = key.secret_subkeys.first().ok_or(KeyRefusal::SubkeyCount)?;
        // Made together: a subkey dated otherwise (in the future, say) is one others may not use.
        if subkey.key.created_at() != key.primary_key.created_at() {
            return Err(KeyRefusal::SignatureContent);
        }
        check_details(&key.details, &subkey.signatures, key.primary_key.created_at(), key.primary_key.fingerprint())?;
        // The public half's bindings, exactly as `check_public_key` verifies them (rPGP checks a
        // signing-capable subkey's back-signature only there), so a secret key passes only if its
        // public half would.
        let public_key = key.to_public_key();
        public_key.verify_bindings().map_err(|_| KeyRefusal::BadSignature)?;
        let public = PublicKey::from_signed(public_key)?;
        if expected.is_some_and(|e| *e != public.fingerprint) {
            return Err(KeyRefusal::WrongFingerprint);
        }
        let secret = SecretKey { key, public };
        let trial = crate::message::encrypt(rng, &[secret.public()], TRIAL).map_err(|_| KeyRefusal::TrialEncryption)?;
        match crate::message::decrypt(&secret, &trial, TRIAL.len()) {
            Ok(plain) if plain.as_slice() == TRIAL => {}
            _ => return Err(KeyRefusal::TrialEncryption),
        }
        if !primary_secret_matches(&secret.key) {
            return Err(KeyRefusal::PrimaryMismatch);
        }
        Ok(secret)
    })
    .ok_or(KeyRefusal::Unreadable)?
}

const TRIAL: &[u8] = b"p1 trial";

/// Whether the primary key's secret seeds give its public key: the SLH-DSA-SHAKE-256s secret key
/// is `SK.seed || SK.prf || PK.seed || PK.root` (FIPS 205 §9.1), and FIPS 205's
/// `slh_keygen_internal` on the three seeds must give back both the `PK.root` the secret key holds
/// and the public key the key packet carries. No signature is made.
pub(crate) fn primary_secret_matches(key: &SignedSecretKey) -> bool {
    let (SecretParams::Plain(PlainSecretParams::SlhDsaShake256s(secret)), PublicParams::SlhDsaShake256s(public)) =
        (key.primary_key.secret_params(), key.primary_key.public_params())
    else {
        return false;
    };
    let bytes = Zeroizing::new(secret.to_bytes());
    slh_public_from_secret(&bytes).is_some_and(|derived| {
        let public = public.key.to_bytes();
        derived.as_slice() == public.as_slice() && bytes.get(64..) == Some(public.as_slice())
    })
}

/// The SLH-DSA-SHAKE-256s public key (`PK.seed || PK.root`, 64 bytes) that FIPS 205's
/// `slh_keygen_internal` makes from the seeds at the front of a 128-byte secret key.
pub(crate) fn slh_public_from_secret(secret: &[u8; 128]) -> Option<[u8; 64]> {
    let (sk_seed, rest) = secret.split_first_chunk::<32>()?;
    let (sk_prf, rest) = rest.split_first_chunk::<32>()?;
    let (pk_seed, _) = rest.split_first_chunk::<32>()?;
    let key = SlhSigningKey::<Shake256s>::slh_keygen_internal(sk_seed, sk_prf, pk_seed);
    <[u8; 64]>::try_from(key.as_ref().to_bytes().as_slice()).ok()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Public,
    Secret,
}

/// Step 1: framing and packet headers, before rPGP reads anything.
fn prescan(bytes: &[u8], kind: Kind) -> Result<(), KeyRefusal> {
    if bytes.len() > Profile::P1.limits().key_bytes {
        return Err(KeyRefusal::TooLarge);
    }
    let (primary_tag, subkey_tag, other_primary, other_subkey) = match kind {
        Kind::Public => (tag::PUBLIC_KEY, tag::PUBLIC_SUBKEY, tag::SECRET_KEY, tag::SECRET_SUBKEY),
        Kind::Secret => (tag::SECRET_KEY, tag::SECRET_SUBKEY, tag::PUBLIC_KEY, tag::PUBLIC_SUBKEY),
    };
    let mut reader = Reader::new(bytes, |_| false);
    let mut first = true;
    let mut subkeys = 0usize;
    while let Some(packet) = reader.next_packet() {
        let packet = packet.map_err(KeyRefusal::Framing)?;
        if first {
            first = false;
            if packet.tag == other_primary {
                return Err(KeyRefusal::WrongKind);
            }
            if packet.tag != primary_tag {
                return Err(KeyRefusal::Framing("the first packet is not a primary key"));
            }
            key_packet(packet.content, kind, ids::SLH_DSA_SHAKE256S, KeyRefusal::PrimaryAlgorithm)?;
            continue;
        }
        match packet.tag {
            t if t == subkey_tag => {
                subkeys = subkeys.saturating_add(1);
                if subkeys > 1 {
                    return Err(KeyRefusal::SubkeyCount);
                }
                key_packet(packet.content, kind, ids::ML_KEM1024_X448, KeyRefusal::SubkeyAlgorithm)?;
            }
            tag::SIGNATURE => {
                let (version, _, alg, hash) = packets::signature_header(packet.content).ok_or(KeyRefusal::Framing("a short signature"))?;
                if version != 6 || alg != ids::SLH_DSA_SHAKE256S || hash != ids::SHA3_512 {
                    return Err(KeyRefusal::SignatureAlgorithm);
                }
            }
            tag::USER_ID => return Err(KeyRefusal::UserId),
            tag::USER_ATTRIBUTE => return Err(KeyRefusal::UserAttribute),
            t if t == other_primary || t == other_subkey => return Err(KeyRefusal::WrongKind),
            _ => return Err(KeyRefusal::UnexpectedPacket),
        }
    }
    if first {
        return Err(KeyRefusal::Framing("no packets"));
    }
    if subkeys != 1 {
        return Err(KeyRefusal::SubkeyCount);
    }
    Ok(())
}

/// A v6 key packet's version and algorithm, and for a secret key that its secret half is held
/// unprotected (S2K usage octet 0, RFC 9580 §5.5.3).
fn key_packet(body: &[u8], kind: Kind, algorithm: u8, wrong: KeyRefusal) -> Result<(), KeyRefusal> {
    let (version, alg) = packets::key_version_and_algorithm(body).ok_or(KeyRefusal::Framing("a short key packet"))?;
    if version != 6 {
        return Err(KeyRefusal::NotV6);
    }
    if alg != algorithm {
        return Err(wrong);
    }
    if kind == Kind::Secret {
        // version 1, created 4, algorithm 1, then a four-octet length of the public key material.
        let len = body.get(6..10).and_then(|l| <[u8; 4]>::try_from(l).ok()).ok_or(KeyRefusal::Framing("a short key packet"))?;
        let len = u32::from_be_bytes(len);
        let at = usize::try_from(len).ok().and_then(|l| l.checked_add(10)).ok_or(KeyRefusal::Framing("a key length overflows"))?;
        match body.get(at) {
            Some(0) => {}
            Some(_) => return Err(KeyRefusal::Protected),
            None => return Err(KeyRefusal::Framing("a secret key packet without its secret")),
        }
    }
    Ok(())
}

/// Step 2: rPGP must have read exactly what was sent. The copy written back is wiped, as it holds
/// a secret key's secret halves when it is one.
/// lean: rPGP 0.21 copies the primary's secret seeds through a small array of its own on the way,
/// here and in `SecretKey::to_bytes`, and doesn't wipe it. Upgrade path: an rPGP that does.
fn same_bytes(key: &impl Serialize, bytes: &[u8]) -> Result<(), KeyRefusal> {
    let mut again = Zeroizing::new(Vec::with_capacity(bytes.len()));
    match key.to_writer(&mut *again) {
        Ok(()) if again.as_slice() == bytes => Ok(()),
        _ => Err(KeyRefusal::Unreadable),
    }
}

/// Step 3, before any signature is verified: revocations, expiry, and that the key has one direct-key
/// signature and one subkey binding that say what [`p1_subpackets`] does, and nothing else. Other
/// implementations judge what an unexpected subpacket means in their own ways (Sequoia refuses keys
/// rPGP takes), so none is allowed.
fn check_details(details: &SignedKeyDetails, bindings: &[Signature], created: Timestamp, primary: pgp::types::Fingerprint) -> Result<(), KeyRefusal> {
    if !details.revocation_signatures.is_empty() || bindings.iter().any(|s| s.typ() == Some(SignatureType::SubkeyRevocation)) {
        return Err(KeyRefusal::Revoked);
    }
    // The prescan refuses both by their packet type already.
    if !details.users.is_empty() || !details.user_attributes.is_empty() {
        return Err(KeyRefusal::UnexpectedPacket);
    }
    let ([direct], [binding]) = (details.direct_signatures.as_slice(), bindings) else {
        return Err(KeyRefusal::SignatureCount);
    };
    for (sig, typ) in [(direct, SignatureType::Key), (binding, SignatureType::SubkeyBinding)] {
        if sig.typ() != Some(typ) {
            return Err(KeyRefusal::UnexpectedPacket);
        }
        no_expiry(sig)?;
        let config = sig.config().ok_or(KeyRefusal::Unreadable)?;
        let expected = p1_subpackets(typ, created, primary.clone()).into_iter().map(Subpacket::regular);
        let expected = expected.collect::<Result<Vec<_>, _>>().map_err(|_| KeyRefusal::Unreadable)?;
        if !config.unhashed_subpackets.is_empty() || config.hashed_subpackets != expected {
            return Err(KeyRefusal::SignatureContent);
        }
    }
    Ok(())
}

/// No key expiration and no signature expiration (a zero duration means none, RFC 9580 §5.2.3.13):
/// every such hashed subpacket is looked at, not only the first.
fn no_expiry(sig: &Signature) -> Result<(), KeyRefusal> {
    let config = sig.config().ok_or(KeyRefusal::Unreadable)?;
    for p in &config.hashed_subpackets {
        if let SubpacketData::KeyExpirationTime(d) | SubpacketData::SignatureExpirationTime(d) = &p.data
            && d.as_secs() != 0
        {
            return Err(KeyRefusal::Expires);
        }
    }
    Ok(())
}
