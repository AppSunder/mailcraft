// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! NIST's ACVP vectors for SLH-DSA-SHAKE-256s (FIPS 205), run against the `slh-dsa` version in the
//! lockfile: every signature on a `p1` key and lock rests on it alone. keyGen checks the key a
//! recovery verifier and the key check derive from seeds; sigGen checks what devices sign (keys,
//! locks, recovery proofs); sigVer checks every verification. The files are a subset of NIST's,
//! each pinned by its SHA-384; `testdata/acvp/README.md` says where they come from and which cases
//! they hold.

use serde_json::Value;
use sha2::{Digest, Sha384};
use slh_dsa::{Shake256s, Signature, SigningKey, VerifyingKey};

use crate::key::slh_public_from_secret;

const KEY_GEN: &[u8] = include_bytes!("../testdata/acvp/keyGen.json");
const SIG_GEN: &[u8] = include_bytes!("../testdata/acvp/sigGen.json");
const SIG_VER: &[u8] = include_bytes!("../testdata/acvp/sigVer.json");
const KEY_GEN_SHA384: &str = "d13fe1cec6b4b70371ef2a8997103b8c97829766c8a6b644ae58fdf44c6f3c9fa5190ff8e484798ed38a4c2ed5789ee4";
const SIG_GEN_SHA384: &str = "a1e47a8b39a172cf0ef5faeb44bb67e8d3975ab3b8bd78f8bdefb799bb542b84ac7032942e5755af6c35dca28c623bd2";
const SIG_VER_SHA384: &str = "5b885ea6029f456a64a5e1642bee2d5758b9b91c867752541e460bd36d1404477ea44f8e7f1864333d4b92db2a806f27";

/// The file's test groups, after checking its SHA-384 and that every group is SLH-DSA-SHAKE-256s
/// and not the pre-hash variant (which nothing here uses).
fn groups(file: &[u8], sha384: &str, mode: &str) -> Vec<Value> {
    assert_eq!(hex(&Sha384::digest(file)), sha384, "{mode}: the vector file has changed");
    let v: Value = serde_json::from_slice(file).unwrap();
    assert_eq!((v["algorithm"].as_str(), v["mode"].as_str(), v["revision"].as_str()), (Some("SLH-DSA"), Some(mode), Some("FIPS205")));
    let groups = v["testGroups"].as_array().unwrap().clone();
    for g in &groups {
        assert_eq!(g["parameterSet"], "SLH-DSA-SHAKE-256s");
        assert_ne!(g["preHash"], "preHash");
    }
    groups
}

fn field(t: &Value, name: &str) -> Vec<u8> {
    unhex(t[name].as_str().unwrap_or_else(|| panic!("no {name}")))
}

#[test]
fn key_gen() {
    let mut n = 0;
    for g in groups(KEY_GEN, KEY_GEN_SHA384, "keyGen") {
        for t in g["tests"].as_array().unwrap() {
            let (sk_seed, sk_prf, pk_seed) = (field(t, "skSeed"), field(t, "skPrf"), field(t, "pkSeed"));
            let key = SigningKey::<Shake256s>::slh_keygen_internal(&sk_seed, &sk_prf, &pk_seed);
            assert_eq!(key.to_vec(), field(t, "sk"), "tcId {}", t["tcId"]);
            assert_eq!(key.as_ref().to_vec(), field(t, "pk"), "tcId {}", t["tcId"]);
            // The derivation the key check runs, from a whole secret key.
            let sk: [u8; 128] = field(t, "sk").try_into().unwrap();
            assert_eq!(slh_public_from_secret(&sk).unwrap().to_vec(), field(t, "pk"), "tcId {}", t["tcId"]);
            n += 1;
        }
    }
    assert_eq!(n, 10);
}

/// Nine cases: the seven deterministic ones of the external interface (FIPS 205 `slh_sign`, what
/// rPGP and the recovery verifier call), one of the internal interface, and one with additional
/// randomness. Each signature takes a second or more in a test build, so they run side by side.
#[test]
fn sig_gen() {
    let cases: Vec<(Value, Value)> = groups(SIG_GEN, SIG_GEN_SHA384, "sigGen")
        .into_iter()
        .flat_map(|g| g["tests"].as_array().unwrap().iter().map(|t| (g.clone(), t.clone())).collect::<Vec<_>>())
        .collect();
    assert_eq!(cases.len(), 9);
    std::thread::scope(|s| {
        for (g, t) in &cases {
            s.spawn(move || {
                let key = SigningKey::<Shake256s>::try_from(field(t, "sk").as_slice()).unwrap();
                assert_eq!(key.as_ref().to_vec(), field(t, "pk"));
                let message = field(t, "message");
                let randomness = (g["deterministic"] == false).then(|| field(t, "additionalRandomness"));
                let signature = match g["signatureInterface"].as_str() {
                    Some("external") => key.try_sign_with_context(&message, &field(t, "context"), randomness.as_deref()).unwrap(),
                    Some("internal") => key.slh_sign_internal(&[&message], randomness.as_deref()),
                    other => panic!("{other:?}"),
                };
                assert!(signature.to_vec() == field(t, "signature"), "tcId {}", t["tcId"]);
            });
        }
    });
}

/// Ten cases, valid and not: each way a signature is broken (its R, its FORS part, its hypertree
/// part, too short, too long) and a changed message.
#[test]
fn sig_ver() {
    let mut n = 0;
    for g in groups(SIG_VER, SIG_VER_SHA384, "sigVer") {
        for t in g["tests"].as_array().unwrap() {
            let key = VerifyingKey::<Shake256s>::try_from(field(t, "pk").as_slice()).unwrap();
            let message = field(t, "message");
            let verified =
                Signature::<Shake256s>::try_from(field(t, "signature").as_slice()).is_ok_and(|signature| match g["signatureInterface"].as_str() {
                    Some("external") => key.try_verify_with_context(&message, &field(t, "context"), &signature).is_ok(),
                    Some("internal") => key.slh_verify_internal(&[&message], &signature).is_ok(),
                    other => panic!("{other:?}"),
                });
            assert_eq!(Some(verified), t["testPassed"].as_bool(), "tcId {}: {}", t["tcId"], t["reason"]);
            n += 1;
        }
    }
    assert_eq!(n, 10);
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
}
