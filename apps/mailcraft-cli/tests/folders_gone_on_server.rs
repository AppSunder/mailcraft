// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2208 from end to end, against the in-process fake IMAP server: folders renamed or deleted on
//! the server by another program (Gmail's web page, say) are settled once two complete listings
//! in a row have left them out. The renamed one's mail has its copy under the new name, so it
//! goes; the deleted one's mail is only here now, so it is kept on this computer. One listing
//! alone takes nothing away. Nothing here leaves this machine; every message is invented.
#![cfg(not(target_arch = "wasm32"))]
#![allow(dead_code)]

#[path = "../../../crates/net/src/fake.rs"]
mod fake;

use std::sync::atomic::AtomicBool;

use fake::{Fake, FakeImap, FakeMailbox, FakeMessage, ImapWorld};
use mailcraft_engine::Session;
use mailcraft_engine::cmd::account::{SyncTotals, apply_sync_part, sync_request};
use mailcraft_model::{Id, Mailbox};
use serde_json::json;

const PASSWORD: &str = "hunter2";

fn eml(subject: &str, id: &str) -> Vec<u8> {
    format!(
        "From: Bob <bob@example.org>\r\nTo: Ada <ada@example.org>\r\nSubject: {subject}\r\nDate: Tue, 01 Jul 2003 10:52:37 +0200\r\n\
         Message-ID: <{id}@example.org>\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nA note.\r\n"
    )
    .into_bytes()
}

fn message(uid: u32, subject: &str) -> FakeMessage {
    FakeMessage { uid, flags: String::new(), internal_date: " 1-Jul-2003 09:52:37 +0000".into(), body: eml(subject, subject), claimed_size: None }
}

fn mailbox(raw: &str, uid_validity: u32, messages: Vec<FakeMessage>) -> FakeMailbox {
    FakeMailbox { raw: raw.into(), flags: String::new(), uid_validity, messages, refuse_open: false, next_uid: 0 }
}

struct Rig {
    imap: FakeImap,
    s: Session,
    account: Id,
}

impl Rig {
    fn new() -> Rig {
        let world = ImapWorld {
            user: "ada@example.org".into(),
            password: PASSWORD.into(),
            can_move: true,
            uidplus: true,
            // Whose each folder is comes from the server's namespaces: without them, nothing is
            // known to be the account's own, and nothing is settled.
            namespace: Some((String::new(), "/".into())),
            namespace_others: "((\"shared/\" \"/\")) NIL".into(),
            mailboxes: vec![
                mailbox("INBOX", 11, vec![message(1, "Hello")]),
                mailbox("Home", 12, Vec::new()),
                mailbox("Home/Shops", 13, Vec::new()),
                mailbox("Home/Shops/Cars", 14, vec![message(1, "Car insurance"), message(2, "Tyres")]),
                mailbox("Home/Trips", 15, Vec::new()),
                mailbox("Home/Trips/Refunds", 16, vec![message(1, "Refund")]),
                mailbox("Home/Trips/Refunds/2003", 17, vec![message(1, "Old refund")]),
            ],
            ..Default::default()
        };
        let imap = Fake::imap(world);
        let mut s = Session::at(Mailbox::with_local_account("", ""), 1_800_000_000, 0);
        let servers = json!({
            "email": "ada@example.org", "displayName": "Ada",
            "incoming": {"host": "127.0.0.1", "port": imap.port, "security": "none"},
            "outgoing": {"host": "127.0.0.1", "port": 1, "security": "none"},
        });
        let account = s.run("account.add", &servers).unwrap()["id"].as_u64().unwrap();
        let mut rig = Rig { imap, s, account };
        rig.sync();
        rig
    }

    /// One Send/Receive, taken in piece by piece as the desktop app does it.
    fn sync(&mut self) -> Vec<String> {
        let mut request = sync_request(&self.s, self.account).unwrap();
        request.password = PASSWORD.into();
        let mut totals = SyncTotals::default();
        let s = &mut self.s;
        mailcraft_net::sync_with(&request, &AtomicBool::new(false), &mut |piece| {
            apply_sync_part(s, &mut totals, piece).unwrap();
            assert!(s.mailbox.clone().repair().is_empty(), "{:?}", s.mailbox.clone().repair());
        });
        totals.errors
    }

    /// The account's folder following server mailbox `remote`.
    fn following(&self, remote: &str) -> Option<Id> {
        self.s.mailbox.folders.iter().find(|f| f.account == self.account && f.remote == remote).map(|f| f.id)
    }

    fn named(&self, name: &str) -> Vec<Id> {
        self.s.mailbox.folders.iter().filter(|f| f.account == self.account && f.name == name).map(|f| f.id).collect()
    }

    fn subjects_in(&self, folder: Id) -> Vec<String> {
        let mut out: Vec<String> = self.s.mailbox.messages_in(folder).map(|m| m.subject.clone()).collect();
        out.sort();
        out
    }

    /// On the server: `Home/Shops/Cars` renamed to `Shops/Cars` (mail and UIDs with it), and
    /// `Home/Trips` deleted with everything under it.
    fn tidy_on_server(&mut self) {
        let mut world = self.imap.world();
        if let Some(cars) = world.mailboxes.iter_mut().find(|m| m.raw == "Home/Shops/Cars") {
            cars.raw = "Shops/Cars".into();
        }
        world.mailboxes.retain(|m| !m.raw.starts_with("Home/Trips") && m.raw != "Home/Shops");
        world.mailboxes.push(mailbox("Shops", 18, Vec::new()));
    }
}

#[test]
fn folders_renamed_or_deleted_on_the_server_are_settled_after_two_listings() {
    let mut r = Rig::new();
    let cars = r.following("Home/Shops/Cars").unwrap();
    let shops = r.following("Home/Shops").unwrap();
    let trips = r.following("Home/Trips").unwrap();
    let refunds = r.following("Home/Trips/Refunds").unwrap();
    let older = r.following("Home/Trips/Refunds/2003").unwrap();
    assert_eq!(r.subjects_in(cars), ["Car insurance", "Tyres"]);
    r.tidy_on_server();

    // One listing without them: a listing may be wrong once; they stay, marked as not listed.
    let errors = r.sync();
    for gone in [cars, shops, trips, refunds, older] {
        assert!(r.s.mailbox.folder(gone).is_some_and(|f| f.unlisted && f.account == r.account), "{gone}: {errors:?}");
    }
    let new_cars = r.following("Shops/Cars").expect("the renamed folder is there under its new name");
    assert_eq!(r.subjects_in(new_cars), ["Car insurance", "Tyres"]);

    // Left out again. The renamed one's mail has its copy under the new name: it goes, and
    // nothing is left behind. The deleted one's mail is only here now: kept on this computer.
    let errors = r.sync();
    assert!(r.s.mailbox.folder(cars).is_none() && r.s.mailbox.folder(shops).is_none(), "{errors:?}");
    assert_eq!(r.named("Cars"), [new_cars]);
    assert_eq!(r.subjects_in(new_cars), ["Car insurance", "Tyres"]);
    assert_eq!(r.s.mailbox.messages.values().filter(|m| m.subject == "Tyres").count(), 1);
    let local = r.s.mailbox.local_account();
    for kept in [trips, refunds, older] {
        assert!(r.s.mailbox.folder(kept).is_some_and(|f| f.account == local && f.remote.is_empty()), "{kept}: {errors:?}");
    }
    assert_eq!(r.subjects_in(refunds), ["Refund"]);
    assert_eq!(r.subjects_in(older), ["Old refund"]);
    let above = r.s.mailbox.folder(trips).and_then(|f| f.parent).and_then(|p| r.s.mailbox.folder(p)).map(|f| f.name.clone());
    assert_eq!(above.as_deref(), Some("Kept from ada@example.org"));
    assert!(errors.iter().any(|e| e.contains("removed") && e.contains("\"Shops\"")), "{errors:?}");
    assert!(errors.iter().any(|e| e.contains("kept on this computer") && e.contains("\"Trips\"")), "{errors:?}");
    assert!(r.following("Home").is_some() && r.following("Shops").is_some() && r.following("INBOX").is_some());
    assert!(r.s.mailbox.folders.iter().all(|f| !f.unlisted));
    // Nothing is made on the server for what was kept.
    let errors = r.sync();
    assert!(errors.is_empty(), "{errors:?}");
    assert!(!r.imap.world().mailboxes.iter().any(|m| m.raw.contains("Trips")));
}
