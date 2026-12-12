// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Post-quantum mailbox keys (#2336): the same bytes read as a message whose headers are checked
//! and that is decrypted with a fixed key, as a public and a secret key checked against the `p1`
//! profile, as a public-key Key Lock (inspected, and opened with the fixture recipient and its
//! signer on the roster), as a symmetric lock's header, and as a recovery verifier and signature.
//! Seeds: `fuzz/seeds/keylock`.
//!
//! What this reaches, and what it doesn't:
//! - `public_lock::open` verifies the SLH-DSA-SHAKE-256s signature before it reads the message. A
//!   mutated lock fails there unless the fuzzer forges a signature, so the steps after it (the
//!   message scan, the single-recipient check, decryption, the key check and the mapping of a
//!   wrong key to `LockMismatch`) run only for the seed lock as it is. `decrypt` and
//!   `check_secret_key` are fuzzed on their own above; the glue between them is covered by the
//!   crate's unit tests only.
//! - A mutated message fails its authentication, so what is inside the encryption is the seeds' only.
//!   The unit tests (`only_literal_data_may_come_first_inside`) craft hostile insides.
//! - `symmetric::open` isn't called: each call runs Argon2id with at least 19 MiB, too slow for a
//!   fuzzer. Only `symmetric::inspect`, the header reader a server runs, is fuzzed; the decryption
//!   and the key check after it are covered by the unit tests.
#![no_main]

use std::sync::OnceLock;

use mailcraft_keylock::public_lock::{Expected, PublicKind};
use mailcraft_keylock::recovery::{self, VERIFIER_LEN, Verifier};
use mailcraft_keylock::{
    Fingerprint, PublicKey, SecretKey, check_message_headers, check_public_key, check_secret_key, decrypt, public_lock, symmetric,
};

/// Counts up: the trial encryption of a key that passes needs random numbers, not good ones.
struct Counter(u64);

impl rand_core::RngCore for Counter {
    fn next_u32(&mut self) -> u32 {
        self.next_u64() as u32
    }
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        self.0
    }
    fn fill_bytes(&mut self, dest: &mut [u8]) {
        for b in dest {
            *b = self.next_u64() as u8;
        }
    }
    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rand_core::Error> {
        self.fill_bytes(dest);
        Ok(())
    }
}

impl rand_core::CryptoRng for Counter {}

/// The fixtures the crate's own known-answer test opens its lock with.
struct Fixtures {
    recipient: SecretKey,
    signer: PublicKey,
    locked: Fingerprint,
    verifier: Verifier,
}

fn fixtures() -> &'static Fixtures {
    static FIXTURES: OnceLock<Fixtures> = OnceLock::new();
    FIXTURES.get_or_init(|| {
        let recipient = include_bytes!("../../crates/keylock/testdata/lock-v1-recipient.key");
        let signer = include_bytes!("../../crates/keylock/testdata/lock-v1-signer.pub");
        Fixtures {
            recipient: check_secret_key(recipient, None, &mut Counter(3)).expect("the fixture recipient key"),
            signer: check_public_key(signer, None, &mut Counter(4)).expect("the fixture signer key"),
            locked: Fingerprint::from_hex("ff3b2b45ede891cbce09e43999da43a5ba6d9131c98554566f375c3b0ae28b0c").expect("a fingerprint"),
            verifier: recovery::derive(&[0x42; 32]).expect("a seed").verifier(),
        }
    })
}

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let f = fixtures();
    // A recipient the fuzzer can name: 32 zero bytes, and 32 bytes of 0x01.
    let _ = check_message_headers(data, &[Fingerprint([0; 32]), Fingerprint([1; 32])]);
    let _ = check_public_key(data, None, &mut Counter(1));
    let _ = check_secret_key(data, None, &mut Counter(2));
    let _ = public_lock::inspect(data);
    let _ = symmetric::inspect(data);
    let _ = decrypt(&f.recipient, data, mailcraft_keylock::Limits::largest().key_bytes);
    let expected = Expected { kind: PublicKind::Device, mailbox: "kit@example.org", generation: None, locked: f.locked };
    let roster = |fp: &Fingerprint| (*fp == f.signer.fingerprint()).then(|| f.signer.clone());
    let _ = public_lock::open(data, expected, &f.recipient, roster, &mut Counter(5));
    let _ = f.verifier.verify(b"challenge", data);
    if let Some((verifier, signature)) = data.split_at_checked(VERIFIER_LEN)
        && let Ok(verifier) = Verifier::from_bytes(verifier)
    {
        let _ = verifier.verify(b"challenge", signature);
    }
});
