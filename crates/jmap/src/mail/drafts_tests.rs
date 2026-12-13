// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Drafts saved on a server that stores every message encrypted (#1523), over the stand-in: what goes up, and
//! what is said when it doesn't. (How the engine takes the answers in: its `jmap_drafts_tests`.)

use mailcraft_model::Message;
use mailcraft_model::sync::{JmapDraftDone, JmapDraftUp, JmapMailRequest, JmapMailResult};
use serde_json::{Value, json};

use super::Seal;
use super::changes_tests::last;
use super::drafts::DRAFT_LOST;
use super::sealed_tests::{MARKER, Way, Wire, message, opened, run_of, says, seal, world};
use crate::TransportError;
use crate::standin::StandIn;

fn saved(wire: &Wire, seal: Option<&Seal<'_>>) -> (Vec<JmapMailResult>, Vec<JmapDraftDone>) {
    let mailbox = wire_drafts(wire);
    let mime = Box::new(Message { draft: true, ..message() });
    let drafts = vec![JmapDraftUp { message: 41, saves: 3, mailbox, mime }];
    let pieces = run_of(wire, seal, JmapMailRequest { drafts, ..Default::default() });
    let done = pieces.iter().flat_map(|piece| piece.drafts.clone()).collect();
    (pieces, done)
}

fn wire_drafts(wire: &Wire) -> String {
    wire.server().with(|d| d.mailbox_named("Drafts").unwrap().to_string())
}

fn through(stand_in: &StandIn) -> Wire {
    Wire::over(stand_in, |_| Way::Through)
}

#[test]
fn a_draft_is_saved_encrypted_and_its_words_never_go_up() {
    let stand_in = world(says());
    let wire = through(&stand_in);
    let (pieces, done) = saved(&wire, Some(&seal));
    assert!(last(&pieces).whole, "{:?}", last(&pieces).errors);
    let [JmapDraftDone { message: 41, saves: 3, mailbox, id, why }] = &done[..] else { panic!("{done:?}") };
    assert!(why.is_empty() && *mailbox == wire_drafts(&wire));
    stand_in.with(|d| {
        assert_eq!((d.emails.len(), d.submitted.len(), d.emails[0].id == *id), (1, 0, true));
        assert_eq!(d.emails[0].mailboxes.iter().collect::<Vec<_>>(), [mailbox]);
        assert_eq!(d.emails[0].keywords.iter().collect::<Vec<_>>(), ["$draft", "$seen"]);
    });
    // Nothing that went up has the words, nor who is in Bcc; opened, the draft has both.
    for req in wire.posts() {
        let body = String::from_utf8_lossy(req.body()).to_ascii_lowercase();
        assert!(!body.contains(MARKER) && !body.contains("erin") && !body.contains("carol"));
    }
    let inside = String::from_utf8(opened(&wire.uploads()[0])).unwrap();
    assert!(wire.uploads().len() == 1 && inside.contains(MARKER) && inside.contains("erin@example.org"));
    assert_eq!(wire.args_of("Email/import")[0]["emails"]["m"]["header"]["subject"], json!("D\u{e9}j\u{e0} vu"));
    assert!(wire.args_of("Email/set").is_empty(), "nothing is deleted here");
}

#[test]
fn a_draft_that_cant_be_encrypted_stays_here_and_says_why() {
    let no_key = |_: &str, _: &[u8]| -> Result<Vec<u8>, String> { Err("no key of yours was found".into()) };
    let stand_in = world(says());
    let wire = through(&stand_in);
    let (_, done) = saved(&wire, Some(&no_key));
    assert!(done.len() == 1 && done[0].id.is_empty() && done[0].why.ends_with("no key of yours was found"), "{done:?}");
    assert!(wire.uploads().is_empty() && wire.args_of("Email/import").is_empty());
    // A host that encrypts nothing, a server that doesn't say it takes one, a server of another kind: as ever.
    let never = |_: &str, _: &[u8]| -> Result<Vec<u8>, String> { panic!("nothing is encrypted") };
    for (says, seal) in [(Some(says()), None), (Some(Value::Null), Some(&never as &Seal<'_>)), (None, Some(&never as &Seal<'_>))] {
        let stand_in = world(Value::Null);
        stand_in.with(|d| d.encrypted_bodies = says);
        let wire = through(&stand_in);
        let (pieces, done) = saved(&wire, seal);
        assert!(done.is_empty() && wire.uploads().is_empty() && last(&pieces).whole);
    }
}

#[test]
fn a_draft_the_server_refuses_says_why_and_one_it_may_have_is_said_to_be_lost() {
    for (kind, why) in
        [("overQuota", "the account is over its quota on the server"), ("invalidEmail", "the server says the message is not one it can take")]
    {
        let stand_in = world(says());
        stand_in.with(|d| d.refuse_import = Some((kind.into(), "says zoe@example.org".into())));
        let (_, done) = saved(&through(&stand_in), Some(&seal));
        assert_eq!((done[0].id.as_str(), done[0].why.as_str()), ("", why));
    }
    // An upload gone before its use: nothing is said, and the next run brings it up.
    let stand_in = world(says());
    stand_in.with(|d| d.lose_uploads = 1);
    assert!(saved(&through(&stand_in), Some(&seal)).1.is_empty());
    assert_eq!(saved(&through(&stand_in), Some(&seal)).1.len(), 1);

    // Cut at the upload (0) and at the import (1): waiting, unless the server may have it.
    for step in [0, 1] {
        for way in [Way::Cut(TransportError::Unreachable), Way::Cut(TransportError::TimedOut), Way::Lost, Way::Busy(503, Some(9))] {
            let stand_in = world(says());
            let waits = step == 0 || matches!(way, Way::Cut(TransportError::Unreachable) | Way::Busy(..));
            let busy = matches!(way, Way::Busy(..));
            let wire = Wire::over(&stand_in, move |n| if n == step { way.clone() } else { Way::Through });
            let (pieces, done) = saved(&wire, Some(&seal));
            assert_eq!(last(&pieces).busy_for, busy.then_some(9));
            if waits {
                assert!(done.is_empty() && stand_in.with(|d| d.emails.is_empty()), "{step}");
            } else {
                assert_eq!((done[0].id.as_str(), done[0].why.as_str()), ("", DRAFT_LOST));
            }
        }
    }
}
