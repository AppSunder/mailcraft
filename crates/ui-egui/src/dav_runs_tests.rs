// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! What one run brings from a calendar server is bounded, so that taking it in doesn't hold the
//! window (#209): the rest comes in the runs that follow, soon, and nothing looks gone meanwhile.
//! The window, the engine and the real reader (`mailcraft_net::dav::run`) against the strict
//! stand-in of `mailcraft-dav`.

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicUsize, Ordering};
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
    world_with(calendars, &[], limits)
}

fn world_with(calendars: &[&str], books: &[&str], limits: Limits) -> World {
    let server = StandIn::new(ORIGIN, USER, "pw").unwrap();
    for name in calendars {
        server.add_calendar(name, name, false);
    }
    for name in books {
        server.add_address_book(name, name, false);
    }
    let (server, left, runs) = (Arc::new(server), Arc::new(AtomicUsize::new(usize::MAX)), Arc::new(Mutex::new(Vec::new())));
    let mut app = MailApp::new(Session::at(mailcraft_model::Mailbox::with_local_account("", ""), NOW, 0), Services::default());
    app.autosave = false;
    app.session.dav_enabled = true;
    let account = app.execute("account.add", json!({"email": USER, "incoming": {"host": "imap.example.org"}})).unwrap()["id"].as_u64().unwrap();
    let mut homes = json!({"id": account, "calendarHomes": [format!("{ORIGIN}/dav/cal/owner/")]});
    if !books.is_empty() {
        homes["contactHomes"] = json!([format!("{ORIGIN}/dav/card/owner/")]);
    }
    app.execute("account.davSet", homes).unwrap();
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

    /// The contacts of `book` that are here, by name.
    fn people(&self, book: &str) -> BTreeSet<String> {
        let contacts = self.app.session.mailbox.contacts.values().filter(|c| c.origin.account == self.account);
        contacts.map(|c| c.name()).filter(|name| name.starts_with(&format!("{book}-"))).collect()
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

fn put_cards(server: &StandIn, book: &str, names: impl IntoIterator<Item = usize>, more: &str) {
    for n in names {
        let card = format!(
            "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:{book}-{n}\r\nFN:{book}-{n}\r\nN:{n};{book};;;\r\nEMAIL;TYPE=HOME:{book}{n}@example.org\r\nTEL;TYPE=CELL:+44 20 7946 0000\r\n{more}END:VCARD\r\n"
        );
        server.put_directly(book, &format!("{n}.vcf"), &card).unwrap();
    }
}

/// What a run brought: changes, and bytes of them.
fn size(download: &DavDownload) -> (usize, usize) {
    let changes = download.collections.iter().flat_map(|c| &c.changes);
    changes.fold((0, 0), |(n, size), c| (n + 1, size + c.raw.as_ref().map_or(0, String::len)))
}

/// An address book comes in bounded runs as a calendar does, the two by turns and soon after each
/// other, and neither run takes anything of the other's away.
#[test]
fn a_large_address_book_arrives_whole_beside_a_large_calendar() {
    for no_sync_collection in [false, true] {
        let mut w = world_with(&["big"], &["first", "people", "tiny"], Limits::default());
        w.server.set_quirks(Quirks { no_sync_collection, ..Quirks::default() });
        let big = 2 * MAX_RUN_CHANGES + 300;
        put(&w.server, "big", 0..big, "");
        // (One that fills a run to the last change leaves the others for the next, soon too.)
        put_cards(&w.server, "first", 0..MAX_RUN_CHANGES, "");
        put_cards(&w.server, "people", 0..big, "");
        put_cards(&w.server, "tiny", 0..3, "");
        let here = |w: &World| [w.here("big"), w.people("first"), w.people("people"), w.people("tiny")];
        let mut before = here(&w);
        let (mut took, mut kinds) = (0, Vec::new());
        while before.each_ref().map(BTreeSet::len) != [big, MAX_RUN_CHANGES, big, 3] {
            took += 1;
            assert!(took <= 12, "{:?}", before.map(|b| b.len()));
            let (brought, next) = w.run();
            kinds.push(brought.contacts);
            let (count, raw) = size(&brought);
            assert!(count <= MAX_RUN_CHANGES && raw <= MAX_RUN_RAW, "{count} changes, {raw} bytes");
            let now = here(&w);
            assert!(before.iter().zip(&now).all(|(was, is)| was.is_subset(is)), "run {took}: something went");
            before = now;
            assert!(brought.problem == DavProblem::None || next < 10_000.0, "run {took}: there is more, and it waits {next} ms");
        }
        assert!(kinds.windows(2).take(4).all(|two| two[0] != two[1]), "by turns: {kinds:?}");
        // And then nothing comes again, and nothing is taken away.
        for _ in 0..4 {
            assert_eq!(size(&w.run().0), (0, 0));
        }
        assert!(w.run().1 > 30_000.0, "the next in its turn");
        assert_eq!(here(&w), before);
    }
}

/// One that fills every run starves no other address book.
#[test]
fn an_address_book_that_uses_up_every_run_starves_no_other() {
    let names = ["a", "busy", "c"];
    let mut w = world_with(&["work"], &names, small(10));
    put_cards(&w.server, "busy", 0..30, "");
    for name in ["a", "c"] {
        put_cards(&w.server, name, 0..4, "");
    }
    for round in 0..2 {
        for n in 0..14 {
            w.run();
            put_cards(&w.server, "busy", 0..30, &format!("NOTE:{round}{n}\r\n"));
        }
        assert_eq!(["a", "c"].map(|name| w.people(name).len()), [4 + 2 * round; 2], "{round}");
        for name in ["a", "c"] {
            put_cards(&w.server, name, 4..6, "");
        }
    }
}

/// A contacts server with something new for a whole run every time falls back to its turn too.
#[test]
fn contacts_runs_that_never_end_fall_back_to_their_turn() {
    let mut w = world_with(&["work"], &["busy"], small(2));
    let mut soon = 0;
    for n in 0..300 {
        put_cards(&w.server, "busy", 0..5, &format!("NOTE:{n}\r\n"));
        soon += usize::from(w.run().1 < 10_000.0);
    }
    assert!((90..250).contains(&soon), "{soon}");
}

/// An address book's changes past one run's worth, deletions first: the contacts that were deleted
/// go, no other does, and the read by changes gets to its end.
#[test]
fn an_address_books_changes_past_one_runs_worth_take_only_the_deleted() {
    for (page_size, gone) in [(None, 7), (None, 25), (Some(4), 25), (Some(40), 10), (Some(40), 11)] {
        let mut w = world_with(&[], &["people"], small(10));
        put_cards(&w.server, "people", 0..40, "");
        let until_whole = |w: &mut World, stays: std::ops::Range<usize>| {
            for _ in 0..28 {
                let (brought, next) = w.run();
                // (The calendars have their turn too. There are none.)
                if !brought.contacts {
                    continue;
                }
                assert!(size(&brought).0 <= 10);
                let here = w.people("people");
                assert!(stays.clone().all(|n| here.contains(&format!("people-{n}"))), "nothing that is there went: {here:?}");
                if brought.problem == DavProblem::None {
                    return;
                }
                assert!(brought.problem == DavProblem::Limits && next < 10_000.0);
            }
            panic!("not done: {page_size:?} {gone}");
        };
        until_whole(&mut w, 0..0);
        assert_eq!(w.people("people").len(), 40);
        w.server.set_quirks(Quirks { page_size, ..Quirks::default() });
        for n in 0..gone {
            w.server.remove_directly("people", &format!("{n}.vcf"));
        }
        put_cards(&w.server, "people", 100..123, "");
        put_cards(&w.server, "people", 30..32, "NOTE:Elsewhere\r\n");
        w.app.session.dav_contacts.ask_again(w.account);
        until_whole(&mut w, gone..40);
        let want: BTreeSet<String> = (gone..40).chain(100..123).map(|n| format!("people-{n}")).collect();
        assert_eq!(w.people("people"), want, "{page_size:?} {gone}");
        assert_eq!(w.app.session.mailbox.contacts.values().filter(|c| c.notes == "Elsewhere").count(), 2);
    }
}
