// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! `folder.downloadAll` (#2915): what it takes, what it refuses, and that it is kept.

use mailcraft_model::{Account, AccountKind, FolderKind, Id, Mailbox};
use serde_json::{Value, json};

use crate::Session;

fn session() -> (Session, Id, Id) {
    let mut s = Session::at(Mailbox::with_local_account("", ""), 1_800_000_000, 0);
    let account = s.mailbox.add_account(Account { name: "Work".into(), kind: AccountKind::Imap, ..Default::default() });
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
