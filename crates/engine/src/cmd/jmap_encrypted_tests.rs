// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Mail of a server that stores every message encrypted and lists little of one (#1520): what stays of
//! what it listed, what the window's list says of a message once it is open, and that none of it is
//! written, searched or given to an agent. The host that holds the keys is played by the tests.

use mailcraft_model::digital_signature::SignatureFormat;
use mailcraft_model::sync::{GraphFetched, GraphMessage};
use mailcraft_model::{Action, Address, Condition, Importance, Listed, Message, Rule, SealedListing, Sensitivity};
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

/// [`blob`] with these lines of who it is from and to and of its subject, and no others.
fn blob_saying(lines: &str) -> Vec<u8> {
    let whole = String::from_utf8(blob()).unwrap();
    format!("{lines}{}", &whole[whole.find("MIME-Version").unwrap()..]).into_bytes()
}

/// What such a server lists: all of who a message is from and to and of its subject, and nothing of its Cc.
const LISTING: SealedListing = SealedListing { from: Listed::Whole, to: Listed::Whole, cc: Listed::Nothing, subject: Listed::Whole };

fn listing(encrypted: bool) -> SealedListing {
    if encrypted { LISTING } else { SealedListing::default() }
}

fn inside() -> Plain {
    let entity = format!(
        "Subject: Minutes\r\nCc: Cy <cy@example.org>\r\nReply-To: desk@example.org\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"m\"\r\n\r\n--m\r\nContent-Type: text/plain\r\n\r\n{SECRET}\r\n--m\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=plan.pdf\r\n\r\n%PDF\r\n--m--\r\n"
    );
    Plain { data: Zeroizing::new(entity.into_bytes()), inline: false, signatures: Vec::new(), authenticated: true }
}

/// An account of such a server (or of another) with the message E1, its blob here as `mime`; the message.
fn with_message(encrypted: bool, mime: Vec<u8>) -> (Session, Id, Id) {
    with_listed(encrypted, GraphMessage { cut: true, sealed_listing: listing(encrypted), ..email("E1", "Minutes", 1_791_993_600) }, mime)
}

/// [`with_message`], of E1 as it is `listed`.
fn with_listed(encrypted: bool, listed: GraphMessage, mime: Vec<u8>) -> (Session, Id, Id) {
    let (mut s, account) = session();
    apply_jmap_mail(&mut s, JmapMailResult { encrypted_bodies: Some(encrypted), ..piece(account) }).unwrap();
    let listed = GraphMessage { preview: String::new(), has_attachments: None, ..listed };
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

/// What a server says of itself is no change of the owner's: an undo, and a redo, of what was done before it was
/// learnt leaves it known (#1524: taken back, the account's pictures would be downloaded past its server).
#[test]
fn what_a_server_last_said_of_itself_is_never_undone_nor_redone() {
    for says in [true, false] {
        let (mut s, account) = session();
        let learn =
            |s: &mut Session, says| apply_jmap_mail(s, JmapMailResult { encrypted_bodies: Some(says), ..piece(account) }).map(|_| ()).unwrap();
        let known = |s: &Session| s.mailbox.account(account).unwrap().encrypted_bodies;
        learn(&mut s, !says);
        s.run("folder.new", &json!({"account": account, "name": "Plans"})).unwrap();
        learn(&mut s, says);
        assert!(s.undo());
        assert_eq!(known(&s), says, "undone");
        learn(&mut s, !says);
        assert!(s.redo());
        assert_eq!(known(&s), !says, "redone");
        // A server the owner went back to by undoing is as it last said, not as the other one says.
        learn(&mut s, says);
        s.run("account.edit", &json!({"id": account, "jmap": {"session": "https://other.example.org/jmap"}})).unwrap();
        s.mailbox.account_mut(account).unwrap().encrypted_bodies = !says;
        assert!(s.undo());
        assert_eq!(known(&s), says, "back to the server before");
        assert!(s.redo());
        // Not under another address on the same server, where a "no" may be that address's alone.
        s.mailbox.account_mut(account).unwrap().encrypted_bodies = true;
        s.run("account.edit", &json!({"id": account, "email": "someone.else@example.org"})).unwrap();
        s.mailbox.account_mut(account).unwrap().encrypted_bodies = false;
        assert!(s.undo());
        assert!(known(&s), "another address's no");
    }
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
    assert!(!m.unfetched && !m.headers_cut && m.parts_sealed && m.has_original());
    // Any other server's message is what its bytes say, as before.
    let (s, _, id) = with_message(false, blob());
    let m = s.mailbox.message(id).unwrap();
    assert_eq!((m.subject.as_str(), m.from.email.as_str(), m.message_id.as_str()), ("...", "someone@elsewhere.example", "other@elsewhere.example"));
}

#[test]
fn the_row_of_an_opened_message_says_what_it_opened_to_in_memory_only() {
    let (mut s, _, id) = with_message(true, blob());
    let stored = s.mailbox.message(id).unwrap().clone();
    assert!(row(&s, id).is_none() && !crate::columns::has_files(&stored), "not open: no line, and no paperclip for its encrypted part");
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
        let out = s.run(command, &params).unwrap().to_string();
        assert!(!out.contains("4417") && !out.contains("plan.pdf") && !out.contains("cy@example.org"), "{command}: {out}");
    }
    // Let go of, the row says nothing again.
    s.forget_decryption(id);
    assert!(row(&s, id).is_none() && s.decrypted_view_gone(&opened));
}

#[test]
fn a_message_of_any_other_server_has_the_row_it_had() {
    let (mut s, _, id) = with_message(false, blob());
    assert!(!s.mailbox.message(id).unwrap().parts_sealed);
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
        assert!(row(&s, id).is_none() && !crate::columns::has_files(&before));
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

/// Mail of such an account, or of another whose server says it has no file, with `rule` there before it:
/// as it was listed, then with its message here, then after Run Rules Now. Whether the rule acted by then.
fn acted(encrypted: bool, mime: Vec<u8>, conditions: Vec<Condition>, exceptions: Vec<Condition>) -> [bool; 3] {
    acted_on(encrypted, GraphMessage { to: team(), sealed_listing: listing(encrypted), ..minutes() }, mime, conditions, exceptions)
}

fn minutes() -> GraphMessage {
    email("E1", "Minutes", 1_791_993_600)
}

fn team() -> Vec<Address> {
    vec![Address::new("", "team@example.org")]
}

/// [`acted`], on E1 as it is `listed`.
fn acted_on(encrypted: bool, listed: GraphMessage, mime: Vec<u8>, conditions: Vec<Condition>, exceptions: Vec<Condition>) -> [bool; 3] {
    let (mut s, account) = session();
    apply_jmap_mail(&mut s, JmapMailResult { encrypted_bodies: Some(encrypted), ..piece(account) }).unwrap();
    s.mailbox.rules.push(Rule {
        id: 1,
        name: "R".into(),
        enabled: true,
        conditions,
        exceptions,
        actions: vec![Action::Delete],
        ..Default::default()
    });
    let says = (!encrypted).then_some(false);
    let listed = GraphMessage { preview: String::new(), has_attachments: says, ..listed };
    run(&mut s, account, vec![window("M1", vec![listed], true)], true);
    // (No run of a JMAP account runs the rules on what it brings yet, only Run Rules Now does. What they do to
    // mail as it arrives, and once it is here, is asked of the mailbox itself, as any other account's run asks.)
    let (clock, id) = (s.rule_clock(), here(&s, account, "E1").unwrap().id);
    s.mailbox.apply_rules(id, &clock);
    let inbox = s.mailbox.folder_by_server(account, "M1").unwrap();
    let gone = |s: &Session| here(s, account, "E1").is_none_or(|m| m.folder != inbox);
    let arrived = gone(&s);
    let fetched = vec![GraphFetched { id: "E1".into(), mime }];
    apply_jmap_fetch(&mut s, GraphFetchResult { account, email: ME.into(), fetched, ..Default::default() }).unwrap();
    let whole = gone(&s);
    s.run("rules.run", &json!({"folder": inbox})).unwrap();
    [arrived, whole, gone(&s)]
}

fn from_zoe() -> Condition {
    Condition::From(vec!["zoe@example.org".into()])
}

#[test]
fn a_rule_that_turns_on_what_the_server_cant_say_does_nothing() {
    let words = || vec!["vault".to_string()];
    for what in [
        Condition::HasAttachment,
        Condition::BodyContains(words()),
        Condition::SubjectOrBodyContains(words()),
        Condition::HeaderContains(words()),
        Condition::MeetingRequest,
        Condition::AutomaticReply,
        Condition::Sensitivity(Sensitivity::Normal),
        Condition::Sensitivity(Sensitivity::Private),
        Condition::Importance(Importance::Normal),
        Condition::Importance(Importance::High),
        Condition::SentTo(vec!["cy@example.org".into()]),
        Condition::ToContains(vec!["cy@".into()]),
        Condition::CcMe,
        Condition::ToOrCcMe,
    ] {
        assert_eq!(acted(true, blob(), vec![from_zoe()], vec![what.clone()]), [false; 3], "except if {what:?}");
        assert_eq!(acted(true, blob(), vec![from_zoe(), what.clone()], vec![]), [false; 3], "when {what:?}");
    }
    // (What a server did say is gone by, and what doesn't turn on it acts.)
    assert_eq!(
        acted(false, b"From: zoe@example.org\r\nSubject: Minutes\r\n\r\nHello.\r\n".to_vec(), vec![from_zoe()], vec![Condition::HasAttachment]),
        [true; 3]
    );
    assert_eq!(acted(true, blob(), vec![from_zoe()], vec![]), [true; 3]);
}

#[test]
fn a_rule_that_reads_to_alone_goes_by_the_to_the_server_lists() {
    assert_eq!(acted(true, blob(), vec![Condition::NotToMe], vec![]), [true; 3]);
    assert_eq!(acted(true, blob(), vec![from_zoe()], vec![Condition::ToMe]), [true; 3]);
    assert_eq!(acted(true, blob(), vec![Condition::ToMe], vec![]), [false; 3]);
    // Sent only to me needs the Cc too, which isn't listed.
    let (s, _, id) = with_message(true, blob());
    let m = s.mailbox.message(id).unwrap();
    let how = mailcraft_model::Matching { me: ME, ..Default::default() };
    assert!(Condition::SentOnlyToMe.untold_in(m, &how) && !Condition::SentOnlyToMe.holds_in(m, &how));
}

#[test]
fn what_the_server_listed_whole_never_gives_way_to_the_encrypted_messages_header() {
    let fetched = |listed: GraphMessage, mime: Vec<u8>| {
        let (s, _, id) = with_listed(true, listed, mime);
        s.mailbox.message(id).unwrap().clone()
    };
    let emails = |list: &[Address]| list.iter().map(|a| a.email.clone()).collect::<Vec<_>>().join(" ");
    let outer = || {
        blob_saying(&format!(
            "From: someone@elsewhere.example\r\nTo: {ME}, bo@example.org\r\nCc: outer@example.org\r\nSubject: Minutes placeholder\r\n"
        ))
    };
    let whole = SealedListing { cc: Listed::Whole, ..LISTING };
    let m = fetched(GraphMessage { cc: vec![Address::new("", "listed@example.org")], sealed_listing: whole, ..minutes() }, outer());
    assert_eq!((emails(&m.to), emails(&m.cc), m.subject.as_str(), m.sealed_listing), (ME.into(), "listed@example.org".into(), "Minutes", whole));
    // Nobody, and no words, are the whole of it too.
    let m = fetched(GraphMessage { to: vec![], subject: String::new(), sealed_listing: whole, ..minutes() }, outer());
    assert_eq!((m.to.len(), m.cc.len(), m.subject.as_str()), (0, 0, ""));
    // What it listed a part of is gone on with by a header that begins with that, and is the header's then.
    let part = SealedListing { to: Listed::Part, cc: Listed::Part, subject: Listed::Part, ..LISTING };
    let m = fetched(GraphMessage { cc: vec![Address::new("", "listed@example.org")], cut: true, sealed_listing: part, ..minutes() }, outer());
    assert_eq!((emails(&m.to), emails(&m.cc)), (format!("{ME} bo@example.org"), "listed@example.org".into()));
    let header = SealedListing { to: Listed::Nothing, subject: Listed::Nothing, ..part };
    assert_eq!((m.subject.as_str(), m.sealed_listing), ("Minutes placeholder", header));
    // So no rule goes by who or what the header added.
    let words = |word: &str| vec![word.to_string()];
    for added in [Condition::SentTo(words("bo@example.org")), Condition::ToContains(words("bo@")), Condition::SubjectContains(words("placeholder"))] {
        let listed = GraphMessage { cut: true, sealed_listing: part, ..minutes() };
        assert_eq!(acted_on(true, listed, outer(), vec![added.clone()], vec![]), [false; 3], "{added:?}");
    }
    // What it said nothing of is shown as the header has it, and is no more known for that.
    let none = GraphMessage { from: Address::default(), to: vec![], subject: String::new(), cut: true, ..minutes() };
    let m = fetched(none, outer());
    assert_eq!((m.from.email.as_str(), m.to.len(), emails(&m.cc)), ("someone@elsewhere.example", 2, "outer@example.org".into()));
    assert!(m.subject == "Minutes placeholder" && m.parts_sealed && m.sealed_listing.is_empty());
    // It is kept in the mailbox file. A file that says nothing of it, or no such word, knows nothing.
    let listed = GraphMessage { cc: vec![Address::new("", "listed@example.org")], sealed_listing: part, ..minutes() };
    let kept = serde_json::to_value(fetched(listed, outer())).unwrap();
    assert_eq!(serde_json::from_value::<Message>(kept.clone()).unwrap().sealed_listing, header);
    let mut odd = kept;
    odd["sealedListing"] = json!({"to": "everyone"});
    assert!(serde_json::from_value::<Message>(odd).unwrap().sealed_listing.is_empty());
}

#[test]
fn a_rule_never_acts_on_a_sender_a_recipient_or_a_subject_the_server_didnt_list() {
    let words = |word: &str| vec![word.to_string()];
    let by_subject = || Condition::SubjectContains(words("minutes"));
    // Once with a header that says nothing either, and once with one that says something else.
    for outer in ["", "From: someone@elsewhere.example\r\nTo: undisclosed@elsewhere.example\r\nCc: undisclosed@elsewhere.example\r\nSubject: ...\r\n"]
    {
        let acts = |listed: &GraphMessage, conditions: Vec<Condition>, exceptions: Vec<Condition>| {
            acted_on(true, listed.clone(), blob_saying(outer), conditions, exceptions)
        };
        // Who it is from.
        let from =
            GraphMessage { from: Address::default(), to: team(), sealed_listing: SealedListing { from: Listed::Nothing, ..LISTING }, ..minutes() };
        assert_eq!(acts(&from, vec![by_subject()], vec![from_zoe()]), [false; 3], "{outer}");
        assert_eq!(acts(&from, vec![by_subject()], vec![Condition::FromContains(words("zoe"))]), [false; 3], "{outer}");
        assert_eq!(acts(&from, vec![Condition::FromContains(words("elsewhere"))], vec![]), [false; 3], "{outer}");
        assert_eq!(acts(&from, vec![by_subject()], vec![]), [true; 3], "{outer}");
        // Who it is to.
        let to = GraphMessage { to: vec![], cut: true, sealed_listing: SealedListing { to: Listed::Nothing, ..LISTING }, ..minutes() };
        assert_eq!(acts(&to, vec![Condition::NotToMe], vec![]), [false; 3], "{outer}");
        assert_eq!(acts(&to, vec![from_zoe()], vec![Condition::ToMe]), [false; 3], "{outer}");
        assert_eq!(acts(&to, vec![Condition::ToContains(words("undisclosed"))], vec![]), [false; 3], "{outer}");
        // Its subject.
        let subject =
            GraphMessage { subject: String::new(), cut: true, sealed_listing: SealedListing { subject: Listed::Nothing, ..LISTING }, ..minutes() };
        assert_eq!(acts(&subject, vec![from_zoe()], vec![by_subject()]), [false; 3], "{outer}");
        assert_eq!(acts(&subject, vec![Condition::SubjectContains(words("..."))], vec![]), [false; 3], "{outer}");
        // A To listed whole with nobody in it, and a Cc listed at all, are gone by.
        let whole = GraphMessage { to: vec![], sealed_listing: SealedListing { cc: Listed::Whole, ..LISTING }, ..minutes() };
        assert_eq!(acts(&whole, vec![Condition::NotToMe], vec![Condition::CcMe]), [true; 3], "{outer}");
    }
}

#[test]
fn white_space_made_plain_leaves_a_field_listed_whole() {
    let whole = SealedListing { cc: Listed::Whole, ..LISTING };
    let team = || "team@example.org";
    for space in ['\u{a0}', '\u{202f}', '\u{3000}'] {
        let listed = GraphMessage {
            subject: format!("Facture{space}12{space}:"),
            from: Address::new(format!("Zoe{space}Park"), "zoe@example.org"),
            to: vec![Address::new(format!("The{space}team"), team())],
            cc: vec![Address::new(format!("Cy{space}Li"), "cy@example.org")],
            sealed_listing: whole,
            ..minutes()
        };
        // The header goes on where the listing ends, and is nobody's word on it.
        let outer =
            || blob_saying("To: team@example.org, bo@example.org\r\nCc: cy@example.org, di@example.org\r\nSubject: Facture 12 : placeholder\r\n");
        let (s, _, id) = with_listed(true, listed.clone(), outer());
        let m = s.mailbox.message(id).unwrap();
        assert_eq!((m.subject.as_str(), m.from.name.as_str(), m.sealed_listing), ("Facture 12 :", "Zoe Park", whole), "{space:?}");
        assert_eq!((m.to.len(), m.to[0].name.as_str(), m.cc.len(), m.cc[0].name.as_str()), (1, "The team", 1, "Cy Li"), "{space:?}");
        // So the rules can tell.
        let words = |word: &str| vec![word.to_string()];
        let exceptions = vec![
            Condition::SubjectContains(words("vault")),
            Condition::FromContains(words("bo")),
            Condition::ToContains(words("bo@")),
            Condition::CcMe,
        ];
        assert_eq!(acted_on(true, listed, outer(), vec![Condition::NotToMe], exceptions), [true; 3], "{space:?}");
    }
    // Somebody left out, or a name, an address or a subject cut short, is a part all the same.
    let long = "x".repeat(2_000);
    for person in [Address::new("", "a;b@example.org"), Address::new(long.clone(), team()), Address::new("", format!("{long}@example.org"))] {
        let people = vec![person.clone()];
        let listed = GraphMessage { subject: long.clone(), from: person, to: people.clone(), cc: people, sealed_listing: whole, ..minutes() };
        let (mut s, account) = session();
        apply_jmap_mail(&mut s, JmapMailResult { encrypted_bodies: Some(true), ..piece(account) }).unwrap();
        run(&mut s, account, vec![window("M1", vec![listed], true)], true);
        let part = Listed::Part;
        assert_eq!(here(&s, account, "E1").unwrap().sealed_listing, SealedListing { from: part, to: part, cc: part, subject: part });
    }
}

#[test]
fn a_sender_listed_by_name_alone_keeps_the_name_and_the_address_is_not_known() {
    let by_name =
        || GraphMessage { from: Address::new("Zoe Park", ""), sealed_listing: SealedListing { from: Listed::Part, ..LISTING }, ..minutes() };
    let (s, _, id) = with_listed(true, by_name(), blob());
    let m = s.mailbox.message(id).unwrap();
    assert_eq!((m.from.name.as_str(), m.from.email.as_str(), m.sealed_listing.from), ("Zoe Park", "", Listed::Part));
    let words = |word: &str| vec![word.to_string()];
    let by_subject = || Condition::SubjectContains(words("minutes"));
    assert_eq!(acted_on(true, by_name(), blob(), vec![Condition::From(words("someone@elsewhere.example"))], vec![]), [false; 3]);
    assert_eq!(acted_on(true, by_name(), blob(), vec![by_subject()], vec![from_zoe()]), [false; 3], "she may be who it is from");
    // The name was listed, so a rule may go by it.
    assert_eq!(acted_on(true, by_name(), blob(), vec![Condition::FromContains(words("zoe park"))], vec![]), [true; 3]);
}

#[test]
fn a_draft_that_turns_up_in_sent_items_has_the_sender_that_was_listed_then() {
    let unlisted = SealedListing { from: Listed::Nothing, ..LISTING };
    let ada = Address::new("Ada", ME);
    // As it was listed in Drafts, as it is in Sent Items, and who it is from then, with what was listed of that.
    let outer = "someone@elsewhere.example";
    for ((draft, draft_said), (sent, sent_said), email_then) in [
        ((Address::default(), unlisted), (ada.clone(), LISTING), ME),
        ((ada.clone(), LISTING), (Address::default(), unlisted), ME),
        ((Address::default(), unlisted), (Address::default(), unlisted), outer),
    ] {
        let (mut s, account) = session();
        apply_jmap_mail(&mut s, JmapMailResult { encrypted_bodies: Some(true), ..piece(account) }).unwrap();
        let listed = |from: &Address, sealed_listing: SealedListing, draft: bool| GraphMessage {
            from: from.clone(),
            sealed_listing,
            draft: Some(draft),
            has_attachments: None,
            ..email("D1", "Plan", 1_791_993_600)
        };
        let fetch = |s: &mut Session| {
            let fetched = vec![GraphFetched { id: "D1".into(), mime: blob() }];
            apply_jmap_fetch(s, GraphFetchResult { account, email: ME.into(), fetched, ..Default::default() }).unwrap();
        };
        run(&mut s, account, vec![window("M3", vec![listed(&draft, draft_said, true)], true)], true);
        assert!(here(&s, account, "D1").unwrap().draft);
        fetch(&mut s);
        run(&mut s, account, vec![window("M2", vec![listed(&sent, sent_said, false)], true)], true);
        let said = if email_then == ME { Listed::Whole } else { Listed::Nothing };
        for fetched in [false, true] {
            if fetched {
                fetch(&mut s);
            }
            let m = here(&s, account, "D1").unwrap();
            assert_eq!((m.draft, m.unfetched), (false, !fetched));
            assert_eq!((m.from.email.as_str(), m.sealed_listing.from), (email_then, said), "fetched: {fetched}");
        }
    }
}

#[test]
fn nothing_says_such_a_message_has_files_nor_that_it_has_none() {
    let check = |s: &mut Session, account: Id, what: &str| {
        s.run("folder.select", &json!({"id": s.mailbox.folder_by_server(account, "M1").unwrap()})).unwrap();
        for query in ["hasattachment:yes", "-has:attachment"] {
            let found = s.run("mail.list", &json!({"query": query})).unwrap();
            assert_eq!(found["messages"].as_array().map(Vec::len), Some(0), "{what}: {query}");
        }
        let m = here(s, account, "E1").unwrap();
        assert!(!crate::columns::has_files(m) && !crate::columns::sorts_with_files(m) && !m.has_attachments(), "{what}: it wears no paperclip");
        assert!(Condition::HasAttachment.unread_in(m), "{what}");
    };
    let (mut s, account, id) = with_message(true, blob());
    check(&mut s, account, "whole");
    // Back to its headers, as Mail to keep offline leaves an older one.
    super::super::graph_down::thin_message(s.mailbox.message_mut(id).unwrap(), String::new());
    check(&mut s, account, "thinned");
    // Through the mailbox file too.
    let kept = crate::io::write_mailbox(&s.mailbox).unwrap();
    let mut s = Session::new(crate::io::read_mailbox(&kept).unwrap());
    check(&mut s, account, "opened again");
    // On its arrival, before any of it is here.
    let (mut s, account) = session();
    apply_jmap_mail(&mut s, JmapMailResult { encrypted_bodies: Some(true), ..piece(account) }).unwrap();
    run(&mut s, account, vec![window("M1", vec![GraphMessage { has_attachments: None, ..email("E1", "Minutes", 1_791_993_600) }], true)], true);
    check(&mut s, account, "listed");
}

#[test]
fn a_reply_that_leaves_out_people_named_inside_says_so_and_names_them_nowhere() {
    // The Reply-To and the Cc are inside: a reply lacks the first, a reply to all both.
    for command in ["mail.reply", "mail.replyAll"] {
        let (mut s, _, id) = with_message(true, blob());
        finish(&mut s, id, Ok(inside()));
        let answer = s.run(command, &json!({"id": id})).unwrap().to_string();
        s.note_names_left_out();
        let c = s.compose.clone().unwrap();
        assert!(c.names_left_out, "{command}: the owner isn't told");
        // Not in the message being written, what is kept of it, its draft, or what a command answers.
        let mut told = vec![answer, format!("{c:?}"), serde_json::to_string(&c).unwrap()];
        told.push(s.run("compose.saveDraft", &json!({})).unwrap().to_string());
        told.push(String::from_utf8_lossy(&crate::io::write_mailbox(&s.mailbox).unwrap()).into_owned());
        told.push(s.run("mail.list", &json!({})).unwrap().to_string());
        for told in &told {
            assert!(!told.contains("cy@example.org") && !told.contains("desk@example.org"), "{command}: {told}");
        }
        let kept = serde_json::to_string(&c).unwrap();
        assert!(!kept.contains("namesLeftOut") && !kept.contains("names_left_out"), "{command}: an agent is told nothing of it");
        // It still says so once the message is let go of, and no more once they are all added, open or not.
        s.forget_decryption(id);
        for open in [false, true] {
            if open {
                finish(&mut s, id, Ok(inside()));
            }
            for (cc, left_out) in [("", true), ("bo@example.org", true), ("Cy <CY@example.org>; desk@example.org", false)] {
                s.compose.as_mut().unwrap().cc = cc.into();
                s.note_names_left_out();
                assert_eq!(s.compose.as_ref().unwrap().names_left_out, left_out, "{command}, open {open}: {cc}");
            }
        }
    }
}

#[test]
fn a_reply_that_leaves_nobody_out_says_nothing() {
    let told = |encrypted: bool, entity: &str, command: &str| {
        let (mut s, _, id) = with_message(encrypted, blob());
        let plain = Plain { data: Zeroizing::new(format!("{entity}Content-Type: text/plain\r\n\r\nHi\r\n").into_bytes()), ..inside() };
        finish(&mut s, id, Ok(plain));
        s.run(command, &json!({"id": id})).unwrap();
        s.note_names_left_out();
        s.compose.as_ref().unwrap().names_left_out
    };
    assert!(told(true, "Cc: cy@example.org\r\n", "mail.replyAll"));
    // A reply to the sender alone leaves the Cc out as it always does; a forward answers nobody.
    assert!(!told(true, "Cc: cy@example.org\r\n", "mail.reply"));
    assert!(!told(true, "Cc: cy@example.org\r\nReply-To: desk@example.org\r\n", "mail.forward"));
    // The owner, and the sender, who are in it or never are.
    assert!(!told(true, &format!("Cc: {ME}\r\nReply-To: ZOE@example.org\r\n"), "mail.replyAll"));
    assert!(!told(true, "", "mail.replyAll"));
    // Any other server's says who it went to itself.
    assert!(!told(false, "Cc: cy@example.org\r\n", "mail.replyAll"));
}

#[test]
fn a_reply_says_nothing_of_the_owners_addresses_it_leaves_out_by_itself() {
    let other = "ada@second.example";
    let told = |from: &str, entity: &str| {
        let listed = GraphMessage { from: Address::new("", from), to: team(), sealed_listing: LISTING, ..minutes() };
        let (mut s, _, id) = with_listed(true, listed, blob());
        s.run("account.add", &json!({"email": other})).unwrap();
        let plain = Plain { data: Zeroizing::new(format!("{entity}Content-Type: text/plain\r\n\r\nHi\r\n").into_bytes()), ..inside() };
        finish(&mut s, id, Ok(plain));
        s.run("mail.replyAll", &json!({"id": id})).unwrap();
        s.note_names_left_out();
        s.compose.as_ref().unwrap().names_left_out
    };
    // A Reply All to mail the owner sent goes to none of their accounts; one to mail that came in goes to the
    // others in its Cc, though never to one in its Reply-To.
    assert!(!told(ME, &format!("Cc: {other}\r\n")));
    assert!(told(ME, &format!("Cc: {other}, cy@example.org\r\n")));
    assert!(told("zoe@example.org", &format!("Cc: {other}\r\n")));
    assert!(!told("zoe@example.org", &format!("Reply-To: {other}\r\n")));
}

#[test]
fn in_the_browser_no_key_is_at_hand_and_the_message_says_so_and_stays() {
    let (mut s, _, id) = with_message(true, blob());
    let before = s.mailbox.message(id).unwrap().clone();
    assert!(s.begin_decrypt_in(id, true).is_none());
    assert_eq!(s.decryption(id), Decryption::Failed(SignatureFormat::OpenPgp, Failure::Unavailable));
    assert_eq!(*s.mailbox.message(id).unwrap(), before);
    // A message that isn't encrypted has nothing to say.
    let (mut s, _, id) = with_message(false, b"Subject: Hi\r\n\r\nHello.\r\n".to_vec());
    assert!(s.begin_decrypt_in(id, true).is_none());
    assert_eq!(s.decryption(id), Decryption::NotEncrypted);
}

const PLAIN: &[u8] = b"From: zoe@example.org\r\nTo: team@example.org\r\nCc: cy@example.org\r\nSubject: Minutes\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"m\"\r\n\r\n--m\r\nContent-Type: text/plain\r\n\r\nHello.\r\n--m\r\nContent-Type: application/pdf\r\nContent-Disposition: attachment; filename=plan.pdf\r\n\r\n%PDF\r\n--m--\r\n";

#[test]
fn a_plain_message_of_such_a_server_keeps_its_own_text_and_files() {
    let (s, _, id) = with_message(true, PLAIN.to_vec());
    let m = s.mailbox.message(id).unwrap();
    assert!(!m.parts_sealed && m.has_attachments() && crate::columns::has_files(m) && m.body.text.contains("Hello."));
    let words = Condition::BodyContains(vec!["vault".into()]);
    assert!(!Condition::HasAttachment.unread_in(m) && !words.unread_in(m) && !Condition::CcMe.unread_in(m));
}

#[test]
fn a_sealed_message_moved_to_an_ordinary_account_stays_sealed() {
    let (mut s, _, id) = with_message(true, blob());
    let local = s.mailbox.local_account();
    let inbox = s.mailbox.folder_of_kind(local, mailcraft_model::FolderKind::Inbox).unwrap();
    let m = s.mailbox.message_mut(id).unwrap();
    (m.account, m.folder, m.server) = (local, inbox, None);
    let take = |s: &mut Session, mime: &[u8]| {
        super::super::graph_down::take_mime(&mut s.mailbox, id, local, mime, false).unwrap();
        s.mailbox.message(id).unwrap().clone()
    };
    let m = take(&mut s, &blob());
    assert!(m.parts_sealed && !m.has_attachments());
    assert_eq!(m.subject, "Minutes", "what it was listed by stays with it");
    // Its bytes plain there: it says what it has, and a message that never was sealed stays so.
    assert!(!take(&mut s, PLAIN).parts_sealed && !take(&mut s, &blob()).parts_sealed);
}

#[test]
fn a_sealed_message_downloaded_once_the_server_says_no_more_that_it_encrypts_stays_sealed() {
    let (mut s, account, id) = with_message(true, blob());
    super::super::graph_down::thin_message(s.mailbox.message_mut(id).unwrap(), String::new());
    apply_jmap_mail(&mut s, JmapMailResult { encrypted_bodies: Some(false), ..piece(account) }).unwrap();
    assert!(s.mailbox.message(id).unwrap().parts_sealed, "not here: as it was");
    let fetched = vec![GraphFetched { id: "E1".into(), mime: blob() }];
    apply_jmap_fetch(&mut s, GraphFetchResult { account, email: ME.into(), fetched, ..Default::default() }).unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert!(!m.unfetched && m.parts_sealed && m.subject == "Minutes");
}

#[test]
fn undo_of_a_draft_saved_over_a_sealed_one_seals_it_again() {
    let (mut s, account) = session();
    apply_jmap_mail(&mut s, JmapMailResult { encrypted_bodies: Some(true), ..piece(account) }).unwrap();
    let listed = GraphMessage { draft: Some(true), has_attachments: None, sealed_listing: LISTING, ..email("D1", "Plan", 1) };
    run(&mut s, account, vec![window("M3", vec![listed], true)], true);
    let id = here(&s, account, "D1").unwrap().id;
    let fetched = vec![GraphFetched { id: "D1".into(), mime: blob() }];
    apply_jmap_fetch(&mut s, GraphFetchResult { account, email: ME.into(), fetched, ..Default::default() }).unwrap();
    // (Open Draft refuses one, #1523: a save would take the place of the draft itself. One open all the same.)
    assert!(s.run("mail.editDraft", &json!({"id": id})).is_err());
    let open = crate::Compose { mode: crate::ComposeMode::Draft, account, draft: Some(id), ..Default::default() };
    s.open_compose(open).unwrap();
    s.run("compose.set", &json!({"body": "Mine"})).unwrap();
    s.run("compose.saveDraft", &json!({})).unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert!(!m.parts_sealed && m.body.text.contains("Mine"));
    s.run("edit.undo", &json!({})).unwrap();
    let m = s.mailbox.message(id).unwrap();
    assert!(!m.body.text.contains("Mine") && m.parts_sealed && m.sealed_listing == LISTING);
}
