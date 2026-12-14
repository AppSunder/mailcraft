// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Encrypting at Send (#30 part 7): what is encrypted is read back with the secret half of the
//! recipients' and the owner's keys (made here, from a seed: production code never opens a private
//! key), the signed part goes inside when the message was signed first, and what can't be encrypted
//! is held and never sent in the clear. Every name and message is invented.

use std::sync::Arc;

use mailcraft_model::digital_signature::SignatureFormat;
use mailcraft_model::encrypting::{EncryptTo, Encryption};
use mailcraft_model::signing::SigningKey;
use mailcraft_model::sync::SendUp;
use mailcraft_model::{Address, Body, Message, Original};
use pgp::composed::{EncryptionCaps, KeyType, Message as PgpMessage, SecretKeyParamsBuilder, SignedPublicKey, SignedSecretKey, SubkeyParamsBuilder};
use pgp::crypto::ecc_curve::ECCCurve;
use pgp::ser::Serialize;
use pgp::types::{KeyVersion, Password};
use rand::rngs::StdRng;
use rand::{RngCore, SeedableRng};

use crate::encrypting::encrypt_with;
use crate::signing::{Refused, sign_outbox_with, sign_sends_with};

const NOW: i64 = 4_000_000_000;
/// Inside the test certificates validity (2020 to 2060).
const SMIME_NOW: i64 = 2_000_000_000;
const SMIME_MAYA: &[u8] = include_bytes!("../../../crates/smime/testdata/maya.enc.der");
const SMIME_OWNER: &[u8] = include_bytes!("../../../crates/smime/testdata/owner.enc.der");
const SMIME_KIT: &[u8] = include_bytes!("../../../crates/smime/testdata/kit.enc.der");
const FAKE_SIGNATURE: &str = "-----BEGIN PGP SIGNATURE-----\n\niQEzBAABCAAdFiEE\n=abcd\n-----END PGP SIGNATURE-----\n";

pub(crate) fn secret(user_id: &str, seed: u64) -> SignedSecretKey {
    let mut params = SecretKeyParamsBuilder::default();
    params.version(KeyVersion::V4).key_type(KeyType::Ed25519Legacy).can_certify(true).can_sign(true).primary_user_id(user_id.into());
    let mut sub = SubkeyParamsBuilder::default();
    sub.version(KeyVersion::V4).key_type(KeyType::ECDH(ECCCurve::Curve25519Legacy)).can_sign(false).can_encrypt(EncryptionCaps::All);
    params.subkeys(vec![sub.build().unwrap()]);
    params.build().unwrap().generate(StdRng::seed_from_u64(seed)).unwrap()
}

pub(crate) fn public(secret: &SignedSecretKey) -> Vec<u8> {
    SignedPublicKey::from(secret.clone()).to_bytes().unwrap()
}

fn seeded(seed: u64) -> impl FnMut(&mut [u8]) -> bool {
    let mut rng = StdRng::seed_from_u64(seed);
    move |buf| {
        rng.fill_bytes(buf);
        true
    }
}

fn message(id: u64) -> Message {
    Message {
        id,
        from: Address::new("Ada", "ada@mail.example"),
        to: vec![Address::new("Maya", "maya@lumen.example")],
        subject: "Rota".into(),
        date: 1_790_000_000,
        message_id: format!("rota.{id}@mail.example"),
        body: Body { text: "The vault code is 4417.\n".into(), html: None },
        ..Message::default()
    }
}

/// [`message`] with Kit written to blind.
fn with_bcc(id: u64) -> Message {
    Message { bcc: vec![Address::new("", "kit@lumen.example")], ..message(id) }
}

fn plan(format: SignatureFormat, recipients: Vec<(&str, Vec<u8>, bool)>) -> Encryption {
    Encryption {
        format,
        recipients: recipients
            .into_iter()
            .map(|(address, key, own)| EncryptTo { address: address.into(), fingerprint: "AB".repeat(20), key: Arc::new(key), own })
            .collect(),
        own_address: "ada@mail.example".into(),
    }
}

/// What the owner of `secret` reads out of the armoured message in a PGP/MIME body.
fn read(sent: &Message, secret: &SignedSecretKey) -> Option<Vec<u8>> {
    read_bytes(sent.original_bytes()?, secret)
}

pub(crate) fn read_bytes(body: &[u8], secret: &SignedSecretKey) -> Option<Vec<u8>> {
    let text = String::from_utf8_lossy(body);
    let start = text.find("-----BEGIN PGP MESSAGE-----")?;
    let end = text.find("-----END PGP MESSAGE-----")? + "-----END PGP MESSAGE-----".len();
    let armoured = text.get(start..end)?.replace("\r\n", "\n");
    let (message, _) = PgpMessage::from_string(&armoured).ok()?;
    let mut decrypted = message.decrypt(&Password::empty(), secret).ok()?;
    decrypted.as_data_vec().ok()
}

fn no_own(_: SignatureFormat, _: &str, _: Option<&str>, _: i64) -> Result<Vec<u8>, String> {
    Err("none of your own keys could be found".into())
}

#[test]
fn an_openpgp_message_is_encrypted_to_the_recipients_and_the_owner() {
    let (maya, ada, kit) = (secret("Maya <maya@lumen.example>", 71), secret("Ada <ada@mail.example>", 72), secret("Kit <kit@lumen.example>", 73));
    let mut m = message(1);
    m.to.push(Address::new("Kit", "kit@lumen.example"));
    m.encrypt_with =
        Some(plan(SignatureFormat::OpenPgp, vec![("maya@lumen.example", public(&maya), false), ("kit@lumen.example", public(&kit), false)]));
    // The owner's own key isn't in the plan: found by the host, here handed in.
    let own = |format: SignatureFormat, address: &str, _: Option<&str>, _: i64| {
        assert_eq!((format, address), (SignatureFormat::OpenPgp, "ada@mail.example"));
        Ok(public(&ada))
    };
    encrypt_with(&mut m, NOW, &mut seeded(1), &own).unwrap();
    let entity = mailcraft_mime_model::signable(&m);
    for key in [&maya, &ada, &kit] {
        assert_eq!(read(&m, key).as_deref(), Some(entity.as_slice()));
    }
    assert!(!mailcraft_mime_model::encryption_missing(&m));
    assert!(m.blind_copies.is_empty());
    // What goes out: the headers, and nothing of the text in the clear.
    let wire = mailcraft_mime_model::write(&m, &mailcraft_mime_model::WriteOptions::default());
    let text = String::from_utf8_lossy(&wire);
    assert!(text.contains("multipart/encrypted") && text.contains("Subject: Rota"), "{text}");
    assert!(!text.contains("4417"), "{text}");
}

/// The key ids of the encrypted session keys in an armoured OpenPGP message.
fn key_ids(body: &[u8]) -> Vec<String> {
    let text = String::from_utf8_lossy(body);
    let start = text.find("-----BEGIN PGP MESSAGE-----").unwrap();
    let end = text.find("-----END PGP MESSAGE-----").unwrap() + "-----END PGP MESSAGE-----".len();
    let armoured = text[start..end].replace("\r\n", "\n");
    let (message, _) = PgpMessage::from_string(&armoured).unwrap();
    let PgpMessage::Encrypted { esk, .. } = message else { panic!("encrypted") };
    esk.iter()
        .filter_map(|e| match e {
            pgp::composed::Esk::PublicKeyEncryptedSessionKey(p) => p.id().ok().map(|id| format!("{id:?}")),
            _ => None,
        })
        .collect()
}

#[test]
fn an_openpgp_bcc_recipient_gets_a_message_of_their_own_and_is_in_nobody_elses() {
    let (maya, ada, kit) = (secret("Maya <maya@lumen.example>", 71), secret("Ada <ada@mail.example>", 72), secret("Kit <kit@lumen.example>", 73));
    let mut m = with_bcc(30);
    m.encrypt_with = Some(plan(
        SignatureFormat::OpenPgp,
        vec![("maya@lumen.example", public(&maya), false), ("kit@lumen.example", public(&kit), false), ("ada@mail.example", public(&ada), true)],
    ));
    encrypt_with(&mut m, NOW, &mut seeded(30), &no_own).unwrap();
    let entity = mailcraft_mime_model::signable(&m);
    // The message to everybody else: Maya and the owner read it, Kit can't.
    assert_eq!(read(&m, &maya).as_deref(), Some(entity.as_slice()));
    assert_eq!(read(&m, &ada).as_deref(), Some(entity.as_slice()));
    assert_eq!(read(&m, &kit), None, "the Bcc recipient is not among its keys");
    // Nor does any encrypted session key in it carry their key's id (which names them to anyone
    // who looks the key up), and it holds two: Maya's and the owner's.
    let kit_ids = {
        let mut sub = SignedPublicKey::from(kit.clone()).public_subkeys[0].key.clone();
        let _ = &mut sub;
        key_ids(&crate::encrypting::seal(SignatureFormat::OpenPgp, b"x", &[public(&kit)], NOW, &mut seeded(1)).unwrap())
    };
    let main_ids = key_ids(m.original_bytes().unwrap());
    assert_eq!(main_ids.len(), 2, "{main_ids:?}");
    assert!(main_ids.iter().all(|id| !kit_ids.contains(id)), "{main_ids:?} / {kit_ids:?}");
    // Their own message: theirs and the owner's, and Maya can't read it.
    assert_eq!(m.blind_copies.len(), 1);
    assert_eq!(m.blind_copies[0].address, "kit@lumen.example");
    let theirs: &[u8] = &m.blind_copies[0].original.data;
    assert_eq!(read_bytes(theirs, &kit).as_deref(), Some(entity.as_slice()));
    assert_eq!(read_bytes(theirs, &ada).as_deref(), Some(entity.as_slice()));
    assert_eq!(read_bytes(theirs, &maya), None);
    assert_eq!(key_ids(theirs).len(), 2);
    assert!(!mailcraft_mime_model::encryption_missing(&m));
    // The message that goes to the others has no Bcc recipient; theirs is to them alone.
    assert!(m.for_main().bcc.is_empty());
    let alone = m.blind_messages(true);
    assert_eq!(alone.len(), 1);
    assert_eq!((alone[0].1.to.len(), alone[0].1.cc.len(), alone[0].1.bcc.len()), (1, 0, 0));
    assert_eq!(alone[0].1.to[0].email, "kit@lumen.example");
    assert!(!mailcraft_mime_model::body_not_encrypted(&alone[0].1));
}

/// Review of #1116: sent again after a run that gave Kit (Bcc) their message and then stopped, the
/// message the others get still carries no key of Kit's.
#[test]
fn a_bcc_recipient_who_had_theirs_is_in_nobody_elses_when_it_is_sent_again() {
    let (maya, ada, kit) = (secret("Maya <maya@lumen.example>", 71), secret("Ada <ada@mail.example>", 72), secret("Kit <kit@lumen.example>", 73));
    let mut m = with_bcc(31);
    m.blind_sent = vec!["kit@lumen.example".into()];
    m.encrypt_with = Some(plan(
        SignatureFormat::OpenPgp,
        vec![("maya@lumen.example", public(&maya), false), ("kit@lumen.example", public(&kit), false), ("ada@mail.example", public(&ada), true)],
    ));
    encrypt_with(&mut m, NOW, &mut seeded(31), &no_own).unwrap();
    assert!(m.blind_copies.is_empty(), "Kit is sent no other");
    assert!(read(&m, &maya).is_some());
    assert_eq!(read(&m, &kit), None, "the Bcc recipient is not among its keys");
    assert_eq!(key_ids(m.original_bytes().unwrap()).len(), 2);
}

/// Whether the CMS EnvelopedData `der` has a recipient entry for the certificate `cert`: by its
/// issuer and serial number, read from the recipient entries themselves (CodeRabbit on #1116).
fn names_serial(der: &[u8], cert: &[u8]) -> bool {
    recipients_of(der).iter().any(|(issuer, serial)| {
        let cert = <x509_cert::Certificate as x509_cert::der::Decode>::from_der(cert).unwrap();
        let tbs = cert.tbs_certificate();
        *issuer == *tbs.issuer() && *serial == *tbs.serial_number()
    })
}

/// Every recipient entry of the CMS EnvelopedData `der`, as issuer and serial number.
fn recipients_of(der: &[u8]) -> Vec<(x509_cert::name::Name, x509_cert::serial_number::SerialNumber)> {
    use cms::content_info::ContentInfo;
    use cms::enveloped_data::{EnvelopedData, RecipientIdentifier, RecipientInfo};
    let info = <ContentInfo as der::Decode>::from_der(der).unwrap();
    let data: EnvelopedData = info.content.decode_as().unwrap();
    data.recip_infos
        .0
        .iter()
        .map(|r| match r {
            RecipientInfo::Ktri(k) => match &k.rid {
                RecipientIdentifier::IssuerAndSerialNumber(id) => (id.issuer.clone(), id.serial_number.clone()),
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        })
        .collect()
}

fn enveloped_der(body: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(body);
    let b64 = text.split("\r\n\r\n").nth(1).unwrap().replace("\r\n", "");
    mailcraft_charset::base64::STANDARD.decode(b64).unwrap()
}

#[test]
fn an_smime_bcc_recipient_gets_a_message_of_their_own_and_is_in_nobody_elses() {
    let mut m = with_bcc(31);
    m.encrypt_with = Some(plan(
        SignatureFormat::Smime,
        vec![
            ("maya@lumen.example", SMIME_MAYA.to_vec(), false),
            ("kit@lumen.example", SMIME_KIT.to_vec(), false),
            ("ada@mail.example", SMIME_OWNER.to_vec(), true),
        ],
    ));
    encrypt_with(&mut m, SMIME_NOW, &mut seeded(31), &no_own).unwrap();
    // The message to everybody else names Maya's and the owner's certificates, never Kit's.
    let main = enveloped_der(m.original_bytes().unwrap());
    assert!(names_serial(&main, SMIME_MAYA) && names_serial(&main, SMIME_OWNER));
    assert!(!names_serial(&main, SMIME_KIT), "the Bcc recipient's certificate is in the message everybody gets");
    assert_eq!(recipients_of(&main).len(), 2, "no other entry");
    // Theirs names theirs and the owner's.
    assert_eq!(m.blind_copies.len(), 1);
    let theirs = enveloped_der(&m.blind_copies[0].original.data);
    assert!(names_serial(&theirs, SMIME_KIT) && names_serial(&theirs, SMIME_OWNER));
    assert!(!names_serial(&theirs, SMIME_MAYA));
    assert_eq!(recipients_of(&theirs).len(), 2, "no other entry");
    assert!(!mailcraft_mime_model::encryption_missing(&m));
    // A message whose Bcc recipient has no message of their own isn't Encrypted: it isn't sent.
    m.blind_copies.clear();
    assert!(mailcraft_mime_model::encryption_missing(&m));
}

#[test]
fn a_bcc_recipient_with_no_key_in_the_plan_holds_the_message_and_makes_nothing() {
    let maya = secret("Maya <maya@lumen.example>", 71);
    let mut m = with_bcc(32);
    m.encrypt_with =
        Some(plan(SignatureFormat::OpenPgp, vec![("maya@lumen.example", public(&maya), false), ("ada@mail.example", public(&maya), true)]));
    let why = encrypt_with(&mut m, NOW, &mut seeded(32), &no_own).unwrap_err();
    assert!(why.contains("Bcc recipient"), "{why}");
    assert!(m.blind_copies.is_empty() && m.original.is_none());
    assert!(mailcraft_mime_model::encryption_missing(&m));
}

#[test]
fn the_owner_among_the_bcc_recipients_is_encrypted_for_with_their_own_key_alone() {
    let (maya, ada) = (secret("Maya <maya@lumen.example>", 71), secret("Ada <ada@mail.example>", 72));
    let mut m = message(33);
    m.bcc = vec![Address::new("Ada", "ada@mail.example")];
    m.encrypt_with =
        Some(plan(SignatureFormat::OpenPgp, vec![("maya@lumen.example", public(&maya), false), ("ada@mail.example", public(&ada), true)]));
    encrypt_with(&mut m, NOW, &mut seeded(33), &no_own).unwrap();
    assert_eq!(m.blind_copies.len(), 1);
    assert!(read(&m, &ada).is_some() && read_bytes(&m.blind_copies[0].original.data, &ada).is_some());
    assert!(read_bytes(&m.blind_copies[0].original.data, &maya).is_none());
}

#[test]
fn what_the_sent_copy_is_handed_back_and_the_clear_text_never_is() {
    let (maya, ada) = (secret("Maya <maya@lumen.example>", 71), secret("Ada <ada@mail.example>", 72));
    let mut m = message(34);
    m.encrypt_with =
        Some(plan(SignatureFormat::OpenPgp, vec![("maya@lumen.example", public(&maya), false), ("ada@mail.example", public(&ada), true)]));
    // The copy the run is handed shares its slot with the message in the Outbox.
    let waiting = m.clone();
    assert!(waiting.sealed.take().is_none(), "nothing before it is encrypted");
    encrypt_with(&mut m, NOW, &mut seeded(34), &no_own).unwrap();
    let sealed = waiting.sealed.take().expect("handed back");
    assert_eq!(sealed.data.as_slice(), m.original_bytes().unwrap());
    assert!(!String::from_utf8_lossy(&sealed.data).contains("4417"));
}

#[test]
fn the_owners_own_key_in_the_plan_is_not_looked_for_again() {
    let (maya, ada) = (secret("Maya <maya@lumen.example>", 74), secret("Ada <ada@mail.example>", 75));
    let mut m = message(2);
    m.encrypt_with =
        Some(plan(SignatureFormat::OpenPgp, vec![("maya@lumen.example", public(&maya), false), ("ada@mail.example", public(&ada), true)]));
    encrypt_with(&mut m, NOW, &mut seeded(2), &no_own).unwrap();
    assert!(read(&m, &ada).is_some(), "Sent Items stays readable");
}

#[test]
fn without_the_owners_own_key_it_is_held_and_never_sent_in_the_clear() {
    let maya = secret("Maya <maya@lumen.example>", 76);
    let mut m = message(3);
    m.encrypt_with = Some(plan(SignatureFormat::OpenPgp, vec![("maya@lumen.example", public(&maya), false)]));
    let why = encrypt_with(&mut m, NOW, &mut seeded(3), &no_own).unwrap_err();
    assert!(why.contains("none of your own keys"), "{why}");
    assert!(m.original.is_none());
    assert!(mailcraft_mime_model::encryption_missing(&m), "nothing sends it");
    // As a run says it: taken out, held with why, in the words of encryption.
    let mut outbox = vec![m.clone(), message(4)];
    let unsigned =
        sign_outbox_with(&mut outbox, &|m| encrypt_with(m, NOW, &mut seeded(3), &no_own).map_err(|why| Refused { why, encrypting: true }), &|| false);
    assert_eq!(outbox.iter().map(|m| m.id).collect::<Vec<_>>(), [4], "the one not to be encrypted goes as it is");
    assert_eq!((unsigned[0].message, unsigned[0].encrypting), (3, true));
    let mut sends = vec![SendUp { message: 3, draft: None, mime: Some(Box::new(m)), discard: String::new(), ..Default::default() }];
    let unsigned =
        sign_sends_with(&mut sends, &|m| encrypt_with(m, NOW, &mut seeded(3), &no_own).map_err(|why| Refused { why, encrypting: true }), &|| false);
    assert!(sends.is_empty());
    assert!(unsigned[0].encrypting && unsigned[0].why.starts_with("none of your own keys"), "{unsigned:?}");
}

#[test]
fn signed_first_then_encrypted_with_the_signed_part_inside() {
    let (maya, ada) = (secret("Maya <maya@lumen.example>", 77), secret("Ada <ada@mail.example>", 78));
    let mut m = message(5);
    m.sign_with = SigningKey::new(SignatureFormat::OpenPgp, &"AB".repeat(20), "Ada");
    m.encrypt_with =
        Some(plan(SignatureFormat::OpenPgp, vec![("maya@lumen.example", public(&maya), false), ("ada@mail.example", public(&ada), true)]));
    // What the signing step made (a stand-in signature: the order is what is looked at).
    let entity = mailcraft_mime_model::signable(&m);
    let signed = mailcraft_mime::multipart_signed(&entity, mailcraft_mime::SignatureKind::OpenPgp, "pgp-sha256", FAKE_SIGNATURE.as_bytes()).unwrap();
    m.original = Original::new(signed);
    encrypt_with(&mut m, NOW, &mut seeded(5), &no_own).unwrap();
    let inside = read(&m, &maya).expect("maya reads it");
    let parts = mailcraft_mime::signed_parts(&inside).expect("what is inside is the signed message");
    assert_eq!(parts.content, entity, "the signed part, byte for byte");
    assert!(parts.whole);
    // The message shows as encrypted, and not as missing its signature.
    assert!(!mailcraft_mime_model::encryption_missing(&m) && !mailcraft_mime_model::signature_missing(&m));
    // The outer message has no signature of its own to be mistaken for: it is the encrypted one.
    assert!(mailcraft_mime::is_encrypted(m.original_bytes().unwrap()));
}

#[test]
fn to_be_signed_and_not_signed_is_never_encrypted_alone() {
    let maya = secret("Maya <maya@lumen.example>", 79);
    let mut m = message(6);
    m.sign_with = SigningKey::new(SignatureFormat::OpenPgp, &"AB".repeat(20), "Ada");
    m.encrypt_with =
        Some(plan(SignatureFormat::OpenPgp, vec![("maya@lumen.example", public(&maya), false), ("ada@mail.example", public(&maya), true)]));
    let why = encrypt_with(&mut m, NOW, &mut seeded(6), &no_own).unwrap_err();
    assert!(why.contains("Digitally signed"), "{why}");
    assert!(mailcraft_mime_model::signature_missing(&m) && mailcraft_mime_model::encryption_missing(&m));
}

#[test]
fn encrypt_asked_for_and_nothing_decided_is_held() {
    let mut m = message(7);
    m.encrypt = Some(true);
    assert!(encrypt_with(&mut m, NOW, &mut seeded(7), &no_own).is_err());
    assert!(mailcraft_mime_model::encryption_missing(&m));
    // Not asked for: nothing to do, nothing changed.
    let mut plain = message(8);
    encrypt_with(&mut plain, NOW, &mut seeded(8), &no_own).unwrap();
    assert!(plain.original.is_none());
}

#[test]
fn a_source_of_random_numbers_that_fails_makes_nothing() {
    let maya = secret("Maya <maya@lumen.example>", 80);
    let mut m = message(9);
    m.encrypt_with =
        Some(plan(SignatureFormat::OpenPgp, vec![("maya@lumen.example", public(&maya), false), ("ada@mail.example", public(&maya), true)]));
    let err = encrypt_with(&mut m, NOW, &mut |_: &mut [u8]| false, &no_own).unwrap_err();
    assert!(err.contains("random"), "{err}");
    assert!(m.original.is_none() && mailcraft_mime_model::encryption_missing(&m));
}

#[test]
fn a_plan_that_cant_be_read_is_never_used() {
    let mut m = message(10);
    m.encrypt_with =
        Some(plan(SignatureFormat::OpenPgp, vec![("maya@lumen.example", b"not a key".to_vec(), false), ("ada@mail.example", b"x".to_vec(), true)]));
    assert!(encrypt_with(&mut m, NOW, &mut seeded(10), &no_own).is_err());
    m.encrypt_with = Some(plan(SignatureFormat::OpenPgp, vec![]));
    assert!(encrypt_with(&mut m, NOW, &mut seeded(10), &no_own).unwrap_err().contains("can't be read"));
    assert!(mailcraft_mime_model::encryption_missing(&m));
}

#[test]
fn an_smime_message_is_enveloped_data_in_the_form_mail_programs_read() {
    let mut m = message(11);
    m.encrypt_with = Some(plan(SignatureFormat::Smime, vec![("maya@lumen.example", SMIME_MAYA.to_vec(), false)]));
    let own = |format: SignatureFormat, _: &str, _: Option<&str>, _: i64| {
        assert_eq!(format, SignatureFormat::Smime);
        Ok(SMIME_OWNER.to_vec())
    };
    encrypt_with(&mut m, SMIME_NOW, &mut seeded(11), &own).unwrap();
    let body = m.original_bytes().unwrap();
    assert_eq!(mailcraft_mime::protection(body), Some(mailcraft_mime::Protection::Pkcs7));
    assert!(mailcraft_mime::is_encrypted(body) && !mailcraft_mime_model::encryption_missing(&m));
    let wire = mailcraft_mime_model::write(&m, &mailcraft_mime_model::WriteOptions::default());
    let text = String::from_utf8_lossy(&wire);
    assert!(text.contains("smime-type=enveloped-data") && !text.contains("4417"), "{text}");
    // Two recipients: Maya and the owner (each its own RecipientInfo).
    let der = mailcraft_charset::base64::STANDARD.decode(text.split("\r\n\r\n").nth(1).unwrap().replace("\r\n", "")).unwrap();
    assert!(der.windows(9).any(|w| w == [0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x07, 0x03]), "an EnvelopedData");
    // A certificate that isn't for encrypting stops it, and nothing is sent.
    let mut bad = message(12);
    bad.encrypt_with = Some(plan(SignatureFormat::Smime, vec![("maya@lumen.example", b"not a certificate".to_vec(), false)]));
    assert!(encrypt_with(&mut bad, SMIME_NOW, &mut seeded(12), &own).is_err());
    assert!(mailcraft_mime_model::encryption_missing(&bad));
}

#[test]
fn encrypting_again_makes_it_again_from_the_message_as_it_is() {
    let (maya, ada) = (secret("Maya <maya@lumen.example>", 81), secret("Ada <ada@mail.example>", 82));
    let mut m = message(13);
    m.encrypt_with =
        Some(plan(SignatureFormat::OpenPgp, vec![("maya@lumen.example", public(&maya), false), ("ada@mail.example", public(&ada), true)]));
    // Whatever bytes it held (an earlier send's, a signature by someone else) are let go of.
    m.original = Original::new(b"MIME-Version: 1.0\r\nContent-Type: text/plain\r\n\r\nold\r\n".to_vec());
    encrypt_with(&mut m, SMIME_NOW, &mut seeded(13), &no_own).unwrap();
    assert_eq!(read(&m, &maya).as_deref(), Some(mailcraft_mime_model::signable(&message(13)).as_slice()));
}

/// CodeRabbit on #1116: the owner's own key a draft is sealed to, found a while ago, is checked
/// again when it is used: one expired since is looked for afresh.
#[test]
fn the_owners_own_key_found_before_is_checked_again_when_used() {
    use crate::encrypting::still_usable;
    assert!(still_usable(SignatureFormat::Smime, SMIME_OWNER, SMIME_NOW, SMIME_NOW));
    assert!(!still_usable(SignatureFormat::Smime, SMIME_OWNER, SMIME_NOW, NOW), "expired in 2060");
    assert!(still_usable(SignatureFormat::OpenPgp, &public(&secret("Ada <ada@mail.example>", 7)), NOW, NOW));
    assert!(!still_usable(SignatureFormat::OpenPgp, b"junk", NOW, NOW));
}

/// #1523: a key kept from an earlier look is looked for again when what is encrypted now would go to another of
/// its keys than then, whose secret half that look knew nothing of: here a subkey valid only later, as it is
/// the primary key once a subkey has expired.
#[test]
fn a_key_found_before_is_looked_for_again_once_another_of_its_keys_would_be_used() {
    use mailcraft_engine::cmd::encrypting::Sealer;
    use std::sync::atomic::{AtomicUsize, Ordering};
    const LATER: u32 = 3_500_000_000;
    static LOOKS: AtomicUsize = AtomicUsize::new(0);
    fn once(_: SignatureFormat, _: &str, _: Option<&str>, _: i64) -> Result<Vec<u8>, String> {
        if LOOKS.fetch_add(1, Ordering::SeqCst) > 0 {
            return Err("its secret half isn't here".into());
        }
        let mut params = SecretKeyParamsBuilder::default();
        let primary = KeyType::Rsa(2048);
        params.key_type(primary).can_certify(true).can_sign(true).can_encrypt(EncryptionCaps::All).primary_user_id("Ada <ada@mail.example>".into());
        let mut sub = SubkeyParamsBuilder::default();
        let kind = KeyType::ECDH(ECCCurve::Curve25519Legacy);
        sub.key_type(kind).can_sign(false).can_encrypt(EncryptionCaps::All).created_at(pgp::types::Timestamp::from_secs(LATER));
        params.subkeys(vec![sub.build().unwrap()]);
        Ok(public(&params.build().unwrap().generate(StdRng::seed_from_u64(91)).unwrap()))
    }
    let sealer = crate::encrypting::DraftSealer::looking_with(once);
    let seal = |now: i64| sealer.seal(SignatureFormat::OpenPgp, "ada@mail.example", b"Content-Type: text/plain\r\n\r\nx\r\n", now);
    let before = i64::from(LATER) - 10;
    assert!(seal(before).is_ok() && seal(before + 1).is_ok());
    assert_eq!(LOOKS.load(Ordering::SeqCst), 1, "kept");
    assert_eq!(seal(i64::from(LATER) + 10), Err("its secret half isn't here".to_string()));
}

/// #2222 (CodeRabbit on #1116): a look for the owner's own key that found none is kept a while, so
/// that each save of a draft in between is refused at once and doesn't wait on GnuPG again.
#[test]
fn a_draft_save_doesnt_look_again_for_an_own_key_not_found() {
    use mailcraft_engine::cmd::encrypting::Sealer;
    static LOOKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    fn none(_: SignatureFormat, _: &str, _: Option<&str>, _: i64) -> Result<Vec<u8>, String> {
        LOOKS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err("none found".into())
    }
    let sealer = crate::encrypting::DraftSealer::looking_with(none);
    for _ in 0..3 {
        assert_eq!(sealer.seal(SignatureFormat::OpenPgp, "ada@example.org", b"x", NOW), Err("none found".to_string()));
    }
    assert_eq!(LOOKS.load(std::sync::atomic::Ordering::SeqCst), 1);
}

/// #1523: the only copy a server keeps is encrypted to a key that can be read here, or not at all, and
/// what is wrong is said.
#[test]
fn the_copy_a_server_keeps_is_never_encrypted_to_a_key_whose_secret_is_elsewhere() {
    use pgp::types::KeyDetails;
    let ada = secret("Ada <ada@mail.example>", 7);
    let export = public(&ada);
    let subkey = format!("{:X}", ada.secret_subkeys[0].key.fingerprint());
    let key = |absent: &[String], address: &str| crate::encrypting::copy_key_in(&export, absent, address, None, NOW);
    assert!(key(&[], "ada@mail.example").is_ok());
    assert!(key(&[subkey], "ada@mail.example").unwrap_err().contains("isn't on this computer"));
    assert!(key(&[], "kit@mail.example").unwrap_err().starts_with("no OpenPGP key of your own"));
}
