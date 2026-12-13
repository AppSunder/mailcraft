// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Calendars from a calendar server (#209) beside the ones the same account, or another, has from
//! Microsoft, an Exchange server or JMAP: what those bring, ask for or take away is never about them.

use mailcraft_model::remote::{CalendarsDownload, RemoteCalendar};
use mailcraft_model::{Account, AccountKind, Calendar, Event, EwsServer, Id, JmapServer, OAuth, OAuthProvider, Rights};
use serde_json::json;

use super::dav_sync_tests::{COLLECTION, apply, change, listing, read};
use super::ews_directory::{Part, ews_directory_request};
use super::remote;
use crate::Session;

const ME: &str = "ada@example.org";
const NOW: i64 = 1_791_993_600;

/// An account of each kind that may have both: its calendar server's calendar holds a series.
fn account(kind: AccountKind) -> Account {
    Account {
        email: ME.into(),
        kind,
        oauth: (kind == AccountKind::Imap).then(|| OAuth { provider: OAuthProvider::Microsoft, ..Default::default() }),
        ews: (kind == AccountKind::Exchange)
            .then(|| EwsServer { url: "https://exchange.example.org/EWS/Exchange.asmx".into(), ..Default::default() }),
        jmap: (kind == AccountKind::Jmap).then(|| JmapServer { session: "https://jmap.example/.well-known/jmap".into(), bearer: true }),
        ..Default::default()
    }
}

fn session(kind: AccountKind) -> (Session, Id) {
    let mut s = Session::at(mailcraft_model::Mailbox::default(), NOW, 0);
    s.dav_enabled = true;
    s.mailbox.calendars = vec![Calendar { id: 900, name: "Calendar".into(), visible: true, ..Default::default() }];
    let id = s.mailbox.add_account(account(kind));
    s.run("account.davSet", &json!({"id": id, "calendarHomes": ["https://dav.example.org/cal/ada/"]})).unwrap();
    let weekly = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:weekly\r\nDTSTART:20261015T100000Z\r\nDTEND:20261015T110000Z\r\nRRULE:FREQ=WEEKLY\r\nSUMMARY:Swim\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", weekly)], true, true, "token")]);
    assert_eq!(of_dav(&s), (1, 1));
    (s, id)
}

/// How many calendars and events here are the calendar server's.
fn of_dav(s: &Session) -> (usize, usize) {
    let of = |id: &str| id.starts_with(COLLECTION);
    (s.mailbox.calendars.iter().filter(|c| of(&c.origin.id)).count(), s.mailbox.events.values().filter(|e| of(&e.origin.id)).count())
}

fn whole_list(account: Id, calendars: Vec<RemoteCalendar>) -> CalendarsDownload {
    CalendarsDownload { account, email: ME.into(), complete: true, calendars, ..Default::default() }
}

fn main_calendar() -> RemoteCalendar {
    RemoteCalendar { id: "cal-main".into(), name: "Calendar".into(), main: true, rights: Rights::Edit, ..Default::default() }
}

#[test]
fn a_complete_list_of_another_kind_leaves_the_calendar_servers_calendars() {
    for kind in [AccountKind::Imap, AccountKind::Exchange, AccountKind::Jmap] {
        let (mut s, id) = session(kind);
        remote::apply_calendars(&mut s, &whole_list(id, vec![main_calendar()])).unwrap();
        assert_eq!(of_dav(&s), (1, 1), "{kind:?}");
    }
    // A JMAP account whose server lists no calendar at all.
    let (mut s, id) = session(AccountKind::Jmap);
    remote::apply_calendars(&mut s, &whole_list(id, vec![])).unwrap();
    assert_eq!(of_dav(&s), (1, 1));
}

/// New events don't go to a calendar server's calendar, so the mailbox's own "Calendar" stays
/// beside it, under its name, empty or not.
#[test]
fn a_calendar_servers_calendar_is_not_one_that_takes_new_events() {
    let (mut s, _) = session(AccountKind::Exchange);
    let other = s.mailbox.add_account(Account { email: "bo@example.org".into(), ..account(AccountKind::Jmap) });
    let list =
        CalendarsDownload { email: "bo@example.org".into(), ..whole_list(other, vec![RemoteCalendar { rights: Rights::Read, ..main_calendar() }]) };
    remote::apply_calendars(&mut s, &list).unwrap();
    assert_eq!(s.mailbox.calendar(900).map(|c| c.name.as_str()), Some("Calendar"));
    // Nor is it the one events go to when they name none, wherever it is in the list.
    s.mailbox.calendars.retain(|c| c.id != 900);
    let first = s.mailbox.calendars.iter().position(|c| c.origin.id == COLLECTION).unwrap();
    s.mailbox.calendars.swap(0, first);
    let event = s.mailbox.add_event(Event { title: "Lunch".into(), ..Default::default() }).unwrap();
    let calendar = s.mailbox.event(event).and_then(|e| s.mailbox.calendar(e.calendar)).unwrap();
    assert!(calendar.can_edit() && calendar.origin.is_local(), "{calendar:?}");
}

/// The address of a calendar server's calendar, and of what is in it, is never given to Microsoft
/// or an Exchange server.
#[test]
fn no_other_server_is_asked_for_a_calendar_servers_calendar() {
    let (mut s, id) = session(AccountKind::Imap);
    remote::apply_calendars(&mut s, &whole_list(id, vec![main_calendar()])).unwrap();
    let asks = s.calendar_asks(id, true, None);
    assert_eq!(asks.iter().map(|a| a.calendar.as_str()).collect::<Vec<_>>(), [""], "{asks:?}");
    let (s, id) = session(AccountKind::Exchange);
    let request = ews_directory_request(&s, id, Some(NOW), Some(NOW + 30 * 86_400), Part::Whole, false).unwrap();
    assert!(request.series.is_empty(), "{:?}", request.series);
}

/// Moving what is on this computer into the account's calendar: something like it on a calendar
/// server is not a copy the account's calendar has, so nothing is deleted for being there already.
#[test]
fn something_like_it_on_a_calendar_server_does_not_take_the_place_of_what_is_moved() {
    let (mut s, id) = session(AccountKind::Imap);
    remote::apply_calendars(&mut s, &whole_list(id, vec![main_calendar()])).unwrap();
    s.mailbox.calendars.push(Calendar { id: 901, name: "Mine".into(), visible: true, ..Default::default() });
    let swim = s.mailbox.events.values().find(|e| e.title == "Swim").map(|e| (**e).clone()).unwrap();
    let mine = s.mailbox.add_event(Event { calendar: 901, origin: Default::default(), ..swim }).unwrap();
    let moved = s.run("calendar.moveToAccount", &json!({"calendar": 901})).unwrap();
    assert_eq!((moved["moved"].as_u64(), moved["already"].as_u64()), (Some(1), Some(0)), "{moved}");
    assert!(s.mailbox.event(mine).is_some());
}

/// `sync.forgetRemote` takes everything away, and the calendar server's calendars come back whole
/// with the next read: what they were read up to is forgotten with them.
#[test]
fn what_is_forgotten_is_read_from_the_start_again() {
    let (mut s, id) = session(AccountKind::Imap);
    let before = s.dav_generation.get(&id).copied();
    s.run("sync.forgetRemote", &json!({"account": id})).unwrap();
    assert_eq!(of_dav(&s), (0, 0));
    let dav = s.mailbox.account(id).and_then(|a| a.dav.clone()).unwrap();
    assert!(dav.collections.iter().all(|c| c.sync_token.is_empty() && c.ctag.is_empty()) && !dav.calendar_homes.is_empty());
    assert_ne!(s.dav_generation.get(&id).copied(), before, "a read asked for before is not taken in");
}

/// An undo after `sync.forgetRemote` brings the calendar back without its events, which are as they
/// are now: gone. Its place in the server's changes isn't brought back with it, or a server with
/// nothing new to say would never give them again.
#[test]
fn a_calendar_an_undo_brings_back_without_its_events_is_read_from_the_start() {
    let (mut s, id) = session(AccountKind::Imap);
    let token = |s: &Session| s.mailbox.account(id).and_then(|a| a.dav.as_ref()).and_then(|d| d.collections.first()).map(|c| c.sync_token.clone());
    // (Undone with everything here, the place stays as it is.)
    s.run("calendar.new", &json!({"title": "Lunch", "start": "2026-10-20T12:00", "calendar": 900})).unwrap();
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!((of_dav(&s), token(&s).as_deref()), ((1, 1), Some("token")));
    s.run("calendar.new", &json!({"title": "Lunch", "start": "2026-10-20T12:00", "calendar": 900})).unwrap();
    s.run("sync.forgetRemote", &json!({"account": id})).unwrap();
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(of_dav(&s), (1, 0), "the calendar is back, its events aren't");
    let asked = s.run("sync.davRequest", &json!({"account": id})).unwrap();
    let collection = &asked["ask"]["collections"][0];
    assert_eq!(collection["href"].as_str(), Some(COLLECTION));
    let said =
        |key: &str| collection.get(key).is_some_and(|v| v.as_str().is_none_or(|v| !v.is_empty()) && v.as_array().is_none_or(|v| !v.is_empty()));
    assert!(!said("syncToken") && !said("ctag") && !said("known"), "{collection}");
}

/// A read under way while an undo brings the calendar back without its events says only what is new
/// since the read before: it is not taken in, or the rest would never be asked for again.
#[test]
fn a_read_under_way_when_an_undo_empties_its_calendar_is_not_taken_in() {
    let (mut s, id) = session(AccountKind::Imap);
    s.run("calendar.new", &json!({"title": "Lunch", "start": "2026-10-20T12:00", "calendar": 900})).unwrap();
    s.run("sync.forgetRemote", &json!({"account": id})).unwrap();
    let once = |uid: &str| {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART:20261016T100000Z\r\nDTEND:20261016T110000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        )
    };
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &once("a"))], true, true, "token-2")]);
    let ask = s.run("sync.davRequest", &json!({"account": id})).unwrap()["ask"].clone();
    assert_eq!(ask["collections"][0]["syncToken"].as_str(), Some("token-2"));
    let under_way = json!({"result": {"account": id, "email": ME, "server": ask["server"], "generation": ask["generation"],
        "collections": [read(vec![change("b.ics", "\"1\"", &once("b"))], false, true, "token-3")]}});
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(of_dav(&s), (1, 0));
    assert!(s.run("sync.applyDav", &under_way).is_err());
    let asked = s.run("sync.davRequest", &json!({"account": id})).unwrap();
    assert!(asked["ask"]["collections"][0]["syncToken"].as_str().is_none_or(str::is_empty), "{asked}");
}

/// The same when the calendar stayed as the mailbox's own "Calendar", under its id, for want of
/// another: undone, it is the server's again, without its events.
#[test]
fn a_calendar_an_undo_gives_back_to_its_server_is_read_from_the_start() {
    let (mut s, id) = session(AccountKind::Imap);
    s.mailbox.calendars.retain(|c| c.id != 900);
    let calendar = s.mailbox.calendars[0].id;
    s.run("tasks.new", &json!({"title": "Buy paint"})).unwrap();
    s.run("sync.forgetRemote", &json!({"account": id})).unwrap();
    assert!(s.mailbox.calendar(calendar).is_some_and(|c| c.origin.id.is_empty()));
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(of_dav(&s), (1, 0));
    let dav = s.mailbox.account(id).and_then(|a| a.dav.clone()).unwrap();
    assert!(dav.collections.iter().all(|c| c.sync_token.is_empty() && c.ctag.is_empty()), "{dav:?}");
}

/// After a change of time zone an undo has the events as they were at the step, with the place in the
/// server's changes they go with: a read under way goes on from a later one, and is not taken in.
#[test]
fn a_read_under_way_when_an_undo_crosses_a_change_of_zone_is_not_taken_in() {
    let (mut s, id) = session(AccountKind::Imap);
    let zone = |name: &str| mailcraft_time::Zone::named(name);
    (s.clock.offset, s.clock.zone) = (None, zone("Europe/London"));
    s.settle_zone();
    s.run("calendar.new", &json!({"title": "Lunch", "start": "2026-10-20T12:00", "calendar": 900})).unwrap();
    s.clock.zone = zone("America/New_York");
    assert!(s.settle_zone());
    let once = |uid: &str| {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART:20261016T100000Z\r\nDTEND:20261016T110000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
        )
    };
    apply(&mut s, id, None, vec![read(vec![change("b.ics", "\"1\"", &once("b"))], false, true, "token-2")]);
    assert_eq!(of_dav(&s), (1, 2));
    let ask = s.run("sync.davRequest", &json!({"account": id})).unwrap()["ask"].clone();
    assert_eq!(ask["collections"][0]["syncToken"].as_str(), Some("token-2"));
    let under_way = json!({"result": {"account": id, "email": ME, "server": ask["server"], "generation": ask["generation"],
        "collections": [read(vec![change("c.ics", "\"1\"", &once("c"))], false, true, "token-3")]}});
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(of_dav(&s), (1, 1), "what the read before brought isn't here");
    assert!(s.run("sync.applyDav", &under_way).is_err());
    // Asked again from where the events are, the server gives both.
    let asked = s.run("sync.davRequest", &json!({"account": id})).unwrap();
    assert_eq!(asked["ask"]["collections"][0]["syncToken"].as_str(), Some("token"));
}

const SECOND: &str = "https://dav.example.org/cal/ada/trips/";

fn one(uid: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART:20261016T100000Z\r\nDTEND:20261016T110000Z\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

/// The server lists a second calendar, with one event in it.
fn second_comes(s: &mut Session, id: Id) {
    let mut both = listing();
    both.calendars.push(mailcraft_model::DavCalendar { href: SECOND.into(), name: "Trips".into(), ..Default::default() });
    let mut trips = read(vec![change("t.ics", "\"1\"", &one("trip"))], true, true, "trips-1");
    trips.href = SECOND.into();
    for c in &mut trips.changes {
        c.href = format!("{SECOND}t.ics");
    }
    trips.members = Some(vec![format!("{SECOND}t.ics")]);
    apply(s, id, Some(both), vec![trips]);
    assert_eq!(second(s), (1, 1, Some("trips-1".into())));
}

/// How many calendars and events here are the second one's, and what it was read up to.
fn second(s: &Session) -> (usize, usize, Option<String>) {
    let of = |id: &str| id.starts_with(SECOND);
    let state = s.mailbox.accounts.iter().filter_map(|a| a.dav.as_ref()).flat_map(|d| &d.collections).find(|c| c.href == SECOND);
    (
        s.mailbox.calendars.iter().filter(|c| of(&c.origin.id)).count(),
        s.mailbox.events.values().filter(|e| of(&e.origin.id)).count(),
        state.map(|c| c.sync_token.clone()),
    )
}

/// A calendar the server listed after a step isn't the step's to undo (or to redo): it stays, with
/// its events and where its changes go on from.
#[test]
fn a_calendar_that_came_after_a_step_stays_through_its_undo_and_redo() {
    let (mut s, id) = session(AccountKind::Imap);
    s.run("calendar.new", &json!({"title": "Lunch", "start": "2026-10-20T12:00", "calendar": 900})).unwrap();
    second_comes(&mut s, id);
    let trip = s.mailbox.events.values().find(|e| e.uid == "trip").map(|e| e.id).unwrap();
    assert!(!s.undo_removes(false, trip), "nor is an agent's undo said to take it away");
    let all = (1, 1, Some("trips-1".to_string()));
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!((second(&s), of_dav(&s)), (all.clone(), (1, 1)));
    s.run("edit.redo", &json!({})).unwrap();
    assert_eq!((second(&s), of_dav(&s)), (all.clone(), (1, 1)));
    assert!(s.mailbox.events.values().any(|e| e.title == "Lunch"));
    // One that came while the step was undone stays through the redo.
    let (mut s, id) = session(AccountKind::Imap);
    s.run("calendar.new", &json!({"title": "Lunch", "start": "2026-10-20T12:00", "calendar": 900})).unwrap();
    s.run("edit.undo", &json!({})).unwrap();
    second_comes(&mut s, id);
    s.run("edit.redo", &json!({})).unwrap();
    assert_eq!(second(&s), all);
}

/// What a step took away itself goes again when it is done again, and what the undo can't keep (its
/// events are by another clock) is read again from the start.
#[test]
fn a_step_that_takes_the_calendars_away_still_does_when_redone() {
    let (mut s, id) = session(AccountKind::Imap);
    s.run("calendar.new", &json!({"title": "Lunch", "start": "2026-10-20T12:00", "calendar": 900})).unwrap();
    s.run("sync.forgetRemote", &json!({"account": id})).unwrap();
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(of_dav(&s), (1, 0));
    s.run("edit.redo", &json!({})).unwrap();
    assert_eq!(of_dav(&s), (0, 0));

    let (mut s, id) = session(AccountKind::Imap);
    (s.clock.offset, s.clock.zone) = (None, mailcraft_time::Zone::named("Europe/London"));
    s.settle_zone();
    s.run("calendar.new", &json!({"title": "Lunch", "start": "2026-10-20T12:00", "calendar": 900})).unwrap();
    s.clock.zone = mailcraft_time::Zone::named("America/New_York");
    assert!(s.settle_zone());
    second_comes(&mut s, id);
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(second(&s), (1, 0, Some(String::new())), "the calendar, to be read from the start");
    assert!(s.mailbox.clone().repair().is_empty());
}

/// With no room for it in the mailbox the undo brings back, the calendar is asked for again at once.
#[test]
fn a_calendar_an_undo_has_no_room_for_is_listed_again_at_the_next_read() {
    let (mut s, id) = session(AccountKind::Imap);
    for n in s.mailbox.calendars.len()..200 {
        let calendar = Calendar { id: s.mailbox.alloc_id(), name: format!("C{n}"), visible: true, ..Default::default() };
        s.mailbox.calendars.push(calendar);
    }
    let last = s.mailbox.calendars.last().map(|c| c.id).unwrap();
    s.run("calendar.removeCalendar", &json!({"id": last})).unwrap();
    second_comes(&mut s, id);
    let lists = |s: &mut Session| s.run("sync.davRequest", &json!({"account": id})).unwrap()["ask"]["listHomes"].as_bool();
    assert_ne!(lists(&mut s), Some(true));
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!((second(&s).0, s.mailbox.calendars.len()), (0, 200));
    assert_eq!(lists(&mut s), Some(true));
}

/// A calendar made again for a collection whose state was kept (MailCraft 0.17.1's complete list
/// of another kind took the calendar and left the state) is read from the start: should that read
/// stop short, what is missing is asked for again.
#[test]
fn a_calendar_made_again_is_not_read_on_from_where_the_old_one_was() {
    let (mut s, id) = session(AccountKind::Imap);
    s.mailbox.calendars.retain(|c| c.origin.id != COLLECTION);
    s.mailbox.events.retain(|_, e| !e.origin.id.starts_with(COLLECTION));
    apply(&mut s, id, Some(listing()), vec![read(vec![change("b.ics", "\"1\"", &one("b"))], true, false, "")]);
    assert_eq!(of_dav(&s), (1, 1));
    let asked = s.run("sync.davRequest", &json!({"account": id})).unwrap();
    let collection = &asked["ask"]["collections"][0];
    for key in ["syncToken", "ctag"] {
        assert!(collection[key].as_str().is_none_or(str::is_empty), "{collection}");
    }
}

/// A calendar an undo brings back may be gone from its server by now (that is why it went here):
/// the homes are listed at the next read, not only at the next listing in its turn.
#[test]
fn a_calendar_an_undo_brings_back_is_looked_for_at_the_next_read() {
    let (mut s, id) = session(AccountKind::Imap);
    second_comes(&mut s, id);
    s.run("calendar.new", &json!({"title": "Lunch", "start": "2026-10-20T12:00", "calendar": 900})).unwrap();
    apply(&mut s, id, Some(listing()), Vec::new());
    assert_eq!(second(&s).0, 0, "the server has it no more");
    let lists = |s: &mut Session| s.run("sync.davRequest", &json!({"account": id})).unwrap()["ask"]["listHomes"].as_bool();
    assert_ne!(lists(&mut s), Some(true));
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!((second(&s).0, lists(&mut s)), (1, Some(true)));
    apply(&mut s, id, Some(listing()), Vec::new());
    assert_eq!(second(&s).0, 0);
}

const BOOKS: &str = "https://dav.example.org/card/ada/";

/// The contacts server lists `n` address books.
fn books(s: &mut Session, id: Id, n: usize) {
    let calendars = (0..n).map(|n| mailcraft_model::DavCalendar { href: format!("{BOOKS}{n}/"), ..Default::default() }).collect();
    let a = s.mailbox.account(id).unwrap();
    let download = mailcraft_model::DavDownload {
        account: id,
        email: ME.into(),
        server: a.dav.as_ref().unwrap().identity(&a.email),
        generation: s.dav_generation.get(&id).copied().unwrap_or(0),
        contacts: true,
        listing: Some(mailcraft_model::DavListing { calendars, complete: true, capped: false }),
        ..Default::default()
    };
    s.run("sync.applyDav", &json!({"result": download})).unwrap();
}

/// With as many collections as an account holds, what an undo brings back of a calendar the server
/// dropped may have no room for where it was read up to: it still goes with the next whole listing,
/// and only it does.
#[test]
fn a_calendar_an_undo_brings_back_over_the_cap_goes_with_the_next_listing() {
    let (mut s, id) = session(AccountKind::Imap);
    s.mailbox.account_mut(id).unwrap().oauth = None;
    s.run("account.davSet", &json!({"id": id, "contactHomes": [BOOKS]})).unwrap();
    second_comes(&mut s, id);
    let most = mailcraft_model::DavServer::MAX_COLLECTIONS;
    books(&mut s, id, most - 2);
    // Others of the account: its own server's, and one on the web under an address of the homes.
    let origin = |id_there: &str| mailcraft_model::Origin { account: id, id: id_there.into(), ..Default::default() };
    s.mailbox.calendars.push(Calendar { id: 901, name: "Main".into(), origin: origin("cal-main"), ..Default::default() });
    let web = format!("{SECOND}web/");
    s.mailbox.calendars.push(Calendar {
        id: 902,
        name: "Web".into(),
        origin: origin(&web),
        subscription: Some(Default::default()),
        ..Default::default()
    });
    s.run("calendar.new", &json!({"title": "Lunch", "start": "2026-10-20T12:00", "calendar": 900})).unwrap();
    apply(&mut s, id, Some(listing()), Vec::new());
    books(&mut s, id, most - 1);
    assert!(s.mailbox.calendars.iter().all(|c| c.origin.id != SECOND));
    s.run("edit.undo", &json!({})).unwrap();
    let back = s.mailbox.calendars.iter().find(|c| c.origin.id == SECOND).map(|c| c.id).unwrap();
    assert_eq!(second(&s).2, None, "there is no room for where it was read up to");
    // (One with an event of it that waits to be sent stays until that is settled.)
    let event =
        s.mailbox.add_event(Event { calendar: back, title: "Trip".into(), origin: origin(&format!("{SECOND}t.ics")), ..Default::default() }).unwrap();
    s.mailbox.event_changes.push(mailcraft_model::remote::EventChange { account: id, event, ..Default::default() });
    apply(&mut s, id, Some(listing()), Vec::new());
    assert!(s.mailbox.calendar(back).is_some() && s.mailbox.event(event).is_some());
    s.mailbox.event_changes.clear();
    apply(&mut s, id, Some(listing()), Vec::new());
    assert!(s.mailbox.calendar(back).is_none() && s.mailbox.event(event).is_none());
    assert!([900, 901, 902].iter().all(|id| s.mailbox.calendar(*id).is_some()), "nothing else goes");
    assert_eq!(of_dav(&s).0, 1);
}

/// A calendar that came since a step stays through its undo also when the step had as many collections
/// as an account holds: a book gone since, or a calendar the server no longer lists, makes room for it.
#[test]
fn a_calendar_that_came_since_stays_through_an_undo_to_a_full_list() {
    for work_goes in [false, true] {
        let (mut s, id) = session(AccountKind::Imap);
        s.mailbox.account_mut(id).unwrap().oauth = None;
        s.run("account.davSet", &json!({"id": id, "contactHomes": [BOOKS]})).unwrap();
        let most = mailcraft_model::DavServer::MAX_COLLECTIONS;
        books(&mut s, id, most - 1);
        let listed = |s: &Session| s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections.len();
        assert_eq!(listed(&s), most);
        s.run("calendar.new", &json!({"title": "Lunch", "start": "2026-10-20T12:00", "calendar": 900})).unwrap();
        books(&mut s, id, most - 2);
        second_comes(&mut s, id);
        if work_goes {
            let mut trips = listing();
            trips.calendars[0].href = SECOND.into();
            apply(&mut s, id, Some(trips), Vec::new());
            books(&mut s, id, most - 1);
        }
        let before = second(&s);
        s.run("edit.undo", &json!({})).unwrap();
        assert_eq!((second(&s), listed(&s)), (before, most), "{work_goes}");
    }
}

/// The account signs in to its own mail servers with a password.
fn on_imap(s: &mut Session, id: Id) {
    let server = |host: &str| Some(mailcraft_model::Server { host: host.into(), port: 993, ..Default::default() });
    let a = s.mailbox.account_mut(id).unwrap();
    (a.oauth, a.incoming, a.outgoing) = (None, server("imap.example.org"), server("smtp.example.org"));
}

/// The calendar an undo brought back over the cap, without its place in the settings, is still the
/// calendar server's when Microsoft keeps the account's others from then on: its address isn't asked
/// for there, and it doesn't outlive the settings.
#[test]
fn a_calendar_back_over_the_cap_is_never_asked_of_microsoft() {
    let (mut s, id) = session(AccountKind::Imap);
    on_imap(&mut s, id);
    s.run("account.davSet", &json!({"id": id, "contactHomes": [BOOKS]})).unwrap();
    second_comes(&mut s, id);
    let most = mailcraft_model::DavServer::MAX_COLLECTIONS;
    books(&mut s, id, most - 2);
    s.run("calendar.new", &json!({"title": "Lunch", "start": "2026-10-20T12:00", "calendar": 900})).unwrap();
    apply(&mut s, id, Some(listing()), Vec::new());
    books(&mut s, id, most - 1);
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!((second(&s).0, second(&s).2), (1, None));

    s.run("account.edit", &json!({"id": id, "auth": "oauth2", "provider": "microsoft"})).unwrap();
    let asked = |s: &Session| s.calendar_asks(id, true, None).into_iter().map(|a| a.calendar).collect::<Vec<_>>();
    assert_eq!(asked(&s), Vec::<String>::new(), "before Microsoft has listed any");
    remote::apply_calendars(&mut s, &whole_list(id, vec![main_calendar()])).unwrap();
    assert_eq!((second(&s).0, asked(&s)), (1, vec![String::new()]));
    super::graph_switch::switch(&mut s, id).unwrap();
    assert!(s.mailbox.account(id).unwrap().dav.is_none());
    assert_eq!((second(&s).0, asked(&s)), (0, vec![String::new()]), "it is the mailbox's own now");
    assert!(s.mailbox.calendars.iter().any(|c| c.name == "Trips" && c.origin.is_local()));
}

/// It goes with the calendar server also when that is put away or changed.
#[test]
fn a_calendar_the_settings_no_longer_list_goes_with_them() {
    for (command, params) in [
        ("account.davOff", json!({})),
        ("account.davSet", json!({"username": "grace"})),
        ("account.davSet", json!({"calendarHomes": ["https://dav.example.org/other/"]})),
        ("account.edit", json!({"kind": "local"})),
    ] {
        let (mut s, id) = session(AccountKind::Imap);
        s.mailbox.account_mut(id).unwrap().dav.as_mut().unwrap().collections.clear();
        let mut with = params.clone();
        with["id"] = json!(id);
        s.run(command, &with).unwrap();
        assert_eq!(of_dav(&s), (0, 0), "{command} {params}");
    }
}

/// Whatever the settings (or a file) say of it, and whatever may be done with it: a calendar at an
/// address is a calendar server's, and neither it nor what is in it is named to another server.
#[test]
fn a_calendar_of_no_known_server_is_offered_to_none() {
    for kind in [AccountKind::Imap, AccountKind::Exchange, AccountKind::Jmap] {
        for settings in [true, false] {
            let (mut s, id) = session(kind);
            remote::apply_calendars(&mut s, &whole_list(id, vec![main_calendar()])).unwrap();
            let a = s.mailbox.account_mut(id).unwrap();
            if settings {
                a.dav.as_mut().unwrap().collections.clear()
            } else {
                a.dav = None
            }
            let calendar = s.mailbox.calendars.iter_mut().find(|c| c.origin.id == COLLECTION).unwrap();
            calendar.rights = Rights::Edit;
            let calendar = calendar.id;
            let case = format!("{kind:?} {settings}");

            // Reads: what Microsoft and an Exchange server are asked about, by calendar and by series.
            let asks = s.calendar_asks(id, true, None);
            assert!(asks.iter().all(|a| a.calendar.is_empty() && a.series.is_empty()), "{case} {asks:?}");
            if kind == AccountKind::Exchange {
                let request = ews_directory_request(&s, id, Some(NOW), Some(NOW + 30 * 86_400), Part::Whole, false).unwrap();
                assert!(request.series.is_empty(), "{case} {:?}", request.series);
            }
            if kind == AccountKind::Jmap {
                let request = super::jmap_mail::jmap_mail_request(&s, id, false).unwrap();
                assert!(!serde_json::to_string(&request).unwrap().contains("dav.example.org"), "{case}");
            }
            // A category renamed on the server, in the account's calendars there.
            let named = |name: &str| mailcraft_model::Category { name: name.into(), ..s.mailbox.categories.first().cloned().unwrap_or_default() };
            let list = vec![named("New")];
            s.mailbox.account_categories.insert(id, list.clone());
            s.mailbox.synced_categories.insert(id, list);
            s.mailbox.category_writes.insert(id);
            s.mailbox.note_category_sweep(id, "Old", "New");
            let rename = s.mailbox.events_rename(id).unwrap();
            assert!(!rename.calendars.iter().any(|c| c.contains("://")), "{case} {:?}", rename.calendars);

            // Writes: a change, an answer, a deletion, and one whose calendar went meanwhile.
            let swim = s.mailbox.events.values().find(|e| e.origin.id.starts_with(COLLECTION)).map(|e| (**e).clone()).unwrap();
            let waiting = |s: &Session| {
                let ops = remote::event_upload(s, id).unwrap().ops;
                (ops.len(), remote::events_waiting(s, id).total)
            };
            let _ = s.run("calendar.edit", &json!({"id": swim.id, "title": "Run", "allOccurrences": true}));
            assert_eq!(waiting(&s), (0, 0), "{case}: a change");
            let _ = s.run("calendar.new", &json!({"title": "Dive", "start": "2026-10-20T12:00", "calendar": calendar}));
            assert_eq!(waiting(&s), (0, 0), "{case}: a new one");
            remote::note_responded(&mut s.mailbox, &swim, mailcraft_model::Response::Accepted, true, "").unwrap();
            assert_eq!(waiting(&s), (0, 0), "{case}: an answer");
            s.mailbox.remove_event(swim.id).unwrap();
            remote::note_deleted(&mut s.mailbox, &swim).unwrap();
            assert_eq!(waiting(&s), (0, 0), "{case}: a deletion");
            s.mailbox.calendars.retain(|c| c.id != calendar);
            // (What was made here alone has no address to tell.)
            let left = serde_json::to_string(&remote::event_upload(&s, id).unwrap()).unwrap();
            assert!(!left.contains("dav.example.org"), "{case}: its calendar is gone: {left}");
        }
    }
}

/// The same of address books: when Microsoft keeps the account's contacts next (no other server can,
/// but by adding the account again), it is told of none, read in before or after a step that is undone.
#[test]
fn no_other_server_is_told_of_a_contacts_servers_address_books() {
    let (mut s, id) = session(AccountKind::Imap);
    on_imap(&mut s, id);
    s.run("account.davSet", &json!({"id": id, "contactHomes": [BOOKS]})).unwrap();
    s.run("people.new", &json!({"displayName": "Mine"})).unwrap();
    books(&mut s, id, 2);
    s.run("edit.undo", &json!({})).unwrap();
    // (With what was read of them forgotten by the settings.)
    s.mailbox.account_mut(id).unwrap().dav.as_mut().unwrap().collections.retain(|c| !c.contacts);
    assert_eq!(s.mailbox.contact_folders.len(), 2);
    for other in [
        json!({"id": id, "kind": "exchange", "ews": {"url": "https://exchange.example.org/EWS/Exchange.asmx"}}),
        json!({"id": id, "kind": "jmap", "jmap": {"session": "https://jmap.example/.well-known/jmap"}}),
    ] {
        assert!(s.run("account.edit", &other).is_err(), "{other}");
    }
    s.run("account.edit", &json!({"id": id, "auth": "oauth2", "provider": "microsoft"})).unwrap();
    assert!(!s.can_undo() && !s.can_redo());
    assert!(s.mailbox.contact_folders.iter().all(|f| !f.remote.contains("://")));
    assert!(super::contacts_remote::contact_upload(&s, id).unwrap().ops.is_empty());
}
