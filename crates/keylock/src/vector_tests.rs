// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! RFC 9980 Appendix A, run here and not only in rPGP's own tests, as the RFC prints them:
//!
//! - A.7 (SLH-DSA-SHAKE-256s with ML-KEM-1024+X448), `p1`'s algorithms: the key, the detached
//!   signature, and the primary's public key derived again from its secret seeds, against an
//!   answer made by another implementation than the one this crate derives with;
//! - A.4.3, a message to an ML-KEM-1024+X448 subkey (A.4's primary is ML-DSA-87+Ed448, which `p1`
//!   refuses, but its subkey is `p1`'s algorithm): the header check and decryption;
//! - A.3 (ML-DSA-65+Ed25519 with ML-KEM-768+X25519): refused by header, key and message.

use pgp::composed::{Deserializable, DetachedSignature, Message, SignedPublicKey, SignedSecretKey};
use pgp::types::{KeyDetails, Password, PlainSecretParams, PublicParams, SecretParams};

use crate::key::{primary_secret_matches, slh_public_from_secret};
use crate::tests::rng;
use crate::{Fingerprint, KeyRefusal, MessageRefusal, check_message_headers, check_public_key};

const A7_SK: &str = include_str!("../testdata/rfc9980-a7-sk.asc");
const A7_PK: &str = include_str!("../testdata/rfc9980-a7-pk.asc");
const A7_SIGNATURE: &str = include_str!("../testdata/rfc9980-a7-signature.asc");
const A7_PRIMARY: &str = "72fff84863aeba67f0d1d7691173247dd427533b9d7ee76011c6f77f2ce9fa7a";
const A7_SUBKEY: &str = "570a5bbab93169876a8240da35a1ada7ba8a640aabe3ab467c797214844df15f";
/// A.7.2's primary public key, `PK.seed || PK.root`, as its key packet carries it (read out of
/// the armour with a few lines of Python, not with this crate or rPGP).
const A7_PRIMARY_PUBLIC: &str =
    "266fa62166fcdb796f2230c02a425b54f546a79211653090cbc48f322841ea461066949d3dba8e3c0ea58857b18ebc95115abddf7eb033f1d29c1c8d25bf5415";

const A4_SK: &str = include_str!("../testdata/rfc9980-a4-sk.asc");
const A4_MESSAGE: &str = include_str!("../testdata/rfc9980-a4-message.asc");
const A4_SUBKEY: &str = "65090e147a8116ab7f62ab4ec7aae59d9e6532feb2af230c73cdc869fbc60c8f";

const A3_PK: &str = include_str!("../testdata/rfc9980-a3-pk.asc");
const A3_MESSAGE: &str = include_str!("../testdata/rfc9980-a3-message.asc");
const A3_SUBKEY: &str = "7dae8fbce23022607167af72a002e774e0ca379a2d7ae072384e1e8fde3265e4";

#[test]
fn a_7_1_secret_key() {
    let (key, _) = SignedSecretKey::from_string(A7_SK).unwrap();
    assert_eq!(key.primary_key.fingerprint().to_string(), A7_PRIMARY);
    assert_eq!(key.secret_subkeys.len(), 1);
    assert_eq!(key.secret_subkeys[0].key.fingerprint().to_string(), A7_SUBKEY);
    key.verify_bindings().unwrap();
}

#[test]
fn a_7_2_public_key() {
    let (key, _) = SignedPublicKey::from_string(A7_PK).unwrap();
    assert_eq!(key.primary_key.fingerprint().to_string(), A7_PRIMARY);
    key.verify_bindings().unwrap();
}

#[test]
fn a_7_3_detached_signature() {
    let (pk, _) = SignedPublicKey::from_string(A7_PK).unwrap();
    let (sig, _) = DetachedSignature::from_string(A7_SIGNATURE).unwrap();
    sig.verify(&pk, b"Testing\n").unwrap();
    assert!(sig.verify(&pk, b"Testing!").is_err());
}

/// The primary key's consistency check, against the RFC's key: FIPS 205 `slh_keygen_internal` on
/// the seeds in A.7.1's secret key gives exactly the public key in A.7.2. A seed changed is found
/// out.
#[test]
fn a_7_primary_public_key_derived_from_its_secret_seeds() {
    let (sk, _) = SignedSecretKey::from_string(A7_SK).unwrap();
    assert!(primary_secret_matches(&sk));
    let SecretParams::Plain(PlainSecretParams::SlhDsaShake256s(secret)) = sk.primary_key.secret_params() else { panic!("not SLH-DSA") };
    let secret = secret.to_bytes();
    let derived = slh_public_from_secret(&secret).unwrap();
    assert_eq!(hex(&derived), A7_PRIMARY_PUBLIC);
    let (pk, _) = SignedPublicKey::from_string(A7_PK).unwrap();
    let PublicParams::SlhDsaShake256s(public) = pk.primary_key.public_params() else { panic!("not SLH-DSA") };
    assert_eq!(hex(&public.key.to_bytes()), A7_PRIMARY_PUBLIC);
    // SK.seed and PK.seed each change the public key.
    for at in [0, 31, 64, 95] {
        let mut changed = secret;
        changed[at] ^= 1;
        assert_ne!(hex(&slh_public_from_secret(&changed).unwrap()), A7_PRIMARY_PUBLIC, "byte {at}");
    }
}

/// The RFC's A.7 key is `p1`'s algorithms, but not `p1` as this crate makes it: its signatures
/// aren't over SHA3-512, and the check says so by header.
#[test]
fn a_7_2_public_key_against_p1() {
    let bytes = dearmour(A7_PK);
    assert_eq!(check_public_key(&bytes, None, &mut rng(1)).unwrap_err(), KeyRefusal::SignatureAlgorithm);
}

/// A.4.3 is a v6 PKESK to an ML-KEM-1024+X448 subkey and SEIPD v2: the header check reads it, and
/// rPGP decrypts it with A.4.1's key.
#[test]
fn a_4_3_message_to_ml_kem_1024() {
    let bytes = dearmour(A4_MESSAGE);
    let subkey = Fingerprint::from_hex(A4_SUBKEY).unwrap();
    assert_eq!(check_message_headers(&bytes, &[subkey]), Ok(()));
    assert_eq!(check_message_headers(&bytes, &[Fingerprint([0; 32])]), Err(MessageRefusal::UnknownRecipient));
    let (sk, _) = SignedSecretKey::from_string(A4_SK).unwrap();
    let (message, _) = Message::from_string(A4_MESSAGE).unwrap();
    let mut message = message.decrypt(&Password::empty(), &sk).unwrap();
    assert_eq!(message.as_data_string().unwrap(), "Testing\n");
}

/// A.3's algorithms are refused by header: the key by its ML-DSA-65+Ed25519 primary (30), the
/// message by its ML-KEM-768+X25519 PKESK (35).
#[test]
fn a_3_refused_by_header() {
    assert_eq!(check_public_key(&dearmour(A3_PK), None, &mut rng(1)).unwrap_err(), KeyRefusal::PrimaryAlgorithm);
    let subkey = Fingerprint::from_hex(A3_SUBKEY).unwrap();
    assert_eq!(check_message_headers(&dearmour(A3_MESSAGE), &[subkey]), Err(MessageRefusal::PkeskAlgorithm));
}

pub(crate) fn dearmour(text: &str) -> Vec<u8> {
    let mut out = vec![];
    let mut reader = pgp::armor::Dearmor::new(text.as_bytes());
    std::io::Read::read_to_end(&mut reader, &mut out).unwrap();
    out
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
