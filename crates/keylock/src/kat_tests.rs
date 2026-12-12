// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Known answers for the symmetric lock's two primitives, from sources outside this crate and its
//! dependencies, each recomputed with OpenSSL 4.1 (`openssl kdf ... ARGON2ID`; AES-256-CTR and a
//! hand-written GHASH for GCM) before it was pinned here:
//!
//! - Argon2id: RFC 9106 section 5.3 (with a secret and associated data, through `argon2` directly),
//!   and the reference implementation's v1.3 vector (64 MiB, 2 passes, 1 lane, no secret)
//!   through this crate's own `derive`, so its parameter order is checked too;
//! - AES-256-GCM: test case 16 of McGrew and Viega's GCM specification (60-byte text, 20 bytes
//!   of associated data), with the cipher as the lock uses it.

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};

use crate::symmetric::{Argon2Params, derive};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
}

#[test]
fn argon2id_rfc_9106_section_5_3() {
    let mut params = argon2::ParamsBuilder::new();
    params.m_cost(32).t_cost(3).p_cost(4).output_len(32).data(argon2::AssociatedData::new(&[4; 12]).unwrap());
    let argon = argon2::Argon2::new_with_secret(&[3; 8], argon2::Algorithm::Argon2id, argon2::Version::V0x13, params.build().unwrap()).unwrap();
    let mut tag = [0u8; 32];
    argon.hash_password_into(&[1; 32], &[2; 16], &mut tag).unwrap();
    assert_eq!(hex(&tag), "0d640df58d78766c08c037a34a8b53c9d01ef0452d75b65eb52520e96b01e659");
}

#[test]
fn argon2id_reference_vector_through_the_locks_derivation() {
    let key = derive(b"password", b"somesalt", Argon2Params { memory_kib: 64 * 1024, passes: 2, lanes: 1 }).unwrap();
    assert_eq!(hex(key.as_slice()), "09316115d5cf24ed5a15a31a3ba326e5cf32edc24702987c02b6566f61913cf7");
}

#[test]
fn aes_256_gcm_test_case_16() {
    let key = unhex("feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308");
    let nonce = unhex("cafebabefacedbaddecaf888");
    let text = unhex("d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a721c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39");
    let aad = unhex("feedfacedeadbeeffeedfacedeadbeefabaddad2");
    let cipher = Aes256Gcm::new_from_slice(&key).unwrap();
    let sealed = cipher.encrypt(Nonce::from_slice(&nonce), Payload { msg: &text, aad: &aad }).unwrap();
    assert_eq!(
        hex(&sealed),
        "522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f66276fc6ece0f4e1768cddf8853bb2d551b"
    );
    assert_eq!(cipher.decrypt(Nonce::from_slice(&nonce), Payload { msg: &sealed, aad: &aad }).unwrap(), text);
}
