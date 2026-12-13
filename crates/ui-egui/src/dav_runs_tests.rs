// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What one run brings from a calendar server is bounded, so that taking it in doesn't hold the
//! window (#209): the rest comes in the runs that follow, soon, and nothing looks gone meanwhile.
//! The window, the engine and the real reader (`mailcraft_net::dav::run`) against the strict
//! stand-in of `mailcraft-dav`.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use mailcraft_dav::http::{HttpExchange, HttpRequest, HttpResponse, TransportError};
use mailcraft_dav::standin::{Quirks, StandIn};
use mailcraft_engine::Session;
use mailcraft_model::dav_down::{MAX_RUN_CHANGES, MAX_RUN_RAW};
use mailcraft_model::{DavDownload, DavProblem, Id};
use mailcraft_net::dav::Limits;
use serde_json::json;

use crate::{DavDone, DavJob, MailApp, Services, now_ms};

const NOW: i64 = 1_791_993_600;
const ORIGIN: &str = "https://dav.example.org";
const USER: &str = "owner@example.org";

fn event(uid: &str, more: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART:20261201T100000Z\r\nDTEND:20261201T110000Z\r\nSUMMARY:{uid}\r\n{more}END:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

fn put(server: &StandIn, calendar: &str, names: impl IntoIterator<Item = usize>, more: &str) {
    for n in names {
        server.put_directly(calendar, &format!("{n}.ics"), &event(&format!("{calendar}-{n}"), more)).unwrap();
    }
}

/// The stand-in on a line that goes dead after `left` more requests.
struct Line {
    server: Arc<StandIn>,
    left: Arc<AtomicUsize>,
}

impl HttpExchange for Line {
    fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        if self.left.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)).is_err() {
            return Err(TransportError::Unreachable);
        }
        self.server.exchange(request)
    }
}

struct World {
    app: MailApp,
    account: Id,
    server: Arc<StandIn>,
    left: Arc<AtomicUsize>,
    /// What each run brought.
    runs: Arc<Mutex<Vec<DavDownload>>>,
}

fn world(calendars: &[&str], limits: Limits) -> World {
    let server = StandIn::new(ORIGIN, USER, "pw").unwrap();
    for name in calendars {
        server.add_calendar(name, name, false);
    }
    let (server, left, runs) = (Arc::new(server), Arc::new(AtomicUsize::new(usize::MAX)), Arc::new(Mutex::new(Vec::new())));
    let mut app = MailApp::new(Session::at(mailcraft_model::Mailbox::with_local_account("", ""), NOW, 0), Services::default());
    app.autosave = false;
    app.session.dav_enabled = true;
    let account = app.execute("account.add", json!({"email": USER, "incoming": {"host": "imap.example.org"}})).unwrap()["id"].as_u64().unwrap();
    app.execute("account.davSet", json!({"id": account, "calendarHomes": [format!("{ORIGIN}/dav/cal/owner/")]})).unwrap();
    app.passwords.insert(account, "pw".into());
    let (line, seen) = (Line { server: server.clone(), left: left.clone() }, runs.clone());
    app.services.dav = Some(Box::new(move |job: DavJob| {
        let download = mailcraft_net::dav::run(&job.ask, &|origin| job.passwords.get(origin).cloned(), &line, NOW, &limits);
        seen.lock().unwrap().push(download.clone());
        let (send, receive) = std::sync::mpsc::channel();
        send.send(DavDone { download }).unwrap();
        receive
    }));
    World { app, account, server, left, runs }
}

impl World {
    /// One run: asked for and taken in. What it brought, and how long until the next (milliseconds).
    fn run(&mut self) -> (DavDownload, f64) {
        self.app.dav.next = 0.0;
        self.app.dav.trouble.clear();
        let runs = self.runs.lock().unwrap().len();
        self.app.dav_tick();
        self.app.dav_tick();
        let seen = self.runs.lock().unwrap();
        assert_eq!(seen.len(), runs + 1, "one job");
        (seen[runs].clone(), self.app.dav.next - now_ms())
    }

    /// The events of `calendar` that are here, by name.
    fn here(&self, calendar: &str) -> BTreeSet<String> {
        let events = self.app.session.mailbox.events.values();
        events.filter(|e| e.origin.account == self.account && e.title.starts_with(&format!("{calendar}-"))).map(|e| e.title.clone()).collect()
    }

    /// Runs until one is done, `most` at most: how many it took. Nothing that came goes meanwhile,
    /// and each that isn't the last is followed soon.
    fn finish(&mut self, calendars: &[&str], most: usize) -> usize {
        let mut before: Vec<BTreeSet<String>> = calendars.iter().map(|c| self.here(c)).collect();
        for n in 1..=most {
            let (brought, next) = self.run();
            let now: Vec<BTreeSet<String>> = calendars.iter().map(|c| self.here(c)).collect();
            for (was, is) in before.iter().zip(&now) {
                assert!(was.is_subset(is), "run {n}: {} went", was.difference(is).count());
            }
            before = now;
            if brought.problem == DavProblem::None {
                assert!(next > 30_000.0, "all is here: the next in its turn, {next}");
                return n;
            }
            assert_eq!(brought.problem, DavProblem::Limits, "run {n}");
            assert!(next < 10_000.0, "run {n}: there is more, and it waits {next} ms");
        }
        panic!("not done after {most} runs: {:?}", calendars.iter().map(|c| self.here(c).len()).collect::<Vec<_>>());
    }
}

fn small(changes: usize) -> Limits {
    Limits { changes, ..Limits::default() }
}

#[test]
fn a_calendar_over_what_one_run_brings_arrives_whole_over_several() {
    for no_sync_collection in [false, true] {
        let mut w = world(&["big", "mid", "tiny"], Limits::default());
        w.server.set_quirks(Quirks { no_sync_collection, ..Quirks::default() });
        let big = 2 * MAX_RUN_CHANGES + 300;
        put(&w.server, "big", 0..big, "");
        put(&w.server, "mid", 0..400, "");
        put(&w.server, "tiny", 0..3, "");
        let took = w.finish(&["big", "mid", "tiny"], 5);
        assert!(took <= 4, "{took} runs");
        assert_eq!((w.here("big").len(), w.here("mid").len(), w.here("tiny").len()), (big, 400, 3));
        for download in w.runs.lock().unwrap().iter() {
            let changes = download.collections.iter().flat_map(|c| &c.changes);
            let (count, raw) = changes.fold((0, 0), |(n, size), c| (n + 1, size + c.raw.as_ref().map_or(0, String::len)));
            assert!(count <= MAX_RUN_CHANGES && raw <= MAX_RUN_RAW, "{count} events, {raw} bytes");
        }
        // And then there is nothing to read.
        let (again, _) = w.run();
        assert!(again.problem == DavProblem::None && again.collections.iter().all(|c| c.changes.is_empty()));
    }
}

/// The bytes of a run end it too, and an event that alone is over them comes by itself.
#[test]
fn large_events_come_a_few_at_a_time_and_one_over_a_run_by_itself() {
    let mut w = world(&["work"], Limits { raw_bytes: 30_000, ..Limits::default() });
    put(&w.server, "work", 0..12, &format!("DESCRIPTION:{}\r\n", "x".repeat(10_000)));
    put(&w.server, "work", [50], &format!("DESCRIPTION:{}\r\n", "y".repeat(90_000)));
    put(&w.server, "work", 60..63, "");
    w.finish(&["work"], 8);
    assert_eq!(w.here("work").len(), 16);
}

/// One that can't be read at all (over what is ever read) is passed over, and not asked for for ever.
#[test]
fn an_event_too_large_to_read_holds_nothing_up() {
    let mut w = world(&["work"], Limits::default());
    put(&w.server, "work", [1], &format!("DESCRIPTION:{}\r\n", "x".repeat(mailcraft_model::dav_down::MAX_READ)));
    put(&w.server, "work", 2..5, "");
    w.finish(&["work"], 2);
    assert_eq!(w.here("work").len(), 3);
    let asked = w.server.seen().len();
    let (again, _) = w.run();
    assert!(again.collections.iter().all(|c| c.changes.is_empty()) && w.server.seen().len() - asked < 5);
}

/// A calendar that has a whole run's worth of changes every time doesn't keep the others waiting.
#[test]
fn a_calendar_that_uses_up_every_run_starves_no_other() {
    let names = ["a", "busy", "c", "d"];
    let mut w = world(&names, small(10));
    put(&w.server, "busy", 0..30, "");
    for name in ["a", "c", "d"] {
        put(&w.server, name, 0..4, "");
    }
    for n in 0..8 {
        w.run();
        put(&w.server, "busy", 0..30, &format!("LOCATION:{n}\r\n"));
    }
    assert_eq!(names.map(|name| w.here(name).len() >= 4), [true; 4], "{:?}", names.map(|name| w.here(name).len()));
    // Nor after that, for what is new.
    for name in ["a", "c", "d"] {
        put(&w.server, name, 4..6, "");
    }
    for n in 10..18 {
        w.run();
        put(&w.server, "busy", 0..30, &format!("LOCATION:{n}\r\n"));
    }
    assert_eq!(["a", "c", "d"].map(|name| w.here(name).len()), [6; 3]);
}

/// Deletions and changes past one run's worth: what was deleted goes, nothing else does, and the
/// read by changes gets to its end, the server's pages being larger than a run or smaller.
#[test]
fn changes_past_one_runs_worth_come_in_runs_and_only_the_deleted_go() {
    for (page_size, gone) in [(None, 7), (None, 25), (Some(4), 25), (Some(40), 10), (Some(40), 11)] {
        let mut w = world(&["work"], small(10));
        put(&w.server, "work", 0..40, "");
        w.finish(&["work"], 5);
        w.server.set_quirks(Quirks { page_size, ..Quirks::default() });
        for n in 0..gone {
            w.server.remove_directly("work", &format!("{n}.ics"));
        }
        put(&w.server, "work", 100..123, "");
        put(&w.server, "work", 30..32, "LOCATION:Elsewhere\r\n");
        let want: BTreeSet<String> = (gone..40).chain(100..123).map(|n| format!("work-{n}")).collect();
        let mut done = false;
        for _ in 0..12 {
            let (brought, _) = w.run();
            let here = w.here("work");
            assert!((gone..40).all(|n| here.contains(&format!("work-{n}"))), "nothing that is there went: {here:?}");
            assert!(brought.collections.iter().map(|c| c.changes.len()).sum::<usize>() <= 10);
            done = brought.problem == DavProblem::None;
            if done {
                break;
            }
        }
        assert!(done && w.here("work") == want, "{page_size:?} {gone}: {:?}", w.here("work"));
        assert_eq!(w.app.session.mailbox.events.values().filter(|e| e.location == "Elsewhere").count(), 2);
        let (again, _) = w.run();
        assert!(again.collections.iter().all(|c| c.changes.is_empty()), "and nothing is asked for again");
    }
}

/// A line that dies half way keeps what came, takes nothing away, and the next run goes on.
#[test]
fn a_run_that_fails_half_way_loses_nothing() {
    for calls in 1..14 {
        let mut w = world(&["a", "b"], small(250));
        put(&w.server, "a", 0..320, "");
        put(&w.server, "b", 0..5, "");
        w.left.store(calls, Ordering::SeqCst);
        let mut before = 0;
        for _ in 0..3 {
            w.run();
            let here = w.here("a").len() + w.here("b").len();
            assert!(here >= before, "{calls}: {before} and then {here}");
            before = here;
        }
        w.left.store(usize::MAX, Ordering::SeqCst);
        w.finish(&["a", "b"], 4);
        assert_eq!((w.here("a").len(), w.here("b").len()), (320, 5), "{calls}");
    }
}

/// A server with something new for a whole run every time isn't read every few seconds for ever.
#[test]
fn runs_that_never_end_fall_back_to_their_turn() {
    let mut w = world(&["busy"], small(2));
    let mut soon = 0;
    for n in 0..200 {
        put(&w.server, "busy", 0..5, &format!("LOCATION:{n}\r\n"));
        soon += usize::from(w.run().1 < 10_000.0);
    }
    assert!((50..150).contains(&soon), "{soon}");
}

/// While a first read takes run after run, an answer and an appointment made here go up in the next
/// run, once each, and the answer is seen to be there in the end.
#[test]
fn what_waits_to_go_up_goes_at_once_and_once_during_a_long_first_read() {
    let mut w = world(&["work", "big"], small(10));
    let dir = std::env::temp_dir().join(format!("mc-ui-dav-runs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    w.app.session.switch_dav(Some("1"));
    w.app.session.path = Some(dir.join("mailbox.mailcraft"));
    w.server.set_scheduling(true);
    let meeting = format!("ORGANIZER:mailto:bo@example.org\r\nATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:{USER}\r\n");
    put(&w.server, "work", [1], &meeting);
    put(&w.server, "big", 0..75, "");
    for _ in 0..8 {
        if w.here("work").len() == 1 {
            break;
        }
        assert_eq!(w.run().0.problem, DavProblem::Limits);
    }
    let of = |w: &World, title: &str| w.app.session.mailbox.events.values().find(|e| e.title == title).map(|e| (e.id, e.calendar)).unwrap();
    let (event, calendar) = of(&w, "work-1");
    w.app.execute("calendar.respond", json!({"id": event, "response": "accept", "send": true})).unwrap();
    w.app.execute("calendar.new", json!({"title": "work-new", "start": "2026-12-02T10:00", "calendar": calendar})).unwrap();
    let (brought, _) = w.run();
    assert_eq!(brought.problem, DavProblem::Limits, "there is more to read");
    assert_eq!((w.server.writes(), w.server.replies().len()), (2, 1), "both went, in the next run");
    let mut done = false;
    for _ in 0..20 {
        done = w.run().0.problem == DavProblem::None && w.app.session.mailbox.event_changes.is_empty();
        if done {
            break;
        }
    }
    assert!(done, "{:?}", w.app.session.mailbox.event_changes);
    assert_eq!((w.server.writes(), w.server.replies().len()), (2, 1), "and once each");
    assert_eq!((w.here("big").len(), w.here("work").len()), (75, 2));
    assert!(w.app.unanswered_lines(w.account).next().is_none());
    let answers = &w.app.session.mailbox.event(event).unwrap().attendees;
    assert_eq!(answers[0].response, mailcraft_model::Response::Accepted);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Many deletions and an answer in the calendar they are in: the answer goes up once, in the run
/// that brings the first of them, is seen to be there, and all that was deleted goes.
#[test]
fn an_answer_and_many_deletions_in_one_calendar_each_get_through() {
    for page_size in [None, Some(4), Some(40)] {
        let mut w = world(&["work"], small(10));
        let dir = std::env::temp_dir().join(format!("mc-ui-dav-gone-{}-{}", std::process::id(), page_size.unwrap_or(0)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        w.app.session.switch_dav(Some("1"));
        w.app.session.path = Some(dir.join("mailbox.mailcraft"));
        w.server.set_scheduling(true);
        let meeting = format!("ORGANIZER:mailto:bo@example.org\r\nATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:{USER}\r\n");
        put(&w.server, "work", 0..40, "");
        put(&w.server, "work", [50], &meeting);
        w.finish(&["work"], 8);
        w.server.set_quirks(Quirks { page_size, ..Quirks::default() });
        for n in 0..25 {
            w.server.remove_directly("work", &format!("{n}.ics"));
        }
        let event = w.app.session.mailbox.events.values().find(|e| e.title == "work-50").unwrap().id;
        w.app.execute("calendar.respond", json!({"id": event, "response": "accept", "send": true})).unwrap();
        let mut done = false;
        for _ in 0..12 {
            done = w.run().0.problem == DavProblem::None && w.app.session.mailbox.event_changes.is_empty();
            if done {
                break;
            }
        }
        let want: BTreeSet<String> = (25..40).chain([50]).map(|n| format!("work-{n}")).collect();
        assert!(done && w.here("work") == want, "{page_size:?}: {:?}", w.here("work"));
        assert_eq!((w.server.writes(), w.server.replies().len()), (1, 1), "{page_size:?}: once");
        assert!(w.app.unanswered_lines(w.account).next().is_none());
        let answers = &w.app.session.mailbox.event(event).unwrap().attendees;
        assert_eq!(answers[0].response, mailcraft_model::Response::Accepted);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Two servers behind one account: the first refuses the password, or says when to come back, as an
/// appointment goes up, while the second is in a long first read. The window says so and holds to
/// it: the refused password goes once, not with every run of the other's read, and what the other
/// brought is here.
#[test]
fn a_server_that_refuses_is_left_alone_while_another_is_in_a_long_first_read() {
    const OTHER: &str = "https://cal.example.net";
    for (busy, dead) in [(false, false), (true, false), (false, true)] {
        let mut w = world(&["work"], Limits::default());
        w.app.session.switch_dav(Some("1"));
        put(&w.server, "work", [1], "");
        // (What the first is once its password is another one.)
        let locked = Arc::new(StandIn::new(ORIGIN, USER, "changed").unwrap());
        let second = StandIn::new(OTHER, USER, "pw").unwrap();
        second.add_calendar("big", "big", false);
        put(&second, "big", 0..200, "");
        let homes = [ORIGIN, OTHER].map(|origin| format!("{origin}/dav/cal/owner/"));
        // (Where the second isn't reached, each server has a password of its own.)
        w.app.execute("account.davSet", json!({"id": w.account, "calendarHomes": homes, "separatePassword": dead})).unwrap();
        if dead {
            for origin in [ORIGIN, OTHER] {
                w.app.dav_passwords.insert((w.account, origin.into()), "pw".into());
            }
        }
        let (refuses, seen) = (Arc::new(AtomicBool::new(false)), w.runs.clone());
        let x = Two { first: w.server.clone(), locked: locked.clone(), second, busy, dead, refuses: refuses.clone() };
        w.app.services.dav = Some(Box::new(move |job: DavJob| {
            let download = mailcraft_net::dav::run(&job.ask, &|origin| job.passwords.get(origin).cloned(), &x, NOW, &small(10));
            seen.lock().unwrap().push(download.clone());
            let (send, receive) = std::sync::mpsc::channel();
            send.send(DavDone { download }).unwrap();
            receive
        }));
        for _ in 0..3 {
            assert_eq!(w.run().0.problem, DavProblem::Limits);
        }
        let calendar = w.app.session.mailbox.events.values().find(|e| e.title == "work-1").unwrap().calendar;
        let had = w.here("big").len();
        refuses.store(true, Ordering::SeqCst);
        w.app.execute("calendar.new", json!({"title": "new", "start": "2026-12-02T10:00", "calendar": calendar})).unwrap();
        let before = w.runs.lock().unwrap().len();
        for _ in 0..12 {
            w.app.dav.next = 0.0;
            w.app.dav_tick();
        }
        let problem = if busy { DavProblem::Busy } else { DavProblem::WrongPassword };
        if dead {
            let held = [ORIGIN, OTHER].map(|origin| w.app.dav_passwords.contains_key(&(w.account, origin.to_string())));
            assert_eq!(held, [false, true], "only the one that was refused is forgotten");
        }
        let after: Vec<DavProblem> = w.runs.lock().unwrap()[before..].iter().map(|d| d.problem).collect();
        assert_eq!(after, vec![problem], "one run, and then it is left alone");
        assert_eq!(locked.seen().iter().filter(|r| r.credential).count(), usize::from(!busy), "the password goes once");
        assert_eq!(w.here("big").len(), had + if dead { 0 } else { 10 }, "what the other brought is here");
        assert_eq!(w.app.session.mailbox.event_changes.len(), 1, "and what was made still waits");
        if busy {
            let until = w.app.dav.trouble.get(&w.account).map_or(0.0, |(_, until)| *until);
            assert!(until - now_ms() > 500_000.0, "as long as it said");
        }
    }
}

/// Two origins; the first refuses everything once `refuses` is set: the password (as `locked`
/// does), or for now (`busy`).
struct Two {
    first: Arc<StandIn>,
    locked: Arc<StandIn>,
    second: StandIn,
    busy: bool,
    /// The second isn't reached once the first refuses.
    dead: bool,
    refuses: Arc<AtomicBool>,
}

impl HttpExchange for Two {
    fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        match (request.url().starts_with(ORIGIN), self.refuses.load(Ordering::SeqCst)) {
            (false, true) if self.dead => Err(TransportError::Unreachable),
            (false, _) => self.second.exchange(request),
            (true, false) => self.first.exchange(request),
            (true, true) if self.busy => Ok(HttpResponse::new(503, Vec::new()).with_field("retry-after", "600")),
            (true, true) => self.locked.exchange(request),
        }
    }
}
