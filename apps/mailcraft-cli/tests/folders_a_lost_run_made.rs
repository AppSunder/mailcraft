// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Folders made here whose mail a run put on an IMAP server, and whose answer was never kept (the
//! program closed): the next runs, taken in piece by piece as the app takes them, find the
//! mailboxes that run made and tie the waiting folders to them (#2036). Never a second folder for
//! the same mailbox, with the mail here twice and the first folder waiting for good. Against the
//! in-process fake IMAP server; every message is invented and nothing leaves this machine.
#![cfg(not(target_arch = "wasm32"))]
#![allow(dead_code)]

#[path = "../../../crates/net/src/fake.rs"]
mod fake;

use std::sync::atomic::AtomicBool;

use fake::{Fake, FakeImap, FakeMailbox, FakeMessage, ImapWorld};
use mailcraft_engine::Session;
use mailcraft_engine::cmd::account::{SyncTotals, apply_sync, apply_sync_part, sync_request};
use mailcraft_model::{Address, Body, FolderKind, Id, Mailbox, Message, Pending};
use serde_json::{Value, json};

const PASSWORD: &str = "hunter2";
/// Friday 2027-01-15 08:00 UTC.
const NOW: i64 = 1_800_000_000;

fn mailbox(raw: &str, flags: &str, uid_validity: u32) -> FakeMailbox {
    FakeMailbox { raw: raw.into(), flags: flags.into(), uid_validity, messages: Vec::new(), refuse_open: false, next_uid: 0 }
}

/// A message on the server.
fn on_server(uid: u32, subject: &str) -> FakeMessage {
    let body = format!(
        "From: Bob <bob@example.org>\r\nTo: Ada <ada@example.org>\r\nSubject: {subject}\r\nDate: Tue, 01 Jul 2003 10:52:37 +0200\r\n\
         Message-ID: <{}@example.org>\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nThe body of {subject}.\r\n",
        subject.to_lowercase()
    );
    FakeMessage { uid, flags: "\\Seen".into(), internal_date: " 1-Jul-2003 09:52:37 +0000".into(), body: body.into_bytes(), claimed_size: None }
}

/// The same message, its Message-ID written without the angle brackets, as some programs write it.
fn bare_id(mut message: FakeMessage) -> FakeMessage {
    let text = String::from_utf8(message.body).unwrap();
    let start = text.find("Message-ID: <").unwrap() + "Message-ID: ".len();
    let end = start + text[start..].find('>').unwrap();
    message.body = format!("{}{}{}", &text[..start], &text[start + 1..end], &text[end + 1..]).into_bytes();
    message
}

/// The same message with another Message-ID (`id`, without angle brackets).
fn with_id(mut message: FakeMessage, id: &str) -> FakeMessage {
    let text = String::from_utf8(message.body).unwrap();
    let start = text.find("Message-ID: <").unwrap() + "Message-ID: <".len();
    let end = start + text[start..].find('>').unwrap();
    message.body = format!("{}{id}{}", &text[..start], &text[end..]).into_bytes();
    message
}

/// A server whose levels are parted by `.`, as the reporter's (`Clients.Acme`).
fn dotted() -> ImapWorld {
    ImapWorld { delimiter: Some('.'), ..world() }
}

fn world() -> ImapWorld {
    ImapWorld {
        user: "ada@example.org".into(),
        password: PASSWORD.into(),
        can_move: true,
        uidplus: true,
        mailboxes: vec![mailbox("INBOX", "\\HasNoChildren", 11), mailbox("Trash", "\\HasNoChildren \\Trash", 12)],
        ..Default::default()
    }
}

fn servers(imap: &FakeImap) -> Value {
    json!({
        "email": "ada@example.org", "displayName": "Ada",
        "incoming": {"host": "127.0.0.1", "port": imap.port, "security": "none"},
        "outgoing": {"host": "127.0.0.1", "port": 1, "security": "none"},
    })
}

/// One Send/Receive taken in as the app takes it: piece by piece, in the order they come. The
/// problems it said.
fn run_in_pieces(s: &mut Session, account: Id) -> Vec<String> {
    let mut request = sync_request(s, account).unwrap();
    request.password = PASSWORD.into();
    let mut pieces = Vec::new();
    mailcraft_net::sync_with(&request, &AtomicBool::new(false), &mut |piece| pieces.push(piece));
    let mut totals = SyncTotals::default();
    let mut said = Vec::new();
    for piece in pieces {
        said.extend(piece.errors.clone());
        apply_sync_part(s, &mut totals, piece).unwrap();
    }
    assert!(s.mailbox.clone().repair().is_empty(), "{:?}", s.mailbox.clone().repair());
    said
}

/// One Send/Receive taken in whole.
fn run_whole(s: &mut Session, account: Id) -> Vec<String> {
    let mut request = sync_request(s, account).unwrap();
    request.password = PASSWORD.into();
    let result = mailcraft_net::sync(&request);
    let said = result.errors.clone();
    apply_sync(s, result).unwrap();
    said
}

/// A message on this computer, in folder `folder` of the local account.
fn local(s: &mut Session, folder: Id, subject: &str) -> Id {
    let m = Message {
        folder,
        subject: subject.into(),
        message_id: format!("{}@example.org", subject.to_lowercase()),
        from: Address::new("Bob", "bob@example.org"),
        read: true,
        date: NOW - 7_200,
        received: NOW - 7_000,
        body: Body { text: format!("All of {subject}."), html: None },
        ..Default::default()
    };
    s.mailbox.add_message(m).unwrap()
}

struct Rig {
    imap: FakeImap,
    s: Session,
    account: Id,
    /// The folder of the local account mail is moved from.
    kept: Id,
}

impl Rig {
    /// The IMAP account read once, and a folder of the local account.
    fn new() -> Rig {
        Rig::with(world())
    }

    /// The same, against a server of its own.
    fn with(world: ImapWorld) -> Rig {
        let imap = Fake::imap(world);
        let mut s = Session::at(Mailbox::with_local_account("", ""), NOW, 0);
        let account = s.run("account.add", &servers(&imap)).unwrap()["id"].as_u64().unwrap();
        assert_eq!(run_in_pieces(&mut s, account), Vec::<String>::new());
        let local_account = s.mailbox.local_account();
        let kept = s.mailbox.add_folder(local_account, None, "Kept").unwrap();
        Rig { imap, s, account, kept }
    }

    /// A folder made here under `parent`.
    fn made_here(&mut self, parent: Id, name: &str) -> Id {
        self.s.run("folder.new", &json!({"parent": parent, "name": name})).unwrap()["id"].as_u64().unwrap()
    }

    /// A folder made here at the top of the account.
    fn made_at_top(&mut self, name: &str) -> Id {
        self.s.run("folder.new", &json!({"parent": null, "account": self.account, "name": name})).unwrap()["id"].as_u64().unwrap()
    }

    /// A message from the local account moved into `folder`.
    fn moved_into(&mut self, folder: Id, subject: &str) -> Id {
        let id = local(&mut self.s, self.kept, subject);
        self.s.run("mail.move", &json!({"ids": [id], "folder": folder})).unwrap();
        id
    }

    /// A run that puts what waits on the server, after which the program closes before what it
    /// brought back is kept: the mailbox file is as it was before it.
    fn lost_run(&mut self) {
        let saved = serde_json::to_value(&self.s.mailbox).unwrap();
        let mut request = sync_request(&self.s, self.account).unwrap();
        request.password = PASSWORD.into();
        let _lost = mailcraft_net::sync(&request);
        self.s = Session::at(serde_json::from_value::<Mailbox>(saved).unwrap(), NOW, 0);
    }

    fn inbox(&self) -> Id {
        self.s.mailbox.folder_of_kind(self.account, FolderKind::Inbox).unwrap()
    }

    /// The account's folders that follow server mailbox `remote`.
    fn following(&self, remote: &str) -> Vec<Id> {
        self.s.mailbox.folders.iter().filter(|f| f.account == self.account && f.remote == remote).map(|f| f.id).collect()
    }

    /// How many messages here have that subject, and the UIDs they have.
    fn here(&self, subject: &str) -> Vec<u32> {
        self.s.mailbox.messages.values().filter(|m| m.subject == subject).map(|m| m.uid).collect()
    }

    /// The subjects the server has in a mailbox.
    fn on_server(&self, raw: &str) -> usize {
        self.imap.world().mailbox(raw).messages.len()
    }

    /// The folders here that hold a message with that subject, one for each copy.
    fn where_is(&self, subject: &str) -> Vec<Id> {
        self.s.mailbox.messages.values().filter(|m| m.subject == subject).map(|m| m.folder).collect()
    }
}

#[test]
fn the_mailbox_a_lost_run_made_is_the_waiting_folders_and_its_mail_is_here_once() {
    let mut r = Rig::new();
    let inbox = r.inbox();
    let acme = r.made_here(inbox, "Acme");
    r.moved_into(acme, "Report");
    r.lost_run();
    assert_eq!(r.on_server("INBOX/Acme"), 1);
    assert_eq!(r.s.mailbox.folder(acme).map(|f| f.remote.clone()), Some(String::new()));
    for _ in 0..2 {
        assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
        assert_eq!(r.following("INBOX/Acme"), [acme]);
        assert_eq!(r.here("Report"), [1]);
    }
    // And what is moved there afterwards goes up, as into any folder the server has.
    r.moved_into(acme, "Second");
    assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
    assert_eq!(r.on_server("INBOX/Acme"), 2);
    assert_eq!(r.here("Second").len(), 1);
    assert_eq!(r.following("INBOX/Acme"), [acme]);
}

#[test]
fn a_folder_under_another_made_here_is_tied_by_its_whole_path() {
    // As reported on #2036: "Clients" and "Acme" under it, both made here, mail only in "Acme".
    // The run makes `INBOX/Clients/Acme` alone, and the server lists no `INBOX/Clients`.
    let mut r = Rig::new();
    let inbox = r.inbox();
    let clients = r.made_here(inbox, "Clients");
    let acme = r.made_here(clients, "Acme");
    r.moved_into(acme, "Report");
    r.lost_run();
    assert_eq!(r.on_server("INBOX/Clients/Acme"), 1);
    let folders = r.s.mailbox.folders.len();
    for _ in 0..2 {
        assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
        assert_eq!(r.following("INBOX/Clients/Acme"), [acme]);
        assert_eq!(r.s.mailbox.folder(acme).and_then(|f| f.parent), Some(clients));
        assert_eq!(r.s.mailbox.folders.len(), folders, "no folder is made for it beside the one waiting");
        assert_eq!(r.here("Report"), [1]);
    }
}

/// A guard rather than a regression test: taken in whole (`sync` + `apply_sync`, as the other
/// end-to-end tests take a run), `created` is applied before the list, and this was right before
/// #2036 too. It keeps the whole-run path from drifting apart from the piece-by-piece one.
#[test]
fn taken_in_whole_the_same_run_ties_the_same_folder() {
    let mut r = Rig::new();
    let inbox = r.inbox();
    let acme = r.made_here(inbox, "Acme");
    r.moved_into(acme, "Report");
    r.lost_run();
    assert_eq!(run_whole(&mut r.s, r.account), Vec::<String>::new());
    assert_eq!(r.following("INBOX/Acme"), [acme]);
    assert_eq!(r.here("Report"), [1]);
}

#[test]
fn as_reported_folders_at_the_top_of_a_server_that_parts_levels_with_dots() {
    let mut r = Rig::with(dotted());
    let clients = r.made_at_top("Clients");
    let acme = r.made_here(clients, "Acme");
    r.moved_into(acme, "Report");
    r.lost_run();
    assert_eq!(r.on_server("Clients.Acme"), 1);
    let folders = r.s.mailbox.folders.len();
    for _ in 0..2 {
        assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
        assert_eq!(r.following("Clients.Acme"), [acme]);
        assert_eq!(r.s.mailbox.folders.len(), folders);
        assert_eq!(r.here("Report"), [1]);
    }
}

#[test]
fn a_folder_at_the_top_is_tied_under_the_servers_personal_prefix() {
    // cPanel and Courier keep everything under `INBOX.` (RFC 2342): a folder made at the top here
    // is `INBOX.Acme` there.
    let mut world = dotted();
    world.namespace = Some(("INBOX.".into(), ".".into()));
    world.mailboxes = vec![mailbox("INBOX", "\\HasChildren", 11), mailbox("INBOX.Trash", "\\HasNoChildren \\Trash", 12)];
    let mut r = Rig::with(world);
    let acme = r.made_at_top("Acme");
    r.moved_into(acme, "Report");
    r.lost_run();
    assert_eq!(r.on_server("INBOX.Acme"), 1);
    let folders = r.s.mailbox.folders.len();
    for _ in 0..2 {
        assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
        assert_eq!(r.following("INBOX.Acme"), [acme]);
        assert_eq!(r.s.mailbox.folders.len(), folders);
        assert_eq!(r.here("Report"), [1]);
    }
}

#[test]
fn a_name_with_the_delimiter_in_it_is_tied_as_the_server_made_it() {
    // The level `J. Smith` can't hold the `.` that parts the levels: the server makes `J_ Smith`.
    let mut r = Rig::with(dotted());
    let smith = r.made_at_top("J. Smith");
    r.moved_into(smith, "Report");
    r.lost_run();
    assert_eq!(r.on_server("J_ Smith"), 1);
    assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
    assert_eq!(r.following("J_ Smith"), [smith]);
    assert_eq!(r.here("Report"), [1]);
}

#[test]
fn mail_moved_within_the_account_into_a_folder_made_here_is_there_once() {
    let mut world = world();
    world.mailboxes[0].messages = vec![on_server(1, "Hello")];
    let mut r = Rig::with(world);
    let hello = r.s.mailbox.messages.values().find(|m| m.subject == "Hello").map(|m| m.id).unwrap();
    let inbox = r.inbox();
    let acme = r.made_here(inbox, "Acme");
    r.s.run("mail.move", &json!({"ids": [hello], "folder": acme})).unwrap();
    r.lost_run();
    assert_eq!(r.on_server("INBOX/Acme"), 1);
    for _ in 0..2 {
        assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
        assert_eq!(r.following("INBOX/Acme"), [acme]);
        let copies: Vec<Id> = r.s.mailbox.messages.values().filter(|m| m.subject == "Hello").map(|m| m.folder).collect();
        assert_eq!(copies, [acme]);
    }
}

#[test]
fn the_owners_own_folder_is_never_tied_to_the_level_that_holds_others_folders() {
    // The owner's folder "shared", made here at the top, waits for its mail to go up; then
    // another user shares a folder with the account, under `shared/`, a level the server lists as
    // no mailbox. That level is not the owner's folder.
    let mut world = world();
    world.namespace = Some((String::new(), "/".into()));
    world.namespace_others = "((\"shared/\" \"/\")) NIL".into();
    let mut r = Rig::with(world);
    let own = r.made_at_top("shared");
    r.moved_into(own, "Report");
    r.imap.world().mailboxes.push(mailbox("shared", "\\Noselect \\HasChildren", 0));
    r.imap.world().mailboxes.push(mailbox("shared/alice/Projects", "\\HasNoChildren", 31));
    run_in_pieces(&mut r.s, r.account);
    let folder = r.s.mailbox.folder(own).unwrap();
    assert_eq!((folder.remote.as_str(), folder.holds_only), ("", false));
    assert_eq!(r.here("Report"), [0]);
}

#[test]
fn a_parent_made_here_is_tied_to_the_level_a_server_lists_as_a_mailbox_of_its_own() {
    // A server that makes the levels above a new mailbox as mailboxes of their own, as RFC 3501
    // says it should (6.3.3): `INBOX/Clients` is there to open as well as `INBOX/Clients/Acme`.
    // It is the mailbox of "Clients" here, not a new folder's; mail moved into "Clients" afterwards
    // goes up into it.
    let mut r = Rig::new();
    let inbox = r.inbox();
    let clients = r.made_here(inbox, "Clients");
    let acme = r.made_here(clients, "Acme");
    r.moved_into(acme, "Report");
    r.lost_run();
    r.imap.world().mailboxes.push(mailbox("INBOX/Clients", "\\HasChildren", 41));
    let folders = r.s.mailbox.folders.len();
    assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
    assert_eq!(r.following("INBOX/Clients"), [clients]);
    assert_eq!(r.following("INBOX/Clients/Acme"), [acme]);
    assert_eq!(r.s.mailbox.folders.len(), folders, "no folder is made for either beside the ones waiting");
    r.moved_into(clients, "Brief");
    assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
    assert_eq!(r.on_server("INBOX/Clients"), 1);
    assert_eq!(r.following("INBOX/Clients"), [clients]);
}

#[test]
fn a_parent_here_with_mail_of_its_own_is_never_tied_for_its_level() {
    // The same, but "Clients" holds a message that isn't waiting to go up: no level the run made
    // stands for such a folder, and it is left as it was.
    let mut r = Rig::new();
    let inbox = r.inbox();
    let clients = r.made_here(inbox, "Clients");
    let acme = r.made_here(clients, "Acme");
    r.moved_into(acme, "Report");
    r.lost_run();
    local(&mut r.s, clients, "Kept here");
    r.imap.world().mailboxes.push(mailbox("INBOX/Clients", "\\HasChildren", 41));
    run_in_pieces(&mut r.s, r.account);
    assert_eq!(r.s.mailbox.folder(clients).map(|f| f.remote.clone()), Some(String::new()));
    assert_eq!(r.following("INBOX/Clients/Acme"), [acme]);
    assert_eq!(r.s.mailbox.messages.values().filter(|m| m.subject == "Kept here").map(|m| m.folder).collect::<Vec<_>>(), [clients]);
    // The level has a folder of its own here, as before.
    assert_eq!(r.following("INBOX/Clients").len(), 1);
}

#[test]
fn a_level_above_two_parents_made_here_is_tied_all_the_way_up() {
    // "Clients" › "Sub" › "Acme", all made here; the server lists `INBOX/Clients` and
    // `INBOX/Clients/Sub` as mailboxes of their own too.
    let mut r = Rig::new();
    let inbox = r.inbox();
    let clients = r.made_here(inbox, "Clients");
    let sub = r.made_here(clients, "Sub");
    let acme = r.made_here(sub, "Acme");
    r.moved_into(acme, "Report");
    r.lost_run();
    r.imap.world().mailboxes.push(mailbox("INBOX/Clients", "\\HasChildren", 41));
    r.imap.world().mailboxes.push(mailbox("INBOX/Clients/Sub", "\\HasChildren", 42));
    let folders = r.s.mailbox.folders.len();
    assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
    assert_eq!(
        (r.following("INBOX/Clients"), r.following("INBOX/Clients/Sub"), r.following("INBOX/Clients/Sub/Acme")),
        (vec![clients], vec![sub], vec![acme])
    );
    assert_eq!(r.s.mailbox.folders.len(), folders);
}

#[test]
fn a_big_import_into_a_tree_ties_the_parent_whose_mail_is_still_to_go_up() {
    // No run cut off: more mail is moved into "Acme" than a run puts on the server (`MAX_PLACES`),
    // and a message into "Clients" after it. The first run makes `INBOX/Clients/Acme`, and the
    // server then lists `INBOX/Clients` too, before the run that would make it for "Clients".
    let mut r = Rig::new();
    let inbox = r.inbox();
    let clients = r.made_here(inbox, "Clients");
    let acme = r.made_here(clients, "Acme");
    for n in 0..401 {
        r.moved_into(acme, &format!("Part {n}"));
    }
    r.moved_into(clients, "Brief");
    assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
    assert_eq!(r.following("INBOX/Clients/Acme"), [acme]);
    r.imap.world().mailboxes.push(mailbox("INBOX/Clients", "\\HasChildren", 41));
    let folders = r.s.mailbox.folders.len();
    for _ in 0..4 {
        assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
        assert_eq!(r.following("INBOX/Clients"), [clients]);
        assert_eq!(r.s.mailbox.folders.len(), folders);
    }
    assert_eq!((r.on_server("INBOX/Clients/Acme"), r.on_server("INBOX/Clients")), (401, 1));
}

#[test]
fn a_parent_here_of_another_name_is_never_tied_to_the_level_its_child_lies_under() {
    // `Work/Acme` lies under a level the server lists as no mailbox, so "Acme" is at the top here;
    // the owner moves it into a new, empty folder "Projects" (a move here isn't made on the
    // server). Later another program makes `Work` a mailbox with mail in it. "Projects" is not
    // `Work`: the trees differ, and nothing is tied.
    let mut world = world();
    world.mailboxes.push(mailbox("Work", "\\Noselect \\HasChildren", 0));
    world.mailboxes.push(FakeMailbox { messages: vec![on_server(1, "Plan")], ..mailbox("Work/Acme", "\\HasNoChildren", 51) });
    let mut r = Rig::with(world);
    let acme = r.following("Work/Acme")[0];
    let projects = r.made_at_top("Projects");
    r.s.run("folder.move", &json!({"id": acme, "parent": projects})).unwrap();
    {
        let mut world = r.imap.world();
        let work = world.mailboxes.iter_mut().find(|m| m.raw == "Work").unwrap();
        (work.flags, work.uid_validity, work.messages) = ("\\HasChildren".into(), 52, vec![on_server(1, "Agenda")]);
    }
    run_in_pieces(&mut r.s, r.account);
    assert_eq!(r.s.mailbox.folder(projects).map(|f| f.remote.clone()), Some(String::new()));
    let work = r.following("Work");
    assert_eq!(work.len(), 1);
    assert_ne!(work[0], projects);
    let agenda: Vec<Id> = r.s.mailbox.messages.values().filter(|m| m.subject == "Agenda").map(|m| m.folder).collect();
    assert_eq!(agenda, work);
}

#[test]
fn a_child_moved_under_a_new_parent_after_its_mailbox_was_made_ties_nothing_above_it() {
    // On a server that parts levels with `.`: "Clients" › "Acme" made here, and its mailbox made
    // by a run as usual. The owner then makes "Old" in "Clients" and moves "Acme" into it, and
    // the server lists `Clients` as a mailbox. "Old" is not `Clients`.
    let mut r = Rig::with(dotted());
    let clients = r.made_at_top("Clients");
    let acme = r.made_here(clients, "Acme");
    r.moved_into(acme, "Report");
    assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
    assert_eq!(r.following("Clients.Acme"), [acme]);
    let old = r.made_here(clients, "Old");
    r.s.run("folder.move", &json!({"id": acme, "parent": old})).unwrap();
    r.imap.world().mailboxes.push(mailbox("Clients", "\\HasChildren", 41));
    run_in_pieces(&mut r.s, r.account);
    assert_eq!(r.s.mailbox.folder(old).map(|f| f.remote.clone()), Some(String::new()));
    assert!(!r.following("Clients").contains(&old));
}

#[test]
fn a_mailbox_another_program_made_meanwhile_is_the_waiting_folders_and_mail_goes_both_ways() {
    // Before the run that would make it, another mail program makes `INBOX/Acme`, with a message
    // of its own in it. It is the mailbox of "Acme" here, which waits for one: the message moved
    // into "Acme" here goes up into it, the server's comes down into "Acme", and neither is here
    // twice.
    let mut r = Rig::new();
    let inbox = r.inbox();
    let acme = r.made_here(inbox, "Acme");
    r.moved_into(acme, "Report");
    r.imap.world().mailboxes.push(FakeMailbox { messages: vec![on_server(1, "Plan")], next_uid: 2, ..mailbox("INBOX/Acme", "\\HasNoChildren", 61) });
    let folders = r.s.mailbox.folders.len();
    for _ in 0..2 {
        assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
        assert_eq!(r.following("INBOX/Acme"), [acme]);
        assert_eq!(r.s.mailbox.folders.len(), folders);
        assert_eq!(r.on_server("INBOX/Acme"), 2);
        assert_eq!((r.where_is("Report"), r.where_is("Plan")), (vec![acme], vec![acme]));
    }
}

#[test]
fn of_two_waiting_folders_that_would_be_made_as_one_mailbox_one_has_it_and_the_other_is_told() {
    // On a server that parts levels with `.`, "J. Smith" is made as `J_ Smith`, the name of the
    // other folder (`name_below`). Only one of the two can have that mailbox, whether a run that
    // was cut off made it, another program made it, or this run makes it: "J. Smith", whose
    // message is put there first. The other's mail stays here, where it is, and its folder
    // waits; it is told why.
    for (lost, meanwhile) in [(true, false), (false, true), (false, false)] {
        let mut r = Rig::with(dotted());
        let dotted_name = r.made_at_top("J. Smith");
        let plain = r.made_at_top("J_ Smith");
        r.moved_into(dotted_name, "Report");
        r.moved_into(plain, "Brief");
        if lost {
            r.lost_run();
        }
        if meanwhile {
            r.imap.world().mailboxes.push(mailbox("J_ Smith", "\\HasNoChildren", 61));
        }
        for _ in 0..2 {
            let said = run_in_pieces(&mut r.s, r.account);
            assert_eq!(said.len(), 1, "{said:?}");
            assert!(said[0].contains("another folder of that name"), "{said:?}");
            assert_eq!(r.following("J_ Smith"), [dotted_name], "lost: {lost}, meanwhile: {meanwhile}");
            assert_eq!(r.s.mailbox.folder(plain).map(|f| f.remote.clone()), Some(String::new()));
            assert_eq!((r.where_is("Report"), r.where_is("Brief")), (vec![dotted_name], vec![plain]), "lost: {lost}, meanwhile: {meanwhile}");
            assert_eq!(r.on_server("J_ Smith"), 1, "lost: {lost}, meanwhile: {meanwhile}");
        }
    }
}

#[test]
fn of_two_waiting_folders_the_one_the_cut_off_run_made_the_mailbox_for_has_it() {
    // The push takes the moves by the mailbox they leave, each in the order it is first spoken
    // of, so the run that was cut off made `J_ Smith` for "J. Smith" (its mail leaves the Inbox,
    // spoken of first), though the move into "J_ Smith" (from the Trash) was made before it.
    // "J_ Smith" is told, once a run, also when one of the two messages moved into it is no
    // longer in the Trash by the next run (another program removed it): that move is then over.
    // The same when that run was cut off as the mailbox was made, before any mail was put there:
    // then only the push's order says which folder it was made for.
    for (gone, cut) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut world = dotted();
        world.mailboxes[0].messages = vec![on_server(1, "First"), on_server(2, "Hello")];
        world.mailboxes[1].messages = vec![on_server(1, "Old"), on_server(2, "Older")];
        let mut r = Rig::with(world);
        let id = |r: &Rig, subject: &str| r.s.mailbox.messages.values().find(|m| m.subject == subject).map(|m| m.id).unwrap();
        let (first, hello, old, older) = (id(&r, "First"), id(&r, "Hello"), id(&r, "Old"), id(&r, "Older"));
        let trash = r.s.mailbox.folder_of_kind(r.account, FolderKind::Deleted).unwrap();
        let dotted_name = r.made_at_top("J. Smith");
        let plain = r.made_at_top("J_ Smith");
        r.s.run("mail.move", &json!({"ids": [first], "folder": trash})).unwrap();
        r.s.run("mail.move", &json!({"ids": [old, older], "folder": plain})).unwrap();
        r.s.run("mail.move", &json!({"ids": [hello], "folder": dotted_name})).unwrap();
        r.imap.world().hang_up_on = cut.then(|| "SUBSCRIBE".to_string());
        r.lost_run();
        r.imap.world().hang_up_on = None;
        assert_eq!(r.on_server("J_ Smith"), usize::from(!cut));
        if gone {
            r.imap.world().mailbox("Trash").messages.retain(|m| !String::from_utf8_lossy(&m.body).contains("Subject: Old\r\n"));
        }
        for _ in 0..2 {
            let said = run_in_pieces(&mut r.s, r.account);
            assert_eq!(said.len(), 1, "gone: {gone}, cut: {cut}: {said:?}");
            assert!(said[0].contains("another folder of that name"), "{said:?}");
            assert_eq!(r.following("J_ Smith"), [dotted_name], "gone: {gone}, cut: {cut}");
            assert_eq!(
                (r.where_is("Hello"), r.where_is("Old"), r.where_is("Older")),
                (vec![dotted_name], vec![plain], vec![plain]),
                "gone: {gone}, cut: {cut}"
            );
            assert_eq!(r.on_server("J_ Smith"), 1);
            let waits = |message: Id| r.s.mailbox.pending.iter().any(|p| matches!(p, Pending::Move { message: m, .. } if *m == message));
            assert_eq!((waits(old), waits(older)), (!gone, true), "gone: {gone}");
        }
    }
}

/// How the run that was cut off came to make `J_ Smith` for the folder the push comes to second.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Passed {
    /// "J. Smith" first: its one message, moved from the Inbox, had gone; that of "J_ Smith" is
    /// moved from the Inbox too.
    Moved,
    /// The same, and that of "J_ Smith" is put there from this computer.
    Placed,
    /// The same, and the one put there has the Message-ID of the one "J. Smith" waited for: the
    /// marker on it says whose it is.
    PlacedSameId,
    /// The same, on a server that flags `J_ Smith` as its junk once it is made (as one set up to
    /// mark well-known names does).
    PlacedSameIdJunk,
    /// "J_ Smith" first: the first of its two messages moved from the Inbox had gone, and
    /// "J. Smith"'s, moved between them, is the first still there.
    Between,
}

#[test]
fn of_two_waiting_folders_the_one_whose_mail_the_cut_off_run_put_there_has_it() {
    // A message moved into a folder that had gone from the Inbox (another program removed it)
    // before the run that was cut off makes no mailbox, so that run made `J_ Smith` for the
    // folder whose mail it came to next, and put that mail there. That folder has the mailbox,
    // though the push comes to the other first, and the other is told: once, or at every run
    // while a message of its own still waits. The same when the server flags `J_ Smith` as its
    // junk: the mail in it is that folder's, so it isn't the account's Junk folder's.
    for case in [Passed::Moved, Passed::Placed, Passed::PlacedSameId, Passed::PlacedSameIdJunk, Passed::Between] {
        let mut world = dotted();
        world.mailboxes[0].messages = match case {
            Passed::Moved => vec![on_server(1, "Hello"), on_server(2, "Other")],
            Passed::Placed => vec![on_server(1, "Hello")],
            // The Message-ID of "Other", which is moved into "J_ Smith" from this computer.
            Passed::PlacedSameId | Passed::PlacedSameIdJunk => vec![with_id(on_server(1, "Hello"), "other@example.org")],
            Passed::Between => vec![on_server(1, "Hello"), on_server(2, "Other"), on_server(3, "Third")],
        };
        let mut r = Rig::with(world);
        let id = |r: &Rig, subject: &str| r.s.mailbox.messages.values().find(|m| m.subject == subject).map(|m| m.id).unwrap();
        let hello = id(&r, "Hello");
        let dotted_name = r.made_at_top("J. Smith");
        let plain = r.made_at_top("J_ Smith");
        let mv = |r: &mut Rig, message: Id, folder: Id| r.s.run("mail.move", &json!({"ids": [message], "folder": folder})).unwrap();
        match case {
            Passed::Moved => {
                mv(&mut r, hello, dotted_name);
                let other = id(&r, "Other");
                mv(&mut r, other, plain);
            }
            Passed::Placed | Passed::PlacedSameId | Passed::PlacedSameIdJunk => {
                mv(&mut r, hello, dotted_name);
                r.moved_into(plain, "Other");
            }
            Passed::Between => {
                let (other, third) = (id(&r, "Other"), id(&r, "Third"));
                mv(&mut r, hello, plain);
                mv(&mut r, other, dotted_name);
                mv(&mut r, third, plain);
            }
        }
        r.imap.world().mailbox("INBOX").messages.retain(|m| !String::from_utf8_lossy(&m.body).contains("Subject: Hello"));
        r.lost_run();
        assert_eq!(r.on_server("J_ Smith"), 1);
        if case == Passed::PlacedSameIdJunk {
            r.imap.world().mailboxes.iter_mut().find(|m| m.raw == "J_ Smith").unwrap().flags = "\\HasNoChildren \\Junk".into();
        }
        let junk = r.s.mailbox.folder_of_kind(r.account, FolderKind::Junk).unwrap();
        let (owner, other) = if case == Passed::Between { (dotted_name, plain) } else { (plain, dotted_name) };
        for run in 0..2 {
            let said = run_in_pieces(&mut r.s, r.account);
            let told = if case == Passed::Between { 1 } else { 1 - run };
            assert_eq!(said.len(), told, "{case:?}, run {run}: {said:?}");
            assert!(said.iter().all(|line| line.contains("another folder of that name")), "{said:?}");
            assert_eq!(r.following("J_ Smith"), [owner], "{case:?}");
            assert_eq!(r.s.mailbox.folder(other).map(|f| f.remote.clone()), Some(String::new()));
            assert_eq!(r.s.mailbox.folder(junk).map(|f| f.remote.clone()), Some(String::new()), "{case:?}");
            assert_eq!(r.where_is("Other"), [if case == Passed::Between { dotted_name } else { plain }], "{case:?}");
            assert_eq!(r.where_is("Hello"), [if case == Passed::Between { plain } else { dotted_name }], "{case:?}");
            if case == Passed::Between {
                assert_eq!(r.where_is("Third"), [plain]);
            }
            assert_eq!(r.on_server("J_ Smith"), 1, "{case:?}");
        }
    }
}

/// Who has `J_ Smith`, the mailbox "J. Smith" made here would be made as, when a message is put
/// into "2026" under "J. Smith".
#[derive(Clone, Copy, Debug, PartialEq)]
enum Above {
    /// "J_ Smith", which follows it.
    Follows,
    /// "J_ Smith", made here too, which this run makes it for (its message, moved from the Inbox,
    /// goes before the one put there from this computer).
    MadeNow,
    /// The same, made by a run that was cut off.
    Lost,
}

#[test]
fn a_folder_is_never_made_inside_the_mailbox_another_folder_here_has() {
    // On a server that parts levels with `.`, "J. Smith" would be made as `J_ Smith`, which
    // another folder here has. "2026", made under "J. Smith", would be made as `J_ Smith.2026`,
    // inside that folder's mailbox, where it isn't "J. Smith"'s: it waits instead, as "J. Smith"
    // would, and the owner is told why at every run while its message waits.
    for case in [Above::Follows, Above::MadeNow, Above::Lost] {
        let mut world = dotted();
        world.mailboxes[0].messages = vec![on_server(1, "Hello")];
        if case == Above::Follows {
            world.mailboxes.push(mailbox("J_ Smith", "\\HasNoChildren", 61));
        }
        let mut r = Rig::with(world);
        let plain = if case == Above::Follows { r.following("J_ Smith")[0] } else { r.made_at_top("J_ Smith") };
        let dotted_name = r.made_at_top("J. Smith");
        let year = r.made_here(dotted_name, "2026");
        if case != Above::Follows {
            let hello = r.s.mailbox.messages.values().find(|m| m.subject == "Hello").map(|m| m.id).unwrap();
            r.s.run("mail.move", &json!({"ids": [hello], "folder": plain})).unwrap();
        }
        r.moved_into(year, "Report");
        if case == Above::Lost {
            r.lost_run();
        }
        for run in 0..2 {
            let said = run_in_pieces(&mut r.s, r.account);
            assert_eq!(said.len(), 1, "{case:?}, run {run}: {said:?}");
            assert!(said[0].contains("another folder of that name") && said[0].contains("J_ Smith"), "{case:?}: {said:?}");
            assert_eq!(r.following("J_ Smith"), [plain], "{case:?}");
            let inside: Vec<String> = r.imap.world().mailboxes.iter().map(|m| m.raw.clone()).filter(|raw| raw.starts_with("J_ Smith.")).collect();
            assert_eq!(inside, Vec::<String>::new(), "{case:?}, run {run}");
            assert_eq!(r.s.mailbox.folder(year).map(|f| f.remote.clone()), Some(String::new()), "{case:?}");
            assert_eq!(r.where_is("Report"), [year], "{case:?}");
        }
    }
}

#[test]
fn a_folder_is_made_inside_the_mailbox_this_run_gives_the_folder_above_it() {
    // The other side of the one above: this run makes `J_ Smith` for "J. Smith" (its message,
    // moved from the Inbox, goes first), so "2026" is made inside it, as `J_ Smith.2026`. Also
    // when "J_ Smith", made here too, waits for the same mailbox: that one is told.
    for rival in [false, true] {
        let mut world = dotted();
        world.mailboxes[0].messages = vec![on_server(1, "Hello")];
        let mut r = Rig::with(world);
        let dotted_name = r.made_at_top("J. Smith");
        let year = r.made_here(dotted_name, "2026");
        let hello = r.s.mailbox.messages.values().find(|m| m.subject == "Hello").map(|m| m.id).unwrap();
        r.s.run("mail.move", &json!({"ids": [hello], "folder": dotted_name})).unwrap();
        r.moved_into(year, "Report");
        let plain = rival.then(|| r.made_at_top("J_ Smith"));
        if let Some(plain) = plain {
            r.moved_into(plain, "Brief");
        }
        let said = run_in_pieces(&mut r.s, r.account);
        assert_eq!(said.len(), usize::from(rival), "rival: {rival}: {said:?}");
        assert!(said.iter().all(|line| line.contains("another folder of that name")), "{said:?}");
        assert_eq!(r.following("J_ Smith"), [dotted_name], "rival: {rival}");
        assert_eq!(r.following("J_ Smith.2026"), [year], "rival: {rival}");
        assert_eq!((r.on_server("J_ Smith"), r.on_server("J_ Smith.2026")), (1, 1), "rival: {rival}");
        assert_eq!(r.where_is("Report"), [year]);
    }
}

/// Where the messages moved into the second folder had gone from, against the first folder's
/// mail, which makes the mailbox; and whether the connection is lost after it is made.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Gone {
    /// The Trash, which the push takes after the Inbox, where the first folder's message leaves.
    Later,
    /// The Inbox too.
    Same,
    /// The Trash, which the push takes first.
    Earlier,
    /// The Inbox too, and the connection is lost as the first folder's message is moved.
    SameCutAtTheMove,
    /// The Inbox too, and the connection is lost as the new mailbox is subscribed to.
    SameCutAtTheSubscribe,
    /// The Inbox, the first folder's message being one from this computer, and the connection
    /// is lost as it is put there.
    CutAtThePlace,
}

#[test]
fn of_two_waiting_folders_the_one_whose_moved_message_has_gone_is_told_when_this_run_makes_the_mailbox() {
    // This run makes `J_ Smith` for "J. Smith". The two messages moved into "J_ Smith" are no
    // longer where they were moved from (another program removed them), so those moves are over
    // and nothing of the folder's goes up. The folder can't have the mailbox either, and is told
    // once, as when its mail is still there, whichever move the push came to first, and also
    // when the connection is lost once the mailbox is made. The next run has nothing of it to
    // push, and says nothing.
    for case in [Gone::Later, Gone::Same, Gone::Earlier, Gone::SameCutAtTheMove, Gone::SameCutAtTheSubscribe, Gone::CutAtThePlace] {
        let placed = case == Gone::CutAtThePlace;
        let in_the_inbox = matches!(case, Gone::Same | Gone::SameCutAtTheMove | Gone::SameCutAtTheSubscribe | Gone::CutAtThePlace);
        let cut = match case {
            Gone::SameCutAtTheMove => Some("UID MOVE"),
            Gone::SameCutAtTheSubscribe => Some("SUBSCRIBE"),
            Gone::CutAtThePlace => Some("APPEND"),
            _ => None,
        };
        let mut world = dotted();
        let mut inbox = if placed { vec![] } else { vec![on_server(1, "Hello")] };
        let theirs = |uid: u32| vec![on_server(uid, "Old"), on_server(uid + 1, "Older")];
        if in_the_inbox {
            inbox.extend(theirs(inbox.len() as u32 + 1));
        } else {
            world.mailboxes[1].messages = theirs(1);
        }
        world.mailboxes[0].messages = inbox;
        let mut r = Rig::with(world);
        let id = |r: &Rig, subject: &str| r.s.mailbox.messages.values().find(|m| m.subject == subject).map(|m| m.id).unwrap();
        let (old, older) = (id(&r, "Old"), id(&r, "Older"));
        let dotted_name = r.made_at_top("J. Smith");
        let plain = r.made_at_top("J_ Smith");
        let first = |r: &mut Rig| {
            if placed {
                r.moved_into(dotted_name, "Hello");
            } else {
                let hello = id(r, "Hello");
                r.s.run("mail.move", &json!({"ids": [hello], "folder": dotted_name})).unwrap();
            }
        };
        let second = |r: &mut Rig| r.s.run("mail.move", &json!({"ids": [old, older], "folder": plain})).unwrap();
        if case == Gone::Earlier {
            second(&mut r);
            first(&mut r);
        } else {
            first(&mut r);
            second(&mut r);
        }
        let from = if in_the_inbox { "INBOX" } else { "Trash" };
        r.imap.world().mailbox(from).messages.retain(|m| !String::from_utf8_lossy(&m.body).contains("Subject: Old"));
        r.imap.world().hang_up_on = cut.map(String::from);
        for run in 0..2 {
            let said = run_in_pieces(&mut r.s, r.account);
            r.imap.world().hang_up_on = None;
            let told = said.iter().filter(|line| line.contains("another folder of that name")).count();
            assert_eq!(told, 1 - run, "{case:?}, run {run}: {said:?}");
            assert_eq!(said.len(), told + usize::from(cut.is_some() && run == 0), "{case:?}, run {run}: {said:?}");
            assert_eq!(r.following("J_ Smith"), [dotted_name], "{case:?}");
            assert_eq!(r.s.mailbox.folder(plain).map(|f| f.remote.clone()), Some(String::new()));
            assert_eq!((r.where_is("Hello"), r.where_is("Old"), r.where_is("Older")), (vec![dotted_name], vec![plain], vec![plain]), "{case:?}");
            assert_eq!(r.on_server("J_ Smith"), usize::from(cut.is_none() || run == 1), "{case:?}, run {run}");
        }
    }
}

#[test]
fn of_two_waiting_folders_the_one_a_message_was_moved_into_from_the_server_comes_first() {
    // The push moves the server's messages before it places any from elsewhere, so the run that
    // was cut off made `J_ Smith` for "J. Smith" (a message moved into it from the Inbox), not
    // for "J_ Smith" (one moved into it from this computer). "J_ Smith" is told. The same when
    // that run was cut off as the mailbox was made, before any mail was put there.
    for cut in [false, true] {
        let mut world = dotted();
        world.mailboxes[0].messages = vec![on_server(1, "Hello")];
        let mut r = Rig::with(world);
        let hello = r.s.mailbox.messages.values().find(|m| m.subject == "Hello").map(|m| m.id).unwrap();
        let plain = r.made_at_top("J_ Smith");
        let dotted_name = r.made_at_top("J. Smith");
        r.moved_into(plain, "Brief");
        r.s.run("mail.move", &json!({"ids": [hello], "folder": dotted_name})).unwrap();
        r.imap.world().hang_up_on = cut.then(|| "SUBSCRIBE".to_string());
        r.lost_run();
        r.imap.world().hang_up_on = None;
        assert_eq!(r.on_server("J_ Smith"), usize::from(!cut));
        for _ in 0..2 {
            let said = run_in_pieces(&mut r.s, r.account);
            assert_eq!(said.len(), 1, "cut: {cut}: {said:?}");
            assert!(said[0].contains("another folder of that name"), "{said:?}");
            assert_eq!(r.following("J_ Smith"), [dotted_name], "cut: {cut}");
            assert_eq!((r.where_is("Hello"), r.where_is("Brief")), (vec![dotted_name], vec![plain]), "cut: {cut}");
            assert_eq!(r.on_server("J_ Smith"), 1, "cut: {cut}");
        }
    }
}

#[test]
fn of_two_waiting_folders_one_whose_mail_waits_in_a_mailbox_the_server_no_longer_lists_comes_last() {
    // The move into "J. Smith" is spoken of first, but out of `Old`, which the server no longer
    // lists: the push makes nothing there (the move waits), so the run that was cut off made
    // `J_ Smith` for "J_ Smith", whose message it moved from the Inbox. That folder has it. The
    // same when that run was cut off as the mailbox was made, before any mail was put there.
    for cut in [false, true] {
        let mut world = dotted();
        world.mailboxes[0].messages = vec![on_server(1, "Hello")];
        world.mailboxes.push(FakeMailbox { messages: vec![on_server(1, "Part")], next_uid: 2, ..mailbox("Old", "\\HasNoChildren", 75) });
        let mut r = Rig::with(world);
        let id = |r: &Rig, subject: &str| r.s.mailbox.messages.values().find(|m| m.subject == subject).map(|m| m.id).unwrap();
        let (hello, part) = (id(&r, "Hello"), id(&r, "Part"));
        let dotted_name = r.made_at_top("J. Smith");
        let plain = r.made_at_top("J_ Smith");
        r.s.run("mail.move", &json!({"ids": [part], "folder": dotted_name})).unwrap();
        r.s.run("mail.move", &json!({"ids": [hello], "folder": plain})).unwrap();
        r.imap.world().mailboxes.retain(|m| m.raw != "Old");
        r.imap.world().hang_up_on = cut.then(|| "SUBSCRIBE".to_string());
        r.lost_run();
        r.imap.world().hang_up_on = None;
        assert_eq!(r.on_server("J_ Smith"), usize::from(!cut));
        for _ in 0..2 {
            let said = run_in_pieces(&mut r.s, r.account);
            assert_eq!(said.len(), 1, "cut: {cut}: {said:?}");
            assert!(said[0].contains("not on the server"), "{said:?}");
            assert_eq!(r.following("J_ Smith"), [plain], "cut: {cut}");
            assert_eq!((r.where_is("Hello"), r.where_is("Part")), (vec![plain], vec![dotted_name]), "cut: {cut}");
            assert_eq!(r.on_server("J_ Smith"), 1, "cut: {cut}");
            assert!(r.s.mailbox.pending.iter().any(|p| matches!(p, Pending::Move { message, .. } if *message == part)));
        }
    }
}

#[test]
fn the_mailbox_a_lost_run_made_for_mail_moved_out_of_a_mailbox_since_gone_is_the_folders() {
    // A cut-off run makes `Acme` for "Acme" made here, and moves a message into it out of `Old`,
    // which the server then no longer lists (another program removed it). The push makes nothing
    // in `Old` now, and says so, but `Acme` is still the folder's.
    let mut world = world();
    world.mailboxes.push(FakeMailbox { messages: vec![on_server(1, "Part")], next_uid: 2, ..mailbox("Old", "\\HasNoChildren", 75) });
    let mut r = Rig::with(world);
    let part = r.s.mailbox.messages.values().find(|m| m.subject == "Part").map(|m| m.id).unwrap();
    let acme = r.made_at_top("Acme");
    r.s.run("mail.move", &json!({"ids": [part], "folder": acme})).unwrap();
    r.lost_run();
    assert_eq!(r.on_server("Acme"), 1);
    r.imap.world().mailboxes.retain(|m| m.raw != "Old");
    for _ in 0..2 {
        let said = run_in_pieces(&mut r.s, r.account);
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(said[0].contains("not on the server"), "{said:?}");
        assert_eq!(r.following("Acme"), [acme]);
        assert_eq!(r.on_server("Acme"), 1);
    }
}

#[test]
fn a_folder_under_a_waiting_folder_is_never_made_inside_the_servers_junk_of_that_name() {
    // "Spam" made here, with "Sub" under it, each with mail waiting to go up, and the server has
    // its own `Spam`, flagged as its junk: that is the account's Junk folder's, as in the test
    // below. "Sub" isn't made inside the server's junk: it waits, as "Spam" does, and is told.
    let mut r = Rig::new();
    let spam = r.made_at_top("Spam");
    let sub = r.made_here(spam, "Sub");
    r.moved_into(spam, "Report");
    r.moved_into(sub, "Note");
    r.imap.world().mailboxes.push(FakeMailbox {
        messages: vec![on_server(1, "Offer")],
        next_uid: 2,
        ..mailbox("Spam", "\\HasNoChildren \\Junk", 61)
    });
    let junk = r.s.mailbox.folder_of_kind(r.account, FolderKind::Junk).unwrap();
    for _ in 0..2 {
        let said = run_in_pieces(&mut r.s, r.account);
        // Once for each folder.
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(said.iter().all(|line| line.contains("\"Spam\"") && line.contains("another folder of that name")), "{said:?}");
        assert_eq!(r.following("Spam"), [junk]);
        assert_eq!(r.s.mailbox.folder(sub).map(|f| f.remote.clone()), Some(String::new()));
        assert_eq!(r.imap.world().mailboxes.iter().filter(|m| m.raw.starts_with("Spam")).count(), 1);
        assert_eq!((r.where_is("Report"), r.where_is("Note"), r.where_is("Offer")), (vec![spam], vec![sub], vec![junk]));
    }
}

#[test]
fn a_mailbox_a_lost_run_made_for_a_folder_with_a_standard_name_is_that_folders() {
    // "Spam" made here, on a server with no junk mailbox: the account's Junk folder follows
    // nothing. The run that makes `Spam` for it and puts its mail there (placed, or moved from
    // the Inbox) is cut off. The list takes that name for the server's junk (no flag says so, the
    // name alone does), but the mailbox is the folder's own: its mail went there, and it is here
    // once. The name isn't the server's word, so the mailbox isn't even looked in: the
    // connection would go if it were (the push looks for nothing for a move whose message has
    // left the Inbox).
    for from_inbox in [false, true] {
        let mut world = world();
        if from_inbox {
            world.mailboxes[0].messages = vec![on_server(1, "Report")];
        }
        let mut r = Rig::with(world);
        let spam = r.made_at_top("Spam");
        if from_inbox {
            let report = r.s.mailbox.messages.values().find(|m| m.subject == "Report").map(|m| m.id).unwrap();
            r.s.run("mail.move", &json!({"ids": [report], "folder": spam})).unwrap();
        } else {
            r.moved_into(spam, "Report");
        }
        r.lost_run();
        assert_eq!(r.on_server("Spam"), 1);
        if from_inbox {
            r.imap.world().hang_up_on = Some("HEADER Message-ID".into());
        }
        let junk = r.s.mailbox.folder_of_kind(r.account, FolderKind::Junk).unwrap();
        for _ in 0..2 {
            assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new(), "from the Inbox: {from_inbox}");
            assert_eq!(r.following("Spam"), [spam], "from the Inbox: {from_inbox}");
            assert_eq!(r.s.mailbox.folder(junk).map(|f| f.remote.clone()), Some(String::new()));
            assert_eq!(r.where_is("Report"), [spam], "from the Inbox: {from_inbox}");
        }
    }
}

#[test]
fn a_mailbox_a_lost_run_made_that_the_server_then_flags_for_a_job_is_the_folders() {
    // "Junk" made here (the account's own is "Junk Email"), on a server that has no junk
    // mailbox but flags one called `Junk` once it is made (as a server set up to mark well-known
    // names does). The run that makes `Junk` for the folder and puts its mail there is cut off:
    // a message moved into it from elsewhere, or one moved from the Inbox. The mailbox holds the
    // folder's mail, so it is the folder's, as when that run's answer is kept, and the mail is
    // here once. So too when the owner then moves an older message of the Inbox into the folder
    // (the look finds the one the cut-off run moved behind it), when the moved message's
    // Message-ID has no angle brackets, and when the server then files three messages there
    // whose Message-IDs have the moved one's in them (the oldest are read first).
    let cases = [
        (false, false, false, false),
        (true, false, false, false),
        (true, true, false, false),
        (true, false, true, false),
        (true, false, false, true),
    ];
    for (from_inbox, then_older, bare, filed_since) in cases {
        let mut world = world();
        if from_inbox {
            let report = if bare { bare_id(on_server(2, "Report")) } else { on_server(2, "Report") };
            world.mailboxes[0].messages = vec![on_server(1, "Older"), report];
        }
        let mut r = Rig::with(world);
        let made = r.made_at_top("Junk");
        let id = |r: &Rig, subject: &str| r.s.mailbox.messages.values().find(|m| m.subject == subject).map(|m| m.id).unwrap();
        if from_inbox {
            let report = id(&r, "Report");
            r.s.run("mail.move", &json!({"ids": [report], "folder": made})).unwrap();
        } else {
            r.moved_into(made, "Report");
        }
        r.lost_run();
        assert_eq!(r.on_server("Junk"), 1);
        r.imap.world().mailboxes.iter_mut().find(|m| m.raw == "Junk").unwrap().flags = "\\HasNoChildren \\Junk".into();
        if filed_since {
            let mut world = r.imap.world();
            let junk = world.mailboxes.iter_mut().find(|m| m.raw == "Junk").unwrap();
            for n in 1..=3 {
                let uid = junk.next_uid.max(junk.messages.iter().map(|m| m.uid).max().unwrap_or(0) + 1);
                junk.next_uid = uid + 1;
                junk.messages.push(with_id(on_server(uid, &format!("Offer {n}")), &format!("{n}.report@example.org")));
            }
        }
        if then_older {
            let older = id(&r, "Older");
            r.s.run("mail.move", &json!({"ids": [older], "folder": made})).unwrap();
        }
        let junk = r.s.mailbox.folder_of_kind(r.account, FolderKind::Junk).unwrap();
        let case = format!("from the Inbox: {from_inbox}, then an older one: {then_older}, bare: {bare}, filed since: {filed_since}");
        for _ in 0..2 {
            assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new(), "{case}");
            assert_eq!(r.following("Junk"), [made], "{case}");
            assert_eq!(r.s.mailbox.folder(junk).map(|f| f.remote.clone()), Some(String::new()));
            assert_eq!(r.where_is("Report"), [made], "{case}");
        }
        if then_older {
            assert_eq!((r.where_is("Older"), r.on_server("Junk")), (vec![made], 2));
        }
        if filed_since {
            assert_eq!((r.where_is("Offer 3"), r.on_server("Junk")), (vec![made], 4));
        }
    }
}

/// How the message moved from the Inbox is there, in
/// [`the_look_finds_a_moved_message_as_the_server_has_it`].
#[derive(Clone, Copy, Debug, PartialEq)]
enum Moved {
    /// Come down from the server, its Message-ID written `<<report@example.org>>`.
    TwiceBracketed,
    /// The same Message-ID, the message put in the Inbox from this computer.
    PlacedTwiceBracketed,
    /// An ordinary one; the Inbox, then empty, refuses to look into itself.
    LeftAnEmptyInboxThatRefuses,
}

#[test]
fn the_look_finds_a_moved_message_as_the_server_has_it() {
    // As in the test above, moved from the Inbox, which then holds nothing. A Message-ID written
    // `<<report@example.org>>` is kept here as `<report@example.org`: a message that came down
    // has it so on the server too, and one put in the Inbox from this computer has it as
    // MailCraft wrote it, `<report@example.org>`. And some servers refuse to look into an empty
    // mailbox rather than answer with nothing: the message has left it. Each time the look
    // finds the message in `Junk`, and the mailbox is the folder's.
    for moved in [Moved::TwiceBracketed, Moved::PlacedTwiceBracketed, Moved::LeftAnEmptyInboxThatRefuses] {
        let mut world = world();
        match moved {
            Moved::TwiceBracketed => world.mailboxes[0].messages = vec![with_id(on_server(1, "Report"), "<report@example.org>")],
            Moved::LeftAnEmptyInboxThatRefuses => world.mailboxes[0].messages = vec![on_server(1, "Report")],
            Moved::PlacedTwiceBracketed => {}
        }
        let mut r = Rig::with(world);
        if moved == Moved::PlacedTwiceBracketed {
            let report = local(&mut r.s, r.kept, "Report");
            r.s.mailbox.message_mut(report).unwrap().message_id = "<report@example.org".into();
            let inbox = r.inbox();
            r.s.run("mail.move", &json!({"ids": [report], "folder": inbox})).unwrap();
            assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
        }
        let report = r.s.mailbox.messages.values().find(|m| m.subject == "Report").unwrap();
        let kept = if moved == Moved::LeftAnEmptyInboxThatRefuses { "report@example.org" } else { "<report@example.org" };
        assert_eq!((report.message_id.as_str(), report.uid), (kept, 1), "{moved:?}");
        let report = report.id;
        let made = r.made_at_top("Junk");
        r.s.run("mail.move", &json!({"ids": [report], "folder": made})).unwrap();
        r.lost_run();
        assert_eq!((r.on_server("INBOX"), r.on_server("Junk")), (0, 1), "{moved:?}");
        {
            let mut world = r.imap.world();
            world.mailboxes.iter_mut().find(|m| m.raw == "Junk").unwrap().flags = "\\HasNoChildren \\Junk".into();
            if moved == Moved::LeftAnEmptyInboxThatRefuses {
                world.refuse = vec!["UID FETCH 1 (UID FLAGS)".into()];
            }
        }
        let junk = r.s.mailbox.folder_of_kind(r.account, FolderKind::Junk).unwrap();
        for _ in 0..2 {
            assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new(), "{moved:?}");
            assert_eq!(r.following("Junk"), [made], "{moved:?}");
            assert_eq!(r.s.mailbox.folder(junk).map(|f| f.remote.clone()), Some(String::new()));
            assert_eq!(r.where_is("Report"), [made], "{moved:?}");
        }
    }
}

#[test]
fn a_connection_lost_while_the_look_is_made_hands_nothing_over_and_the_next_run_decides() {
    // As in `a_mailbox_a_lost_run_made_that_the_server_then_flags_for_a_job_is_the_folders`,
    // moved from the Inbox; the connection goes while the look is made: as the Inbox is opened,
    // as it is asked what it still holds, as `Junk` is searched, or as a message found there is
    // read. (The look comes right after the list, before the run opens any mailbox.) Neither the
    // list nor the waiting folder's mailbox is handed over (the account's Junk folder would have
    // had it): the next run looks again, and the mailbox is the folder's.
    let steps = [("EXAMINE", "INBOX"), ("UID FETCH 1 (UID FLAGS)", "INBOX"), ("HEADER Message-ID", "Junk"), ("BODY.PEEK[HEADER]", "Junk")];
    for (cut_at, read) in steps {
        let mut world = world();
        world.mailboxes[0].messages = vec![on_server(1, "Report")];
        let mut r = Rig::with(world);
        let made = r.made_at_top("Junk");
        let report = r.s.mailbox.messages.values().find(|m| m.subject == "Report").map(|m| m.id).unwrap();
        r.s.run("mail.move", &json!({"ids": [report], "folder": made})).unwrap();
        r.lost_run();
        let junk = r.s.mailbox.folder_of_kind(r.account, FolderKind::Junk).unwrap();
        {
            let mut world = r.imap.world();
            world.mailboxes.iter_mut().find(|m| m.raw == "Junk").unwrap().flags = "\\HasNoChildren \\Junk".into();
            world.hang_up_on = Some(cut_at.into());
        }
        let said = run_in_pieces(&mut r.s, r.account);
        assert_eq!(said.len(), 1, "cut at {cut_at}: {said:?}");
        assert!(said[0].starts_with(&format!("Couldn't read \"{read}\"")), "cut at {cut_at}: {said:?}");
        assert_eq!(r.following("Junk"), Vec::<Id>::new(), "cut at {cut_at}: {said:?}");
        assert_eq!(r.s.mailbox.folder(junk).map(|f| f.remote.clone()), Some(String::new()));
        r.imap.world().hang_up_on = None;
        for _ in 0..2 {
            assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new(), "cut at {cut_at}");
            assert_eq!(r.following("Junk"), [made], "cut at {cut_at}");
            assert_eq!(r.s.mailbox.folder(junk).map(|f| f.remote.clone()), Some(String::new()));
            assert_eq!(r.where_is("Report"), [made], "cut at {cut_at}");
        }
    }
}

/// What the three other mailboxes are to the look, in
/// [`the_look_finds_the_move_the_lost_run_made_behind_moves_that_say_nothing`].
#[derive(Clone, Copy, Debug, PartialEq)]
enum Others {
    /// The push takes them after the Inbox. By the next run another program has deleted their
    /// messages: those have left, but aren't in `Junk`.
    Behind,
    /// The push takes them first; by the next run they open, and their messages are still there.
    Ahead,
    /// The server no longer lists them.
    Unlisted,
    /// They still can't be opened.
    Shut,
    /// They have started a new life (another `UIDVALIDITY`).
    Renewed,
    /// They open, but won't say which messages they hold.
    Silent,
}

#[test]
fn the_look_finds_the_move_the_lost_run_made_behind_moves_that_say_nothing() {
    // As in the test above, a cut-off run makes `Junk` for a "Junk" made here, moving a message
    // from the Inbox into it, and the server flags it. Moves into "Junk" from three other
    // mailboxes, which the run never made (it couldn't open them, or they weren't listed), come
    // first in the request and say nothing of where the mail went. The look still finds the
    // message moved from the Inbox, and the mailbox is the folder's:
    // - when the push takes those mailboxes after the Inbox (the Inbox is spoken of first, by a
    //   move into the Trash), and their messages have left them, though not for `Junk`: the look
    //   searches for the messages in the order the push takes them, and only for a few;
    // - when they come first, but nothing has left them, or they can't be looked in.
    for others in [Others::Behind, Others::Ahead, Others::Unlisted, Others::Shut, Others::Renewed, Others::Silent] {
        let mut world = world();
        world.mailboxes[0].messages = vec![on_server(1, "First"), on_server(2, "Hello")];
        let names = ["One", "Two", "Three"];
        for (n, name) in names.iter().enumerate() {
            world.mailboxes.push(FakeMailbox {
                messages: vec![on_server(1, &format!("Part {n}"))],
                next_uid: 2,
                ..mailbox(name, "\\HasNoChildren", 70 + n as u32)
            });
        }
        let mut r = Rig::with(world);
        let id = |r: &Rig, subject: &str| r.s.mailbox.messages.values().find(|m| m.subject == subject).map(|m| m.id).unwrap();
        let trash = r.s.mailbox.folder_of_kind(r.account, FolderKind::Deleted).unwrap();
        let made = r.made_at_top("Junk");
        let parts: Vec<Id> = r.s.mailbox.messages.values().filter(|m| m.subject.starts_with("Part")).map(|m| m.id).collect();
        assert_eq!(parts.len(), 3);
        if others == Others::Behind {
            let first = id(&r, "First");
            r.s.run("mail.move", &json!({"ids": [first], "folder": trash})).unwrap();
        }
        for part in &parts {
            r.s.run("mail.move", &json!({"ids": [part], "folder": made})).unwrap();
        }
        let hello = id(&r, "Hello");
        r.s.run("mail.move", &json!({"ids": [hello], "folder": made})).unwrap();
        {
            let mut world = r.imap.world();
            if others == Others::Unlisted {
                world.mailboxes.retain(|m| !names.contains(&m.raw.as_str()));
            } else {
                world.mailboxes.iter_mut().filter(|m| names.contains(&m.raw.as_str())).for_each(|m| m.refuse_open = true);
            }
        }
        r.lost_run();
        assert_eq!(r.on_server("Junk"), 1, "{others:?}");
        {
            let mut world = r.imap.world();
            world.mailboxes.iter_mut().find(|m| m.raw == "Junk").unwrap().flags = "\\HasNoChildren \\Junk".into();
            for other in world.mailboxes.iter_mut().filter(|m| names.contains(&m.raw.as_str())) {
                other.refuse_open = others == Others::Shut;
                if others == Others::Renewed {
                    other.uid_validity += 100;
                }
                if others == Others::Behind {
                    other.messages.clear();
                }
            }
            if others == Others::Silent {
                world.refuse = vec!["UID FETCH 1 (UID FLAGS)".into()];
            }
        }
        let junk = r.s.mailbox.folder_of_kind(r.account, FolderKind::Junk).unwrap();
        run_in_pieces(&mut r.s, r.account);
        assert_eq!(r.following("Junk"), [made], "{others:?}");
        assert_eq!(r.s.mailbox.folder(junk).map(|f| f.remote.clone()), Some(String::new()));
        assert_eq!(r.where_is("Hello"), [made], "{others:?}");
    }
}

#[test]
fn a_mailbox_another_program_made_whose_kind_is_only_its_name_is_the_waiting_folders() {
    // Only a flag (or the Inbox) is the server's word for a job. An unflagged `Spam` that another
    // program makes meanwhile, with a message of its own, is the mailbox of a "Spam" made here
    // whose mail waits, as any mailbox of its name is, though the list would take that name for
    // the server's junk; the account's Junk folder follows nothing still.
    let mut r = Rig::new();
    let spam = r.made_at_top("Spam");
    r.moved_into(spam, "Report");
    r.imap.world().mailboxes.push(FakeMailbox { messages: vec![on_server(1, "Offer")], next_uid: 2, ..mailbox("Spam", "\\HasNoChildren", 61) });
    let junk = r.s.mailbox.folder_of_kind(r.account, FolderKind::Junk).unwrap();
    for _ in 0..2 {
        assert_eq!(run_in_pieces(&mut r.s, r.account), Vec::<String>::new());
        assert_eq!(r.following("Spam"), [spam]);
        assert_eq!(r.s.mailbox.folder(junk).map(|f| f.remote.clone()), Some(String::new()));
        assert_eq!(r.where_is("Report"), [spam]);
        // (The server's message comes down by the second run.)
        assert!(r.where_is("Offer").iter().all(|folder| *folder == spam));
    }
    assert_eq!(r.where_is("Offer"), [spam]);
}

#[test]
fn a_mailbox_the_server_flags_as_its_junk_is_the_junk_folders_not_a_waiting_folder_of_that_name() {
    // From the review of #2251: "Spam" made here, with mail waiting to go up into it (moved in
    // from elsewhere, or from the Inbox), and meanwhile the server has made its own `Spam`, which
    // it flags as its junk mailbox (`\Junk`, RFC 6154). That mailbox holds none of the folder's
    // mail: it is the account's Junk folder's. The mail waiting in "Spam" isn't put in the
    // server's junk, the folder is told why, and nothing is here twice. So too when the message
    // moved from the Inbox has been deleted there by another program: it has left the Inbox, but
    // it isn't in `Spam`, though the Message-ID of the one there has its own in it.
    for (from_inbox, deleted) in [(false, false), (true, false), (true, true)] {
        let mut world = world();
        if from_inbox {
            world.mailboxes[0].messages = vec![on_server(1, "Report")];
        }
        let mut r = Rig::with(world);
        let spam = r.made_at_top("Spam");
        if from_inbox {
            let report = r.s.mailbox.messages.values().find(|m| m.subject == "Report").map(|m| m.id).unwrap();
            r.s.run("mail.move", &json!({"ids": [report], "folder": spam})).unwrap();
        } else {
            r.moved_into(spam, "Report");
        }
        if deleted {
            r.imap.world().mailbox("INBOX").messages.clear();
        }
        r.imap.world().mailboxes.push(FakeMailbox {
            messages: vec![with_id(on_server(1, "Offer"), "offer.report@example.org")],
            next_uid: 2,
            ..mailbox("Spam", "\\HasNoChildren \\Junk", 61)
        });
        let junk = r.s.mailbox.folder_of_kind(r.account, FolderKind::Junk).unwrap();
        let case = format!("from the Inbox: {from_inbox}, deleted there: {deleted}");
        for run in 0..2 {
            let said = run_in_pieces(&mut r.s, r.account);
            // A move whose message is gone is over once the folder is told.
            let told = if deleted && run == 1 { 0 } else { 1 };
            assert_eq!(said.len(), told, "{case}: {said:?}");
            assert!(said.iter().all(|line| line.contains("another folder of that name")), "{said:?}");
            assert_eq!(r.following("Spam"), [junk], "{case}");
            assert_eq!(r.s.mailbox.folder(spam).map(|f| f.remote.clone()), Some(String::new()));
            assert_eq!((r.where_is("Report"), r.where_is("Offer")), (vec![spam], vec![junk]), "{case}");
            assert_eq!(r.on_server("Spam"), 1, "{case}");
        }
    }
}
