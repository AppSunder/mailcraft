// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Mail of a server that stores every message encrypted and lists little of one (#1520): what stays of
//! what it listed, what the window's list says of a message once it is open, and that none of it is
//! written, searched or given to an agent. The host that holds the keys is played by the tests.

use mailcraft_model::Message;
use mailcraft_model::digital_signature::SignatureFormat;
use mailcraft_model::sync::{GraphFetched, GraphMessage};
use serde_json::json;
use zeroize::Zeroizing;

use super::tests::{ME, email, here, piece, run, session, window};
use super::*;
use crate::decrypt::{Decryption, Failure, Plain};

const SECRET: &str = "the vault code is 4417";

/// What such a server has of a message: a header that says less than its listing, and encrypted parts.
fn blob() -> Vec<u8> {
    b"From: someone@elsewhere.example\r\nTo: undisclosed@elsewhere.example\r\nSubject: ...\r\nMessage-ID: <other@elsewhere.example>\r\nDate: Thu, 01 Jan 2026 00:00:00 +0000\r\nMIME-Version: 1.0\r\nContent-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=\"b\"\r\n\r\n--b\r\nContent-Type: application/pgp-encrypted\r\n\r\nVersion: 1\r\n--b\r\nContent-Type: application/octet-stream; name=\"encrypted.asc\"\r\n\r\n-----BEGIN PGP MESSAGE-----\r\n\r\nwcDMA3wvqk35PDeyAQv/\r\n-----END PGP MESSAGE-----\r\n--b--\r\n".to_vec()
}

fn inside() -> Plain {
    let entity = format!(
        "Subject: Minutes\r\nCc: Cy <cy@example.org>\r\nReply-To: desk@example.org\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"m\"\r\n\r\n--m\r\nContent-Type: text/plain\r\n\r\n{SECRET}\r\n--m\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=plan.pdf\r\n\r\n%PDF\r\n--m--\r\n"
    );
    Plain { data: Zeroizing::new(entity.into_bytes()), inline: false, signatures: Vec::new(), authenticated: true }
}

/// An account of such a server (or of another) with the message E1, its blob here as `mime`; the message.
fn with_message(encrypted: bool, mime: Vec<u8>) -> (Session, Id, Id) {
    let (mut s, account) = session();
    apply_jmap_mail(&mut s, JmapMailResult { encrypted_bodies: Some(encrypted), ..piece(account) }).unwrap();
    let listed = GraphMessage { preview: String::new(), has_attachments: None, cut: true, ..email("E1", "Minutes", 1_791_993_600) };
    run(&mut s, account, vec![window("M1", vec![listed], true)], true);
    let id = here(&s, account, "E1").unwrap().id;
    let fetched = vec![GraphFetched { id: "E1".into(), mime }];
    apply_jmap_fetch(&mut s, GraphFetchResult { account, email: ME.into(), fetched, ..Default::default() }).unwrap();
    (s, account, id)
}

fn row(s: &Session, id: Id) -> Option<std::sync::Arc<Message>> {
    s.row_view(s.mailbox.message(id).unwrap())
}

fn finish(s: &mut Session, id: Id, outcome: Result<Plain, Failure>) {
    let job = s.begin_decrypt(id).expect("a job");
    s.finish_decrypt(id, job.token, outcome);
}

#[test]
fn an_account_knows_what_its_server_said_at_the_last_run_that_reached_it() {
    let (mut s, account) = session();
    let said = |s: &Session| s.mailbox.account(account).unwrap().encrypted_bodies;
    for (says, then) in [(None, false), (Some(true), true), (None, true), (Some(false), false), (Some(true), true)] {
        apply_jmap_mail(&mut s, JmapMailResult { encrypted_bodies: says, ..piece(account) }).unwrap();
        assert_eq!(said(&s), then, "{says:?}");
    }
    // It is kept in the mailbox file; a file from before, or with a word that isn't one, has none.
    let a = serde_json::to_value(s.mailbox.account(account).unwrap()).unwrap();
    assert_eq!(a["encryptedBodies"], true);
    let mut odd = a.clone();
    odd["encryptedBodies"] = json!("yes");
    assert!(!serde_json::from_value::<mailcraft_model::Account>(odd).unwrap().encrypted_bodies);
    // An answer meant for another server is refused before it is believed.
    let late = JmapMailResult { encrypted_bodies: Some(false), session: "https://old.example.org/jmap".into(), ..piece(account) };
    assert!(apply_jmap_mail(&mut s, late).is_err() && said(&s));
}

#[test]
fn what_the_server_listed_stays_when_the_message_comes_down() {
    let (s, _, id) = with_message(true, blob());
    let m = s.mailbox.message(id).unwrap();
    assert_eq!((m.subject.as_str(), m.from.email.as_str(), m.to[0].email.as_str()), ("Minutes", "zoe@example.org", ME));
    assert_eq!((m.message_id.as_str(), m.date), ("E1@example.org", 1_791_993_600 - 60));
    assert!(!m.unfetched && m.headers_cut && m.has_original());
    // Any other server's message is what its bytes say, as before.
    let (s, _, id) = with_message(false, blob());
    let m = s.mailbox.message(id).unwrap();
    assert_eq!((m.subject.as_str(), m.from.email.as_str(), m.message_id.as_str()), ("...", "someone@elsewhere.example", "other@elsewhere.example"));
}

#[test]
fn the_row_of_an_opened_message_says_what_it_opened_to_in_memory_only() {
    let (mut s, _, id) = with_message(true, blob());
    let stored = s.mailbox.message(id).unwrap().clone();
    assert!(row(&s, id).is_none() && s.row_sealed(&stored), "not open: no line, and no paperclip for its encrypted part");
    let before = crate::io::write_mailbox(&s.mailbox).unwrap();
    let steps = s.history.len();
    finish(&mut s, id, Ok(inside()));
    let opened = row(&s, id).unwrap();
    assert!(crate::list::row_preview(&s, &opened, 200).contains(SECRET));
    assert!(crate::columns::has_files(&opened));
    // The header it had none of, from inside; what was listed is as listed.
    assert_eq!((opened.cc[0].email.as_str(), opened.reply_to[0].email.as_str()), ("cy@example.org", "desk@example.org"));
    assert_eq!((opened.subject.as_str(), opened.from.email.as_str()), ("Minutes", "zoe@example.org"));
    // Nothing of it is stored, undone, searched or told to an agent.
    assert_eq!(*s.mailbox.message(id).unwrap(), stored);
    assert_eq!(crate::io::write_mailbox(&s.mailbox).unwrap(), before);
    assert_eq!(s.history.len(), steps);
    for (command, params) in [("mail.get", json!({"id": id})), ("mail.list", json!({})), ("mail.viewSource", json!({"id": id}))] {
        let out = s.run(command, &params).map(|v| v.to_string()).unwrap_or_default();
        assert!(!out.contains("4417") && !out.contains("plan.pdf") && !out.contains("cy@example.org"), "{command}: {out}");
    }
    // Let go of, the row says nothing again.
    s.forget_decryption(id);
    assert!(row(&s, id).is_none() && s.decrypted_view_gone(&opened));
}

#[test]
fn a_message_of_any_other_server_has_the_row_it_had() {
    let (mut s, _, id) = with_message(false, blob());
    assert!(!s.row_sealed(s.mailbox.message(id).unwrap()));
    finish(&mut s, id, Ok(inside()));
    assert!(row(&s, id).is_none());
    let view = s.decrypted_message(id).unwrap();
    assert!(view.body.text.contains(SECRET) && view.cc.is_empty() && view.reply_to.is_empty());
}

#[test]
fn a_message_no_key_opens_or_that_is_garbled_stays_as_it_is_and_can_be_tried_again() {
    for why in [Failure::NoKey, Failure::Unavailable, Failure::Failed] {
        let (mut s, _, id) = with_message(true, blob());
        let before = s.mailbox.message(id).unwrap().clone();
        finish(&mut s, id, Err(why.clone()));
        assert_eq!(s.decryption(id), Decryption::Failed(SignatureFormat::OpenPgp, why));
        assert!(row(&s, id).is_none() && s.row_sealed(&before));
        assert_eq!(*s.mailbox.message(id).unwrap(), before);
        s.forget_decryption(id);
        finish(&mut s, id, Ok(inside()));
        assert!(row(&s, id).is_some());
    }
    // Bytes that are no message at all: what was listed stays, and nothing is taken for encrypted.
    for junk in [&b""[..], b"\xff\xfe\x00\x01garbled", b"Content-Type: multipart/encrypted; boundary=\"b\"\r\n\r\n--b", b"\r\n\r\n"] {
        let (mut s, _, id) = with_message(true, junk.to_vec());
        let m = s.mailbox.message(id).unwrap();
        assert_eq!((m.subject.as_str(), m.from.email.as_str(), m.message_id.as_str()), ("Minutes", "zoe@example.org", "E1@example.org"));
        assert!(s.decrypted_message(id).is_none() && s.begin_decrypt(id).is_none_or(|job| job.original.as_slice() == junk));
    }
}

#[test]
fn a_search_of_the_text_is_done_here_without_a_word_of_the_server() {
    let (mut s, account, id) = with_message(true, blob());
    finish(&mut s, id, Ok(inside()));
    s.run("folder.select", &json!({"id": s.mailbox.folder_by_server(account, "M1").unwrap()})).unwrap();
    let found = s.run("mail.list", &json!({"query": "subject:minutes"})).unwrap();
    assert_eq!(found["messages"][0]["id"].as_u64(), Some(id));
    for query in ["body:vault", "4417", "hasattachment:yes vault"] {
        let found = s.run("mail.list", &json!({"query": query})).unwrap();
        assert_eq!(found["messages"].as_array().map(Vec::len), Some(0), "{query}: what it opened to isn't searched");
    }
}
