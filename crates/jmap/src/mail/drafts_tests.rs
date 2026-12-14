// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Drafts saved on a server that stores every message encrypted (#1523), over the stand-in: what goes up, and
//! what is said when it doesn't. (How the engine takes the answers in: its `jmap_drafts_tests`.)

use mailcraft_model::Message;
use mailcraft_model::sync::{JmapChange, JmapChangeDone, JmapDraftDone, JmapDraftUp, JmapMailRequest, JmapMailResult, JmapOutcome};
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
    let [JmapDraftDone { message: 41, saves: 3, mailbox, id, why, unsealed: false, again: false }] = &done[..] else { panic!("{done:?}") };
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
    assert!(done[0].unsealed, "worth another try once there is a key");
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
    // An upload gone before its use is made once more; gone again, it is said, and no third time.
    for (lost, stored, uploads) in [(1, true, 2), (100, false, 2)] {
        let stand_in = world(says());
        stand_in.with(|d| d.lose_uploads = lost);
        let wire = through(&stand_in);
        let (_, done) = saved(&wire, Some(&seal));
        assert_eq!((done.len(), done[0].id.is_empty(), wire.uploads().len(), done[0].unsealed), (1, !stored, uploads, false));
        assert_eq!(done[0].why.is_empty(), stored);
    }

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

/// What a run that takes the deletion of the draft `id` up answers.
fn deleted(wire: &Wire, id: &str) -> (Vec<JmapMailResult>, Vec<JmapChangeDone>) {
    let changes = vec![JmapChange::DestroyDraft { id: id.into(), mailbox: wire_drafts(wire) }];
    let pieces = run_of(wire, Some(&seal), JmapMailRequest { changes, ..Default::default() });
    let done = pieces.iter().flat_map(|piece| piece.changes.clone()).collect();
    (pieces, done)
}

#[test]
fn an_older_copy_is_destroyed_only_while_it_is_a_draft_that_lies_in_drafts_alone() {
    let stored = || {
        let stand_in = world(says());
        let id = saved(&through(&stand_in), Some(&seal)).1[0].id.clone();
        (stand_in, id)
    };
    let (stand_in, id) = stored();
    let (pieces, done) = deleted(&through(&stand_in), &id);
    assert!(last(&pieces).whole && matches!(&done[..], [JmapChangeDone { outcome: JmapOutcome::Done { .. }, .. }]), "{done:?}");
    assert!(stand_in.with(|d| d.emails.is_empty()));
    // Gone already: that is all there is to it.
    assert_eq!(deleted(&through(&stand_in), &id).1[0].outcome, JmapOutcome::Gone);

    // Another program sent it, moved it, or filed it elsewhere too: it is left, and no longer asked for.
    for (undrafted, moved) in [(true, true), (true, false), (false, true)] {
        let (stand_in, id) = stored();
        stand_in.with(|d| {
            let sent = d.mailbox_named("Sent").unwrap().to_string();
            let email = d.emails.iter_mut().find(|email| email.id == id).unwrap();
            if undrafted {
                email.keywords.remove("$draft");
            }
            if moved {
                email.mailboxes = [sent].into();
            }
        });
        let wire = through(&stand_in);
        let (pieces, done) = deleted(&wire, &id);
        assert!(last(&pieces).whole && done.len() == 1 && done[0].outcome == JmapOutcome::Gone, "{done:?}");
        assert!(stand_in.with(|d| d.emails.len()) == 1 && wire.args_of("Email/set").is_empty());
    }

    // Sent between the look and the deletion: the server's state is another, and nothing is destroyed.
    let (stand_in, id) = stored();
    let (other, sent) = (stand_in.clone(), id.clone());
    let wire = Wire::over(&stand_in, move |n| {
        if n == 1 {
            other.with(|d| {
                let drafts = d.mailbox_named("Drafts").unwrap().to_string();
                let inbox = d.mailbox_named("Inbox").unwrap().to_string();
                d.emails.iter_mut().find(|email| email.id == sent).unwrap().keywords.remove("$draft");
                d.profile.one_mailbox = false;
                assert!(d.add_to_mailbox(&sent, &inbox) && drafts != inbox);
            });
        }
        Way::Through
    });
    let (pieces, done) = deleted(&wire, &id);
    assert!(done.is_empty() && last(&pieces).whole && stand_in.with(|d| d.emails.len()) == 1, "{done:?}");
    // The next run looks again, and finds it sent.
    assert_eq!(deleted(&through(&stand_in), &id).1[0].outcome, JmapOutcome::Gone);
}

#[test]
fn a_draft_the_owner_deleted_goes_wherever_it_lies_but_in_sent_as_long_as_it_is_one() {
    for (undrafted, beside, left) in [(false, "Inbox", 0), (true, "Inbox", 1), (false, "Sent", 1)] {
        let stand_in = world(says());
        let id = saved(&through(&stand_in), Some(&seal)).1[0].id.clone();
        stand_in.with(|d| {
            let beside = d.mailbox_named(beside).unwrap().to_string();
            d.profile.one_mailbox = false;
            assert!(d.add_to_mailbox(&id, &beside));
            if undrafted {
                d.emails[0].keywords.remove("$draft");
            }
        });
        let wire = through(&stand_in);
        let changes = vec![JmapChange::DestroyDraft { id, mailbox: String::new() }];
        let pieces = run_of(&wire, Some(&seal), JmapMailRequest { changes, ..Default::default() });
        let done: Vec<_> = pieces.iter().flat_map(|piece| piece.changes.clone()).collect();
        assert_eq!((done.len(), done[0].outcome == JmapOutcome::Gone, stand_in.with(|d| d.emails.len())), (1, left == 1, left));
    }
}

#[test]
fn a_draft_the_server_fails_at_is_named_and_the_next_goes_up() {
    // (0 the first one's upload, 1 its import when that went through.)
    for step in [0, 1] {
        let stand_in = world(says());
        let wire = Wire::over(&stand_in, move |n| if n == step { Way::Busy(500, None) } else { Way::Through });
        let one = |id| JmapDraftUp { message: id, saves: 1, mailbox: wire_drafts(&wire), mime: Box::new(message()) };
        let pieces = run_of(&wire, Some(&seal), JmapMailRequest { drafts: vec![one(41), one(42)], ..Default::default() });
        let done: Vec<_> = pieces.iter().flat_map(|piece| piece.drafts.clone()).collect();
        assert_eq!(done.iter().map(|d| (d.message, d.id.is_empty(), d.why.is_empty())).collect::<Vec<_>>(), [(41, true, false), (42, false, true)]);
        assert_eq!(done.iter().map(|d| d.again).collect::<Vec<_>>(), [true, false], "worth another try later");
        assert_eq!(stand_in.with(|d| d.emails.len()), 1);
    }
}

#[test]
fn the_mailbox_for_mail_sent_is_the_one_the_server_says_wherever_it_lies() {
    // (Its parent, its role, where else the draft lies, and how many emails are left.)
    let cases = [
        (true, Some("sent"), "Sent", 1),
        (true, Some("sent"), "Inbox", 0),
        // None is said to be: a draft goes from Drafts alone, as it may have been filed anywhere.
        (false, None, "Sent", 1),
        (false, None, "Inbox", 1),
        (false, None, "Drafts", 0),
    ];
    for (nested, role, beside, left) in cases {
        let stand_in = world(says());
        let id = saved(&through(&stand_in), Some(&seal)).1[0].id.clone();
        stand_in.with(|d| {
            let inbox = d.mailbox_named("Inbox").unwrap().to_string();
            let sent = d.mailboxes.iter_mut().find(|mailbox| mailbox.name == "Sent").unwrap();
            (sent.parent, sent.role) = (nested.then_some(inbox), role.map(str::to_string));
            let beside = d.mailbox_named(beside).unwrap().to_string();
            d.profile.one_mailbox = false;
            d.add_to_mailbox(&id, &beside);
        });
        let changes = vec![JmapChange::DestroyDraft { id, mailbox: String::new() }];
        let pieces = run_of(&through(&stand_in), Some(&seal), JmapMailRequest { changes, ..Default::default() });
        let done: Vec<_> = pieces.iter().flat_map(|piece| piece.changes.clone()).collect();
        let is_left = done[0].outcome == JmapOutcome::Gone;
        assert_eq!((done.len(), is_left, stand_in.with(|d| d.emails.len())), (1, left == 1, left), "{nested} {role:?} {beside}");
    }
}
