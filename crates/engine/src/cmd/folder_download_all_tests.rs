// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `folder.downloadAll` (#2915): what it takes, what it refuses, and that it is kept.

use mailcraft_model::sync::{FolderDelta, SyncResult};
use mailcraft_model::{Account, AccountKind, FolderKind, Id, ImapStatus, Mailbox, Message};
use serde_json::{Value, json};

use crate::Session;

fn session() -> (Session, Id, Id) {
    let mut s = Session::at(Mailbox::with_local_account("", ""), 1_800_000_000, 0);
    let account =
        s.mailbox.add_account(Account { name: "Work".into(), email: "ada@example.org".into(), kind: AccountKind::Imap, ..Default::default() });
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let f = s.mailbox.folder_mut(inbox).unwrap();
    (f.remote, f.limit_left_out) = ("INBOX".into(), 7);
    (s, account, inbox)
}

#[test]
fn it_lifts_the_limit_for_one_folder_and_puts_it_back() {
    let (mut s, account, inbox) = session();
    let asked = |s: &Session| {
        let request = super::account::sync_request(s, account).unwrap();
        request.folders.iter().filter(|f| f.all_mail).map(|f| f.id).collect::<Vec<_>>()
    };
    assert!(asked(&s).is_empty());
    assert_eq!(s.run("folder.downloadAll", &json!({"id": inbox})).unwrap(), json!({"id": inbox, "value": true, "leftOut": 7}));
    assert_eq!(asked(&s), [inbox]);
    s.run("folder.downloadAll", &json!({"id": inbox, "value": false})).unwrap();
    assert!(asked(&s).is_empty());
}

#[test]
fn it_refuses_a_folder_that_has_no_limit_and_junk() {
    let (mut s, account, inbox) = session();
    let local = s.mailbox.accounts.iter().find(|a| a.id != account).unwrap().id;
    let local_inbox = s.mailbox.folder_of_kind(local, FolderKind::Inbox).unwrap();
    for params in [json!({"id": local_inbox}), json!({"id": 999_999}), json!({"id": "x"}), json!({"id": inbox, "value": "yes"})] {
        assert!(s.run("folder.downloadAll", &params).is_err(), "{params}");
    }
    assert!(s.mailbox.folders.iter().all(|f| !f.all_mail));
}

#[test]
fn it_is_kept_in_the_file_and_undoing_something_else_leaves_it() {
    let (mut s, _, inbox) = session();
    // (An Inbox starts as a favourite.)
    s.run("folder.favorite", &json!({"id": inbox, "value": false})).unwrap();
    s.run("folder.downloadAll", &json!({"id": inbox})).unwrap();
    s.run("edit.undo", &json!({})).unwrap();
    let f = s.mailbox.folder(inbox).unwrap();
    assert_eq!((f.favorite, f.all_mail, f.limit_left_out), (true, true, 7));
    let mut saved: Value = serde_json::to_value(f).unwrap();
    assert_eq!((saved["allMail"].clone(), saved["limitLeftOut"].clone()), (json!(true), json!(7)));
    assert_eq!(&serde_json::from_value::<mailcraft_model::Folder>(saved.clone()).unwrap(), f);
    // Something else in their place reads as nothing said, and the folder is kept.
    (saved["allMail"], saved["limitLeftOut"]) = (json!("yes"), json!(-1));
    let read: mailcraft_model::Folder = serde_json::from_value(saved).unwrap();
    assert_eq!((read.id, read.all_mail, read.limit_left_out), (inbox, false, 0));
}

/// A run that stops partway says only of what it brought that it is here: the rest is still on
/// the server.
#[test]
fn a_piece_of_a_download_lowers_the_count_by_what_it_brought() {
    let (mut s, account, inbox) = session();
    let f = s.mailbox.folder_mut(inbox).unwrap();
    (f.uid_validity, f.uid_from, f.uid_seen, f.uid_gaps) = (1, 50, 90, vec![(70, 72)]);
    // Two from below what was read, one from a gap above it, and one that is new.
    let new = [10, 45, 71, 91].map(|uid| Message { uid, message_id: format!("{uid}@example.org"), ..Default::default() }).to_vec();
    let delta =
        FolderDelta { id: Some(inbox), remote: "INBOX".into(), kind: FolderKind::Inbox, uid_validity: 1, uid_seen: 90, new, ..Default::default() };
    super::account::apply_sync(&mut s, SyncResult { account, folders: vec![delta], ..Default::default() }).unwrap();
    assert_eq!((s.mailbox.count(inbox), s.mailbox.folder(inbox).unwrap().limit_left_out), (4, 4));
}

/// A folder last read by a version that didn't count what the limit left out is read once more,
/// though nothing changed in it; one the limit left nothing out of isn't.
#[test]
fn a_status_kept_without_the_count_does_not_pass_a_folder_over() {
    let (mut s, account, inbox) = session();
    let mut passes = |messages: u32, limit: u32, left_out_counted: bool| {
        let status = ImapStatus { messages, limit, at: 1_800_000_000, left_out_counted, ..Default::default() };
        s.mailbox.folder_mut(inbox).unwrap().imap_status = Some(status);
        let request = super::account::sync_request(&s, account).unwrap();
        request.folders.iter().find(|f| f.id == inbox).unwrap().status.is_some()
    };
    assert!(!passes(900, 500, false));
    assert!(passes(900, 500, true));
    assert!(passes(500, 500, false));
    assert!(passes(900, 0, false));
    let old: ImapStatus = serde_json::from_value(json!({"messages": 900, "limit": 500, "at": 5})).unwrap();
    assert!(old.misses_left_out());
}

/// An account that isn't an IMAP account any more has no server a search could have missed.
#[test]
fn only_imap_folders_count_as_not_searched() {
    let (mut s, account, inbox) = session();
    s.run("folder.select", &json!({"folder": inbox})).unwrap();
    s.run("view.search", &json!({"query": "word", "scope": "everywhere"})).unwrap();
    s.rows();
    assert_eq!(s.left_on_server_in_view(), 7);
    s.run("account.edit", &json!({"id": account, "kind": "local", "incoming": null, "outgoing": null, "auth": "password"})).unwrap();
    assert_eq!(s.mailbox.account(account).unwrap().kind, AccountKind::Local);
    s.rows();
    assert_eq!(s.left_on_server_in_view(), 0);
}
