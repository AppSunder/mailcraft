// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Encrypting at Send (#30 part 7): the one place that turns a message to be Encrypted into the
//! bytes it goes as, after it has been Digitally signed when it is to be ([`crate::signing`]
//! calls this once its signature is made, so that the signed part is what goes inside).
//!
//! A message the owner sent with Encrypt on carries what it is encrypted to
//! ([`Message::encrypt_with`]): a Public key for each recipient, copied from the mailbox's key
//! store when Send was pressed, and the owner's own when the store had one. Here the owner's own
//! key is found when it didn't (R17: Sent Items stays readable): an S/MIME certificate of theirs in
//! the system's store, or an OpenPGP key GnuPG has for their address. Only Public keys are used,
//! nothing here opens a private key, and the random numbers come from the operating system.
//!
//! One message goes to everybody but the Bcc recipients, encrypted to them and the owner; each
//! Bcc recipient is sent a message of their own, encrypted to them and the owner alone
//! ([`Message::blind_copies`]): one message for everybody would carry each recipient's key
//! (S/MIME names the certificate, OpenPGP the key id), which tells the others who was Bcc'd.
//!
//! The encrypted body is kept as the bytes the message goes as ([`Message::original`]), so SMTP,
//! the copy in Sent Items, Graph's `sendMail` and EWS's `MimeContent` all carry the same bytes; and
//! it is handed back ([`Message::sealed`]) so that the copy kept here in Sent Items is that and
//! never the clear text. One that can't be encrypted is taken out of the run and held in the Outbox
//! with why: it is never sent in the clear (and every path that sends refuses one that isn't,
//! `mailcraft_mime_model::encryption_missing`).

use mailcraft_model::digital_signature::SignatureFormat;
use mailcraft_model::encrypting::BlindCopy;
use mailcraft_model::{Message, Original};

/// The most the encrypted messages of one send take in all (the message itself and one for each Bcc
/// recipient, held at once).
const MAX_TOTAL: usize = 256 * 1024 * 1024;

/// Fill `buf` with random bytes from the operating system.
fn random(buf: &mut [u8]) -> bool {
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), buf).is_ok()
}

/// Encrypt `m` when it is to be: its body becomes the encrypted message it goes as, made now from
/// the message as it is (the signed body when it was signed first), and each Bcc recipient has
/// their own. Why not, in words, when it can't be.
pub(crate) fn encrypt(m: &mut Message, now: i64) -> Result<(), String> {
    encrypt_with(m, now, &mut random, &own_key)
}

/// [`encrypt`] with its random numbers and the finding of the owner's own key handed in.
pub(crate) fn encrypt_with(
    m: &mut Message,
    now: i64,
    random: &mut dyn FnMut(&mut [u8]) -> bool,
    own: &dyn Fn(SignatureFormat, &str, Option<&str>, i64) -> Result<Vec<u8>, String>,
) -> Result<(), String> {
    m.blind_copies.clear();
    let Some(plan) = m.encrypt_with.clone() else {
        // Asked for and nothing decided what it is encrypted to: never sent in the clear.
        return if mailcraft_mime_model::encryption_missing(m) { Err("it wasn't decided whom it is encrypted to".into()) } else { Ok(()) };
    };
    let plan = plan.checked().ok_or_else(|| "what it is to be encrypted to can't be read".to_string())?;
    if m.sign_with.is_none() {
        // (Whatever bytes it held before are let go of: made again from the message as it is.)
        m.original = None;
    } else if mailcraft_mime_model::signature_missing(m) {
        // Signed first and then encrypted: without its signature it goes nowhere.
        return Err("it wasn't Digitally signed, which comes first".into());
    }
    let entity = mailcraft_mime_model::entity_to_encrypt(m);
    // The owner's own key: the plan's, else the one found. It is in every message.
    let own_keys: Vec<Vec<u8>> = if plan.own_wanted() {
        let hint = m.sign_with.as_ref().map(|k| k.fingerprint.as_str());
        vec![own(plan.format, &plan.own_address, hint, now)?]
    } else {
        plan.recipients.iter().filter(|r| r.own).map(|r| r.key.to_vec()).collect()
    };
    let blind = m.blind_addresses();
    // The message everybody else gets: not the Bcc recipients' keys, those who had theirs in a run
    // that stopped half way included (their key in it would name them to the others).
    let every_blind = m.blind_all();
    let mut keys: Vec<Vec<u8>> =
        plan.recipients.iter().filter(|r| r.own || !every_blind.contains(&r.address.trim().to_lowercase())).map(|r| r.key.to_vec()).collect();
    if plan.own_wanted() {
        keys.extend(own_keys.iter().cloned());
    }
    let main = seal(plan.format, &entity, &keys, now, random)?;
    let mut total = main.len();
    // (One for each Bcc recipient: theirs and the owner's.)
    let mut copies = Vec::new();
    for address in &blind {
        let mut theirs: Vec<Vec<u8>> = if *address == plan.own_address {
            Vec::new()
        } else {
            let entry =
                plan.recipients.iter().find(|r| r.address == *address).ok_or_else(|| "a Bcc recipient has no key to encrypt to".to_string())?;
            vec![entry.key.to_vec()]
        };
        theirs.extend(own_keys.iter().cloned());
        let body = seal(plan.format, &entity, &theirs, now, random)?;
        total = total.saturating_add(body.len());
        if total > MAX_TOTAL {
            return Err("the encrypted messages for the Bcc recipients are too large together".into());
        }
        let original = Original::new(body).ok_or_else(|| "the encrypted message is too large".to_string())?;
        copies.push(BlindCopy { address: address.clone(), original });
    }
    let original = Original::new(main).ok_or_else(|| "the encrypted message is too large".to_string())?;
    m.original = Some(original.clone());
    m.blind_copies = copies;
    if mailcraft_mime_model::encryption_missing(m) {
        m.original = None;
        m.blind_copies.clear();
        return Err("the encrypted message is too large".into());
    }
    // What the copy kept in Sent Items is (the main message, never the clear text).
    m.sealed.put(original);
    Ok(())
}

/// The body of an Encrypted message of `entity` for `keys`, in `format`.
pub(crate) fn seal(
    format: SignatureFormat,
    entity: &[u8],
    keys: &[Vec<u8>],
    now: i64,
    random: &mut dyn FnMut(&mut [u8]) -> bool,
) -> Result<Vec<u8>, String> {
    match format {
        SignatureFormat::Smime => {
            let request = mailcraft_smime::EncryptRequest { content: entity, recipients: keys, now };
            let der = mailcraft_smime::encrypt(&request, random).map_err(|e| e.to_string())?;
            mailcraft_mime::smime_enveloped(&der).map_err(|e| e.to_string())
        }
        SignatureFormat::OpenPgp => {
            let armoured = mailcraft_openpgp::encrypt(entity, keys, u64::try_from(now).unwrap_or(0), random).map_err(|e| e.to_string())?;
            mailcraft_mime::multipart_encrypted(armoured.as_bytes()).map_err(|e| e.to_string())
        }
    }
}

/// The owner's own Public key in `format` for `address`: the one for the key they sign with when
/// that can be encrypted to, else any of theirs for the address.
pub(crate) fn own_key(format: SignatureFormat, address: &str, signing: Option<&str>, now: i64) -> Result<Vec<u8>, String> {
    let found = match format {
        SignatureFormat::Smime => own_smime(address, signing, now),
        SignatureFormat::OpenPgp => own_openpgp(address, signing, now),
    };
    found.ok_or_else(|| {
        "none of your own keys for this account could be found to encrypt to as well, so Sent Items couldn't be read: import your certificate or key as a Public key (File › Options › Security), or turn Encrypt off".to_string()
    })
}

fn own_smime(address: &str, signing: Option<&str>, now: i64) -> Option<Vec<u8>> {
    let held = crate::signing::held().ok()?;
    let signing = signing.and_then(crate::signing::sha256_named);
    held.iter()
        .filter(|h| {
            h.certificate.emails.iter().any(|e| e.eq_ignore_ascii_case(address)) && mailcraft_smime::can_encrypt_to(&h.certificate.der, now).is_ok()
        })
        .min_by_key(|h| Some(h.certificate.fingerprint) != signing)
        .map(|h| h.certificate.der.clone())
}

fn own_openpgp(address: &str, signing: Option<&str>, now: i64) -> Option<Vec<u8>> {
    let gpg = crate::signing::gpg().ok()?;
    let export = crate::signing::exported(&gpg, &crate::signing::own_keys(&gpg).ok()?).ok()?;
    for_address(mailcraft_openpgp::encryption_certificates(&export, u64::try_from(now).unwrap_or(0)), address, signing)
}

/// Of `found`, the certificate for `address`: the one for the key signed with, else the first.
fn for_address(found: Vec<mailcraft_openpgp::Certificate>, address: &str, signing: Option<&str>) -> Option<Vec<u8>> {
    found
        .into_iter()
        .filter(|c| c.addresses.iter().any(|a| a.eq_ignore_ascii_case(address)))
        .min_by_key(|c| !signing.is_some_and(|s| s.eq_ignore_ascii_case(&c.fingerprint)))
        .map(|c| c.bytes)
}

const NO_COPY_KEY: &str = "no OpenPGP key of your own for this account's address, in use now, was found with GnuPG on this computer";
const COPY_KEY_ELSEWHERE: &str = "the secret half of your OpenPGP encryption key for this account's address isn't on this computer, so a copy encrypted to it couldn't be read here";

/// The owner's own OpenPGP key for the only copy a server keeps of a message (#1523): one that can be
/// read here, so never with an encryption key whose secret half GnuPG says isn't here.
pub(crate) fn copy_key(address: &str, signing: Option<&str>, now: i64) -> Result<Vec<u8>, String> {
    let gpg = crate::signing::gpg().map_err(|_| NO_COPY_KEY)?;
    let own = crate::signing::own_keys(&gpg).map_err(|_| NO_COPY_KEY)?;
    let export = crate::signing::exported(&gpg, &own).map_err(|_| NO_COPY_KEY)?;
    copy_key_in(&export, &gpg.absent().map_err(|_| NO_COPY_KEY)?, address, signing, now)
}

/// [`copy_key`] of the keys in `export`, the secret halves of `absent` not being here.
pub(crate) fn copy_key_in(export: &[u8], absent: &[String], address: &str, signing: Option<&str>, now: i64) -> Result<Vec<u8>, String> {
    let now = u64::try_from(now).unwrap_or(0);
    let here = mailcraft_openpgp::encryption_certificates_without(export, now, absent);
    for_address(here, address, signing).ok_or_else(|| {
        let elsewhere = for_address(mailcraft_openpgp::encryption_certificates(export, now), address, signing).is_some();
        let why = if elsewhere { COPY_KEY_ELSEWHERE } else { NO_COPY_KEY };
        why.to_string()
    })
}

/// Whether the owner's own key `key`, found at `found_at`, can still be encrypted to at `now`: an OpenPGP key, to
/// the same one of its keys, as the secret half of another may not be here ([`copy_key`]).
pub(crate) fn still_usable(format: SignatureFormat, key: &[u8], found_at: i64, now: i64) -> bool {
    let seconds = |at: i64| u64::try_from(at).unwrap_or(0);
    match format {
        SignatureFormat::Smime => mailcraft_smime::can_encrypt_to(key, now).is_ok(),
        SignatureFormat::OpenPgp => mailcraft_openpgp::encrypts_alike(key, seconds(found_at), seconds(now)),
    }
}

/// How long the owner's own key found for an address is kept (a draft is saved every few seconds,
/// and finding an OpenPGP key asks GnuPG).
const OWN_KEY_KEPT: std::time::Duration = std::time::Duration::from_secs(300);
/// How long a look for it that found none is kept: saves in between are refused at once, not each
/// kept waiting on GnuPG again (#2222).
// lean: the first look of each spell still runs on the save; off the UI thread if that is slow.
const NOT_FOUND_KEPT: std::time::Duration = std::time::Duration::from_secs(60);

/// What looking for the owner's own key does ([`own_key`]).
type Look = fn(SignatureFormat, &str, Option<&str>, i64) -> Result<Vec<u8>, String>;

/// A look that was made: for which address, when (and at which time of the clock), and what it found.
struct Found {
    format: SignatureFormat,
    address: String,
    at: std::time::Instant,
    now: i64,
    key: Result<Vec<u8>, String>,
}

/// Keeps a draft that is to be Encrypted Encrypted (#30 part 7): to the owner's own key alone, with
/// the operating system's random numbers.
pub(crate) struct DraftSealer {
    found: std::sync::Mutex<Vec<Found>>,
    look: Look,
}

impl DraftSealer {
    pub(crate) fn new() -> DraftSealer {
        DraftSealer::looking_with(own_key)
    }

    /// One that finds the owner's own key with `look`.
    pub(crate) fn looking_with(look: Look) -> DraftSealer {
        DraftSealer { found: std::sync::Mutex::new(Vec::new()), look }
    }
}

impl mailcraft_engine::cmd::encrypting::Sealer for DraftSealer {
    fn seal(&self, format: SignatureFormat, address: &str, entity: &[u8], now: i64) -> Result<Vec<u8>, String> {
        // (One kept is checked again at `now`: it may have expired since, CodeRabbit on #1116.)
        let kept = self.found.lock().ok().and_then(|f| {
            let fresh = |f: &&Found| f.at.elapsed() < if f.key.is_ok() { OWN_KEY_KEPT } else { NOT_FOUND_KEPT };
            f.iter().find(|f| f.format == format && f.address == address).filter(fresh).map(|f| (f.now, f.key.clone()))
        });
        let kept = kept.filter(|(then, found)| found.as_ref().ok().is_none_or(|key| still_usable(format, key, *then, now))).map(|(_, found)| found);
        let key = match kept {
            Some(found) => found?,
            None => {
                let found = (self.look)(format, address, None, now);
                if let Ok(mut f) = self.found.lock() {
                    f.retain(|f| !(f.format == format && f.address == address));
                    f.push(Found { format, address: address.to_string(), at: std::time::Instant::now(), now, key: found.clone() });
                }
                found?
            }
        };
        seal(format, entity, &[key], now, &mut random)
    }
}
