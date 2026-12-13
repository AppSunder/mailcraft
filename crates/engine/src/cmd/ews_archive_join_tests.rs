// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An Exchange server account's Archive that holds mail and isn't on the server, beside the
//! server's folder of that name that is here as another folder (#2797): they become one, with all
//! that named either, and only when they are surely the same. (Against `mailcraft-ews`'s stand-in:
//! `apps/mailcraft/src/ews_archive_exists_tests.rs`.)

use mailcraft_model::sync::{ChangeOutcome, EwsFolderDeltas, EwsMailResult, FolderChange, FolderChangeDone, GraphFolder, MessageChange};
use mailcraft_model::{Action, FolderKind, Id, Pending, Queued, RulesWaiting, SearchFavorite, ServerFavorites, Snooze};
use serde_json::json;

use super::ews_mail_request;
use super::up_tests::{folder_at, piece, setup, took};
use crate::Session;

/// [`setup`] with the message `a` waiting in the Archive, and the folder F5 (Projects). The
/// session, the account, the message, the Archive and F5 here.
fn waiting() -> (Session, Id, Id, Id, Id) {
    let (mut s, account, a, _) = setup();
    let archive = s.mailbox.folder_of_kind(account, FolderKind::Archive).unwrap();
    s.run("mail.move", &json!({"ids": [a], "folder": archive})).unwrap();
    let other = s.mailbox.folder_by_server(account, "F5").unwrap();
    (s, account, a, archive, other)
}

fn list(s: &mut Session, account: Id, changed: Vec<GraphFolder>) {
    let deltas = EwsFolderDeltas { changed, ..Default::default() };
    took(s, account, EwsMailResult { folders: Some(deltas), hierarchy: "H2".into(), partial: true, ..piece(account) });
}

/// The server's F5 is called Archive now.
fn renamed(s: &mut Session, account: Id) {
    list(s, account, vec![folder_at("F5", "Archive")]);
}

/// Nothing joined: the folder is still asked for, and the mail still waits in the Archive here.
fn apart(s: &Session, account: Id, message: Id, archive: Id) {
    assert_eq!(s.mailbox.message(message).unwrap().folder, archive);
    assert!(s.mailbox.folder(archive).unwrap().server.is_none());
    let request = ews_mail_request(s, account, false).unwrap();
    assert!(request.changes.iter().any(|c| matches!(c, FolderChange::Create { folder, .. } if *folder == archive)), "{:?}", request.changes);
}

#[test]
fn the_waiting_archive_and_the_servers_become_one_and_the_mail_goes_up_once() {
    let (mut s, account, a, archive, other) = waiting();
    let before = s.mailbox.messages.len();
    renamed(&mut s, account);
    let mb = &s.mailbox;
    assert_eq!(mb.messages.len(), before, "no message lost");
    assert!(mb.folder(archive).is_none());
    assert_eq!(mb.folder_of_kind(account, FolderKind::Archive), Some(other));
    assert_eq!(mb.folder(other).unwrap().server.as_ref().unwrap().id, "F5");
    assert_eq!(mb.message(a).unwrap().folder, other);
    // Nothing is made, renamed, moved or deleted on the server; the mail goes to its folder.
    let request = ews_mail_request(&s, account, false).unwrap();
    assert!(request.changes.is_empty(), "{:?}", request.changes);
    assert!(matches!(request.messages.as_slice(), [MessageChange::Move { id, to, to_folder: None, .. }] if id == "A1" && to == "F5"));
    // The same list again changes nothing.
    renamed(&mut s, account);
    assert_eq!(s.mailbox.folder_of_kind(account, FolderKind::Archive), Some(other));
    assert_eq!(ews_mail_request(&s, account, false).unwrap().messages.len(), 1);
}

#[test]
fn all_that_named_the_archive_that_went_names_the_one_there_is() {
    let (mut s, account, a, archive, other) = waiting();
    // (Folders in it: one made here, and one of the server's put there.)
    let made = s.run("folder.new", &json!({"name": "2026", "parent": archive})).unwrap()["id"].as_u64().unwrap();
    s.view.folder = archive;
    let mb = &mut s.mailbox;
    mb.folder_mut(archive).unwrap().favorite = true;
    mb.rules.push(mailcraft_model::Rule { actions: vec![Action::MoveTo(archive), Action::CopyTo(archive)], ..Default::default() });
    mb.search_favorites.push(SearchFavorite { folder: archive, name: "Old".into(), query: "old".into(), ..Default::default() });
    mb.favorites_from_server.push(ServerFavorites { account, folders: vec![archive] });
    let elsewhere = mb.messages.values().find(|m| m.account == account && m.id != a).map(|m| m.id).unwrap();
    // (A snooze holds only in the Snoozed folder.)
    let snoozed = mb.ensure_snoozed_folder(account, "Snoozed").unwrap();
    let m = mb.message_mut(elsewhere).unwrap();
    m.folder = snoozed;
    m.snooze = Some(Snooze { from: archive, until: i64::MAX, after_id: Id::MAX, ..Default::default() });
    m.rules_waiting = Some(Box::new(RulesWaiting { folder: archive, ..Default::default() }));
    m.server.as_mut().unwrap().refused_move = Some(archive);
    let (m_snooze, m_rules) = (m.snooze, m.rules_waiting.clone());
    let mut kept = mb.message(a).cloned().unwrap();
    kept.folder = archive;
    (kept.snooze, kept.rules_waiting) = (m_snooze, m_rules);
    kept.server.as_mut().unwrap().refused_move = Some(archive);
    mb.queued.push(Queued::DeleteMessage { account, id: "gone".into(), kept: Some(Box::new(kept)), draft: None });
    mb.queued.push(Queued::PlaceMessage { account, message: a, marker: "m".into(), copy: false, from: Some(archive), tries: 0, stored: false });
    mb.pending.push(Pending::Move { account: 1, message: a, from: "INBOX".into(), uid: 7, synced: None, to: archive });

    renamed(&mut s, account);

    assert_eq!(s.view.folder, other);
    let mb = &s.mailbox;
    assert_eq!(mb.folder(made).unwrap().parent, Some(other));
    assert!(mb.folder(other).unwrap().favorite);
    assert!(mb.rules.iter().any(|r| r.actions == [Action::MoveTo(other), Action::CopyTo(other)]));
    assert!(mb.search_favorites.iter().any(|f| f.folder == other));
    assert_eq!(mb.favorites_from_server[0].folders, [other]);
    let m = mb.message(elsewhere).unwrap();
    assert_eq!((m.snooze.unwrap().from, m.rules_waiting.as_ref().unwrap().folder), (other, other));
    assert_eq!(m.server.as_ref().unwrap().refused_move, Some(other));
    assert!(mb.queued.iter().any(|q| matches!(q, Queued::DeleteMessage { kept: Some(kept), .. } if kept.folder == other)));
    assert!(mb.queued.iter().any(|q| matches!(q, Queued::PlaceMessage { from: Some(from), .. } if *from == other)));
    assert!(mb.pending.iter().any(|p| matches!(p, Pending::Move { to, .. } if *to == other)));
    // Nothing anywhere in the mailbox says the id that went.
    let written = serde_json::to_value(mb).unwrap();
    fn says(v: &serde_json::Value, id: Id) -> bool {
        match v {
            serde_json::Value::Number(n) => n.as_u64() == Some(id),
            serde_json::Value::Array(list) => list.iter().any(|v| says(v, id)),
            serde_json::Value::Object(map) => map.values().any(|v| says(v, id)),
            _ => false,
        }
    }
    assert!(!says(&written, archive));
    // The folder made here goes up into the server's folder.
    let request = ews_mail_request(&s, account, false).unwrap();
    assert!(
        request
            .changes
            .iter()
            .any(|c| matches!(c, FolderChange::Create { folder, parent, parent_folder: None, .. } if *folder == made && parent == "F5")),
        "{:?}",
        request.changes
    );
}

#[test]
fn an_undo_brings_back_nothing_that_names_the_archive_that_went() {
    let (mut s, account, a, archive, other) = waiting();
    let rule = json!({"name": "Old", "conditions": [{"type": "subjectContains", "value": "old"}], "actions": [{"type": "moveTo", "value": archive}]});
    s.run("rules.add", &rule).unwrap();
    let id = s.mailbox.rules.iter().find(|r| r.actions == [Action::MoveTo(archive)]).unwrap().id;
    s.run("rules.remove", &json!({"id": id})).unwrap();
    renamed(&mut s, account);
    let _ = s.run("edit.undo", &json!({}));
    assert!(!s.mailbox.rules.iter().any(|r| r.actions.contains(&Action::MoveTo(archive))));
    assert!(s.mailbox.folder(archive).is_none() && s.mailbox.message(a).unwrap().folder == other);
}

#[test]
fn an_answer_to_the_create_that_comes_after_the_join_makes_nothing() {
    let (mut s, account, a, archive, other) = waiting();
    let change = ews_mail_request(&s, account, false).unwrap().changes.remove(0);
    renamed(&mut s, account);
    for outcome in
        [ChangeOutcome::Refused { why: "a folder of that name is there already".into() }, ChangeOutcome::Done { folder: folder_at("F9", "Archive") }]
    {
        let done = FolderChangeDone { change: change.clone(), outcome };
        took(&mut s, account, EwsMailResult { changes: vec![done], partial: true, ..piece(account) });
    }
    assert!(s.mailbox.folder(archive).is_none());
    assert_eq!(s.mailbox.message(a).unwrap().folder, other);
    assert_eq!(s.mailbox.folders.iter().filter(|f| f.account == account && f.name == "Archive").count(), 1);
}

#[test]
fn an_empty_archive_waits_for_nothing_and_joins_only_once_mail_is_in_it() {
    let (mut s, account, a, _) = setup();
    let archive = s.mailbox.folder_of_kind(account, FolderKind::Archive).unwrap();
    renamed(&mut s, account);
    assert_eq!(s.mailbox.folder_of_kind(account, FolderKind::Archive), Some(archive));
    assert!(ews_mail_request(&s, account, false).unwrap().changes.is_empty());
    s.run("mail.move", &json!({"ids": [a], "folder": archive})).unwrap();
    // (A delta that doesn't bring the folder says nothing of it; the list read from its start does.)
    list(&mut s, account, Vec::new());
    apart(&s, account, a, archive);
    renamed(&mut s, account);
    assert_eq!(s.mailbox.folder_of_kind(account, FolderKind::Archive), s.mailbox.folder_by_server(account, "F5"));
}

#[test]
fn a_folder_that_may_be_another_is_never_joined() {
    // One whose name on the server isn't the one shown here (a space after it, say).
    let (mut s, account, a, archive, _) = waiting();
    list(&mut s, account, vec![GraphFolder { name_cleaned: true, ..folder_at("F5", "Archive") }]);
    apart(&s, account, a, archive);
    // One the list brings twice, not the same both times.
    let odd = || GraphFolder { name_cleaned: true, ..folder_at("F5", "Archive") };
    for twice in [vec![odd(), folder_at("F5", "Elsewhere")], vec![odd(), folder_at("F5", "Archive")], vec![folder_at("F5", "Archive"), odd()]] {
        let (mut s, account, a, archive, _) = waiting();
        list(&mut s, account, twice);
        apart(&s, account, a, archive);
    }
    // One in another folder, or in one that isn't known here.
    for parent in ["F1", "nowhere"] {
        let (mut s, account, a, archive, _) = waiting();
        list(&mut s, account, vec![GraphFolder { parent: parent.into(), ..folder_at("F5", "Archive") }]);
        apart(&s, account, a, archive);
    }
    // Two of the name.
    let (mut s, account, a, archive, _) = waiting();
    list(&mut s, account, vec![folder_at("F5", "Other"), folder_at("F7", "Third")]);
    list(&mut s, account, vec![folder_at("F5", "Archive"), folder_at("F7", "ARCHIVE")]);
    apart(&s, account, a, archive);
    // One of the server's own folders.
    let (mut s, account, a, archive, _) = waiting();
    list(&mut s, account, vec![GraphFolder { well_known: true, ..folder_at("F5", "Archive") }]);
    apart(&s, account, a, archive);
    // The Snoozed folder: it would be one no more, and what is snoozed in it would never come back.
    let (mut s, account, a, archive, other) = waiting();
    s.mailbox.account_mut(account).unwrap().snoozed_folder = Some(other);
    renamed(&mut s, account);
    apart(&s, account, a, archive);
    assert_eq!(s.mailbox.snoozed_folder(account), Some(other));
    // One with a folder in it named as one in the Archive here.
    let (mut s, account, a, archive, _) = waiting();
    s.run("folder.new", &json!({"name": "2026", "parent": archive})).unwrap();
    list(&mut s, account, vec![folder_at("F5", "Archive"), GraphFolder { parent: "F5".into(), ..folder_at("F8", "2026") }]);
    apart(&s, account, a, archive);
    // One being renamed here.
    let (mut s, account, a, archive, other) = waiting();
    s.run("folder.rename", &json!({"id": other, "name": "Plans"})).unwrap();
    renamed(&mut s, account);
    apart(&s, account, a, archive);
}
