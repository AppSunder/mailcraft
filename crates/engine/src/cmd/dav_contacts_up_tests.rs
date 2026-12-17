// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The owner's contact changes going up to a contacts server (#209 D9), against a server of a few
//! lines that keeps cards by the rules of `If-Match` and `If-None-Match`, loses answers and has
//! other people changing its cards. What must hold whatever is lost: the owner's change isn't,
//! the card isn't made twice, and a later change there is never overwritten unseen.

use std::collections::BTreeMap;

use mailcraft_model::contact_sync::{ContactChange, ContactChangeKind, ContactField};
use mailcraft_model::{
    DavAsk, DavCalendar, DavChange, DavDownload, DavListing, DavProblem, DavRead, DavReadState, DavWrite, DavWriteKind, DavWriteResult, DavWritten,
    Id,
};
use serde_json::{Value, json};

use crate::Session;

const HOME: &str = "https://dav.example.org/card/ada/";
const BOOK: &str = "https://dav.example.org/card/ada/people/";
/// Properties MailCraft knows nothing of, a photo, and a birthday it can't show.
const ODD: &str = "X-PHONETIC-FIRST-NAME:AY-da\r\nPHOTO;ENCODING=b;TYPE=JPEG:AAECAwQFBgcICQ==\r\nitem1.X-ABRELATEDNAMES:Ben\r\nitem1.X-ABLabel:_$!<Brother>!$_\r\nBDAY:--0412\r\n";

/// What becomes of a write's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wire {
    Fine,
    /// The write is done, and the answer lost.
    LostAnswer,
    /// The write is done and said to be; what the server has of it then can't be read.
    Unread,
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
    /// What it makes of a card it takes; none of it at that address, when it gives nothing back.
    rewrites: Option<fn(&str) -> Option<String>>,
    /// Cards somebody else deleted.
    removed: std::collections::BTreeSet<String>,
    /// The names of contacts moved to this computer, which keeps only what is shown of them.
    moved_out: std::collections::BTreeSet<String>,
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

    /// What the owner can't have changed is in the card that is sent as it is on the server; in
    /// one made again as it was.
    fn unharmed(&self, w: &DavWrite) {
        let lines = |raw: &str| -> Vec<String> { raw.lines().map(str::to_string).collect() };
        let (sent, theirs) = (lines(&w.raw), self.cards.get(&w.href).filter(|(etag, _)| *etag == w.etag));
        if let (DavWriteKind::Change, Some((_, raw))) = (w.kind, theirs) {
            let shown = ["TITLE:", "NOTE:", "NICKNAME:"];
            for line in lines(raw).iter().filter(|l| !shown.iter().any(|s| l.starts_with(s))) {
                assert!(sent.contains(line), "{line} is gone from {}", w.raw);
            }
        } else if w.raw.contains("UID:uid-") {
            assert!(w.raw.contains("PHOTO;ENCODING=b;TYPE=JPEG:") && w.raw.contains("BDAY:--0412") && w.raw.contains("X-PHONETIC-FIRST-NAME:AY-da"));
        } else if !w.raw.is_empty() {
            let moved_out = self.moved_out.iter().any(|name| w.raw.contains(&format!("FN:{name}\r\n")));
            assert!(w.raw.contains("FN:Cleo") || moved_out, "made from what is shown alone: {}", w.raw);
        }
    }

    fn write(&mut self, w: &DavWrite, wire: Wire) -> DavWritten {
        assert!(w.href.starts_with(BOOK) && w.collection == BOOK, "{}", w.href);
        self.unharmed(w);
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
                match self.rewrites.map_or(Some(w.raw.clone()), |f| f(&w.raw)) {
                    Some(raw) => self.put(&w.href, &raw),
                    None => drop(self.cards.remove(&w.href)),
                }
                DavWriteResult::Written
            }
        };
        if wire == Wire::LostAnswer || wire == Wire::Unread {
            let done = out.result == DavWriteResult::Written && wire == Wire::Unread;
            (out.result, out.status) = (DavWriteResult::Unsure, if done { 204 } else { 0 });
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

    /// A read of what changed since the last one that was taken in, as the server's token says.
    fn read(&mut self) {
        let dav = self.s.mailbox.account(self.id).unwrap().dav.as_ref().unwrap();
        let token = dav.collections.iter().find(|c| c.href == BOOK).map(|c| c.sync_token.clone()).unwrap_or_default();
        let afresh = dav.collections.iter().any(|c| c.href == BOOK && c.afresh)
            && !self.s.mailbox.contact_changes.iter().any(|n| n.kind == ContactChangeKind::Delete && n.remote.starts_with(BOOK));
        // (As [`super::dav_contacts`] asks: from the start, with nothing to go on from.)
        let Some(since) = token.parse::<u32>().ok().filter(|_| !afresh) else { return self.read_all() };
        let new = |etag: &str| etag.trim_matches(['"', 't']).parse::<u32>().map_or(true, |n| n > since);
        let mut changes: Vec<DavChange> = self.server.cards.iter().filter(|(_, (etag, _))| new(etag)).map(|(h, _)| self.server.now(h)).collect();
        let contacts = self.s.mailbox.contacts.values().map(|c| c.origin.id.clone());
        let known = contacts.chain(self.s.mailbox.contact_changes.iter().map(|n| n.remote.clone()));
        let gone: std::collections::BTreeSet<String> = known.filter(|h| h.starts_with(BOOK) && !self.server.cards.contains_key(h)).collect();
        changes.extend(gone.iter().map(|h| self.server.now(h)));
        let sync_token = self.server.tags.to_string();
        let read = DavRead { href: BOOK.into(), state: DavReadState::Read, complete: true, sync_token, changes, ..Default::default() };
        self.take_in(DavDownload { collections: vec![read], ..Default::default() });
    }

    /// A whole read of the address book.
    fn read_all(&mut self) {
        let book = DavCalendar { href: BOOK.into(), name: "People".into(), ..Default::default() };
        let changes: Vec<DavChange> = self.server.cards.keys().map(|h| self.server.now(h)).collect();
        let members = Some(self.server.cards.keys().cloned().collect());
        let read = DavRead {
            href: BOOK.into(),
            state: DavReadState::Read,
            complete: true,
            sync_token: self.server.tags.to_string(),
            ctag: String::new(),
            changes,
            members,
        };
        let listing = Some(DavListing { calendars: vec![book], complete: true, capped: false });
        self.take_in(DavDownload { listing, collections: vec![read], ..Default::default() });
    }

    /// The first address book read, with another one listed.
    fn read_first_book(&mut self) {
        let changes: Vec<DavChange> = self.server.cards.keys().map(|h| self.server.now(h)).collect();
        let read = DavRead { href: BOOK.into(), state: DavReadState::Read, changes, ..Default::default() };
        self.take_in(DavDownload { collections: vec![read], ..Default::default() });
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
        for _ in 0..8 {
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
        self.read_all();
        assert_eq!(self.s.mailbox.contacts, before, "nor has a whole one");
    }

    /// As [`Desk::settle`], after somebody else changed something there too.
    fn settle_all(&mut self) {
        for _ in 0..8 {
            self.send(Wire::Fine);
        }
        self.read();
        self.settle();
    }

    fn delete(&mut self) {
        let id = self.ada();
        self.s.run("people.delete", &json!({"id": id})).unwrap();
    }

    fn undo(&mut self) {
        self.s.run("edit.undo", &json!({})).unwrap();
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

    fn book_at(&self, href: &str) -> Id {
        self.s.mailbox.contact_folders.iter().find(|f| f.remote == href).unwrap().id
    }

    fn book(&self) -> Id {
        self.s.mailbox.contact_folders.iter().find(|f| f.account == self.id).unwrap().id
    }

    fn make(&mut self) -> Id {
        let folder = self.book();
        self.make_in(folder)
    }

    fn move_to(&mut self, id: Id, folder: Id) -> Id {
        let moved = self.s.run("people.moveToFolder", &json!({"ids": [id], "folder": folder})).unwrap();
        moved["moved"][0]["id"].as_u64().unwrap()
    }

    /// How many there are called `name`: here, and on the server.
    fn count(&self, name: &str) -> (usize, usize) {
        let line = format!("FN:{name}\r\n");
        let here = self.s.mailbox.contacts.values().filter(|c| c.name() == name).count();
        (here, self.server.cards.values().filter(|(_, raw)| raw.contains(&line)).count())
    }

    fn make_in(&mut self, folder: Id) -> Id {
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
    // Another field says it arrived, unless by chance: that is said too.
    d.said.clear();
    d.set("title", "Analyst");
    d.set("notes", "Mine");
    d.send(Wire::LostAnswer);
    d.server.edit("TITLE:Analyst", "TITLE:Clerk");
    d.settle();
    assert_eq!((d.here().title.as_str(), d.here().notes.as_str()), ("Clerk", "Mine"));
    assert_eq!(d.said.len(), 1, "{:?}", d.said);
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
    for etag in ["", "W/\"1\"", "\"a b\"", "\"a\"b\"", &format!("\"{}\"", "e".repeat(1_100))] {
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

/// What the owner does while a request is out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act {
    Nothing,
    SameField,
    OtherField,
    Undo,
    UndoAndRedo,
    UndoAndEdit,
    Delete,
    DeleteAndUndo,
}

/// What is sent: a change, a new contact, one of this computer moved into the address book, a
/// deletion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Request {
    Change,
    Make,
    MoveIn,
    Delete,
}

/// What somebody else does to the card: nothing, before the request arrives or after it, to the
/// field the owner changes or to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Others {
    Nobody,
    Before(&'static str),
    After(&'static str),
}

/// Every request, whatever the owner does while it is out, whatever becomes of it and of the next
/// one, and whether somebody else changes the card before it arrives or after: what the owner wanted
/// last is what there is, here and there, or it is said; what isn't the owner's is as it was; and
/// the contact is there once, here and there.
#[test]
fn the_owners_last_wish_stands_whatever_becomes_of_a_request() {
    let wires = [Wire::Fine, Wire::LostAnswer, Wire::Unread, Wire::LostWrite, Wire::Down, Wire::Refuses(403)];
    let acts = [Act::Nothing, Act::SameField, Act::OtherField, Act::Undo, Act::UndoAndRedo, Act::UndoAndEdit, Act::Delete, Act::DeleteAndUndo];
    let others = [Others::Nobody, Others::Before("NOTE"), Others::After("NOTE"), Others::Before("TITLE"), Others::After("TITLE")];
    for request in [Request::Change, Request::Make, Request::MoveIn, Request::Delete] {
        for act in acts {
            if request == Request::Delete && matches!(act, Act::Delete | Act::DeleteAndUndo) || request == Request::Make && act == Act::UndoAndEdit {
                continue;
            }
            for first in wires {
                for next in [Wire::Fine, Wire::LostAnswer, Wire::LostWrite] {
                    for others in others {
                        one_request(request, act, first, next, others);
                    }
                }
            }
        }
    }
}

fn one_request(request: Request, act: Act, first: Wire, next: Wire, others: Others) {
    let cell = format!("{request:?}, {act:?}, {first:?}, {next:?}, others {others:?}");
    let mut d = desk("cell");
    let book = d.book();
    let id = match request {
        Request::Make => d.make(),
        Request::MoveIn => {
            let id = d.make_in(0);
            d.move_to(id, book)
        }
        _ => d.ada(),
    };
    match request {
        Request::Change => d.set("title", "Analyst"),
        Request::Delete => d.delete(),
        _ => {}
    }
    let name = if matches!(request, Request::Make | Request::MoveIn) { "Cleo" } else { "Ada" };
    let ask = d.ask();
    let w = ask.writes[0].clone();
    assert_eq!(ask.writes.len(), 1, "{cell}");
    let other = |d: &mut Desk, field: &str| {
        if let Some((_, raw)) = d.server.cards.get(&w.href).cloned() {
            let lines = raw.lines().filter(|l| field == "NOTE" || !l.starts_with(field) && *l != "END:VCARD").map(|l| format!("{l}\r\n"));
            let raw: String = lines.collect();
            let raw = if field == "NOTE" { raw.replace("END:VCARD\r\n", "") } else { raw };
            d.server.put(&w.href, &format!("{raw}{field}:theirs\r\nEND:VCARD\r\n"));
        }
    };
    if let Others::Before(field) = others {
        other(&mut d, field);
    }
    let written = d.server.write(&w, first);
    if let Others::After(field) = others {
        other(&mut d, field);
    }
    let theirs = |d: &Desk| d.server.cards.values().any(|(_, raw)| raw.contains(":theirs"));
    let changed = theirs(&d);
    let edit = |d: &mut Desk, field: &str| drop(d.s.run("people.edit", &json!({"id": id, field: "Last"})).unwrap());
    if request == Request::Delete && act != Act::Nothing {
        d.undo();
    }
    match act {
        Act::SameField => edit(&mut d, "title"),
        Act::OtherField => edit(&mut d, "nickname"),
        Act::Undo | Act::UndoAndEdit | Act::UndoAndRedo => {
            if request != Request::Delete {
                d.undo();
            }
            if act == Act::UndoAndRedo {
                d.s.run("edit.redo", &json!({})).unwrap();
            }
            if act == Act::UndoAndEdit {
                edit(&mut d, "title");
            }
        }
        Act::Delete => drop(d.s.run("people.delete", &json!({"id": id})).unwrap()),
        Act::DeleteAndUndo => {
            d.s.run("people.delete", &json!({"id": id})).unwrap();
            d.undo();
        }
        Act::Nothing => {}
    }
    d.sound();
    let shown = |d: &Desk| d.s.mailbox.contact(id).map(|c| (c.title.clone(), c.nickname.clone(), c.folder));
    let wish = shown(&d);
    assert!(d.count(name).0 <= 1 && d.count(name).1 <= 1, "{cell}");
    d.take_in(DavDownload { written: vec![written], ..Default::default() });
    d.sound();
    // (What the server said it took and somebody changed since is theirs, and no word is due.)
    // (After a lost answer it can't be told which came first, so a word is.)
    let known = match first {
        Wire::Fine | Wire::Unread => act == Act::Undo || matches!(others, Others::After(_)),
        Wire::Down | Wire::Refuses(_) => act == Act::Undo,
        Wire::LostAnswer | Wire::LostWrite => false,
    };
    let silent = (request != Request::Change || known) && !matches!(act, Act::SameField | Act::UndoAndEdit);
    let same = |now: &Option<(String, String, Id)>| {
        now == &wish || changed && silent && now.as_ref().zip(wish.as_ref()).is_some_and(|(n, w)| n.0 == "theirs" && (&n.1, n.2) == (&w.1, w.2))
    };
    assert!(same(&shown(&d)) || !d.said.is_empty(), "{cell}: {:?} for {wish:?}", shown(&d));
    d.send(next);
    d.settle_all();
    let there = wish.as_ref().is_some_and(|w| w.2 == book);
    let (here, server) = d.count(name);
    let refused = first == Wire::Refuses(403);
    if d.said.is_empty() {
        assert!(same(&shown(&d)), "{cell}: {:?} for {wish:?}", shown(&d));
        assert_eq!((here, server), (usize::from(wish.is_some()), usize::from(there)), "{cell}");
    } else {
        assert!(d.said.len() <= usize::from(refused) + usize::from(changed), "{cell}: {:?}", d.said);
        // (Kept there because somebody changed it, beside the one of this computer.)
        let both = usize::from(changed && wish.is_some() && !there && server == 1);
        assert_eq!((here, server <= 1), (1 + both, true), "{cell}: {:?}", d.said);
        assert!(wish.is_none() || here == 1 + both, "{cell}");
    }
    if request == Request::Change && matches!(act, Act::SameField | Act::UndoAndEdit) && others == Others::Nobody {
        // (Whatever was said of the first try, a refusal too.)
        assert!(d.here().title == "Last" && d.server.one().contains("TITLE:Last\r\n"), "{cell}: the later edit is gone");
    }
    // (Of the same field the owner's wins, unless it is known to have arrived, or may have, and
    // wasn't changed again here.)
    let arrived = matches!(first, Wire::Fine | Wire::Unread | Wire::LostAnswer) && matches!(act, Act::Nothing | Act::OtherField);
    let stands = match others {
        Others::After("TITLE") => arrived,
        Others::Before("TITLE") => request == Request::Delete && !matches!(act, Act::SameField | Act::UndoAndEdit),
        _ => true,
    };
    if changed && stands {
        assert!(theirs(&d), "{cell}: somebody else's change is gone");
    }
}

/// Whether one of `said` is of the contact `name`.
fn named(said: &[String], name: &str) -> bool {
    said.iter().any(|m| m.contains(&format!("\"{name}\"")))
}

/// Whether the owner was told that a contact deleted or moved away here is on the server still: it
/// may then be twice.
fn told(d: &Desk, name: &str) -> bool {
    let both: Vec<String> = d.said.iter().filter(|m| m.ends_with("it is back.") || m.ends_with(" too.")).cloned().collect();
    named(&both, name)
}

/// No contact is twice, here or there, unless that was said; nor is one the owner has in neither.
fn each_once(d: &Desk, at: &str) {
    let mut names: BTreeMap<String, (u32, u32)> = BTreeMap::new();
    for c in d.s.mailbox.contacts.values() {
        names.entry(c.name().to_string()).or_default().0 += 1;
    }
    // (One that is to go from the server is there until it does.)
    let notes = &d.s.mailbox.contact_changes;
    let goes = |href: &String| notes.iter().any(|n| !n.wanted(&d.s.mailbox) && (&n.remote == href || &n.place == href));
    for (_, (_, raw)) in d.server.cards.iter().filter(|(href, _)| !goes(href)) {
        names.entry(raw.lines().find_map(|l| l.strip_prefix("FN:")).unwrap().to_string()).or_default().1 += 1;
    }
    for (name, (here, there)) in names {
        assert!(here <= 1 && there <= 1 || told(d, &name), "{at}: {name} is {here} times here and {there} there: {:?}", d.said);
    }
}

/// In any order of the owner's changes (edits, new contacts, moves in and out, Undo and Redo, values
/// that can't be sent), lost answers, refusals, waits and other people's changes of the same fields
/// and of others: what can't be done changes nothing; no contact goes from here but by the owner or
/// by somebody's deletion of one nothing was wanted of; what the owner wrote last stays, or it is
/// said; what nobody here changed stays in the card ([`Server::unharmed`]); none is twice; and both
/// sides end the same.
#[test]
fn whatever_is_lost_nothing_of_the_owners_is_and_both_sides_end_the_same() {
    let wires = [Wire::Fine, Wire::Fine, Wire::LostAnswer, Wire::Unread, Wire::LostWrite, Wire::Down, Wire::Refuses(403)];
    for round in 1..=24u32 {
        let mut seed = round * 7;
        let mut next = |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % n
        };
        let mut d = desk("any");
        for (uid, name) in [("uid-ben", "Ben"), ("uid-eve", "Eve")] {
            d.server.put(&format!("{BOOK}{name}.vcf"), &card(uid, name));
        }
        d.read();
        d.s.history.clear();
        let book = d.book();
        for step in 0..250 {
            let at = format!("round {round}, step {step}");
            let (before, notes, said) = (d.s.mailbox.contacts.clone(), d.s.mailbox.contact_changes.clone(), d.said.len());
            let any = |d: &Desk, n: u32| d.s.mailbox.contacts.keys().copied().nth(n as usize % d.s.mailbox.contacts.len().max(1));
            let what = next(14);
            let pick = next(1_000);
            // What the owner's step is of, and what it makes of it.
            let mut step_of = None;
            match what {
                0..=2 => {
                    if let Some(id) = any(&d, pick) {
                        let field = ["title", "nickname"][next(2) as usize];
                        let value = format!("v{step}");
                        if d.s.run("people.edit", &json!({"id": id, field: value})).is_ok() {
                            let c = d.s.mailbox.contact(id).unwrap();
                            assert_eq!(if field == "title" { &c.title } else { &c.nickname }, &value, "{at}");
                            step_of = Some(id);
                        }
                    }
                }
                3 => {
                    let folder = [book, 0][next(2) as usize];
                    let new = json!({"displayName": format!("Cleo{step}"), "title": "Pilot", "folder": folder});
                    d.s.run("people.new", &new).unwrap();
                }
                4 => {
                    if let Some(id) = any(&d, pick) {
                        d.s.run("people.delete", &json!({"id": id})).unwrap();
                        assert!(d.s.mailbox.contact(id).is_none(), "{at}");
                        step_of = Some(id);
                    }
                }
                5 | 6 => {
                    let _ = d.s.run(["edit.undo", "edit.redo"][what as usize - 5], &json!({}));
                }
                7 | 8 => {
                    if let Some(id) = any(&d, pick) {
                        let to = if d.s.mailbox.contact(id).unwrap().folder == 0 { book } else { 0 };
                        let was = d.s.mailbox.clone();
                        match d.s.run("people.moveToFolder", &json!({"ids": [id], "folder": to})) {
                            Ok(moved) => {
                                let now = d.s.mailbox.contact(moved["moved"][0]["id"].as_u64().unwrap()).unwrap();
                                assert_eq!((now.folder, now.name(), &now.title), (to, before[&id].name(), &before[&id].title), "{at}");
                                if to == 0 {
                                    d.server.moved_out.insert(before[&id].name().to_string());
                                }
                                step_of = Some(id);
                            }
                            Err(_) => assert!(d.s.mailbox == was, "{at}"),
                        }
                    }
                }
                9 => {
                    if let Some(id) = any(&d, pick).filter(|id| d.s.mailbox.contact(*id).unwrap().folder != 0) {
                        let was = d.s.mailbox.clone();
                        let bad =
                            [json!({"label": "", "value": "no address"}), json!({"label": "", "value": format!("{}@example.org", "a".repeat(300))})];
                        let done = d.s.run("people.edit", &json!({"id": id, "emails": [bad[next(2) as usize]]}));
                        assert!(done.is_err(), "{at}: {:?}, {:?}", d.s.mailbox.contact(id), d.s.mailbox.contact_changes);
                        assert!(d.s.mailbox == was, "{at}");
                    }
                }
                10 if !d.server.cards.is_empty() => {
                    let nth = pick as usize % d.server.cards.len();
                    let (href, (_, raw)) = d.server.cards.iter().nth(nth).map(|(h, c)| (h.clone(), c.clone())).unwrap();
                    let line = match next(6) {
                        0 => {
                            d.server.cards.remove(&href);
                            d.server.removed.insert(href);
                            continue;
                        }
                        1 => format!("X-THERE:{step}"),
                        2 | 3 => format!("TITLE:there {step}"),
                        _ => format!("NOTE:there {step}"),
                    };
                    let raw: String = raw
                        .lines()
                        .filter(|l| *l != "END:VCARD" && !(line.starts_with("TITLE") && l.starts_with("TITLE")))
                        .map(|l| format!("{l}\r\n"))
                        .collect();
                    d.server.put(&href, &format!("{raw}{line}\r\nEND:VCARD\r\n"));
                }
                11 => [Desk::read, Desk::read_all][next(2) as usize](&mut d),
                _ => drop(d.send(wires[next(7) as usize])),
            }
            d.sound();
            each_once(&d, &at);
            let undo = matches!(what, 5 | 6);
            for (id, was) in &before {
                if undo || step_of == Some(*id) {
                    continue;
                }
                let note = notes.iter().find(|n| n.contact == *id);
                let said = named(d.said.get(said..).unwrap(), &was.name());
                let Some(now) = d.s.mailbox.contact(*id) else {
                    let wanted = note
                        .is_some_and(|n| !n.fields.is_empty() || n.kind == ContactChangeKind::Create || n.unsure.as_ref().is_some_and(|u| u.deleted));
                    assert!(!wanted && was.folder != 0 && d.server.removed.contains(&was.origin.id), "{at}: {} went: {note:?}", was.name());
                    continue;
                };
                assert!(now.folder == was.folder || said, "{at}");
                // (One kept on this computer is nobody's but the owner's.)
                let theirs = |f: ContactField| {
                    let unwritten = note
                        .is_some_and(|n| n.kind == ContactChangeKind::Create && n.unsure.is_none() || n.fields.contains(&f) && n.unsure.is_none());
                    was.folder != 0 && !unwritten
                };
                assert!(now.title == was.title || said || theirs(ContactField::Title) && now.title.starts_with("there"), "{at}: {note:?}, {now:?}");
                assert!(now.nickname == was.nickname || said, "{at}: {note:?}, {now:?}");
            }
        }
        d.settle_all();
        each_once(&d, &format!("the end of round {round}"));
    }
}

#[test]
fn a_deletion_undone_is_undone_whatever_became_of_it_and_of_its_next_tries() {
    for lost in [Wire::LostAnswer, Wire::LostWrite] {
        let mut d = desk("undelete");
        d.delete();
        d.send(lost);
        d.send(Wire::Down);
        d.send(Wire::Down);
        d.undo();
        d.read();
        assert_eq!(d.here().title, "Engineer", "{lost:?}");
        d.settle();
        assert!(d.server.one().contains(ODD) && d.said.is_empty(), "{lost:?}: {:?}", d.said);
    }
}

/// With a second address book that takes `versions` of vCard (none: it doesn't say).
fn two_books(d: &mut Desk, versions: &[&str]) -> Id {
    let other = format!("{HOME}team/");
    let components = versions.iter().map(|v| v.to_string()).collect();
    let books = vec![
        DavCalendar { href: BOOK.into(), name: "B".into(), ..Default::default() },
        DavCalendar { href: other.clone(), name: "B".into(), components, ..Default::default() },
    ];
    d.take_in(DavDownload { listing: Some(DavListing { calendars: books, complete: true, capped: false }), ..Default::default() });
    d.s.mailbox.contact_folders.iter().find(|f| f.remote == other).unwrap().id
}

/// A move is made from the server's own card or not at all.
#[test]
fn a_move_that_would_lose_something_of_the_card_is_refused() {
    let href = format!("{BOOK}ada.vcf");
    let ways: [(&str, &[&str], fn(&mut Desk, &str)); 4] = [
        ("an old card", &[], |d, href| d.server.put(href, &card("uid-ada", "Ada").replace("VERSION:3.0", "VERSION:2.1"))),
        ("bytes that are no text", &[], |d, href| d.server.put(href, &card("uid-ada", "Ada").replace("AY-da", "A\u{fffd}"))),
        ("another version", &["4.0"], |_, _| {}),
        ("no copy of it", &[], |_, _| {}),
    ];
    for (which, versions, change) in ways {
        let mut d = desk("refuse-move");
        let to = two_books(&mut d, versions);
        change(&mut d, &href);
        d.read_first_book();
        if which == "no copy of it" {
            crate::dav_cards::Cards::open(d.s.path.as_deref().unwrap(), d.id).drop_one(&href);
        }
        let (id, before) = (d.ada(), d.s.mailbox.clone());
        let said = d.s.run("people.moveToFolder", &json!({"ids": [id], "folder": to})).unwrap_err().to_string();
        assert!(!said.is_empty() && d.s.mailbox == before, "{which}");
    }
    // One whose card can say more than is shown moves whole.
    let mut d = desk("move-whole");
    let to = two_books(&mut d, &["3.0", "4.0"]);
    let raw = card("uid-ada", "Ada").replace("NOTE:Old", &format!("NICKNAME:A,B\r\nNOTE:{}", "n".repeat(100_001)));
    d.server.put(&href, &raw);
    d.read_first_book();
    let id = d.ada();
    d.s.run("people.moveToFolder", &json!({"ids": [id], "folder": to})).unwrap();
    assert!(d.ask().writes[0].raw == raw);
}

/// While a contact waits to go from its server, a read that finds its card changed there leaves
/// the copy it was moved from, and the change is not deleted with it.
#[test]
fn a_card_changed_there_while_its_move_waits_is_not_deleted() {
    let mut d = desk("move-changed");
    let to = two_books(&mut d, &[]);
    let id = d.ada();
    d.s.run("people.moveToFolder", &json!({"ids": [id], "folder": to})).unwrap();
    d.server.edit("NOTE:Old", "NOTE:Theirs");
    d.read_first_book();
    let w = d.ask().writes[0].clone();
    assert!(w.raw.contains(ODD) && w.raw.contains("NOTE:Old"));
    let card = Some(DavChange { href: w.href.clone(), etag: "\"n\"".into(), raw: Some(w.raw.clone()), gone: false });
    let made = DavWritten { contact: w.contact, kind: w.kind, href: w.href.clone(), result: DavWriteResult::Written, card, status: 201 };
    d.take_in(DavDownload { written: vec![made], ..Default::default() });
    for _ in 0..3 {
        d.send(Wire::Fine);
    }
    assert!(d.server.one().contains("NOTE:Theirs") && d.said.len() == 1, "{:?}", d.said);
}

/// Where the card of a contact deleted here isn't known any more, an Undo makes it again from what
/// is shown, and says so.
#[test]
fn a_contact_made_again_without_its_card_is_told_of() {
    let mut d = desk("bare");
    crate::dav_cards::Cards::open(d.s.path.as_deref().unwrap(), d.id).drop_one(&format!("{BOOK}ada.vcf"));
    d.delete();
    d.send(Wire::Fine);
    assert!(d.server.cards.is_empty() && d.said.is_empty());
    d.undo();
    let ask = d.ask();
    assert!(ask.writes[0].raw.contains("TITLE:Engineer") && !ask.writes[0].raw.contains("PHOTO"));
    assert!(d.said.len() == 1 && d.said[0].contains("photo"), "{:?}", d.said);
    d.s.clock.now = Some(d.s.now() + 3_600);
    let w = &d.ask().writes[0];
    assert_eq!((w.kind, d.said.len()), (DavWriteKind::Look, 1), "said once");
}

/// The first try of a new contact arrived after all, when a look had said it hadn't: what was
/// changed here since goes onto it.
#[test]
fn an_edit_after_a_create_that_came_late_is_not_lost() {
    let mut d = desk("late");
    let id = d.make();
    let late = d.ask().writes[0].clone();
    d.send(Wire::Fine);
    assert!(!d.server.cards.contains_key(&late.href));
    d.s.run("people.edit", &json!({"id": id, "title": "Captain"})).unwrap();
    d.server.put(&late.href, &late.raw);
    assert_eq!(d.send(Wire::Fine), [DavWriteKind::Create]);
    d.settle();
    assert!(d.server.cards[&late.href].1.contains("TITLE:Captain"));
    assert_eq!(d.s.mailbox.contact(id).unwrap().title, "Captain");
}

/// A server that writes a value its own way doesn't make an undo of it look like no change, and
/// one that is a guess is told of.
#[test]
fn an_undo_stands_where_the_server_writes_the_value_another_way() {
    for (wire, title, said) in [(Wire::Unread, "Engineer", 0), (Wire::Fine, "Engineer", 0), (Wire::LostAnswer, "ANALYST", 1)] {
        let mut d = desk("shouts");
        d.server.rewrites = Some(|raw| Some(raw.replace("TITLE:Analyst", "TITLE:ANALYST")));
        d.set("title", "Analyst");
        let w = d.ask().writes[0].clone();
        let written = d.server.write(&w, wire);
        d.undo();
        d.take_in(DavDownload { written: vec![written], ..Default::default() });
        d.settle();
        assert_eq!((d.here().title.as_str(), d.said.len()), (title, said), "{wire:?}: {:?}", d.said);
    }
}

/// Somebody else gave one field the value the owner did, by chance: the other one the owner changed
/// goes again.
#[test]
fn one_field_that_is_the_same_by_chance_drops_no_other() {
    let mut d = desk("chance");
    d.set("title", "Analyst");
    d.set("notes", "Mine");
    d.send(Wire::LostWrite);
    d.server.edit("TITLE:Engineer", "TITLE:Analyst");
    d.settle();
    assert!(d.server.one().contains("NOTE:Mine") && d.here().notes == "Mine");
}

/// Somebody changed what isn't shown here of a contact deleted here: it is back, and that is said.
/// A server that only counts another version, or writes the line breaks another way, changed nothing.
#[test]
fn a_contact_deleted_here_whose_photo_changed_there_is_back() {
    let mut d = desk("photo");
    d.delete();
    d.server.edit("AAECAwQFBgcICQ==", "CQgHBgUEAwIBAA==");
    d.settle();
    assert!(d.server.one().contains("CQgHBgUEAwIBAA==") && d.said.len() == 1, "{:?}", d.said);
    d.said.clear();
    d.delete();
    d.server.edit("\r\n", "\n");
    d.settle();
    assert!(d.server.cards.is_empty() && d.said.is_empty(), "{:?}", d.said);
}

/// A refused change says nothing of the deletion after it, nor a refused deletion of an edit.
#[test]
fn a_refusal_is_of_what_was_asked_alone() {
    let mut d = desk("refused-other");
    d.set("title", "Analyst");
    let w = d.ask().writes[0].clone();
    d.delete();
    let written = d.server.write(&w, Wire::Refuses(403));
    d.take_in(DavDownload { written: vec![written], ..Default::default() });
    d.settle();
    assert!(d.server.cards.is_empty() && d.s.mailbox.contacts.is_empty() && d.said.is_empty(), "{:?}", d.said);
}

/// A server that takes a card and has nothing at its address isn't sent it over and over.
#[test]
fn a_card_taken_and_not_there_is_kept_here_and_sent_once() {
    for make in [true, false] {
        let mut d = desk("swallows");
        d.server.rewrites = Some(|_| None);
        let id = if make { d.make() } else { d.ada() };
        if !make {
            d.set("title", "Pilot");
        }
        for _ in 0..4 {
            d.send(Wire::Fine);
        }
        let c = d.s.mailbox.contact(id).unwrap();
        assert_eq!((c.title.as_str(), c.folder, d.server.writes.len(), d.said.len()), ("Pilot", 0, 1, 1), "{:?}", d.said);
        assert!(d.s.mailbox.contact_changes.is_empty());
    }
    // So when a read finds it out first.
    let mut d = desk("swallows-read");
    d.server.rewrites = Some(|_| None);
    d.set("title", "Pilot");
    d.send(Wire::Unread);
    d.read();
    assert_eq!((d.here().title.as_str(), d.here().folder, d.said.len()), ("Pilot", 0, 1), "{:?}", d.said);
}

/// An edit taken back while it was out, that didn't go, leaves nothing to send.
#[test]
fn a_change_taken_back_before_it_went_is_none() {
    let mut d = desk("nothing");
    d.set("title", "Analyst");
    let w = d.ask().writes[0].clone();
    d.undo();
    let written = d.server.write(&w, Wire::Down);
    d.take_in(DavDownload { written: vec![written], ..Default::default() });
    assert!(d.s.mailbox.contact_changes.is_empty());
}

/// A server that says another version at every look is asked after longer and longer waits.
#[test]
fn a_server_that_never_agrees_is_asked_less_and_less() {
    let mut waits = Vec::new();
    let mut d = desk("restless");
    d.set("title", "Analyst");
    for n in 0..4 {
        d.server.edit("NOTE:", &format!("NOTE:{n}"));
        d.send(Wire::Fine);
        waits.push(d.note().next_try - d.s.now());
    }
    assert!(waits[0] > 0 && waits.windows(2).all(|w| w[0] < w[1]), "{waits:?}");
    // A deletion too, and a new contact the server says is there and has none of.
    let mut d = desk("restless-new");
    d.make();
    let w = d.ask().writes[0].clone();
    let gone = Some(DavChange { href: w.href.clone(), gone: true, ..Default::default() });
    let one = DavWritten { contact: w.contact, kind: w.kind, href: w.href.clone(), result: DavWriteResult::Conflict, card: gone, status: 412 };
    d.take_in(DavDownload { written: vec![one], ..Default::default() });
    assert!(d.note().next_try > d.s.now() && d.note().unsure.is_none());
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
    let microsoft = json!({"email": "grace@example.com", "auth": "oauth2", "provider": "microsoft"});
    let other = d.s.run("account.add", &microsoft).unwrap()["id"].as_u64().unwrap();
    let there = d.s.mailbox.ensure_main_contact_folder(other).unwrap();
    let (id, book) = (d.ada(), d.book());
    // (Ada is in Microsoft's contacts, and is moved to the address book.)
    let c = d.s.mailbox.contact_mut(id).unwrap();
    (c.folder, c.origin.account, c.origin.id) = (there, other, "m1".into());
    d.s.run("people.moveToFolder", &json!({"ids": [id], "folder": book})).unwrap();
    assert_eq!(d.here().folder, book);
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

/// A contact of this computer moved to the address book, and the move undone before it is known
/// whether its card arrived: the card goes there, and the contact is once, here. Redone, it is
/// once there.
#[test]
fn a_move_into_an_address_book_that_is_undone_leaves_one_contact() {
    for wire in [Wire::Fine, Wire::LostAnswer, Wire::Unread, Wire::LostWrite, Wire::Down] {
        for then in ["", "redo", "edit", "delete", "delete and undo", "read"] {
            let mut d = desk("move-undone");
            let (id, book) = (d.make_in(0), d.book());
            d.move_to(id, book);
            let w = d.ask().writes[0].clone();
            let written = d.server.write(&w, wire);
            d.undo();
            d.sound();
            match then {
                "redo" => drop(d.s.run("edit.redo", &json!({})).unwrap()),
                "edit" => drop(d.s.run("people.edit", &json!({"id": id, "title": "Captain"})).unwrap()),
                "delete" | "delete and undo" => drop(d.s.run("people.delete", &json!({"id": id})).unwrap()),
                "read" => d.read(),
                _ => {}
            }
            if then == "delete and undo" {
                d.undo();
            }
            d.sound();
            d.take_in(DavDownload { written: vec![written], ..Default::default() });
            d.settle();
            let want = if then == "redo" { (1, 1) } else { (usize::from(then != "delete"), 0) };
            assert_eq!(d.count("Cleo"), want, "{wire:?}, {then}");
            if let Some(c) = d.s.mailbox.contact(id) {
                assert_eq!((c.folder, c.title.as_str()), (if then == "redo" { book } else { 0 }, if then == "edit" { "Captain" } else { "Pilot" }));
            }
            assert!(d.said.is_empty(), "{wire:?}, {then}: {:?}", d.said);
        }
    }
    // Somebody changed it there meanwhile: it is kept there, and that is said.
    for change in ["NOTE:theirs\r\nEND:VCARD", "PHOTO;ENCODING=b;TYPE=JPEG:AAEC\r\nEND:VCARD"] {
        let mut d = desk("move-undone-changed");
        let (id, book) = (d.make_in(0), d.book());
        d.move_to(id, book);
        let w = d.ask().writes[0].clone();
        d.server.write(&w, Wire::LostAnswer);
        d.undo();
        let raw = d.server.cards[&w.href].1.replace("END:VCARD", change);
        d.server.put(&w.href, &raw);
        d.settle();
        assert_eq!((d.count("Cleo"), d.said.len()), ((2, 1), 1), "{:?}", d.said);
        assert!(d.s.mailbox.contact(id).is_some_and(|c| c.folder == 0) && d.server.cards[&w.href].1 == raw);
    }
}

/// A new contact deleted here before it was known to be made, that somebody changed there: it is
/// back, and that is said.
#[test]
fn a_new_contact_deleted_here_and_changed_there_is_back_and_said() {
    for first in [true, false] {
        let mut d = desk("made-changed");
        let id = d.make();
        let w = d.ask().writes[0].clone();
        d.server.write(&w, Wire::LostAnswer);
        d.s.run("people.delete", &json!({"id": id})).unwrap();
        let raw = d.server.cards[&w.href].1.replace("TITLE:Pilot", "TITLE:Judge");
        d.server.put(&w.href, &raw);
        if first {
            d.read();
        }
        d.settle();
        assert_eq!((d.count("Cleo"), d.said.len()), ((1, 1), 1), "{:?}", d.said);
        assert!(d.server.cards[&w.href].1.contains("TITLE:Judge"));
    }
}

/// A card that changed there while its contact's deletion waits isn't taken in, and is read again
/// once the deletion is undone, or the move it belongs to refused.
#[test]
fn what_changed_there_while_a_deletion_waits_shows_once_it_is_undone() {
    for refused in [false, true] {
        let mut d = desk("skipped");
        if refused {
            // (Its deletion is held until the one it was moved to is made.)
            let to = two_books(&mut d, &[]);
            let id = d.ada();
            d.move_to(id, to);
        } else {
            d.delete();
        }
        d.server.edit("NOTE:Old", "NOTE:Theirs");
        d.read();
        if refused {
            let w = d.ask().writes[0].clone();
            let no = DavWritten { contact: w.contact, kind: w.kind, href: w.href, result: DavWriteResult::Refused, card: None, status: 403 };
            d.take_in(DavDownload { written: vec![no], ..Default::default() });
            assert_eq!((d.here().folder, d.said.len()), (d.book_at(BOOK), 1), "{:?}", d.said);
        } else {
            d.undo();
        }
        d.read();
        assert_eq!(d.here().notes, "Theirs", "refused: {refused}");
    }
}

/// What can't be kept as it is typed is refused before anything changes, also where it is added.
#[test]
fn a_bad_address_added_is_refused_before_anything_changes() {
    let mut d = desk("bad-address");
    let id = d.ada();
    let old = json!({"label": "home", "value": "uid-ada@example.org"});
    let many: Vec<Value> = (0..51).map(|i| json!({"label": "", "value": format!("a{i}@example.org")})).collect();
    // (Of a contact nothing waits of, of one whose change waits, and of a new one.)
    let mine = json!([old, {"label": "work", "value": "ada@work.example.org"}]);
    let new = d.make();
    for (id, first) in [(id, None), (id, Some(&mine)), (new, None)] {
        if let Some(first) = first {
            d.s.run("people.edit", &json!({"id": id, "emails": first})).unwrap();
        }
        for emails in [json!([old, {"label": "", "value": "no address"}]), json!(many)] {
            let before = d.s.mailbox.clone();
            assert!(d.s.run("people.edit", &json!({"id": id, "emails": emails})).is_err(), "{emails}");
            assert!(d.s.mailbox == before);
        }
    }
}

/// A deletion that was done, whose answer says it wasn't (one tried twice on the way): with the
/// deletion undone meanwhile, the contact is made again.
#[test]
fn a_deletion_that_found_nothing_was_done() {
    for undone in [true, false] {
        let mut d = desk("deleted-twice");
        d.delete();
        let w = d.ask().writes[0].clone();
        d.server.cards.clear();
        if undone {
            d.undo();
        }
        let written = d.server.write(&w, Wire::Fine);
        assert_eq!(written.result, DavWriteResult::Conflict);
        d.take_in(DavDownload { written: vec![written], ..Default::default() });
        d.settle();
        let want = usize::from(undone);
        assert_eq!((d.count("Ada"), d.said.len()), ((want, want), 0), "{:?}", d.said);
    }
}

/// A card there that can't be read is looked at again, after longer waits, and the owner is told
/// once; and a refusal for bytes that are no text says so.
#[test]
fn a_card_that_cannot_be_read_is_told_of_once() {
    let mut d = desk("unreadable");
    d.set("title", "Analyst");
    d.send(Wire::LostAnswer);
    d.server.put(&format!("{BOOK}ada.vcf"), "no card");
    for _ in 0..3 {
        assert_eq!(d.send(Wire::Fine), [DavWriteKind::Look]);
    }
    assert!(d.said.len() == 1 && d.said[0].contains("Ada"), "{:?}", d.said);
    assert_eq!(d.here().title, "Analyst");
    let mut d = desk("no-text");
    d.server.edit("AY-da", "A\u{fffd}");
    d.read();
    let id = d.ada();
    let said = d.s.run("people.edit", &json!({"id": id, "title": "Analyst"})).unwrap_err().to_string();
    assert!(said.contains("not text"), "{said}");
}

/// The address a new contact is made at is in the mailbox before anything is sent: a program that
/// stopped after sending, with nothing saved of that, makes it once.
#[test]
fn a_new_contact_sent_and_not_saved_is_made_once() {
    let mut d = desk("crash");
    let id = d.make();
    let saved = d.s.mailbox.clone();
    assert_eq!(d.send(Wire::Fine), [DavWriteKind::Create]);
    d.s.mailbox = saved;
    d.settle();
    assert_eq!((d.count("Cleo"), d.s.mailbox.contact(id).is_some()), ((1, 1), true));
}

/// An answer for a contact whose address book isn't in the settings is asked for again later.
#[test]
fn an_answer_about_an_address_book_the_settings_lack_waits() {
    let mut d = desk("no-collection");
    d.set("title", "Analyst");
    d.send(Wire::LostAnswer);
    d.s.clock.now = Some(d.s.now() + 3_600);
    let w = d.ask().writes[0].clone();
    let written = d.server.write(&w, Wire::Fine);
    d.s.mailbox.account_mut(d.id).unwrap().dav.as_mut().unwrap().collections.clear();
    d.take_in(DavDownload { written: vec![written], ..Default::default() });
    assert!(d.note().unsure.is_some() && d.note().next_try > d.s.now());
}

/// What isn't sent is no change to send: a favourite is marked with a change waiting, also where
/// changes aren't sent.
#[test]
fn a_favourite_is_marked_while_a_change_waits() {
    let mut d = desk("favourite");
    d.set("title", "Analyst");
    d.s.switch_dav(None);
    assert!(!d.s.dav_writes_on());
    let id = d.ada();
    d.s.run("people.favorite", &json!({"id": id, "value": true})).unwrap();
    assert!(d.here().favorite);
    assert!(d.s.run("people.edit", &json!({"id": id, "title": "Judge"})).is_err());
}

/// A read beside a waiting deletion goes on to its end, whatever it skipped; the address book is
/// listed whole once the deletion doesn't wait any more, and only then.
#[test]
fn a_card_skipped_for_a_deletion_is_asked_for_once_it_does_not_wait() {
    let mut d = desk("afresh");
    let to = two_books(&mut d, &[]);
    let id = d.ada();
    d.move_to(id, to);
    d.server.edit("NOTE:Old", "NOTE:Theirs");
    d.read();
    let state = |d: &Desk| d.s.mailbox.account(d.id).unwrap().dav.as_ref().unwrap().collections.iter().find(|c| c.href == BOOK).unwrap().clone();
    assert_eq!(state(&d).sync_token, d.server.tags.to_string(), "the read went on");
    let asked = |d: &mut Desk| d.ask().collections.iter().find(|c| c.href == BOOK).unwrap().sync_token.clone();
    let w = d.ask().writes[0].clone();
    let later = DavWritten { contact: w.contact, kind: w.kind, href: w.href.clone(), result: DavWriteResult::NotSent, card: None, status: 0 };
    d.take_in(DavDownload { written: vec![later], ..Default::default() });
    assert_ne!(asked(&mut d), "", "it still waits");
    d.s.clock.now = Some(d.s.now() + 3_600);
    let w = d.ask().writes[0].clone();
    let no = DavWritten { contact: w.contact, kind: w.kind, href: w.href, result: DavWriteResult::Refused, card: None, status: 403 };
    d.take_in(DavDownload { written: vec![no], ..Default::default() });
    // (Back where it was, its card there is looked at before anything is read.)
    assert_eq!(d.send(Wire::Fine), [DavWriteKind::Look]);
    assert_eq!(asked(&mut d), "");
    d.read_all();
    assert_eq!(d.here().notes, "Theirs");
    assert_ne!(asked(&mut d), "", "once");
}

/// An edit whose answer was lost is still unknown after a move that was refused.
#[test]
fn a_move_that_is_refused_forgets_no_lost_answer() {
    let mut d = desk("move-lost");
    let to = two_books(&mut d, &[]);
    d.set("title", "Analyst");
    d.send(Wire::LostAnswer);
    let id = d.ada();
    d.move_to(id, to);
    let w = d.ask().writes[0].clone();
    let no = DavWritten { contact: w.contact, kind: w.kind, href: w.href, result: DavWriteResult::Refused, card: None, status: 403 };
    d.take_in(DavDownload { written: vec![no], ..Default::default() });
    assert!(d.note().unsure.is_some());
    assert_eq!(d.send(Wire::Fine), [DavWriteKind::Look]);
    d.settle();
    assert_eq!((d.here().title.as_str(), d.count("Ada")), ("Analyst", (1, 1)));
}

/// While its unwanted card is being removed, a contact of this computer isn't shown as not sent, and
/// moving it to another address book says what it waits for.
#[test]
fn a_contact_whose_card_is_being_removed_is_this_computers() {
    let mut d = desk("removing");
    let to = two_books(&mut d, &[]);
    let (id, book) = (d.make_in(0), d.book_at(BOOK));
    d.move_to(id, book);
    assert_eq!(d.s.run("people.get", &json!({"id": id})).unwrap()["notSent"], true);
    d.send(Wire::LostAnswer);
    d.undo();
    assert_eq!(d.s.run("people.get", &json!({"id": id})).unwrap()["notSent"], false);
    d.read();
    assert_eq!(d.note().kind, ContactChangeKind::Delete);
    assert_eq!(d.s.run("people.get", &json!({"id": id})).unwrap()["notSent"], false);
    let said = d.s.run("people.moveToFolder", &json!({"ids": [id], "folder": to})).unwrap_err().to_string();
    assert!(said.contains("still being sent"), "{said}");
}

/// A card that a server's pages name as deleted and then as there again, while something of the
/// owner's waits for it: it is the card it was, and the change goes into it as ever, or the
/// deletion to it.
#[test]
fn a_card_deleted_and_there_again_in_one_read_keeps_what_waits_for_it() {
    let href = format!("{BOOK}ada.vcf");
    let again = |d: &mut Desk, readable: bool| {
        let gone = DavChange { href: href.clone(), gone: true, ..Default::default() };
        let there = d.server.now(&href);
        let changes = vec![gone, if readable { there } else { DavChange { raw: None, ..there } }];
        let read = DavRead {
            href: BOOK.into(),
            state: DavReadState::Read,
            complete: true,
            sync_token: d.server.tags.to_string(),
            changes,
            ..Default::default()
        };
        d.take_in(DavDownload { collections: vec![read], ..Default::default() });
        d.sound();
    };
    for (other, lost) in [(false, false), (true, false), (false, true), (true, true)] {
        let mut d = desk(&format!("again-{other}-{lost}"));
        d.set("title", "Chief");
        if lost {
            d.send(Wire::LostAnswer);
        }
        if other {
            d.server.edit("NOTE:Old", "NOTE:Theirs");
        }
        again(&mut d, true);
        assert_eq!(d.here().title, "Chief", "{other} {lost}");
        d.settle_all();
        let card = d.server.one().to_string();
        assert!(card.contains("TITLE:Chief") && card.contains("X-PHONETIC-FIRST-NAME:AY-da"), "{other} {lost}: {card}");
        assert!(card.contains(if other { "NOTE:Theirs" } else { "NOTE:Old" }), "{other} {lost}: {card}");
        assert!(d.server.cards.contains_key(&href) && d.s.mailbox.contacts.len() == 1 && d.said.is_empty(), "{other} {lost}: {:?}", d.said);
    }
    for readable in [true, false] {
        let mut d = desk(&format!("again-deleted-{readable}"));
        d.delete();
        again(&mut d, readable);
        assert!(d.s.mailbox.contacts.is_empty());
        d.settle();
        assert!(d.server.cards.is_empty(), "{readable}");
    }
    // Also when what is there again can't be read this time.
    let mut d = desk("again-unreadable");
    d.set("title", "Chief");
    again(&mut d, false);
    assert_eq!(d.here().title, "Chief");
    d.settle_all();
    assert!(d.server.one().contains("TITLE:Chief") && d.server.cards.contains_key(&href) && d.s.mailbox.contacts.len() == 1, "{:?}", d.said);
}

/// A second account whose contacts are on a server of another kind, and its folder.
fn graph_folder(d: &mut Desk) -> Id {
    let eve = json!({"email": "eve@example.org", "incoming": {"host": "outlook.example.org"}, "auth": "oauth2"});
    let eve = d.s.run("account.add", &eve).unwrap()["id"].as_u64().unwrap();
    let download =
        json!({"account": eve, "email": "eve@example.org", "complete": true, "contacts": [{"id": "e-1", "first": "Fay", "displayName": "Fay"}]});
    d.s.run("sync.applyContacts", &json!({"download": download})).unwrap();
    let folder = d.s.mailbox.main_contact_folder(eve).unwrap();
    assert!(!d.s.mailbox.account(eve).unwrap().contacts_in_dav() && d.s.mailbox.contact_folder(folder).unwrap().writable);
    folder
}

/// Onto a server of another kind only what is shown of a contact goes: one whose card has more (a
/// photo) isn't moved there, as its card would be deleted.
#[test]
fn a_contact_with_a_photo_is_not_moved_to_another_kind_of_server() {
    let mut d = desk("move-graph");
    let to = graph_folder(&mut d);
    let (id, before) = (d.ada(), d.s.mailbox.clone());
    let said = d.s.run("people.moveToFolder", &json!({"ids": [id], "folder": to})).unwrap_err().to_string();
    assert!(said.contains("photo") && d.s.mailbox == before, "{said}");
    d.server.put(&format!("{BOOK}ada.vcf"), &card("uid-ada", "Ada").replace(ODD, ""));
    d.read();
    let id = d.move_to(id, to);
    assert_eq!(d.s.mailbox.contact(id).unwrap().folder, to);
}

/// The card a contact was to be moved with went meanwhile, and no copy of it is left: it isn't made
/// from what is shown, but kept on this computer, and that is said.
#[test]
fn a_move_whose_card_went_and_is_not_kept_stays_on_this_computer() {
    let mut d = desk("move-gone");
    let to = two_books(&mut d, &[]);
    let id = d.ada();
    let id = d.move_to(id, to);
    d.s.dav_contacts.old.fill();
    d.server.cards.clear();
    d.take_in(DavDownload {
        collections: vec![DavRead {
            href: BOOK.into(),
            state: DavReadState::Read,
            changes: vec![d.server.now(&format!("{BOOK}ada.vcf"))],
            ..Default::default()
        }],
        ..Default::default()
    });
    assert!(d.ask().writes.is_empty() && d.s.mailbox.contact_changes.is_empty());
    assert_eq!((d.s.mailbox.contact(id).unwrap().folder, d.said.len()), (0, 1), "{:?}", d.said);
}

/// A move that is refused puts the contact back where it was, or, where its card has gone from
/// there meanwhile, on this computer: never in neither.
#[test]
fn a_refused_move_whose_card_went_meanwhile_stays_on_this_computer() {
    for (gone, read_first) in [(false, false), (true, false), (true, true)] {
        let mut d = desk("move-refused");
        let to = two_books(&mut d, &[]);
        let (id, book) = (d.ada(), d.book_at(BOOK));
        d.move_to(id, to);
        let w = d.ask().writes[0].clone();
        if gone {
            d.server.cards.clear();
        }
        let no = DavWritten { contact: w.contact, kind: w.kind, href: w.href, result: DavWriteResult::Refused, card: None, status: 403 };
        d.take_in(DavDownload { written: vec![no], ..Default::default() });
        if read_first {
            d.read();
        }
        for _ in 0..3 {
            d.send(Wire::Fine);
        }
        assert!(d.s.mailbox.contact_changes.is_empty());
        let want = if gone { (0, 2) } else { (book, 1) };
        assert_eq!((d.here().folder, d.said.len()), want, "{gone}, {read_first}: {:?}", d.said);
        assert!(!gone || d.said[1].contains("gone from there"), "{:?}", d.said);
    }
}

/// Somebody gives the card a photo after it was taken and before it is read back: a deletion made
/// here meanwhile, or a move undone, doesn't take that with it. Without that the card goes, also
/// where the server wrote it its own way.
#[test]
fn a_photo_added_before_the_card_is_read_back_is_not_deleted() {
    for moved in [false, true] {
        for photo in [false, true] {
            let mut d = desk("photo-between");
            d.server.rewrites = Some(|raw| Some(raw.replace("END:VCARD", "REV:20261201T000000Z\r\nEND:VCARD")));
            if moved {
                let (id, book) = (d.make_in(0), d.book());
                d.move_to(id, book);
            } else {
                d.set("title", "Analyst");
            }
            let w = d.ask().writes[0].clone();
            let mut written = d.server.write(&w, Wire::Fine);
            if photo {
                let raw = d.server.cards[&w.href].1.replace("END:VCARD", "PHOTO;ENCODING=b;TYPE=PNG:CQgH\r\nEND:VCARD");
                d.server.put(&w.href, &raw);
                written.card = Some(d.server.now(&w.href));
            }
            if moved {
                d.undo()
            } else {
                d.delete()
            }
            d.take_in(DavDownload { written: vec![written], ..Default::default() });
            d.settle();
            assert_eq!((d.server.cards.contains_key(&w.href), d.said.len()), (photo, usize::from(photo)), "{moved}: {:?}", d.said);
        }
    }
}

/// The same of what is said of an entry that is shown: which address is the preferred one, or where
/// another program has it from.
#[test]
fn a_detail_added_before_the_card_is_read_back_is_not_deleted() {
    for detail in [";PREF=1", ";X-SOURCE=b", ",OTHER", ""] {
        let mut d = desk("detail-between");
        d.set("title", "Analyst");
        let w = d.ask().writes[0].clone();
        let mut written = d.server.write(&w, Wire::Fine);
        d.server.edit("EMAIL;TYPE=HOME", &format!("EMAIL;TYPE=HOME{detail}"));
        written.card = Some(d.server.now(&w.href));
        d.delete();
        d.take_in(DavDownload { written: vec![written], ..Default::default() });
        d.settle();
        let kept = usize::from(!detail.is_empty());
        assert_eq!((d.server.cards.len(), d.said.len()), (kept, kept), "{detail}: {:?}", d.said);
    }
}

/// An edit whose answer was lost, taken back or not, then a move that is refused: where the card
/// has gone meanwhile the contact stays on this computer, as it is nowhere else.
#[test]
fn a_refused_move_after_a_lost_answer_stays_on_this_computer_too() {
    for (undone, gone, read_first) in
        [(false, false, false), (false, true, false), (true, false, false), (true, true, false), (false, true, true), (true, true, true)]
    {
        let mut d = desk("move-refused-lost");
        let to = two_books(&mut d, &[]);
        d.set("title", "Analyst");
        d.send(Wire::LostWrite);
        if undone {
            d.set("title", "Engineer");
        }
        let (id, book) = (d.ada(), d.book_at(BOOK));
        d.move_to(id, to);
        let ask = d.ask();
        let w = ask.writes.iter().find(|w| w.kind == DavWriteKind::Create).unwrap().clone();
        if gone {
            d.server.cards.clear();
        }
        let no = DavWritten { contact: w.contact, kind: w.kind, href: w.href, result: DavWriteResult::Refused, card: None, status: 403 };
        d.take_in(DavDownload { written: vec![no], ..Default::default() });
        if read_first {
            d.read();
        }
        for _ in 0..4 {
            d.send(Wire::Fine);
        }
        let which = format!("{undone}, {gone}, {read_first}: {:?}", d.said);
        assert!(d.s.mailbox.contact_changes.is_empty(), "{which}");
        assert_eq!((d.here().folder, d.server.cards.is_empty()), (if gone { 0 } else { book }, gone), "{which}");
        assert_eq!(d.here().title, if undone { "Engineer" } else { "Analyst" }, "{which}");
    }
}

/// The card of a moved contact went, and the program was started again before the move was sent: it
/// isn't made from what is shown then either.
#[test]
fn a_move_whose_card_went_stays_on_this_computer_after_a_restart_too() {
    let mut d = desk("move-gone-restart");
    let to = two_books(&mut d, &[]);
    let id = d.ada();
    let id = d.move_to(id, to);
    d.server.cards.clear();
    d.take_in(DavDownload {
        collections: vec![DavRead {
            href: BOOK.into(),
            state: DavReadState::Read,
            changes: vec![d.server.now(&format!("{BOOK}ada.vcf"))],
            ..Default::default()
        }],
        ..Default::default()
    });
    // (As a file that is opened again: with nothing the session held.)
    d.s.mailbox = serde_json::from_value(serde_json::to_value(&d.s.mailbox).unwrap()).unwrap();
    d.s.mailbox.repair();
    d.s.dav_contacts.old = Default::default();
    assert_eq!(d.s.mailbox.contact(id).unwrap().moved_from, 0);
    assert!(d.ask().writes.is_empty() && d.s.mailbox.contact_changes.is_empty());
    assert_eq!((d.s.mailbox.contact(id).unwrap().folder, d.said.len()), (0, 1), "{:?}", d.said);
}
