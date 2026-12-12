// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Contacts both ways (#209 D8, D9) with the real parts together: the engine's jobs, the runner
//! and the strict stand-in server, over a connection that loses answers.

use std::cell::Cell;
use std::path::PathBuf;

use mailcraft_dav::http::{HttpExchange, HttpRequest, HttpResponse, TransportError};
use mailcraft_dav::standin::StandIn;
use mailcraft_engine::Session;
use mailcraft_model::{DavAsk, Id};
use mailcraft_net::dav::{Limits, run};
use serde_json::{Value, json};

const ORIGIN: &str = "https://dav.example.org";
const USER: &str = "owner@example.org";
const PASSWORD: &str = "test-only-not-a-secret";
const ODD: &str = "X-PHONETIC-FIRST-NAME:AY-da\r\nPHOTO;ENCODING=b;TYPE=JPEG:AAECAwQFBgcICQ==\r\n";

struct Desk {
    s: Session,
    id: Id,
    server: StandIn,
    /// The next write's answer is lost.
    lose: Cell<bool>,
    dir: PathBuf,
}

impl HttpExchange for Desk {
    fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        let answer = self.server.exchange(request);
        let write = matches!(request.method().as_str(), "PUT" | "DELETE") && answer.as_ref().is_ok_and(|r| r.status() != 401);
        if write && self.lose.replace(false) { Err(TransportError::Lost) } else { answer }
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn desk(name: &str) -> Desk {
    let dir = std::env::temp_dir().join(format!("mailcraft-dav-contacts-e2e-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let server = StandIn::new(ORIGIN, USER, PASSWORD).unwrap();
    server.add_address_book("people", "People", false);
    server.add_address_book("shared", "Shared", true);
    let ada = format!("BEGIN:VCARD\r\nVERSION:3.0\r\nUID:uid-ada\r\nFN:Ada Example\r\nN:Example;Ada;;;\r\nTITLE:Engineer\r\n{ODD}END:VCARD\r\n");
    server.put_directly("people", "ada.vcf", &ada).unwrap();
    server.put_directly("shared", "bea.vcf", &ada.replace("uid-ada", "uid-bea").replace("Ada", "Bea")).unwrap();
    let mut s = Session::empty();
    s.switch_dav(Some("1"));
    s.clock.offset = Some(0);
    s.path = Some(dir.join("box.mailcraft"));
    let account = json!({"email": USER, "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}});
    let id = s.run("account.add", &account).unwrap()["id"].as_u64().unwrap();
    s.run("account.davSet", &json!({"id": id, "contactHomes": [format!("{ORIGIN}/dav/card/owner/")]})).unwrap();
    let mut d = Desk { s, id, server, lose: Cell::new(false), dir };
    d.sync();
    d
}

impl Desk {
    /// Jobs until there is nothing more to send, and a read.
    fn sync(&mut self) {
        for _ in 0..8 {
            self.s.clock.now = Some(self.s.now() + 3_600);
            let Ok(answer) = self.s.run("sync.davRequest", &json!({"contacts": true, "account": self.id})) else { break };
            let ask: DavAsk = serde_json::from_value(answer["ask"].clone()).unwrap();
            let sends = !ask.writes.is_empty();
            let download = run(&ask, &|_| Some(PASSWORD.to_string()), self, self.s.now(), &Limits::default());
            self.s.run("sync.applyDav", &json!({"result": download})).unwrap();
            assert!(self.server.violations().is_empty(), "{:?}", self.server.violations());
            if !sends {
                break;
            }
        }
        assert!(self.s.mailbox.contact_changes.is_empty(), "{:?}", self.s.mailbox.contact_changes);
    }

    fn named(&self, name: &str) -> Id {
        self.s.mailbox.contacts.values().find(|c| c.name() == name).map(|c| c.id).unwrap()
    }

    fn run(&mut self, command: &str, params: Value) -> Value {
        self.s.run(command, &params).unwrap()
    }
}

#[test]
fn contacts_go_both_ways_and_a_lost_answer_changes_nothing() {
    for lose in [false, true] {
        let mut d = desk(if lose { "lost" } else { "fine" });
        assert_eq!(d.s.mailbox.contacts.len(), 2);
        let (ada, bea) = (d.named("Ada Example"), d.named("Bea Example"));
        assert!(d.s.run("people.edit", &json!({"id": bea, "title": "X"})).is_err(), "that address book can only be read");
        // Changed.
        let before = d.server.body_of("people", "ada.vcf").unwrap();
        d.run("people.edit", json!({"id": ada, "title": "Analyst"}));
        d.lose.set(lose);
        d.sync();
        assert_eq!(d.server.body_of("people", "ada.vcf").unwrap(), before.replace("TITLE:Engineer", "TITLE:Analyst"));
        // Made.
        let folder = d.s.mailbox.contact(ada).unwrap().folder;
        let cleo = d.run("people.new", json!({"displayName": "Cleo Example", "folder": folder}))["id"].as_u64().unwrap();
        d.lose.set(lose);
        d.sync();
        assert_eq!((d.server.count("people"), d.s.mailbox.contacts.len()), (2, 3));
        let name = d.s.mailbox.contact(cleo).unwrap().origin.id.rsplit('/').next().unwrap().to_string();
        assert!(d.server.body_of("people", &name).unwrap().contains("FN:Cleo Example"));
        // Deleted, and the deletion undone.
        d.run("people.delete", json!({"id": ada}));
        d.lose.set(lose);
        d.sync();
        assert_eq!((d.server.count("people"), d.s.mailbox.contacts.len()), (1, 2));
        d.run("edit.undo", json!({}));
        d.lose.set(lose);
        d.sync();
        assert_eq!((d.server.count("people"), d.s.mailbox.contacts.len()), (2, 3));
        let name = d.s.mailbox.contact(ada).unwrap().origin.id.rsplit('/').next().unwrap().to_string();
        let back = d.server.body_of("people", &name).unwrap();
        assert!(back.contains(ODD) && back.contains("UID:uid-ada\r\n") && back.contains("TITLE:Analyst"), "{back}");
        // Changed there.
        d.server.put_directly("people", &name, &back.replace("TITLE:Analyst", "TITLE:Judge")).unwrap();
        d.sync();
        assert_eq!(d.s.mailbox.contact(ada).unwrap().title, "Judge");
    }
}
