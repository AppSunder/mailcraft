// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What a change of an account's calendar and contacts servers takes away, what it leaves, and
//! that no Undo reaches past it (#209).

use mailcraft_model::{DavCalendar, DavChange, DavDownload, DavListing, DavRead, DavReadState, Id};
use serde_json::{Value, json};

use crate::Session;
use crate::cmd::contacts_remote::default_contact_folder;

const CAL: &str = "https://dav.example.org/cal/ada/";
const CARD: &str = "https://dav.example.org/card/ada/";

fn account(s: &mut Session, email: &str) -> Id {
    let server = json!({"email": email, "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}});
    s.run("account.add", &server).unwrap()["id"].as_u64().unwrap()
}

/// An account with a calendar and an address book read in, beside a mailbox file.
struct Desk {
    s: Session,
    id: Id,
    dir: std::path::PathBuf,
}

impl Drop for Desk {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn desk(name: &str) -> Desk {
    let dir = std::env::temp_dir().join(format!("mailcraft-dav-change-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::empty();
    s.dav_enabled = true;
    s.clock.offset = Some(0);
    s.path = Some(dir.join("box.mailcraft"));
    let id = account(&mut s, "ada@example.org");
    Desk { s, id, dir }
}

impl Desk {
    fn set(&mut self, v: Value) {
        let mut params = json!({"id": self.id});
        params.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
        self.s.run("account.davSet", &params).unwrap();
    }

    fn read_one(&mut self, contacts: bool, home: &str) {
        let book = format!("{home}one/");
        let raw = if contacts {
            "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:a\r\nFN:Ada\r\nEND:VCARD\r\n".to_string()
        } else {
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:a\r\nDTSTART:20261102T100000Z\r\nSUMMARY:A\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
                .to_string()
        };
        let href = format!("{book}a");
        let changes = vec![DavChange { href: href.clone(), etag: "\"1\"".into(), raw: Some(raw), gone: false }];
        self.apply(contacts, &[home], &book, changes, Some(vec![href]), true, "tok");
    }

    #[allow(clippy::too_many_arguments)]
    fn apply(
        &mut self,
        contacts: bool,
        homes: &[&str],
        book: &str,
        changes: Vec<DavChange>,
        members: Option<Vec<String>>,
        complete: bool,
        token: &str,
    ) {
        let a = self.s.mailbox.account(self.id).unwrap();
        let server = a.dav.as_ref().unwrap().identity(&a.email);
        let generation = self.s.dav_generation.get(&self.id).copied().unwrap_or(0);
        let calendars = homes.iter().map(|h| DavCalendar { href: format!("{h}one/"), name: "One".into(), ..Default::default() }).collect();
        let ctag = if complete { "ctag".into() } else { String::new() };
        let read = DavRead { href: book.into(), state: DavReadState::Read, complete, sync_token: token.into(), ctag, changes, members };
        let download = DavDownload {
            account: self.id,
            email: "ada@example.org".into(),
            server,
            generation,
            contacts,
            listing: Some(DavListing { calendars, complete: true, capped: false }),
            collections: vec![read],
            ..Default::default()
        };
        self.s.run("sync.applyDav", &json!({"result": download})).unwrap();
    }

    fn both(&mut self) {
        self.set(json!({"calendarHomes": [CAL], "contactHomes": [CARD]}));
        self.read_one(false, CAL);
        self.read_one(true, CARD);
        assert_eq!(self.counts(), (1, 1));
    }

    /// The server's events and contacts here.
    fn counts(&self) -> (usize, usize) {
        let m = &self.s.mailbox;
        (m.events.values().filter(|e| e.origin.account == self.id).count(), m.contacts.values().filter(|c| c.origin.account == self.id).count())
    }

    fn token(&self, contacts: bool) -> Option<String> {
        let d = self.s.mailbox.account(self.id).unwrap().dav.as_ref().unwrap();
        d.collections.iter().find(|c| c.contacts == contacts).map(|c| c.sync_token.clone())
    }
}

#[test]
fn no_undo_or_redo_reaches_past_a_change_of_server() {
    // Set up, read, and undone: what was read would be left with no way to stop it.
    let mut d = desk("undo-set");
    d.s.run("people.new", &json!({"displayName": "Mine"})).unwrap();
    d.both();
    assert!(!d.s.can_undo());
    assert!(d.s.mailbox.account(d.id).unwrap().dav.is_some());
    assert_eq!(d.counts(), (1, 1));
    // Stopped, and undone: the contacts would come back as this computer's own, and double.
    d.s.run("people.new", &json!({"displayName": "Mine too"})).unwrap();
    d.s.run("edit.undo", &json!({})).unwrap();
    assert!(d.s.can_redo());
    d.s.run("account.davOff", &json!({"id": d.id})).unwrap();
    assert!(!d.s.can_undo() && !d.s.can_redo());
    assert_eq!(d.s.mailbox.contacts.len(), 1);
    assert!(d.s.mailbox.account(d.id).unwrap().dav.is_none());
    // Nor past one that isn't asked for by name: Microsoft keeps the contacts now.
    d.both();
    d.s.run("account.edit", &json!({"id": d.id, "auth": "oauth2", "provider": "microsoft"})).unwrap();
    assert!(!d.s.can_undo(), "{:?}", d.s.undo_label());
    // A change of the password flag alone is like any other step.
    let mut d = desk("undo-flag");
    d.both();
    d.set(json!({"separatePassword": true}));
    d.s.run("edit.undo", &json!({})).unwrap();
    assert!(!d.s.mailbox.account(d.id).unwrap().dav.as_ref().unwrap().separate_password);
    assert_eq!(d.counts(), (1, 1));
}

#[test]
fn a_change_of_one_home_leaves_what_the_others_gave() {
    let mut d = desk("homes");
    d.both();
    let ada = d.s.mailbox.contacts.values().next().unwrap().id;
    d.s.run("people.favorite", &json!({"id": ada, "value": true})).unwrap();
    let cards = |d: &Desk| crate::dav_cards::Cards::open(d.s.path.as_deref().unwrap(), d.id).has(&format!("{CARD}one/a"));
    let raw = |d: &Desk| crate::dav_raw::has(d.s.path.as_deref().unwrap(), d.id, &format!("{CAL}one/a"));
    assert!(cards(&d) && raw(&d));
    // Another calendar home: the contacts stay as they are, and the calendars go.
    let generation = d.s.dav_generation.get(&d.id).copied().unwrap_or(0);
    d.set(json!({"calendarHomes": ["https://dav.example.org/cal/eve/"]}));
    assert_eq!((d.counts(), d.token(true), d.token(false)), ((0, 1), Some("tok".into()), None));
    assert!(d.s.mailbox.contact(ada).unwrap().favorite && cards(&d) && !raw(&d));
    assert_ne!(d.s.dav_generation[&d.id], generation, "a read made before isn't taken in");
    // One more home takes nothing away, and one taken away only what was under it.
    d.set(json!({"calendarHomes": [CAL]}));
    d.read_one(false, CAL);
    d.set(json!({"calendarHomes": [CAL, "https://dav.example.org/cal/eve/"]}));
    assert_eq!((d.counts(), d.token(false)), ((1, 1), Some("tok".into())));
    d.set(json!({"calendarHomes": [CAL]}));
    assert_eq!((d.counts(), d.token(false)), ((1, 1), Some("tok".into())));
    // Another contacts home: the calendars stay.
    d.set(json!({"contactHomes": []}));
    assert_eq!((d.counts(), d.token(true), d.token(false)), ((1, 0), None, Some("tok".into())));
    assert!(!cards(&d) && raw(&d));
    // Another user is another server.
    d.set(json!({"username": "eve"}));
    assert_eq!((d.counts(), d.token(false)), ((0, 0), None));
    assert!(!raw(&d));
}

#[test]
fn an_address_book_whose_folder_went_is_read_from_the_start() {
    for forgotten in [true, false] {
        let mut d = desk("token");
        d.both();
        if forgotten {
            d.s.run("sync.forgetRemote", &json!({"account": d.id})).unwrap();
        } else {
            d.s.mailbox.contact_folders.clear();
            d.s.mailbox.contacts.clear();
        }
        assert_eq!(d.counts().1, 0);
        // Its folder is made again by a listing, and the first read stops short.
        d.apply(true, &[CARD], &format!("{CARD}one/"), vec![], None, false, "");
        assert_eq!(d.token(true).as_deref(), Some(""), "nothing says that all of it is here");
        let ask = d.s.run("sync.davRequest", &json!({"contacts": true, "account": d.id})).unwrap();
        let book = &ask["ask"]["collections"][0];
        assert_eq!((book["syncToken"].clone(), book["ctag"].clone()), (json!(""), json!("")));
    }
}

#[test]
fn a_new_contact_passes_over_an_account_that_can_only_be_read() {
    let mut d = desk("default");
    d.both();
    assert_eq!(default_contact_folder(&d.s), Ok(0), "nowhere else to go");
    let microsoft = d.s.run("account.add", &json!({"email": "ada@example.net", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    d.s.mailbox.account_mut(microsoft).unwrap().oauth = Some(mailcraft_model::OAuth::default());
    assert_eq!(crate::cmd::people::contact_accounts(&d.s.mailbox), [d.id, microsoft]);
    assert_eq!(default_contact_folder(&d.s), Err(microsoft), "its folder is still to be made");
    d.s.run("people.new", &json!({"displayName": "Cleo"})).unwrap();
    let cleo = d.s.mailbox.contacts.values().find(|c| c.name() == "Cleo").unwrap().folder;
    assert_eq!(d.s.mailbox.contact_folder(cleo).map(|f| f.account), Some(microsoft));
    // The account the list shows is the owner's choice: what can only be read isn't written to.
    d.s.view.people_account = mailcraft_model::remote::AccountChoice::Account(d.id);
    assert_eq!(default_contact_folder(&d.s), Ok(0));
}

#[test]
fn an_account_whose_contacts_microsoft_keeps_now_lets_go_of_the_cards() {
    let mut d = desk("kind");
    d.both();
    d.s.run("account.edit", &json!({"id": d.id, "auth": "oauth2", "provider": "microsoft"})).unwrap();
    assert_eq!(d.s.mailbox.contacts.len(), 1, "they stay on this computer");
    assert!(!crate::dav_cards::Cards::open(d.s.path.as_deref().unwrap(), d.id).has(&format!("{CARD}one/a")));
}

/// What is kept on this computer is the owner's: no card, deletion or listing of the server's
/// changes it or takes it away, however alike they are, nor does stopping to use the server.
#[test]
fn nothing_the_server_sends_touches_what_was_here_before() {
    let mut d = desk("before");
    let twin = json!({"displayName": "Ada", "emails": [{"label": "home", "value": "a@example.org"}], "notes": "Mine"});
    d.s.run("people.new", &twin).unwrap();
    d.s.run("people.new", &json!({"displayName": "Only here"})).unwrap();
    d.s.run("calendar.new", &json!({"title": "A", "start": "2026-11-02T10:00"})).unwrap();
    let local = |d: &Desk| {
        let m = &d.s.mailbox;
        let contacts: Vec<_> = m.contacts.values().filter(|c| c.origin.is_local()).cloned().collect();
        let events: Vec<_> = m.events.values().filter(|e| e.origin.is_local()).cloned().collect();
        (contacts, events)
    };
    let before = local(&d);
    assert_eq!((before.0.len(), before.1.len()), (2, 1));
    d.both();
    assert_eq!(local(&d), before, "a card and an event like them");
    let book = format!("{CARD}one/");
    let gone = vec![DavChange { href: format!("{book}a"), gone: true, ..Default::default() }];
    d.apply(true, &[CARD], &book, gone, None, true, "t2");
    assert_eq!((local(&d) == before, d.counts().1), (true, 0));
    d.read_one(true, CARD);
    d.apply(true, &[CARD], &book, vec![], Some(vec![]), true, "t3");
    assert_eq!((local(&d) == before, d.counts().1), (true, 0));
    d.read_one(true, CARD);
    // A home that went, the address book gone from the server, and the server given up.
    d.set(json!({"contactHomes": []}));
    assert_eq!(local(&d), before);
    d.set(json!({"contactHomes": [CARD]}));
    d.read_one(true, CARD);
    d.apply(true, &[], &book, vec![], None, true, "");
    assert_eq!((local(&d) == before, d.counts().1), (true, 0));
    d.read_one(true, CARD);
    d.s.run("account.davOff", &json!({"id": d.id})).unwrap();
    assert_eq!((local(&d), d.counts()), (before, (0, 0)));
}

/// Undo and Redo put the account's settings back as a step had them, without the address books
/// read since: what ends their use takes them all the same, and nothing of the server's is left.
#[test]
fn what_undo_or_redo_did_before_leaves_nothing_of_the_server_behind() {
    let ends = [
        ("account.davOff", json!({}), 0),
        ("account.davSet", json!({"contactHomes": [], "calendarHomes": [CAL]}), 0),
        ("account.davSet", json!({"username": "grace"}), 0),
        // (Its own server keeps the contacts now: what was read stays, as the owner's own.)
        ("account.edit", json!({"auth": "oauth2", "provider": "microsoft"}), 1),
    ];
    let mut wrong = Vec::new();
    for redo in [false, true] {
        for (command, params, stay) in ends.clone() {
            let mut d = desk("undone");
            d.set(json!({"contactHomes": [CARD]}));
            d.s.run("people.new", &json!({"displayName": "Only here"})).unwrap();
            if redo {
                d.s.run("edit.undo", &json!({})).unwrap();
            }
            d.read_one(true, CARD);
            d.s.run(if redo { "edit.redo" } else { "edit.undo" }, &json!({})).unwrap();
            assert_eq!(d.s.mailbox.contact_folders.len(), 1, "what was read stays through it");
            let mut with = params.clone();
            with["id"] = json!(d.id);
            d.s.run(command, &with).unwrap();
            let m = &d.s.mailbox;
            let theirs = m.contacts.values().filter(|c| c.name() == "Ada").count();
            let own = m.contacts.values().all(|c| c.folder == 0 && c.origin.is_local());
            let found = (m.contact_folders.len(), theirs, own, m.contacts.len() - theirs);
            if found != (0, stay, true, usize::from(redo)) {
                wrong.push(format!("{command} {params}, redo: {redo}: {found:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// A home that goes for a shorter one over it takes nothing away.
#[test]
fn a_home_over_the_one_that_was_keeps_what_is_under_it() {
    let mut d = desk("over");
    d.both();
    let (contacts, events) = (d.s.mailbox.contacts.clone(), d.s.mailbox.events.clone());
    d.set(json!({"calendarHomes": ["https://dav.example.org/cal/"], "contactHomes": ["https://dav.example.org/card/"]}));
    assert_eq!((&d.s.mailbox.contacts, &d.s.mailbox.events), (&contacts, &events));
}

/// The contacts folders another server gave are not the contacts server's to take: a JMAP
/// account's when its calendar server changes or goes, and one left from an earlier sign-in.
#[test]
fn contacts_folders_of_another_server_stay() {
    for kind in [mailcraft_model::AccountKind::Jmap, mailcraft_model::AccountKind::Exchange, mailcraft_model::AccountKind::Imap] {
        let mut d = desk("others");
        d.set(json!({"calendarHomes": [CAL], "contactHomes": [CARD]}));
        d.s.mailbox.account_mut(d.id).unwrap().kind = kind;
        let id = d.s.mailbox.alloc_id();
        let folder =
            mailcraft_model::contact_sync::ContactFolder { id, account: d.id, name: "Work".into(), remote: "B1".into(), ..Default::default() };
        d.s.mailbox.contact_folders.push(folder);
        if kind == mailcraft_model::AccountKind::Imap {
            d.read_one(true, CARD);
            assert_eq!(d.s.mailbox.contact_folders.len(), 2, "a listing of the server's says nothing of it");
            d.set(json!({"username": "eve"}));
        }
        for (command, params) in
            [("account.davSet", json!({"username": "grace"})), ("account.davSet", json!({"contactHomes": []})), ("account.davOff", json!({}))]
        {
            let mut with = params.clone();
            with["id"] = json!(d.id);
            d.s.run(command, &with).unwrap();
            assert_eq!(d.s.mailbox.contact_folders.len(), 1, "{kind:?} {command} {params}");
        }
    }
}
