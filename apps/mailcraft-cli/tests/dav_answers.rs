// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Answering a meeting on a calendar server (#209), the whole way: the engine, the part that
//! speaks to the server, and a server in the process that tells organizers the answers itself and
//! counts them. Nothing here leaves the test.

use std::cell::RefCell;

use mailcraft_dav::http::{HttpExchange, HttpRequest, HttpResponse, Method, TransportError};
use mailcraft_dav::standin::{Reply, StandIn};
use mailcraft_engine::Session;
use mailcraft_model::{DavAsk, Id, Response};
use serde_json::{Value, json};

const ORIGIN: &str = "https://dav.example.org";
const USER: &str = "owner@example.org";
const PASSWORD: &str = "test-only-not-a-secret";

/// A meeting as iCloud writes one: people by principal, with `EMAIL`.
fn meeting(answer: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Elsewhere//EN\r\nBEGIN:VEVENT\r\nUID:m1\r\nDTSTAMP:20261101T000000Z\r\nDTSTART:20261220T100000Z\r\n\
DTEND:20261220T110000Z\r\nSUMMARY:Plan\r\nSEQUENCE:4\r\nORGANIZER;CN=Bo;EMAIL=bo@example.org:/17/principal/\r\nATTENDEE;CN=Owner;EMAIL={USER};PARTST\r\n AT={answer};RSVP=TRUE:/42/principal/\r\n\
ATTENDEE;CN=Cy;PARTSTAT=ACCEPTED:mailto:cy@example.org\r\nX-THEIRS;A=\"1;2\":kept\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

/// What happens to the next `PUT`s.
#[derive(Clone, Copy, PartialEq)]
enum Wire {
    Works,
    /// The server takes it, and the connection breaks before it says so.
    LosesTheAnswer,
    /// The connection breaks before the server has it.
    LosesTheRequest,
}

struct Rig {
    server: StandIn,
    wire: RefCell<Wire>,
    s: Session,
    account: Id,
    dir: std::path::PathBuf,
}

impl Drop for Rig {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

struct Net<'a>(&'a StandIn, Wire);

impl HttpExchange for Net<'_> {
    fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        if request.method() != Method::Put || request.field("authorization").is_none() || self.1 == Wire::Works {
            return self.0.exchange(request);
        }
        if self.1 == Wire::LosesTheAnswer {
            self.0.exchange(request)?;
        }
        Err(TransportError::Failed)
    }
}

impl Rig {
    fn new(name: &str, scheduling: bool) -> Rig {
        let server = StandIn::new(ORIGIN, USER, PASSWORD).unwrap();
        server.add_calendar("work", "Work", false);
        server.set_scheduling(scheduling);
        server.put_directly("work", "m.ics", &meeting("NEEDS-ACTION")).unwrap();
        let dir = std::env::temp_dir().join(format!("mc-cli-dav-answers-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = Session::empty();
        s.switch_dav(Some("1"));
        (s.clock.offset, s.clock.now) = (Some(0), Some(1_793_534_400));
        s.path = Some(dir.join("mailbox.mailcraft"));
        let params = json!({"email": USER, "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}});
        let account = s.run("account.add", &params).unwrap()["id"].as_u64().unwrap();
        s.run("account.davSet", &json!({"id": account, "calendarHomes": [format!("{ORIGIN}/dav/cal/owner/")]})).unwrap();
        let mut rig = Rig { server, wire: RefCell::new(Wire::Works), s, account, dir };
        rig.run();
        rig
    }

    /// One run with the server, as a host does it.
    fn run(&mut self) -> Value {
        let ask: DavAsk = serde_json::from_value(self.s.run("sync.davRequest", &json!({"account": self.account})).unwrap()["ask"].clone()).unwrap();
        let net = Net(&self.server, *self.wire.borrow());
        let done = mailcraft_net::dav::run(&ask, &|_| Some(PASSWORD.to_string()), &net, 1_793_534_400, &Default::default());
        self.s.run("sync.applyDav", &json!({"result": done})).unwrap()
    }

    fn event(&self) -> &mailcraft_model::Event {
        self.s.mailbox.events.values().find(|e| e.uid == "m1").unwrap()
    }

    fn answer(&mut self, response: &str) -> Result<Value, String> {
        let id = self.event().id;
        self.s.run("calendar.respond", &json!({"id": id, "response": response, "send": true})).map_err(|e| e.to_string())
    }

    fn shown(&self) -> Response {
        self.event().attendees.iter().find(|a| a.address.email == USER).unwrap().response
    }

    /// The puts the server acted on (not those it asked the password for).
    fn puts(&self) -> usize {
        self.server.seen().iter().filter(|r| r.method == "PUT" && r.authorized).count()
    }
}

fn reply(partstat: &str) -> Reply {
    Reply { name: "m.ics".into(), partstat: partstat.into(), day: None }
}

#[test]
fn an_answer_changes_one_value_there_and_the_organizer_hears_once() {
    let mut rig = Rig::new("once", true);
    rig.answer("accept").unwrap();
    let took = rig.run();
    assert_eq!((took["sent"].clone(), took["unanswered"].clone(), took["kept"].clone()), (json!(1), json!([]), json!([])));
    assert_eq!(rig.server.body_of("work", "m.ics").unwrap(), meeting("ACCEPTED"), "every other byte is as it was");
    for _ in 0..3 {
        rig.run();
    }
    assert_eq!((rig.server.replies(), rig.puts()), (vec![reply("ACCEPTED")], 1));
    assert_eq!(rig.shown(), Response::Accepted);
    // And again, with another answer.
    rig.answer("decline").unwrap();
    rig.run();
    rig.run();
    assert_eq!(rig.server.replies(), vec![reply("ACCEPTED"), reply("DECLINED")]);
    assert_eq!(rig.shown(), Response::Declined);
    assert!(rig.s.mailbox.messages.is_empty(), "nothing is mailed from here");
    assert!(rig.server.violations().is_empty());
}

#[test]
fn a_server_that_doesnt_schedule_is_never_given_an_answer() {
    let mut rig = Rig::new("plain", false);
    assert!(rig.answer("accept").unwrap_err().contains("doesn't send your answer"));
    rig.run();
    assert_eq!(rig.puts(), 0);
}

#[test]
fn an_answer_whose_word_was_lost_isnt_sent_twice() {
    let mut rig = Rig::new("lost", true);
    rig.answer("tentative").unwrap();
    *rig.wire.borrow_mut() = Wire::LosesTheAnswer;
    rig.run();
    *rig.wire.borrow_mut() = Wire::Works;
    let mut told = Vec::new();
    for _ in 0..3 {
        told.extend(rig.run()["unanswered"].as_array().unwrap().clone());
        rig.s.clock.now = rig.s.clock.now.map(|now| now + 90_000);
    }
    assert_eq!((rig.server.replies(), rig.puts(), told), (vec![reply("TENTATIVE")], 1, vec![]));
    assert!(rig.s.mailbox.event_changes.is_empty());
    assert_eq!(rig.shown(), Response::Tentative);
}

#[test]
fn an_answer_that_never_arrived_goes_again() {
    let mut rig = Rig::new("again", true);
    rig.answer("accept").unwrap();
    *rig.wire.borrow_mut() = Wire::LosesTheRequest;
    rig.run();
    *rig.wire.borrow_mut() = Wire::Works;
    rig.run();
    assert_eq!(rig.server.replies(), vec![], "read first");
    for _ in 0..3 {
        rig.s.clock.now = rig.s.clock.now.map(|now| now + 90_000);
        rig.run();
    }
    assert_eq!((rig.server.replies(), rig.puts()), (vec![reply("ACCEPTED")], 1));
    assert_eq!(rig.shown(), Response::Accepted);
}

#[test]
fn a_meeting_changed_there_meanwhile_is_left_as_it_is_and_the_owner_told() {
    let mut rig = Rig::new("changed", true);
    rig.answer("accept").unwrap();
    let moved = meeting("NEEDS-ACTION").replace("SUMMARY:Plan", "SUMMARY:Plan B");
    rig.server.put_directly("work", "m.ics", &moved).unwrap();
    let mut told = Vec::new();
    for _ in 0..2 {
        told.extend(rig.run()["unanswered"].as_array().unwrap().clone());
    }
    assert_eq!(told, vec![json!("Plan")]);
    assert_eq!(rig.server.body_of("work", "m.ics").unwrap(), moved);
    assert_eq!((rig.server.replies(), rig.event().title.as_str(), rig.shown()), (vec![], "Plan B", Response::None));
    // Answered again, now for the meeting as it is.
    rig.answer("accept").unwrap();
    rig.run();
    assert_eq!(rig.server.replies(), vec![reply("ACCEPTED")]);
}
