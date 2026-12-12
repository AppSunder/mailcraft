// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Other users' shared IMAP folders that an earlier version kept side by side at the top of the
//! account (`INBOX (2)`, `Archiv (2)`) go to their place in the server's tree at the next run:
//! moved, given back the server's name, never made twice.
use mailcraft_model::sync::{FolderDelta, ListedFolder, SyncResult};
use mailcraft_model::{Address, FolderKind, Id, Message};
use mailcraft_time::{Date, DateTime};
use serde_json::json;

use crate::*;

fn now() -> i64 {
    DateTime::new(Date::new(2026, 10, 14).unwrap(), 16, 0, 0).unwrap().to_timestamp(0)
}

fn listed(remote: &str, kind: FolderKind, parent: &str, name: &str) -> ListedFolder {
    ListedFolder { remote: remote.into(), kind, parent: parent.into(), name: name.into(), holds_only: false, theirs: false }
}

/// A level the listing made to hold others' folders ([`ListedFolder::holds_only`]).
fn holder(remote: &str, parent: &str, name: &str) -> ListedFolder {
    ListedFolder { holds_only: true, ..listed(remote, FolderKind::Custom, parent, name) }
}

fn delta(remote: &str, kind: FolderKind) -> FolderDelta {
    FolderDelta { remote: remote.into(), kind, uid_validity: 7, complete: true, ..Default::default() }
}

/// The account's folders that follow the server, as (path, parent's path, name).
fn tree(s: &Session, account: Id) -> Vec<(String, String, String)> {
    let folders: Vec<_> = s.mailbox.folders.iter().filter(|f| f.account == account && !f.remote.is_empty()).collect();
    let path = |id: Option<Id>| id.and_then(|id| folders.iter().find(|f| f.id == id)).map(|f| f.remote.clone()).unwrap_or_default();
    let mut out: Vec<_> = folders.iter().map(|f| (f.remote.clone(), path(f.parent), f.name.clone())).collect();
    out.sort();
    out
}

#[test]
fn shared_folders_kept_flat_move_into_their_tree() {
    let mut s = Session::at(sample::mailbox(now(), 0), now(), 0);
    let added = s.run("account.add", &json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}})).unwrap();
    let a = added["id"].as_u64().unwrap();
    let carol = "shared/carol@example.org";
    // What an earlier version made of the listing: the account's own folders, and the others'
    // named by their last part at the top, numbered where that was taken.
    let old = SyncResult {
        account: a,
        listed: vec![listed("INBOX", FolderKind::Inbox, "", "INBOX"), listed("Archiv", FolderKind::Custom, "", "Archiv")],
        folders: vec![
            delta("INBOX", FolderKind::Inbox),
            delta("Archiv", FolderKind::Custom),
            delta(&format!("{carol}/INBOX"), FolderKind::Custom),
            delta(&format!("{carol}/Archiv"), FolderKind::Custom),
            delta("shared/dave@example.org/INBOX", FolderKind::Custom),
        ],
        ..Default::default()
    };
    cmd::account::apply_sync(&mut s, old).unwrap();
    let flat = tree(&s, a);
    let at_top: Vec<&str> =
        flat.iter().filter(|(remote, parent, _)| remote.starts_with("shared/") && parent.is_empty()).map(|f| f.2.as_str()).collect();
    assert_eq!(at_top.len(), 3, "{flat:?}");
    assert!(at_top.iter().any(|name| name.ends_with(')')), "{flat:?}");
    let ids_before: Vec<Id> = s.mailbox.folders.iter().filter(|f| f.account == a && f.remote.starts_with("shared/")).map(|f| f.id).collect();

    // The next run lists them in their tree, with the folders above them.
    let new = vec![
        listed("INBOX", FolderKind::Inbox, "", "INBOX"),
        listed("Archiv", FolderKind::Custom, "", "Archiv"),
        listed("shared", FolderKind::Custom, "", "shared"),
        listed(carol, FolderKind::Custom, "shared", "carol@example.org"),
        listed(&format!("{carol}/INBOX"), FolderKind::Custom, carol, "INBOX"),
        listed(&format!("{carol}/Archiv"), FolderKind::Custom, carol, "Archiv"),
        listed("shared/dave@example.org", FolderKind::Custom, "shared", "dave@example.org"),
        listed("shared/dave@example.org/INBOX", FolderKind::Custom, "shared/dave@example.org", "INBOX"),
    ];
    cmd::account::apply_sync(&mut s, SyncResult { account: a, listed: new.clone(), partial: true, ..Default::default() }).unwrap();
    let shared: Vec<(String, String, String)> = tree(&s, a).into_iter().filter(|f| f.0.starts_with("shared")).collect();
    let want = |r: &str, p: &str, n: &str| (r.to_string(), p.to_string(), n.to_string());
    assert_eq!(
        shared,
        [
            want("shared", "", "shared"),
            want(carol, "shared", "carol@example.org"),
            want(&format!("{carol}/Archiv"), carol, "Archiv"),
            want(&format!("{carol}/INBOX"), carol, "INBOX"),
            want("shared/dave@example.org", "shared", "dave@example.org"),
            want("shared/dave@example.org/INBOX", "shared/dave@example.org", "INBOX"),
        ]
    );
    // The same folders, moved: none made twice.
    for id in ids_before {
        assert!(s.mailbox.folder(id).is_some_and(|f| f.parent.is_some()), "{id}");
    }
    // The account's own stay as they are.
    let own: Vec<_> = tree(&s, a).into_iter().filter(|f| !f.0.starts_with("shared")).collect();
    assert_eq!(own.iter().find(|f| f.0 == "Archiv").map(|f| (f.1.as_str(), f.2.as_str())), Some(("", "Archiv")));
    let inbox = s.mailbox.folders.iter().filter(|f| f.account == a && f.kind == FolderKind::Inbox).map(|f| f.remote.as_str()).collect::<Vec<_>>();
    assert_eq!(inbox, ["INBOX"]);

    // Said again, as every run says it: nothing changes.
    let folders = s.mailbox.folders.clone();
    cmd::account::apply_sync(&mut s, SyncResult { account: a, listed: new, partial: true, ..Default::default() }).unwrap();
    assert_eq!(s.mailbox.folders, folders);
}

fn sent_copy(uid: u32) -> Message {
    Message {
        uid,
        from: Address::new("Ada", "ada@example.org"),
        subject: format!("Sent {uid}"),
        message_id: format!("{uid}.sent@example.org"),
        date: 1_700_000_000,
        ..Default::default()
    }
}

/// An account whose Sent Items and Deleted Items an earlier version tied to Carol's shared
/// `\Sent` and `\Trash`, with a message in each (#1863). Returns the session, the account,
/// and the ids of those two folders.
fn tied_to_carol(own: bool) -> (Session, Id, Id, Id) {
    let mut s = Session::at(sample::mailbox(now(), 0), now(), 0);
    let added = s.run("account.add", &json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}})).unwrap();
    let a = added["id"].as_u64().unwrap();
    let carol = "shared/carol@example.org";
    let mut listing = vec![
        listed("INBOX", FolderKind::Inbox, "", "INBOX"),
        listed(&format!("{carol}/Sent"), FolderKind::Sent, "", &format!("{carol}/Sent")),
        listed(&format!("{carol}/Trash"), FolderKind::Deleted, "", &format!("{carol}/Trash")),
    ];
    let mut folders = vec![
        delta("INBOX", FolderKind::Inbox),
        FolderDelta { new: vec![sent_copy(1)], uid_seen: 1, ..delta(&format!("{carol}/Sent"), FolderKind::Sent) },
        FolderDelta { new: vec![sent_copy(2)], uid_seen: 2, ..delta(&format!("{carol}/Trash"), FolderKind::Deleted) },
    ];
    if own {
        listing.push(listed("Sent", FolderKind::Custom, "", "Sent"));
        folders.push(delta("Sent", FolderKind::Custom));
    }
    cmd::account::apply_sync(&mut s, SyncResult { account: a, listed: listing, folders, ..Default::default() }).unwrap();
    let of = |s: &Session, kind| s.mailbox.folder_of_kind(a, kind).unwrap();
    let (sent, deleted) = (of(&s, FolderKind::Sent), of(&s, FolderKind::Deleted));
    assert_eq!(s.mailbox.folder(sent).map(|f| f.remote.as_str()), Some("shared/carol@example.org/Sent"));
    assert_eq!(s.mailbox.folder(deleted).map(|f| f.remote.as_str()), Some("shared/carol@example.org/Trash"));
    (s, a, sent, deleted)
}

/// What the next run lists of that account: Carol's folders in her tree, as ordinary ones.
fn listing_now(own: bool) -> Vec<ListedFolder> {
    let carol = "shared/carol@example.org";
    let mut out = vec![
        listed("INBOX", FolderKind::Inbox, "", "INBOX"),
        listed("shared", FolderKind::Custom, "", "shared"),
        listed(carol, FolderKind::Custom, "shared", "carol@example.org"),
        listed(&format!("{carol}/Sent"), FolderKind::Custom, carol, "Sent"),
        listed(&format!("{carol}/Trash"), FolderKind::Custom, carol, "Trash"),
    ];
    if own {
        out.push(listed("Sent", FolderKind::Sent, "", "Sent"));
    }
    out
}

/// A standard folder an earlier version tied to another user's mailbox gives its job up at the
/// next run (#1863): it stays, with its mail, as an ordinary folder in that mailbox's place in
/// the tree, and the job goes to the account's own mailbox's folder, or to a new empty one.
#[test]
fn a_standard_folder_tied_to_anothers_mailbox_gives_its_job_up() {
    let carol = "shared/carol@example.org";
    let (mut s, a, sent, deleted) = tied_to_carol(true);
    let own_sent = s.mailbox.folders.iter().find(|f| f.account == a && f.remote == "Sent").map(|f| f.id).unwrap();
    let mail_before: Vec<(Id, Id)> = s.mailbox.messages.values().filter(|m| m.account == a).map(|m| (m.id, m.folder)).collect();

    let now = listing_now(true);
    cmd::account::apply_sync(&mut s, SyncResult { account: a, listed: now.clone(), partial: true, ..Default::default() }).unwrap();
    // The folders that had the jobs follow Carol's mailboxes still, as ordinary folders in her tree,
    // under their names there.
    let shared: Vec<(String, String, String)> = tree(&s, a).into_iter().filter(|f| f.0.starts_with(carol)).collect();
    let want = |r: &str, p: &str, n: &str| (r.to_string(), p.to_string(), n.to_string());
    assert_eq!(
        shared,
        [want(carol, "shared", "carol@example.org"), want(&format!("{carol}/Sent"), carol, "Sent"), want(&format!("{carol}/Trash"), carol, "Trash")]
    );
    for id in [sent, deleted] {
        assert_eq!(s.mailbox.folder(id).map(|f| f.kind), Some(FolderKind::Custom));
    }
    // Sent Items is the folder of the account's own Sent; Deleted Items, which has no mailbox of
    // the account's own listed, is a new empty folder here, under its own name.
    assert_eq!(s.mailbox.folder_of_kind(a, FolderKind::Sent), Some(own_sent));
    let new_deleted = s.mailbox.folder_of_kind(a, FolderKind::Deleted).unwrap();
    assert!(new_deleted != deleted);
    assert_eq!(s.mailbox.folder(new_deleted).map(|f| (f.name.as_str(), f.remote.as_str(), f.parent)), Some(("Deleted Items", "", None)));
    // No message lost or moved.
    let mail_after: Vec<(Id, Id)> = s.mailbox.messages.values().filter(|m| m.account == a).map(|m| (m.id, m.folder)).collect();
    assert_eq!(mail_after, mail_before);
    // One folder of each kind still.
    for kind in FolderKind::STANDARD {
        assert_eq!(s.mailbox.folders.iter().filter(|f| f.account == a && f.kind == kind).count(), 1, "{kind:?}");
    }

    // Said again, as every run says it: nothing changes.
    let folders = s.mailbox.folders.clone();
    cmd::account::apply_sync(&mut s, SyncResult { account: a, listed: now, partial: true, ..Default::default() }).unwrap();
    assert_eq!(s.mailbox.folders, folders);
}

/// Without a mailbox of the account's own for the job, Sent Items is a new empty folder too; it
/// takes the account's own mailbox once the server lists one.
#[test]
fn without_an_own_mailbox_the_job_goes_to_a_new_folder() {
    let (mut s, a, sent, _) = tied_to_carol(false);
    cmd::account::apply_sync(&mut s, SyncResult { account: a, listed: listing_now(false), partial: true, ..Default::default() }).unwrap();
    let new_sent = s.mailbox.folder_of_kind(a, FolderKind::Sent).unwrap();
    assert!(new_sent != sent);
    assert_eq!(s.mailbox.folder(new_sent).map(|f| (f.name.as_str(), f.remote.as_str())), Some(("Sent Items", "")));
    assert!(s.mailbox.messages.values().any(|m| m.folder == sent));
    cmd::account::apply_sync(&mut s, SyncResult { account: a, listed: listing_now(true), partial: true, ..Default::default() }).unwrap();
    assert_eq!(s.mailbox.folder(new_sent).map(|f| f.remote.as_str()), Some("Sent"));
    assert_eq!(s.mailbox.folder_of_kind(a, FolderKind::Sent), Some(new_sent));
}

/// On a server whose own folders are under `INBOX.` (dot delimiter), the account's own Sent and
/// Trash are `INBOX.Sent` and `INBOX.Trash`, and their folders here are under the Inbox. A Sent
/// Items and Deleted Items an earlier version tied to Carol's `\Sent` and `\Trash` give their
/// jobs to those folders, which move to the top: never to a new empty folder that nothing would
/// ever tie, so that a message deleted would make a new mailbox on the server.
#[test]
fn own_folders_under_the_inbox_take_the_jobs_given_up() {
    let mut s = Session::at(sample::mailbox(now(), 0), now(), 0);
    let added = s.run("account.add", &json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}})).unwrap();
    let a = added["id"].as_u64().unwrap();
    let carol = "shared.carol";
    let (c_sent, c_trash) = (format!("{carol}.Sent"), format!("{carol}.Trash"));
    let old = SyncResult {
        account: a,
        listed: vec![
            listed("INBOX", FolderKind::Inbox, "", "INBOX"),
            listed("INBOX.Sent", FolderKind::Custom, "INBOX", "Sent"),
            listed("INBOX.Trash", FolderKind::Custom, "INBOX", "Trash"),
            listed(&c_sent, FolderKind::Sent, "", &c_sent),
            listed(&c_trash, FolderKind::Deleted, "", &c_trash),
        ],
        folders: vec![
            delta("INBOX", FolderKind::Inbox),
            FolderDelta { new: vec![sent_copy(3)], uid_seen: 3, ..delta("INBOX.Sent", FolderKind::Custom) },
            delta("INBOX.Trash", FolderKind::Custom),
            FolderDelta { new: vec![sent_copy(1)], uid_seen: 1, ..delta(&c_sent, FolderKind::Sent) },
            FolderDelta { new: vec![sent_copy(2)], uid_seen: 2, ..delta(&c_trash, FolderKind::Deleted) },
        ],
        ..Default::default()
    };
    cmd::account::apply_sync(&mut s, old).unwrap();
    let by_remote = |s: &Session, remote: &str| s.mailbox.folders.iter().find(|f| f.account == a && f.remote == remote).map(|f| f.id).unwrap();
    let (old_sent, old_deleted) = (by_remote(&s, &c_sent), by_remote(&s, &c_trash));
    assert_eq!(s.mailbox.folder_of_kind(a, FolderKind::Sent), Some(old_sent));
    assert_eq!(s.mailbox.folder_of_kind(a, FolderKind::Deleted), Some(old_deleted));
    let (own_sent, own_trash) = (by_remote(&s, "INBOX.Sent"), by_remote(&s, "INBOX.Trash"));
    let inbox = by_remote(&s, "INBOX");
    assert_eq!(s.mailbox.folder(own_sent).and_then(|f| f.parent), Some(inbox));
    let mail_before: Vec<(Id, Id)> = s.mailbox.messages.values().filter(|m| m.account == a).map(|m| (m.id, m.folder)).collect();

    let now = vec![
        listed("INBOX", FolderKind::Inbox, "", "INBOX"),
        listed("INBOX.Sent", FolderKind::Sent, "INBOX", "Sent"),
        listed("INBOX.Trash", FolderKind::Deleted, "INBOX", "Trash"),
        listed("shared", FolderKind::Custom, "", "shared"),
        listed(carol, FolderKind::Custom, "shared", "carol"),
        listed(&c_sent, FolderKind::Custom, carol, "Sent"),
        listed(&c_trash, FolderKind::Custom, carol, "Trash"),
    ];
    cmd::account::apply_sync(&mut s, SyncResult { account: a, listed: now.clone(), partial: true, ..Default::default() }).unwrap();
    // The jobs are the account's own mailboxes' folders', at the top.
    assert_eq!(s.mailbox.folder_of_kind(a, FolderKind::Sent), Some(own_sent));
    assert_eq!(s.mailbox.folder_of_kind(a, FolderKind::Deleted), Some(own_trash));
    for id in [own_sent, own_trash] {
        assert_eq!(s.mailbox.folder(id).map(|f| f.parent), Some(None), "{id}");
    }
    // Carol's are ordinary folders in her tree.
    for (id, remote) in [(old_sent, &c_sent), (old_deleted, &c_trash)] {
        let f = s.mailbox.folder(id).unwrap();
        assert_eq!((f.kind, f.remote.as_str()), (FolderKind::Custom, remote.as_str()));
        assert_eq!(f.parent.and_then(|p| s.mailbox.folder(p)).map(|p| p.remote.as_str()), Some(carol));
    }
    // No new folder made for a job, no message moved, one folder of each kind.
    assert!(!s.mailbox.folders.iter().any(|f| f.account == a && f.remote.is_empty() && matches!(f.kind, FolderKind::Sent | FolderKind::Deleted)));
    let mail_after: Vec<(Id, Id)> = s.mailbox.messages.values().filter(|m| m.account == a).map(|m| (m.id, m.folder)).collect();
    assert_eq!(mail_after, mail_before);
    for kind in FolderKind::STANDARD {
        assert_eq!(s.mailbox.folders.iter().filter(|f| f.account == a && f.kind == kind).count(), 1, "{kind:?}");
    }

    // Said again, as every run says it: nothing changes.
    let folders = s.mailbox.folders.clone();
    cmd::account::apply_sync(&mut s, SyncResult { account: a, listed: now, partial: true, ..Default::default() }).unwrap();
    assert_eq!(s.mailbox.folders, folders);
}

/// As above, the account's own folders under the Inbox, named as the standard folders are:
/// `INBOX.Sent Items` and `INBOX.Deleted Items`. Their names are taken at the top by the very
/// folders giving their jobs up, which step aside on their way into Carol's tree: the jobs go to
/// the folders the server follows, never to a new empty folder with no mailbox behind it.
#[test]
fn own_folders_named_as_the_standard_ones_take_the_jobs_given_up() {
    let mut s = Session::at(sample::mailbox(now(), 0), now(), 0);
    let added = s.run("account.add", &json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}})).unwrap();
    let a = added["id"].as_u64().unwrap();
    let carol = "shared.carol";
    let (c_sent, c_trash) = (format!("{carol}.Sent Items"), format!("{carol}.Deleted Items"));
    let (o_sent, o_trash) = ("INBOX.Sent Items", "INBOX.Deleted Items");
    let old = SyncResult {
        account: a,
        listed: vec![
            listed("INBOX", FolderKind::Inbox, "", "INBOX"),
            listed(o_sent, FolderKind::Custom, "INBOX", "Sent Items"),
            listed(o_trash, FolderKind::Custom, "INBOX", "Deleted Items"),
            listed(&c_sent, FolderKind::Sent, "", &c_sent),
            listed(&c_trash, FolderKind::Deleted, "", &c_trash),
        ],
        folders: vec![
            delta("INBOX", FolderKind::Inbox),
            FolderDelta { new: vec![sent_copy(3)], uid_seen: 3, ..delta(o_sent, FolderKind::Custom) },
            FolderDelta { new: vec![sent_copy(4)], uid_seen: 4, ..delta(o_trash, FolderKind::Custom) },
            FolderDelta { new: vec![sent_copy(1)], uid_seen: 1, ..delta(&c_sent, FolderKind::Sent) },
            FolderDelta { new: vec![sent_copy(2)], uid_seen: 2, ..delta(&c_trash, FolderKind::Deleted) },
        ],
        ..Default::default()
    };
    cmd::account::apply_sync(&mut s, old).unwrap();
    let by_remote = |s: &Session, remote: &str| s.mailbox.folders.iter().find(|f| f.account == a && f.remote == remote).map(|f| f.id).unwrap();
    let (old_sent, old_deleted) = (by_remote(&s, &c_sent), by_remote(&s, &c_trash));
    assert_eq!(s.mailbox.folder_of_kind(a, FolderKind::Sent), Some(old_sent));
    assert_eq!(s.mailbox.folder_of_kind(a, FolderKind::Deleted), Some(old_deleted));
    let (own_sent, own_trash) = (by_remote(&s, o_sent), by_remote(&s, o_trash));
    let inbox = by_remote(&s, "INBOX");
    for (id, name) in [(own_sent, "Sent Items"), (own_trash, "Deleted Items")] {
        let f = s.mailbox.folder(id).unwrap();
        assert_eq!((f.parent, f.name.as_str()), (Some(inbox), name));
    }
    let names_at_top =
        |s: &Session| -> Vec<String> { s.mailbox.folders.iter().filter(|f| f.account == a && f.parent.is_none()).map(|f| f.name.clone()).collect() };
    assert!(names_at_top(&s).iter().any(|n| n == "Sent Items"), "{:?}", names_at_top(&s));
    let mail_before: Vec<(Id, Id)> = s.mailbox.messages.values().filter(|m| m.account == a).map(|m| (m.id, m.folder)).collect();
    let folders_before = s.mailbox.folders.iter().filter(|f| f.account == a).count();

    let now = vec![
        listed("INBOX", FolderKind::Inbox, "", "INBOX"),
        listed(o_sent, FolderKind::Sent, "INBOX", "Sent Items"),
        listed(o_trash, FolderKind::Deleted, "INBOX", "Deleted Items"),
        listed("shared", FolderKind::Custom, "", "shared"),
        listed(carol, FolderKind::Custom, "shared", "carol"),
        listed(&c_sent, FolderKind::Custom, carol, "Sent Items"),
        listed(&c_trash, FolderKind::Custom, carol, "Deleted Items"),
    ];
    cmd::account::apply_sync(&mut s, SyncResult { account: a, listed: now.clone(), partial: true, ..Default::default() }).unwrap();
    // The jobs are the folders the server follows for the account's own mailboxes, at the top
    // under their own names.
    assert_eq!(s.mailbox.folder_of_kind(a, FolderKind::Sent), Some(own_sent));
    assert_eq!(s.mailbox.folder_of_kind(a, FolderKind::Deleted), Some(own_trash));
    for (id, remote, name) in [(own_sent, o_sent, "Sent Items"), (own_trash, o_trash, "Deleted Items")] {
        let f = s.mailbox.folder(id).unwrap();
        assert_eq!((f.parent, f.remote.as_str(), f.name.as_str()), (None, remote, name), "{id}");
    }
    // Carol's are ordinary folders in her tree, under the server's names there.
    for (id, remote, name) in [(old_sent, &c_sent, "Sent Items"), (old_deleted, &c_trash, "Deleted Items")] {
        let f = s.mailbox.folder(id).unwrap();
        assert_eq!((f.kind, f.remote.as_str(), f.name.as_str()), (FolderKind::Custom, remote.as_str(), name));
        assert_eq!(f.parent.and_then(|p| s.mailbox.folder(p)).map(|p| p.remote.as_str()), Some(carol));
    }
    // No empty folder made for a job (only Carol's two holder folders are new), no message
    // moved, one folder of each kind.
    assert!(!s.mailbox.folders.iter().any(|f| f.account == a && f.remote.is_empty() && matches!(f.kind, FolderKind::Sent | FolderKind::Deleted)));
    assert_eq!(s.mailbox.folders.iter().filter(|f| f.account == a).count(), folders_before + 2);
    let mail_after: Vec<(Id, Id)> = s.mailbox.messages.values().filter(|m| m.account == a).map(|m| (m.id, m.folder)).collect();
    assert_eq!(mail_after, mail_before);
    for kind in FolderKind::STANDARD {
        assert_eq!(s.mailbox.folders.iter().filter(|f| f.account == a && f.kind == kind).count(), 1, "{kind:?}");
    }

    // Said again, as every run says it: nothing changes.
    let folders = s.mailbox.folders.clone();
    cmd::account::apply_sync(&mut s, SyncResult { account: a, listed: now, partial: true, ..Default::default() }).unwrap();
    assert_eq!(s.mailbox.folders, folders);
}

/// A folder that only holds others' folders (`shared`, `shared/carol`: the server lists them as no
/// mailbox, or not at all) takes no mail and no new folder (#1863 review): a move, a copy, a new
/// folder or a folder of this computer's moved into it is refused at once, with the mailbox as it
/// was and nothing waiting for the server, which would refuse it at every Send/Receive. The
/// folders inside it take all of that as any other, and a level that becomes a mailbox of its own
/// takes mail from then on.
#[test]
fn a_folder_that_only_holds_others_takes_no_mail_and_no_new_folder() {
    let mut s = Session::at(sample::mailbox(now(), 0), now(), 0);
    let added = s.run("account.add", &json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}})).unwrap();
    let a = added["id"].as_u64().unwrap();
    let carol = "shared/carol@example.org";
    let carol_inbox = format!("{carol}/INBOX");
    let listing = vec![
        listed("INBOX", FolderKind::Inbox, "", "INBOX"),
        holder("shared", "", "shared"),
        holder(carol, "shared", "carol@example.org"),
        listed(&carol_inbox, FolderKind::Custom, carol, "INBOX"),
    ];
    let folders = vec![
        FolderDelta { new: vec![sent_copy(1)], uid_seen: 1, ..delta("INBOX", FolderKind::Inbox) },
        FolderDelta { new: vec![sent_copy(2)], uid_seen: 2, ..delta(&carol_inbox, FolderKind::Custom) },
    ];
    cmd::account::apply_sync(&mut s, SyncResult { account: a, listed: listing.clone(), folders, ..Default::default() }).unwrap();
    let by_remote = |s: &Session, remote: &str| s.mailbox.folders.iter().find(|f| f.account == a && f.remote == remote).map(|f| f.id).unwrap();
    let (shared, holds_carol, theirs) = (by_remote(&s, "shared"), by_remote(&s, carol), by_remote(&s, &carol_inbox));
    let held = |s: &Session, id: Id| s.mailbox.folder(id).is_some_and(|f| f.holds_only);
    assert!(held(&s, shared) && held(&s, holds_carol) && !held(&s, theirs));
    assert_eq!(s.mailbox.folder(theirs).and_then(|f| f.parent), Some(holds_carol), "the listed folder still lies in its holder");
    let inbox = s.mailbox.folder_of_kind(a, FolderKind::Inbox).unwrap();
    let mail = s.mailbox.messages.values().find(|m| m.account == a && m.folder == inbox).map(|m| m.id).unwrap();
    let local = s.run("folder.new", &json!({"account": a, "name": "Local", "parent": null})).unwrap()["id"].as_u64().unwrap();
    let (folders_before, pending_before) = (s.mailbox.folders.clone(), s.mailbox.pending.clone());

    for into in [shared, holds_carol] {
        let refused = [
            s.run("mail.move", &json!({"ids": [mail], "folder": into})),
            s.run("mail.copy", &json!({"ids": [mail], "folder": into})),
            s.run("folder.new", &json!({"name": "New", "parent": into})),
            s.run("folder.move", &json!({"id": local, "parent": into})),
        ];
        for (n, said) in refused.into_iter().enumerate() {
            let said = said.expect_err("refused").to_string();
            assert!(said.contains(mailcraft_model::HOLDS_ONLY), "{n}: {said}");
        }
        assert_eq!(s.mailbox.message(mail).map(|m| m.folder), Some(inbox), "the message is where it was");
        assert_eq!(s.mailbox.folders, folders_before, "no folder made or moved");
        assert_eq!(s.mailbox.pending, pending_before, "nothing waits for the server");
    }

    // The folder inside it takes them as any other.
    s.run("folder.new", &json!({"name": "Team", "parent": theirs})).unwrap();
    s.run("mail.move", &json!({"ids": [mail], "folder": theirs})).unwrap();
    assert_eq!(s.mailbox.message(mail).map(|m| m.folder), Some(theirs));

    // A level the server lists as a mailbox of its own from now on takes mail.
    let mut now_a_mailbox = listing;
    if let Some(f) = now_a_mailbox.iter_mut().find(|f| f.remote == carol) {
        f.holds_only = false;
    }
    cmd::account::apply_sync(&mut s, SyncResult { account: a, listed: now_a_mailbox, ..Default::default() }).unwrap();
    assert!(!held(&s, holds_carol) && held(&s, shared));
    s.run("mail.move", &json!({"ids": [mail], "folder": holds_carol})).unwrap();
    assert_eq!(s.mailbox.message(mail).map(|m| m.folder), Some(holds_carol));
}

#[test]
fn a_wide_legacy_gmail_label_tree_moves_under_its_grouping_folder() {
    let mut s = Session::at(sample::mailbox(now(), 0), now(), 0);
    let added = s.run("account.add", &json!({"email": "ada@example.org", "incoming": {"host": "imap.gmail.com"}})).unwrap();
    let a = added["id"].as_u64().unwrap();
    let remote = "Home/Finances";
    let old = [listed(remote, FolderKind::Custom, "", "Finances")];
    let children = (0..mailcraft_model::MAX_FOLDER_DEPTH + 4).map(|n| {
        let name = format!("Year {n}");
        listed(&format!("{remote}/{name}"), FolderKind::Custom, remote, &name)
    });
    let mut listing: Vec<_> = old.into_iter().chain(children).collect();
    cmd::account::apply_sync(&mut s, SyncResult { account: a, listed: listing.clone(), listed_all: true, ..Default::default() }).unwrap();
    let id = s.mailbox.folders.iter().find(|f| f.account == a && f.remote == remote).unwrap().id;
    let before = s.mailbox.subtree(id);
    assert!(s.mailbox.folder(id).unwrap().parent.is_none());
    assert!(before.len() > mailcraft_model::MAX_FOLDER_DEPTH);

    listing[0].parent = "Home".into();
    listing.push(holder("Home", "", "Home"));
    cmd::account::apply_sync(&mut s, SyncResult { account: a, listed: listing, listed_all: true, ..Default::default() }).unwrap();
    assert_eq!(s.mailbox.folder_path(id), "Home/Finances");
    assert_eq!(s.mailbox.subtree(id), before);
    assert!(s.mailbox.subtree(id).iter().all(|&child| s.mailbox.depth(child) <= 3));
    let home = s.mailbox.folder(s.mailbox.folder(id).unwrap().parent.unwrap()).unwrap();
    assert!(home.holds_only && !home.unlisted);

    let mut deepest = None;
    for level in 1..mailcraft_model::MAX_FOLDER_DEPTH {
        deepest = Some(s.mailbox.add_folder(a, deepest, &format!("Level {level}")).unwrap());
    }
    assert!(s.mailbox.move_folder(id, deepest).unwrap_err().to_string().contains("nested too deeply"));
    assert_eq!(s.mailbox.folder_path(id), "Home/Finances");
}

#[test]
fn a_deleted_gmail_label_with_cached_mail_stays_unlisted_under_its_name() {
    let mut s = Session::at(sample::mailbox(now(), 0), now(), 0);
    let added = s.run("account.add", &json!({"email": "ada@example.org", "incoming": {"host": "imap.gmail.com"}})).unwrap();
    let a = added["id"].as_u64().unwrap();
    let parent = listed("Home", FolderKind::Custom, "", "Home");
    let child = listed("Home/Finances", FolderKind::Custom, "Home", "Finances");
    let listed = vec![parent.clone(), child.clone()];
    let folders = vec![FolderDelta { new: vec![sent_copy(1)], uid_seen: 1, ..delta("Home", FolderKind::Custom) }];
    cmd::account::apply_sync(&mut s, SyncResult { account: a, listed, listed_all: true, folders, ..Default::default() }).unwrap();
    let id = s.mailbox.folders.iter().find(|f| f.account == a && f.remote == "Home").unwrap().id;
    let mail = s.mailbox.messages_in(id).next().unwrap().id;

    let only_child = vec![holder("Home", "", "Home"), child.clone()];
    for listed_all in [true, false, true] {
        cmd::account::apply_sync(&mut s, SyncResult { account: a, listed: only_child.clone(), listed_all, ..Default::default() }).unwrap();
        let home = s.mailbox.folder(id).unwrap();
        assert!(home.unlisted && !home.holds_only);
        assert_eq!(s.mailbox.message(mail).unwrap().folder, id);
        let leaf = s.mailbox.folders.iter().find(|f| f.account == a && f.remote == "Home/Finances").unwrap();
        assert_eq!(leaf.parent, Some(id));
        assert!(!leaf.unlisted);
    }

    cmd::account::apply_sync(&mut s, SyncResult { account: a, listed: vec![parent, child], listed_all: true, ..Default::default() }).unwrap();
    assert!(!s.mailbox.folder(id).unwrap().unlisted);
}
