// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2208: an IMAP account's folder that complete listings in a row leave out (renamed or deleted
//! on the server by another program). Nothing the owner has is lost: a folder whose mail all has
//! a copy elsewhere in the account goes, what is kept of that mail only here going to the copy;
//! one holding mail only this computer has is kept on this computer; anything still owed to the
//! server keeps it all as it is.

use mailcraft_model::sync::{ListedFolder, MovingOut, RemoteFlags, SyncResult};
use mailcraft_model::{Attachment, FlagStatus, FolderKind, FollowUp, Id, Importance, Mailbox, Message, Pending, Queued, Snooze, Task};
use serde_json::{Value, json};

use crate::Session;

const NOW: i64 = 1_800_000_000;

struct Rig {
    s: Session,
    account: Id,
    old: Id,
    new: Id,
}

/// An IMAP account whose server lists `INBOX` and `New`; this computer also has `Old`, which
/// the server has stopped listing.
fn rig() -> Rig {
    let mut s = Session::at(Mailbox::with_local_account("", ""), NOW, 0);
    let account =
        s.run("account.add", &json!({"email": "ada@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let f = s.mailbox.folder_mut(inbox).unwrap();
    (f.remote, f.whole) = ("INBOX".into(), Some(true));
    for (kind, remote) in [(FolderKind::Deleted, "Trash"), (FolderKind::Junk, "Spam")] {
        let bin = s.mailbox.folder_of_kind(account, kind).unwrap();
        let f = s.mailbox.folder_mut(bin).unwrap();
        (f.remote, f.whole) = (remote.into(), Some(true));
    }
    let follows = |s: &mut Session, parent: Option<Id>, name: &str, remote: &str| {
        let id = s.mailbox.add_folder(account, parent, name).unwrap();
        let f = s.mailbox.folder_mut(id).unwrap();
        (f.remote, f.whole, f.theirs) = (remote.into(), Some(true), Some(false));
        id
    };
    let old = follows(&mut s, None, "Old", "Old");
    let new = follows(&mut s, None, "New", "New");
    Rig { s, account, old, new }
}

impl Rig {
    /// A message of the server's in `folder`, as it was last synchronised.
    fn server_mail(&mut self, folder: Id, uid: u32, id: &str) -> Id {
        let mut m = Message {
            account: self.account,
            folder,
            uid,
            date: NOW - 1000,
            subject: format!("About {id}"),
            message_id: format!("<{id}@example.org>"),
            ..Default::default()
        };
        m.synced = Some(RemoteFlags::of(&m, uid));
        self.s.mailbox.add_message(m).unwrap()
    }

    /// A complete listing (or one cut short) of `names` and anything else the server has.
    fn listing(&mut self, names: &[&str], all: bool) -> Value {
        self.listing_with(names, all, |_| {})
    }

    /// [`Rig::listing`], the run's answer changed by `change` first.
    fn listing_with(&mut self, names: &[&str], all: bool, change: impl FnOnce(&mut SyncResult)) -> Value {
        let kinds = [("INBOX", FolderKind::Inbox), ("New", FolderKind::Custom), ("Trash", FolderKind::Deleted), ("Spam", FolderKind::Junk)];
        let mut listed: Vec<ListedFolder> =
            kinds.iter().map(|(n, kind)| ListedFolder { remote: (*n).into(), name: (*n).into(), kind: *kind, ..Default::default() }).collect();
        listed.extend(names.iter().map(|n| ListedFolder { remote: (*n).into(), name: (*n).into(), ..Default::default() }));
        let mut result =
            SyncResult { account: self.account, email: "ada@mail.example".into(), listed, listed_all: all, read_through: true, ..Default::default() };
        change(&mut result);
        super::account::apply_sync(&mut self.s, result).unwrap()
    }

    /// Two complete listings without `Old`; what the second said.
    fn gone_twice(&mut self) -> Vec<String> {
        let first = self.listing(&[], true);
        assert!(self.s.mailbox.folder(self.old).is_some_and(|f| f.account == self.account && f.unlisted), "one listing takes nothing away");
        assert!(!said(&first).iter().any(|l| l.contains("folder")), "{first}");
        said(&self.listing(&[], true))
    }

    /// `Old` is as it was: the account's, following its mailbox.
    fn untouched(&self) -> bool {
        self.s.mailbox.folder(self.old).is_some_and(|f| f.account == self.account && f.remote == "Old")
    }

    fn kept_here(&self) -> bool {
        let Some(local) = self.s.mailbox.accounts.iter().find(|a| a.kind == mailcraft_model::AccountKind::Local).map(|a| a.id) else {
            return false;
        };
        self.s.mailbox.folder(self.old).is_some_and(|f| f.account == local && f.remote.is_empty() && !f.unlisted)
    }
}

fn said(v: &Value) -> Vec<String> {
    v["errors"].as_array().map(|a| a.iter().filter_map(|e| e.as_str().map(String::from)).collect()).unwrap_or_default()
}

#[test]
fn a_folder_whose_mail_has_a_copy_elsewhere_goes_and_its_categories_go_to_the_copy() {
    let mut r = rig();
    let old_mail = r.server_mail(r.old, 1, "a");
    r.s.mailbox.message_mut(old_mail).unwrap().categories = vec!["Red".into()];
    r.s.mailbox.message_mut(old_mail).unwrap().pinned = true;
    let copy = r.server_mail(r.new, 5, "a");
    let said = r.gone_twice();
    assert!(r.s.mailbox.folder(r.old).is_none() && r.s.mailbox.message(old_mail).is_none());
    let c = r.s.mailbox.message(copy).unwrap();
    assert_eq!((c.categories.clone(), c.pinned), (vec!["Red".to_string()], true));
    assert!(said.iter().any(|l| l.contains("removed") && l.contains("\"Old\"")), "{said:?}");
}

#[test]
fn a_gmail_copy_is_found_by_gmails_id() {
    let mut r = rig();
    let old_mail = r.server_mail(r.old, 1, "a");
    let copy = r.server_mail(r.new, 5, "b");
    for id in [old_mail, copy] {
        let m = r.s.mailbox.message_mut(id).unwrap();
        (m.gmail_id, m.message_id) = (42, String::new());
    }
    r.s.mailbox.message_mut(old_mail).unwrap().categories = vec!["Blue".into()];
    r.gone_twice();
    assert!(r.s.mailbox.folder(r.old).is_none());
    assert_eq!(r.s.mailbox.message(copy).unwrap().categories, ["Blue"]);
}

#[test]
fn an_empty_folder_goes() {
    let mut r = rig();
    r.gone_twice();
    assert!(r.s.mailbox.folder(r.old).is_none());
}

#[test]
fn mail_with_no_copy_elsewhere_is_kept_on_this_computer() {
    let mut r = rig();
    let only = r.server_mail(r.old, 1, "only");
    // A look-alike with the same Message-ID is not its copy.
    let lookalike = r.server_mail(r.new, 5, "only");
    r.s.mailbox.message_mut(lookalike).unwrap().subject = "Something else".into();
    let said = r.gone_twice();
    assert!(r.kept_here(), "{said:?}");
    let m = r.s.mailbox.message(only).unwrap();
    assert_eq!((m.folder, m.uid, m.synced), (r.old, 0, None));
    assert!(said.iter().any(|l| l.contains("kept on this computer") && l.contains("Kept from") && l.contains("\"Old\"")), "{said:?}");
    // Nothing more happens to it.
    r.listing(&[], true);
    assert!(r.kept_here() && r.s.mailbox.message(only).is_some());
}

#[test]
fn mail_changed_here_that_the_server_wasnt_told_of_is_kept() {
    for change in 0..4 {
        let mut r = rig();
        let changed = r.server_mail(r.old, 1, "a");
        r.server_mail(r.new, 5, "a");
        let m = r.s.mailbox.message_mut(changed).unwrap();
        match change {
            0 => m.read = !m.read,
            1 => m.attachments_changed_here = Some(false),
            2 => m.returned = 2,
            _ => (m.uid, m.synced) = (0, None),
        }
        r.gone_twice();
        assert!(r.kept_here(), "change {change}");
        assert!(r.s.mailbox.message(changed).is_some_and(|m| m.folder == r.old), "change {change}");
    }
}

#[test]
fn anything_still_owed_to_the_server_keeps_the_folder_as_it_is() {
    for owed in 0..5 {
        let mut r = rig();
        let m = r.server_mail(r.old, 1, "a");
        r.server_mail(r.new, 5, "a");
        let account = r.account;
        match owed {
            // A move into it, waiting to go up.
            0 => r.s.mailbox.pending.push(Pending::Move { account, message: m, from: "INBOX".into(), uid: 9, synced: None, to: r.old }),
            // A message put there from elsewhere, waiting to go up.
            1 => r.s.mailbox.queued.push(Queued::PlaceMessage {
                account,
                message: m,
                marker: "x".into(),
                copy: false,
                from: None,
                tries: 0,
                stored: false,
            }),
            // A copy made there, waiting to go up.
            2 => r.s.mailbox.queued.push(Queued::CopyMessage { account, id: "x".into(), to: "Old".into(), copy: m, marker: "x".into() }),
            // Being moved out of its account.
            3 => r.s.mailbox.message_mut(m).unwrap().moving_out = Some(MovingOut { account, id: "x".into(), ..Default::default() }),
            // A deletion out of its mailbox, waiting to go up.
            _ => r.s.mailbox.pending.push(Pending::Delete { account, from: "Old".into(), uid: 7, message_id: String::new(), seen: None }),
        }
        r.gone_twice();
        assert!(r.untouched(), "owed {owed}");
        assert!(r.s.mailbox.message(m).is_some(), "owed {owed}");
    }
}

#[test]
fn a_standard_folder_never_goes() {
    let mut r = rig();
    r.s.mailbox.folder_mut(r.old).unwrap().kind = FolderKind::Archive;
    r.gone_twice();
    assert!(r.untouched());
}

#[test]
fn a_folder_under_it_that_stays_keeps_it() {
    for listed in [true, false] {
        let mut r = rig();
        let sub = r.s.mailbox.add_folder(r.account, Some(r.old), "Sub").unwrap();
        r.s.mailbox.folder_mut(sub).unwrap().whole = Some(true);
        // Still listed, or made here and not on the server yet.
        r.s.mailbox.folder_mut(sub).unwrap().remote = if listed { "Old/Sub".into() } else { String::new() };
        let subs: &[&str] = if listed { &["Old/Sub"] } else { &[] };
        r.listing(subs, true);
        r.listing(subs, true);
        assert!(r.untouched() && r.s.mailbox.folder(sub).is_some(), "listed {listed}");
    }
}

#[test]
fn a_gone_folder_goes_with_what_is_under_it() {
    let mut r = rig();
    let sub = r.s.mailbox.add_folder(r.account, Some(r.old), "Sub").unwrap();
    let f = r.s.mailbox.folder_mut(sub).unwrap();
    (f.remote, f.theirs) = ("Old/Sub".into(), Some(false));
    let only = r.server_mail(sub, 1, "only");
    r.gone_twice();
    // Kept on this computer whole, the tree as it was.
    assert!(r.kept_here());
    assert_eq!(r.s.mailbox.folder(sub).map(|f| (f.parent, f.remote.is_empty())), Some((Some(r.old), true)));
    assert_eq!(r.s.mailbox.message(only).map(|m| m.folder), Some(sub));
}

#[test]
fn a_listing_cut_short_counts_for_nothing() {
    let mut r = rig();
    r.listing(&[], true);
    r.listing(&[], false);
    assert!(r.untouched());
    // Named again: counted from the start.
    r.listing(&["Old"], false);
    r.listing(&[], true);
    assert!(r.untouched());
}

#[test]
fn a_folder_marked_unlisted_by_an_older_version_goes_when_the_servers_namespaces_say_its_the_accounts() {
    use mailcraft_model::sync::{NamespacePrefix, ServerNamespaces};
    let ns = |prefix: &str| NamespacePrefix { prefix: prefix.into(), delimiter: Some('/') };
    let gmail = ServerNamespaces { personal: vec![ns("")], others: vec![] };
    let dovecot = ServerNamespaces { personal: vec![ns("")], others: vec![ns("shared/")] };
    let courier = ServerNamespaces { personal: vec![NamespacePrefix { prefix: "INBOX.".into(), delimiter: Some('.') }], others: vec![] };
    let everyones = ServerNamespaces { personal: vec![ns("")], others: vec![ns("")] };
    // A prefix that ends with another delimiter than its own.
    let odd = ServerNamespaces { personal: vec![ns("")], others: vec![NamespacePrefix { prefix: "shared/".into(), delimiter: Some('.') }] };
    for (case, remote, namespaces, goes) in [
        ("no others at all (Gmail)", "Old", Some(gmail), true),
        ("in the personal namespace and no other", "Old", Some(dovecot.clone()), true),
        ("in a shared namespace", "shared/alice/Old", Some(dovecot), false),
        ("outside the personal namespace", "Old", Some(courier), false),
        ("an other namespace that takes in everything", "Old", Some(everyones), false),
        ("under a prefix whose delimiter is another", "shared/alice/Old", Some(odd), false),
        ("no namespaces said", "Old", None, false),
    ] {
        let mut r = rig();
        // As an older version left it: unlisted, and nothing said of whose it is.
        let f = r.s.mailbox.folder_mut(r.old).unwrap();
        (f.remote, f.unlisted, f.theirs) = (remote.into(), true, None);
        for _ in 0..3 {
            let namespaces = namespaces.clone();
            r.listing_with(&[], true, |result| result.namespaces = namespaces);
        }
        assert_eq!(r.s.mailbox.folder(r.old).is_none(), goes, "{case}");
        if !goes {
            assert!(r.s.mailbox.folder(r.old).is_some_and(|f| f.account == r.account && f.theirs.is_none()), "{case}");
        }
    }
    // A listing cut short says nothing of it.
    let mut r = rig();
    let f = r.s.mailbox.folder_mut(r.old).unwrap();
    (f.unlisted, f.theirs) = (true, None);
    r.listing_with(&[], false, |result| result.namespaces = Some(ServerNamespaces { personal: vec![ns("")], others: vec![] }));
    assert_eq!(r.s.mailbox.folder(r.old).unwrap().theirs, None);
}

#[test]
fn a_copy_in_another_gone_folder_is_no_copy() {
    let mut r = rig();
    let a = r.server_mail(r.old, 1, "a");
    let other = r.s.mailbox.add_folder(r.account, None, "Other").unwrap();
    r.s.mailbox.folder_mut(other).unwrap().remote = "Other".into();
    r.server_mail(other, 1, "a");
    // `Other` is gone too: not a copy to go to.
    r.listing(&[], true);
    r.listing(&[], true);
    assert!(r.kept_here());
    assert!(r.s.mailbox.message(a).is_some());
}

#[test]
fn nothing_is_settled_before_every_listed_folder_is_read_whole() {
    // A renamed folder whose mail is still coming down under its new name: its copies aren't
    // all here yet.
    for unread in ["whole", "gap"] {
        let mut r = rig();
        let old_mail = r.server_mail(r.old, 1, "a");
        let new = r.s.mailbox.folder_mut(r.new).unwrap();
        if unread == "whole" {
            new.whole = Some(false);
        } else {
            new.uid_gaps = vec![(2, 9)];
        }
        r.listing(&[], true);
        r.listing(&[], true);
        r.listing(&[], true);
        assert!(r.untouched(), "{unread}");
        // Read whole now, with the copy.
        let copy = r.server_mail(r.new, 5, "a");
        let new = r.s.mailbox.folder_mut(r.new).unwrap();
        (new.whole, new.uid_gaps) = (Some(true), Vec::new());
        r.listing(&[], true);
        assert!(r.s.mailbox.folder(r.old).is_none() && r.s.mailbox.message(old_mail).is_none(), "{unread}");
        assert!(r.s.mailbox.message(copy).is_some());
    }
}

#[test]
fn a_run_stopped_or_with_a_problem_settles_nothing() {
    for how in ["stopped", "problem", "piece"] {
        let mut r = rig();
        r.server_mail(r.old, 1, "only");
        for _ in 0..3 {
            r.listing_with(&[], true, |result| match how {
                "stopped" => result.stopped = true,
                "problem" => result.errors.push("Couldn't read \"New\"".into()),
                _ => result.partial = true,
            });
        }
        assert!(r.untouched(), "{how}");
    }
}

#[test]
fn a_rule_that_files_into_a_folder_that_went_or_was_kept_is_turned_off() {
    for keep in [false, true] {
        let mut r = rig();
        if keep {
            r.server_mail(r.old, 1, "only");
        }
        let rule = json!({"name": "Shops", "account": r.account, "server": false,
            "conditions": [{"type": "subjectContains", "value": "receipt"}], "actions": [{"type": "moveTo", "value": r.old}]});
        r.s.run("rules.add", &rule).unwrap();
        let said = r.gone_twice();
        assert!(r.s.mailbox.rules.iter().all(|rule| !rule.enabled), "keep {keep}");
        assert!(said.iter().any(|l| l.contains("rule was turned off") && l.contains("\"Shops\"")), "{said:?}");
    }
}

#[test]
fn a_copy_without_the_attachment_is_not_the_same_mail() {
    let mut r = rig();
    let with = r.server_mail(r.old, 1, "a");
    let file =
        Attachment { name: "report.pdf".into(), mime: "application/pdf".into(), data: std::sync::Arc::new(vec![1; 100]), ..Default::default() };
    r.s.mailbox.message_mut(with).unwrap().attachments = vec![file];
    r.server_mail(r.new, 5, "a");
    r.gone_twice();
    assert!(r.kept_here());
    assert_eq!(r.s.mailbox.message(with).map(|m| m.attachments.len()), Some(1));
}

#[test]
fn a_copy_that_isnt_one_keeps_the_mail_here() {
    for not in [
        "other account",
        "uid 0",
        "deleted items",
        "junk",
        "under deleted items",
        "under junk",
        "delete waiting",
        "move waiting",
        "moving out",
        "identity",
    ] {
        let mut r = rig();
        let m = r.server_mail(r.old, 1, "a");
        let copy = r.server_mail(r.new, 5, "a");
        match not {
            "other account" => {
                let other = r.s.run("account.add", &json!({"email": "bo@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"]
                    .as_u64()
                    .unwrap();
                let inbox = r.s.mailbox.folder_of_kind(other, FolderKind::Inbox).unwrap();
                let c = r.s.mailbox.message_mut(copy).unwrap();
                (c.account, c.folder) = (other, inbox);
            }
            "uid 0" => r.s.mailbox.message_mut(copy).unwrap().uid = 0,
            "deleted items" => {
                let deleted = r.s.mailbox.folder_of_kind(r.account, FolderKind::Deleted).unwrap();
                r.s.mailbox.message_mut(copy).unwrap().folder = deleted;
            }
            "junk" => {
                let junk = r.s.mailbox.folder_of_kind(r.account, FolderKind::Junk).unwrap();
                r.s.mailbox.message_mut(copy).unwrap().folder = junk;
            }
            // A folder deleted here goes under Deleted Items as it is.
            "under deleted items" | "under junk" => {
                let kind = if not == "under junk" { FolderKind::Junk } else { FolderKind::Deleted };
                let bin = r.s.mailbox.folder_of_kind(r.account, kind).unwrap();
                r.s.mailbox.folder_mut(r.new).unwrap().parent = Some(bin);
            }
            "move waiting" => {
                let inbox = r.s.mailbox.folder_of_kind(r.account, FolderKind::Inbox).unwrap();
                let account = r.account;
                r.s.mailbox.pending.push(Pending::Move { account, message: copy, from: "New".into(), uid: 5, synced: None, to: inbox });
            }
            "moving out" => {
                let account = r.account;
                r.s.mailbox.message_mut(copy).unwrap().moving_out = Some(MovingOut { account, id: "x".into(), ..Default::default() });
            }
            "delete waiting" => {
                r.s.mailbox.pending.push(Pending::Delete { account: r.account, from: "New".into(), uid: 5, message_id: String::new(), seen: None })
            }
            _ => r.s.mailbox.message_mut(copy).unwrap().from.email = "someone@else.example".into(),
        }
        r.gone_twice();
        assert!(r.kept_here(), "{not}");
        assert!(r.s.mailbox.message(m).is_some(), "{not}");
    }
}

#[test]
fn what_cant_go_to_the_copy_as_it_is_keeps_the_mail_here() {
    for what in ["follow-up", "categories", "due date", "importance"] {
        let mut r = rig();
        let m = r.server_mail(r.old, 1, "a");
        let copy = r.server_mail(r.new, 5, "a");
        match what {
            "follow-up" => {
                r.s.mailbox.message_mut(m).unwrap().follow_up = Some(FollowUp { at: NOW + 60, ..Default::default() });
                r.s.mailbox.message_mut(copy).unwrap().follow_up = Some(FollowUp { at: NOW + 120, ..Default::default() });
            }
            "due date" => {
                r.s.mailbox.message_mut(m).unwrap().flag_due = Some(NOW + 60);
                r.s.mailbox.message_mut(copy).unwrap().flag_due = Some(NOW + 120);
            }
            "importance" => r.s.mailbox.message_mut(m).unwrap().importance = Importance::High,
            _ => {
                r.s.mailbox.message_mut(m).unwrap().categories = vec!["Red".into()];
                r.s.mailbox.message_mut(copy).unwrap().categories = vec!["Blue".into()];
            }
        }
        r.gone_twice();
        assert!(r.kept_here(), "{what}");
        assert!(r.s.mailbox.message(m).is_some(), "{what}");
    }
}

#[test]
fn a_to_do_made_of_a_message_goes_to_its_copy() {
    let mut r = rig();
    let m = r.server_mail(r.old, 1, "a");
    let copy = r.server_mail(r.new, 5, "a");
    let task = r.s.mailbox.add_task(Task { title: "Pay".into(), message: Some(m), ..Default::default() });
    r.gone_twice();
    assert!(r.s.mailbox.message(m).is_none());
    assert_eq!(r.s.mailbox.tasks.get(&task).and_then(|t| t.message), Some(copy));
}

#[test]
fn a_preview_kept_here_is_marked_incomplete_and_forgets_gmail() {
    let mut r = rig();
    let m = r.server_mail(r.old, 1, "a");
    let p = r.s.mailbox.message_mut(m).unwrap();
    (p.unfetched, p.gmail_id, p.gmail_labels) = (true, 42, vec!["Old".into()]);
    r.gone_twice();
    assert!(r.kept_here());
    let p = r.s.mailbox.message(m).unwrap();
    assert!(p.incomplete && p.gmail_id == 0 && p.gmail_labels.is_empty());
}

#[test]
fn an_undo_never_ties_what_was_kept_back_to_the_server() {
    let mut r = rig();
    let m = r.server_mail(r.old, 1, "a");
    r.s.run("mail.flag", &json!({"id": m})).unwrap();
    r.gone_twice();
    assert!(r.kept_here());
    let _ = r.s.run("edit.undo", &json!({}));
    assert!(r.kept_here());
    let local = r.s.mailbox.folder(r.old).unwrap().account;
    assert!(r.s.mailbox.message(m).is_some_and(|m| m.account == local && m.uid == 0));
}

#[test]
fn a_snoozed_message_has_no_copy_to_go_to() {
    // (A run calls off a snooze of mail the server shows outside the Snoozed folder, so this is
    // only ever seen between the two: the folders are settled straight away here.)
    let mut r = rig();
    let m = r.server_mail(r.old, 1, "a");
    r.server_mail(r.new, 5, "a");
    r.s.mailbox.message_mut(m).unwrap().snooze = Some(Snooze { until: NOW + 3600, ..Default::default() });
    let f = r.s.mailbox.folder_mut(r.old).unwrap();
    (f.unlisted, f.unlisted_runs) = (true, 2);
    let (said, changed) = super::gone_folders::settle(&mut r.s.mailbox, r.account, mailcraft_i18n::Lang::English);
    assert!(changed.is_some() && r.kept_here(), "{said:?}");
    assert!(r.s.mailbox.message(m).is_some());
}

#[test]
fn what_is_kept_only_here_goes_to_the_copy() {
    let mut r = rig();
    let m = r.server_mail(r.old, 1, "a");
    let copy = r.server_mail(r.new, 5, "a");
    let here = r.s.mailbox.message_mut(m).unwrap();
    // (Completed is this computer's alone: the server has it as not flagged.)
    (here.flag, here.flag_due, here.warnings_dismissed) = (FlagStatus::Complete, Some(NOW + 60), vec!["link".into()]);
    r.gone_twice();
    assert!(r.s.mailbox.message(m).is_none());
    let c = r.s.mailbox.message(copy).unwrap();
    assert_eq!((c.flag, c.flag_due, c.warnings_dismissed.clone()), (FlagStatus::Complete, Some(NOW + 60), vec!["link".to_string()]));
}

#[test]
fn two_messages_here_go_to_one_copy_only_when_they_agree() {
    for agree in [false, true] {
        let mut r = rig();
        let first = r.server_mail(r.old, 1, "a");
        let second = r.server_mail(r.old, 2, "a");
        let copy = r.server_mail(r.new, 5, "a");
        r.s.mailbox.message_mut(first).unwrap().categories = vec!["Red".into()];
        r.s.mailbox.message_mut(second).unwrap().categories = vec![if agree { "Red" } else { "Blue" }.into()];
        r.gone_twice();
        assert_eq!(r.s.mailbox.message(copy).unwrap().categories, ["Red"], "agree {agree}");
        if agree {
            assert!(r.s.mailbox.folder(r.old).is_none());
        } else {
            // One of them went to the copy; the other, whose Blue would be lost, stays.
            assert!(r.kept_here());
            let left: Vec<Id> = [first, second].into_iter().filter(|id| r.s.mailbox.message(*id).is_some()).collect();
            assert_eq!(left.len(), 1);
            assert_eq!(r.s.mailbox.message(left[0]).unwrap().categories, ["Blue"]);
        }
    }
}

#[test]
fn the_listing_and_the_last_piece_of_a_run_may_come_apart() {
    use super::account::{SyncTotals, apply_sync_part};
    let mut r = rig();
    let m = r.server_mail(r.old, 1, "a");
    r.server_mail(r.new, 5, "a");
    let account = r.account;
    let piece = |listing: bool| {
        let mut result = SyncResult { account, email: "ada@mail.example".into(), partial: listing, read_through: !listing, ..Default::default() };
        if listing {
            let kinds = [("INBOX", FolderKind::Inbox), ("New", FolderKind::Custom), ("Trash", FolderKind::Deleted), ("Spam", FolderKind::Junk)];
            result.listed =
                kinds.iter().map(|(n, kind)| ListedFolder { remote: (*n).into(), name: (*n).into(), kind: *kind, ..Default::default() }).collect();
            result.listed_all = true;
        }
        result
    };
    // A run whose listing came and whose last piece never did; then one with neither listing
    // nor problem: nothing is settled by what the first one listed.
    for _ in 0..2 {
        let mut totals = SyncTotals::default();
        apply_sync_part(&mut r.s, &mut totals, piece(true)).unwrap();
    }
    apply_sync_part(&mut r.s, &mut SyncTotals::default(), piece(false)).unwrap();
    assert!(r.untouched());
    // A run whose listing and last piece both came: settled.
    let mut totals = SyncTotals::default();
    apply_sync_part(&mut r.s, &mut totals, piece(true)).unwrap();
    apply_sync_part(&mut r.s, &mut totals, piece(false)).unwrap();
    assert!(r.s.mailbox.folder(r.old).is_none() && r.s.mailbox.message(m).is_none());
}

/// A folder of the account following `remote`, as another user's or a shared one when `theirs`.
fn shared_folder(r: &mut Rig, name: &str, theirs: bool) -> Id {
    let id = r.s.mailbox.add_folder(r.account, None, name.rsplit('/').next().unwrap()).unwrap();
    let f = r.s.mailbox.folder_mut(id).unwrap();
    (f.remote, f.whole, f.theirs) = (name.into(), Some(true), Some(theirs));
    id
}

fn listing_shared(r: &mut Rig, names: &[&str]) -> Value {
    let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
    r.listing_with(&[], true, |result| {
        result.listed.extend(names.iter().map(|n| ListedFolder { remote: n.clone(), name: n.clone(), theirs: true, ..Default::default() }));
    })
}

#[test]
fn a_copy_in_another_users_or_a_shared_folder_is_no_copy() {
    let mut r = rig();
    let m = r.server_mail(r.old, 1, "a");
    let shared = shared_folder(&mut r, "shared/alice/Lists", true);
    let theirs = r.server_mail(shared, 7, "a");
    listing_shared(&mut r, &["shared/alice/Lists"]);
    listing_shared(&mut r, &["shared/alice/Lists"]);
    assert!(r.kept_here() && r.s.mailbox.message(m).is_some());
    assert!(r.s.mailbox.message(theirs).is_some_and(|c| c.folder == shared));
}

#[test]
fn another_users_or_a_shared_folder_that_goes_stays_as_it_is() {
    let mut r = rig();
    let shared = shared_folder(&mut r, "shared/team", true);
    // Gone from the listing, empty, and with its mail's copy in the account's own folder.
    let m = r.server_mail(shared, 1, "a");
    r.server_mail(r.new, 5, "a");
    for _ in 0..3 {
        r.listing(&["Old"], true);
    }
    let f = r.s.mailbox.folder(shared).unwrap();
    assert!(f.account == r.account && f.remote == "shared/team" && f.unlisted);
    assert!(r.s.mailbox.message(m).is_some());
    // What a listing says of a folder is kept: named as theirs, it is theirs.
    let own = shared_folder(&mut r, "Projects", false);
    listing_shared(&mut r, &["Projects"]);
    assert_eq!(r.s.mailbox.folder(own).unwrap().theirs, Some(true));
}

#[test]
fn a_folder_read_whole_before_and_not_to_its_end_in_this_run_settles_nothing() {
    for how in ["incomplete", "failing"] {
        let mut r = rig();
        r.server_mail(r.old, 1, "a");
        r.server_mail(r.new, 5, "a");
        let new = r.new;
        if how == "failing" {
            r.s.mailbox.folder_mut(new).unwrap().failing.insert(9, 1);
        }
        for _ in 0..3 {
            r.listing_with(&[], true, |result| {
                if how == "incomplete" {
                    result.folders.push(mailcraft_model::sync::FolderDelta {
                        id: Some(new),
                        remote: "New".into(),
                        complete: false,
                        ..Default::default()
                    });
                }
            });
        }
        assert!(r.untouched(), "{how}");
        assert_eq!(r.s.mailbox.folder(new).unwrap().whole, Some(true), "{how}: read whole once, it says so still");
    }
}

#[test]
fn mail_in_a_gone_folder_is_its_whatever_account_it_says() {
    let mut r = rig();
    let local =
        r.s.run("account.add", &json!({"email": "bob@mail.example", "incoming": {"host": "imap.mail.example"}})).unwrap()["id"].as_u64().unwrap();
    let m = r.s.mailbox.add_message(Message { folder: r.old, subject: "Mine".into(), ..Default::default() }).unwrap();
    // (A message whose account and folder have come apart.)
    r.s.mailbox.message_mut(m).unwrap().account = local;
    r.gone_twice();
    assert!(r.s.mailbox.message(m).is_some(), "the folder was not empty");
}

#[test]
fn a_tree_too_deep_to_go_under_kept_from_stays_as_it_is() {
    let mut r = rig();
    let mut at = r.old;
    for n in 1..mailcraft_model::MAX_FOLDER_DEPTH {
        let id = r.s.mailbox.add_folder(r.account, Some(at), &format!("L{n}")).unwrap();
        let f = r.s.mailbox.folder_mut(id).unwrap();
        (f.remote, f.whole, f.theirs) = (format!("Old/L{n}"), Some(true), Some(false));
        at = id;
    }
    r.server_mail(at, 1, "only");
    r.gone_twice();
    assert!(r.untouched());
    assert!(r.s.mailbox.folder(at).is_some_and(|f| f.account == r.account));
    // One level less fits.
    let mut r = rig();
    let mut at = r.old;
    for n in 2..mailcraft_model::MAX_FOLDER_DEPTH {
        let id = r.s.mailbox.add_folder(r.account, Some(at), &format!("L{n}")).unwrap();
        let f = r.s.mailbox.folder_mut(id).unwrap();
        (f.remote, f.whole, f.theirs) = (format!("Old/L{n}"), Some(true), Some(false));
        at = id;
    }
    r.server_mail(at, 1, "only");
    r.gone_twice();
    assert!(r.kept_here());
}

#[test]
fn a_reply_not_sent_yet_answers_the_copy() {
    let mut r = rig();
    let old_mail = r.server_mail(r.old, 1, "a");
    let also = r.server_mail(r.old, 2, "b");
    let copy = r.server_mail(r.new, 5, "a");
    let also_copy = r.server_mail(r.new, 6, "b");
    let drafts = r.s.mailbox.folder_of_kind(r.account, FolderKind::Drafts).unwrap();
    let answers = mailcraft_model::Answers {
        message: old_mail,
        message_id: "<a@example.org>".into(),
        forward: true,
        also: vec![mailcraft_model::Answers { message: also, message_id: "<b@example.org>".into(), forward: true, also: vec![] }],
    };
    let draft = r.s.mailbox.add_message(Message { account: r.account, folder: drafts, answers: Some(answers), ..Default::default() }).unwrap();
    r.gone_twice();
    assert!(r.s.mailbox.folder(r.old).is_none());
    let a = r.s.mailbox.message(draft).unwrap().answers.clone().unwrap();
    assert_eq!((a.message, a.also.first().map(|a| a.message)), (copy, Some(also_copy)));
}

#[test]
fn what_a_tree_left_as_it_is_would_have_given_a_copy_goes_nowhere() {
    let mut r = rig();
    // `Old` is too deep to keep, and stays; what it would have given the copy stays with it.
    let mut at = r.old;
    for n in 1..mailcraft_model::MAX_FOLDER_DEPTH {
        let id = r.s.mailbox.add_folder(r.account, Some(at), &format!("L{n}")).unwrap();
        let f = r.s.mailbox.folder_mut(id).unwrap();
        (f.remote, f.whole, f.theirs) = (format!("Old/L{n}"), Some(true), Some(false));
        at = id;
    }
    r.server_mail(at, 1, "only");
    let red = r.server_mail(r.old, 2, "a");
    r.s.mailbox.message_mut(red).unwrap().categories = vec!["Red".into()];
    // `Later` went too, with the same message, and nothing kept here of it.
    let later = r.s.mailbox.add_folder(r.account, None, "Later").unwrap();
    let f = r.s.mailbox.folder_mut(later).unwrap();
    (f.remote, f.whole, f.theirs) = ("Later".into(), Some(true), Some(false));
    let plain = r.server_mail(later, 3, "a");
    let copy = r.server_mail(r.new, 5, "a");
    r.gone_twice();
    assert!(r.untouched() && r.s.mailbox.message(red).is_some());
    assert!(r.s.mailbox.folder(later).is_none() && r.s.mailbox.message(plain).is_none());
    assert!(r.s.mailbox.message(copy).unwrap().categories.is_empty());
}

#[test]
fn a_gmail_category_changed_here_and_not_sent_has_no_copy() {
    let mut r = rig();
    let m = r.server_mail(r.old, 1, "a");
    r.s.mailbox.message_mut(m).unwrap().gmail_category = Some(mailcraft_model::GmailCategory::ALL[1]);
    r.server_mail(r.new, 5, "a");
    r.gone_twice();
    assert!(r.kept_here() && r.s.mailbox.message(m).is_some());
}

#[test]
fn a_run_that_didnt_read_the_folders_settles_nothing() {
    // A run that only told the server what changed here lists the folders and reads none.
    let mut r = rig();
    r.server_mail(r.old, 1, "a");
    r.server_mail(r.new, 5, "a");
    for _ in 0..3 {
        r.listing_with(&[], true, |result| result.read_through = false);
    }
    assert!(r.untouched());
}

#[test]
fn a_reading_that_wasnt_taken_in_settles_nothing() {
    use super::account::{SyncTotals, apply_sync_part};
    let mut r = rig();
    r.server_mail(r.old, 1, "a");
    r.server_mail(r.new, 5, "a");
    r.listing(&[], true);
    let (account, new) = (r.account, r.new);
    let delta = |id: Id, complete: bool| mailcraft_model::sync::FolderDelta { id: Some(id), remote: "New".into(), complete, ..Default::default() };
    // `New` read in part, then to its end against a folder that is gone by now: not taken in.
    let kinds = [("INBOX", FolderKind::Inbox), ("New", FolderKind::Custom), ("Trash", FolderKind::Deleted), ("Spam", FolderKind::Junk)];
    let listed = kinds.iter().map(|(n, kind)| ListedFolder { remote: (*n).into(), name: (*n).into(), kind: *kind, ..Default::default() }).collect();
    let mut totals = SyncTotals::default();
    let first = SyncResult { account, listed, listed_all: true, partial: true, folders: vec![delta(new, false)], ..Default::default() };
    apply_sync_part(&mut r.s, &mut totals, first).unwrap();
    let last = SyncResult { account, read_through: true, folders: vec![delta(987_654, true)], ..Default::default() };
    apply_sync_part(&mut r.s, &mut totals, last).unwrap();
    assert!(r.untouched());
}

#[test]
fn what_settling_says_is_no_failure_of_the_run() {
    use super::account::{SyncTotals, apply_sync_part};
    let mut r = rig();
    r.listing(&[], true);
    let mut totals = SyncTotals::default();
    let kinds = [("INBOX", FolderKind::Inbox), ("New", FolderKind::Custom), ("Trash", FolderKind::Deleted), ("Spam", FolderKind::Junk)];
    let listed = kinds.iter().map(|(n, kind)| ListedFolder { remote: (*n).into(), name: (*n).into(), kind: *kind, ..Default::default() }).collect();
    let mut listed = SyncResult { account: r.account, listed, listed_all: true, read_through: true, ..Default::default() };
    apply_sync_part(&mut r.s, &mut totals, listed.clone()).unwrap();
    assert!(r.s.mailbox.folder(r.old).is_none());
    assert!(!totals.errors.is_empty() && !totals.failed(), "{:?}", totals.errors);
    // A problem of the run's own is one.
    let mut totals = SyncTotals::default();
    listed.errors.push("Couldn't read \"New\"".into());
    apply_sync_part(&mut r.s, &mut totals, listed).unwrap();
    assert!(totals.failed());
}

#[test]
fn a_folder_a_waiting_placing_may_put_its_message_back_in_stays() {
    let mut r = rig();
    let m = r.server_mail(r.new, 9, "elsewhere");
    let (account, old) = (r.account, r.old);
    r.s.mailbox.queued.push(Queued::PlaceMessage { account, message: m, marker: "x".into(), copy: false, from: Some(old), tries: 0, stored: false });
    r.gone_twice();
    assert!(r.untouched());
}

#[test]
fn a_reply_being_written_answers_the_copy() {
    let mut r = rig();
    let old_mail = r.server_mail(r.old, 1, "a");
    let also = r.server_mail(r.old, 2, "b");
    let copy = r.server_mail(r.new, 5, "a");
    let also_copy = r.server_mail(r.new, 6, "b");
    let writing = crate::session::Compose { source: Some(old_mail), also: vec![also], ..Default::default() };
    r.s.compose = Some(writing.clone());
    r.s.composing.push(writing);
    r.gone_twice();
    assert!(r.s.mailbox.folder(r.old).is_none());
    for c in r.s.compose.iter().chain(&r.s.composing) {
        assert_eq!((c.source, c.also.clone()), (Some(copy), vec![also_copy]));
    }
}

#[test]
fn a_copy_that_only_starts_the_same_is_none() {
    // A whole message here, and only a preview of the other: what comes after it is unknown.
    let mut r = rig();
    let m = r.server_mail(r.old, 1, "a");
    r.s.mailbox.message_mut(m).unwrap().body.text = "Pay 10 now".into();
    let c = r.server_mail(r.new, 5, "a");
    let c = r.s.mailbox.message_mut(c).unwrap();
    (c.body.text, c.unfetched) = ("Pay 10 now".into(), true);
    r.gone_twice();
    assert!(r.kept_here() && r.s.mailbox.message(m).is_some());
    // As long and not the same.
    let mut r = rig();
    let m = r.server_mail(r.old, 1, "a");
    r.s.mailbox.message_mut(m).unwrap().body.text = "Pay 10".into();
    let c = r.server_mail(r.new, 5, "a");
    r.s.mailbox.message_mut(c).unwrap().body.text = "Pay 90".into();
    r.gone_twice();
    assert!(r.kept_here() && r.s.mailbox.message(m).is_some());
    // An attachment as long and not the same.
    let mut r = rig();
    let m = r.server_mail(r.old, 1, "a");
    r.s.mailbox.message_mut(m).unwrap().attachments = vec![Attachment::new("a.txt", "text/plain", b"one".to_vec())];
    let c = r.server_mail(r.new, 5, "a");
    r.s.mailbox.message_mut(c).unwrap().attachments = vec![Attachment::new("a.txt", "text/plain", b"two".to_vec())];
    r.gone_twice();
    assert!(r.kept_here() && r.s.mailbox.message(m).is_some());
}

#[test]
fn a_part_kept_outside_memory_is_the_same_only_with_its_size_and_hash() {
    use super::gone_folders::Part;
    use mailcraft_model::ContentRef;
    let bytes: &[u8] = b"Minutes of the meeting";
    let k = ContentRef { sha256: crate::words::sha256(bytes), len: 22 };
    assert!(Part::Here(bytes).same(Part::Kept(k)) && Part::Kept(k).same(Part::Here(bytes)));
    assert!(!Part::Here(b"Minutes of the meetinG").same(Part::Kept(k)), "same size, other bytes");
    let longer = ContentRef { len: 23, ..k };
    assert!(!Part::Kept(longer).same(Part::Here(bytes)), "same hash, other size");
    assert!(!Part::Kept(k).same(Part::Kept(longer)));
}
