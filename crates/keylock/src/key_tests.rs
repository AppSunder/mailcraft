// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

use pgp::composed::{EncryptionCaps, KeyType, SecretKeyParamsBuilder, SignedSecretKey, SubkeyParamsBuilder};
use pgp::crypto::hash::HashAlgorithm;
use pgp::packet::{KeyFlags, SignatureType, SubpacketData};
use pgp::ser::Serialize;
use pgp::types::{Duration, KeyDetails, KeyVersion, Timestamp};

use crate::key::{Shape, build};
use crate::packets::tag;
use crate::tests::{CREATED, key, rng, split};
use crate::{Fingerprint, KeyRefusal, Profile, check_public_key, check_secret_key, make_key};

fn public_bytes(key: &SignedSecretKey) -> Vec<u8> {
    key.to_public_key().to_bytes().unwrap()
}

fn shaped(seed: u64, change: impl FnOnce(&mut Shape)) -> SignedSecretKey {
    let mut shape = Shape::p1();
    change(&mut shape);
    build(&mut rng(seed), CREATED, &shape).unwrap()
}

#[test]
fn a_made_key_passes_both_checks() {
    let mut r = rng(1);
    let key = make_key(&mut r, CREATED).unwrap();
    let public = key.public().to_bytes().unwrap();
    let secret = key.to_bytes().unwrap();
    let fp = key.public().fingerprint();
    let checked = check_public_key(&public, Some(&fp), &mut r).unwrap();
    assert_eq!(checked.fingerprint(), fp);
    assert_eq!(checked.encryption_fingerprint(), key.public().encryption_fingerprint());
    assert_eq!(checked.profile(), crate::Profile::P1);
    let again = check_secret_key(&secret, Some(&fp), &mut r).unwrap();
    assert_eq!(again.public().fingerprint(), fp);
    // The sizes measured for the profile.
    assert_eq!(public.len(), PUBLIC_LEN);
    assert_eq!(secret.len(), SECRET_LEN);
    assert!(secret.len() <= Profile::P1.limits().key_bytes);
    // v6, two SLH-DSA-SHAKE-256s self-signatures over SHA3-512, no User ID.
    let packets = split(&public);
    assert_eq!(packets.iter().filter(|p| p.0 == tag::USER_ID).count(), 0);
    let sigs: Vec<_> = packets.iter().filter(|p| p.0 == tag::SIGNATURE).collect();
    assert_eq!(sigs.len(), 2);
    for (_, body, _) in sigs {
        assert_eq!((body[0], body[2], body[3]), (6, 34, 14));
    }
    let algorithms: Vec<_> = packets.iter().filter(|p| p.0 != tag::SIGNATURE).map(|p| (p.0, p.1[0], p.1[5])).collect();
    assert_eq!(algorithms, [(tag::PUBLIC_KEY, 6, 34), (tag::PUBLIC_SUBKEY, 6, 36)]);
}

/// A `p1` key's size in bytes, public and secret, as measured.
const PUBLIC_LEN: usize = 61_504;
const SECRET_LEN: usize = 61_755;

#[test]
fn a_user_id_is_refused_in_both_kinds_of_key() {
    let key = shaped(2, |s| s.user_id = Some("someone@example.org".into()));
    assert_eq!(check_public_key(&public_bytes(&key), None, &mut rng(3)).unwrap_err(), KeyRefusal::UserId);
    assert_eq!(check_secret_key(&key.to_bytes().unwrap(), None, &mut rng(3)).unwrap_err(), KeyRefusal::UserId);
    // The canonical key, with none, passes.
    let plain = key_without_user_id();
    check_public_key(&public_bytes(&plain), None, &mut rng(3)).unwrap();
}

fn key_without_user_id() -> SignedSecretKey {
    shaped(2, |_| {})
}

#[test]
fn a_user_attribute_is_refused() {
    let public = public_bytes(&key_without_user_id());
    let first = split(&public)[0].2.clone();
    let mut with = public[..first.end].to_vec();
    with.extend_from_slice(&[0xC0 | tag::USER_ATTRIBUTE, 3, 1, 2, 3]);
    with.extend_from_slice(&public[first.end..]);
    assert_eq!(check_public_key(&with, None, &mut rng(3)).unwrap_err(), KeyRefusal::UserAttribute);
}

#[test]
fn a_v4_key_is_refused() {
    let key = SecretKeyParamsBuilder::default()
        .version(KeyVersion::V4)
        .key_type(KeyType::Ed25519)
        .can_certify(true)
        .can_sign(true)
        .primary_user_id("v4@example.org".into())
        .subkey(SubkeyParamsBuilder::default().version(KeyVersion::V4).key_type(KeyType::X25519).can_encrypt(EncryptionCaps::All).build().unwrap())
        .build()
        .unwrap()
        .generate(rng(4))
        .unwrap();
    assert_eq!(check_public_key(&public_bytes(&key), None, &mut rng(5)).unwrap_err(), KeyRefusal::NotV6);
    // With a signature broken too: still refused by its version, so nothing was verified.
    let mut broken = public_bytes(&key);
    let last = split(&broken).into_iter().rfind(|p| p.0 == tag::SIGNATURE).unwrap().2;
    broken[last.end - 1] ^= 0x01;
    assert_eq!(check_public_key(&broken, None, &mut rng(5)).unwrap_err(), KeyRefusal::NotV6);
}

#[test]
fn a_librepgp_v5_key_is_refused_by_its_version() {
    let mut bytes = key(0).public().to_bytes().unwrap();
    let first = split(&bytes)[0].2.clone();
    // The version octet is the first byte of the first packet's body (after a 3-byte header here).
    let header = first.end - first.start - split(&bytes)[0].1.len();
    bytes[first.start + header] = 5;
    assert_eq!(check_public_key(&bytes, None, &mut rng(7)).unwrap_err(), KeyRefusal::NotV6);
}

#[test]
fn a_classical_v6_key_is_refused() {
    let key = shaped(8, |s| {
        s.primary = KeyType::Ed25519;
        s.subkeys = vec![KeyType::X25519];
    });
    assert_eq!(check_public_key(&public_bytes(&key), None, &mut rng(9)).unwrap_err(), KeyRefusal::PrimaryAlgorithm);
}

/// The algorithms RFC 9980 has besides `p1`'s are refused by the key packet's header: ML-DSA-65+Ed25519
/// (30) and ML-DSA-87+Ed448 (31) as the primary, ML-KEM-768+X25519 (35) as the subkey.
#[test]
fn other_post_quantum_algorithms_are_refused_by_header() {
    let key = shaped(46, |s| {
        s.primary = KeyType::MlDsa65Ed25519;
        s.subkeys = vec![KeyType::MlKem768X25519];
    });
    assert_eq!(check_public_key(&public_bytes(&key), None, &mut rng(47)).unwrap_err(), KeyRefusal::PrimaryAlgorithm);
    let key = shaped(48, |s| s.primary = KeyType::MlDsa87Ed448);
    assert_eq!(check_public_key(&public_bytes(&key), None, &mut rng(49)).unwrap_err(), KeyRefusal::PrimaryAlgorithm);
    // A `p1` key whose subkey packet says ML-KEM-768+X25519 (35), or X448 alone (26), is refused
    // by that octet.
    let bytes = crate::tests::key(0).public().to_bytes().unwrap();
    let (_, body, range) = split(&bytes).into_iter().find(|p| p.0 == tag::PUBLIC_SUBKEY).unwrap();
    for alg in [35, 26] {
        let mut changed = bytes.clone();
        changed[range.end - body.len() + 5] = alg;
        assert_eq!(check_public_key(&changed, None, &mut rng(51)).unwrap_err(), KeyRefusal::SubkeyAlgorithm, "{alg}");
    }
}

/// A signature whose header names another algorithm (30, 31, 35 or a classical one) is refused
/// before any signature is verified.
#[test]
fn a_signature_by_another_algorithm_is_refused_by_header() {
    let bytes = key(0).public().to_bytes().unwrap();
    for sig in split(&bytes).into_iter().filter(|p| p.0 == tag::SIGNATURE) {
        let at = sig.2.end - sig.1.len() + 2;
        for alg in [30, 31, 35, 27, 22] {
            let mut changed = bytes.clone();
            changed[at] = alg;
            assert_eq!(check_public_key(&changed, None, &mut rng(52)).unwrap_err(), KeyRefusal::SignatureAlgorithm, "{alg}");
        }
    }
}

#[test]
fn a_classical_subkey_is_refused() {
    let key = shaped(10, |s| s.subkeys = vec![KeyType::X25519]);
    assert_eq!(check_public_key(&public_bytes(&key), None, &mut rng(11)).unwrap_err(), KeyRefusal::SubkeyAlgorithm);
}

#[test]
fn a_second_subkey_or_none_is_refused() {
    let key = shaped(12, |s| s.subkeys = vec![KeyType::MlKem1024X448, KeyType::MlKem1024X448]);
    assert_eq!(check_public_key(&public_bytes(&key), None, &mut rng(13)).unwrap_err(), KeyRefusal::SubkeyCount);
    let key = shaped(14, |s| s.subkeys = vec![]);
    assert_eq!(check_public_key(&public_bytes(&key), None, &mut rng(15)).unwrap_err(), KeyRefusal::SubkeyCount);
}

/// SHA3-512 is the one hash: a key signed over SHA-512 is refused, and so is any other hash octet,
/// before anything is verified.
#[test]
fn any_hash_but_sha3_512_is_refused_before_anything_is_verified() {
    let key = shaped(16, |s| s.hash = HashAlgorithm::Sha512);
    assert_eq!(check_public_key(&public_bytes(&key), None, &mut rng(17)).unwrap_err(), KeyRefusal::SignatureAlgorithm);
    let bytes = crate::tests::key(0).public().to_bytes().unwrap();
    for sig in split(&bytes).into_iter().filter(|p| p.0 == tag::SIGNATURE) {
        let at = sig.2.end - sig.1.len() + 3;
        // SHA-256, SHA-384, SHA-512, SHA-224, SHA3-256.
        for hash in [8, 9, 10, 11, 12] {
            let mut changed = bytes.clone();
            changed[at] = hash;
            assert_eq!(check_public_key(&changed, None, &mut rng(17)).unwrap_err(), KeyRefusal::SignatureAlgorithm, "{hash}");
        }
    }
}

#[test]
fn an_expiring_key_or_subkey_is_refused() {
    // A zero expiry (none) first does not hide a real one after it.
    let key = shaped(18, |s| {
        s.direct_extra = vec![SubpacketData::KeyExpirationTime(Duration::from_secs(0)), SubpacketData::KeyExpirationTime(Duration::from_secs(86_400))]
    });
    assert_eq!(check_public_key(&public_bytes(&key), None, &mut rng(19)).unwrap_err(), KeyRefusal::Expires);
    let key = shaped(20, |s| s.binding_extra = vec![SubpacketData::KeyExpirationTime(Duration::from_secs(86_400))]);
    assert_eq!(check_public_key(&public_bytes(&key), None, &mut rng(21)).unwrap_err(), KeyRefusal::Expires);
    let key = shaped(22, |s| s.direct_extra = vec![SubpacketData::SignatureExpirationTime(Duration::from_secs(86_400))]);
    assert_eq!(check_public_key(&public_bytes(&key), None, &mut rng(23)).unwrap_err(), KeyRefusal::Expires);
}

#[test]
fn a_revoked_key_or_subkey_is_refused() {
    let key = shaped(24, |s| s.revoke_key = true);
    assert_eq!(check_public_key(&public_bytes(&key), None, &mut rng(25)).unwrap_err(), KeyRefusal::Revoked);
    let key = shaped(26, |s| s.revoke_subkey = true);
    assert_eq!(check_public_key(&public_bytes(&key), None, &mut rng(27)).unwrap_err(), KeyRefusal::Revoked);
}

#[test]
fn a_bad_binding_or_self_signature_is_refused() {
    let bytes = key(0).public().to_bytes().unwrap();
    let packets = split(&bytes);
    let sigs: Vec<_> = packets.iter().filter(|p| p.0 == tag::SIGNATURE).map(|p| p.2.clone()).collect();
    assert_eq!(sigs.len(), 2);
    for range in sigs {
        // A byte of the SLH-DSA signature (29,792 bytes at the packet's end): its randomizer, its
        // FORS part and its hypertree part.
        for back in [29_792 - 3, 20_000, 1] {
            let mut changed = bytes.clone();
            changed[range.end - back] ^= 0x01;
            assert_eq!(check_public_key(&changed, None, &mut rng(29)).unwrap_err(), KeyRefusal::BadSignature, "{back}");
        }
    }
}

#[test]
fn the_expected_fingerprint_must_match() {
    let other = Fingerprint([7; 32]);
    let bytes = key(0).public().to_bytes().unwrap();
    assert_eq!(check_public_key(&bytes, Some(&other), &mut rng(31)).unwrap_err(), KeyRefusal::WrongFingerprint);
}

#[test]
fn a_secret_key_is_not_a_public_one_and_the_other_way() {
    let key = key(0);
    let secret = key.to_bytes().unwrap();
    let public = key.public().to_bytes().unwrap();
    assert_eq!(check_public_key(&secret, None, &mut rng(33)).unwrap_err(), KeyRefusal::WrongKind);
    assert_eq!(check_secret_key(&public, None, &mut rng(33)).unwrap_err(), KeyRefusal::WrongKind);
}

#[test]
fn a_protected_secret_key_is_refused() {
    let mut bytes = key(0).to_bytes().unwrap().to_vec();
    let (_, body, range) = split(&bytes)[0].clone();
    let header = range.len() - body.len();
    let len = u32::from_be_bytes([body[6], body[7], body[8], body[9]]) as usize;
    bytes[range.start + header + 10 + len] = 253;
    assert_eq!(check_secret_key(&bytes, None, &mut rng(35)).unwrap_err(), KeyRefusal::Protected);
}

#[test]
fn another_key_s_secret_subkey_is_found_out() {
    // A secret key whose subkey's secret half is another key's: the trial decryption fails.
    let (a, b) = (key(0), key(1));
    let a_bytes = a.to_bytes().unwrap();
    let b_bytes = b.to_bytes().unwrap();
    let (a_sub, b_sub) = (
        split(&a_bytes).into_iter().find(|p| p.0 == tag::SECRET_SUBKEY).unwrap(),
        split(&b_bytes).into_iter().find(|p| p.0 == tag::SECRET_SUBKEY).unwrap(),
    );
    // Same public half (a's), b's secret: the last 120 bytes are X448's 56 and ML-KEM's 64-byte
    // seed; then ML-KEM's seed alone.
    for n in [120, 64] {
        let mut mixed = a_bytes.to_vec();
        mixed[a_sub.2.end - n..a_sub.2.end].copy_from_slice(&b_bytes[b_sub.2.end - n..b_sub.2.end]);
        assert_eq!(check_secret_key(&mixed, None, &mut rng(38)).unwrap_err(), KeyRefusal::TrialEncryption, "{n}");
    }
}

#[test]
fn another_key_s_secret_primary_is_found_out() {
    // The same with the primary key: its secret key (SK.seed, SK.prf, PK.seed and PK.root, 32
    // bytes each, at the packet's end) is partly another key's. Deriving the public key again from
    // the seeds finds it.
    let (a, b) = (key(0), key(1));
    let a_bytes = a.to_bytes().unwrap();
    let b_bytes = b.to_bytes().unwrap();
    let (a_primary, b_primary) = (split(&a_bytes)[0].2.clone(), split(&b_bytes)[0].2.clone());
    // All of it, then SK.seed, PK.seed and PK.root alone. (SK.prf only makes a signature's
    // randomness: any value gives valid signatures, so it can't be found out and needn't be.)
    for (from, to) in [(128, 0), (128, 96), (64, 32), (32, 0)] {
        let mut mixed = a_bytes.to_vec();
        mixed[a_primary.end - from..a_primary.end - to].copy_from_slice(&b_bytes[b_primary.end - from..b_primary.end - to]);
        assert_eq!(check_secret_key(&mixed, None, &mut rng(45)).unwrap_err(), KeyRefusal::PrimaryMismatch, "{from}..{to}");
    }
}

#[test]
fn framing_and_size_are_checked() {
    let bytes = key(0).public().to_bytes().unwrap();
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(matches!(check_public_key(&trailing, None, &mut rng(40)).unwrap_err(), KeyRefusal::Framing(_)));
    let mut legacy = bytes.clone();
    legacy[0] = 0x99;
    assert!(matches!(check_public_key(&legacy, None, &mut rng(40)).unwrap_err(), KeyRefusal::Framing(_)));
    // The size limit: the profile's largest key is read (and refused for what it is), one byte
    // more is refused by its size.
    let max = Profile::P1.limits().key_bytes;
    assert_ne!(check_public_key(&vec![0xc6; max], None, &mut rng(40)).unwrap_err(), KeyRefusal::TooLarge);
    assert_eq!(check_public_key(&vec![0xc6; max + 1], None, &mut rng(40)).unwrap_err(), KeyRefusal::TooLarge);
    assert_ne!(check_secret_key(&vec![0xc5; max], None, &mut rng(40)).unwrap_err(), KeyRefusal::TooLarge);
    assert_eq!(check_secret_key(&vec![0xc5; max + 1], None, &mut rng(40)).unwrap_err(), KeyRefusal::TooLarge);
    assert!(check_public_key(&[], None, &mut rng(40)).is_err());
    // A packet a p1 key doesn't have (a padding packet) is refused.
    let mut padded = bytes.clone();
    padded.extend_from_slice(&crate::tests::packet(tag::PADDING, &[0; 8]));
    assert_eq!(check_public_key(&padded, None, &mut rng(40)).unwrap_err(), KeyRefusal::UnexpectedPacket);
}

#[test]
fn hostile_bytes_never_panic() {
    let key = key(0);
    let public = key.public().to_bytes().unwrap();
    let secret = key.to_bytes().unwrap().to_vec();
    for bytes in [&public, &secret] {
        for cut in (0..bytes.len()).step_by(1013) {
            let _ = check_public_key(&bytes[..cut], None, &mut rng(42));
            let _ = check_secret_key(&bytes[..cut], None, &mut rng(42));
        }
        for at in (0..bytes.len()).step_by(1499) {
            let mut changed = bytes.to_vec();
            changed[at] ^= 0xa5;
            let _ = check_public_key(&changed, None, &mut rng(42));
            let _ = check_secret_key(&changed, None, &mut rng(42));
        }
    }
}

/// `public` with `subpacket` (length octet, type octet, body) added to the unhashed area of its
/// `nth` signature, every length set right: the key still reads back byte for byte and every
/// signature still verifies.
fn with_unhashed(public: &[u8], nth: usize, subpacket: &[u8]) -> Vec<u8> {
    let (_, body, range) = split(public).into_iter().filter(|p| p.0 == tag::SIGNATURE).nth(nth).unwrap();
    // Version 6: version, type, algorithm, hash, then the hashed area (a four-octet length).
    let at = 8 + u32::from_be_bytes(body[4..8].try_into().unwrap()) as usize;
    assert_eq!(body[at..at + 4], [0; 4], "a made key has nothing there");
    let mut new = body[..at].to_vec();
    new.extend_from_slice(&u32::try_from(subpacket.len()).unwrap().to_be_bytes());
    new.extend_from_slice(subpacket);
    new.extend_from_slice(&body[at + 4..]);
    [&public[..range.start], &crate::tests::packet(tag::SIGNATURE, &new), &public[range.end..]].concat()
}

/// A small, well-formed signature to embed: a v4 RSA key binding signature with a one-octet MPI.
const EMBEDDED: [u8; 13] = [4, 0x19, 1, 8, 0, 0, 0, 0, 0, 0, 0, 8, 0xFF];

#[test]
fn anything_in_a_signature_s_unhashed_area_is_refused() {
    let public = key(0).public().to_bytes().unwrap();
    // An unknown critical subpacket (type 100), and an embedded signature (type 32).
    let unknown = [2, 0x80 | 100, 0];
    let embedded = [&[14, 32], &EMBEDDED[..]].concat();
    // The direct-key signature, then the subkey binding.
    for nth in [0, 1] {
        for subpacket in [&unknown[..], &embedded[..]] {
            let changed = with_unhashed(&public, nth, subpacket);
            assert_eq!(check_public_key(&changed, None, &mut rng(62)).unwrap_err(), KeyRefusal::SignatureContent, "{nth}");
        }
    }
}

/// Each signature must say exactly what `make_key` writes: anything more, less or in another order is
/// refused, whatever it means. Other implementations refuse some of these keys (checked with
/// Sequoia), so accepting one here would give a mailbox key nobody else can encrypt to.
#[test]
fn a_signature_that_says_anything_else_is_refused() {
    let extras = [
        SubpacketData::Other(32, EMBEDDED.to_vec().into()), // read back as an embedded signature
        SubpacketData::IssuerKeyId([7; 8].into()),
        SubpacketData::IssuerFingerprint(key(0).key.primary_key.fingerprint()),
        SubpacketData::SignatureCreationTime(Timestamp::from_secs(CREATED)),
        SubpacketData::KeyFlags(KeyFlags::default()),
        SubpacketData::Experimental(100, vec![0].into()),
    ];
    let mut keys = vec![];
    for (i, extra) in extras.into_iter().enumerate() {
        let i = i as u64;
        keys.push((format!("direct {extra:?}"), shaped(400 + i, |s| s.direct_extra = vec![extra.clone()])));
        keys.push((format!("binding {extra:?}"), shaped(420 + i, |s| s.binding_extra = vec![extra.clone()])));
    }
    for typ in [SignatureType::Key, SignatureType::SubkeyBinding] {
        keys.push((format!("undated {typ:?}"), shaped(440, |s| s.undated = Some(typ))));
    }
    for at in [1, CREATED + 1, u32::MAX] {
        keys.push((format!("subkey made at {at}"), shaped(441, |s| s.subkey_created = Some(at))));
    }
    for (what, key) in keys {
        assert_eq!(check_public_key(&public_bytes(&key), None, &mut rng(62)).unwrap_err(), KeyRefusal::SignatureContent, "{what}");
        assert_eq!(check_secret_key(&key.to_bytes().unwrap(), None, &mut rng(62)).unwrap_err(), KeyRefusal::SignatureContent, "{what}");
    }
}

/// Nobody can change a key's bytes and keep it valid: not by repeating a signature, nor by writing
/// a packet's length another way.
#[test]
fn a_key_has_one_form() {
    let public = key(0).public().to_bytes().unwrap();
    // The primary key's packet: the others are long enough that a five-octet length is the only one.
    let (_, body, range) = split(&public)[0].clone();
    let longer = [&crate::tests::packet(tag::PUBLIC_KEY, &body), &public[range.end..]].concat();
    assert_ne!(longer, public);
    assert_eq!(check_public_key(&longer, None, &mut rng(63)).unwrap_err(), KeyRefusal::Unreadable);
    for (_, _, range) in split(&public).into_iter().filter(|p| p.0 == tag::SIGNATURE) {
        let twice = [&public[..range.end], &public[range.start..]].concat();
        assert_eq!(check_public_key(&twice, None, &mut rng(64)).unwrap_err(), KeyRefusal::SignatureCount);
        let none = [&public[..range.start], &public[range.end..]].concat();
        assert!(matches!(check_public_key(&none, None, &mut rng(65)).unwrap_err(), KeyRefusal::SignatureCount | KeyRefusal::Unreadable));
    }
}
