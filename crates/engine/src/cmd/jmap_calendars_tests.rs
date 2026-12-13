// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A JMAP account's calendars (#1072) as the engine asks for them and takes them in, with results made
//! by hand: read only, never where a new event goes, the events of a calendar the list didn't make left
//! out, and read again only a quarter of an hour on. (Against the crate's JMAP server in the process:
//! `apps/mailcraft-cli/tests/jmap_calendars.rs`.)

use mailcraft_model::Rights;
use mailcraft_model::remote::{CalendarsDownload, EventsDownload, RemoteCalendar, RemoteEvent};
use serde_json::json;

use super::tests::{ME, piece, session};
use super::*;

fn listed() -> CalendarsDownload {
    CalendarsDownload {
        email: ME.into(),
        complete: true,
        calendars: vec![
            RemoteCalendar { id: "K1".into(), name: "Work".into(), rights: Rights::Read, main: true, ..Default::default() },
            RemoteCalendar { id: "A2/K9".into(), name: "Zoe's".into(), rights: Rights::Read, ..Default::default() },
        ],
        ..Default::default()
    }
}

fn read(calendar: &str, title: &str) -> EventsDownload {
    EventsDownload {
        email: ME.into(),
        calendar: calendar.into(),
        from: 1_800_000_000,
        to: 1_800_000_000 + 30 * 86_400,
        complete: true,
        events: vec![RemoteEvent { id: format!("V-{title}"), title: title.into(), start: 1_800_100_000, end: 1_800_103_600, ..Default::default() }],
        has_categories: true,
        ..Default::default()
    }
}

#[test]
fn the_calendars_come_in_read_only_and_new_events_still_go_to_this_computer() {
    let (mut s, account) = session();
    let own_before: Vec<Id> = s.mailbox.calendars.iter().filter(|c| c.origin.is_local()).map(|c| c.id).collect();
    let mut list = listed();
    list.account = account;
    let events = vec![
        EventsDownload { account, ..read("", "Standup") },
        EventsDownload { account, ..read("A2/K9", "Trip") },
        // A calendar the list didn't make: its events would make one that could be written to.
        EventsDownload { account, ..read("K404", "Stray") },
    ];
    apply_jmap_mail(&mut s, JmapMailResult { calendar_list: Some(list), calendar_events: events, ..piece(account) }).unwrap();
    let ours: Vec<&mailcraft_model::Calendar> = s.mailbox.calendars.iter().filter(|c| c.origin.account == account).collect();
    assert_eq!(ours.len(), 2, "{ours:?}");
    assert!(ours.iter().all(|c| c.rights == Rights::Read));
    let titles: Vec<&str> = s.mailbox.events.values().map(|e| e.title.as_str()).collect();
    assert!(titles.contains(&"Standup") && titles.contains(&"Trip") && !titles.contains(&"Stray"), "{titles:?}");
    // Never where an event made without saying where goes; the mailbox's own calendar stays.
    assert_eq!(super::super::remote::server_calendar_id(&s.mailbox), None);
    let own_after: Vec<Id> = s.mailbox.calendars.iter().filter(|c| c.origin.is_local()).map(|c| c.id).collect();
    assert_eq!(own_before, own_after);
    let main = ours.iter().find(|c| c.origin.id.is_empty()).map(|c| c.id).unwrap();
    let standup = s.mailbox.events.values().find(|e| e.title == "Standup").map(|e| e.id).unwrap();
    let refused = s.run("calendar.delete", &json!({"id": standup})).unwrap_err().to_string();
    assert!(refused.contains("JMAP server"), "{refused}");
    assert!(s.run("calendar.new", &json!({"title": "Mine", "calendar": main})).is_err());
}

#[test]
fn the_calendars_are_asked_for_once_a_quarter_of_an_hour() {
    let (mut s, account) = session();
    s.clock.now = Some(1_800_000_000);
    let asked = jmap_mail_request(&s, account, true).unwrap().calendars.unwrap();
    assert_eq!((asked.from, asked.to), (1_800_000_000 - 31 * 86_400, 1_800_000_000 + 366 * 86_400));
    apply_jmap_mail(&mut s, JmapMailResult { calendars_read: true, partial: false, ..piece(account) }).unwrap();
    assert!(jmap_mail_request(&s, account, true).unwrap().calendars.is_none());
    s.clock.now = Some(1_800_000_000 + CALENDARS_EVERY);
    assert!(jmap_mail_request(&s, account, true).unwrap().calendars.is_some());
    // A piece that didn't read them says nothing of when they were read.
    let (mut s, account) = session();
    apply_jmap_mail(&mut s, JmapMailResult { partial: false, ..piece(account) }).unwrap();
    assert!(jmap_mail_request(&s, account, true).unwrap().calendars.is_some());
}

#[test]
fn a_run_whose_sign_in_was_refused_leaves_the_calendars_to_be_read_next_time() {
    let (mut s, account) = session();
    let refused = JmapMailResult { calendars_read: true, auth_refused: true, partial: false, ..piece(account) };
    let _ = apply_jmap_mail(&mut s, refused);
    assert!(!s.jmap_calendars_read.contains_key(&account));
    assert!(jmap_mail_request(&s, account, true).unwrap().calendars.is_some(), "not a quarter of an hour on");
}

#[test]
fn a_whole_list_of_no_calendars_takes_away_those_that_came_from_the_server() {
    let (mut s, account) = session();
    let mut list = listed();
    list.account = account;
    let events = vec![EventsDownload { account, ..read("", "Standup") }, EventsDownload { account, ..read("A2/K9", "Trip") }];
    apply_jmap_mail(&mut s, JmapMailResult { calendar_list: Some(list), calendar_events: events, ..piece(account) }).unwrap();
    let ours = |s: &Session| s.mailbox.calendars.iter().filter(|c| c.origin.account == account).map(|c| c.origin.id.clone()).collect::<Vec<_>>();
    assert_eq!(ours(&s), vec![String::new(), "A2/K9".to_string()]);

    // Not all of them: nothing goes.
    let partial = CalendarsDownload { account, email: ME.into(), complete: false, ..Default::default() };
    super::super::remote::apply_calendars(&mut s, &partial).unwrap();
    assert_eq!(ours(&s).len(), 2);
    // A list with calendars and no main one: nothing is made of it.
    let headless =
        CalendarsDownload { complete: true, calendars: vec![RemoteCalendar { main: false, ..listed().calendars[1].clone() }], ..partial.clone() };
    super::super::remote::apply_calendars(&mut s, &headless).unwrap();
    assert_eq!(ours(&s).len(), 2);
    // Every calendar unsubscribed from: the shared one goes with its events; the main one stays, and
    // its events go with the download of none the run sends for it then.
    let none = CalendarsDownload { complete: true, ..partial };
    let answer = super::super::remote::apply_calendars(&mut s, &none).unwrap();
    assert_eq!(answer["removed"], 1, "{answer}");
    assert_eq!(ours(&s), vec![String::new()]);
    let titles: Vec<&str> = s.mailbox.events.values().map(|e| e.title.as_str()).collect();
    assert!(titles.contains(&"Standup") && !titles.contains(&"Trip"), "{titles:?}");
    let emptied = EventsDownload { account, events: Vec::new(), ..read("", "Standup") };
    apply_jmap_mail(&mut s, JmapMailResult { calendar_list: Some(none), calendar_events: vec![emptied], ..piece(account) }).unwrap();
    assert_eq!(ours(&s), vec![String::new()]);
    let titles: Vec<&str> = s.mailbox.events.values().map(|e| e.title.as_str()).collect();
    assert!(!titles.contains(&"Standup") && !titles.contains(&"Trip"), "{titles:?}");
}

#[test]
fn a_whole_empty_list_for_an_account_of_another_kind_takes_nothing_away() {
    let mut s = Session::empty();
    let account = s.run("account.add", &json!({"email": "bo@example.org", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let list = CalendarsDownload { account, email: "bo@example.org".into(), ..listed() };
    super::super::remote::apply_calendars(&mut s, &list).unwrap();
    let ours = |s: &Session| s.mailbox.calendars.iter().filter(|c| c.origin.account == account).count();
    assert_eq!(ours(&s), 2);
    let none = CalendarsDownload { account, email: "bo@example.org".into(), complete: true, ..Default::default() };
    let answer = super::super::remote::apply_calendars(&mut s, &none).unwrap();
    assert_eq!((answer["removed"].as_u64(), ours(&s)), (Some(0), 2), "{answer}");
}

/// A forward an earlier version noted for a JMAP account (#1090) is given up by the read that finds
/// it unfit, and the owner is told, once, in the run's answer and so in its problems report.
#[test]
fn a_waiting_forward_given_up_by_a_calendar_read_is_told_once() {
    let (mut s, account) = session();
    let mut list = listed();
    list.account = account;
    apply_jmap_mail(
        &mut s,
        JmapMailResult {
            calendar_list: Some(list.clone()),
            calendar_events: vec![EventsDownload { account, ..read("", "Standup") }],
            ..piece(account)
        },
    )
    .unwrap();
    let event = s.mailbox.events.values().find(|e| e.title == "Standup").map(|e| (**e).clone()).unwrap();
    super::super::remote::note_forward(&mut s, &event, None, vec![mailcraft_model::Address::new("Dana", "dana@example.org")], "").unwrap();
    assert_eq!(s.mailbox.event_changes.len(), 1);
    // The list and the events both read: the first to find the forward unfit gives it up, and the other says nothing.
    let answer = apply_jmap_mail(
        &mut s,
        JmapMailResult { calendar_list: Some(list), calendar_events: vec![EventsDownload { account, ..read("", "Standup") }], ..piece(account) },
    )
    .unwrap();
    assert!(s.mailbox.event_changes.is_empty());
    let told: Vec<&str> =
        answer["errors"].as_array().unwrap().iter().filter_map(|v| v.as_str()).filter(|l| l.contains("was not forwarded")).collect();
    assert_eq!(told.len(), 1, "{answer}");
}
