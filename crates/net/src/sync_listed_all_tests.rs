// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! #2208: a folder list cut at its caps (more mailboxes than the client keeps) is not a listing
//! of every folder, even when the folders of mail in what was kept are few: a folder here that
//! it leaves out may still be on the server, and is never taken for gone.

use mailcraft_model::{AccountKind, Server};

use super::*;
use crate::fake::{Fake, FakeImap, FakeMailbox, ImapWorld};

const PASSWORD: &str = "hunter2";

fn mailbox(raw: &str, flags: &str) -> FakeMailbox {
    FakeMailbox { raw: raw.into(), flags: flags.into(), uid_validity: 7, messages: Vec::new(), refuse_open: false, next_uid: 0 }
}

fn request(imap: &FakeImap) -> SyncRequest {
    let account = Account {
        id: 7,
        email: "ada@example.org".into(),
        kind: AccountKind::Imap,
        incoming: Some(Server { host: "127.0.0.1".into(), port: imap.port, security: Security::None }),
        username: "ada".into(),
        ..Default::default()
    };
    SyncRequest { account, password: PASSWORD.into(), ..Default::default() }
}

fn run(imap: &FakeImap) -> SyncResult {
    let mut whole = SyncResult::default();
    sync_as(&request(imap), Limits::in_pieces(), Host::default(), &AtomicBool::new(false), &mut |piece| whole.absorb(piece));
    whole
}

/// An Inbox, `levels` levels that hold no mail, then `Projects`.
fn world(levels: usize) -> ImapWorld {
    let mut mailboxes = vec![mailbox("INBOX", "\\HasNoChildren")];
    mailboxes.extend((0..levels).map(|n| mailbox(&format!("Level{n}"), "\\Noselect")));
    mailboxes.push(mailbox("Projects", "\\HasNoChildren"));
    ImapWorld { user: "ada".into(), password: PASSWORD.into(), mailboxes, ..Default::default() }
}

#[test]
fn a_list_cut_at_its_cap_is_not_every_folder() {
    // Within the cap: every folder.
    let whole = run(&Fake::imap(world(10)));
    assert!(whole.listed_all && whole.listed.iter().any(|f| f.remote == "Projects"), "{:?}", whole.errors);
    // Past it: `Projects` is cut off, and the list says nothing of what it left out.
    let cut = run(&Fake::imap(world(12_000)));
    assert!(!cut.listed.iter().any(|f| f.remote == "Projects"));
    assert!(!cut.listed_all);
    // What it kept is listed, and the owner is told that more was left out.
    assert!(cut.listed.iter().any(|f| f.remote == "INBOX"));
    assert!(cut.errors.iter().any(|e| e.contains("folders")), "{:?}", cut.errors);
}
