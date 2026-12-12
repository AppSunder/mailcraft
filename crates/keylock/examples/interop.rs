// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! This crate's half of the Sequoia interoperability check (#2336; `interop/sequoia` is the
//! other, run by `.github/workflows/keylock-interop.yml`). They can't be one program: rPGP 0.21 and
//! Sequoia 2 need different generations of the ML-KEM crate. So they meet in a directory:
//!
//! - `interop make <dir>` writes a `p1` key (`key.pub`, `key.sec`: SLH-DSA-SHAKE-256s, algorithm 34,
//!   with an ML-KEM-1024+X448 subkey, algorithm 36), a message to it (`to-sequoia.msg`: a v6 PKESK
//!   by algorithm 36 and SEIPD v2), a public-key lock to it (`lock.bin`) of the key in
//!   `locked.pub`, signed by the key in `signer.pub` (SLH-DSA-SHAKE-256s over SHA3-512);
//! - Sequoia reads them all, checks their algorithms, verifies every signature, decrypts the
//!   message and the lock, and writes `from-sequoia.msg`, a message to `key.pub`;
//! - `interop check <dir>` checks that message by its headers (a v6 PKESK by algorithm 36 to the
//!   subkey, then SEIPD v2) and decrypts it.

use std::path::Path;

use mailcraft_keylock::public_lock::{self, PublicKind};
use mailcraft_keylock::{check_message_headers, check_secret_key, decrypt, encrypt, make_key};
use rand::SeedableRng;

const CREATED: u32 = 1_796_083_200;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // `args_os`: the directory may be any path the system allows, UTF-8 or not.
    let args: Vec<std::ffi::OsString> = std::env::args_os().collect();
    let (Some(step), Some(dir)) = (args.get(1).and_then(|s| s.to_str()), args.get(2)) else {
        return Err("usage: interop make|check <dir>".into());
    };
    let dir = Path::new(dir);
    let mut rng = rand::rngs::StdRng::from_rng(rand::rngs::OsRng)?;
    match step {
        "make" => {
            std::fs::create_dir_all(dir)?;
            let key = make_key(&mut rng, CREATED)?;
            let signer = make_key(&mut rng, CREATED)?;
            let locked = make_key(&mut rng, CREATED)?;
            std::fs::write(dir.join("key.pub"), key.public().to_bytes()?)?;
            // A throwaway key for this exchange only, so the file needs no protection.
            std::fs::write(dir.join("key.sec"), key.to_bytes()?.as_slice())?;
            std::fs::write(dir.join("signer.pub"), signer.public().to_bytes()?)?;
            std::fs::write(dir.join("locked.pub"), locked.public().to_bytes()?)?;
            std::fs::write(dir.join("to-sequoia.msg"), encrypt(&mut rng, &[key.public()], &b"from keylock"[..])?)?;
            let lock = public_lock::seal(&mut rng, PublicKind::Device, "kit@example.org", 1, &locked, key.public(), &signer, CREATED)?;
            std::fs::write(dir.join("lock.bin"), lock)?;
            println!("keylock made a p1 key {}, a message and a lock", key.public().fingerprint());
        }
        "check" => {
            let key = check_secret_key(&std::fs::read(dir.join("key.sec"))?, None, &mut rng)?;
            let message = std::fs::read(dir.join("from-sequoia.msg"))?;
            check_message_headers(&message, &[key.public().encryption_fingerprint()])?;
            if decrypt(&key, &message, 1024)?.as_slice() != b"from Sequoia" {
                return Err("keylock decrypted something else".into());
            }
            println!("keylock checks Sequoia's message by its headers (v6 PKESK, ML-KEM-1024+X448, SEIPD v2) and decrypts it");
        }
        _ => return Err("usage: interop make|check <dir>".into()),
    }
    Ok(())
}
