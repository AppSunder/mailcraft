// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Drafts of a JMAP account whose server stores every message encrypted (#1523): which go up, what an answer
//! settles, and that the server's older copy is deleted only once a newer one is known to be stored. The
//! answers are made by hand.

use mailcraft_model::sync::{
    FolderListing, GraphMessage, JmapChange, JmapChangeDone, JmapDraftDone, JmapDraftUp, JmapMailResult, JmapOutcome, SendUp, ServerMessage,
};
use mailcraft_model::{Id, Message, Queued};
use serde_json::{Value, json};

use super::tests::{email, folder_here, here, marks, piece, run, session, window};
use super::{apply_jmap_mail, jmap_mail_request};
use crate::Session;
use crate::cmd::graph_send::READABLE_COPY_HELD;

/// An account whose server stores messages encrypted (or not), its mailboxes listed, and a draft saved.
fn with_draft(encrypted: bool) -> (Session, Id, Id) {
    let (mut s, account) = session();
    apply_jmap_mail(&mut s, JmapMailResult { encrypted_bodies: Some(encrypted), ..piece(account) }).unwrap();
    run(&mut s, account, vec![window("M3", vec![], true)], true);
    s.run("mail.new", &json!({"account": account})).unwrap();
    s.run("compose.set", &json!({"to": "bob@example.org", "bcc": "erin@example.org", "subject": "Lunch", "body": "Half a thought"})).unwrap();
    let id = save(&mut s);
    (s, account, id)
}

fn save(s: &mut Session) -> Id {
    s.run("compose.saveDraft", &json!({})).unwrap()["draft"].as_u64().unwrap()
}

fn up(s: &Session, account: Id) -> Vec<JmapDraftUp> {
    jmap_mail_request(s, account, true).unwrap().drafts
}

fn deletions(s: &Session, account: Id) -> Vec<String> {
    let changes = jmap_mail_request(s, account, true).unwrap().changes;
    changes
        .into_iter()
        .filter_map(|change| match change {
            // (None named: the owner deleted the draft itself.)
            JmapChange::DestroyDraft { id, mailbox } if mailbox == "M3" || mailbox.is_empty() => Some(id),
            JmapChange::Destroy { .. } | JmapChange::DestroyDraft { .. } => panic!("{change:?}"),
            _ => None,
        })
        .collect()
}

fn answer(s: &mut Session, account: Id, message: Id, saves: u32, id: &str, why: &str) -> Value {
    let done = JmapDraftDone {
        message,
        saves,
        mailbox: "M3".into(),
        id: id.into(),
        why: why.into(),
        unsealed: why.contains("no key"),
        again: why.contains("HTTP"),
    };
    apply_jmap_mail(s, JmapMailResult { drafts: vec![done], ..piece(account) }).unwrap()
}

fn lines(answer: &Value) -> Vec<&str> {
    answer["errors"].as_array().unwrap().iter().filter_map(Value::as_str).collect()
}

/// An email as a window brings one that isn't known here, with what its server says of `$draft`.
fn there(id: &str, draft: bool) -> GraphMessage {
    GraphMessage { draft: Some(draft), ..email(id, "...", 5) }
}

/// Whether the draft `id` is here as it was written.
fn as_written(s: &Session, id: Id) -> bool {
    let m = draft(s, id);
    m.draft && !m.unfetched && !m.stale && !m.parts_sealed && m.subject == "Lunch" && m.body.text.contains("Half a thought") && m.to.len() == 1
}

fn draft(s: &Session, id: Id) -> &Message {
    s.mailbox.message(id).unwrap()
}

#[test]
fn a_draft_goes_up_only_where_the_server_stores_messages_encrypted() {
    let (s, account, id) = with_draft(true);
    let drafts = up(&s, account);
    assert_eq!((drafts.len(), drafts[0].message, drafts[0].saves, drafts[0].mailbox.as_str()), (1, id, 1, "M3"));
    assert_eq!((drafts[0].mime.bcc.len(), drafts[0].mime.body.text.contains("Half a thought")), (1, true));
    assert!(!format!("{:?}", jmap_mail_request(&s, account, true).unwrap()).contains("Lunch"));
    let (s, account, id) = with_draft(false);
    assert!(up(&s, account).is_empty() && draft(&s, id).server_draft.is_none(), "as ever");
}

#[test]
fn a_draft_to_be_encrypted_to_others_or_unreadable_here_stays_here() {
    let (mut s, account, id) = with_draft(true);
    s.mailbox.message_mut(id).unwrap().encrypt = Some(true);
    assert!(up(&s, account).is_empty());
    let m = s.mailbox.message_mut(id).unwrap();
    (m.encrypt, m.local_only) = (None, true);
    assert!(up(&s, account).is_empty());
    // Nor one whose text can't be read here any more: what stands for it would replace the server's good copy.
    let m = s.mailbox.message_mut(id).unwrap();
    m.local_only = false;
    assert_eq!(up(&s, account).len(), 1);
    s.mailbox.message_mut(id).unwrap().kept = Some(Box::new(mailcraft_model::KeptBody { failed: true, ..Default::default() }));
    assert!(up(&s, account).is_empty());
}

#[test]
fn the_older_copy_is_deleted_only_once_the_newer_is_stored() {
    let (mut s, account, id) = with_draft(true);
    assert!(lines(&answer(&mut s, account, id, 1, "D1", "")).is_empty());
    assert!(up(&s, account).is_empty() && deletions(&s, account).is_empty());
    assert_eq!(draft(&s, id).server.as_ref().map(|server| (server.id.as_str(), server.folder.as_str())), Some(("D1", "M3")));

    // Saved again: the new one goes up, and the old stays until it is known to be there.
    s.run("compose.set", &json!({"body": "A whole thought"})).unwrap();
    assert_eq!(save(&mut s), id);
    assert_eq!((up(&s, account).len(), up(&s, account)[0].saves, deletions(&s, account).len()), (1, 2, 0));
    // Refused, or its answer lost: nothing is deleted, it isn't asked again by itself, and it is said.
    let said = answer(&mut s, account, id, 2, "", "the connection was lost");
    assert_eq!(lines(&said), ["Couldn't save the draft Lunch on the server: the connection was lost. It is kept on this computer."]);
    assert!(up(&s, account).is_empty() && deletions(&s, account).is_empty());
    assert_eq!(draft(&s, id).server.as_ref().unwrap().id, "D1");
    // The same trouble isn't said at each save.
    save(&mut s);
    assert!(lines(&answer(&mut s, account, id, 3, "", "the connection was lost")).is_empty());
    // Stored: now the old one goes, and only that.
    save(&mut s);
    answer(&mut s, account, id, 4, "D2", "");
    assert_eq!(deletions(&s, account), ["D1"]);
    assert!(up(&s, account).is_empty());
    let m = draft(&s, id);
    assert!(m.body.text.contains("A whole thought") && m.draft && !m.parts_sealed && m.bcc.len() == 1);
}

#[test]
fn a_draft_saved_again_while_it_went_up_goes_up_again() {
    let (mut s, account, id) = with_draft(true);
    save(&mut s);
    answer(&mut s, account, id, 1, "D1", "");
    assert_eq!(up(&s, account).iter().map(|d| d.saves).collect::<Vec<_>>(), [2]);
    answer(&mut s, account, id, 2, "D2", "");
    assert_eq!((up(&s, account).len(), deletions(&s, account)), (0, vec!["D1".to_string()]));
}

#[test]
fn what_the_server_lists_of_the_draft_never_replaces_what_is_written_here() {
    let (mut s, account, id) = with_draft(true);
    answer(&mut s, account, id, 1, "D1", "");
    save(&mut s);
    answer(&mut s, account, id, 2, "D2", "");
    // The run lists the new one whole, and the old one, which waits to be deleted.
    let listed = vec![there("D2", true), there("D1", true)];
    run(&mut s, account, vec![window("M3", listed, true)], true);
    let drafts = folder_here(&s, account, "M3");
    assert_eq!(s.mailbox.messages_in(drafts).map(|m| m.id).collect::<Vec<_>>(), [id]);
    let m = draft(&s, id);
    assert!(m.subject == "Lunch" && m.body.text.contains("Half a thought") && !m.unfetched && !m.parts_sealed && m.to.len() == 1);
    // Its marks agree: nothing but the deletion waits.
    let changes = jmap_mail_request(&s, account, true).unwrap().changes;
    assert_eq!(changes, [JmapChange::DestroyDraft { id: "D1".into(), mailbox: "M3".into() }]);
    // Deleted on another device, it stays here, as any draft does.
    run(&mut s, account, vec![window("M3", vec![], true)], true);
    assert!(draft(&s, id).server.is_none() && deletions(&s, account) == ["D1"]);
}

#[test]
fn a_draft_sent_or_discarded_goes_from_the_server_too() {
    for command in ["compose.send", "compose.discard"] {
        let (mut s, account, id) = with_draft(true);
        answer(&mut s, account, id, 1, "D1", "");
        s.run(command, &json!({})).unwrap();
        assert_eq!(deletions(&s, account), ["D1"], "{command}");
        assert!(s.mailbox.message(id).is_none() && up(&s, account).is_empty(), "{command}");
        // Gone here while a later save of it was on its way: nothing is deleted on a guess.
        answer(&mut s, account, id, 2, "D2", "");
        assert_eq!(deletions(&s, account), ["D1"], "{command}");
    }
}

#[test]
fn a_draft_kept_here_meanwhile_is_taken_off_the_server_again() {
    let (mut s, account, id) = with_draft(true);
    s.mailbox.message_mut(id).unwrap().local_only = true;
    answer(&mut s, account, id, 1, "D1", "");
    assert_eq!((deletions(&s, account), draft(&s, id).server.is_none()), (vec!["D1".to_string()], true));
}

#[test]
fn an_answer_that_makes_no_sense_deletes_nothing() {
    let (mut s, account, id) = with_draft(true);
    answer(&mut s, account, id, 1, "D1", "");
    save(&mut s);
    assert!(!lines(&answer(&mut s, account, id, 2, "no id/../", "")).is_empty());
    assert!(deletions(&s, account).is_empty() && draft(&s, id).server.as_ref().unwrap().id == "D1");
    // The very id it had, another message's, or a mailbox that is none.
    answer(&mut s, account, id, 2, "D1", "");
    answer(&mut s, account, 9_999, 1, "D7", "");
    let done = JmapDraftDone { message: id, saves: 2, mailbox: "not/one".into(), id: "D8".into(), ..Default::default() };
    apply_jmap_mail(&mut s, JmapMailResult { drafts: vec![done], ..piece(account) }).unwrap();
    assert!(deletions(&s, account).is_empty() && draft(&s, id).server.as_ref().unwrap().id == "D1");
    assert!(!s.mailbox.queued.iter().any(|q| matches!(q, Queued::DeleteMessage { .. })));
}

#[test]
fn a_draft_the_server_has_encrypted_isnt_opened_to_be_written_over() {
    let (mut s, account, _) = with_draft(true);
    s.run("compose.close", &json!({})).unwrap();
    run(&mut s, account, vec![window("M3", vec![marks("D9", true, false)], true)], true);
    let mut theirs = email("D9", "From the other computer", 9);
    theirs.draft = Some(true);
    run(&mut s, account, vec![window("M3", vec![theirs], true)], true);
    let id = here(&s, account, "D9").unwrap().id;
    let m = s.mailbox.message_mut(id).unwrap();
    (m.unfetched, m.draft) = (false, true);
    assert!(s.run("mail.editDraft", &json!({"id": id})).unwrap_err().to_string().contains("another computer"));
    assert!(up(&s, account).iter().all(|d| d.message != id));
}

#[test]
fn a_draft_is_kept_whatever_the_server_says_of_its_mark_until_its_copy_turns_up_in_sent() {
    for marked in [false, true] {
        for mailbox in ["M3", "M4"] {
            let (mut s, account, id) = with_draft(true);
            answer(&mut s, account, id, 1, "D1", "");
            // In the run that stored it (whole, as one not known here), and in the next (its marks alone).
            run(&mut s, account, vec![window(mailbox, vec![there("D1", marked)], true)], true);
            assert!(as_written(&s, id), "{mailbox} {marked}");
            let again = GraphMessage { draft: Some(marked), ..marks("D1", true, false) };
            run(&mut s, account, vec![window(mailbox, vec![again], true)], true);
            assert!(as_written(&s, id) && draft(&s, id).server.as_ref().unwrap().id == "D1", "{mailbox} {marked}");
        }
    }
    // In Sent, and a draft no more: another program sent it.
    let (mut s, account, id) = with_draft(true);
    answer(&mut s, account, id, 1, "D1", "");
    run(&mut s, account, vec![window("M3", vec![], true), window("M2", vec![there("D1", false)], true)], true);
    let m = draft(&s, id);
    assert!(!m.draft && m.unfetched && m.folder == folder_here(&s, account, "M2"));
}

#[test]
fn what_was_written_since_the_stored_copy_stays_a_draft_when_that_copy_was_sent_elsewhere() {
    let (mut s, account, id) = with_draft(true);
    answer(&mut s, account, id, 1, "D1", "");
    save(&mut s);
    // (Refused, so that it waits without being asked again.)
    answer(&mut s, account, id, 2, "", "the account is over its quota");
    run(&mut s, account, vec![window("M3", vec![], true), window("M2", vec![there("D1", false)], true)], true);
    assert!(as_written(&s, id) && draft(&s, id).server.is_none() && draft(&s, id).folder == folder_here(&s, account, "M3"));
    let sent = here(&s, account, "D1").unwrap();
    assert!(sent.id != id && !sent.draft && sent.folder == folder_here(&s, account, "M2"));
    assert!(deletions(&s, account).is_empty());
}

#[test]
fn an_older_copy_that_was_sent_elsewhere_is_no_longer_deleted_and_is_shown() {
    let replaced = || {
        let (mut s, account, id) = with_draft(true);
        answer(&mut s, account, id, 1, "D1", "");
        save(&mut s);
        answer(&mut s, account, id, 2, "D2", "");
        assert_eq!(deletions(&s, account), ["D1"]);
        (s, account, id)
    };
    // The window says so before the deletion went up.
    let (mut s, account, id) = replaced();
    run(&mut s, account, vec![window("M3", vec![there("D2", true)], true), window("M2", vec![there("D1", false)], true)], true);
    assert!(deletions(&s, account).is_empty() && as_written(&s, id) && here(&s, account, "D1").is_some());
    // Or the server's answer to the deletion does.
    let (mut s, account, id) = replaced();
    let change = JmapChange::DestroyDraft { id: "D1".into(), mailbox: "M3".into() };
    let done = JmapChangeDone { change, outcome: JmapOutcome::Gone };
    let said = apply_jmap_mail(&mut s, JmapMailResult { changes: vec![done], ..piece(account) }).unwrap();
    assert!(lines(&said).is_empty() && deletions(&s, account).is_empty() && as_written(&s, id));
    run(&mut s, account, vec![window("M3", vec![there("D2", true)], true), window("M2", vec![there("D1", false)], true)], true);
    assert!(!here(&s, account, "D1").unwrap().draft);
    // A draft still, in Drafts: hidden until it is gone.
    let (mut s, account, _) = replaced();
    run(&mut s, account, vec![window("M3", vec![there("D2", true), there("D1", true)], true)], true);
    assert!(here(&s, account, "D1").is_none() && deletions(&s, account) == ["D1"]);
}

#[test]
fn a_late_answer_never_takes_the_place_of_a_newer_one() {
    let (mut s, account, id) = with_draft(true);
    save(&mut s);
    answer(&mut s, account, id, 2, "D2", "");
    answer(&mut s, account, id, 1, "D1", "");
    assert_eq!((draft(&s, id).server.as_ref().unwrap().id.as_str(), deletions(&s, account)), ("D2", vec!["D1".to_string()]));
    // Nor when it was saved again since, or when the late one is a refusal.
    save(&mut s);
    answer(&mut s, account, id, 1, "D0", "");
    assert!(lines(&answer(&mut s, account, id, 1, "", "the connection was lost")).is_empty());
    assert_eq!((draft(&s, id).server.as_ref().unwrap().id.as_str(), deletions(&s, account)), ("D2", vec!["D1".to_string(), "D0".to_string()]));
    assert_eq!(up(&s, account)[0].saves, 3);
}

#[test]
fn each_draft_that_couldnt_go_up_is_named_and_goes_again_when_the_reason_may_have_gone() {
    let (mut s, account, first) = with_draft(true);
    s.run("compose.close", &json!({})).unwrap();
    s.run("mail.new", &json!({"account": account})).unwrap();
    s.run("compose.set", &json!({"subject": "Supper", "body": "Another"})).unwrap();
    let second = save(&mut s);
    assert_eq!(up(&s, account).len(), 2);
    for (id, subject) in [(first, "Lunch"), (second, "Supper")] {
        let said = answer(&mut s, account, id, 1, "", "no key of yours was found");
        assert_eq!(
            lines(&said),
            [format!("Couldn't save the draft {subject} on the server: no key of yours was found. It is kept on this computer.")]
        );
    }
    assert!(up(&s, account).is_empty(), "not at every run");
    // A key was added: both go again, and the same trouble isn't said again.
    s.own_keys_changed();
    assert_eq!(up(&s, account).len(), 2);
    assert!(lines(&answer(&mut s, account, first, 1, "", "no key of yours was found")).is_empty());
    // What a key doesn't change waits for the next start.
    answer(&mut s, account, second, 1, "", "the account is over its quota");
    s.own_keys_changed();
    assert_eq!(up(&s, account).iter().map(|d| d.message).collect::<Vec<_>>(), [first]);
    let next = Session::new(s.mailbox.clone());
    assert_eq!(up(&next, account).len(), 2);
}

/// A second account, whose server stores messages encrypted (or not), its mailboxes listed.
fn other(s: &mut Session, encrypted: bool) -> Id {
    let jmap = json!({"session": "https://other.example.org/jmap", "bearer": true});
    let id = s.run("account.add", &json!({"email": "ada@other.example.org", "kind": "jmap", "jmap": jmap})).unwrap()["id"].as_u64().unwrap();
    let listed =
        JmapMailResult { account: id, email: "ada@other.example.org".into(), partial: true, encrypted_bodies: Some(encrypted), ..Default::default() };
    apply_jmap_mail(s, JmapMailResult { listing: Some(FolderListing { folders: super::tests::mailboxes(), complete: true }), ..listed }).unwrap();
    id
}

#[test]
fn a_draft_moved_to_another_account_goes_from_the_first_once_it_is_stored_in_the_other() {
    let (mut s, account, id) = with_draft(true);
    answer(&mut s, account, id, 1, "D1", "");
    let to = other(&mut s, true);
    s.run("compose.set", &json!({"account": to})).unwrap();
    assert_eq!(save(&mut s), id);
    assert!(deletions(&s, account).is_empty() && up(&s, account).is_empty() && up(&s, to)[0].saves == 2);
    // Until then the first one's copy isn't shown as a second draft.
    run(&mut s, account, vec![window("M3", vec![there("D1", true)], true)], true);
    assert!(here(&s, account, "D1").is_none());
    let done = |why: &str, stored: &str| JmapMailResult {
        account: to,
        email: "ada@other.example.org".into(),
        partial: true,
        drafts: vec![JmapDraftDone { message: id, saves: 2, mailbox: "M3".into(), id: stored.into(), why: why.into(), ..Default::default() }],
        ..Default::default()
    };
    apply_jmap_mail(&mut s, done("the account is over its quota", "")).unwrap();
    assert!(deletions(&s, account).is_empty(), "not stored there");
    apply_jmap_mail(&mut s, done("", "X1")).unwrap();
    assert_eq!((deletions(&s, account), deletions(&s, to).len()), (vec!["D1".to_string()], 0));

    // Into an account that keeps its drafts on this computer, saving is storing it.
    let (mut s, account, id) = with_draft(true);
    answer(&mut s, account, id, 1, "D1", "");
    let to = other(&mut s, false);
    s.run("compose.set", &json!({"account": to})).unwrap();
    save(&mut s);
    assert_eq!(deletions(&s, account), ["D1"]);
}

#[test]
fn undo_of_a_save_that_went_up_goes_up_as_a_save_of_its_own() {
    let (mut s, account, id) = with_draft(true);
    answer(&mut s, account, id, 1, "D1", "");
    s.run("compose.set", &json!({"body": "A whole thought"})).unwrap();
    save(&mut s);
    answer(&mut s, account, id, 2, "D2", "");
    s.run("compose.close", &json!({})).unwrap();
    s.run("edit.undo", &json!({})).unwrap();
    assert!(as_written(&s, id) && draft(&s, id).server.as_ref().unwrap().id == "D2", "{:?}", draft(&s, id).body.text);
    assert_eq!((up(&s, account).len(), up(&s, account)[0].saves, deletions(&s, account)), (1, 3, vec!["D1".to_string()]));
    answer(&mut s, account, id, 3, "D3", "");
    assert_eq!(deletions(&s, account), ["D1", "D2"]);
}

#[test]
fn undo_of_discard_brings_back_a_draft_that_went_up() {
    let (mut s, account, id) = with_draft(true);
    answer(&mut s, account, id, 1, "D1", "");
    s.run("compose.discard", &json!({})).unwrap();
    s.run("edit.undo", &json!({})).unwrap();
    assert!(as_written(&s, id) && draft(&s, id).server.is_none());
    // As a new one there: the copy that was to go still goes.
    assert_eq!((up(&s, account).len(), deletions(&s, account)), (1, vec!["D1".to_string()]));
}

#[test]
fn an_account_whose_server_stored_everything_encrypted_is_asked_as_one_and_told_when_it_stops() {
    let (mut s, account, _) = with_draft(true);
    let request = jmap_mail_request(&s, account, true).unwrap();
    assert!(request.encrypted && request.sends == Vec::<SendUp>::new());
    let said = apply_jmap_mail(&mut s, JmapMailResult { encrypted_bodies: Some(false), ..piece(account) }).unwrap();
    assert!(lines(&said).len() == 1 && lines(&said)[0].contains("no longer says"), "{said}");
    assert!(!jmap_mail_request(&s, account, true).unwrap().encrypted);
    // Once, and not of an account that never was one.
    let said = apply_jmap_mail(&mut s, JmapMailResult { encrypted_bodies: Some(false), ..piece(account) }).unwrap();
    assert!(lines(&said).is_empty());
}

/// A message written from `account` and sent, waiting in its Outbox.
fn going(s: &mut Session, account: Id) -> Id {
    s.run("mail.new", &json!({"account": account, "to": "bob@example.org", "subject": "Plans"})).unwrap();
    s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap()
}

/// What the server says it stores, in a run that brings nothing else.
fn says(s: &mut Session, account: Id, encrypted: bool) {
    apply_jmap_mail(s, JmapMailResult { encrypted_bodies: Some(encrypted), ..piece(account) }).unwrap();
}

/// The messages the next run would send, once it has begun.
fn sends(s: &mut Session, account: Id) -> Vec<Id> {
    s.run("sync.jmapRequest", &json!({"account": account})).unwrap();
    jmap_mail_request(s, account, true).unwrap().sends.iter().map(|send| send.message).collect()
}

fn held(s: &Session, id: Id) -> bool {
    draft(s, id).held == READABLE_COPY_HELD
}

#[test]
fn nothing_is_sent_after_a_server_stopped_encrypting_until_the_owner_agrees() {
    let (mut s, account, _) = with_draft(true);
    let later = going(&mut s, account);
    let hour = s.now() + 3_600;
    s.mailbox.message_mut(later).unwrap().send_at = Some(hour);
    assert!(sends(&mut s, account).is_empty());
    // It stops in a run that has nothing to send, and another such run follows.
    says(&mut s, account, false);
    says(&mut s, account, false);
    let now = going(&mut s, account);
    assert!(jmap_mail_request(&s, account, true).unwrap().sends.is_empty(), "nor before a run has held it");
    assert!(sends(&mut s, account).is_empty() && held(&s, now) && !held(&s, later), "not due yet");
    // What was scheduled before is held when it is due.
    s.mailbox.message_mut(later).unwrap().send_at = Some(0);
    assert!(sends(&mut s, account).is_empty() && held(&s, later));
    // The mailbox file keeps it, and an undo doesn't take it away.
    let a = serde_json::to_value(s.mailbox.account(account).unwrap()).unwrap();
    assert!(serde_json::from_value::<mailcraft_model::Account>(a).unwrap().encrypted_ended);

    // The owner's yes is for the account: this one goes, and what is sent after it. The other waits for its own.
    s.run("mail.sendAgain", &json!({"id": now})).unwrap();
    assert_eq!(sends(&mut s, account), [now]);
    assert!(held(&s, later) && !s.mailbox.account(account).unwrap().encrypted_ended);
    let next = going(&mut s, account);
    assert_eq!(sends(&mut s, account), [now, next]);
}

#[test]
fn a_server_that_encrypts_again_ends_the_hold_by_itself() {
    let (mut s, account, _) = with_draft(true);
    says(&mut s, account, false);
    let id = going(&mut s, account);
    assert!(sends(&mut s, account).is_empty() && held(&s, id));
    says(&mut s, account, true);
    assert_eq!(sends(&mut s, account), [id]);
    assert!(jmap_mail_request(&s, account, true).unwrap().encrypted, "and only to one that still does");
    // Gone again: asked again.
    says(&mut s, account, false);
    assert!(sends(&mut s, account).is_empty() && held(&s, id));
}

#[test]
fn undo_and_redo_leave_what_the_server_said_of_itself() {
    let (mut s, account, _) = with_draft(true);
    s.run("compose.discard", &json!({})).unwrap();
    says(&mut s, account, false);
    for command in ["edit.undo", "edit.redo"] {
        s.run(command, &json!({})).unwrap();
        let a = s.mailbox.account(account).unwrap();
        assert!(!a.encrypted_bodies && a.encrypted_ended, "{command}");
    }
}

#[test]
fn an_undo_to_another_address_ends_no_hold() {
    let (mut s, account, _) = with_draft(true);
    says(&mut s, account, false);
    s.run("compose.discard", &json!({})).unwrap();
    // Under the address since, the owner agreed; under the one the undo goes back to, nobody did.
    let a = s.mailbox.account_mut(account).unwrap();
    (a.email, a.encrypted_ended) = ("other@example.org".into(), false);
    s.run("edit.undo", &json!({})).unwrap();
    let a = s.mailbox.account(account).unwrap();
    assert!(a.email != "other@example.org" && !a.encrypted_bodies && a.encrypted_ended);
}

#[test]
fn a_draft_another_program_sent_is_not_written_over_nor_deleted_by_the_window_it_is_open_in() {
    let open = || {
        let (mut s, account, id) = with_draft(true);
        answer(&mut s, account, id, 1, "D1", "");
        run(&mut s, account, vec![window("M3", vec![], true), window("M2", vec![there("D1", false)], true)], true);
        assert!(!draft(&s, id).draft);
        (s, account, id)
    };
    let sent_is_left = |s: &Session, account: Id, id: Id| {
        let m = draft(s, id);
        assert!(!m.draft && m.folder == folder_here(s, account, "M2") && m.server.as_ref().unwrap().id == "D1");
        assert!(jmap_mail_request(s, account, true).unwrap().changes.is_empty());
    };
    // Saved again, it is a new draft, stored once and for good.
    let (mut s, account, id) = open();
    let new = save(&mut s);
    assert_ne!(new, id);
    sent_is_left(&s, account, id);
    assert_eq!(up(&s, account).iter().map(|d| (d.message, d.saves)).collect::<Vec<_>>(), [(new, 1)]);
    answer(&mut s, account, new, 1, "D2", "");
    assert!(up(&s, account).is_empty() && deletions(&s, account).is_empty());
    // Discarded, or sent from here too.
    for command in ["compose.discard", "compose.send"] {
        let (mut s, account, id) = open();
        s.run(command, &json!({})).unwrap();
        sent_is_left(&s, account, id);
    }
}

#[test]
fn the_answer_to_the_draft_as_it_is_now_is_never_late() {
    let (mut s, account, id) = with_draft(true);
    for n in 2..=5 {
        save(&mut s);
        answer(&mut s, account, id, n, &format!("D{n}"), "");
    }
    let before = deletions(&s, account);
    // Its copy was deleted elsewhere, and Encrypt turned on and off again: no number is given twice.
    let m = s.mailbox.message_mut(id).unwrap();
    (m.server, m.server_draft) = (None, None);
    save(&mut s);
    assert_eq!(up(&s, account)[0].saves, 6);
    answer(&mut s, account, id, 6, "D9", "");
    assert!(up(&s, account).is_empty() && draft(&s, id).server.as_ref().unwrap().id == "D9");
    assert_eq!(deletions(&s, account), before);
    // One of more saves than it has isn't its own: that copy goes, and the draft's own stays.
    answer(&mut s, account, id, 7, "D6", "");
    assert_eq!(draft(&s, id).server.as_ref().unwrap().id, "D9");
    assert_eq!(deletions(&s, account).last().unwrap(), "D6");
}

/// The deletions the next run would ask for, whole.
fn deletes(s: &Session, account: Id) -> Vec<JmapChange> {
    jmap_mail_request(s, account, true).unwrap().changes
}

#[test]
fn a_draft_that_went_up_encrypted_is_looked_at_before_it_is_deleted_though_the_server_stopped() {
    for command in ["compose.send", "compose.discard"] {
        let (mut s, account, id) = with_draft(true);
        answer(&mut s, account, id, 1, "D1", "");
        says(&mut s, account, false);
        // (Another program sends D1 now: the server is asked to delete it only if it is a draft still.)
        s.run(command, &json!({})).unwrap();
        let asked = JmapChange::DestroyDraft { id: "D1".into(), mailbox: String::new() };
        assert_eq!(deletes(&s, account), std::slice::from_ref(&asked), "{command}");
        // It is none: the message sent stays, and is shown.
        apply_jmap_mail(&mut s, JmapMailResult { changes: vec![JmapChangeDone { change: asked, outcome: JmapOutcome::Gone }], ..piece(account) })
            .unwrap();
        run(&mut s, account, vec![window("M2", vec![there("D1", false)], true)], true);
        assert!(deletes(&s, account).is_empty() && here(&s, account, "D1").is_some(), "{command}");
    }
}

#[test]
fn a_deleted_draft_that_lies_in_sent_is_left_there_unless_it_was_deleted_from_there() {
    let (mut s, account, id) = with_draft(true);
    answer(&mut s, account, id, 1, "D1", "");
    s.run("compose.discard", &json!({})).unwrap();
    assert_eq!(deletions(&s, account), ["D1"]);
    // Another program filed it in Sent and left its mark on.
    run(&mut s, account, vec![window("M2", vec![there("D1", true)], true)], true);
    assert!(deletes(&s, account).is_empty());
    let left = here(&s, account, "D1").unwrap().id;
    // Seen there and deleted for good there, it goes, as long as it is there.
    s.run("mail.deletePermanently", &json!({"id": left})).unwrap();
    assert_eq!(deletes(&s, account), [JmapChange::DestroyDraft { id: "D1".into(), mailbox: "M2".into() }]);
    run(&mut s, account, vec![window("M2", vec![there("D1", true)], true)], true);
    assert_eq!(deletes(&s, account).len(), 1);
}

#[test]
fn a_draft_the_server_failed_at_goes_again_later_and_after_the_others() {
    let (mut s, account, first) = with_draft(true);
    let start = s.now();
    let at = |s: &mut Session, minutes: i64| s.clock.now = Some(start + minutes * 60);
    let offered = |s: &Session| up(s, account).iter().map(|d| d.message).collect::<Vec<_>>();
    at(&mut s, 0);
    s.run("compose.close", &json!({})).unwrap();
    answer(&mut s, account, first, 1, "", "HTTP 502");
    assert!(offered(&s).is_empty(), "not at every run");
    at(&mut s, 14);
    assert!(offered(&s).is_empty());
    // A draft saved since goes before it.
    s.run("mail.new", &json!({"account": account, "subject": "Supper"})).unwrap();
    let second = save(&mut s);
    at(&mut s, 15);
    assert_eq!(offered(&s), [second, first]);
    // It fails again: twice as long, and it isn't said again.
    assert!(lines(&answer(&mut s, account, first, 1, "", "HTTP 502")).is_empty());
    at(&mut s, 44);
    assert_eq!(offered(&s), [second]);
    at(&mut s, 45);
    assert_eq!(offered(&s), [second, first]);
    // A refusal isn't a failure of the server's: it waits as it did.
    answer(&mut s, account, first, 1, "", "the account is over its quota");
    at(&mut s, 100_000);
    assert_eq!(offered(&s), [second]);
}

#[test]
fn an_answer_from_before_the_draft_was_in_another_account_is_none_to_what_it_is_now() {
    // (In one whose server has its drafts too, and in one that keeps them here and counts no saves.)
    for encrypted in [true, false] {
        let (mut s, account, id) = with_draft(true);
        let to = other(&mut s, encrypted);
        // Saved in the other account and in the first again, all while the first save goes up.
        s.run("compose.set", &json!({"account": to})).unwrap();
        save(&mut s);
        s.run("compose.set", &json!({"account": account, "body": "A whole thought"})).unwrap();
        assert_eq!(save(&mut s), id);
        let now = up(&s, account)[0].saves;
        assert!(now > 1, "{now}");
        answer(&mut s, account, id, 1, "D1", "");
        let waits = up(&s, account);
        assert!(waits.len() == 1 && waits[0].saves == now && waits[0].mime.body.text.contains("A whole thought"), "{encrypted}");
        assert!(deletions(&s, account).is_empty());
        answer(&mut s, account, id, now, "D2", "");
        assert_eq!((up(&s, account).len(), deletions(&s, account)), (0, vec!["D1".to_string()]), "{encrypted}");
    }
}

#[test]
fn dont_save_takes_out_the_draft_a_background_save_made_of_one_that_was_sent_elsewhere() {
    let (mut s, account, id) = with_draft(true);
    answer(&mut s, account, id, 1, "D1", "");
    run(&mut s, account, vec![window("M3", vec![], true), window("M2", vec![there("D1", false)], true)], true);
    s.run("compose.set", &json!({"body": "A whole thought"})).unwrap();
    let compose = s.compose.as_ref().unwrap().id;
    let new = s.save_in_background(compose).unwrap()["draft"].as_u64().unwrap();
    assert!(new != id && draft(&s, new).draft);
    s.run("compose.close", &json!({"discard": true})).unwrap();
    assert!(s.mailbox.message(new).is_none() && !draft(&s, id).draft);
}

#[test]
fn a_draft_sent_elsewhere_is_known_for_one_by_its_marks_alone_and_one_kept_here_is_not() {
    let sent = |id: &str| GraphMessage { draft: Some(false), ..marks(id, true, false) };
    let (mut s, account, id) = with_draft(true);
    answer(&mut s, account, id, 1, "D1", "");
    let own = draft(&s, id).message_id.clone();
    run(&mut s, account, vec![window("M3", vec![], true), window("M2", vec![sent("D1")], true)], true);
    let m = draft(&s, id);
    assert!(!m.draft && m.unfetched && m.folder == folder_here(&s, account, "M2"));
    // What the marks don't say stays as it is here, but for its Message-ID, which may be another.
    assert!(m.subject == "Lunch" && m.to.len() == 1 && !own.is_empty() && m.message_id.is_empty());
    // What is written in a draft of a server that is given none stays, whatever its marks say.
    let (mut s, account, id) = with_draft(false);
    let server = ServerMessage { id: "E9".into(), folder: "M3".into(), read: Some(true), ..Default::default() };
    s.mailbox.message_mut(id).unwrap().server = Some(server);
    run(&mut s, account, vec![window("M3", vec![sent("E9")], true)], true);
    assert!(as_written(&s, id) && draft(&s, id).server.is_some());
}

#[test]
fn a_draft_due_to_go_up_asks_for_a_run_as_any_change_does() {
    let (mut s, account, id) = with_draft(true);
    let start = s.now();
    let waiting = |s: &Session| crate::cmd::account::unpushed(s, account);
    s.clock.now = Some(start);
    assert_eq!(waiting(&s), 1);
    answer(&mut s, account, id, 1, "", "HTTP 502");
    assert_eq!(waiting(&s), 0, "not while it waits for its time");
    s.clock.now = Some(start + 15 * 60);
    assert_eq!(waiting(&s), 1);
    answer(&mut s, account, id, 1, "D1", "");
    assert_eq!(waiting(&s), 0);
    let (s, account, _) = with_draft(false);
    assert_eq!(crate::cmd::account::unpushed(&s, account), 0, "as ever");
}

#[test]
fn each_copy_that_goes_up_has_a_message_id_of_its_own_and_so_has_the_message_sent() {
    let (mut s, account, id) = with_draft(true);
    let start = s.now();
    let goes = |s: &Session| up(s, account)[0].mime.message_id.clone();
    s.clock.now = Some(start);
    let own = draft(&s, id).message_id.clone();
    let mut ids = vec![own.clone(), goes(&s)];
    // Saved again, and tried again after an answer that was none: the server may have the one before.
    save(&mut s);
    ids.push(goes(&s));
    answer(&mut s, account, id, 2, "", "HTTP 502");
    s.clock.now = Some(start + 15 * 60);
    ids.push(goes(&s));
    let host = own.rsplit_once('@').unwrap().1;
    assert!(ids.iter().all(|id| id.ends_with(host)) && ids.iter().collect::<std::collections::HashSet<_>>().len() == 4, "{ids:?}");
    assert_eq!(draft(&s, id).message_id, own);
    let sent = s.run("compose.send", &json!({})).unwrap()["id"].as_u64().unwrap();
    let sent = draft(&s, sent).message_id.clone();
    assert!(!sent.is_empty() && !ids.contains(&sent), "{sent}: {ids:?}");
}

#[test]
fn a_draft_refused_for_want_of_a_key_goes_again_when_one_came_during_the_run() {
    let (mut s, account, id) = with_draft(true);
    s.run("sync.jmapRequest", &json!({"account": account})).unwrap();
    s.own_keys_changed();
    assert_eq!(lines(&answer(&mut s, account, id, 1, "", "no key of yours was found")).len(), 1);
    assert_eq!(up(&s, account).len(), 1);
    // The next run had the keys as they are.
    s.run("sync.jmapRequest", &json!({"account": account})).unwrap();
    answer(&mut s, account, id, 1, "", "no key of yours was found");
    assert!(up(&s, account).is_empty());
    // So has one asked for without naming the kind of its server.
    s.own_keys_changed();
    assert_eq!(up(&s, account).len(), 1);
    s.run("sync.request", &json!({"account": account})).unwrap();
    answer(&mut s, account, id, 1, "", "no key of yours was found");
    assert!(up(&s, account).is_empty());
}

#[test]
fn a_run_says_how_many_drafts_it_stored() {
    // (So that those left over, as it takes only so many, go with another at once.)
    let (mut s, account, id) = with_draft(true);
    assert_eq!(answer(&mut s, account, id, 1, "", "the server is full")["stored"], 0);
    assert_eq!(answer(&mut s, account, id, 1, "D1", "")["stored"], 1);
    save(&mut s);
    assert_eq!(answer(&mut s, account, id, 2, "D2", "")["stored"], 1);
    assert_eq!(answer(&mut s, account, id, 1, "D9", "")["stored"], 0, "a late one's copy only has to go");
}

#[test]
fn a_draft_deleted_from_a_sent_mailbox_inside_another_is_deleted_there_alone() {
    let (mut s, account, _) = with_draft(true);
    let mut folders = super::tests::mailboxes();
    // (Parents come first.)
    let mut sent = folders.remove(1);
    sent.parent = "M5".into();
    folders.push(sent);
    apply_jmap_mail(&mut s, JmapMailResult { listing: Some(FolderListing { folders, complete: true }), ..piece(account) }).unwrap();
    apply_jmap_mail(&mut s, JmapMailResult { pages: vec![window("M2", vec![there("D7", true)], true)], ..piece(account) }).unwrap();
    let m = here(&s, account, "D7").unwrap();
    assert!(m.draft && s.mailbox.folder(m.folder).unwrap().parent.is_some());
    let id = m.id;
    s.run("mail.deletePermanently", &json!({"id": id})).unwrap();
    assert_eq!(deletes(&s, account), [JmapChange::DestroyDraft { id: "D7".into(), mailbox: "M2".into() }]);
}
