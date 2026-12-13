// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Drafts of a JMAP account whose server stores every message encrypted (#1523): which go up, what an answer
//! settles, and that the server's older copy is deleted only once a newer one is known to be stored. The
//! answers are made by hand.

use mailcraft_model::sync::{
    FolderListing, GraphMessage, JmapChange, JmapChangeDone, JmapDraftDone, JmapDraftUp, JmapMailResult, JmapOutcome, SendUp,
};
use mailcraft_model::{Id, Message, Queued};
use serde_json::{Value, json};

use super::tests::{email, folder_here, here, marks, piece, run, session, window};
use super::{apply_jmap_mail, jmap_mail_request};
use crate::Session;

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
            JmapChange::DestroyDraft { id, mailbox } if mailbox == "M3" => Some(id),
            JmapChange::Destroy { .. } | JmapChange::DestroyDraft { .. } => panic!("{change:?}"),
            _ => None,
        })
        .collect()
}

fn answer(s: &mut Session, account: Id, message: Id, saves: u32, id: &str, why: &str) -> Value {
    let done = JmapDraftDone { message, saves, mailbox: "M3".into(), id: id.into(), why: why.into(), unsealed: why.contains("no key") };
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

#[test]
fn a_draft_moved_to_another_account_goes_from_the_first_once_it_is_stored_in_the_other() {
    let other = |s: &mut Session, encrypted: bool| {
        let jmap = json!({"session": "https://other.example.org/jmap", "bearer": true});
        let id = s.run("account.add", &json!({"email": "ada@other.example.org", "kind": "jmap", "jmap": jmap})).unwrap()["id"].as_u64().unwrap();
        let listed = JmapMailResult {
            account: id,
            email: "ada@other.example.org".into(),
            partial: true,
            encrypted_bodies: Some(encrypted),
            ..Default::default()
        };
        apply_jmap_mail(s, JmapMailResult { listing: Some(FolderListing { folders: super::tests::mailboxes(), complete: true }), ..listed }).unwrap();
        id
    };
    let (mut s, account, id) = with_draft(true);
    answer(&mut s, account, id, 1, "D1", "");
    let to = other(&mut s, true);
    s.run("compose.set", &json!({"account": to})).unwrap();
    assert_eq!(save(&mut s), id);
    assert!(deletions(&s, account).is_empty() && up(&s, account).is_empty() && up(&s, to).len() == 1);
    // Until then the first one's copy isn't shown as a second draft.
    run(&mut s, account, vec![window("M3", vec![there("D1", true)], true)], true);
    assert!(here(&s, account, "D1").is_none());
    let done = |why: &str, stored: &str| JmapMailResult {
        account: to,
        email: "ada@other.example.org".into(),
        partial: true,
        drafts: vec![JmapDraftDone { message: id, saves: 1, mailbox: "M3".into(), id: stored.into(), why: why.into(), unsealed: false }],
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
