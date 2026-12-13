// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The host's half of answering a meeting, against the stand-in that schedules.

use std::cell::Cell;

use mailcraft_dav::http::{HttpExchange, HttpRequest, HttpResponse, Method, TransportError};
use mailcraft_dav::standin::StandIn;
use mailcraft_model::{DavAsk, DavDownload, DavProblem, DavPutOver, DavUpdate};

use crate::dav::{Limits, run};

const ORIGIN: &str = "https://dav.example.org";
const USER: &str = "owner@example.org";
const PASSWORD: &str = "test-only-not-a-secret";

fn meeting(answer: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:m1\r\nDTSTART:20261220T100000Z\r\nSUMMARY:Plan\r\nORGANIZER:mailto:bo@example.org\r\nATTENDEE;PARTSTAT={answer}:mailto:{USER}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

fn server(scheduling: bool) -> StandIn {
    let s = StandIn::new(ORIGIN, USER, PASSWORD).unwrap();
    s.add_calendar("work", "Work", false);
    s.add_calendar("shared", "Shared", true);
    s.set_scheduling(scheduling);
    s.put_directly("work", "m.ics", &meeting("NEEDS-ACTION")).unwrap();
    s
}

fn ask(list: bool) -> DavAsk {
    DavAsk {
        account: 7,
        email: USER.into(),
        username: USER.into(),
        homes: vec![format!("{ORIGIN}/dav/cal/owner/")],
        list_homes: list,
        ..Default::default()
    }
}

fn go(x: &dyn HttpExchange, ask: &DavAsk) -> DavDownload {
    run(ask, &|_| Some(PASSWORD.to_string()), x, 1_791_993_600, &Limits::default())
}

fn answer(s: &StandIn, etag: &str) -> DavAsk {
    let work = s.collection_url("work");
    let update = DavUpdate { href: format!("{work}m.ics"), collection: work, etag: etag.into(), body: meeting("ACCEPTED") };
    DavAsk { answers: vec![update], ..ask(false) }
}

fn schedules(out: &DavDownload, name: &str) -> Option<bool> {
    out.listing.as_ref().unwrap().calendars.iter().find(|c| c.name == name).unwrap().schedules
}

#[test]
fn a_calendars_server_is_asked_whether_it_sends_answers_and_is_never_taken_to() {
    for said in [true, false] {
        let s = server(said);
        let out = go(&s, &ask(true));
        assert_eq!(schedules(&out, "Work"), Some(said));
        assert_eq!(schedules(&out, "Shared"), None, "one that can't be written to isn't asked");
        let asked: Vec<String> = s.seen().into_iter().filter(|r| r.method == "OPTIONS").map(|r| r.path).collect();
        assert_eq!(asked, vec!["/dav/cal/owner/work/".to_string()]);
        assert!(s.violations().is_empty());
    }
    // Without a new listing nothing is asked again.
    let s = server(true);
    go(&s, &ask(false));
    assert!(s.seen().iter().all(|r| r.method != "OPTIONS"));
}

/// A first read that takes several runs: the question is asked in the first all the same, since the
/// calendars are listed again only after an hour.
#[test]
fn the_question_is_asked_in_a_run_that_stops_at_its_limits() {
    let s = server(true);
    for n in 0..10 {
        s.put_directly("work", &format!("{n}.ics"), &meeting("NEEDS-ACTION").replace("UID:m1", &format!("UID:n{n}"))).unwrap();
    }
    let out = run(&ask(true), &|_| Some(PASSWORD.to_string()), &s, 1_791_993_600, &Limits { changes: 4, ..Limits::default() });
    assert_eq!((out.problem, schedules(&out, "Work")), (DavProblem::Limits, Some(true)));
}

/// Two servers behind one account: the first with another password by now, or asking to be left
/// alone (`busy`), or unreachable; the second goes dead when its calendars are read (`dead`).
struct Two<'a> {
    first: &'a StandIn,
    second: &'a StandIn,
    busy: bool,
    dead: bool,
}

impl HttpExchange for Two<'_> {
    fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        if request.url().starts_with(ORIGIN) {
            let answer = self.first.exchange(request)?;
            return Ok(if self.busy { HttpResponse::new(503, Vec::new()).with_field("retry-after", "600") } else { answer });
        }
        if self.dead {
            return Err(TransportError::Unreachable);
        }
        self.second.exchange(request)
    }
}

/// What stopped an answer on one server is what the run ends with, however the read of the other
/// ended: at the run's limits, or with a trouble of its own that says less.
#[test]
fn what_stopped_an_answer_is_said_over_the_limits_of_the_run() {
    const OTHER: &str = "https://cal.example.net";
    for (busy, dead) in [(false, false), (true, false), (false, true)] {
        let first = StandIn::new(ORIGIN, USER, if busy { PASSWORD } else { "changed" }).unwrap();
        first.add_calendar("work", "Work", false);
        let second = StandIn::new(OTHER, USER, PASSWORD).unwrap();
        second.add_calendar("big", "Big", false);
        for n in 0..10 {
            second.put_directly("big", &format!("{n}.ics"), &meeting("ACCEPTED").replace("UID:m1", &format!("UID:n{n}"))).unwrap();
        }
        let mut ask = DavAsk { list_homes: true, ..answer(&first, "\"1\"") };
        ask.homes.push(format!("{OTHER}/dav/cal/owner/"));
        let x = Two { first: &first, second: &second, busy, dead };
        let out = run(&ask, &|_| Some(PASSWORD.to_string()), &x, 1_791_993_600, &Limits { changes: 4, ..Limits::default() });
        let expected = if busy { (DavProblem::Busy, 600) } else { (DavProblem::WrongPassword, 0) };
        assert_eq!((out.problem, out.wait), expected, "{busy} {dead}");
        assert_eq!(out.collections.iter().map(|c| c.changes.len()).sum::<usize>(), if dead { 0 } else { 4 }, "the other's came");
        let refused: &[&str] = if busy { &[] } else { &[ORIGIN] };
        assert_eq!(out.refused, refused, "never the one that wasn't reached");
        assert!(first.seen().iter().filter(|r| r.credential).count() <= 1, "one request with the password, not one more");
    }
}

/// A server that stumbles over one method: what it answers (`None`: the connection breaks), after
/// handling the request or instead of it.
struct Stumbles<'a> {
    inner: &'a StandIn,
    over: Method,
    with: Option<u16>,
    handled: bool,
    count: Cell<usize>,
}

impl HttpExchange for Stumbles<'_> {
    fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        // (The challenge is answered first, as by the server it stands before.)
        if request.method() != self.over || request.field("authorization").is_none() {
            return self.inner.exchange(request);
        }
        self.count.set(self.count.get() + 1);
        if self.handled {
            self.inner.exchange(request)?;
        }
        self.with.map(|code| HttpResponse::new(code, Vec::new())).ok_or(TransportError::Failed)
    }
}

#[test]
fn a_server_that_stumbles_over_the_question_is_read_all_the_same_and_nothing_is_assumed() {
    for with in [None, Some(405), Some(503), Some(302)] {
        let s = server(true);
        let x = Stumbles { inner: &s, over: Method::Options, with, handled: false, count: Cell::new(0) };
        let out = go(&x, &ask(true));
        assert_eq!((out.problem, out.wait), (DavProblem::None, 0), "{with:?}");
        assert!(out.collections.iter().any(|c| !c.changes.is_empty() && c.complete), "{with:?}: read before it was asked");
        assert_eq!(schedules(&out, "Work"), None, "{with:?}");
    }
}

#[test]
fn an_answer_is_put_once_over_the_version_it_was_made_on() {
    let s = server(true);
    let out = go(&s, &answer(&s, &s.etag_of("work", "m.ics").unwrap()));
    assert_eq!(out.answered.iter().map(|a| a.outcome).collect::<Vec<_>>(), vec![DavPutOver::Done]);
    assert_eq!(s.body_of("work", "m.ics"), Some(meeting("ACCEPTED")));
    assert_eq!(s.replies().len(), 1, "the server tells the organizer");
    // Another version there: nothing is overwritten, nobody told.
    let s = server(true);
    let out = go(&s, &answer(&s, "\"stale\""));
    assert_eq!(out.answered.iter().map(|a| a.outcome).collect::<Vec<_>>(), vec![DavPutOver::Conflict]);
    assert_eq!((s.body_of("work", "m.ics"), s.replies().len()), (Some(meeting("NEEDS-ACTION")), 0));
}

#[test]
fn an_answer_whose_word_was_lost_is_not_sent_again() {
    for with in [None, Some(500), Some(503), Some(202), Some(302)] {
        let s = server(true);
        let etag = s.etag_of("work", "m.ics").unwrap();
        let x = Stumbles { inner: &s, over: Method::Put, with, handled: true, count: Cell::new(0) };
        let out = go(&x, &answer(&s, &etag));
        // (Not known: never said to be done, nor to be refused.)
        assert_eq!(out.answered.iter().map(|a| a.outcome).collect::<Vec<_>>(), vec![DavPutOver::NotNow], "{with:?}");
        assert_eq!((x.count.get(), s.replies().len()), (1, 1), "{with:?}");
    }
}

#[test]
fn an_answer_off_the_homes_or_with_an_etag_no_server_wrote_goes_nowhere() {
    let s = server(true);
    let mut off = answer(&s, "\"1\"");
    off.answers[0].collection = "https://elsewhere.example.net/cal/".into();
    off.answers[0].href = "https://elsewhere.example.net/cal/m.ics".into();
    for ask in [off, answer(&s, "\"1\"\r\nX-Injected: 1"), answer(&s, "*")] {
        let out = go(&s, &ask);
        assert_eq!(out.answered.iter().map(|a| a.outcome).collect::<Vec<_>>(), vec![DavPutOver::NotNow]);
    }
    assert!(s.seen().iter().all(|r| r.method != "PUT"));
}
