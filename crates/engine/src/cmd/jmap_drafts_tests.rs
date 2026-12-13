// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Drafts of a JMAP account whose server stores every message encrypted (#1523): which go up, what an answer
//! settles, and that the server's older copy is deleted only once a newer one is known to be stored. The
//! answers are made by hand.

use mailcraft_model::sync::{JmapChange, JmapDraftDone, JmapDraftUp, JmapMailResult};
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
    changes.into_iter().filter_map(|change| if let JmapChange::Destroy { id } = change { Some(id) } else { None }).collect()
}

fn answer(s: &mut Session, account: Id, message: Id, saves: u32, id: &str, why: &str) -> Value {
    let done = JmapDraftDone { message, saves, mailbox: "M3".into(), id: id.into(), why: why.into() };
    apply_jmap_mail(s, JmapMailResult { drafts: vec![done], ..piece(account) }).unwrap()
}

fn lines(answer: &Value) -> Vec<&str> {
    answer["errors"].as_array().unwrap().iter().filter_map(Value::as_str).collect()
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
    let listed = vec![email("D2", "...", 5), email("D1", "...", 4)];
    run(&mut s, account, vec![window("M3", listed, true)], true);
    let drafts = folder_here(&s, account, "M3");
    assert_eq!(s.mailbox.messages_in(drafts).map(|m| m.id).collect::<Vec<_>>(), [id]);
    let m = draft(&s, id);
    assert!(m.subject == "Lunch" && m.body.text.contains("Half a thought") && !m.unfetched && !m.parts_sealed && m.to.len() == 1);
    // Its marks agree: nothing but the deletion waits.
    let changes = jmap_mail_request(&s, account, true).unwrap().changes;
    assert_eq!(changes, [JmapChange::Destroy { id: "D1".into() }]);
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
