// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A server that stores every message encrypted and serves a few properties of one (#1520), beside one
//! that doesn't: what each is asked for, in every step of a run and in a download, and what is made of it.
//! Over the stand-in, which refuses such a client anything it doesn't list; every message is invented.

use std::collections::BTreeSet;
use std::sync::atomic::AtomicBool;

use mailcraft_model::sync::{GraphFetchResult, JmapChange, JmapFetchRequest, JmapOutcome, SendOutcome, SendUp};
use mailcraft_model::{Address, Body, Listed, Message, SealedListing};
use proptest::prelude::*;
use serde_json::json;

use super::sealed::CANT_TAKE;
use super::*;
use crate::connection::tests::any_json;
use crate::fetch::fetch_messages;
use crate::standin::{ENCRYPTED_PROPERTIES, SESSION, StandIn, TOKEN};
use crate::{CAPABILITY_ENCRYPTED_BODIES, Credentials, block_on};

const ME: &str = "ada@example.org";

/// A message as such a server stores one: the fields it keeps readable, and the rest encrypted.
fn stored(subject: &str) -> Vec<u8> {
    format!(
        "From: Zoe Park <zoe@example.org>\r\nTo: Ada <{ME}>, bo@example.org\r\nCc: cy@example.org\r\nSubject: {subject}\r\nMessage-ID: <{subject}@example.org>\r\n\
         Date: Thu, 15 Oct 2026 09:30:00 +0200\r\nMIME-Version: 1.0\r\nContent-Type: multipart/encrypted; protocol=\"application/pgp-encrypted\"; boundary=\"b\"\r\n\r\n\
         --b\r\nContent-Type: application/pgp-encrypted\r\n\r\nVersion: 1\r\n--b\r\nContent-Type: application/octet-stream\r\n\r\n\
         -----BEGIN PGP MESSAGE-----\r\n\r\nAAAA\r\n-----END PGP MESSAGE-----\r\n--b--\r\n"
    )
    .into_bytes()
}

/// A stand-in with an Inbox, a Sent and one message `kept` in the Inbox; the id of the message. `says`: the object
/// of the capability, of a server that has it.
fn world(says: Option<Value>) -> (StandIn, String) {
    let stand_in = StandIn::new();
    let id = stand_in.with(|d| {
        d.encrypted_bodies = says;
        d.identity(ME);
        let inbox = d.mailbox("Inbox", None, Some("inbox"));
        d.mailbox("Sent", None, Some("sent"));
        d.deliver(&inbox, &stored("kept"), &["$seen"], "2026-10-15T08:00:00Z")
    });
    (stand_in, id)
}

fn own_list() -> Option<Value> {
    Some(json!({"emailProperties": ENCRYPTED_PROPERTIES}))
}

fn asks() -> JmapMailRequest {
    let (email, session) = (ME.to_string(), SESSION.to_string());
    JmapMailRequest { account: 3, email, session, bearer: true, window: 50, list_folders: true, ..Default::default() }
}

fn run(stand_in: &StandIn, request: &JmapMailRequest) -> Vec<JmapMailResult> {
    let client = block_on(Connection::connect(stand_in.clone(), SESSION, Credentials::bearer(TOKEN).unwrap())).unwrap();
    let mut pieces = Vec::new();
    block_on(sync_mail(&client, request, &AtomicBool::new(false), &mut |piece| pieces.push(piece)));
    pieces
}

fn fetch(stand_in: &StandIn, ids: &[&str]) -> GraphFetchResult {
    let client = block_on(Connection::connect(stand_in.clone(), SESSION, Credentials::bearer(TOKEN).unwrap())).unwrap();
    let ids = ids.iter().map(|id| id.to_string()).collect();
    block_on(fetch_messages(&client, &JmapFetchRequest { account: 3, ids, ..Default::default() }, &AtomicBool::new(false)))
}

fn messages(pieces: &[JmapMailResult]) -> Vec<&GraphMessage> {
    pieces.iter().flat_map(|piece| &piece.pages).flat_map(|page| &page.messages).collect()
}

/// The properties of every `Email/get` the stand-in was asked, in order.
fn gets(stand_in: &StandIn) -> Vec<Vec<String>> {
    stand_in.asked().into_iter().filter(|asked| asked.method == "Email/get").map(|asked| asked.properties).collect()
}

/// A run, and a download after it, that take every step in which an `Email/get` is made: a change the
/// server says nothing of, a message whose copy it has already, the windows, the threads, the blob.
fn every_step(says: Option<Value>) -> (StandIn, Vec<JmapMailResult>) {
    let (stand_in, id) = world(says);
    let message = Message {
        id: 41,
        from: Address::new("Ada", ME),
        to: vec![Address::new("", "bo@example.org")],
        subject: "Lunch".into(),
        message_id: "lunch-1@example.org".into(),
        date: 1_791_993_600,
        body: Body { text: "Shall we?".into(), html: None },
        ..Default::default()
    };
    let send = SendUp { message: 41, mime: Some(Box::new(message)), ..Default::default() };
    // The first try's submission is turned away unread, so the server has the copy at the next.
    stand_in.with(|d| {
        (d.max_calls, d.no_duplicates, d.passes_over_unknown) = (1, true, true);
        d.refuse_next.extend([None, None, None, Some((503, None))]);
    });
    run(&stand_in, &JmapMailRequest { sends: vec![send.clone()], ..asks() });
    stand_in.with(|d| d.max_calls = 16);
    let change = JmapChange::Destroy { id: "E999".into() };
    let pieces = run(&stand_in, &JmapMailRequest { changes: vec![change], sends: vec![send], threads: vec![id.clone()], ..asks() });
    let fetched = fetch(&stand_in, &[&id]);
    assert_eq!(fetched.fetched.iter().map(|f| f.mime.clone()).collect::<Vec<_>>(), [stored("kept")]);
    (stand_in, pieces)
}

/// Every step came to what it is for, and the message to `outcome`.
fn all_done(pieces: &[JmapMailResult], outcome: &SendOutcome) {
    let last = pieces.last().unwrap();
    assert!(last.whole && last.errors.is_empty(), "{:?}", last.errors);
    let changes: Vec<&JmapOutcome> = pieces.iter().flat_map(|piece| &piece.changes).map(|done| &done.outcome).collect();
    assert_eq!(changes, [&JmapOutcome::Gone]);
    let sent: Vec<&SendOutcome> = pieces.iter().flat_map(|piece| &piece.sent).map(|done| &done.outcome).collect();
    assert_eq!(sent, [outcome]);
    assert!(last.threads.len() == 1 && !last.threads[0].thread.is_empty());
}

#[test]
fn every_email_get_asks_only_for_what_the_server_lists() {
    let (stand_in, pieces) = every_step(own_list());
    // (It says nothing of how it takes a message to send, so it is sent none: `sealed_tests`.)
    all_done(&pieces, &SendOutcome::Held { lost: false, why: CANT_TAKE.into() });
    assert!(pieces.iter().all(|piece| piece.encrypted_bodies == Some(true)));
    let gets = gets(&stand_in);
    let listed = |name: &String| ENCRYPTED_PROPERTIES.contains(&name.as_str());
    assert!(gets.iter().all(|properties| !properties.is_empty() && properties.iter().all(listed)), "{gets:?}");
    let kinds: BTreeSet<&Vec<String>> = gets.iter().collect();
    let lists: Vec<Vec<&str>> = kinds.into_iter().map(|properties| properties.iter().map(String::as_str).collect()).collect();
    assert_eq!(
        lists,
        [
            vec!["blobId", "size"],
            vec!["id"],
            vec!["id", "blobId", "keywords", "mailboxIds", "size", "receivedAt", "threadId", "messageId", "subject", "from", "to", "sentAt"],
            vec!["id", "keywords", "mailboxIds"],
            vec!["id", "threadId"],
        ]
    );
}

#[test]
fn a_server_without_the_capability_is_asked_what_it_always_was() {
    let (stand_in, pieces) = every_step(None);
    all_done(&pieces, &SendOutcome::Sent);
    assert!(pieces.iter().all(|piece| piece.encrypted_bodies == Some(false)));
    let gets = gets(&stand_in);
    let kinds: BTreeSet<&Vec<String>> = gets.iter().collect();
    let lists: Vec<Vec<&str>> = kinds.into_iter().map(|properties| properties.iter().map(String::as_str).collect()).collect();
    assert_eq!(
        lists,
        [
            vec!["blobId", "size"],
            vec!["id"],
            vec!["id", "blobId", "keywords", "mailboxIds", "size", "receivedAt", "hasAttachment", "preview", "headers", "threadId"],
            vec!["id", "blobId", "size", "mailboxIds"],
            vec!["id", "keywords", "mailboxIds"],
            vec!["id", "threadId"],
        ]
    );
}

#[test]
fn a_message_is_listed_by_the_fields_the_server_keeps_readable() {
    let listed = |says: Option<Value>| {
        let (stand_in, _) = world(says);
        let pieces = run(&stand_in, &asks());
        assert!(pieces.last().unwrap().whole, "{pieces:?}");
        messages(&pieces)[0].clone()
    };
    let (encrypted, plain) = (listed(own_list()), listed(None));
    assert_eq!((encrypted.subject.as_str(), encrypted.message_id.as_str()), ("kept", "kept@example.org"));
    assert_eq!((encrypted.from.name.as_str(), encrypted.from.email.as_str()), ("Zoe Park", "zoe@example.org"));
    assert_eq!(encrypted.to.iter().map(|a| a.email.as_str()).collect::<Vec<_>>(), [ME, "bo@example.org"]);
    assert_eq!((encrypted.sent, encrypted.received, encrypted.server.read), (plain.sent, plain.received, Some(true)));
    assert_eq!((&encrypted.server.thread, encrypted.server.size), (&plain.server.thread, plain.server.size));
    // Nothing is guessed of the rest: no preview, no word on attachments, and its Cc (a rule that reads the Cc can't
    // tell: `mailcraft_model::Message::sealed_listing`). Its To and its subject are whole.
    assert_eq!((encrypted.preview.as_str(), encrypted.has_attachments, encrypted.cc.len(), encrypted.cut), ("", None, 0, false));
    assert_eq!((plain.has_attachments, plain.cc.len(), plain.cut), (Some(false), 1, false));
}

/// `entry` as a server that lists these properties, besides those every client needs, has it read.
fn read(properties: &[&str], entry: &Value) -> GraphMessage {
    let needed = ["id", "blobId", "mailboxIds", "keywords", "size", "receivedAt"];
    let listed = [&needed[..], properties].concat();
    let (stand_in, _) = world(Some(json!({"emailProperties": listed})));
    let client = block_on(Connection::connect(stand_in, SESSION, Credentials::bearer(TOKEN).unwrap())).unwrap();
    message::whole("E1", "M1", entry, Marks::default(), client.client().session().encrypted_bodies())
}

#[test]
fn a_field_the_server_lists_goes_before_the_encrypted_messages_header() {
    let entry = json!({
        "headers": [
            {"name": "From", "value": " outer-from@example.org"}, {"name": "To", "value": " outer-to@example.org"},
            {"name": "Cc", "value": " outer-cc@example.org"}, {"name": "Subject", "value": " ..."}, {"name": "Message-ID", "value": " <outer@example.org>"}
        ],
        "subject": "Minutes", "from": [{"name": "Zoe", "email": "zoe@example.org"}], "to": [{"name": null, "email": ME}],
        "cc": [{"name": null, "email": "cy@example.org"}], "messageId": ["listed@example.org"]
    });
    let said = |m: &GraphMessage| {
        let email = |list: &[Address]| list.iter().map(|a| a.email.clone()).collect::<Vec<_>>().join(" ");
        [m.from.email.clone(), email(&m.to), email(&m.cc), m.subject.clone(), m.message_id.clone()]
    };
    let (listed, outer) = (
        ["zoe@example.org", ME, "cy@example.org", "Minutes", "listed@example.org"],
        ["outer-from@example.org", "outer-to@example.org", "outer-cc@example.org", "...", "outer@example.org"],
    );
    let m = read(&["headers", "subject", "from", "to", "cc", "messageId"], &entry);
    assert_eq!((said(&m), m.cut), (listed.map(String::from), false));
    assert_eq!(m.sealed_listing, SealedListing { from: Listed::Whole, to: Listed::Whole, cc: Listed::Whole, subject: Listed::Whole });
    // What it doesn't list is the header's, and isn't known by that.
    let m = read(&["headers"], &entry);
    assert_eq!((said(&m), m.cut, m.sealed_listing), (outer.map(String::from), true, SealedListing::default()));
    let m = read(&["headers", "from"], &entry);
    assert_eq!((m.from.email.as_str(), m.subject.as_str()), ("zoe@example.org", "..."));
    assert_eq!(m.sealed_listing, SealedListing { from: Listed::Whole, ..Default::default() });
}

#[test]
fn what_a_server_says_nothing_of_is_not_said_to_be_empty() {
    let listing = |entry: Value| {
        let l = read(&["subject", "from", "to", "cc"], &entry).sealed_listing;
        [l.from, l.to, l.cc, l.subject]
    };
    use Listed::{Nothing, Part, Whole};
    for nothing in [
        json!({}),
        json!({"subject": null, "from": null, "to": null, "cc": null}),
        json!({"subject": 7, "from": "a@example.org", "to": {}, "cc": true}),
    ] {
        assert_eq!(listing(nothing.clone()), [Nothing; 4], "{nothing}");
    }
    // Nobody is somebody's answer, but for who it is from.
    assert_eq!(listing(json!({"subject": "", "from": [], "to": [], "cc": []})), [Nothing, Whole, Whole, Whole]);
    // Somebody left out, without an address, or with one cut short. (Control characters are no address: nobody is left.)
    let (long, many) = (format!("{}@example.org", "a".repeat(400)), vec![json!({"email": "a@example.org"}); 501]);
    let (none, blank) = (json!([{"email": "\u{0}"}]), json!([{"name": "A", "email": " \u{1} "}]));
    for people in [json!([{"email": "a@example.org"}, 7]), json!([{"name": "A"}]), json!([{"email": long}]), Value::from(many), blank] {
        let entry = json!({"subject": "s".repeat(1_000), "from": people.clone(), "to": people.clone(), "cc": people});
        assert_eq!(listing(entry), [Part; 4]);
    }
    let entry = json!({"subject": "s".repeat(1_000), "from": none.clone(), "to": none.clone(), "cc": none});
    assert_eq!(listing(entry), [Nothing, Part, Part, Part]);
}

#[test]
fn a_hostile_capability_never_stops_a_run_nor_marks_mail_unread() {
    let mut many: Vec<String> = (0..50_000).map(|n| format!("p{n}")).collect();
    many.extend(ENCRYPTED_PROPERTIES.iter().map(|name| name.to_string()));
    let without = |gone: &str| json!({"emailProperties": ENCRYPTED_PROPERTIES.iter().filter(|name| **name != gone).collect::<Vec<_>>()});
    for says in [Value::Null, json!(7), json!([]), json!({}), json!({"emailProperties": "id"}), json!({"emailProperties": []})] {
        let (stand_in, _) = world(Some(says.clone()));
        let pieces = run(&stand_in, &asks());
        assert!(pieces.last().unwrap().whole, "{says}: {:?}", pieces.last());
        assert_eq!((messages(&pieces)[0].subject.as_str(), messages(&pieces)[0].server.read), ("kept", Some(true)), "{says}");
    }
    // A server that means a list that can't be worked with refuses the run's calls: that is said, and
    // nothing of its mail comes down wrong. (Without the id: it comes anyway, RFC 8620 §5.1.)
    for says in [json!({"emailProperties": many}), without("id"), without("blobId"), without("keywords"), without("mailboxIds")] {
        let (stand_in, _) = world(Some(says));
        let pieces = run(&stand_in, &asks());
        assert!(messages(&pieces).iter().all(|m| m.server.read == Some(true) && m.subject == "kept"));
    }
    // One that serves no thread is not asked for it.
    let (stand_in, id) = world(Some(without("threadId")));
    let pieces = run(&stand_in, &JmapMailRequest { threads: vec![id], ..asks() });
    assert!(pieces.last().unwrap().whole && pieces.last().unwrap().threads.is_empty());
    assert!(!gets(&stand_in).concat().contains(&"threadId".to_string()));
}

#[test]
fn a_search_of_the_text_is_refused_by_such_a_server_and_the_client_never_asks_for_one() {
    let (stand_in, _) = world(own_list());
    run(&stand_in, &asks());
    let queries = stand_in.asked().into_iter().filter(|asked| asked.method == "Email/query");
    assert!(queries.clone().count() > 0 && queries.clone().all(|asked| asked.mailbox.is_some()));
    let search = json!({"using": [crate::CAPABILITY_CORE, CAPABILITY_MAIL], "methodCalls": [["Email/query", {"accountId": "A1", "filter": {"body": "x"}}, "0"]]});
    let fields = [("Authorization", format!("Bearer {TOKEN}")), ("Content-Type", "application/json".to_string())];
    let fields: Vec<(&str, &str)> = fields.iter().map(|(name, value)| (*name, value.as_str())).collect();
    let answer = stand_in.answer("POST", "https://jmap.standin.example/jmap/api", &fields, search.to_string().as_bytes()).unwrap();
    assert!(String::from_utf8_lossy(answer.body()).contains("unsupportedFilter"));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    // Whatever such a server says of an email, it is held to sizes and nothing panics.
    #[test]
    fn any_email_of_such_a_server_is_read_without_a_panic(
        entry in any_json(), subject in any_json(), from in any_json(), to in any_json(), id in any_json(), sent in any_json(), text in ".{0,200}"
    ) {
        let (stand_in, _) = world(own_list());
        let client = block_on(Connection::connect(stand_in, SESSION, Credentials::bearer(TOKEN).unwrap())).unwrap();
        prop_assert!(client.client().session().has_capability(CAPABILITY_ENCRYPTED_BODIES));
        let server = client.client().session().encrypted_bodies();
        let email = json!({"subject": subject, "from": from, "to": to, "messageId": id, "sentAt": sent, "threadId": text, "receivedAt": text});
        for entry in [entry, email, json!({"subject": text, "from": [{"email": text, "name": text}], "messageId": [text], "sentAt": text})] {
            let m = message::whole("E1", "M1", &entry, Marks::default(), server);
            prop_assert!(m.subject.chars().count() <= 998 && !m.subject.contains(['\r', '\n']));
            prop_assert!(m.message_id.chars().count() <= 998 && !m.message_id.contains(char::is_whitespace));
            prop_assert!(m.to.len() <= 500);
        }
    }
}
