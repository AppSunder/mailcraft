// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a server that stores every message encrypted ([`EncryptedBodies`]) is given of a message of the
//! owner's (#1523): the message encrypted to the owner's own key (PGP/MIME, RFC 3156 §4), and beside it the few
//! fields the server lists (the `header` of its `Email/import`).
//!
//! **What is inside** is the message whole, its header with it: opened, it says who was in Cc and where
//! replies go, as any message of such a server does. **Outside**, the encrypted message has the fields
//! the server is told anyway but for the subject (`...`): who it is from and to, its date, its Message-ID and
//! what it refers to. Nobody in Cc is named there or in `header`; who is in Bcc is not in the
//! message that is encrypted either.
//!
//! **The encryption** is the host's ([`Seal`]): it has the key and the random numbers. What it hands back is
//! held to be an encrypted message before anything of it goes anywhere, and a message it can't encrypt
//! is held: such a server never gets one in the clear to keep.

use mailcraft_mime_model::WriteOptions;
use mailcraft_model::{Address, Message, Original};
use serde_json::{Value, json};

use crate::EncryptedBodies;

/// Encrypts a MIME entity to the OpenPGP key of the owner's own for an address: the body of the PGP/MIME
/// message (its content fields and the body), or why it can't be, in words.
pub type Seal<'a> = dyn Fn(&str, &[u8]) -> Result<Vec<u8>, String> + 'a;

/// Why a message is held, where the reason is this program's own.
pub(super) const CANT_SEAL: &str = "this server keeps only encrypted mail, and MailCraft can't encrypt the copy for Sent here";
pub(super) const CANT_TAKE: &str = "this server keeps only encrypted mail, and doesn't offer a way to send that MailCraft knows";
pub(super) const TOO_MANY_NAMED: &str = "this server lists who a message is to, and this one names more people than MailCraft can tell it";
const NOT_SEALED: &str = "this server keeps only encrypted mail, and its copy couldn't be encrypted";

/// A message as such a server keeps it.
#[derive(Debug)]
pub(super) struct Sealed {
    /// The encrypted message.
    pub(super) octets: Vec<u8>,
    /// What the server lists of it, in the formats of RFC 8621 §4.1.2.
    pub(super) header: Value,
}

/// The message `octets`, as `server` keeps it for the owner at `email`; or why it can't be
/// sent through that server.
pub(super) fn sealed(server: &EncryptedBodies, seal: Option<&Seal<'_>>, email: &str, octets: &[u8]) -> Result<Sealed, String> {
    if !server.import_takes_header() || !server.submission_takes_plaintext() {
        return Err(CANT_TAKE.into());
    }
    let seal = seal.ok_or(CANT_SEAL)?;
    let body = seal(email, octets).map_err(|why| format!("{NOT_SEALED}: {why}"))?;
    // As it was written, Message-ID and all: what the server lists is what went to others.
    let head = octets.windows(4).position(|end| end == b"\r\n\r\n").and_then(|at| octets.get(..at.saturating_add(4))).unwrap_or(octets);
    let says = mailcraft_mime_model::parse(head);
    // (Read in part, it would be listed as having gone to fewer than it did.)
    if says.headers_cut {
        return Err(TOO_MANY_NAMED.into());
    }
    let outside = Message {
        from: says.from.clone(),
        to: says.to.clone(),
        subject: "...".into(),
        date: says.date,
        message_id: says.message_id.clone(),
        in_reply_to: says.in_reply_to.clone(),
        references: says.references.clone(),
        original: Original::new(body),
        ..Default::default()
    };
    let options = WriteOptions { include_bcc: false, offset_minutes: mailcraft_time::local_offset_minutes(says.date) };
    let copy = mailcraft_mime_model::write_to_send(&outside, &options);
    if !mailcraft_mime_model::is_encrypted(&copy) {
        return Err(NOT_SEALED.into());
    }
    let header = json!({
        "subject": says.subject,
        "from": people(std::slice::from_ref(&says.from)),
        "to": people(&says.to),
        "sentAt": mailcraft_time::format_iso_utc(says.date),
        "messageId": Some(&says.message_id).filter(|id| !id.is_empty()).map(|id| [id]),
        "references": says.references,
    });
    Ok(Sealed { octets: copy, header })
}

/// `list` as a list of `EmailAddress` (RFC 8621 §4.1.2.3).
fn people(list: &[Address]) -> Value {
    list.iter().map(|who| json!({"name": Some(&who.name).filter(|name| !name.is_empty()), "email": who.email})).collect()
}
