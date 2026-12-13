// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Calendars down from a calendar server (#209 D5): what is asked, what is taken in, and what is
//! never believed. And new events up to it (D6, at the end).

use mailcraft_model::{DavChange, DavDownload, DavListing, DavProblem, DavRead, DavReadState, Id, Rights};
use mailcraft_time::Date;
use serde_json::{Value, json};

use crate::Session;

pub(super) const COLLECTION: &str = "https://dav.example.org/cal/ada/work/";

fn session() -> (Session, Id) {
    let mut s = Session::empty();
    s.switch_dav(Some("1"));
    s.clock.offset = Some(0);
    let id = s
        .run("account.add", &json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    s.run("account.davSet", &json!({"id": id, "calendarHomes": ["https://dav.example.org/cal/ada/"]})).unwrap();
    (s, id)
}

fn event(uid: &str, day: u32, title: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nDTSTART:202611{day:02}T100000Z\r\nDTEND:202611{day:02}T110000Z\r\nSUMMARY:{title}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

pub(super) fn change(name: &str, etag: &str, raw: &str) -> DavChange {
    DavChange { href: format!("{COLLECTION}{name}"), etag: etag.into(), raw: Some(raw.into()), gone: false }
}

fn gone(name: &str) -> DavChange {
    DavChange { href: format!("{COLLECTION}{name}"), gone: true, ..Default::default() }
}

pub(super) fn listing() -> DavListing {
    DavListing {
        calendars: vec![mailcraft_model::DavCalendar { href: COLLECTION.into(), name: "Work".into(), read_only: false, ..Default::default() }],
        complete: true,
        capped: false,
    }
}

/// A read: with `listed`, of a whole listing of the collection (what isn't among `changes` is
/// gone), else of changes alone.
pub(super) fn read(changes: Vec<DavChange>, listed: bool, complete: bool, token: &str) -> DavRead {
    let members = listed.then(|| changes.iter().filter(|c| !c.gone).map(|c| c.href.clone()).collect());
    DavRead {
        href: COLLECTION.into(),
        state: DavReadState::Read,
        complete,
        sync_token: token.into(),
        ctag: if complete { "ctag-1".into() } else { String::new() },
        changes,
        members,
    }
}

/// The settings a read of the account is made under now.
fn server_of(s: &Session, id: Id) -> String {
    let a = s.mailbox.account(id).unwrap();
    a.dav.as_ref().unwrap().identity(&a.email)
}

pub(super) fn apply(s: &mut Session, id: Id, listing: Option<DavListing>, reads: Vec<DavRead>) -> Value {
    let server = server_of(s, id);
    let generation = s.dav_generation.get(&id).copied().unwrap_or(0);
    let download =
        DavDownload { account: id, email: "ada@example.org".into(), server, generation, listing, collections: reads, ..Default::default() };
    s.run("sync.applyDav", &json!({"result": download})).unwrap()
}

fn titles(s: &Session) -> Vec<String> {
    let mut t: Vec<String> = s.mailbox.events.values().filter(|e| e.origin.account != 0).map(|e| e.title.clone()).collect();
    t.sort();
    t
}

#[test]
fn it_asks_what_the_settings_name_and_the_calendars_it_knows() {
    let mut s = Session::empty();
    s.switch_dav(Some("1"));
    assert!(s.run("sync.davRequest", &json!({})).is_err(), "no account has a server");
    let (mut s, id) = session();
    let ask = s.run("sync.davRequest", &json!({})).unwrap();
    assert_eq!(ask["ask"]["account"], id);
    assert_eq!(ask["ask"]["username"], "ada@example.org", "the account's own name when none is set");
    assert_eq!(ask["ask"]["listHomes"], true, "nothing is known yet");
    assert_eq!(ask["ask"]["homes"], json!(["https://dav.example.org/cal/ada/"]));
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
    let ask = s.run("sync.davRequest", &json!({})).unwrap();
    assert_eq!(ask["ask"]["listHomes"], false, "listed a moment ago");
    // Without a token the read is told what is here, so that only what changed is fetched.
    assert_eq!(ask["ask"]["collections"][0]["known"], json!([{"href": format!("{COLLECTION}a.ics"), "etag": "\"1\""}]));
    assert_eq!(ask["ask"]["collections"][0]["ctag"], "ctag-1");
    apply(&mut s, id, None, vec![read(vec![], false, true, "tok-1")]);
    let ask = s.run("sync.davRequest", &json!({"relist": true})).unwrap();
    assert_eq!(ask["ask"]["listHomes"], true);
    assert_eq!(ask["ask"]["collections"][0]["syncToken"], "tok-1");
    assert_eq!(ask["ask"]["server"], server_of(&s, id), "the settings the read is made under");
}

#[test]
fn a_first_sync_makes_a_read_only_calendar_and_its_events_under_their_addresses() {
    let (mut s, id) = session();
    let said = apply(
        &mut s,
        id,
        Some(listing()),
        vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A")), change("b.ics", "\"2\"", &event("b", 3, "B"))], true, true, "tok-1")],
    );
    assert_eq!((said["added"].clone(), said["calendars"].clone(), said["problem"].clone()), (json!(2), json!(1), json!("none")));
    let calendar = s.mailbox.calendars.iter().find(|c| c.origin.account == id).unwrap();
    assert_eq!((calendar.name.as_str(), calendar.rights, calendar.origin.id.as_str()), ("Work", Rights::Read, COLLECTION));
    assert_eq!(titles(&s), vec!["A", "B"]);
    let a = s.mailbox.events.values().find(|e| e.title == "A").unwrap();
    assert_eq!((a.origin.id.as_str(), a.origin.change_key.as_str(), a.calendar), (format!("{COLLECTION}a.ics").as_str(), "\"1\"", calendar.id));
    let state = &s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0];
    assert_eq!((state.sync_token.as_str(), state.ctag.as_str(), state.read_only), ("tok-1", "ctag-1", false));
    // Taking the same in again changes nothing.
    let again = apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], false, true, "tok-1")]);
    assert_eq!((again["added"].clone(), again["updated"].clone()), (json!(0), json!(0)));
    // The calendar is the server's: nothing here can change it yet.
    assert!(!s.mailbox.calendars.iter().any(|c| c.origin.account == id && c.rights.can_edit()));
}

#[test]
fn a_delta_changes_adds_and_removes_and_the_token_moves_with_it() {
    let (mut s, id) = session();
    apply(
        &mut s,
        id,
        Some(listing()),
        vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A")), change("b.ics", "\"2\"", &event("b", 3, "B"))], true, true, "tok-1")],
    );
    let said = apply(
        &mut s,
        id,
        None,
        vec![read(
            vec![change("a.ics", "\"3\"", &event("a", 2, "A renamed")), change("c.ics", "\"4\"", &event("c", 4, "C")), gone("b.ics")],
            false,
            true,
            "tok-2",
        )],
    );
    assert_eq!((said["added"].clone(), said["updated"].clone(), said["removed"].clone()), (json!(1), json!(1), json!(1)));
    assert_eq!(titles(&s), vec!["A renamed", "C"]);
    assert_eq!(s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0].sync_token, "tok-2");
}

#[test]
fn a_deletion_is_believed_only_from_a_whole_listing_or_the_servers_own_word() {
    let (mut s, id) = session();
    apply(
        &mut s,
        id,
        Some(listing()),
        vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A")), change("b.ics", "\"2\"", &event("b", 3, "B"))], true, true, "")],
    );
    // A read without a whole listing leaves what it didn't name alone, however it ended.
    for complete in [false, true] {
        apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], false, complete, "")]);
        assert_eq!(titles(&s), vec!["A", "B"]);
    }
    // A listing too long to be one is none.
    let mut long = read(vec![], true, false, "");
    long.members = Some((0..=mailcraft_model::dav_down::MAX_RESOURCES).map(|n| format!("{COLLECTION}{n}.ics")).collect());
    apply(&mut s, id, None, vec![long]);
    assert_eq!(titles(&s), vec!["A", "B"]);
    // A whole one removes what isn't in it (even when fetching what changed stopped short).
    let said = apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, false, "")]);
    assert_eq!(said["removed"], 1);
    assert_eq!(titles(&s), vec!["A"]);
    // And the server's own "gone" does.
    apply(&mut s, id, None, vec![read(vec![gone("a.ics")], false, true, "t")]);
    assert!(titles(&s).is_empty());
}

#[test]
fn a_series_with_changed_and_skipped_occurrences_is_shown_right() {
    let (mut s, id) = session();
    let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\n\
        BEGIN:VEVENT\r\nUID:s1\r\nDTSTART:20261102T100000Z\r\nDTEND:20261102T110000Z\r\nRRULE:FREQ=DAILY;COUNT=5\r\nEXDATE:20261104T100000Z\r\nSUMMARY:Standup\r\nEND:VEVENT\r\n\
        BEGIN:VEVENT\r\nUID:s1\r\nRECURRENCE-ID:20261103T100000Z\r\nDTSTART:20261103T150000Z\r\nDTEND:20261103T160000Z\r\nSUMMARY:Moved\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let said = apply(&mut s, id, Some(listing()), vec![read(vec![change("s.ics", "\"1\"", ics)], true, true, "")]);
    assert_eq!(said["added"], 2, "the series and its changed occurrence");
    let master = s.mailbox.events.values().find(|e| e.title == "Standup").unwrap();
    assert_eq!(master.origin.id, format!("{COLLECTION}s.ics"));
    let moved = s.mailbox.events.values().find(|e| e.title == "Moved").unwrap();
    assert_eq!(
        (moved.origin.id.as_str(), moved.origin.series.as_str()),
        (format!("{COLLECTION}s.ics#s1#20261103T100000Z").as_str(), format!("{COLLECTION}s.ics").as_str())
    );
    assert_eq!(moved.start.hour, 15);
    let days: Vec<u8> =
        master.occurrences(Date::new(2026, 11, 1).unwrap(), Date::new(2026, 11, 10).unwrap()).iter().map(|o| o.start.date.day).collect();
    assert_eq!(days, vec![2, 5, 6], "the skipped day and the changed one are not the series'");
    // The same resource again, and then the override gone: the key follows the document.
    let again = apply(&mut s, id, None, vec![read(vec![change("s.ics", "\"2\"", ics)], false, true, "t")]);
    assert_eq!((again["added"].clone(), again["updated"].clone()), (json!(0), json!(2)), "a new ETag is a new mark on both");
    let plain = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:s1\r\nDTSTART:20261102T100000Z\r\nDTEND:20261102T110000Z\r\nRRULE:FREQ=DAILY;COUNT=5\r\nSUMMARY:Standup\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let said = apply(&mut s, id, None, vec![read(vec![change("s.ics", "\"3\"", plain)], false, true, "t")]);
    assert_eq!(said["removed"], 1);
    assert_eq!(titles(&s), vec!["Standup"]);
}

#[test]
fn a_meeting_is_shown_with_its_people_and_the_owner_as_a_guest() {
    let (mut s, id) = session();
    let ics = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:m\r\nDTSTART:20261102T100000Z\r\nDTEND:20261102T110000Z\r\nSUMMARY:Review\r\nORGANIZER:mailto:grace@example.org\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:ada@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    apply(&mut s, id, Some(listing()), vec![read(vec![change("m.ics", "\"1\"", ics)], true, true, "")]);
    let m = s.mailbox.events.values().find(|e| e.title == "Review").unwrap();
    assert!(m.origin.guest && m.is_meeting() && m.organizer.is_some());
}

#[test]
fn an_address_off_the_collection_or_the_origin_is_never_taken_in() {
    let (mut s, id) = session();
    let raw = event("x", 2, "Stolen");
    let bad = |href: &str| DavChange { href: href.into(), etag: "\"1\"".into(), raw: Some(raw.clone()), gone: false };
    let reads = vec![read(
        vec![
            bad("https://dav.example.org/cal/ada/other/x.ics"),
            bad("https://evil.example.net/cal/ada/work/x.ics"),
            bad("https://dav.example.org/cal/ada/work/../other/x.ics"),
            bad("https://dav.example.org/cal/ada/work/%2e%2e/other/x.ics"),
            bad("https://dav.example.org/cal/ada/work/"),
            bad("http://dav.example.org/cal/ada/work/x.ics"),
            bad("https://outlook.office365.com/cal/ada/work/x.ics"),
            change("ok.ics", "\"1\"", &event("ok", 2, "Fine")),
        ],
        false,
        true,
        "t",
    )];
    let said = apply(&mut s, id, Some(listing()), reads);
    assert_eq!(titles(&s), vec!["Fine"]);
    assert!(said["skipped"].as_u64().unwrap() >= 7);
    // A collection that isn't the account's, or is on a server the settings don't name, is not read.
    let mut elsewhere = read(vec![change("y.ics", "\"1\"", &event("y", 2, "Y"))], false, true, "t");
    elsewhere.href = "https://evil.example.net/cal/x/".into();
    apply(&mut s, id, None, vec![elsewhere]);
    assert_eq!(titles(&s), vec!["Fine"]);
    // Nor does a listing make a calendar of one.
    let mut l = listing();
    l.calendars.push(mailcraft_model::DavCalendar { href: "https://evil.example.net/cal/x/".into(), name: "Evil".into(), ..Default::default() });
    l.calendars.push(mailcraft_model::DavCalendar { href: "https://outlook.office365.com/cal/x/".into(), name: "MS".into(), ..Default::default() });
    apply(&mut s, id, Some(l), vec![]);
    assert!(s.mailbox.calendars.iter().all(|c| c.name != "Evil" && c.name != "MS"));
}

#[test]
fn a_calendar_the_server_stops_listing_goes_with_its_events_but_only_from_a_complete_listing() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
    let mut empty = DavListing { complete: false, ..Default::default() };
    apply(&mut s, id, Some(empty.clone()), vec![]);
    assert_eq!(titles(&s), vec!["A"]);
    empty.complete = true;
    apply(&mut s, id, Some(empty), vec![]);
    assert!(titles(&s).is_empty() && !s.mailbox.calendars.iter().any(|c| c.origin.account == id));
    assert!(s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections.is_empty());
}

#[test]
fn a_calendar_of_the_mailbox_stays_where_new_events_go() {
    let (mut s, id) = session();
    let own = s.mailbox.calendars.len();
    apply(&mut s, id, Some(listing()), vec![]);
    assert_eq!(s.mailbox.calendars.len(), own + 1, "the mailbox's own calendar is not taken for the server's");
}

#[test]
fn putting_the_server_away_or_changing_it_takes_what_it_gave() {
    let dir = std::env::temp_dir().join(format!("mc-dav-away-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (mut s, id) = session();
    // (With a mailbox file, so that the server's document is kept and its event may be changed.)
    s.path = Some(dir.join("mailbox.mailcraft"));
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
    let calendar = s.mailbox.calendars.iter().find(|c| c.origin.account == id).unwrap().id;
    let a = s.mailbox.events.values().find(|e| e.title == "A").unwrap().id;
    // New, changed and deleted, they go up (D6).
    s.run("calendar.new", &json!({"title": "Mine", "start": "2026-11-05T09:00", "calendar": calendar})).unwrap();
    s.run("calendar.edit", &json!({"id": a, "title": "Mine"})).unwrap();
    s.run("calendar.delete", &json!({"id": a})).unwrap();
    s.run("account.davSet", &json!({"id": id, "username": "grace"})).unwrap();
    assert!(!titles(&s).contains(&"A".to_string()));
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
    s.run("account.davOff", &json!({"id": id})).unwrap();
    assert!(titles(&s).is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn documents_are_kept_as_they_came_within_their_caps_and_go_with_their_event() {
    let dir = std::env::temp_dir().join(format!("mc-dav-raw-{}-{:?}", std::process::id(), std::thread::current().id()).replace(['(', ')'], ""));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mailbox.mailcraft");
    let (mut s, id) = session();
    s.path = Some(file.clone());
    let a = format!("{COLLECTION}a.ics");
    let kept = event("a", 2, "A");
    let big = format!(
        "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:big\r\nDTSTART:20261103T100000Z\r\nDTEND:20261103T110000Z\r\nSUMMARY:Big\r\nDESCRIPTION:{}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        "x".repeat(1_100_000)
    );
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &kept), change("big.ics", "\"2\"", &big)], true, true, "")]);
    assert_eq!(crate::dav_raw::read(&file, id, &a).as_deref(), Some(kept.as_str()), "kept whole, as it came");
    assert!(!crate::dav_raw::has(&file, id, &format!("{COLLECTION}big.ics")), "over a megabyte: not kept");
    assert!(titles(&s).contains(&"Big".to_string()), "but shown, read-only, from its parsed fields");
    // A new version replaces it; a deletion takes it away.
    let newer = event("a", 2, "A again");
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"3\"", &newer)], false, true, "t")]);
    assert_eq!(crate::dav_raw::read(&file, id, &a).as_deref(), Some(newer.as_str()));
    apply(&mut s, id, None, vec![read(vec![gone("a.ics")], false, true, "t")]);
    assert!(!crate::dav_raw::has(&file, id, &a));
    // Another server: all of it goes.
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"4\"", &kept)], false, true, "t")]);
    s.run("account.davSet", &json!({"id": id, "username": "grace"})).unwrap();
    assert!(!crate::dav_raw::has(&file, id, &a));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_account_keeps_at_most_sixty_four_megabytes_and_lets_the_oldest_past_events_go_first() {
    let dir = std::env::temp_dir().join(format!("mc-dav-cap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mailbox.mailcraft");
    let doc = "y".repeat(1_000_000);
    let hrefs: Vec<String> = (0..70).map(|i| format!("{COLLECTION}{i}.ics")).collect();
    // Document i is of an event that ended at time i.
    let ends: std::collections::HashMap<String, i64> = hrefs.iter().enumerate().map(|(i, h)| (crate::dav_raw::name_of(h), i as i64)).collect();
    let asked = std::cell::Cell::new(0);
    let mut store = crate::dav_raw::Store::open(&file, 1);
    for href in &hrefs {
        assert!(store.keep(href, &doc, ends[&crate::dav_raw::name_of(href)], &|| {
            asked.set(asked.get() + 1);
            ends.clone()
        }));
    }
    assert!(asked.get() < 70, "the events are looked at when there is no room, not at every document");
    let kept: Vec<bool> = hrefs.iter().map(|h| crate::dav_raw::has(&file, 1, h)).collect();
    let count = kept.iter().filter(|k| **k).count();
    assert!(count as u64 * 1_000_000 <= crate::dav_raw::MAX_ACCOUNT_RAW && count >= 55, "{count}");
    assert!(!kept[0] && kept[69], "the oldest went, the newest stayed");
    // Another account's budget is its own, and a document over the cap is never kept.
    assert!(!crate::dav_raw::Store::open(&file, 2).keep("x", &"z".repeat(crate::dav_raw::MAX_RAW + 1), 0, &|| ends.clone()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn junk_and_a_wrong_account_are_refused_and_change_nothing() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
    for junk in [
        json!({}),
        json!({"result": 5}),
        json!({"result": {"problem": "bogus"}}),
        json!({"result": {"account": 999}}),
        json!({"result": {"account": id, "email": "other@example.org"}}),
    ] {
        assert!(s.run("sync.applyDav", &junk).is_err(), "{junk}");
    }
    assert_eq!(titles(&s), vec!["A"]);
    for hostile in [
        "BEGIN:VCALENDAR",
        "\u{0}\u{1}",
        &"BEGIN:VEVENT\r\n".repeat(5_000),
        "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nDTSTART:99999999T999999\r\nEND:VEVENT\r\nEND:VCALENDAR",
    ] {
        let said = apply(&mut s, id, None, vec![read(vec![change("h.ics", "\"9\"", hostile)], false, true, "t")]);
        assert!(said["problem"] == "none", "{said}");
    }
    let mut bad = read(vec![], false, true, "t".repeat(5_000).as_str());
    bad.ctag = "c".repeat(5_000);
    apply(&mut s, id, None, vec![bad]);
    let state = &s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0];
    assert!(state.sync_token.is_empty() && state.ctag != "c".repeat(5_000));
}

#[test]
fn the_problem_and_the_wait_are_answered_and_the_wait_is_capped() {
    let (mut s, id) = session();
    let download = DavDownload {
        account: id,
        email: "ada@example.org".into(),
        server: server_of(&s, id),
        problem: DavProblem::Busy,
        wait: 99_999,
        ..Default::default()
    };
    let said = s.run("sync.applyDav", &json!({"result": download})).unwrap();
    assert_eq!((said["problem"].clone(), said["wait"].clone()), (json!("busy"), json!(600)));
}

fn graph_data(s: &mut Session, account: Id) -> (Id, Id) {
    use mailcraft_model::remote::{EventChange, EventChangeKind};
    use mailcraft_model::{Calendar, Event, Origin, Task};
    let calendar = s.mailbox.alloc_id();
    s.mailbox.calendars.push(Calendar {
        id: calendar,
        name: "Graph calendar".into(),
        origin: Origin { account, id: "AAMkGraphCalendar".into(), ..Default::default() },
        ..Default::default()
    });
    let event = s
        .mailbox
        .add_event(Event {
            title: "Graph meeting".into(),
            calendar,
            origin: Origin { account, id: "AAMkGraphEvent".into(), change_key: "ck".into(), ..Default::default() },
            ..Default::default()
        })
        .unwrap();
    s.mailbox.event_changes.push(EventChange {
        account,
        kind: EventChangeKind::Update,
        event,
        remote: "AAMkGraphEvent".into(),
        ..Default::default()
    });
    let task = s.mailbox.add_task(Task {
        title: "Graph task".into(),
        origin: Origin { account, id: "AAMkTask".into(), ..Default::default() },
        ..Default::default()
    });
    (event, task)
}

#[test]
fn putting_the_server_away_or_changing_it_leaves_what_microsoft_gave_the_account() {
    for how in ["off", "server"] {
        let (mut s, id) = session();
        apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
        let (graph_event, graph_task) = graph_data(&mut s, id);
        let calendars = s.mailbox.calendars.len();
        if how == "off" {
            s.run("account.davOff", &json!({"id": id})).unwrap();
        } else {
            s.run("account.davSet", &json!({"id": id, "username": "grace"})).unwrap();
        }
        assert!(!titles(&s).contains(&"A".to_string()), "{how}: the server's own goes");
        assert!(!s.mailbox.calendars.iter().any(|c| c.origin.id == COLLECTION), "{how}");
        assert_eq!(s.mailbox.calendars.len(), calendars - 1, "{how}: only its calendar");
        assert!(s.mailbox.calendars.iter().any(|c| c.origin.id == "AAMkGraphCalendar"), "{how}");
        assert!(s.mailbox.event(graph_event).is_some(), "{how}: Graph's event stays");
        assert!(s.mailbox.event_changes.iter().any(|c| c.event == graph_event), "{how}: and what waits to be sent for it");
        assert!(s.mailbox.tasks.contains_key(&graph_task), "{how}: and its to-dos");
    }
}

#[test]
fn each_account_with_a_server_has_its_turn() {
    let (mut s, first) = session();
    let second = s
        .run(
            "account.add",
            &json!({"email": "grace@example.org", "incoming": {"host": "imap2.example.org"}, "outgoing": {"host": "smtp2.example.org"}}),
        )
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    s.run("account.davSet", &json!({"id": second, "calendarHomes": ["https://dav2.example.org/cal/grace/"]})).unwrap();
    let mut order: Vec<u64> = Vec::new();
    for _ in 0..4 {
        order.push(s.run("sync.davRequest", &json!({})).unwrap()["ask"]["account"].as_u64().unwrap());
    }
    assert_eq!(order[0], first);
    assert_eq!(order[1], second, "the one asked longest ago is next");
    assert_eq!(order[..2], order[2..]);
    // An account can still be named.
    assert_eq!(s.run("sync.davRequest", &json!({"account": second})).unwrap()["ask"]["account"], second);
    s.run("account.davOff", &json!({"id": first})).unwrap();
    assert_eq!(s.run("sync.davRequest", &json!({})).unwrap()["ask"]["account"], second);
}

#[test]
fn five_thousand_changes_look_at_the_documents_folder_once() {
    let dir = std::env::temp_dir().join(format!("mc-dav-many-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (mut s, id) = session();
    s.path = Some(dir.join("mailbox.mailcraft"));
    apply(&mut s, id, Some(listing()), vec![]);
    let changes: Vec<DavChange> =
        (0..5_000).map(|i| change(&format!("{i}.ics"), "\"1\"", &event(&format!("u{i}"), 2 + (i % 25) as u32, "E"))).collect();
    // (Work is counted, not timed: a disk's speed is not the code's.)
    let before = crate::dav_raw::LISTINGS.with(|n| n.get());
    let out = apply(&mut s, id, None, vec![read(changes, true, true, "t")]);
    assert_eq!(out["added"], 5_000);
    assert_eq!(crate::dav_raw::LISTINGS.with(|n| n.get()) - before, 1, "the folder is listed once for the read, not for each change");
    // (The writing is done on the documents' own thread: what is on disk is looked at once it is.)
    crate::dav_raw::settle();
    assert_eq!(std::fs::read_dir(crate::store::dav_dir(s.path.as_ref().unwrap()).join(id.to_string())).unwrap().count(), 5_000);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_oldest_events_of_this_run_go_first_when_the_documents_do_not_fit() {
    let dir = std::env::temp_dir().join(format!("mc-dav-evict-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mailbox.mailcraft");
    let (mut s, id) = session();
    s.path = Some(file.clone());
    // 70 documents of almost a megabyte in one read: event i is in the year 2000 + i.
    let doc = |i: usize| {
        format!(
            "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:u{i}\r\nDTSTART:{y}0601T100000Z\r\nDTEND:{y}0601T110000Z\r\nSUMMARY:E{i}\r\nDESCRIPTION:{}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
            "x".repeat(990_000),
            y = 2000 + i
        )
    };
    let changes: Vec<DavChange> = (0..70).map(|i| change(&format!("{i}.ics"), "\"1\"", &doc(i))).collect();
    apply(&mut s, id, Some(listing()), vec![read(changes, true, true, "")]);
    let has = |i: usize| crate::dav_raw::has(&file, id, &format!("{COLLECTION}{i}.ics"));
    assert!(!has(0) && !has(1), "the oldest of what this read brought went");
    assert!(has(69) && has(68), "the newest stayed");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn removing_an_account_takes_its_kept_documents() {
    let dir = std::env::temp_dir().join(format!("mc-dav-remove-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mailbox.mailcraft");
    let (mut s, id) = session();
    s.path = Some(file.clone());
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
    assert!(crate::dav_raw::has(&file, id, &format!("{COLLECTION}a.ics")));
    s.run(
        "account.add",
        &json!({"email": "grace@example.org", "incoming": {"host": "imap2.example.org"}, "outgoing": {"host": "smtp2.example.org"}}),
    )
    .unwrap();
    s.run("account.remove", &json!({"id": id})).unwrap();
    assert!(!crate::dav_raw::has(&file, id, &format!("{COLLECTION}a.ics")));
    crate::dav_raw::settle();
    assert!(!crate::store::dav_dir(&file).join(id.to_string()).exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_mailbox_keeps_a_calendar_of_its_own_when_the_server_goes() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![]);
    // Only the server's calendar, and a copy of one on the web (which is nobody's to put events in).
    s.mailbox.calendars.retain(|c| c.origin.account == id);
    let copy = s.mailbox.alloc_id();
    s.mailbox.calendars.push(mailcraft_model::Calendar {
        id: copy,
        name: "Holidays".into(),
        subscription: Some(mailcraft_model::subscription::Subscription::default()),
        ..Default::default()
    });
    s.run("account.davOff", &json!({"id": id})).unwrap();
    assert!(
        s.mailbox.calendars.iter().any(|c| c.origin.is_local() && c.subscription.is_none()),
        "a calendar of the mailbox's own is left: {:?}",
        s.mailbox.calendars.iter().map(|c| &c.name).collect::<Vec<_>>()
    );
}

#[test]
fn what_is_here_without_an_etag_is_named_in_what_is_asked_so_that_it_is_not_fetched_again() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "", &event("a", 2, "A"))], true, true, "")]);
    let ask = s.run("sync.davRequest", &json!({})).unwrap();
    assert_eq!(ask["ask"]["collections"][0]["known"], json!([{"href": format!("{COLLECTION}a.ics"), "etag": ""}]));
}

#[test]
fn accounts_named_to_skip_are_passed_over() {
    let (mut s, first) = session();
    let second = s
        .run(
            "account.add",
            &json!({"email": "grace@example.org", "incoming": {"host": "imap2.example.org"}, "outgoing": {"host": "smtp2.example.org"}}),
        )
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    s.run("account.davSet", &json!({"id": second, "calendarHomes": ["https://dav2.example.org/cal/grace/"]})).unwrap();
    for _ in 0..3 {
        assert_eq!(s.run("sync.davRequest", &json!({"skip": [first]})).unwrap()["ask"]["account"], second);
    }
    assert!(s.run("sync.davRequest", &json!({"skip": [first, second]})).is_err());
}

#[test]
fn a_document_older_than_everything_held_makes_no_room_and_is_not_kept() {
    let dir = std::env::temp_dir().join(format!("mc-dav-newest-first-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mailbox.mailcraft");
    let doc = "y".repeat(1_000_000);
    let hrefs: Vec<String> = (0..70).map(|i| format!("{COLLECTION}{i}.ics")).collect();
    // Newest first: document 0 is of the event that ends last.
    let ends: std::collections::HashMap<String, i64> =
        hrefs.iter().enumerate().map(|(i, h)| (crate::dav_raw::name_of(h), 1_000 - i as i64)).collect();
    let mut store = crate::dav_raw::Store::open(&file, 1);
    let kept: Vec<bool> = hrefs.iter().map(|h| store.keep(h, &doc, ends[&crate::dav_raw::name_of(h)], &|| ends.clone())).collect();
    assert!(kept[0] && kept[10], "the newest are kept");
    assert!(!kept[69] && !crate::dav_raw::has(&file, 1, &hrefs[69]), "the oldest has no room made by throwing out newer ones");
    assert!(crate::dav_raw::has(&file, 1, &hrefs[0]), "and nothing newer was thrown out for it");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_document_is_let_go_of_whether_or_not_it_was_there_when_the_folder_was_listed() {
    let dir = std::env::temp_dir().join(format!("mc-dav-late-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mailbox.mailcraft");
    let href = format!("{COLLECTION}a.ics");
    let mut store = crate::dav_raw::Store::open(&file, 1);
    // Written by another store after this one listed the folder.
    assert!(crate::dav_raw::Store::open(&file, 1).keep(&href, "doc", 0, &std::collections::HashMap::new));
    assert!(crate::dav_raw::has(&file, 1, &href));
    store.drop_one(&href);
    assert!(!crate::dav_raw::has(&file, 1, &href));
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- the invariants, held by design (round 5) -------------------------------------------------

#[test]
fn i1_a_series_the_expansion_misjudges_is_never_removed_by_a_read_of_a_stretch() {
    // BYMONTH is not expanded here: read as daily it has days in the stretch, and the server (which
    // knows better) leaves it out of the stretch's answer. Nothing but the server's own word may
    // remove it.
    let (mut s, id) = session();
    s.clock.now = Some(1_793_000_000);
    let series = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:s\r\nDTSTART:20261101T100000Z\r\nDTEND:20261101T110000Z\r\nRRULE:FREQ=DAILY;BYMONTH=7;COUNT=3\r\nSUMMARY:Summer\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    apply(&mut s, id, Some(listing()), vec![read(vec![change("s.ics", "\"1\"", series)], true, true, "")]);
    // What a time-range read would have been: complete, not naming it. It is no listing of the
    // collection, so it says nothing of what is gone.
    apply(&mut s, id, None, vec![read(vec![], false, true, "")]);
    assert_eq!(titles(&s), vec!["Summer"]);
}

#[test]
fn i1_a_body_that_is_not_a_whole_calendar_leaves_the_events_as_they_were() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "t1")]);
    for junk in ["BEGIN:VCALENDAR\r\n", "", "<html>Service Unavailable</html>", "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:a\r\n"] {
        let said = apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"2\"", junk)], false, true, "t2")]);
        assert_eq!(said["removed"], 0, "{junk:?}");
        assert_eq!(titles(&s), vec!["A"], "{junk:?}");
    }
}

#[test]
fn i1_a_listing_longer_than_is_taken_in_removes_no_calendar() {
    let (mut s, id) = session();
    let mut first = listing();
    first.calendars[0].href = "https://dav.example.org/cal/ada/zz-last/".into();
    apply(&mut s, id, Some(first), vec![]);
    assert!(s.mailbox.calendars.iter().any(|c| c.origin.account == id));
    // The server lists more than are taken in, the held one last, and says it is complete.
    let mut long = DavListing { complete: true, capped: false, calendars: Vec::new() };
    for n in 0..mailcraft_model::DavServer::MAX_COLLECTIONS {
        long.calendars.push(mailcraft_model::DavCalendar { href: format!("https://dav.example.org/cal/ada/c{n:03}/"), ..Default::default() });
    }
    long.calendars.push(mailcraft_model::DavCalendar { href: "https://dav.example.org/cal/ada/zz-last/".into(), ..Default::default() });
    apply(&mut s, id, Some(long), vec![]);
    assert!(
        s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections.iter().any(|c| c.href.ends_with("zz-last/")),
        "a calendar past the cap was listed: it is not gone"
    );
}

#[test]
fn i2_the_token_does_not_move_past_changes_that_were_not_taken_in() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![], true, true, "t1")]);
    let changes: Vec<DavChange> =
        (0..mailcraft_model::dav_down::MAX_CHANGES + 1).map(|n| change(&format!("{n}.ics"), "\"1\"", &event(&format!("u{n}"), 2, "E"))).collect();
    apply(&mut s, id, None, vec![read(changes, false, true, "t2")]);
    let state = &s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0];
    assert_eq!(state.sync_token, "t1", "the last change was never taken in: the token stays where it was");
}

#[test]
fn i2_a_download_read_for_other_settings_is_not_taken_in() {
    let (mut s, id) = session();
    s.run("account.davSet", &json!({"id": id, "username": "grace"})).unwrap();
    // A job that went out under the old user name comes back now.
    let stale = DavDownload { account: id, email: "ada@example.org".into(), listing: Some(listing()), ..Default::default() };
    let _ = s.run("sync.applyDav", &json!({"result": stale}));
    assert!(!s.mailbox.calendars.iter().any(|c| c.origin.account == id), "nothing of the old settings' read is taken in");
}

#[test]
fn i2_another_mailbox_starts_with_no_memory_of_when_calendars_were_listed() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![]);
    assert!(!s.dav_listed.is_empty());
    let other = s.mailbox.clone();
    s.replace_mailbox(other, None);
    assert!(s.dav_listed.is_empty() && s.dav_asked.is_empty());
}

#[test]
fn i2_what_is_here_is_named_even_while_a_token_is_kept_so_a_retry_skips_it() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "t1")]);
    let ask = s.run("sync.davRequest", &json!({})).unwrap();
    assert_eq!(ask["ask"]["collections"][0]["syncToken"], "t1");
    assert_eq!(ask["ask"]["collections"][0]["known"], json!([{"href": format!("{COLLECTION}a.ics"), "etag": "\"1\""}]));
}

#[test]
fn i2_what_is_here_without_an_etag_is_read_again_once_a_day() {
    let (mut s, id) = session();
    s.clock.now = Some(1_793_000_000);
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "", &event("a", 2, "A"))], true, true, "")]);
    let known = |s: &mut Session| s.run("sync.davRequest", &json!({})).unwrap()["ask"]["collections"][0]["known"].clone();
    assert_eq!(known(&mut s), json!([{"href": format!("{COLLECTION}a.ics"), "etag": ""}]), "read a moment ago");
    s.clock.now = Some(1_793_000_000 + 86_400 + 1);
    assert_eq!(known(&mut s), json!([]), "a day on: it is not named, so a read fetches it again");
}

#[test]
fn i3_the_events_are_looked_at_once_for_a_whole_store_however_many_documents_are_refused() {
    let dir = std::env::temp_dir().join(format!("mc-dav-once-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("mailbox.mailcraft");
    let doc = "y".repeat(1_000_000);
    let hrefs: Vec<String> = (0..120).map(|i| format!("{COLLECTION}{i}.ics")).collect();
    // Newest first: from the cap on, every one that comes is older than all that is held.
    let ends: std::collections::HashMap<String, i64> =
        hrefs.iter().enumerate().map(|(i, h)| (crate::dav_raw::name_of(h), 1_000 - i as i64)).collect();
    let asked = std::cell::Cell::new(0);
    let mut store = crate::dav_raw::Store::open(&file, 1);
    for href in &hrefs {
        store.keep(href, &doc, ends[&crate::dav_raw::name_of(href)], &|| {
            asked.set(asked.get() + 1);
            ends.clone()
        });
    }
    assert_eq!(asked.get(), 1, "once, not at every document that finds no room");
    let _ = std::fs::remove_dir_all(&dir);
}

// ---- found in review ---------------------------------------------------------------------------

#[test]
fn r_a_resource_that_gives_no_event_is_named_in_what_is_asked_so_that_it_is_not_fetched_again() {
    let (mut s, id) = session();
    let todo = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VTODO\r\nUID:t\r\nSUMMARY:Task\r\nEND:VTODO\r\nEND:VCALENDAR\r\n";
    apply(&mut s, id, Some(listing()), vec![read(vec![change("t.ics", "\"7\"", todo), change("x.ics", "\"8\"", "not a calendar")], true, false, "")]);
    let ask = s.run("sync.davRequest", &json!({})).unwrap();
    let known = &ask["ask"]["collections"][0]["known"];
    for name in ["t.ics", "x.ics"] {
        assert!(known.as_array().unwrap().iter().any(|k| k["href"] == format!("{COLLECTION}{name}")), "{name}: {known}");
    }
    // Gone from a whole listing: forgotten.
    apply(&mut s, id, None, vec![read(vec![], true, true, "")]);
    let ask = s.run("sync.davRequest", &json!({})).unwrap();
    assert_eq!(ask["ask"]["collections"][0]["known"], json!([]));
}

#[test]
fn r_a_new_version_that_cannot_be_read_whole_removes_nothing_of_the_old() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
    // A calendar with an event that doesn't parse: what is here stays.
    let broken = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nEND:VCALENDAR\r\n";
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"2\"", broken)], false, true, "t")]);
    assert_eq!(titles(&s), vec!["A"]);
}

#[test]
fn r_a_read_that_stopped_short_with_no_token_leaves_the_token_where_it_was() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![], false, true, "tok-1")]);
    apply(&mut s, id, None, vec![read(vec![], true, false, "")]);
    assert_eq!(s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0].sync_token, "tok-1");
}

#[test]
fn r_a_calendar_the_server_no_longer_lists_stays_while_something_in_it_waits_to_be_sent() {
    use mailcraft_model::remote::{EventChange, EventChangeKind};
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
    let event = *s.mailbox.events.keys().next().unwrap();
    s.mailbox.event_changes.push(EventChange { account: id, kind: EventChangeKind::Update, event, ..Default::default() });
    let mut empty = listing();
    empty.calendars.clear();
    apply(&mut s, id, Some(empty), vec![]);
    assert_eq!(titles(&s), vec!["A"]);
}

#[test]
fn r_a_document_with_an_event_the_reader_could_not_make_out_removes_nothing_of_it() {
    let (mut s, id) = session();
    let two = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:a\r\nDTSTART:20261102T100000Z\r\nDTEND:20261102T110000Z\r\nSUMMARY:A\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:a\r\nRECURRENCE-ID:20261103T100000Z\r\nDTSTART:20261103T120000Z\r\nDTEND:20261103T130000Z\r\nSUMMARY:A moved\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", two)], true, true, "")]);
    let before = titles(&s);
    // The second event is cut off before its end.
    let cut = two.replacen("SUMMARY:A moved\r\nEND:VEVENT\r\n", "SUMMARY:A moved\r\n", 1);
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"2\"", &cut)], false, true, "t")]);
    assert_eq!(titles(&s), before);
}

#[test]
fn r_a_calendar_that_replaces_one_finds_room_when_the_calendars_are_at_their_cap() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![]);
    {
        let d = s.mailbox.account_mut(id).unwrap().dav.as_mut().unwrap();
        while d.collections.len() < mailcraft_model::DavServer::MAX_COLLECTIONS {
            let n = d.collections.len();
            d.collections
                .push(mailcraft_model::DavCollectionState { href: format!("https://dav.example.org/cal/ada/old{n}/"), ..Default::default() });
        }
    }
    let mut new = listing();
    new.calendars[0].href = "https://dav.example.org/cal/ada/new/".into();
    apply(&mut s, id, Some(new), vec![]);
    let d = s.mailbox.account(id).unwrap().dav.as_ref().unwrap();
    assert_eq!(d.collections.iter().map(|c| c.href.as_str()).collect::<Vec<_>>(), vec!["https://dav.example.org/cal/ada/new/"]);
}

// ---- found in review, round 6 ------------------------------------------------------------------

/// An event of the server's put straight into the mailbox, in the account's calendar.
fn held(s: &mut Session, id: Id, key: &str, description: String) -> Id {
    let calendar = s.mailbox.calendars.iter().find(|c| c.origin.account == id).unwrap().id;
    let origin = mailcraft_model::Origin { account: id, id: key.into(), change_key: "\"1\"".into(), ..Default::default() };
    s.mailbox.add_event(mailcraft_model::Event { calendar, title: key.into(), description, origin, ..Default::default() }).unwrap()
}

#[test]
fn r6_event_text_past_the_accounts_budget_is_not_taken_in_nothing_held_goes_and_it_is_said() {
    use mailcraft_model::dav_down::MAX_ACCOUNT_TEXT;
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], false, true, "tok-1")]);
    // What is held already comes to all but a few bytes of the budget.
    let filler = held(&mut s, id, &format!("{COLLECTION}big.ics"), String::new());
    let used: usize = s.mailbox.events.values().filter(|e| e.origin.account == id).map(|e| super::dav_sync::text_size(e)).sum();
    s.mailbox.event_mut(filler).unwrap().description = "x".repeat(MAX_ACCOUNT_TEXT - used - 10);
    let said = apply(&mut s, id, None, vec![read(vec![change("b.ics", "\"1\"", &event("b", 3, "B"))], false, true, "tok-2")]);
    assert_eq!((said["added"].clone(), said["problem"].clone()), (json!(0), json!("full")), "{said}");
    assert!(!titles(&s).contains(&"B".to_string()));
    assert_eq!(s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0].sync_token, "tok-1", "asked for again");
    // A new version of one held that would go past it: the one held stays as it was.
    let longer = event("a", 2, &"A".repeat(400));
    let said = apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"2\"", &longer)], false, true, "tok-2")]);
    assert_eq!((said["updated"].clone(), said["problem"].clone()), (json!(0), json!("full")));
    assert!(titles(&s).contains(&"A".to_string()), "nothing held is let go of to make room");
    // Room made on the server's own word: then it comes in.
    let said = apply(&mut s, id, None, vec![read(vec![gone("big.ics"), change("b.ics", "\"1\"", &event("b", 3, "B"))], false, true, "tok-3")]);
    assert_eq!((said["added"].clone(), said["problem"].clone()), (json!(1), json!("none")));
}

#[test]
fn r6_a_read_asked_for_before_the_server_was_put_away_and_set_again_is_not_taken_in() {
    let (mut s, id) = session();
    let homes = json!({"id": id, "calendarHomes": ["https://dav.example.org/cal/ada/"]});
    let stale = |s: &mut Session| {
        let ask: mailcraft_model::DavAsk = serde_json::from_value(s.run("sync.davRequest", &json!({})).unwrap()["ask"].clone()).unwrap();
        DavDownload {
            account: id,
            email: ask.email,
            server: ask.server,
            generation: ask.generation,
            listing: Some(listing()),
            collections: vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")],
            ..Default::default()
        }
    };
    // Off and on again while the job is out.
    let job = stale(&mut s);
    s.run("account.davOff", &json!({"id": id})).unwrap();
    s.run("account.davSet", &homes).unwrap();
    assert!(s.run("sync.applyDav", &json!({"result": job})).is_err());
    assert!(titles(&s).is_empty() && !s.mailbox.calendars.iter().any(|c| c.origin.account == id));
    // To another server and back.
    let job = stale(&mut s);
    s.run("account.davSet", &json!({"id": id, "username": "grace"})).unwrap();
    s.run("account.davSet", &json!({"id": id, "username": ""})).unwrap();
    assert_eq!(job.server, server_of(&s, id), "the same settings again");
    assert!(s.run("sync.applyDav", &json!({"result": job})).is_err());
    // One asked for now is taken in.
    let job = stale(&mut s);
    s.run("sync.applyDav", &json!({"result": job})).unwrap();
    assert_eq!(titles(&s), vec!["A"]);
}

#[test]
fn r6_format_characters_are_stripped_and_every_text_is_capped() {
    let (mut s, id) = session();
    let categories: Vec<String> = (0..80).map(|i| format!("c{i}{}", "k".repeat(600))).collect();
    let doc = format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:{}\u{202e}u\r\nDTSTART:20261102T100000Z\r\nSUMMARY:Pay\u{202e}fdp.exe\r\nLOCATION:Room\u{200b} 1\r\nDESCRIPTION:Note\u{2066}d\r\nCATEGORIES:{}\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
        "u".repeat(200),
        categories.join(",")
    );
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &doc)], true, true, "")]);
    let e = s.mailbox.events.values().find(|e| e.origin.account == id).unwrap();
    for text in [&e.title, &e.location, &e.description, &e.uid] {
        assert!(!text.chars().any(mailcraft_names::is_format), "{text:?}");
    }
    assert_eq!(e.title, "Payfdp.exe");
    assert!(e.uid.chars().count() <= mailcraft_model::remote::MAX_KEY);
    assert!(e.categories.len() <= 50 && e.categories.iter().all(|c| c.chars().count() <= 500), "{}", e.categories.len());
}

#[test]
fn r6_a_new_version_that_could_not_be_read_is_named_by_its_new_etag_so_it_is_not_fetched_again() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"2\"", "not a calendar")], false, true, "")]);
    assert_eq!(titles(&s), vec!["A"], "what is here stays");
    let ask = s.run("sync.davRequest", &json!({})).unwrap();
    assert_eq!(ask["ask"]["collections"][0]["known"], json!([{"href": format!("{COLLECTION}a.ics"), "etag": "\"2\""}]));
}

#[test]
fn r6_a_calendar_the_mailbox_has_no_room_for_is_never_read_and_that_is_said() {
    let (mut s, id) = session();
    while s.mailbox.calendars.len() < 200 {
        let cid = s.mailbox.alloc_id();
        s.mailbox.calendars.push(mailcraft_model::Calendar { id: cid, name: format!("Mine {cid}"), ..Default::default() });
    }
    let said = apply(&mut s, id, Some(listing()), vec![]);
    assert_eq!(said["problem"], "full");
    assert!(!s.mailbox.calendars.iter().any(|c| c.origin.account == id));
    let ask = s.run("sync.davRequest", &json!({})).unwrap();
    assert_eq!((ask["ask"]["collections"].clone(), ask["ask"]["noRoom"].clone()), (json!([]), json!(true)), "nothing to read, and none to find");
}

#[test]
fn r6_a_calendar_no_longer_listed_and_a_whole_listing_keep_what_is_not_the_servers() {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
    // Something in the calendar without an address of the server's.
    let own = held(&mut s, id, "", String::new());
    s.mailbox.event_mut(own).unwrap().title = "Mine".into();
    apply(&mut s, id, None, vec![read(vec![], true, true, "")]);
    assert_eq!(titles(&s), vec!["Mine"], "a whole listing of the collection takes only what the server gave");
    let mut empty = listing();
    empty.calendars.clear();
    apply(&mut s, id, Some(empty), vec![]);
    assert_eq!(titles(&s), vec!["Mine"]);
    let calendar = s.mailbox.event(own).unwrap().calendar;
    let c = s.mailbox.calendar(calendar).unwrap();
    assert_eq!((c.origin.account, c.origin.id.as_str()), (0, ""), "the calendar stays, as the mailbox's own");
}

#[test]
fn r7_a_calendars_name_loses_its_format_characters() {
    let (mut s, id) = session();
    let mut named = listing();
    named.calendars[0].name = format!("Pay\u{202e}fdp.exe{}", "x".repeat(2_000));
    apply(&mut s, id, Some(named), vec![]);
    let c = s.mailbox.calendars.iter().find(|c| c.origin.account == id).unwrap();
    assert!(c.name.starts_with("Payfdp.exe") && !c.name.chars().any(mailcraft_names::is_format), "{:?}", c.name);
    assert!(c.name.chars().count() <= mailcraft_model::MAX_NAME);
    let state = &s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0];
    assert!(!state.name.chars().any(mailcraft_names::is_format));
}

#[test]
fn r7_a_whole_listing_that_empties_a_collection_keeps_no_token_so_the_next_run_looks_again() {
    let (mut s, id) = session();
    apply(
        &mut s,
        id,
        Some(listing()),
        vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A")), change("b.ics", "\"2\"", &event("b", 3, "B"))], true, true, "tok-1")],
    );
    let state = |s: &Session| {
        let c = &s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0];
        (c.sync_token.clone(), c.ctag.clone())
    };
    // A whole listing with nothing in it: believed, but the token and change tag stay.
    let mut empty = read(vec![], true, true, "tok-2");
    empty.ctag = "ctag-2".into();
    let said = apply(&mut s, id, None, vec![empty.clone()]);
    assert_eq!(said["removed"], 2);
    assert!(titles(&s).is_empty());
    assert_eq!(state(&s), ("tok-1".to_string(), "ctag-1".to_string()));
    // Said again at the next run: now nothing is held, and they are kept.
    apply(&mut s, id, None, vec![empty]);
    assert_eq!(state(&s), ("tok-2".to_string(), "ctag-2".to_string()));
}

// ----- New events up to the server (#209 D6) -----

/// The session with its calendar listed, writable, and an appointment made in it: the session,
/// the account, the calendar and the event.
fn made() -> (Session, Id, Id, Id) {
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![], true, true, "t1")]);
    let cal = s.mailbox.calendars.iter().find(|c| c.origin.id == COLLECTION).unwrap().id;
    let r = s.run("calendar.new", &json!({"title": "Zahnarzt", "start": "2026-11-20T10:00", "end": "2026-11-20T11:00", "calendar": cal})).unwrap();
    let event = r["id"].as_u64().unwrap();
    (s, id, cal, event)
}

fn creates(s: &mut Session, id: Id) -> Vec<mailcraft_model::DavCreate> {
    serde_json::from_value::<mailcraft_model::DavAsk>(s.run("sync.davRequest", &json!({"account": id})).unwrap()["ask"].clone()).unwrap().creates
}

fn answered(s: &mut Session, id: Id, created: Vec<mailcraft_model::DavCreated>) -> Value {
    let server = server_of(s, id);
    let download = DavDownload { account: id, email: "ada@example.org".into(), server, created, ..Default::default() };
    s.run("sync.applyDav", &json!({"result": download})).unwrap()
}

fn answer(event: Id, name: &str, outcome: mailcraft_model::DavPut) -> mailcraft_model::DavCreated {
    mailcraft_model::DavCreated { event, href: format!("{COLLECTION}{name}.ics"), etag: "\"e1\"".into(), outcome }
}

#[test]
fn an_appointment_made_in_a_writable_server_calendar_goes_up_and_becomes_the_servers() {
    let (mut s, id, cal, event) = made();
    assert_eq!(s.mailbox.event(event).unwrap().calendar, cal);
    let up = creates(&mut s, id);
    assert_eq!(up.len(), 1);
    assert_eq!((up[0].event, up[0].collection.as_str()), (event, COLLECTION));
    assert!(up[0].body.contains("SUMMARY:Zahnarzt") && up[0].body.contains(&format!("UID:{}", up[0].name)), "{}", up[0].body);
    // Not now: it waits, and is asked again.
    answered(&mut s, id, vec![answer(event, &up[0].name, mailcraft_model::DavPut::NotNow)]);
    assert_eq!(creates(&mut s, id).len(), 1);
    // Made: the server's from now on, under its address, and nothing waits. (Without an ETag:
    // the next read brings the server's document, which a change is written into.)
    let r = answered(&mut s, id, vec![answer(event, &up[0].name, mailcraft_model::DavPut::Created)]);
    assert_eq!(r["sent"], 1);
    let e = s.mailbox.event(event).unwrap();
    assert_eq!((e.origin.id.as_str(), e.origin.change_key.as_str()), (format!("{COLLECTION}{}.ics", up[0].name).as_str(), ""));
    assert!(creates(&mut s, id).is_empty());
    // What the server has can have its title changed from here now (D6, the next step's tests).
    assert!(s.run("calendar.edit", &json!({"id": event, "title": "Anders"})).is_ok());
}

#[test]
fn a_refused_appointment_is_kept_on_this_computer_and_an_answer_for_elsewhere_is_not_taken() {
    let (mut s, id, cal, event) = made();
    let name = creates(&mut s, id)[0].name.clone();
    // An address outside its calendar proves nothing.
    let mut off = answer(event, &name, mailcraft_model::DavPut::Created);
    off.href = "https://dav.example.org/cal/ada/other/x.ics".into();
    answered(&mut s, id, vec![off]);
    assert!(s.mailbox.event(event).unwrap().origin.id.is_empty());
    let r = answered(&mut s, id, vec![answer(event, &name, mailcraft_model::DavPut::Refused)]);
    assert_eq!(r["refused"], json!(["Zahnarzt"]));
    let e = s.mailbox.event(event).unwrap();
    assert_ne!(e.calendar, cal, "kept in a calendar on this computer");
    assert_eq!(e.origin.account, 0);
    assert!(creates(&mut s, id).is_empty());
}

#[test]
fn meetings_and_changes_to_the_servers_events_stay_refused() {
    let (mut s, id, cal, _) = made();
    let meeting = s.run(
        "calendar.new",
        &json!({"title": "Treffen", "start": "2026-11-21T10:00", "end": "2026-11-21T11:00", "calendar": cal, "attendees": "bo@example.org", "send": true}),
    );
    assert!(meeting.is_err());
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"1\"", &event("a", 22, "Vom Server"))], false, true, "t2")]);
    let theirs = s.mailbox.events.values().find(|e| e.title == "Vom Server").unwrap().id;
    // (How it shows, which isn't written to the server from here, stays refused.)
    assert!(s.run("calendar.showAs", &json!({"id": theirs, "value": "free"})).is_err());
    // A read-only calendar of the server takes nothing new either.
    let mut ro = listing();
    ro.calendars[0].read_only = true;
    apply(&mut s, id, Some(ro), vec![]);
    let said = "The calendar \"Work\" on the calendar server can only be read: the server doesn't let this account change it.";
    let new = s.run("calendar.new", &json!({"title": "Nein", "start": "2026-11-23T10:00", "end": "2026-11-23T11:00", "calendar": cal}));
    assert_eq!(new.unwrap_err().to_string(), said);
    // Nor a change or a deletion of what it has.
    assert_eq!(s.run("calendar.edit", &json!({"id": theirs, "title": "Nein"})).unwrap_err().to_string(), said);
    assert_eq!(s.run("calendar.delete", &json!({"id": theirs})).unwrap_err().to_string(), said);
}

#[test]
fn an_unsent_appointment_stays_the_owners_when_the_server_is_put_away() {
    let (mut s, id, _, event) = made();
    s.run("account.davOff", &json!({"id": id})).unwrap();
    let e = s.mailbox.event(event).expect("still here");
    assert_eq!(e.origin.account, 0);
    assert!(!s.mailbox.event_changes.iter().any(|c| c.event == event));
}

/// A folder of its own for a session's mailbox file, so that the documents its calendar servers
/// send are kept (#209 D6): taken away when the test is done with it.
struct Kept(std::path::PathBuf);
impl Drop for Kept {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn kept(s: &mut Session) -> Kept {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("mc-dav-kept-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    s.path = Some(dir.join("mailbox.mailcraft"));
    Kept(dir)
}

/// A server event in a writable calendar, read in with its document kept: the session, the
/// account, the event, and the folder that keeps it.
fn theirs() -> (Session, Id, Id, Kept) {
    let (mut s, id) = session();
    let folder = kept(&mut s);
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"7\"", &event("a", 22, "Vom Server"))], true, true, "t1")]);
    let e = s.mailbox.events.values().find(|e| e.title == "Vom Server").unwrap().id;
    (s, id, e, folder)
}

fn deletes(s: &mut Session, id: Id) -> Vec<mailcraft_model::DavDelete> {
    serde_json::from_value::<mailcraft_model::DavAsk>(s.run("sync.davRequest", &json!({"account": id})).unwrap()["ask"].clone()).unwrap().deletes
}

fn gone_answer(s: &mut Session, id: Id, outcome: mailcraft_model::DavGone) -> Value {
    let server = server_of(s, id);
    let deleted = vec![mailcraft_model::DavDeleted { href: format!("{COLLECTION}a.ics"), outcome }];
    let download = DavDownload { account: id, email: "ada@example.org".into(), server, deleted, ..Default::default() };
    s.run("sync.applyDav", &json!({"result": download})).unwrap()
}

#[test]
fn deleting_a_servers_event_goes_up_only_while_it_is_as_read_and_a_read_meanwhile_brings_nothing_back() {
    let (mut s, id, e, _kept) = theirs();
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    assert!(s.mailbox.event(e).is_none());
    let up = deletes(&mut s, id);
    assert_eq!(up.len(), 1);
    assert_eq!((up[0].href.as_str(), up[0].etag.as_str()), (format!("{COLLECTION}a.ics").as_str(), "\"7\""));
    // A read while it waits brings nothing back.
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"7\"", &event("a", 22, "Vom Server"))], false, true, "t2")]);
    assert!(!titles(&s).contains(&"Vom Server".to_string()));
    // Not now: still waits. Deleted: nothing waits any more.
    gone_answer(&mut s, id, mailcraft_model::DavGone::NotNow);
    assert_eq!(deletes(&mut s, id).len(), 1);
    gone_answer(&mut s, id, mailcraft_model::DavGone::Deleted);
    assert!(deletes(&mut s, id).is_empty());
}

#[test]
fn a_deletion_the_server_kept_is_given_up_and_the_calendar_is_read_whole_again() {
    let (mut s, id, e, _kept) = theirs();
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    let r = gone_answer(&mut s, id, mailcraft_model::DavGone::Changed);
    assert_eq!(r["kept"], json!(["Vom Server"]));
    assert!(deletes(&mut s, id).is_empty());
    let ask = serde_json::from_value::<mailcraft_model::DavAsk>(s.run("sync.davRequest", &json!({"account": id})).unwrap()["ask"].clone()).unwrap();
    let collection = ask.collections.iter().find(|c| c.href == COLLECTION).unwrap();
    assert!(collection.sync_token.is_empty() && collection.ctag.is_empty(), "read whole, so the event comes back");
}

#[test]
fn one_day_of_a_series_or_a_meeting_on_the_server_is_not_deleted_from_here() {
    let (mut s, id, _, _kept) = theirs();
    let series = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:s\r\nDTSTART:20261123T100000Z\r\nDTEND:20261123T110000Z\r\nRRULE:FREQ=DAILY;COUNT=5\r\nSUMMARY:Serie\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    apply(&mut s, id, None, vec![read(vec![change("s.ics", "\"8\"", series)], false, true, "t3")]);
    let serie = s.mailbox.events.values().find(|e| e.title == "Serie").unwrap().id;
    assert!(s.run("calendar.delete", &json!({"id": serie, "occurrence": "2026-11-24"})).is_err());
    assert!(deletes(&mut s, id).is_empty());
    // Nor the selected day, without naming it.
    (s.sel.event, s.sel.event_day) = (Some(serie), mailcraft_model::time::Date::parse_iso("2026-11-24"));
    assert!(s.run("calendar.delete", &json!({"id": serie, "scope": "occurrence"})).is_err());
    assert!(s.mailbox.event_changes.is_empty() && s.mailbox.event(serie).unwrap().exceptions.is_empty());
    // Nor is the series changed from here yet.
    assert!(s.run("calendar.edit", &json!({"id": serie, "title": "Anders"})).is_err());
}

/// A server event with what MailCraft doesn't read, in a writable calendar, read in with a
/// mailbox file (so its document is kept): the session, the account, the event and the folder.
fn theirs_kept(tag: &str) -> (Session, Id, Id, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("mc-dav-edit-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (mut s, id) = session();
    s.path = Some(dir.join("mailbox.mailcraft"));
    let doc = event("a", 22, "Vom Server").replace("END:VEVENT", "X-APPLE-TRAVEL-ADVISORY-BEHAVIOR:AUTOMATIC\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:Erinnerung\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\nEND:VEVENT");
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"7\"", &doc)], true, true, "t1")]);
    let e = s.mailbox.events.values().find(|e| e.title == "Vom Server").unwrap().id;
    (s, id, e, dir)
}

fn updates(s: &mut Session, id: Id) -> Vec<mailcraft_model::DavUpdate> {
    serde_json::from_value::<mailcraft_model::DavAsk>(s.run("sync.davRequest", &json!({"account": id})).unwrap()["ask"].clone()).unwrap().updates
}

fn update_answer(s: &mut Session, id: Id, outcome: mailcraft_model::DavPutOver) -> Value {
    let server = server_of(s, id);
    let updated = vec![mailcraft_model::DavUpdated { href: format!("{COLLECTION}a.ics"), outcome }];
    let download = DavDownload { account: id, email: "ada@example.org".into(), server, updated, ..Default::default() };
    s.run("sync.applyDav", &json!({"result": download})).unwrap()
}

#[test]
fn a_changed_title_and_place_go_up_in_the_servers_own_document_and_nothing_else_is_lost() {
    let (mut s, id, e, dir) = theirs_kept("up");
    s.run("calendar.edit", &json!({"id": e, "title": "Geändert", "location": "Raum 2"})).unwrap();
    let up = updates(&mut s, id);
    assert_eq!(up.len(), 1);
    assert_eq!((up[0].href.as_str(), up[0].etag.as_str()), (format!("{COLLECTION}a.ics").as_str(), "\"7\""));
    let body = &up[0].body;
    for kept in ["X-APPLE-TRAVEL-ADVISORY-BEHAVIOR:AUTOMATIC", "BEGIN:VALARM", "DESCRIPTION:Erinnerung", "UID:a"] {
        assert!(body.contains(kept), "{kept} kept:\n{body}");
    }
    assert!(body.contains("SUMMARY:Geändert") && body.contains("LOCATION:Raum 2") && !body.contains("SUMMARY:Vom Server"));
    // Taken: nothing waits, and the ETag it was read with is the server's no longer: the next
    // read brings the document with the new one.
    update_answer(&mut s, id, mailcraft_model::DavPutOver::Done);
    assert!(updates(&mut s, id).is_empty());
    assert_eq!(s.mailbox.event(e).unwrap().origin.change_key, "");
    // Changed again before that read: it waits for it, and goes with the ETag it brings, since
    // the server has what the change was made on.
    s.run("calendar.edit", &json!({"id": e, "title": "Noch einmal"})).unwrap();
    assert!(updates(&mut s, id).is_empty(), "no ETag to put it over yet");
    let theirs = body.clone();
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &theirs)], false, true, "t2")]);
    let up = updates(&mut s, id);
    assert_eq!(up.len(), 1);
    assert_eq!(up[0].etag, "\"8\"");
    assert!(up[0].body.contains("SUMMARY:Noch einmal") && up[0].body.contains("X-APPLE-TRAVEL-ADVISORY-BEHAVIOR:AUTOMATIC"), "{}", up[0].body);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_appointment_made_here_can_be_changed_once_the_server_has_it() {
    let dir = std::env::temp_dir().join(format!("mc-dav-made-edit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (mut s, id, _, event) = made();
    s.path = Some(dir.join("mailbox.mailcraft"));
    let up = creates(&mut s, id);
    answered(&mut s, id, vec![answer(event, &up[0].name, mailcraft_model::DavPut::Created)]);
    // Changed before the server's document was read: it waits for it.
    s.run("calendar.edit", &json!({"id": event, "title": "Zahnarzt, verschoben"})).unwrap();
    assert!(updates(&mut s, id).is_empty());
    // The read brings what was put (the server has what the change was made on): it goes up.
    let name = format!("{}.ics", up[0].name);
    apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &up[0].body)], false, true, "t2")]);
    let changes = updates(&mut s, id);
    assert_eq!(changes.len(), 1, "the change isn't stuck");
    assert_eq!((changes[0].href.as_str(), changes[0].etag.as_str()), (format!("{COLLECTION}{name}").as_str(), "\"e2\""));
    assert!(changes[0].body.contains("SUMMARY:Zahnarzt\\, verschoben"), "{}", changes[0].body);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_change_the_server_had_changed_meanwhile_is_not_put_over_it() {
    let (mut s, id, e, dir) = theirs_kept("theirs-moved");
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    // The server's has changed since (another title): the change keeps the old ETag, so the
    // server answers 412 rather than having its change overwritten.
    let other = event("a", 22, "Am Telefon geändert");
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"9\"", &other)], false, true, "t2")]);
    let up = updates(&mut s, id);
    assert_eq!(up[0].etag, "\"7\"");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn what_the_server_kept_of_a_change_or_a_deletion_is_read_whole_again_even_when_the_same_run_read_more() {
    use mailcraft_model::{DavGone, DavPutOver};
    for kept in ["change", "deletion"] {
        let (mut s, id, e, dir) = theirs_kept(&format!("reread-{kept}"));
        if kept == "change" {
            s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
        } else {
            s.run("calendar.delete", &json!({"id": e})).unwrap();
        }
        let href = format!("{COLLECTION}a.ics");
        let mut download = DavDownload { account: id, email: "ada@example.org".into(), server: server_of(&s, id), ..Default::default() };
        if kept == "change" {
            download.updated = vec![mailcraft_model::DavUpdated { href, outcome: DavPutOver::Conflict }];
        } else {
            download.deleted = vec![mailcraft_model::DavDeleted { href, outcome: DavGone::Refused }];
        }
        // The same run read another of the calendar's events, and the server gave a new token.
        download.collections = vec![read(vec![change("b.ics", "\"1\"", &event("b", 23, "B"))], false, true, "t2")];
        s.run("sync.applyDav", &json!({"result": download})).unwrap();
        let c = &s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0];
        assert!(c.sync_token.is_empty() && c.ctag.is_empty(), "{kept}: read whole at the next run");
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn a_change_the_server_refused_is_put_back_and_one_changed_there_waits_for_the_read() {
    let (mut s, id, e, dir) = theirs_kept("back");
    s.run("calendar.edit", &json!({"id": e, "title": "Geändert"})).unwrap();
    let r = update_answer(&mut s, id, mailcraft_model::DavPutOver::Refused);
    assert_eq!(r["kept"], json!(["Vom Server"]));
    assert_eq!(s.mailbox.event(e).unwrap().title, "Vom Server", "the server kept what it had");
    s.run("calendar.edit", &json!({"id": e, "title": "Nochmal"})).unwrap();
    update_answer(&mut s, id, mailcraft_model::DavPutOver::Conflict);
    assert!(updates(&mut s, id).is_empty());
    // The read that follows brings the server's version over it.
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"9\"", &event("a", 22, "Von dort"))], false, true, "t2")]);
    assert_eq!(s.mailbox.event(e).unwrap().title, "Von dort");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn what_mailcraft_knows_of_a_servers_event_changes_from_here_and_the_rest_is_refused() {
    let (mut s, id, e, dir) = theirs_kept("only");
    let before = s.mailbox.event(e).unwrap().clone();
    assert!(s.run("calendar.showAs", &json!({"id": e, "value": "free"})).is_err());
    assert_eq!(s.mailbox.event(e).unwrap(), &before, "a refused change leaves it as it was");
    assert!(s.run("calendar.move", &json!({"id": e, "start": "2026-11-22T14:00"})).is_ok(), "its time may move");
    s.run("calendar.reminder", &json!({"id": e, "minutes": 30})).unwrap();
    s.run("calendar.edit", &json!({"id": e, "categories": ["Arbeit"], "private": true})).unwrap();
    let up = updates(&mut s, id);
    let body = &up[0].body;
    for now in ["TRIGGER:-PT30M", "CATEGORIES:Arbeit", "CLASS:PRIVATE", "X-APPLE-TRAVEL-ADVISORY-BEHAVIOR:AUTOMATIC"] {
        assert!(body.contains(now), "{now}:\n{body}");
    }
    assert!(!body.contains("TRIGGER:-PT15M") && body.matches("BEGIN:VALARM").count() == 1, "the new reminder instead of the old:\n{body}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_batch_deletes_a_calendar_servers_events_as_one_delete_does_and_refuses_a_meeting_among_them() {
    use mailcraft_model::remote::EventChangeKind;
    let (mut s, id) = session();
    let _kept = kept(&mut s);
    let docs = vec![change("a.ics", "\"1\"", &event("a", 2, "A")), change("b.ics", "\"1\"", &event("b", 3, "B"))];
    apply(&mut s, id, Some(listing()), vec![read(docs, true, true, "t1")]);
    let of = |s: &Session, title: &str| s.mailbox.events.values().find(|e| e.title == title).unwrap().id;
    let (a, b) = (of(&s, "A"), of(&s, "B"));
    // A meeting among them, even with the yes to tell those invited: nothing is deleted.
    let invited = mailcraft_model::Address::new("Bo", "bo@example.org");
    s.mailbox.event_mut(b).unwrap().attendees.push(mailcraft_model::Attendee { address: invited, ..Default::default() });
    let refused = s.run("calendar.delete", &json!({"items": [{"id": a}, {"id": b}], "send": true})).unwrap_err().to_string();
    // (A batch asks what a change asks: a meeting or a series of a calendar server's stays.)
    assert!(refused.contains("meeting on a calendar server"), "{refused}");
    assert_eq!(titles(&s).len(), 2);
    assert!(s.mailbox.event_changes.is_empty());
    // Without it, each goes up as a deletion.
    s.mailbox.event_mut(b).unwrap().attendees.clear();
    s.run("calendar.delete", &json!({"items": [{"id": a}, {"id": b}]})).unwrap();
    assert!(titles(&s).is_empty());
    let deletes = s.mailbox.event_changes.iter().filter(|c| c.kind == EventChangeKind::Delete && c.account == id).count();
    assert_eq!(deletes, 2);
}

#[test]
fn a_change_made_while_the_appointment_was_on_its_way_up_goes_up_after_it() {
    let dir = std::env::temp_dir().join(format!("mc-dav-while-out-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (mut s, id, _, event) = made();
    s.path = Some(dir.join("mailbox.mailcraft"));
    // Made, and on its way; changed meanwhile.
    let up = creates(&mut s, id);
    s.run("calendar.edit", &json!({"id": event, "title": "Unterwegs geändert"})).unwrap();
    answered(&mut s, id, vec![answer(event, &up[0].name, mailcraft_model::DavPut::Created)]);
    assert_eq!(s.mailbox.event(event).unwrap().title, "Unterwegs geändert", "the change here stays");
    // The server has what was sent: the change goes over it once the read gives its ETag.
    let name = format!("{}.ics", up[0].name);
    apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &up[0].body)], false, true, "t2")]);
    assert_eq!(s.mailbox.event(event).unwrap().title, "Unterwegs geändert", "not overwritten by the server's older version");
    let changes = updates(&mut s, id);
    assert_eq!(changes.len(), 1);
    assert!(changes[0].body.contains("SUMMARY:Unterwegs geändert") && changes[0].etag == "\"e2\"", "{changes:?}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_change_made_while_the_last_one_was_on_its_way_goes_up_after_it() {
    let (mut s, id, e, dir) = theirs_kept("while-out");
    s.run("calendar.edit", &json!({"id": e, "title": "Erste"})).unwrap();
    let sent = updates(&mut s, id);
    s.run("calendar.edit", &json!({"id": e, "title": "Zweite"})).unwrap();
    update_answer(&mut s, id, mailcraft_model::DavPutOver::Done);
    // The second waits, over what the server took.
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &sent[0].body)], false, true, "t2")]);
    assert_eq!(s.mailbox.event(e).unwrap().title, "Zweite");
    let up = updates(&mut s, id);
    assert_eq!(up.len(), 1);
    assert!(up[0].body.contains("SUMMARY:Zweite") && up[0].etag == "\"8\"", "{up:?}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_appointment_deleted_before_the_server_document_was_read_is_deleted_there_once_it_is() {
    let (mut s, id, _, event) = made();
    let up = creates(&mut s, id);
    answered(&mut s, id, vec![answer(event, &up[0].name, mailcraft_model::DavPut::Created)]);
    s.run("calendar.delete", &json!({"id": event})).unwrap();
    assert!(deletes(&mut s, id).is_empty(), "no ETag to delete it over yet");
    // The read brings what was put: the deletion goes with its ETag, and it doesn't come back.
    let name = format!("{}.ics", up[0].name);
    apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &up[0].body)], false, true, "t2")]);
    assert!(titles(&s).is_empty());
    let gone = deletes(&mut s, id);
    assert_eq!((gone.len(), gone.first().map(|d| d.etag.as_str())), (1, Some("\"e2\"")));
}

#[test]
fn what_waits_without_an_etag_for_a_document_the_server_changed_is_given_up_and_the_servers_is_shown() {
    for what in ["change", "deletion"] {
        let (mut s, id, _, event) = made();
        let up = creates(&mut s, id);
        answered(&mut s, id, vec![answer(event, &up[0].name, mailcraft_model::DavPut::Created)]);
        if what == "change" {
            s.run("calendar.edit", &json!({"id": event, "title": "Meins"})).unwrap();
        } else {
            s.run("calendar.delete", &json!({"id": event})).unwrap();
        }
        // The server wrote it otherwise (another title) before the first read.
        let name = format!("{}.ics", up[0].name);
        let theirs = up[0].body.replace("SUMMARY:Zahnarzt", "SUMMARY:Am Telefon");
        let said = apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &theirs)], false, true, "t2")]);
        assert!(s.mailbox.event_changes.iter().all(|c| c.account != id), "{what}: nothing waits");
        assert_eq!(titles(&s), vec!["Am Telefon"], "{what}: the server's is shown");
        assert!(said.to_string().contains("Zahnarzt") || said.to_string().contains("Meins"), "{what}: the owner is told: {said}");
    }
}

#[test]
fn a_moved_appointment_keeps_the_text_its_server_has() {
    let (mut s, id) = session();
    let dir = std::env::temp_dir().join(format!("mc-dav-text-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    s.path = Some(dir.join("mailbox.mailcraft"));
    // (Read in without the joiner, which a description here doesn't keep.)
    let doc = event("a", 22, "Start").replace("SUMMARY", "DESCRIPTION:می\u{200c}خواهم\r\nSUMMARY");
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"7\"", &doc)], true, true, "t1")]);
    let e = s.mailbox.events.values().next().unwrap().id;
    s.run("calendar.move", &json!({"id": e, "start": "2026-11-23T09:00"})).unwrap();
    let up = updates(&mut s, id);
    assert_eq!(up.len(), 1);
    assert!(up[0].body.contains("DESCRIPTION:می\u{200c}خواهم") && !up[0].body.contains("20261122T100000Z"), "{}", up[0].body);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn what_was_settled_with_the_server_is_not_undone_here_alone() {
    use mailcraft_model::{DavGone, DavPut, DavPutOver};
    let (mut s, id, _, event) = made();
    assert!(s.can_undo());
    let up = creates(&mut s, id);
    answered(&mut s, id, vec![answer(event, &up[0].name, DavPut::NotNow)]);
    assert!(s.can_undo(), "not settled yet");
    answered(&mut s, id, vec![answer(event, &up[0].name, DavPut::Created)]);
    assert!(!s.can_undo());
    for outcome in [DavPutOver::Done, DavPutOver::Conflict, DavPutOver::Refused] {
        let (mut s, id, e, dir) = theirs_kept("settled");
        s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
        assert_eq!(updates(&mut s, id).len(), 1);
        update_answer(&mut s, id, outcome);
        assert!(!s.can_undo() && !s.can_redo(), "{outcome:?}");
        let _ = std::fs::remove_dir_all(dir);
    }
    for outcome in [DavGone::Deleted, DavGone::Changed] {
        let (mut s, id, e, _kept) = theirs();
        s.run("calendar.delete", &json!({"id": e})).unwrap();
        assert_eq!(deletes(&mut s, id).len(), 1);
        gone_answer(&mut s, id, outcome);
        assert!(!s.can_undo(), "{outcome:?}");
    }
}

#[test]
fn an_appointment_taken_back_while_it_was_on_its_way_is_deleted_on_the_server() {
    use mailcraft_model::DavPut;
    for how in ["undo", "delete"] {
        let (mut s, id, _, event) = made();
        let up = creates(&mut s, id);
        if how == "undo" {
            assert!(s.undo());
        } else {
            s.run("calendar.delete", &json!({"id": event})).unwrap();
        }
        // An address elsewhere is not taken for it; the one it went to is, once.
        answered(
            &mut s,
            id,
            vec![mailcraft_model::DavCreated { href: "https://elsewhere.example/x.ics".into(), ..answer(event, "x", DavPut::Created) }],
        );
        // Deleted, it leaves a deletion for where it would go there (its put may have been made);
        // undone, nothing.
        assert_eq!(s.mailbox.event_changes.len(), usize::from(how == "delete"), "{how}");
        for _ in 0..2 {
            answered(&mut s, id, vec![answer(event, &up[0].name, DavPut::Created)]);
            assert_eq!(s.mailbox.event_changes.len(), 1, "{how}");
        }
        assert!(deletes(&mut s, id).is_empty(), "{how}: no ETag yet");
        let name = format!("{}.ics", up[0].name);
        apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &up[0].body)], false, true, "t2")]);
        assert!(titles(&s).is_empty(), "{how}: it doesn't come back");
        let gone = deletes(&mut s, id);
        assert_eq!((gone.len(), gone.first().map(|d| d.etag.as_str())), (1, Some("\"e2\"")), "{how}");
    }
}

#[test]
fn a_change_taken_back_while_it_was_on_its_way_is_taken_back_on_the_server() {
    use mailcraft_model::DavPutOver;
    for how in ["undo", "delete"] {
        let (mut s, id, e, dir) = theirs_kept(&format!("taken-back-{how}"));
        s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
        let sent = updates(&mut s, id);
        if how == "undo" {
            assert!(s.undo());
        } else {
            s.run("calendar.delete", &json!({"id": e})).unwrap();
        }
        update_answer(&mut s, id, DavPutOver::Done);
        assert!(deletes(&mut s, id).is_empty() && updates(&mut s, id).is_empty(), "{how}: not with the old ETag");
        apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &sent[0].body)], false, true, "t2")]);
        if how == "undo" {
            let up = updates(&mut s, id);
            assert!(up.len() == 1 && up[0].etag == "\"8\"" && up[0].body.contains("SUMMARY:Vom Server"), "{up:?}");
            assert_eq!(titles(&s), ["Vom Server"]);
        } else {
            let gone = deletes(&mut s, id);
            assert!(gone.len() == 1 && gone[0].etag == "\"8\"" && titles(&s).is_empty(), "{gone:?}");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn a_deletion_undone_while_it_was_on_its_way_loses_nothing() {
    use mailcraft_model::DavGone;
    // An appointment is made anew on the server.
    let (mut s, id, e, _kept) = theirs();
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    assert_eq!(deletes(&mut s, id).len(), 1);
    assert!(s.undo());
    gone_answer(&mut s, id, DavGone::Deleted);
    // A read that says the old resource is gone takes nothing away.
    apply(&mut s, id, None, vec![read(vec![gone("a.ics")], false, true, "t2")]);
    assert_eq!(titles(&s), ["Vom Server"]);
    let up = creates(&mut s, id);
    assert!(up.len() == 1 && up[0].body.contains("SUMMARY:Vom Server"), "{up:?}");
    // A series is kept in a calendar on this computer, and that is said.
    let (mut s, id) = session();
    let _kept = kept(&mut s);
    let series = event("a", 22, "Serie").replace("SUMMARY", "RRULE:FREQ=DAILY;COUNT=5\r\nSUMMARY");
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"7\"", &series)], true, true, "t1")]);
    let e = s.mailbox.events.values().next().unwrap().id;
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    assert_eq!(deletes(&mut s, id).len(), 1);
    assert!(s.undo());
    let said = gone_answer(&mut s, id, DavGone::Deleted);
    assert_eq!(said["refused"], json!(["Serie"]));
    apply(&mut s, id, None, vec![read(vec![], true, true, "t2")]);
    let kept = s.mailbox.event(e).unwrap();
    assert!(kept.origin == mailcraft_model::Origin::default() && kept.recurrence.is_some());
    assert!(creates(&mut s, id).is_empty());
}

/// An account edited to a kind that has no calendar server of its own loses its settings: what
/// the server gave stays whole as the mailbox's own, the owner's changes not sent yet in it
/// included, and nothing of it goes to any server, nor points at one nothing reads (#2280 review).
#[test]
fn an_edit_that_drops_the_server_keeps_what_it_gave_as_the_mailboxs_own() {
    for edit in [json!({"incoming": null, "outgoing": null}), json!({"kind": "microsoft"})] {
        let (mut s, id) = session();
        apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &event("a", 2, "A"))], true, true, "")]);
        let event = s.mailbox.events.values().find(|e| e.title == "A").map(|e| e.id).unwrap();
        s.mailbox.event_changes.push(mailcraft_model::remote::EventChange {
            account: id,
            event,
            remote: format!("{COLLECTION}a.ics"),
            ..Default::default()
        });
        s.dav_asked.insert(id, (1, 1));
        s.dav_seen.entry(id).or_default();
        assert!(s.dav_listed.contains_key(&id), "{edit}");
        let generation = s.dav_generation.get(&id).copied().unwrap_or(0);
        let mut params = edit.clone();
        params["id"] = json!(id);
        s.run("account.edit", &params).unwrap();
        assert!(s.mailbox.account(id).unwrap().dav.is_none(), "{edit}");
        // What was known of the server goes as when its settings are turned off (#2419).
        assert_ne!(s.dav_generation.get(&id).copied().unwrap_or(0), generation, "{edit}: a read under way is not taken in");
        assert!(!s.dav_listed.contains_key(&id) && !s.dav_asked.contains_key(&id) && !s.dav_seen.contains_key(&id), "{edit}");
        assert!(s.mailbox.event(event).is_some_and(|e| e.origin.is_local()), "{edit}: kept, as the mailbox's own");
        assert!(!s.mailbox.calendars.iter().any(|c| c.origin.id == COLLECTION), "{edit}");
        assert!(!s.mailbox.event_changes.iter().any(|c| c.event == event), "{edit}: nothing of it goes to a server");
    }
}

#[test]
fn a_change_made_while_a_create_was_out_survives_a_lost_answer_and_a_retry() {
    // made_first: the first put made it and its answer was lost, so the retry finds it there;
    // else the retry made it, and the title was set back meanwhile.
    for made_first in [true, false] {
        let dir = std::env::temp_dir().join(format!("mc-dav-snapshot-{made_first}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (mut s, id, _, event) = made();
        s.path = Some(dir.join("mailbox.mailcraft"));
        let up = creates(&mut s, id);
        answered(&mut s, id, vec![answer(event, &up[0].name, mailcraft_model::DavPut::NotNow)]);
        s.run("calendar.edit", &json!({"id": event, "title": "Unterwegs geändert"})).unwrap();
        let again = creates(&mut s, id);
        assert_eq!(again[0].name, up[0].name);
        let (outcome, theirs, want) = if made_first {
            (mailcraft_model::DavPut::Exists, &up[0].body, "Unterwegs geändert")
        } else {
            s.run("calendar.edit", &json!({"id": event, "title": "Zahnarzt"})).unwrap();
            (mailcraft_model::DavPut::Created, &again[0].body, "Zahnarzt")
        };
        answered(&mut s, id, vec![answer(event, &up[0].name, outcome)]);
        let name = format!("{}.ics", up[0].name);
        apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", theirs)], false, true, "t2")]);
        assert_eq!(s.mailbox.event(event).unwrap().title, want, "made_first={made_first}: the title here stays");
        let changes = updates(&mut s, id);
        assert_eq!(changes.len(), 1, "made_first={made_first}");
        assert!(changes[0].body.contains(&format!("SUMMARY:{want}")), "made_first={made_first}: {changes:?}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn what_waits_without_an_etag_for_a_resource_the_server_says_is_gone_is_settled() {
    for (what, listed) in [("change", false), ("change", true), ("deletion", false), ("deletion", true)] {
        let (mut s, id, _, event) = made();
        let up = creates(&mut s, id);
        answered(&mut s, id, vec![answer(event, &up[0].name, mailcraft_model::DavPut::Created)]);
        if what == "change" {
            s.run("calendar.edit", &json!({"id": event, "title": "Meins"})).unwrap();
        } else {
            s.run("calendar.delete", &json!({"id": event})).unwrap();
        }
        // Deleted elsewhere before the first read: the server's own word, or a whole listing without it.
        let name = format!("{}.ics", up[0].name);
        let said = if listed {
            apply(&mut s, id, None, vec![read(vec![], true, true, "t2")])
        } else {
            apply(&mut s, id, None, vec![read(vec![gone(&name)], false, true, "t2")])
        };
        assert!(s.mailbox.event_changes.iter().all(|c| c.account != id), "{what} listed={listed}: nothing waits");
        assert!(titles(&s).is_empty(), "{what} listed={listed}: it is gone here too");
        if what == "change" {
            assert!(
                said["kept"].to_string().contains("Zahnarzt") || said["kept"].to_string().contains("Meins"),
                "{what} listed={listed}: told: {said}"
            );
        }
    }
}

#[test]
fn a_series_or_a_meeting_never_reaches_a_calendar_server_from_here() {
    let (mut s, id, cal, event) = made();
    let series =
        s.run("calendar.new", &json!({"title": "Jede Woche", "start": "2026-11-21T10:00", "calendar": cal, "recurrence": {"freq": "weekly"}}));
    assert!(series.is_err(), "a new series");
    // One not sent yet doesn't become a meeting or a series by a change either.
    for change in [json!({"attendees": "bo@example.org", "send": true}), json!({"recurrence": {"freq": "weekly"}})] {
        let mut v = change.clone();
        v["id"] = json!(event);
        assert!(s.run("calendar.edit", &v).is_err(), "{change}");
        let up = creates(&mut s, id);
        assert!(up.len() == 1 && !up[0].body.contains("ATTENDEE") && !up[0].body.contains("RRULE"), "{change}: {}", up[0].body);
    }
}

/// The answer to a create was lost, and the mailbox was opened again before the retry: what the
/// first try sent is no longer known, so the next read shows whether the server has the event as
/// it is here. A change made in between is never taken back without the owner being told.
#[test]
fn a_create_found_there_after_the_mailbox_was_opened_again_is_checked_against_the_server() {
    for edited in [true, false] {
        let dir = std::env::temp_dir().join(format!("mc-dav-reopen-{edited}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (mut s, id, _, event) = made();
        s.path = Some(dir.join("mailbox.mailcraft"));
        let up = creates(&mut s, id);
        answered(&mut s, id, vec![answer(event, &up[0].name, mailcraft_model::DavPut::NotNow)]);
        if edited {
            s.run("calendar.edit", &json!({"id": event, "title": "Unterwegs geändert"})).unwrap();
        }
        // Opened again: what was sent is kept for one run only.
        s.dav_sent.clear();
        s.dav_first_sent.clear();
        let again = creates(&mut s, id);
        assert_eq!(again[0].name, up[0].name);
        answered(&mut s, id, vec![answer(event, &up[0].name, mailcraft_model::DavPut::Exists)]);
        let name = format!("{}.ics", up[0].name);
        let said = apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &up[0].body)], false, true, "t2")]);
        assert_eq!(said["kept"].to_string().contains("Unterwegs geändert"), edited, "edited={edited}: told: {said}");
        assert_eq!(titles(&s), ["Zahnarzt"], "edited={edited}: the server's version");
        assert!(updates(&mut s, id).is_empty(), "edited={edited}: nothing is left to send");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Switched off, a calendar server's calendar takes nothing from here: nothing would send it.
#[test]
fn switched_off_nothing_is_made_changed_or_deleted_for_a_calendar_server() {
    let (mut s, id, cal, _) = made();
    let (mut t, tid, e, _kept) = theirs();
    s.dav_writes = false;
    t.dav_writes = false;
    let before = s.mailbox.event_changes.len();
    assert!(s.run("calendar.new", &json!({"title": "Neu", "start": "2026-11-21T10:00", "end": "2026-11-21T11:00", "calendar": cal})).is_err());
    assert_eq!(s.mailbox.event_changes.len(), before, "nothing more waits for account {id}");
    assert!(t.run("calendar.edit", &json!({"id": e, "title": "Anders"})).is_err());
    assert!(t.run("calendar.delete", &json!({"id": e})).is_err());
    assert_eq!(titles(&t), ["Vom Server"]);
    assert!(t.mailbox.event_changes.iter().all(|c| c.account != tid));
    // Whatever rights a saved file gives the calendar.
    s.mailbox.calendars.iter_mut().find(|c| c.id == cal).unwrap().rights = mailcraft_model::Rights::Edit;
    assert!(s.run("calendar.new", &json!({"title": "Neu", "start": "2026-11-21T10:00", "end": "2026-11-21T11:00", "calendar": cal})).is_err());
    assert_eq!(s.mailbox.event_changes.len(), before);
}

/// A server's event whose document isn't kept here can't be changed or deleted from here (#209
/// D6): without a mailbox file, or once the document is let go of. With it, it can.
#[test]
fn a_servers_event_without_its_document_kept_is_not_changed_or_deleted_from_here() {
    let (mut s, id, e, dir) = theirs_kept("no-doc");
    let href = format!("{COLLECTION}a.ics");
    let file = s.path.clone().unwrap();
    s.path = None;
    let refused = s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap_err().to_string();
    assert!(refused.contains("isn't kept on this computer"), "{refused}");
    s.path = Some(file.clone());
    crate::dav_raw::drop_one(&file, id, &href);
    assert!(s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).is_err());
    assert!(s.mailbox.event_changes.is_empty() && titles(&s) == ["Vom Server"]);
    // Nor deleted: only its document tells whether it holds more than MailCraft shows.
    let refused = s.run("calendar.delete", &json!({"id": e})).unwrap_err().to_string();
    assert!(refused.contains("can't be deleted from here"), "{refused}");
    let refused = s.run("calendar.delete", &json!({"items": [{"id": e}]})).unwrap_err().to_string();
    assert!(refused.contains("can't be deleted from here"), "{refused}");
    assert!(s.mailbox.event_changes.is_empty() && titles(&s) == ["Vom Server"]);
    let _ = std::fs::remove_dir_all(dir);
}

/// A change waiting to go up whose document is let go of after it was made is given up at the
/// next taking-in, the owner told, and the calendar read whole again, which brings the server's
/// version and its document (#209 D6): it never waits for good, nor holds back the reads.
#[test]
fn a_change_whose_document_went_since_is_given_up_and_the_servers_version_read_again() {
    let (mut s, id, e, dir) = theirs_kept("doc-went");
    let href = format!("{COLLECTION}a.ics");
    let file = s.path.clone().unwrap();
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    assert_eq!(updates(&mut s, id).len(), 1);
    crate::dav_raw::drop_one(&file, id, &href);
    let said = apply(&mut s, id, None, vec![]);
    assert!(said["kept"].to_string().contains("Vom Server"), "told: {said}");
    assert!(s.mailbox.event_changes.is_empty(), "nothing waits");
    assert_eq!(s.mailbox.event(e).unwrap().origin.change_key, "", "not named by its old ETag");
    let state = s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections.iter().find(|c| c.href == COLLECTION).unwrap().clone();
    assert_eq!((state.sync_token.as_str(), state.ctag.as_str()), ("", ""), "read whole next");
    // The read brings the server's version, and its document with it.
    let doc = event("a", 22, "Vom Server");
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"7\"", &doc)], true, true, "t2")]);
    assert_eq!(titles(&s), ["Vom Server"]);
    assert!(crate::dav_raw::has(&file, id, &href));
    let _ = std::fs::remove_dir_all(dir);
}

/// An appointment whose put may have reached the server, the answer lost, and that is deleted
/// here afterwards (#209 D6): a deletion waits for where it would be there, the calendar is read
/// whole next, and it never comes back. When the put never got there, the whole read settles it.
#[test]
fn an_appointment_deleted_after_a_lost_answer_does_not_come_back() {
    use mailcraft_model::DavPut;
    for made_there in [true, false] {
        let (mut s, id, _, event) = made();
        let up = creates(&mut s, id);
        answered(&mut s, id, vec![answer(event, &up[0].name, DavPut::NotNow)]);
        s.run("calendar.delete", &json!({"id": event})).unwrap();
        let name = format!("{}.ics", up[0].name);
        let waits: Vec<_> = s.mailbox.event_changes.iter().map(|c| (c.kind, c.remote.clone())).collect();
        assert_eq!(waits, [(mailcraft_model::remote::EventChangeKind::Delete, format!("{COLLECTION}{name}"))], "made there: {made_there}");
        let state = s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections.iter().find(|c| c.href == COLLECTION).unwrap().clone();
        assert_eq!(state.sync_token, "", "read whole next");
        // The next request forgets what was sent; nothing goes without an ETag.
        assert!(creates(&mut s, id).is_empty());
        assert!(deletes(&mut s, id).is_empty());
        if made_there {
            apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &up[0].body)], true, true, "t2")]);
            assert!(titles(&s).is_empty(), "it doesn't come back");
            let gone = deletes(&mut s, id);
            assert_eq!((gone.len(), gone.first().map(|d| d.etag.as_str())), (1, Some("\"e2\"")));
        } else {
            apply(&mut s, id, None, vec![read(vec![], true, true, "t2")]);
            assert!(titles(&s).is_empty() && s.mailbox.event_changes.is_empty(), "settled");
        }
    }
}

/// Changed and then deleted while its put was out: the deletion left for where it would go is made
/// against what was sent, so the server's copy of that is deleted, not kept as changed there.
#[test]
fn an_appointment_changed_and_deleted_while_its_put_was_out_is_deleted_as_it_went() {
    use mailcraft_model::DavPut;
    let (mut s, id, _, event) = made();
    let up = creates(&mut s, id);
    s.run("calendar.edit", &json!({"id": event, "title": "Zahnarzt, verschoben"})).unwrap();
    s.run("calendar.delete", &json!({"id": event})).unwrap();
    answered(&mut s, id, vec![answer(event, &up[0].name, DavPut::Created)]);
    assert_eq!(s.mailbox.event_changes.len(), 1, "one deletion");
    let name = format!("{}.ics", up[0].name);
    let said = apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &up[0].body)], true, true, "t2")]);
    assert!(titles(&s).is_empty(), "it doesn't come back: {said}");
    let gone = deletes(&mut s, id);
    assert_eq!((gone.len(), gone.first().map(|d| d.etag.as_str())), (1, Some("\"e2\"")));
}

/// A new description goes up without the HTML version of the old one the server kept beside it;
/// a change that leaves the description keeps it.
#[test]
fn a_new_description_drops_the_old_html_version_and_another_change_keeps_it() {
    let dir = std::env::temp_dir().join(format!("mc-dav-alt-desc-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (mut s, id) = session();
    s.path = Some(dir.join("mailbox.mailcraft"));
    let doc = event("a", 22, "Vom Server").replace("END:VEVENT", "DESCRIPTION:Alt\r\nX-ALT-DESC;FMTTYPE=text/html:<p>Alt</p>\r\nEND:VEVENT");
    apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"7\"", &doc)], true, true, "t1")]);
    let e = s.mailbox.events.values().find(|e| e.title == "Vom Server").unwrap().id;
    s.run("calendar.edit", &json!({"id": e, "title": "Neu"})).unwrap();
    assert!(updates(&mut s, id)[0].body.contains("X-ALT-DESC"), "kept with another change");
    s.run("calendar.edit", &json!({"id": e, "description": "Neu"})).unwrap();
    let body = &updates(&mut s, id)[0].body;
    assert!(!body.contains("X-ALT-DESC") && body.contains("DESCRIPTION:Neu"), "{body}");
    let _ = std::fs::remove_dir_all(dir);
}

/// What was sent and is still to be answered moves with the events when the zone they are shown
/// in changes, so that the answer compares like with like.
#[test]
fn what_was_sent_moves_with_the_events_when_the_zone_changes() {
    let (mut s, id, _, event) = made();
    s.clock.offset = None;
    s.clock.zone = Some(mailcraft_time::Zone::named("Europe/Berlin").unwrap());
    s.settle_zone();
    creates(&mut s, id);
    assert_eq!(s.dav_sent[&event].start, s.mailbox.event(event).unwrap().start);
    s.clock.zone = Some(mailcraft_time::Zone::named("Europe/London").unwrap());
    assert!(s.settle_zone());
    let now = s.mailbox.event(event).unwrap().clone();
    assert_eq!((s.dav_sent[&event].start, s.dav_sent[&event].end), (now.start, now.end));
}

/// A calendar the server stops listing stays while an appointment made in it waits to be sent,
/// so that the put is tried, and refused, rather than waiting for good.
#[test]
fn a_calendar_no_longer_listed_stays_while_an_appointment_made_in_it_waits() {
    let (mut s, id, cal, event) = made();
    let mut empty = listing();
    empty.calendars.clear();
    apply(&mut s, id, Some(empty), vec![]);
    assert!(s.mailbox.calendar(cal).is_some_and(|c| c.origin.id == COLLECTION));
    assert_eq!(creates(&mut s, id).iter().map(|c| c.event).collect::<Vec<_>>(), [event]);
}

/// On a calendar server that takes changes from here, Categorize changes the appointment and
/// the change goes up; a category renamed goes up too. The calendar says it may be edited.
#[test]
fn categories_of_a_servers_appointment_go_up_and_its_calendar_says_it_may_be_edited() {
    let (mut s, id, e, dir) = theirs_kept("categories");
    s.run("calendar.categorize", &json!({"id": e, "category": "Rot"})).unwrap();
    let up = updates(&mut s, id);
    assert!(up.len() == 1 && up[0].body.contains("CATEGORIES:Rot"), "{up:?}");
    update_answer(&mut s, id, mailcraft_model::DavPutOver::Done);
    s.run("category.rename", &json!({"from": "Rot", "to": "Blau"})).unwrap();
    assert!(s.mailbox.event_changes.iter().any(|c| c.event == e), "the rename goes up");
    let cal = s.mailbox.calendars.iter().find(|c| c.origin.id == COLLECTION).unwrap().id;
    let listed = s.run("calendar.calendars", &json!({})).unwrap();
    let rows: Vec<Value> = listed["groups"].as_array().unwrap().iter().flat_map(|g| g["calendars"].as_array().unwrap().clone()).collect();
    let row = rows.iter().find(|c| c["id"] == json!(cal)).unwrap();
    assert_eq!((row["readOnly"].clone(), row["rights"].clone()), (json!(false), json!("edit")));
    let _ = std::fs::remove_dir_all(dir);
}

/// A category renamed or removed while a calendar server's series and meeting carry it: the
/// change is made here and the appointment's goes up; the series and the meeting keep the old
/// name on the server, as on a calendar this account may only read. Switched off, nothing goes up.
#[test]
fn a_category_on_a_servers_series_or_meeting_is_renamed_and_removed_here_only() {
    let (mut s, id, e, dir) = theirs_kept("category-series");
    s.run("calendar.categorize", &json!({"id": e, "category": "Rot"})).unwrap();
    update_answer(&mut s, id, mailcraft_model::DavPutOver::Done);
    let series = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:s\r\nDTSTART:20261102T100000Z\r\nDTEND:20261102T110000Z\r\nRRULE:FREQ=DAILY;COUNT=5\r\nSUMMARY:Standup\r\nCATEGORIES:Rot\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let meeting = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:m\r\nDTSTART:20261103T100000Z\r\nDTEND:20261103T110000Z\r\nSUMMARY:Review\r\nCATEGORIES:Rot\r\nORGANIZER:mailto:grace@example.org\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:ada@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    apply(&mut s, id, None, vec![read(vec![change("s.ics", "\"1\"", series), change("m.ics", "\"1\"", meeting)], false, true, "t2")]);
    let others: Vec<Id> = s.mailbox.events.values().filter(|x| x.title == "Standup" || x.title == "Review").map(|x| x.id).collect();
    assert_eq!(others.len(), 2);
    let categories = |s: &Session, id: Id| s.mailbox.event(id).unwrap().categories.clone();
    let waiting = |s: &Session, id: Id| s.mailbox.event_changes.iter().any(|c| c.event == id);
    s.run("category.rename", &json!({"from": "Rot", "to": "Blau"})).unwrap();
    for &x in &others {
        assert_eq!(categories(&s, x), ["Blau"]);
        assert!(!waiting(&s, x), "a series or a meeting isn't changed on the server");
    }
    assert!(waiting(&s, e), "the appointment's change goes up");
    update_answer(&mut s, id, mailcraft_model::DavPutOver::Done);
    s.dav_writes = false;
    s.run("category.remove", &json!({"name": "Blau"})).unwrap();
    for &x in others.iter().chain([&e]) {
        assert!(categories(&s, x).is_empty());
        assert!(!waiting(&s, x), "switched off, nothing goes up");
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// Changed after its put's answer was lost, then deleted: the deletion left for where it would be
/// goes against what was sent, so the server's copy of that is deleted, not brought back.
#[test]
fn an_appointment_changed_after_a_lost_answer_and_deleted_is_deleted_as_it_went() {
    use mailcraft_model::DavPut;
    let (mut s, id, _, event) = made();
    let up = creates(&mut s, id);
    answered(&mut s, id, vec![answer(event, &up[0].name, DavPut::NotNow)]);
    s.run("calendar.edit", &json!({"id": event, "title": "Zahnarzt, verschoben"})).unwrap();
    s.run("calendar.delete", &json!({"id": event})).unwrap();
    let base = s.mailbox.event_changes.iter().find_map(|c| c.base.as_deref()).map(|b| b.title.clone());
    assert_eq!(base.as_deref(), Some("Zahnarzt"), "what was sent");
    let name = format!("{}.ics", up[0].name);
    let said = apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &up[0].body)], true, true, "t2")]);
    assert!(titles(&s).is_empty(), "it doesn't come back: {said}");
    let gone = deletes(&mut s, id);
    assert_eq!((gone.len(), gone.first().map(|d| d.etag.as_str())), (1, Some("\"e2\"")));
}

/// A calendar server's document that holds more than MailCraft shows of it (#209 D6): days of its
/// own, a rule MailCraft doesn't read, a day of a series alone, people named only by `urn:uuid:`,
/// or a second appointment. What is read of it may look like one appointment, but changing or
/// deleting it from here would lose the rest on the server: refused, alone or in a batch, and a
/// category renamed is renamed here only. The answer comes from the document, not the event.
#[test]
fn a_document_holding_more_than_mailcraft_shows_is_neither_changed_nor_deleted_from_here() {
    let doc = |extra: &str| {
        format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:x\r\nDTSTART:20261122T100000Z\r\nDTEND:20261122T110000Z\r\nSUMMARY:Mehr\r\nCATEGORIES:Rot\r\n{extra}END:VEVENT\r\nEND:VCALENDAR\r\n"
        )
    };
    let second = "BEGIN:VEVENT\r\nUID:y\r\nDTSTART:20261123T100000Z\r\nDTEND:20261123T110000Z\r\nSUMMARY:Zweites\r\nEND:VEVENT\r\nEND:VCALENDAR";
    let cases = [
        ("days of its own", doc("RDATE:20261124T100000Z\r\n")),
        ("a rule not read", doc("RRULE:FREQ=HOURLY;COUNT=3\r\n")),
        ("a day alone", doc("RECURRENCE-ID:20261122T100000Z\r\n")),
        ("people by urn:uuid", doc("ORGANIZER:urn:uuid:77aa0000\r\nATTENDEE:urn:uuid:5f0c0000\r\n")),
        ("two appointments", doc("").replace("END:VCALENDAR", second)),
    ];
    for (what, raw) in cases {
        let (mut s, id) = session();
        let _kept = kept(&mut s);
        apply(&mut s, id, Some(listing()), vec![read(vec![change("x.ics", "\"1\"", &raw)], true, true, "t1")]);
        let e = s.mailbox.events.values().find(|e| e.title == "Mehr").unwrap_or_else(|| panic!("{what}: read")).id;
        let before = s.mailbox.event(e).unwrap().clone();
        let holds_more = |r: Result<Value, crate::CmdError>| r.is_err_and(|e| e.to_string().contains("holds more than MailCraft shows"));
        assert!(holds_more(s.run("calendar.edit", &json!({"id": e, "title": "Meins"}))), "{what}: changed");
        assert!(holds_more(s.run("calendar.delete", &json!({"id": e}))), "{what}: deleted");
        assert!(holds_more(s.run("calendar.delete", &json!({"items": [{"id": e}]}))), "{what}: deleted in a batch");
        s.run("category.set", &json!({"name": "Rot", "color": "#CC3333"})).unwrap();
        s.run("category.rename", &json!({"from": "Rot", "to": "Blau"})).unwrap();
        assert_eq!(s.mailbox.event(e).unwrap().categories, ["Blau"], "{what}");
        assert!(s.mailbox.event_changes.is_empty(), "{what}: nothing goes up");
        assert_eq!(s.mailbox.event(e).unwrap().title, before.title, "{what}");
    }
}

/// Only what calendar servers gave counts against their room: not the events the account has from
/// another server (Microsoft's, say).
#[test]
fn events_of_the_accounts_other_server_take_no_room() {
    use mailcraft_model::dav_down::MAX_ACCOUNT_TEXT;
    let (mut s, id) = session();
    let origin = mailcraft_model::Origin { account: id, ..Default::default() };
    s.mailbox.calendars.push(mailcraft_model::Calendar { id: 900, origin: origin.clone(), ..Default::default() });
    let origin = mailcraft_model::Origin { id: "V1".into(), ..origin };
    let event = mailcraft_model::Event { calendar: 900, origin, description: "x".repeat(MAX_ACCOUNT_TEXT), ..Default::default() };
    s.mailbox.add_event(event).unwrap();
    let said = apply(&mut s, id, Some(listing()), vec![read(vec![change("a.ics", "\"1\"", &self::event("a", 2, "A"))], true, true, "")]);
    assert_eq!((said["added"].clone(), said["problem"].clone()), (json!(1), json!("none")), "{said}");
}

/// The computer carried to another zone, and the last step undone: what reads brought goes back with
/// it (#2780), but not what the server did meanwhile.
fn carried_and_undone(s: &mut Session) {
    s.clock.zone = mailcraft_time::Zone::named("America/New_York");
    assert!(s.settle_zone());
    assert!(s.undo());
    s.settle_zone();
}

fn in_london(s: &mut Session) {
    (s.clock.offset, s.clock.zone) = (None, mailcraft_time::Zone::named("Europe/London"));
    s.settle_zone();
}

fn asked(s: &mut Session, id: Id) -> mailcraft_model::DavAsk {
    serde_json::from_value(s.run("sync.davRequest", &json!({"account": id})).unwrap()["ask"].clone()).unwrap()
}

/// The answer to `ask`: a read that says the resource `name` is gone, and what the server did.
fn late(ask: &mailcraft_model::DavAsk, name: &str, did: DavDownload) -> Value {
    let (email, server) = (ask.email.clone(), ask.server.clone());
    let collections = vec![read(vec![gone(name)], false, true, "late")];
    json!({"result": DavDownload { account: ask.account, email, server, generation: ask.generation, collections, ..did }})
}

fn token(s: &Session, id: Id) -> String {
    s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0].sync_token.clone()
}

#[test]
fn a_deletion_undone_across_a_change_of_zone_while_the_server_did_it_is_made_anew() {
    let (mut s, id, e, _kept) = theirs();
    in_london(&mut s);
    s.run("calendar.delete", &json!({"id": e})).unwrap();
    let ask = asked(&mut s, id);
    assert_eq!(ask.deletes.len(), 1);
    carried_and_undone(&mut s);
    let deleted = vec![mailcraft_model::DavDeleted { href: ask.deletes[0].href.clone(), outcome: mailcraft_model::DavGone::Deleted }];
    s.run("sync.applyDav", &late(&ask, "a.ics", DavDownload { deleted, ..Default::default() })).unwrap();
    assert_ne!(token(&s, id), "late", "its reads are not taken in");
    let up = creates(&mut s, id);
    assert_eq!(up.len(), 1, "it goes up as a new one");
    assert!(up[0].body.contains("SUMMARY:Vom Server") && up[0].body.contains("20261122T"), "{}", up[0].body);
    // The next read says that the old one is gone: the appointment stays.
    apply(&mut s, id, None, vec![read(vec![gone("a.ics")], false, true, "t3")]);
    assert_eq!(titles(&s), ["Vom Server"]);
}

#[test]
fn an_appointment_undone_across_a_change_of_zone_while_it_was_sent_is_deleted_on_the_server() {
    use mailcraft_model::DavPut;
    let (mut s, id) = session();
    apply(&mut s, id, Some(listing()), vec![read(vec![], true, true, "t1")]);
    let cal = s.mailbox.calendars.iter().find(|c| c.origin.id == COLLECTION).unwrap().id;
    in_london(&mut s);
    s.mailbox.zone = "Europe/London".into();
    let new = json!({"title": "Zahnarzt", "start": "2026-11-20T10:00", "end": "2026-11-20T11:00", "calendar": cal});
    let event = s.run("calendar.new", &new).unwrap()["id"].as_u64().unwrap();
    let ask = asked(&mut s, id);
    let up = ask.creates[0].clone();
    carried_and_undone(&mut s);
    s.run("sync.applyDav", &late(&ask, "x.ics", DavDownload { created: vec![answer(event, &up.name, DavPut::Created)], ..Default::default() }))
        .unwrap();
    // The read shows it as it was sent, at the same instant: it is deleted there.
    let name = format!("{}.ics", up.name);
    apply(&mut s, id, None, vec![read(vec![change(&name, "\"e2\"", &up.body)], false, true, "t2")]);
    assert!(titles(&s).is_empty(), "it doesn't come back");
    assert_eq!(deletes(&mut s, id).first().map(|d| d.etag.clone()).as_deref(), Some("\"e2\""));
}

#[test]
fn a_change_undone_across_a_change_of_zone_while_it_was_sent_is_taken_back_on_the_server() {
    use mailcraft_model::{DavPutOver, DavUpdated};
    let (mut s, id, e, dir) = theirs_kept("zone");
    in_london(&mut s);
    s.run("calendar.edit", &json!({"id": e, "title": "Meins"})).unwrap();
    let ask = asked(&mut s, id);
    carried_and_undone(&mut s);
    let updated = vec![DavUpdated { href: ask.updates[0].href.clone(), outcome: DavPutOver::Done }];
    s.run("sync.applyDav", &late(&ask, "a.ics", DavDownload { updated, ..Default::default() })).unwrap();
    assert_eq!(titles(&s), ["Vom Server"]);
    apply(&mut s, id, None, vec![read(vec![change("a.ics", "\"8\"", &ask.updates[0].body)], false, true, "t2")]);
    let up = updates(&mut s, id);
    assert!(up.len() == 1 && up[0].etag == "\"8\"" && up[0].body.contains("SUMMARY:Vom Server"), "{up:?}");
    let times = |body: &str| body.lines().filter(|l| l.starts_with("DTSTART") || l.starts_with("DTEND")).map(str::to_string).collect::<Vec<_>>();
    assert_eq!(times(&up[0].body), times(&ask.updates[0].body), "its times were never changed");
    let _ = std::fs::remove_dir_all(dir);
}

/// Put away and set again, or another server: nothing of an earlier request counts, whatever the
/// server did, and an undo since doesn't change that.
#[test]
fn what_a_server_did_under_earlier_settings_is_refused() {
    for undone in [false, true] {
        let (mut s, id, e, _kept) = theirs();
        in_london(&mut s);
        s.run("calendar.delete", &json!({"id": e})).unwrap();
        let ask = asked(&mut s, id);
        s.run("account.davSet", &json!({"id": id, "username": "grace"})).unwrap();
        s.run("account.davSet", &json!({"id": id, "username": ""})).unwrap();
        if undone {
            s.run("tasks.new", &json!({"title": "Buy paint"})).unwrap();
            carried_and_undone(&mut s);
        }
        let deleted = vec![mailcraft_model::DavDeleted { href: ask.deletes[0].href.clone(), outcome: mailcraft_model::DavGone::Deleted }];
        let before = s.mailbox.event_changes.clone();
        let said = late(&ask, "a.ics", DavDownload { deleted, ..Default::default() });
        assert_eq!(said["result"]["server"], json!(server_of(&s, id)), "the same settings again");
        assert!(s.run("sync.applyDav", &said).is_err(), "undone: {undone}");
        assert!(s.mailbox.event_changes == before);
    }
}
