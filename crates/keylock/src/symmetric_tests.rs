// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::profile::Profile;
use crate::symmetric::{Argon2Params, MAX_ADDRESS, SymmetricKind, VERSION, associated_data, inspect, open, open_bytes, seal, seal_with};
use crate::tests::rng;
use crate::{Error, Fingerprint, KeyRefusal, SecretKey};

/// The cheapest parameters allowed, so the tests run quickly.
const CHEAP: Argon2Params = Argon2Params { memory_kib: 19 * 1024, passes: 2, lanes: 1 };
const ADDRESS: &str = "kit@example.org";
/// A `p1` lock's header: version, "p1" with its length, kind, Argon2id parameters, salt, nonce.
const HEADER: usize = 45;

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// One of the test keys (made once: see `tests::key`); `_seed` only names the test.
fn key(_seed: u64) -> SecretKey {
    crate::tests::key(3)
}

#[test]
fn round_trip() {
    let k = key(199);
    let fp = k.public().fingerprint();
    let lock = seal(&mut rng(200), SymmetricKind::Password, ADDRESS, b"correct horse", CHEAP, &k).unwrap();
    assert_eq!(lock[0], VERSION);
    assert_eq!(&lock[1..4], b"\x02p1");
    let header = inspect(&lock).unwrap();
    assert_eq!((header.profile, header.kind, header.params), (Profile::P1, SymmetricKind::Password, CHEAP));
    let opened = open(&lock, SymmetricKind::Password, ADDRESS, b"correct horse", &fp, &mut rng(201)).unwrap();
    assert_eq!(opened.public().fingerprint(), fp);
}

#[test]
fn another_key_than_expected_is_refused() {
    let k = key(212);
    let lock = seal(&mut rng(213), SymmetricKind::Password, ADDRESS, b"pw", CHEAP, &k).unwrap();
    let other = Fingerprint([3; 32]);
    assert_eq!(open(&lock, SymmetricKind::Password, ADDRESS, b"pw", &other, &mut rng(214)).unwrap_err(), Error::LockMismatch);
    // A lock that holds something other than a key opens, but isn't taken.
    let salt_nonce = [5u8; 28];
    let junk = seal_with(SymmetricKind::Password, ADDRESS, b"pw", CHEAP, Profile::P1, &salt_nonce, b"not a key").unwrap();
    let fp = k.public().fingerprint();
    assert!(matches!(open(&junk, SymmetricKind::Password, ADDRESS, b"pw", &fp, &mut rng(214)).unwrap_err(), Error::Key(KeyRefusal::Framing(_))));
}

/// Fixed secret, salt, nonce and parameters: the lock's bytes must not change.
#[test]
fn known_answer() {
    let salt_nonce: [u8; 28] = std::array::from_fn(|i| i as u8);
    let lock = seal_with(SymmetricKind::RecoveryPhrase, ADDRESS, b"phrase", CHEAP, Profile::P1, &salt_nonce, b"locked key").unwrap();
    assert_eq!(hex(&lock[..33]), "010270310200004c000000000200000001000102030405060708090a0b0c0d0e0f");
    assert_eq!(hex(&lock[33..HEADER]), "101112131415161718191a1b");
    assert_eq!(hex(&lock[HEADER..]), KAT);
    assert_eq!(open_bytes(&lock, SymmetricKind::RecoveryPhrase, ADDRESS, b"phrase").unwrap().as_slice(), b"locked key");
}

const KAT: &str = "a5167073a626907ae91a28182ce857d63dc54820fc9160188122";

#[test]
fn the_wrong_secret_address_or_kind_fails() {
    let salt_nonce = [6u8; 28];
    let lock = seal_with(SymmetricKind::AppPassword, ADDRESS, b"s3cret", CHEAP, Profile::P1, &salt_nonce, b"key").unwrap();
    assert_eq!(open_bytes(&lock, SymmetricKind::AppPassword, ADDRESS, b"s3cret!").unwrap_err(), Error::LockOpen);
    assert_eq!(open_bytes(&lock, SymmetricKind::AppPassword, "maya@example.org", b"s3cret").unwrap_err(), Error::LockOpen);
    assert_eq!(open_bytes(&lock, SymmetricKind::Password, ADDRESS, b"s3cret").unwrap_err(), Error::LockMismatch);
}

#[test]
fn every_header_field_is_bound() {
    let salt_nonce = [7u8; 28];
    let lock = seal_with(SymmetricKind::Password, ADDRESS, b"pw", CHEAP, Profile::P1, &salt_nonce, b"key").unwrap();
    // The kind, as another kind the opener expects.
    let mut kind = lock.clone();
    kind[4] = SymmetricKind::Invite.code();
    assert_eq!(open_bytes(&kind, SymmetricKind::Invite, ADDRESS, b"pw").unwrap_err(), Error::LockOpen);
    // Each Argon2id parameter (changed by 4, still in range), the salt and the nonce: the
    // associated data no longer matches.
    for at in [8, 12, 16, 17, 32, 33, HEADER - 1] {
        let mut changed = lock.clone();
        changed[at] ^= 4;
        assert_eq!(open_bytes(&changed, SymmetricKind::Password, ADDRESS, b"pw").unwrap_err(), Error::LockOpen, "byte {at}");
    }
    let mut body = lock.clone();
    let last = body.len() - 1;
    body[last] ^= 1;
    assert_eq!(open_bytes(&body, SymmetricKind::Password, ADDRESS, b"pw").unwrap_err(), Error::LockOpen);
}

#[test]
fn unknown_and_older_versions_and_profiles_are_refused() {
    let salt_nonce = [8u8; 28];
    let lock = seal_with(SymmetricKind::Password, ADDRESS, b"pw", CHEAP, Profile::P1, &salt_nonce, b"key").unwrap();
    for version in [0u8, 2, 255] {
        let mut changed = lock.clone();
        changed[0] = version;
        assert_eq!(inspect(&changed).unwrap_err(), Error::LockVersion(version));
        assert_eq!(open_bytes(&changed, SymmetricKind::Password, ADDRESS, b"pw").unwrap_err(), Error::LockVersion(version));
    }
    let mut p2 = lock.clone();
    p2[3] = b'2';
    assert_eq!(inspect(&p2).unwrap_err(), Error::LockProfile);
    let mut long = lock.clone();
    long[1] = 3;
    assert_eq!(inspect(&long).unwrap_err(), Error::LockProfile);
    let mut kind = lock.clone();
    kind[4] = 99;
    assert!(matches!(inspect(&kind).unwrap_err(), Error::LockFormat(_)));
    assert!(matches!(inspect(&lock[..HEADER + 10]).unwrap_err(), Error::LockFormat(_)));
}

#[test]
fn argon2_parameters_out_of_range_are_refused() {
    let k = key(204);
    for params in [
        Argon2Params { memory_kib: 1024, ..CHEAP },
        Argon2Params { passes: 1, ..CHEAP },
        Argon2Params { lanes: 0, ..CHEAP },
        Argon2Params { memory_kib: u32::MAX, ..CHEAP },
        Argon2Params { memory_kib: 256 * 1024 + 1, ..CHEAP },
        Argon2Params { passes: 1000, ..CHEAP },
    ] {
        assert_eq!(seal(&mut rng(204), SymmetricKind::Password, ADDRESS, b"pw", params, &k).unwrap_err(), Error::Argon2Params);
    }
    let lock = seal_with(SymmetricKind::Password, ADDRESS, b"pw", CHEAP, Profile::P1, &[9; 28], b"key").unwrap();
    let mut huge = lock.clone();
    huge[5..9].copy_from_slice(&u32::MAX.to_be_bytes());
    assert_eq!(inspect(&huge).unwrap_err(), Error::Argon2Params);
    assert_eq!(Argon2Params::RECOMMENDED.check(), Ok(()));
}

#[test]
fn the_longest_fields_fit_and_more_is_refused() {
    let k = key(206);
    let address = "a".repeat(MAX_ADDRESS);
    let lock = seal(&mut rng(207), SymmetricKind::Invite, &address, b"x", CHEAP, &k).unwrap();
    // The secret key, the header and the tag: 61,755 + 45 + 16.
    assert_eq!(lock.len(), 61_816);
    let max = Profile::P1.limits().lock_bytes;
    assert!(lock.len() <= max);
    assert_eq!(seal(&mut rng(208), SymmetricKind::Invite, &format!("{address}a"), b"x", CHEAP, &k).unwrap_err(), Error::Address);
    assert_eq!(seal(&mut rng(208), SymmetricKind::Invite, "", b"x", CHEAP, &k).unwrap_err(), Error::Address);
    // At the limit, a lock is made and read; one byte more is refused, sealing or reading.
    let at_max = vec![0; max - HEADER - 16];
    let lock = seal_with(SymmetricKind::Invite, ADDRESS, b"x", CHEAP, Profile::P1, &[0; 28], &at_max).unwrap();
    assert_eq!(lock.len(), max);
    inspect(&lock).unwrap();
    let over = vec![0; max - HEADER - 15];
    assert_eq!(seal_with(SymmetricKind::Invite, ADDRESS, b"x", CHEAP, Profile::P1, &[0; 28], &over).unwrap_err(), Error::TooLarge);
    let mut longer = lock.clone();
    longer.push(0);
    assert_eq!(inspect(&longer).unwrap_err(), Error::TooLarge);
}

#[test]
fn associated_data_is_label_header_and_address() {
    let lock = seal_with(SymmetricKind::PasskeyPrf, ADDRESS, b"prf", CHEAP, Profile::P1, &[10; 28], b"key").unwrap();
    let aad = associated_data(&lock, ADDRESS).unwrap();
    assert_eq!(&aad[..22], b"MailCraft key lock v1\0");
    assert_eq!(&aad[22..22 + HEADER], &lock[..HEADER]);
    assert_eq!(&aad[22 + HEADER..24 + HEADER], &(ADDRESS.len() as u16).to_be_bytes());
    assert_eq!(&aad[24 + HEADER..], ADDRESS.as_bytes());
}

#[test]
fn hostile_locks_never_panic() {
    let lock = seal_with(SymmetricKind::Password, ADDRESS, b"pw", CHEAP, Profile::P1, &[11; 28], b"key").unwrap();
    for cut in 0..lock.len() {
        let _ = inspect(&lock[..cut]);
        let _ = associated_data(&lock[..cut], ADDRESS);
    }
}

#[test]
fn a_tag_without_ciphertext_is_refused() {
    let lock = seal_with(SymmetricKind::Password, ADDRESS, b"pw", CHEAP, Profile::P1, &[8u8; 28], b"").unwrap();
    assert_eq!(lock.len(), HEADER + 16);
    assert_eq!(inspect(&lock).unwrap_err(), Error::LockFormat("no ciphertext after its header"));
    assert_eq!(open_bytes(&lock, SymmetricKind::Password, ADDRESS, b"pw").unwrap_err(), Error::LockFormat("no ciphertext after its header"));
}

/// A generator with no entropy: its fallible call fails; the infallible ones, which `seal` must
/// not use, give zeros.
struct Empty;
impl rand_core::RngCore for Empty {
    fn next_u32(&mut self) -> u32 {
        0
    }
    fn next_u64(&mut self) -> u64 {
        0
    }
    fn fill_bytes(&mut self, bytes: &mut [u8]) {
        bytes.fill(0);
    }
    fn try_fill_bytes(&mut self, _: &mut [u8]) -> Result<(), rand_core::Error> {
        Err(rand_core::Error::new("no entropy"))
    }
}
impl rand_core::CryptoRng for Empty {}

#[test]
fn a_generator_that_fails_is_an_error_not_a_panic() {
    let k = key(0);
    assert!(matches!(seal(&mut Empty, SymmetricKind::Password, ADDRESS, b"pw", CHEAP, &k), Err(Error::Write(_))));
}
