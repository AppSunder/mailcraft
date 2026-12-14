// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Sending through a server that stores every message encrypted (#1523): what goes up, in what order and how
//! often, what is never sent in the clear, and what a message comes to when the server refuses it or an answer
//! is cut off. Over the stand-in; the "encryption" of these tests is base64, every message is invented.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::AtomicBool;

use mailcraft_charset::base64::STANDARD;
use mailcraft_model::signing::SigningKey;
use mailcraft_model::sync::{SendDone, SendOutcome, SendUp};
use mailcraft_model::{Address, Body, Message, Original};
use serde_json::json;

use super::changes_tests::{ID, ME, calls_of, is_upload, last, sent_of, status_reply};
use super::sealed::{CANT_SEAL, CANT_TAKE, TOO_MANY_NAMED};
use super::send::{COPY_LOST, NOT_SIGNED, TOO_LARGE, written};
use super::*;
use crate::standin::{ENCRYPTED_PROPERTIES, SESSION, StandIn, TOKEN};
use crate::{CAPABILITY_CORE, CAPABILITY_ENCRYPTED_BODIES, CAPABILITY_SUBMISSION, Credentials, HttpRequest, HttpResponse, Method, block_on};

pub(super) const MARKER: &str = "xyzzy-marker";

/// What becomes of one request on its way.
#[derive(Clone)]
pub(super) enum Way {
    Through,
    /// It never reaches the server.
    Cut(TransportError),
    /// The server does what it asks, and the answer is lost.
    Lost,
    /// The server turns it away unread.
    Busy(u16, Option<u32>),
}

/// The stand-in over a wire that keeps every request, and cuts the ones `way` says (given the request's number
/// among the POSTs, from 0: the identities, the roles, the copy, the message, the import with the submission).
#[derive(Clone)]
pub(super) struct Wire {
    server: StandIn,
    sent: Rc<RefCell<Vec<HttpRequest>>>,
    way: Rc<dyn Fn(usize) -> Way>,
}

impl HttpExchange for Wire {
    async fn exchange(&self, req: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let post = self.posts().len();
        self.sent.borrow_mut().push(req.clone());
        match if req.method() == Method::Post { (self.way)(post) } else { Way::Through } {
            Way::Through => self.server.exchange(req).await,
            Way::Cut(error) => Err(error),
            Way::Lost => self.server.exchange(req).await.and(Err(TransportError::TimedOut)),
            Way::Busy(status, wait) => status_reply(status, wait),
        }
    }
}

impl Wire {
    pub(super) fn over(server: &StandIn, way: impl Fn(usize) -> Way + 'static) -> Wire {
        Wire { server: server.clone(), sent: Rc::default(), way: Rc::new(way) }
    }

    pub(super) fn server(&self) -> &StandIn {
        &self.server
    }

    pub(super) fn posts(&self) -> Vec<HttpRequest> {
        self.sent.borrow().iter().filter(|req| req.method() == Method::Post).cloned().collect()
    }

    pub(super) fn uploads(&self) -> Vec<Vec<u8>> {
        self.posts().iter().filter(|req| is_upload(req)).map(|req| req.body().to_vec()).collect()
    }

    pub(super) fn args_of(&self, method: &str) -> Vec<Value> {
        self.posts().iter().filter(|req| !is_upload(req)).flat_map(calls_of).filter(|(name, _)| name == method).map(|(_, args)| args).collect()
    }
}

pub(super) fn says() -> Value {
    json!({"emailProperties": ENCRYPTED_PROPERTIES, "emailImportArguments": ["header"], "emailSubmissionArguments": ["plaintextBlobId"]})
}

/// A stand-in that stores messages encrypted (as `says` has it), with an Inbox, a Sent and a Drafts.
pub(super) fn world(says: Value) -> StandIn {
    let stand_in = StandIn::new();
    stand_in.with(|d| {
        d.encrypted_bodies = Some(says);
        d.profile.one_mailbox = true;
        d.identity(ME);
        for (name, role) in [("Inbox", "inbox"), ("Sent", "sent"), ("Drafts", "drafts")] {
            d.mailbox(name, None, Some(role));
        }
    });
    stand_in
}

pub(super) fn message() -> Message {
    let person = |name: &str, email: &str| Address::new(name, email);
    Message {
        id: 41,
        from: person("Ada", ME),
        to: vec![person("Bob", "bob@example.org")],
        cc: vec![person("", "carol@example.org")],
        bcc: vec![person("", "erin@example.org")],
        subject: "Déjà vu".into(),
        message_id: "lunch-1@example.org".into(),
        in_reply_to: "first@example.org".into(),
        references: vec!["first@example.org".into()],
        date: 1_791_993_600,
        body: Body { text: format!("Shall we? {MARKER}"), html: None },
        ..Default::default()
    }
}

fn outbox(id: u64, message: Message) -> SendUp {
    SendUp { message: id, mime: Some(Box::new(Message { id, ..message })), ..Default::default() }
}

/// The stand-in for encryption of these tests.
pub(super) fn seal(email: &str, entity: &[u8]) -> Result<Vec<u8>, String> {
    assert_eq!(email, ME);
    let armoured = format!("-----BEGIN PGP MESSAGE-----\r\n\r\n{}\r\n-----END PGP MESSAGE-----\r\n", STANDARD.encode(entity));
    mailcraft_mime_model::multipart_encrypted(armoured.as_bytes()).map_err(|e| e.to_string())
}

/// What a copy made by [`seal`] opens to.
pub(super) fn opened(copy: &[u8]) -> Vec<u8> {
    let text = String::from_utf8(copy.to_vec()).unwrap();
    let inside = text.split("BEGIN PGP MESSAGE-----").nth(1).unwrap().split("-----END").next().unwrap();
    STANDARD.decode(inside.split_whitespace().collect::<String>()).unwrap()
}

pub(super) fn run(wire: &Wire, seal: Option<&Seal<'_>>, sends: Vec<SendUp>) -> Vec<JmapMailResult> {
    run_of(wire, seal, JmapMailRequest { sends, ..Default::default() })
}

/// A run of what `asked` has to go up.
pub(super) fn run_of(wire: &Wire, seal: Option<&Seal<'_>>, asked: JmapMailRequest) -> Vec<JmapMailResult> {
    run_until(wire, seal, asked, &AtomicBool::new(false))
}

/// [`run_of`], until `cancel` is set.
fn run_until(wire: &Wire, seal: Option<&Seal<'_>>, asked: JmapMailRequest, cancel: &AtomicBool) -> Vec<JmapMailResult> {
    let connection = block_on(Connection::connect(wire.clone(), SESSION, Credentials::bearer(TOKEN).unwrap())).unwrap();
    let request = JmapMailRequest { account: ID, email: ME.into(), session: SESSION.into(), bearer: true, window: 50, list_folders: true, ..asked };
    let mut pieces = Vec::new();
    block_on(sync_mail_sealing(&connection, &request, seal, cancel, &mut |piece| pieces.push(piece)));
    pieces
}

/// One run that sends `message`, over a wire that cuts nothing.
fn send(stand_in: &StandIn, message: Message) -> (Wire, Vec<SendDone>) {
    let wire = Wire::over(stand_in, |_| Way::Through);
    let pieces = run(&wire, Some(&seal), vec![outbox(41, message)]);
    (wire, sent_of(&pieces))
}

fn why_of(sent: &[SendDone]) -> &str {
    match sent {
        [SendDone { outcome: SendOutcome::Held { lost: false, why }, .. }] => why,
        other => panic!("not held: {other:?}"),
    }
}

#[test]
fn the_copy_goes_up_encrypted_and_is_imported_and_the_message_goes_up_by_itself_and_is_submitted() {
    let stand_in = world(says());
    let (wire, sent) = send(&stand_in, message());
    assert!(matches!(&sent[..], [SendDone { message: 41, outcome: SendOutcome::Sent, .. }]), "{sent:?}");
    let uploads = wire.uploads();
    let plain = written(&message());
    assert_eq!(uploads.len(), 2);
    assert_eq!((opened(&uploads[0]), &uploads[1]), (plain.clone(), &plain));

    // One request: the copy imported with what the server lists of it, and the message submitted beside it.
    let posts = wire.posts();
    let request: Value = serde_json::from_slice(posts[4].body()).unwrap();
    assert_eq!(request["using"], json!([CAPABILITY_CORE, CAPABILITY_MAIL, CAPABILITY_SUBMISSION, CAPABILITY_ENCRYPTED_BODIES]));
    let import = &wire.args_of("Email/import")[0]["emails"]["m"];
    assert_eq!(import["keywords"], json!({"$seen": true, "$draft": true}));
    assert_eq!(
        import["header"],
        json!({
            "subject": "Déjà vu",
            "from": [{"name": "Ada", "email": ME}],
            "to": [{"name": "Bob", "email": "bob@example.org"}],
            "sentAt": "2026-10-14T16:00:00Z",
            "messageId": ["lunch-1@example.org"],
            "references": ["first@example.org"],
        })
    );
    let submission = &wire.args_of("EmailSubmission/set")[0];
    let create = &submission["create"]["s"];
    assert_eq!(create["emailId"], json!("#m"));
    assert!(create["plaintextBlobId"].is_string() && create["plaintextBlobId"] != import["blobId"]);
    assert_eq!(submission["onSuccessUpdateEmail"], json!({"#s": {"keywords/$draft": null}}));

    // What was submitted is the message, to everybody; what lies in Sent is the copy, a draft no more.
    stand_in.with(|d| {
        assert_eq!(d.submitted.len(), 1);
        assert_eq!(d.submitted[0].raw, plain);
        assert_eq!(d.submitted[0].rcpt_to, ["bob@example.org", "carol@example.org", "erin@example.org"]);
        assert_eq!(d.emails.len(), 1);
        assert_eq!(d.emails[0].mailboxes.iter().map(String::as_str).collect::<Vec<_>>(), [d.mailbox_named("Sent").unwrap()]);
        assert_eq!(d.emails[0].keywords.iter().collect::<Vec<_>>(), ["$seen"]);
        assert!(d.uploads.is_empty(), "both uploads are used up");
    });
    // And the copy is listed by what the server was told.
    let pieces = run(&wire, Some(&seal), Vec::new());
    let listed: Vec<&GraphMessage> = pieces.iter().flat_map(|piece| &piece.pages).flat_map(|page| &page.messages).collect();
    assert_eq!(listed.iter().map(|m| (m.subject.as_str(), m.to.len())).collect::<Vec<_>>(), [("Déjà vu", 1)]);
}

#[test]
fn the_words_of_a_message_are_in_the_one_upload_that_is_sent_and_nowhere_else() {
    let stand_in = world(says());
    let (wire, sent) = send(&stand_in, message());
    assert!(matches!(&sent[..], [SendDone { outcome: SendOutcome::Sent, .. }]));
    let has = |body: &[u8], what: &str| String::from_utf8_lossy(body).to_ascii_lowercase().contains(what);
    let posts = wire.posts();
    let with: Vec<usize> = posts.iter().enumerate().filter(|(_, req)| has(req.body(), MARKER)).map(|(n, _)| n).collect();
    assert_eq!(with, [3], "the second upload alone");
    let blob = wire.args_of("EmailSubmission/set")[0]["create"]["s"]["plaintextBlobId"].clone();
    assert!(wire.args_of("Email/import").iter().all(|args| args["emails"]["m"]["blobId"] != blob), "never imported");
    // Who is in Bcc is in the envelope alone: not in the message, not in the copy, shut or open, nor in what is
    // said of it. Who is in Cc is inside the copy, and not said outside it.
    let (copy, open) = (posts[2].body().to_vec(), opened(posts[2].body()));
    let header = wire.args_of("Email/import")[0].to_string().into_bytes();
    for body in [&copy, &open, &posts[3].body().to_vec(), &header] {
        assert!(!has(body, "erin") && !has(body, "bcc"));
    }
    assert!(has(&open, "carol") && !has(&copy, "carol") && !has(&header, "carol"));
    assert!(!has(&copy, "vu") || !has(&copy, "subject: d"), "the subject isn't outside");
    assert!(has(&copy, "subject: ..."));
}

#[test]
fn a_message_whose_copy_cant_be_encrypted_is_held_and_nothing_of_it_goes_up() {
    let no_key = |_: &str, _: &[u8]| -> Result<Vec<u8>, String> { Err("no key of yours was found".into()) };
    let clear = |_: &str, entity: &[u8]| -> Result<Vec<u8>, String> { Ok(entity.to_vec()) };
    let nothing = |_: &str, _: &[u8]| -> Result<Vec<u8>, String> { Ok(Vec::new()) };
    let cases: [(Option<&Seal<'_>>, &str); 4] = [
        (None, CANT_SEAL),
        (Some(&no_key), "no key of yours was found"),
        (Some(&clear), "couldn't be encrypted"),
        (Some(&nothing), "couldn't be encrypted"),
    ];
    for (seal, why) in cases {
        let stand_in = world(says());
        let wire = Wire::over(&stand_in, |_| Way::Through);
        let sent = sent_of(&run(&wire, seal, vec![outbox(41, message())]));
        assert!(why_of(&sent).contains(why), "{sent:?}");
        assert!(wire.uploads().is_empty() && wire.args_of("Email/import").is_empty() && wire.args_of("EmailSubmission/set").is_empty(), "{why}");
        assert!(!wire.posts().iter().any(|req| String::from_utf8_lossy(req.body()).contains(MARKER)), "{why}");
    }
}

#[test]
fn a_server_that_doesnt_say_it_takes_both_arguments_is_sent_nothing() {
    for says in [
        json!({"emailProperties": ENCRYPTED_PROPERTIES}),
        json!({"emailImportArguments": ["header"]}),
        json!({"emailSubmissionArguments": ["plaintextBlobId"]}),
        json!({"emailImportArguments": "header", "emailSubmissionArguments": {"plaintextBlobId": true}}),
        json!({"emailImportArguments": ["plaintextBlobId"], "emailSubmissionArguments": ["header"]}),
        Value::Null,
    ] {
        let stand_in = world(says.clone());
        let (wire, sent) = send(&stand_in, message());
        assert_eq!(why_of(&sent), CANT_TAKE, "{says}");
        assert!(wire.uploads().is_empty() && wire.args_of("Email/import").is_empty(), "{says}");
    }
}

#[test]
fn a_server_without_the_capability_is_asked_the_same_whether_the_host_can_encrypt_or_not() {
    let asked = |seal: Option<&Seal<'_>>| {
        let stand_in = world(says());
        stand_in.with(|d| d.encrypted_bodies = None);
        let wire = Wire::over(&stand_in, |_| Way::Through);
        assert!(matches!(&sent_of(&run(&wire, seal, vec![outbox(41, message())]))[..], [SendDone { outcome: SendOutcome::Sent, .. }]));
        let posts: Vec<(String, Vec<u8>)> = wire.posts().iter().map(|req| (req.url().to_string(), req.body().to_vec())).collect();
        posts
    };
    let never = |_: &str, _: &[u8]| -> Result<Vec<u8>, String> { panic!("nothing is encrypted for such a server") };
    let with = asked(Some(&never));
    assert_eq!(with, asked(None));
    assert!(!with.iter().any(|(_, body)| String::from_utf8_lossy(body).contains("encrypted-bodies")));
}

#[test]
fn what_the_server_refuses_is_held_with_why_and_the_copy_goes_again() {
    let leaky = format!("the limit of 50 a day is reached, says zoe@example.org of {ME} with {TOKEN}");
    let hidden = |why: &str| ["zoe", ME, TOKEN].iter().all(|word| !why.contains(word));
    for (kind, why) in [
        ("invalidEmail", "the server would not take the message: the server says the message is not one it can take"),
        ("overQuota", "the server would not take the message: the account is over its quota on the server"),
        ("somethingElse", "the server would not take the message: the limit of 50 a day is reached"),
    ] {
        let stand_in = world(says());
        stand_in.with(|d| d.refuse_import = Some((kind.into(), leaky.clone())));
        let (wire, sent) = send(&stand_in, message());
        assert!(why_of(&sent).starts_with(why) && hidden(why_of(&sent)), "{kind}: {sent:?}");
        assert_eq!((wire.uploads().len(), stand_in.with(|d| (d.emails.len(), d.submitted.len()))), (2, (0, 0)), "{kind}");
    }
    for (kind, why) in [
        ("forbiddenFrom", "the server does not let this account send with that From address"),
        ("tooManyRecipients", "the message has more recipients than the server takes"),
        ("forbiddenToSend", "the server does not let this account send mail now: the limit of 50 a day is reached"),
    ] {
        let stand_in = world(says());
        stand_in.with(|d| d.refuse_submission = Some((kind.into(), leaky.clone())));
        let (_, sent) = send(&stand_in, message());
        assert!(why_of(&sent).starts_with(why) && hidden(why_of(&sent)), "{kind}: {sent:?}");
        assert_eq!(stand_in.with(|d| (d.emails.len(), d.submitted.len())), (0, 0), "{kind}");
    }
    // How many it takes, when it says.
    let stand_in = world(says());
    stand_in.with(|d| d.max_recipients = 2);
    assert_eq!(why_of(&send(&stand_in, message()).1), "the message has more recipients than the server takes (2 at the most)");
    // Too large, the copy (a third larger than the message) or the message: told before anything goes up.
    for most in [written(&message()).len() + 10, 10] {
        let stand_in = world(says());
        stand_in.with(|d| d.max_upload = most);
        let (wire, sent) = send(&stand_in, message());
        assert_eq!((why_of(&sent), wire.uploads().len()), (TOO_LARGE, 0));
    }
}

#[test]
fn a_busy_server_is_left_alone_as_long_as_it_asks_and_the_message_waits() {
    for step in [2, 3, 4] {
        for (status, wait, seconds) in [(429, Some(600), 600), (503, Some(7), 7), (503, None, 30)] {
            let stand_in = world(says());
            let wire = Wire::over(&stand_in, move |n| if n == step { Way::Busy(status, wait) } else { Way::Through });
            let pieces = run(&wire, Some(&seal), vec![outbox(41, message()), outbox(42, message())]);
            assert!(sent_of(&pieces).is_empty(), "{step} {status}");
            assert_eq!((last(&pieces).busy_for, wire.posts().len()), (Some(seconds), step + 1), "{step} {status}");
            assert_eq!(stand_in.with(|d| (d.emails.len(), d.submitted.len())), (0, 0), "{step} {status}");
            // The next run sends it, once, with one copy.
            let (_, sent) = send(&stand_in, message());
            assert!(matches!(&sent[..], [SendDone { outcome: SendOutcome::Sent, .. }]), "{step} {status}: {sent:?}");
            assert_eq!(stand_in.with(|d| (d.emails.len(), d.submitted.len())), (1, 1), "{step} {status}");
        }
    }
}

#[test]
fn a_cut_at_any_step_neither_loses_the_message_nor_sends_it_twice() {
    for step in [2, 3, 4] {
        for way in [Way::Cut(TransportError::Unreachable), Way::Cut(TransportError::TimedOut), Way::Lost] {
            let stand_in = world(says());
            let (never_left, cut) = (matches!(way, Way::Cut(TransportError::Unreachable)), way.clone());
            let wire = Wire::over(&stand_in, move |n| if n == step { cut.clone() } else { Way::Through });
            let sent = sent_of(&run(&wire, Some(&seal), vec![outbox(41, message()), outbox(42, message())]));
            let arrived = stand_in.with(|d| d.submitted.len());
            if step < 4 || never_left {
                // Nothing can have gone: both wait, and the server has no copy.
                assert!(sent.is_empty(), "{step}: {sent:?}");
                assert_eq!((arrived, stand_in.with(|d| d.emails.len())), (0, 0), "{step}");
                let (_, sent) = send(&stand_in, message());
                assert!(matches!(&sent[..], [SendDone { outcome: SendOutcome::Sent, .. }]), "{step}: {sent:?}");
                assert_eq!(stand_in.with(|d| (d.submitted.len(), d.emails.len())), (1, 1), "{step}");
            } else {
                // It may have gone: held, said so, and neither it nor the next one is asked again.
                assert!(matches!(&sent[..], [SendDone { message: 41, outcome: SendOutcome::Held { lost: true, .. }, .. }]), "{sent:?}");
                assert_eq!((wire.args_of("EmailSubmission/set").len(), wire.uploads().len()), (1, 2));
            }
        }
    }
}

#[test]
fn an_upload_the_server_lost_is_made_once_more_when_nothing_was_sent() {
    // Gone at the import (the first use of the two), or at the submission.
    let stand_in = world(says());
    stand_in.with(|d| d.lose_uploads = 1);
    let (wire, sent) = send(&stand_in, message());
    assert!(matches!(&sent[..], [SendDone { outcome: SendOutcome::Sent, .. }]), "{sent:?}");
    assert_eq!((wire.uploads().len(), stand_in.with(|d| (d.submitted.len(), d.emails.len()))), (4, (1, 1)));
    // Gone again: held, and no third time.
    let stand_in = world(says());
    stand_in.with(|d| d.lose_uploads = 100);
    let (wire, sent) = send(&stand_in, message());
    assert!(why_of(&sent).ends_with("the server lost what was uploaded before it could use it"), "{sent:?}");
    assert_eq!((wire.uploads().len(), stand_in.with(|d| (d.submitted.len(), d.emails.len()))), (4, (0, 0)));
    // The message alone gone, after the copy was imported: the copy goes, and both go up again.
    let stand_in = world(says());
    stand_in.with(|d| d.refuse_submission = Some(("blobNotFound".into(), String::new())));
    let (wire, sent) = send(&stand_in, message());
    assert!(why_of(&sent).ends_with("the server lost what was uploaded before it could use it"), "{sent:?}");
    assert_eq!((wire.uploads().len(), stand_in.with(|d| (d.submitted.len(), d.emails.len()))), (4, (0, 0)));
}

#[test]
fn a_server_that_takes_one_call_to_a_request_is_sent_to_in_two_and_a_lost_import_is_not_made_again() {
    let one_call = || {
        let stand_in = world(says());
        stand_in.with(|d| d.max_calls = 1);
        stand_in
    };
    let stand_in = one_call();
    let (wire, sent) = send(&stand_in, message());
    assert!(matches!(&sent[..], [SendDone { outcome: SendOutcome::Sent, .. }]), "{sent:?}");
    assert!(wire.args_of("EmailSubmission/set")[0]["create"]["s"]["plaintextBlobId"].is_string());
    assert_eq!(stand_in.with(|d| (d.submitted.len(), d.emails.len(), d.submitted[0].raw.clone())), (1, 1, written(&message())));
    // The answer to the import lost: no later try could tell the copy it made, so there is none by itself.
    let stand_in = one_call();
    let wire = Wire::over(&stand_in, |n| if n == 4 { Way::Lost } else { Way::Through });
    let sent = sent_of(&run(&wire, Some(&seal), vec![outbox(41, message())]));
    assert_eq!(why_of(&sent), COPY_LOST);
    assert_eq!(stand_in.with(|d| d.submitted.len()), 0);
    // One that never left waits, as anywhere else.
    let stand_in = one_call();
    let wire = Wire::over(&stand_in, |n| if n == 4 { Way::Cut(TransportError::Unreachable) } else { Way::Through });
    assert!(sent_of(&run(&wire, Some(&seal), vec![outbox(41, message())])).is_empty());
}

#[test]
fn a_message_to_be_signed_goes_as_the_signed_one_or_not_at_all() {
    let key = SigningKey::new(mailcraft_model::digital_signature::SignatureFormat::OpenPgp, &"A".repeat(40), "").unwrap();
    let unsigned = Message { sign_with: Some(key), ..message() };
    let stand_in = world(says());
    let (wire, sent) = send(&stand_in, unsigned.clone());
    assert_eq!((why_of(&sent), wire.uploads().len()), (NOT_SIGNED, 0));
    let wanted = Message { encrypt: Some(true), ..message() };
    let (wire, sent) = send(&stand_in, wanted);
    assert_eq!((why_of(&sent), wire.uploads().len()), (mailcraft_mime_model::NOT_ENCRYPTED, 0));

    let body = "MIME-Version: 1.0\r\nContent-Type: multipart/signed; protocol=\"application/pgp-signature\"; micalg=pgp-sha256; boundary=\"b\"\r\n\r\n\
                --b\r\nContent-Type: text/plain\r\n\r\nShall we?\r\n--b\r\nContent-Type: application/pgp-signature\r\n\r\n\
                -----BEGIN PGP SIGNATURE-----\r\n\r\nAAAA\r\n-----END PGP SIGNATURE-----\r\n--b--\r\n";
    let signed = Message { original: Original::new(body.as_bytes().to_vec()), ..unsigned };
    let (wire, sent) = send(&stand_in, signed.clone());
    assert!(matches!(&sent[..], [SendDone { outcome: SendOutcome::Sent, .. }]), "{sent:?}");
    let raw = stand_in.with(|d| d.submitted[0].raw.clone());
    assert!(String::from_utf8_lossy(&raw).contains("BEGIN PGP SIGNATURE"));
    assert_eq!((raw.clone(), opened(&wire.uploads()[0])), (written(&signed), raw));
}

#[test]
fn a_server_that_no_longer_says_it_stores_messages_encrypted_is_sent_nothing() {
    let stand_in = world(says());
    stand_in.with(|d| d.encrypted_bodies = None);
    let wire = Wire::over(&stand_in, |_| Way::Through);
    let asked = |sends| JmapMailRequest { encrypted: true, sends, ..Default::default() };
    let pieces = run_of(&wire, Some(&seal), asked(vec![outbox(41, message()), outbox(42, message())]));
    assert!(sent_of(&pieces).is_empty() && wire.uploads().is_empty() && wire.args_of("Email/import").is_empty());
    // It says what the server says, and the engine holds them until the owner agrees.
    assert!(last(&pieces).whole && pieces.iter().all(|piece| piece.encrypted_bodies == Some(false)), "{:?}", last(&pieces).errors);
}

#[test]
fn with_one_call_a_request_a_submission_turned_away_leaves_no_copy_in_sent() {
    for (status, wait, seconds) in [(429, Some(600), 600), (503, None, 30)] {
        let stand_in = world(says());
        stand_in.with(|d| d.max_calls = 1);
        // (0 the identities, 1 the roles, 2 the copy, 3 the message, 4 the import, 5 the submission.)
        let wire = Wire::over(&stand_in, move |n| if n == 5 { Way::Busy(status, wait) } else { Way::Through });
        let pieces = run(&wire, Some(&seal), vec![outbox(41, message())]);
        assert!(sent_of(&pieces).is_empty() && last(&pieces).busy_for == Some(seconds));
        assert_eq!(stand_in.with(|d| (d.emails.len(), d.submitted.len())), (0, 0), "{status}");
        let (_, sent) = send(&stand_in, message());
        assert!(matches!(&sent[..], [SendDone { outcome: SendOutcome::Sent, .. }]), "{sent:?}");
        assert_eq!(stand_in.with(|d| (d.emails.len(), d.submitted.len())), (1, 1), "{status}");
    }
    // Turned away at the tidying too: the wait asked for first stands.
    let stand_in = world(says());
    stand_in.with(|d| d.max_calls = 1);
    let wire = Wire::over(&stand_in, |n| if n >= 5 { Way::Busy(429, (n == 5).then_some(600)) } else { Way::Through });
    assert_eq!(last(&run(&wire, Some(&seal), vec![outbox(41, message())])).busy_for, Some(600));
}

#[test]
fn a_run_stopped_between_the_two_uploads_imports_and_sends_nothing() {
    let stand_in = world(says());
    let cancel = std::sync::Arc::new(AtomicBool::new(false));
    let stop = cancel.clone();
    let wire = Wire::over(&stand_in, move |n| {
        stop.store(n >= 2, Ordering::Relaxed);
        Way::Through
    });
    let asked = JmapMailRequest { sends: vec![outbox(41, message())], ..Default::default() };
    let pieces = run_until(&wire, Some(&seal), asked, &cancel);
    assert!(last(&pieces).stopped && sent_of(&pieces).is_empty());
    assert_eq!((wire.uploads().len(), wire.posts().len(), stand_in.with(|d| (d.emails.len(), d.submitted.len()))), (1, 3, (0, 0)));
    let (_, sent) = send(&stand_in, message());
    assert!(matches!(&sent[..], [SendDone { outcome: SendOutcome::Sent, .. }]), "{sent:?}");
}

#[test]
fn a_message_the_server_could_be_told_only_some_recipients_of_is_held() {
    let stand_in = world(says());
    let mut to = vec![Address::new("", "a@example.org"); 2_000];
    to.push(Address::new("", "b@example.org"));
    // (Two addresses, so that it could be sent.)
    let (wire, sent) = send(&stand_in, Message { to, ..message() });
    assert!(why_of(&sent).contains(TOO_MANY_NAMED), "{sent:?}");
    assert!(wire.uploads().is_empty() && wire.args_of("EmailSubmission/set").is_empty());
}
