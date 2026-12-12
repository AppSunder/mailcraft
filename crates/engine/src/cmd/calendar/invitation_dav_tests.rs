// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Invitations to an account whose calendars are read from a calendar server (#209): answered by
//! mail as before it had one, the meeting shown from there left as the server has it, and there
//! once when the server brings what was answered here.

use mailcraft_model::{Event, Id, OAuth, OAuthProvider};
use serde_json::{Value, json};

use super::tests::{clock, mail, now, outbox, run, serve, theirs};
use crate::Session;
use crate::cmd::dav_sync_tests::{apply, change, listing, read};
use crate::cmd::remote;

/// The sample mailbox with a mail account, `ada@example.org`, whose one calendar a calendar
/// server keeps.
fn with_dav() -> (Session, Id) {
    let mut s = Session::at(crate::sample::mailbox(now(), 0), now(), 0);
    s.dav_enabled = true;
    let incoming = json!({"host": "imap.example.org"});
    let account = run(&mut s, "account.add", json!({"email": "ada@example.org", "name": "Ada", "incoming": incoming}))["id"].as_u64().unwrap();
    run(&mut s, "account.davSet", json!({"id": account, "calendarHomes": ["https://dav.example.org/cal/ada/"]}));
    apply(&mut s, account, Some(listing()), vec![]);
    (s, account)
}

/// Bo's meeting as the calendar server's document has it, Ada invited.
fn document(uid: &str, more: &str) -> String {
    let times = if more.contains("DTSTART") { "" } else { "DTSTART:20261015T140000Z\r\nDTEND:20261015T150000Z\r\n" };
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nSUMMARY:Design review\r\n{times}ORGANIZER;CN=Bo Marsh:mailto:bo@example.org\r\n\
         ATTENDEE;PARTSTAT=NEEDS-ACTION;CN=Ada:mailto:ada@example.org\r\n{more}END:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

/// The calendar server brings these meetings, `(resource, uid, more lines)`.
fn brings(s: &mut Session, account: Id, meetings: &[(&str, &str, &str)]) {
    let changes = meetings.iter().map(|(name, uid, more)| change(name, "\"1\"", &document(uid, more))).collect();
    apply(s, account, None, vec![read(changes, false, true, "")]);
}

fn copies(s: &Session, uid: &str) -> Vec<Event> {
    s.mailbox.events.values().filter(|e| e.uid.split('#').next() == Some(uid)).map(|e| (**e).clone()).collect()
}

/// Not on the calendar server yet: answered by mail, and put on this computer.
#[test]
fn a_meeting_the_calendar_server_does_not_have_is_answered_by_mail() {
    let (mut s, account) = with_dav();
    let request = mail(&mut s, account, "REQUEST", "uid-new", "");
    let said = run(&mut s, "calendar.invitation", json!({"message": request}));
    assert_eq!((said["answerable"].as_bool(), said["blocked"].clone(), said["canSend"].as_bool()), (Some(true), Value::Null, Some(true)), "{said}");
    let answered = run(&mut s, "calendar.respond", json!({"message": request, "response": "accept", "send": true}));
    assert_eq!(answered["onServer"].as_bool(), Some(false), "{answered}");
    let here = copies(&s, "uid-new");
    assert!(matches!(here.as_slice(), [copy] if remote::keeper(&s.mailbox, &copy.origin).is_none()), "{here:?}");
    let waiting = outbox(&s, account);
    assert!(matches!(waiting.as_slice(), [(subject, part)] if subject.starts_with("Accepted:") && part.contains("METHOD:REPLY")), "{waiting:?}");
}

/// On the calendar server already: answered by mail, its copy left as it is, whatever the answer.
#[test]
fn a_meeting_the_calendar_server_has_is_answered_by_mail_and_left_as_it_is() {
    let (mut s, account) = with_dav();
    brings(&mut s, account, &[("a.ics", "uid-shown", "")]);
    let shown = copies(&s, "uid-shown").remove(0);
    assert!(remote::keeper(&s.mailbox, &shown.origin).is_some());
    for (nth, response, given, subject) in [(0, "accept", "accepted", "Accepted:"), (1, "decline", "declined", "Declined:")] {
        let request = mail(&mut s, account, "REQUEST", "uid-shown", &format!("SEQUENCE:{nth}\r\n"));
        let said = run(&mut s, "calendar.invitation", json!({"message": request}));
        assert_eq!(
            (said["answerable"].as_bool(), said["blocked"].clone(), said["canSend"].as_bool()),
            (Some(true), Value::Null, Some(true)),
            "{said}"
        );
        assert_eq!((said["event"].as_u64(), said["onServer"].as_bool()), (Some(shown.id), Some(false)));
        let answered = run(&mut s, "calendar.respond", json!({"message": request, "response": response, "send": true}));
        assert_eq!((answered["event"].as_u64(), answered["onServer"].as_bool()), (Some(shown.id), Some(false)), "{answered}");
        assert_eq!(copies(&s, "uid-shown"), std::slice::from_ref(&shown), "neither changed, taken off, nor there twice");
        assert!(outbox(&s, account).iter().any(|(s, part)| s.starts_with(subject) && part.contains("METHOD:REPLY")));
        let said = run(&mut s, "calendar.invitation", json!({"message": request}));
        assert_eq!(said["answered"]["response"].as_str(), Some(given), "the answer given here is the one said");
    }
    assert!(s.mailbox.event_changes.is_empty(), "nothing waits to be sent to the server");
}

/// Answered before the calendar server had it: there once when it comes, as the server has it. The
/// whole meeting; one occurrence the server has as a changed one; and one that is as its series
/// has it. An occurrence at another time than the series has stays.
#[test]
fn a_meeting_answered_before_the_calendar_server_brought_it_is_there_once() {
    let (mut s, account) = with_dav();
    let on = |day: u8, hour: u8| {
        format!("RECURRENCE-ID:202610{day}T140000Z\r\nDTSTART:202610{day}T{hour}0000Z\r\nDTEND:202610{day}T{}0000Z\r\n", hour + 1)
    };
    let requests = [("uid-later", String::new()), ("uid-changed", on(22, 16)), ("uid-weekly", on(22, 14)), ("uid-weekly", on(29, 17))];
    let mut messages = Vec::new();
    for (uid, more) in &requests {
        let request = mail(&mut s, account, "REQUEST", uid, more);
        run(&mut s, "calendar.respond", json!({"message": request, "response": "tentative", "send": false}));
        messages.push(request);
    }
    assert_eq!([copies(&s, "uid-later").len(), copies(&s, "uid-changed").len(), copies(&s, "uid-weekly").len()], [1, 1, 2]);
    let moved = on(22, 16);
    let meetings = [("a.ics", "uid-later", ""), ("b.ics", "uid-changed", moved.as_str()), ("c.ics", "uid-weekly", "RRULE:FREQ=WEEKLY;COUNT=4\r\n")];
    brings(&mut s, account, &meetings);
    let kept = |s: &Session, uid: &str| copies(s, uid).iter().map(|e| remote::keeper(&s.mailbox, &e.origin).is_some()).collect::<Vec<_>>();
    assert_eq!(kept(&s, "uid-later"), [true], "the server's copy alone");
    assert_eq!(kept(&s, "uid-changed"), [true]);
    let weekly = copies(&s, "uid-weekly");
    assert_eq!(weekly.iter().filter(|e| e.recurrence.is_some()).count(), 1);
    let here: Vec<_> = weekly.iter().filter(|e| e.recurrence.is_none()).map(|e| e.start).collect();
    assert_eq!(here, [clock(29, 17, 0)], "only the one the server doesn't show at its time");
    let said = run(&mut s, "calendar.invitation", json!({"message": messages[0]}));
    assert_eq!((said["event"].as_u64(), said["answered"]["response"].as_str()), (Some(copies(&s, "uid-later")[0].id), Some("tentative")));
}

/// An account signed in with Microsoft has its meetings from Microsoft's calendar, and answers them
/// there, whatever a calendar server of its own brings beside it.
#[test]
fn a_microsoft_sign_in_answers_on_its_own_calendar_beside_a_calendar_server() {
    let (mut s, account) = with_dav();
    s.mailbox.account_mut(account).unwrap().oauth = Some(OAuth { provider: OAuthProvider::Microsoft, ..Default::default() });
    // The calendar server's copy first: it is the older one here.
    brings(&mut s, account, &[("a.ics", "uid-both", ""), ("b.ics", "uid-dav-only", "")]);
    serve(&mut s, account, vec![theirs("V1", "uid-both", clock(15, 14, 0))]);
    let not_yet = mail(&mut s, account, "REQUEST", "uid-new", "");
    assert_eq!(run(&mut s, "calendar.invitation", json!({"message": not_yet}))["blocked"].as_str(), Some("calendar"));
    let not_yet = mail(&mut s, account, "REQUEST", "uid-dav-only", "");
    assert_eq!(run(&mut s, "calendar.invitation", json!({"message": not_yet}))["blocked"].as_str(), Some("calendar"));
    let request = mail(&mut s, account, "REQUEST", "uid-both", "");
    let answered = run(&mut s, "calendar.respond", json!({"message": request, "response": "accept", "send": true}));
    let microsofts = s.mailbox.events.values().find(|e| e.origin.id == "V1").map(|e| e.id);
    assert_eq!((answered["onServer"].as_bool(), answered["event"].as_u64()), (Some(true), microsofts), "{answered}");
    assert!(outbox(&s, account).is_empty());
}
