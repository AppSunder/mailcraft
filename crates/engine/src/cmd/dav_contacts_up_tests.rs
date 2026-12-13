// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The owner's contact changes going up to a contacts server (#209 D9), against a server of a few
//! lines that keeps cards by the rules of `If-Match` and `If-None-Match`, loses answers and has
//! other people changing its cards. What must hold whatever is lost: the owner's change isn't,
//! the card isn't made twice, and a later change there is never overwritten unseen.

use std::collections::BTreeMap;

use mailcraft_model::contact_sync::{ContactChange, ContactChangeKind};
use mailcraft_model::{
    DavAsk, DavCalendar, DavChange, DavDownload, DavListing, DavProblem, DavRead, DavReadState, DavWrite, DavWriteKind, DavWriteResult, DavWritten,
    Id,
};
use serde_json::{Value, json};

use crate::Session;

const HOME: &str = "https://dav.example.org/card/ada/";
const BOOK: &str = "https://dav.example.org/card/ada/people/";
/// Properties MailCraft knows nothing of, and a photo.
const ODD: &str =
    "X-PHONETIC-FIRST-NAME:AY-da\r\nPHOTO;ENCODING=b;TYPE=JPEG:AAECAwQFBgcICQ==\r\nitem1.X-ABRELATEDNAMES:Ben\r\nitem1.X-ABLabel:_$!<Brother>!$_\r\n";

/// What becomes of a write's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wire {
    Fine,
    /// The write is done, and the answer lost.
    LostAnswer,
    /// The write never arrives, and that isn't known.
    LostWrite,
    /// Nothing went out.
    Down,
    /// Refused with this status.
    Refuses(u16),
}

#[derive(Default)]
struct Server {
    cards: BTreeMap<String, (String, String)>,
    tags: u32,
    writes: Vec<DavWriteKind>,
    /// It gives a card another ETag than the one it has, and no reason.
    stubborn: bool,
}

impl Server {
    fn put(&mut self, href: &str, raw: &str) {
        self.tags += 1;
        self.cards.insert(href.to_string(), (format!("\"t{}\"", self.tags), raw.to_string()));
    }

    /// Somebody else changes `from` to `to` in the one card.
    fn edit(&mut self, from: &str, to: &str) {
        let (href, (_, raw)) = self.cards.iter().next().map(|(h, c)| (h.clone(), c.clone())).unwrap();
        assert!(raw.contains(from), "{raw}");
        self.put(&href, &raw.replace(from, to));
    }

    fn now(&self, href: &str) -> DavChange {
        match self.cards.get(href) {
            Some((etag, raw)) => DavChange { href: href.into(), etag: etag.clone(), raw: Some(raw.clone()), gone: false },
            None => DavChange { href: href.into(), gone: true, ..Default::default() },
        }
    }

    fn write(&mut self, w: &DavWrite, wire: Wire) -> DavWritten {
        assert!(w.href.starts_with(BOOK) && w.collection == BOOK, "{}", w.href);
        let mut out = DavWritten { contact: w.contact, kind: w.kind, href: w.href.clone(), ..Default::default() };
        if w.kind != DavWriteKind::Look {
            self.writes.push(w.kind);
        }
        match wire {
            Wire::Down => {
                out.result = DavWriteResult::NotSent;
                return out;
            }
            Wire::LostWrite => return out,
            Wire::Refuses(status) if w.kind != DavWriteKind::Look => {
                (out.result, out.status) = (DavWriteResult::Refused, status);
                return out;
            }
            _ => {}
        }
        let has = self.cards.get(&w.href).map(|(etag, _)| etag.clone());
        out.result = match w.kind {
            DavWriteKind::Look => DavWriteResult::Looked,
            DavWriteKind::Create if has.is_some() => DavWriteResult::Conflict,
            DavWriteKind::Change | DavWriteKind::Delete if has.as_ref() != Some(&w.etag) || self.stubborn => DavWriteResult::Conflict,
            DavWriteKind::Delete => {
                self.cards.remove(&w.href);
                DavWriteResult::Written
            }
            _ => {
                self.put(&w.href, &w.raw);
                DavWriteResult::Written
            }
        };
        if wire == Wire::LostAnswer {
            out.result = DavWriteResult::Unsure;
        } else {
            out.card = Some(self.now(&w.href));
        }
        out
    }

    fn one(&self) -> &str {
        assert_eq!(self.cards.len(), 1);
        &self.cards.values().next().unwrap().1
    }
}

struct Desk {
    s: Session,
    id: Id,
    server: Server,
    said: Vec<String>,
    dir: std::path::PathBuf,
}

impl Drop for Desk {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn card(uid: &str, name: &str) -> String {
    format!(
        "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:{uid}\r\nFN:{name}\r\nTITLE:Engineer\r\nNOTE:Old\r\nEMAIL;TYPE=HOME:{uid}@example.org\r\n{ODD}END:VCARD\r\n"
    )
}

/// A mailbox in a file with one address book read in, holding Ada.
fn desk(name: &str) -> Desk {
    let dir = std::env::temp_dir().join(format!("mailcraft-dav-up-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::empty();
    s.switch_dav(Some("1"));
    s.clock.offset = Some(0);
    s.path = Some(dir.join("box.mailcraft"));
    let id = s
        .run("account.add", &json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    s.run("account.davSet", &json!({"id": id, "contactHomes": [HOME]})).unwrap();
    let mut d = Desk { s, id, server: Server::default(), said: Vec::new(), dir };
    d.server.put(&format!("{BOOK}ada.vcf"), &card("uid-ada", "Ada"));
    d.read();
    assert_eq!(d.s.mailbox.contacts.len(), 1);
    d
}

impl Desk {
    fn take_in(&mut self, download: DavDownload) -> Value {
        let a = self.s.mailbox.account(self.id).unwrap();
        let server = a.dav.as_ref().unwrap().identity(&a.email);
        let generation = self.s.dav_generation.get(&self.id).copied().unwrap_or(0);
        let download = DavDownload { account: self.id, email: "ada@example.org".into(), server, generation, contacts: true, ..download };
        let answer = self.s.run("sync.applyDav", &json!({"result": download})).unwrap();
        self.said.extend(answer["messages"].as_array().unwrap().iter().filter_map(|m| m.as_str().map(str::to_string)));
        answer
    }

    /// A whole read of the address book.
    fn read(&mut self) {
        let book = DavCalendar { href: BOOK.into(), name: "People".into(), ..Default::default() };
        let changes: Vec<DavChange> = self.server.cards.keys().map(|h| self.server.now(h)).collect();
        let members = Some(self.server.cards.keys().cloned().collect());
        let read =
            DavRead { href: BOOK.into(), state: DavReadState::Read, complete: true, sync_token: "t".into(), ctag: String::new(), changes, members };
        let listing = Some(DavListing { calendars: vec![book], complete: true, capped: false });
        self.take_in(DavDownload { listing, collections: vec![read], ..Default::default() });
    }

    fn ask(&mut self) -> DavAsk {
        let answer = self.s.run("sync.davRequest", &json!({"contacts": true, "account": self.id})).unwrap();
        self.said.extend(answer["messages"].as_array().into_iter().flatten().filter_map(|m| m.as_str().map(str::to_string)));
        serde_json::from_value(answer["ask"].clone()).unwrap()
    }

    /// One job of what is due; what it sent.
    fn send(&mut self, wire: Wire) -> Vec<DavWriteKind> {
        self.s.clock.now = Some(self.s.now() + 3_600);
        let ask = self.ask();
        let written: Vec<DavWritten> = ask.writes.iter().map(|w| self.server.write(w, wire)).collect();
        if !written.is_empty() {
            self.take_in(DavDownload { written, ..Default::default() });
        }
        self.sound();
        ask.writes.iter().map(|w| w.kind).collect()
    }

    /// Jobs until nothing waits.
    fn settle(&mut self) {
        for _ in 0..6 {
            if self.s.mailbox.contact_changes.is_empty() {
                break;
            }
            self.send(Wire::Fine);
        }
        assert!(self.s.mailbox.contact_changes.is_empty(), "{:?}", self.s.mailbox.contact_changes);
        // And here and there are the same, card for card.
        assert_eq!(self.s.mailbox.contacts.values().filter(|c| c.folder != 0).count(), self.server.cards.len());
        let before = self.s.mailbox.contacts.clone();
        self.read();
        assert_eq!(self.s.mailbox.contacts, before, "a read after it has nothing new");
    }

    /// The mailbox is one a file could hold: repairing it changes nothing.
    fn sound(&mut self) {
        let mut copy = self.s.mailbox.clone();
        copy.repair();
        assert_eq!(copy.contact_changes, self.s.mailbox.contact_changes);
    }

    fn ada(&self) -> Id {
        self.s.mailbox.contacts.values().find(|c| c.name().starts_with("Ada")).map(|c| c.id).unwrap()
    }

    fn set(&mut self, field: &str, value: &str) {
        let id = self.ada();
        self.s.run("people.edit", &json!({"id": id, field: value})).unwrap();
    }

    fn here(&self) -> mailcraft_model::Contact {
        self.s.mailbox.contact(self.ada()).unwrap().clone()
    }

    fn note(&self) -> &ContactChange {
        assert_eq!(self.s.mailbox.contact_changes.len(), 1);
        &self.s.mailbox.contact_changes[0]
    }

    fn book(&self) -> Id {
        self.s.mailbox.contact_folders.iter().find(|f| f.account == self.id).unwrap().id
    }

    fn make(&mut self) -> Id {
        let folder = self.book();
        self.s.run("people.new", &json!({"displayName": "Cleo", "title": "Pilot", "folder": folder})).unwrap()["id"].as_u64().unwrap()
    }
}

#[test]
fn a_change_goes_into_the_servers_own_card_and_the_rest_of_it_stays_as_it_was() {
    let mut d = desk("change");
    let before = d.server.one().to_string();
    d.set("title", "Analyst; first");
    assert_eq!(d.send(Wire::Fine), [DavWriteKind::Change]);
    assert_eq!(d.server.one(), before.replace("TITLE:Engineer", r"TITLE:Analyst\; first"));
    assert!(d.s.mailbox.contact_changes.is_empty() && d.said.is_empty(), "{:?}", d.said);
    d.settle();
    // And the next one goes onto the version that made.
    d.set("notes", "New");
    d.settle();
    assert!(d.server.one().contains("NOTE:New") && d.server.one().contains(ODD));
    assert_eq!(d.server.writes.len(), 2);
}

#[test]
fn a_new_contact_is_made_once_and_a_deleted_one_goes() {
    let mut d = desk("make");
    let id = d.make();
    assert_eq!(d.send(Wire::Fine), [DavWriteKind::Create]);
    d.settle();
    assert_eq!((d.server.cards.len(), d.server.writes.len()), (2, 1));
    let made = d.s.mailbox.contact(id).unwrap().clone();
    assert!(made.origin.id.starts_with(BOOK) && made.origin.id.ends_with(".vcf"));
    d.s.run("people.delete", &json!({"id": id})).unwrap();
    assert_eq!(d.send(Wire::Fine), [DavWriteKind::Delete]);
    d.settle();
    assert!(d.server.one().contains("FN:Ada"));
}

/// What was sent and whose answer was lost: whether it arrived or not, the owner's change stands,
/// and goes once more only when it has to.
#[test]
fn a_lost_answer_loses_nothing() {
    for lost in [Wire::LostAnswer, Wire::LostWrite] {
        let mut d = desk("lost");
        d.set("title", "Analyst");
        assert_eq!(d.send(lost), [DavWriteKind::Change]);
        assert!(d.note().unsure.is_some());
        assert_eq!(d.here().title, "Analyst");
        assert_eq!(d.send(Wire::Fine), [DavWriteKind::Look], "{lost:?}: its card is looked at first");
        d.settle();
        assert!(d.server.one().contains("TITLE:Analyst"));
        assert_eq!(d.server.writes.len(), if lost == Wire::LostAnswer { 1 } else { 2 });
        assert!(d.said.is_empty(), "{:?}", d.said);
    }
}

#[test]
fn a_job_that_never_came_back_is_an_answer_that_was_lost() {
    let mut d = desk("job");
    d.set("title", "Analyst");
    let ask = d.ask();
    d.server.write(&ask.writes[0], Wire::Fine);
    // (And it is so after a restart: it is in the mailbox.)
    let kept: ContactChange = serde_json::from_value(serde_json::to_value(d.note()).unwrap()).unwrap();
    assert_eq!(&kept, d.note());
    assert!(d.s.dirty);
    assert_eq!(d.send(Wire::Fine), [DavWriteKind::Look]);
    d.settle();
    assert_eq!(d.server.writes.len(), 1);
}

#[test]
fn a_second_edit_after_a_lost_answer_goes_on_top_of_what_the_server_has() {
    for lost in [Wire::LostAnswer, Wire::LostWrite] {
        let mut d = desk("second");
        d.set("title", "Analyst");
        d.send(lost);
        d.set("notes", "Second");
        d.set("title", "Director");
        d.settle();
        assert!(d.server.one().contains("TITLE:Director") && d.server.one().contains("NOTE:Second"), "{lost:?}");
        // Back to what it was before the first.
        d.set("title", "Analyst");
        d.send(lost);
        d.set("title", "Director");
        d.settle();
        assert!(d.server.one().contains("TITLE:Director"), "{lost:?}");
        assert_eq!(d.here().title, "Director");
    }
}

#[test]
fn a_later_change_on_the_server_is_never_overwritten_after_a_lost_answer() {
    // It arrived, and somebody changed the same field after.
    let mut d = desk("later");
    d.set("title", "Analyst");
    d.send(Wire::LostAnswer);
    d.server.edit("TITLE:Analyst", "TITLE:Judge");
    d.settle();
    assert!(d.server.one().contains("TITLE:Judge"));
    assert_eq!(d.here().title, "Judge");
    assert_eq!(d.said.len(), 1, "and that is said: {:?}", d.said);
    // With another field that shows it arrived, nothing needs saying.
    d.said.clear();
    d.set("title", "Analyst");
    d.set("notes", "Mine");
    d.send(Wire::LostAnswer);
    d.server.edit("TITLE:Analyst", "TITLE:Clerk");
    d.settle();
    assert_eq!((d.here().title.as_str(), d.here().notes.as_str()), ("Clerk", "Mine"));
    assert!(d.said.is_empty());
    // It didn't arrive, and somebody changed another field: both stand.
    d.set("title", "Analyst");
    d.send(Wire::LostWrite);
    d.server.edit("NOTE:Mine", "NOTE:Theirs");
    d.settle();
    assert_eq!((d.here().title.as_str(), d.here().notes.as_str()), ("Analyst", "Theirs"));
    assert!(d.server.one().contains("TITLE:Analyst") && d.server.one().contains("NOTE:Theirs"));
}

#[test]
fn undo_after_a_lost_answer_puts_back_what_was() {
    for lost in [Wire::LostAnswer, Wire::LostWrite, Wire::Fine] {
        let mut d = desk("undo");
        d.set("title", "Analyst");
        d.send(lost);
        d.s.run("edit.undo", &json!({})).unwrap();
        assert_eq!(d.here().title, "Engineer");
        d.settle();
        assert!(d.server.one().contains("TITLE:Engineer") && d.server.one().contains(ODD), "{lost:?}");
        assert!(d.said.is_empty(), "{:?}", d.said);
        // A deletion too: the contact is there again, from its own card.
        let id = d.ada();
        d.s.run("people.delete", &json!({"id": id})).unwrap();
        d.send(lost);
        d.s.run("edit.undo", &json!({})).unwrap();
        d.settle();
        assert!(d.server.one().contains(ODD) && d.server.one().contains("UID:uid-ada\r\n"), "{lost:?}: {}", d.server.one());
        assert_eq!(d.here().title, "Engineer");
    }
}

#[test]
fn undo_of_a_change_that_never_arrived_leaves_a_later_one_there_alone() {
    let mut d = desk("undo-later");
    d.set("title", "Analyst");
    d.send(Wire::LostWrite);
    d.s.run("edit.undo", &json!({})).unwrap();
    d.server.edit("TITLE:Engineer", "TITLE:Judge");
    d.settle();
    assert!(d.server.one().contains("TITLE:Judge"));
    assert_eq!(d.here().title, "Judge");
}

#[test]
fn a_new_contact_whose_answer_was_lost_is_not_made_twice() {
    for lost in [Wire::LostAnswer, Wire::LostWrite] {
        // Edited before it is known.
        let mut d = desk("create-lost");
        let id = d.make();
        d.send(lost);
        d.s.run("people.edit", &json!({"id": id, "title": "Captain"})).unwrap();
        d.settle();
        assert_eq!(d.server.cards.len(), 2, "{lost:?}");
        assert!(d.server.cards.values().any(|(_, raw)| raw.contains("TITLE:Captain")));
        assert_eq!(d.s.mailbox.contact(id).unwrap().title, "Captain");
        // Changed there meanwhile: that isn't undone.
        let id = d.make();
        d.send(Wire::LostAnswer);
        let href = d.server.cards.iter().find(|(_, (_, raw))| raw.contains("TITLE:Pilot")).map(|(h, _)| h.clone()).unwrap();
        let raw = d.server.cards[&href].1.replace("TITLE:Pilot", "TITLE:Judge");
        d.server.put(&href, &raw);
        d.s.run("people.edit", &json!({"id": id, "notes": "Mine"})).unwrap();
        d.settle();
        let c = d.s.mailbox.contact(id).unwrap();
        assert_eq!((c.title.as_str(), c.notes.as_str()), ("Judge", "Mine"));
        // Deleted here before it is known: it doesn't stay there, nor come back.
        let (here, there) = (d.s.mailbox.contacts.len(), d.server.cards.len());
        let id = d.make();
        d.send(lost);
        d.s.run("people.delete", &json!({"id": id})).unwrap();
        d.settle();
        assert_eq!((d.s.mailbox.contacts.len(), d.server.cards.len()), (here, there), "{lost:?}");
        // Undone, and the undo undone.
        let id = d.make();
        d.send(lost);
        d.s.run("edit.undo", &json!({})).unwrap();
        d.s.run("edit.redo", &json!({})).unwrap();
        d.settle();
        assert!(d.s.mailbox.contact(id).is_some() && d.server.cards.len() == there + 1, "{lost:?}");
    }
}

#[test]
fn a_contact_read_before_its_lost_answer_is_settled_is_the_same_one() {
    let mut d = desk("create-read");
    let id = d.make();
    d.send(Wire::LostAnswer);
    d.read();
    assert_eq!(d.s.mailbox.contacts.len(), 2);
    assert!(d.s.mailbox.contact_changes.is_empty());
    assert!(!d.s.mailbox.contact(id).unwrap().origin.id.is_empty());
    // Two of one name are two.
    let other = d.make();
    d.send(Wire::Fine);
    d.settle();
    assert!(d.s.mailbox.contact(other).is_some() && d.server.cards.len() == 3);
}

#[test]
fn changed_on_both_sides_the_owners_fields_win_and_the_servers_stand_elsewhere() {
    let mut d = desk("both");
    d.set("title", "Analyst");
    d.server.edit("NOTE:Old", "NOTE:Theirs");
    d.server.edit("TITLE:Engineer", "TITLE:Judge");
    assert_eq!(d.send(Wire::Fine), [DavWriteKind::Change]);
    assert!(d.server.one().contains("TITLE:Judge"), "nothing is written over a version that wasn't seen");
    d.settle();
    assert!(d.server.one().contains("TITLE:Analyst") && d.server.one().contains("NOTE:Theirs") && d.server.one().contains(ODD));
    assert_eq!(d.here().notes, "Theirs");
}

#[test]
fn a_contact_deleted_there_and_changed_here_is_made_again_from_its_own_card() {
    let mut d = desk("gone");
    d.set("title", "Analyst");
    d.server.cards.clear();
    assert_eq!(d.send(Wire::Fine), [DavWriteKind::Change]);
    d.settle();
    let raw = d.server.one();
    assert!(raw.contains("TITLE:Analyst") && raw.contains(ODD) && raw.contains("UID:uid-ada\r\n"), "{raw}");
    // Also when a read finds it gone first.
    d.set("title", "Clerk");
    d.server.cards.clear();
    d.read();
    d.settle();
    assert!(d.server.one().contains("TITLE:Clerk") && d.server.one().contains(ODD));
}

#[test]
fn a_contact_deleted_here_and_changed_there_is_back_and_said() {
    let mut d = desk("delete-changed");
    let id = d.ada();
    d.s.run("people.favorite", &json!({"id": id})).ok();
    d.s.run("people.delete", &json!({"id": id})).unwrap();
    d.server.edit("TITLE:Engineer", "TITLE:Judge");
    d.settle();
    assert_eq!(d.here().title, "Judge");
    assert_eq!((d.said.len(), d.server.cards.len()), (1, 1));
    // One whose own change was lost first goes: nobody else changed it.
    d.said.clear();
    d.set("title", "Analyst");
    d.send(Wire::LostAnswer);
    let id = d.ada();
    d.s.run("people.delete", &json!({"id": id})).unwrap();
    d.settle();
    assert!(d.server.cards.is_empty() && d.s.mailbox.contacts.is_empty() && d.said.is_empty(), "{:?}", d.said);
}

#[test]
fn a_refusal_puts_back_what_the_server_has_and_is_said_once() {
    let mut d = desk("refused");
    d.set("title", "Analyst");
    d.send(Wire::Refuses(403));
    assert_eq!((d.here().title.as_str(), d.said.len()), ("Engineer", 1));
    let id = d.ada();
    d.s.run("people.delete", &json!({"id": id})).unwrap();
    d.send(Wire::Refuses(403));
    assert_eq!((d.here().title.as_str(), d.said.len()), ("Engineer", 2));
    for status in [404, 409, 410, 400] {
        d.said.clear();
        let id = d.make();
        d.send(Wire::Refuses(status));
        assert_eq!((d.s.mailbox.contact(id).unwrap().folder, d.said.len()), (0, 1), "{status}: kept on this computer");
        assert!(d.s.mailbox.contact_changes.is_empty());
    }
    // A server that refuses its own version over and over isn't asked over and over.
    d.said.clear();
    d.server.stubborn = true;
    d.set("title", "Analyst");
    d.send(Wire::Fine);
    assert!(d.s.mailbox.contact_changes.is_empty());
    assert_eq!((d.here().title.as_str(), d.said.len()), ("Engineer", 1));
}

#[test]
fn what_never_went_out_waits_and_goes_as_it_is_then() {
    let mut d = desk("down");
    d.set("title", "Analyst");
    let id = d.make();
    d.send(Wire::Down);
    assert!(d.s.mailbox.contact_changes.iter().all(|n| n.unsure.is_none() && n.attempts == 1 && n.next_try > d.s.now()));
    d.s.run("people.delete", &json!({"id": id})).unwrap();
    d.settle();
    assert!(d.server.one().contains("TITLE:Analyst"));
}

#[test]
fn what_cannot_be_sent_is_refused_before_anything_changes() {
    let mut d = desk("refuse");
    let id = d.ada();
    let refused = |d: &mut Desk, command: &str, v: Value| {
        let before = d.s.mailbox.clone();
        let said = d.s.run(command, &v).unwrap_err().to_string();
        assert!(!said.is_empty());
        assert_eq!(d.s.mailbox, before, "{command}");
    };
    // Its card isn't kept as the server sent it.
    crate::dav_cards::Cards::open(d.s.path.as_deref().unwrap(), d.id).drop_one(&format!("{BOOK}ada.vcf"));
    refused(&mut d, "people.edit", json!({"id": id, "title": "X"}));
    d.read();
    // The server doesn't say which version it has, or only roughly.
    for etag in ["", "W/\"1\""] {
        let raw = d.server.one().to_string();
        d.server.cards.insert(format!("{BOOK}ada.vcf"), (etag.into(), raw));
        d.read();
        refused(&mut d, "people.edit", json!({"id": id, "title": "X"}));
        refused(&mut d, "people.delete", json!({"id": id}));
    }
    // A card written in a way that can't be changed without loss.
    d.server.put(&format!("{BOOK}ada.vcf"), &card("uid-ada", "Ada").replace("VERSION:3.0", "VERSION:2.1"));
    d.read();
    refused(&mut d, "people.edit", json!({"id": id, "title": "X"}));
    // Changes are switched off.
    d.server.put(&format!("{BOOK}ada.vcf"), &card("uid-ada", "Ada"));
    d.read();
    d.s.switch_dav(None);
    refused(&mut d, "people.edit", json!({"id": id, "title": "X"}));
    let folder = d.book();
    refused(&mut d, "people.new", json!({"displayName": "Cleo", "folder": folder}));
    assert!(d.ask().writes.is_empty());
    // And the address book can only be read once the switch is off at a listing.
    d.read();
    assert!(!d.s.mailbox.contact_folders[0].writable);
}

#[test]
fn a_read_only_address_book_refuses_before_anything_waits() {
    let mut d = desk("read-only");
    let book = DavCalendar { href: BOOK.into(), name: "People".into(), read_only: true, ..Default::default() };
    d.set("title", "Analyst");
    d.take_in(DavDownload { listing: Some(DavListing { calendars: vec![book], complete: true, capped: false }), ..Default::default() });
    // What waited is held, not sent.
    assert!(d.ask().writes.is_empty());
    assert_eq!(d.s.mailbox.contact_changes.len(), 1);
    let id = d.ada();
    let said = d.s.run("people.edit", &json!({"id": id, "notes": "X"})).unwrap_err().to_string();
    assert!(said.contains("only be read"), "{said}");
}

#[test]
fn a_contact_moved_between_address_books_keeps_its_card_and_goes_last() {
    let mut d = desk("move");
    let other = format!("{HOME}team/");
    let books = [BOOK.to_string(), other.clone()].map(|href| DavCalendar { href, name: "B".into(), ..Default::default() });
    d.take_in(DavDownload { listing: Some(DavListing { calendars: books.into(), complete: true, capped: false }), ..Default::default() });
    let to = d.s.mailbox.contact_folders.iter().find(|f| f.remote == other).unwrap().id;
    let id = d.ada();
    d.s.run("people.moveToFolder", &json!({"ids": [id], "folder": to})).unwrap();
    let ask = d.ask();
    assert_eq!(ask.writes.iter().map(|w| w.kind).collect::<Vec<_>>(), [DavWriteKind::Create], "the old one only once the new one is made");
    let w = &ask.writes[0];
    assert!(w.collection == other && w.href.starts_with(&other) && w.raw.contains(ODD) && w.raw.contains("UID:uid-ada\r\n"));
    let made = DavWritten {
        contact: w.contact,
        kind: w.kind,
        href: w.href.clone(),
        result: DavWriteResult::Written,
        card: Some(DavChange { href: w.href.clone(), etag: "\"n\"".into(), raw: Some(w.raw.clone()), gone: false }),
        status: 201,
    };
    d.take_in(DavDownload { written: vec![made], ..Default::default() });
    assert_eq!(d.ask().writes.iter().map(|w| w.kind).collect::<Vec<_>>(), [DavWriteKind::Delete]);
}

#[test]
fn a_job_sends_so_many_and_an_address_book_of_4_0_gets_4_0() {
    let mut d = desk("caps");
    let book = DavCalendar { href: BOOK.into(), name: "People".into(), components: vec!["4.0".into()], ..Default::default() };
    d.take_in(DavDownload { listing: Some(DavListing { calendars: vec![book], complete: true, capped: false }), ..Default::default() });
    for _ in 0..mailcraft_model::dav_down::MAX_WRITES + 5 {
        d.make();
    }
    let ask = d.ask();
    assert_eq!(ask.writes.len(), mailcraft_model::dav_down::MAX_WRITES);
    assert!(ask.writes[0].raw.contains("VERSION:4.0\r\n") && ask.writes[0].raw.contains("UID:urn:uuid:"));
    let places: std::collections::HashSet<&str> = ask.writes.iter().map(|w| w.href.as_str()).collect();
    assert_eq!(places.len(), ask.writes.len(), "each at an address of its own");
    assert!(!ask.list_homes && ask.collections.is_empty(), "and it reads nothing");
}

#[test]
fn hostile_answers_change_nothing() {
    let mut d = desk("hostile");
    d.set("title", "Analyst");
    let ask = d.ask();
    let w = &ask.writes[0];
    let fine = DavWritten { contact: w.contact, kind: w.kind, href: w.href.clone(), result: DavWriteResult::Written, card: None, status: 200 };
    let theirs = |href: &str, raw: &str| Some(DavChange { href: href.into(), etag: "\"x\"".into(), raw: Some(raw.into()), gone: false });
    let evil = "https://evil.example/ada.vcf";
    for one in [
        DavWritten { contact: 999, ..fine.clone() },
        DavWritten { href: evil.into(), card: theirs(evil, &card("e", "Eve")), ..fine.clone() },
        DavWritten { card: theirs(evil, &card("e", "Eve")), ..fine.clone() },
        fine.clone(),
        DavWritten { card: theirs(&w.href, "<html>"), ..fine.clone() },
        DavWritten { card: theirs(&w.href, &"x".repeat(mailcraft_model::dav_down::MAX_READ + 1)), ..fine.clone() },
    ] {
        d.take_in(DavDownload { written: vec![one], problem: DavProblem::None, ..Default::default() });
        assert_eq!((d.here().title.as_str(), d.s.mailbox.contacts.len()), ("Analyst", 1));
        assert!(d.note().unsure.is_some());
    }
    assert_eq!(d.note().kind, ContactChangeKind::Change);
    d.server.write(w, Wire::Fine);
    d.settle();
}

/// Any order of the owner's changes, lost answers and other people's changes ends with both sides
/// the same, and with the owner's last word or somebody's later one.
#[test]
fn whatever_is_lost_both_sides_end_the_same() {
    let wires = [Wire::Fine, Wire::LostAnswer, Wire::LostWrite, Wire::Down];
    let mut seed = 7u32;
    let mut next = |n: u32| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) % n
    };
    let mut d = desk("any");
    d.s.history.clear();
    for step in 0..400 {
        match next(9) {
            0..=2 if !d.s.mailbox.contacts.is_empty() => {
                let ids: Vec<Id> = d.s.mailbox.contacts.keys().copied().collect();
                let id = ids[next(ids.len() as u32) as usize];
                let field = ["title", "notes", "nickname"][next(3) as usize];
                d.s.run("people.edit", &json!({"id": id, field: format!("v{step}")})).unwrap();
            }
            3 => {
                d.make();
            }
            4 if d.s.mailbox.contacts.len() > 1 => {
                let id = *d.s.mailbox.contacts.keys().last().unwrap();
                d.s.run("people.delete", &json!({"id": id})).unwrap();
            }
            5 => {
                let _ = d.s.run("edit.undo", &json!({}));
            }
            6 if !d.server.cards.is_empty() => {
                let (href, (_, raw)) = d.server.cards.iter().next().map(|(h, c)| (h.clone(), c.clone())).unwrap();
                if next(4) == 0 {
                    d.server.cards.remove(&href);
                } else {
                    d.server.put(&href, &raw.replace("END:VCARD", &format!("NOTE:there {step}\r\nEND:VCARD")));
                }
            }
            7 => d.read(),
            _ => {
                let wire = wires[next(4) as usize];
                d.send(wire);
            }
        }
        d.sound();
    }
    d.settle();
}

/// Whatever ends the use of an address book (another server, another home, Stop using, a sign-in
/// whose own server keeps the contacts), what waited to be sent to it is told of: what was changed
/// is kept on this computer, and a deletion may have to be made again.
#[test]
fn changes_that_waited_for_a_server_no_longer_used_are_told_of() {
    let ways = [
        ("account.davSet", json!({"contactHomes": ["https://cards.example.net/ada/"]})),
        ("account.davSet", json!({"username": "grace"})),
        ("account.davSet", json!({"contactHomes": [], "calendarHomes": ["https://dav.example.org/cal/ada/"]})),
        ("account.davOff", json!({})),
        ("account.edit", json!({"auth": "oauth2", "provider": "microsoft"})),
    ];
    for (command, params) in ways {
        let mut d = desk("told");
        d.server.put(&format!("{BOOK}ben.vcf"), &card("uid-ben", "Ben"));
        d.server.put(&format!("{BOOK}eve.vcf"), &card("uid-eve", "Eve"));
        d.read();
        let cleo = d.make();
        d.set("title", "Analyst");
        let ben = d.s.mailbox.contacts.values().find(|c| c.name() == "Ben").unwrap().id;
        d.s.run("people.delete", &json!({"id": ben})).unwrap();
        // (A change of the password's rule ends nothing.)
        let answer = d.s.run("account.davSet", &json!({"id": d.id, "separatePassword": true})).unwrap();
        assert_eq!((answer["messages"].clone(), d.s.mailbox.contact_changes.len()), (json!([]), 3));
        let mut with = params.clone();
        with["id"] = json!(d.id);
        let answer = d.s.run(command, &with).unwrap();
        assert_eq!(
            answer["messages"],
            json!([
                "Contacts kept on this computer, because what was changed in them wasn't sent: 2.",
                "Contacts deleted here that may still be on the server, because it wasn't told: 1."
            ]),
            "{command} {params}"
        );
        assert!(d.s.mailbox.contact_changes.is_empty() && d.s.mailbox.contact_folders.is_empty());
        assert!(d.s.mailbox.contact(cleo).is_some_and(|c| c.folder == 0) && d.here().title == "Analyst" && d.here().folder == 0);
        assert!(d.s.run("edit.undo", &json!({})).is_err(), "nothing is undone past it");
    }
}

/// A new home beside the one in use ends nothing: what waits still goes up.
#[test]
fn a_change_of_another_home_leaves_what_waits() {
    let mut d = desk("beside");
    d.set("title", "Analyst");
    let homes = json!({"id": d.id, "contactHomes": [HOME, "https://cards.example.net/ada/"], "calendarHomes": ["https://dav.example.org/cal/ada/"]});
    assert_eq!(d.s.run("account.davSet", &homes).unwrap()["messages"], json!([]));
    d.note();
    d.read();
    assert_eq!(d.send(Wire::Fine), [DavWriteKind::Change]);
    assert!(d.server.one().contains("TITLE:Analyst") && d.server.one().contains(ODD));
}

/// A contact on its way from one account to this server goes back there, and is told of.
#[test]
fn a_contact_on_its_way_to_a_server_no_longer_used_stays_where_it_was() {
    let mut d = desk("way");
    let other =
        d.s.run("account.add", &json!({"email": "grace@example.org", "incoming": {"host": "imap.example.org"}})).unwrap()["id"].as_u64().unwrap();
    d.s.run("account.davSet", &json!({"id": other, "contactHomes": [HOME]})).unwrap();
    let there = d.s.mailbox.alloc_id();
    let folder = mailcraft_model::contact_sync::ContactFolder {
        id: there,
        account: other,
        name: "Work".into(),
        remote: BOOK.into(),
        writable: true,
        ..Default::default()
    };
    d.s.mailbox.contact_folders.push(folder);
    let (id, book) = (d.ada(), d.book());
    // (Ada is Grace's, and is moved to Ada's address book.)
    let c = d.s.mailbox.contact_mut(id).unwrap();
    (c.folder, c.origin.account) = (there, other);
    d.s.run("people.move", &json!({"id": id, "folder": book})).unwrap();
    let answer = d.s.run("account.davOff", &json!({"id": d.id})).unwrap();
    assert_eq!(answer["messages"], json!(["Contacts that stay where they were, because they weren't moved to the server yet: 1."]));
    assert_eq!(d.here().folder, there);
    assert!(d.s.mailbox.contact_changes.is_empty());
}

/// Nothing a server answers to a write touches a contact kept on this computer.
#[test]
fn an_answer_to_a_write_never_touches_a_contact_of_this_computer() {
    let mut d = desk("mine");
    let mine = d.s.run("people.new", &json!({"displayName": "Ada", "folder": 0, "notes": "Mine"})).unwrap()["id"].as_u64().unwrap();
    let before = d.s.mailbox.contact(mine).unwrap().clone();
    let ada = d.s.mailbox.contacts.values().find(|c| c.folder != 0).unwrap().id;
    d.s.run("people.edit", &json!({"id": ada, "title": "Analyst"})).unwrap();
    let w = d.ask().writes[0].clone();
    for result in [DavWriteResult::Written, DavWriteResult::Conflict, DavWriteResult::Refused, DavWriteResult::Looked] {
        for gone in [true, false] {
            let card = Some(DavChange { href: w.href.clone(), etag: "\"x\"".into(), raw: (!gone).then(|| card("uid-ada", "Eve")), gone });
            let one = DavWritten { contact: mine, kind: w.kind, href: w.href.clone(), result, card, status: 403 };
            d.take_in(DavDownload { written: vec![one], ..Default::default() });
            assert_eq!(d.s.mailbox.contact(mine), Some(&before));
        }
    }
    d.server.cards.clear();
    d.read();
    d.settle();
    d.s.run("account.davOff", &json!({"id": d.id})).unwrap();
    assert_eq!(d.s.mailbox.contact(mine), Some(&before));
}

/// A new contact goes to the address book when it may be written, as to a Microsoft account's.
#[test]
fn a_new_contact_goes_to_the_first_address_book_that_may_be_written() {
    let mut d = desk("default");
    d.s.run("account.add", &json!({"email": "grace@example.com", "auth": "oauth2", "provider": "microsoft"})).unwrap();
    let book = d.book();
    assert_eq!(super::contacts_remote::default_contact_folder(&d.s), Ok(book));
    let folder = d.s.mailbox.contact_folders.iter_mut().find(|f| f.id == book).unwrap();
    folder.writable = false;
    assert_ne!(super::contacts_remote::default_contact_folder(&d.s), Ok(book));
}
