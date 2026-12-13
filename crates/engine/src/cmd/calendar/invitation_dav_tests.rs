// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Invitations to an account whose calendars are read from a calendar server (#209): answered by
//! mail as before it had one, the meeting shown from there left as the server has it, and the one
//! answered here left as it is, whatever the server brings.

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
    let organizer = if more.contains("ORGANIZER") { "" } else { "ORGANIZER;CN=Bo Marsh:mailto:bo@example.org\r\n" };
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:{uid}\r\nSUMMARY:Design review\r\n{times}{organizer}\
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

/// The meeting of this computer's own with the `UID`, and the calendar server's.
fn both(s: &Session, uid: &str) -> (Event, Event) {
    let (theirs, own): (Vec<Event>, Vec<Event>) = copies(s, uid).into_iter().partition(|e| remote::keeper(&s.mailbox, &e.origin).is_some());
    assert_eq!((own.len(), theirs.len()), (1, 1), "{own:?} {theirs:?}");
    (own[0].clone(), theirs[0].clone())
}

/// Nothing a calendar server sends removes or changes a meeting of this computer, with the
/// reminder and notes the owner gave it: answered by mail, then read from the server (at the same
/// time, or at the one it had before it was moved), it is there as it was, and still is when the
/// servers are no longer used.
#[test]
fn a_meeting_answered_here_stays_whatever_the_calendar_server_brings() {
    let earlier = "DTSTART:20261013T090000Z\r\nDTEND:20261013T100000Z\r\n";
    for on_server in ["", earlier, "RRULE:FREQ=WEEKLY;COUNT=4\r\n"] {
        let (mut s, account) = with_dav();
        let request = mail(&mut s, account, "REQUEST", "uid-later", "");
        let id = run(&mut s, "calendar.respond", json!({"message": request, "response": "accept", "send": true}))["event"].as_u64().unwrap();
        let event = s.mailbox.event_mut(id).unwrap();
        (event.reminder_minutes, event.description) = (Some(45), "Bring the drawings".into());
        let own = s.mailbox.event(id).cloned().unwrap();
        brings(&mut s, account, &[("a.ics", "uid-later", on_server)]);
        assert_eq!(both(&s, "uid-later").0, own, "{on_server:?}");
        run(&mut s, "account.davOff", json!({"id": account}));
        assert_eq!(copies(&s, "uid-later"), [own], "{on_server:?}");
    }
    // One occurrence of a series, answered by itself.
    let (mut s, account) = with_dav();
    let one = "RECURRENCE-ID:20261022T140000Z\r\nDTSTART:20261022T140000Z\r\nDTEND:20261022T150000Z\r\n";
    let request = mail(&mut s, account, "REQUEST", "uid-weekly", one);
    let id = run(&mut s, "calendar.respond", json!({"message": request, "response": "accept", "send": false}))["event"].as_u64().unwrap();
    let own = s.mailbox.event(id).cloned().unwrap();
    brings(&mut s, account, &[("a.ics", "uid-weekly", "RRULE:FREQ=WEEKLY;COUNT=4\r\n")]);
    assert_eq!(both(&s, "uid-weekly").0, own);
    // Nor when the account is a JMAP one, whose own calendars do take the place of what was
    // answered before they showed it.
    s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Jmap;
    assert_eq!(super::merge_answered_copies(&mut s, account), 0);
    assert_eq!(both(&s, "uid-weekly").0, own);
}

/// A meeting there twice, the one answered here and the calendar server's: a later mail is about the
/// one here (answered again, moved, called off), and the server's stays as it is.
#[test]
fn a_later_mail_changes_the_meeting_here_and_never_the_calendar_servers() {
    let (mut s, account) = with_dav();
    // The server's copy starts earlier, so that nothing but whose it is puts the one here first.
    let earlier = "DTSTART:20261015T130000Z\r\nDTEND:20261015T140000Z\r\n";
    let request = mail(&mut s, account, "REQUEST", "uid-twice", "");
    run(&mut s, "calendar.respond", json!({"message": request, "response": "accept", "send": true}));
    brings(&mut s, account, &[("a.ics", "uid-twice", earlier)]);
    let (own, servers) = both(&s, "uid-twice");

    // Answered otherwise.
    let said = run(&mut s, "calendar.invitation", json!({"message": request}));
    assert_eq!((said["event"].as_u64(), said["blocked"].clone(), &said["conflicts"]), (Some(own.id), Value::Null, &json!([])), "{said}");
    run(&mut s, "calendar.respond", json!({"message": request, "response": "tentative", "send": true}));
    let (now, theirs) = both(&s, "uid-twice");
    assert_eq!((now.id, now.show_as, &theirs), (own.id, mailcraft_model::ShowAs::Tentative, &servers));
    // Moved by its organizer.
    let update = mail(&mut s, account, "REQUEST", "uid-twice", "SEQUENCE:1\r\nDTSTART:20261016T100000Z\r\nDTEND:20261016T110000Z\r\n");
    run(&mut s, "calendar.respond", json!({"message": update, "response": "accept", "send": true}));
    let (now, theirs) = both(&s, "uid-twice");
    assert_eq!((now.id, now.start, &theirs), (own.id, clock(16, 10, 0), &servers));
    // Called off.
    let off = mail(&mut s, account, "CANCEL", "uid-twice", "SEQUENCE:2\r\n");
    assert_eq!(run(&mut s, "calendar.invitation", json!({"message": off}))["removable"].as_bool(), Some(true));
    assert_eq!(run(&mut s, "calendar.removeCancelled", json!({"message": off}))["removed"].as_u64(), Some(own.id));
    assert_eq!(copies(&s, "uid-twice"), std::slice::from_ref(&servers));
    // Called off again, with the server's alone left: it isn't this computer's to take away.
    let off = mail(&mut s, account, "CANCEL", "uid-twice", "SEQUENCE:3\r\n");
    assert_eq!(run(&mut s, "calendar.invitation", json!({"message": off}))["removable"].as_bool(), Some(false));
    assert!(s.run("calendar.removeCancelled", &json!({"message": off})).is_err());
    assert_eq!(copies(&s, "uid-twice"), [servers]);
    assert!(s.mailbox.event_changes.is_empty());
}

/// The same for one occurrence, when the series was answered here and the server has that occurrence
/// as a changed one: the series here is what the mail is about.
#[test]
fn a_later_mail_about_one_occurrence_is_about_the_series_here() {
    let (mut s, account) = with_dav();
    let rule = "RRULE:FREQ=WEEKLY;COUNT=4\r\n";
    let request = mail(&mut s, account, "REQUEST", "uid-weekly", rule);
    let id = run(&mut s, "calendar.respond", json!({"message": request, "response": "accept", "send": false}))["event"].as_u64().unwrap();
    let one = "RECURRENCE-ID:20261022T140000Z\r\nDTSTART:20261022T140000Z\r\nDTEND:20261022T150000Z\r\n";
    brings(&mut s, account, &[("a.ics", "uid-weekly", one)]);
    let servers: Vec<Event> = copies(&s, "uid-weekly").into_iter().filter(|e| e.id != id).collect();
    assert!(matches!(servers.as_slice(), [one] if one.uid.contains('#')), "{servers:?}");
    let off = mail(&mut s, account, "REQUEST", "uid-weekly", one);
    let said = run(&mut s, "calendar.invitation", json!({"message": off}));
    let conflicts = said["conflicts"].as_array().unwrap();
    assert!(said["event"].as_u64() == Some(id) && conflicts.iter().all(|c| c["title"] != "Design review"), "{said}");
    run(&mut s, "calendar.respond", json!({"message": off, "response": "decline", "send": false}));
    assert_eq!(s.mailbox.event(id).unwrap().exceptions, [clock(22, 0, 0).date]);
    assert_eq!(copies(&s, "uid-weekly").into_iter().filter(|e| e.id != id).collect::<Vec<_>>(), servers);
}

/// A meeting its organizer moved is shown, and judged to be over or not, at the time the message
/// gives, which is the one answered: the calendar server's copy may still have the old one.
#[test]
fn a_moved_meeting_is_shown_at_the_time_the_message_gives() {
    let (mut s, account) = with_dav();
    let past = "DTSTART:20261013T090000Z\r\nDTEND:20261013T100000Z\r\n";
    brings(&mut s, account, &[("a.ics", "uid-moved", ""), ("b.ics", "uid-was-past", past)]);
    let to = "SEQUENCE:1\r\nDTSTART:20261016T100000Z\r\nDTEND:20261016T110000Z\r\n";
    for uid in ["uid-moved", "uid-was-past"] {
        let update = mail(&mut s, account, "REQUEST", uid, to);
        let said = run(&mut s, "calendar.invitation", json!({"message": update}));
        assert_eq!((said["start"].as_str(), said["end"].as_str()), (Some("2026-10-16T10:00:00"), Some("2026-10-16T11:00:00")), "{uid}");
        assert_eq!((said["blocked"].clone(), said["past"].as_bool()), (Value::Null, Some(false)), "{uid}: {said}");
    }
}

/// A calendar server's copy that doesn't name the organizer, or names the owner (a phone saved it so),
/// is not the meeting an invitation is about: the answer is mailed, and the meeting put here.
#[test]
fn a_copy_with_another_organizer_does_not_keep_an_invitation_from_being_answered() {
    for saved in ["X-NO-ORGANIZER:1\r\n", "ORGANIZER;CN=Ada:mailto:ada@example.org\r\n"] {
        let (mut s, account) = with_dav();
        brings(&mut s, account, &[("a.ics", "uid-saved", saved)]);
        let servers = copies(&s, "uid-saved").remove(0);
        let request = mail(&mut s, account, "REQUEST", "uid-saved", "");
        let said = run(&mut s, "calendar.invitation", json!({"message": request}));
        assert_eq!((said["answerable"].as_bool(), &said["blocked"], &said["conflicts"]), (Some(true), &Value::Null, &json!([])), "{saved}: {said}");
        run(&mut s, "calendar.respond", json!({"message": request, "response": "accept", "send": true}));
        let (own, theirs) = both(&s, "uid-saved");
        assert_eq!((own.start, &theirs), (clock(15, 14, 0), &servers), "{saved}");
        assert!(matches!(outbox(&s, account).as_slice(), [(subject, _)] if subject.starts_with("Accepted:")), "{saved}");
    }
}

/// Lines of a meeting: at its usual time by the clock of another zone, weekly, for the whole day, and
/// its second occurrence.
const ZONES: &str = "DTSTART;TZID=America/New_York:20261015T100000\r\nDTEND;TZID=America/New_York:20261015T110000\r\n";
const WEEKLY: &str = "RRULE:FREQ=WEEKLY;COUNT=4\r\n";
const ALL_DAY: &str = "DTSTART;VALUE=DATE:20261015\r\nDTEND;VALUE=DATE:20261016\r\n";
const SECOND: &str = "RECURRENCE-ID:20261022T140000Z\r\nDTSTART:20261022T140000Z\r\nDTEND:20261022T150000Z\r\n";

/// Accepted, a meeting the calendar server still has as it was before is on the calendar as the
/// mail has it: put on this computer, the server's copy left as it is.
#[test]
fn an_accepted_meeting_the_calendar_server_has_otherwise_is_here_as_the_mail_has_it() {
    let moved = "RECURRENCE-ID:20261022T140000Z\r\nDTSTART:20261022T160000Z\r\nDTEND:20261022T170000Z\r\n";
    let zoned = format!("{ZONES}{WEEKLY}");
    for (which, servers, mails) in [
        ("moved", "", "DTSTART:20261015T160000Z\r\nDTEND:20261015T170000Z\r\n"),
        ("longer", "", "DTSTART:20261015T140000Z\r\nDTEND:20261015T160000Z\r\n"),
        ("all day now", "", ALL_DAY),
        ("a series now", "", WEEKLY),
        ("another rule", WEEKLY, "RRULE:FREQ=WEEKLY;COUNT=6\r\n"),
        ("a day left out", WEEKLY, "RRULE:FREQ=WEEKLY;COUNT=4\r\nEXDATE:20261029T140000Z\r\n"),
        ("the clock of another zone", WEEKLY, zoned.as_str()),
        ("one occurrence moved", WEEKLY, moved),
        ("a changed occurrence moved", SECOND, moved),
    ] {
        let (mut s, account) = with_dav();
        brings(&mut s, account, &[("a.ics", "uid-old", servers)]);
        let before = copies(&s, "uid-old");
        let update = mail(&mut s, account, "REQUEST", "uid-old", &format!("SEQUENCE:1\r\n{mails}"));
        let said = run(&mut s, "calendar.invitation", json!({"message": update}));
        assert_eq!(said["blocked"], Value::Null, "{which}: {said}");
        let answered = run(&mut s, "calendar.respond", json!({"message": update, "response": "accept", "send": true}));
        assert_eq!(outbox(&s, account).len(), 1, "{which}");
        let (own, theirs): (Vec<Event>, Vec<Event>) =
            copies(&s, "uid-old").into_iter().partition(|e| remote::keeper(&s.mailbox, &e.origin).is_none());
        assert_eq!(theirs, before, "{which}");
        let [own] = own.as_slice() else { panic!("{which}: {own:?}") };
        assert_eq!(answered["event"].as_u64(), Some(own.id), "{which}");
        let iso = |at: mailcraft_time::DateTime| if own.all_day { at.date.iso() } else { at.iso() };
        assert_eq!(Some(iso(own.start).as_str()), said["start"].as_str(), "{which}");
        // Then it is this one that the mail is about.
        assert_eq!(run(&mut s, "calendar.invitation", json!({"message": update}))["event"].as_u64(), Some(own.id), "{which}");
    }
}

/// The same meeting, however its time is written, is not put here a second time.
#[test]
fn an_accepted_meeting_the_calendar_server_has_as_the_mail_does_is_there_once() {
    let zoned_series = format!("{ZONES}{WEEKLY}");
    let skipping = format!("{WEEKLY}EXDATE:20261029T140000Z\r\n");
    let days = format!("{ALL_DAY}{WEEKLY}");
    for (servers, mails) in [
        ("", ZONES),
        (ZONES, ""),
        (ALL_DAY, ALL_DAY),
        (WEEKLY, WEEKLY),
        (zoned_series.as_str(), zoned_series.as_str()),
        (skipping.as_str(), skipping.as_str()),
        (days.as_str(), days.as_str()),
        (WEEKLY, SECOND),
        (zoned_series.as_str(), SECOND),
        (SECOND, SECOND),
    ] {
        let (mut s, account) = with_dav();
        brings(&mut s, account, &[("a.ics", "uid-same", servers)]);
        let before = copies(&s, "uid-same");
        let request = mail(&mut s, account, "REQUEST", "uid-same", mails);
        run(&mut s, "calendar.respond", json!({"message": request, "response": "accept", "send": true}));
        assert_eq!(copies(&s, "uid-same"), before, "{servers:?} {mails:?}");
        assert_eq!(outbox(&s, account).len(), 1);
    }
}

/// An occurrence is compared by when it is, not by what the clock shows: where the clocks go back,
/// half past one comes twice, and one moved from the first to the second isn't what the server has.
#[test]
fn an_occurrence_moved_within_the_hour_that_comes_twice_is_another_time() {
    let first = "DTSTART:20261018T003000Z\r\nDTEND:20261018T005000Z\r\nRRULE:FREQ=WEEKLY;COUNT=4\r\n";
    let on = |hour: &str| format!("RECURRENCE-ID:20261025T003000Z\r\nDTSTART:20261025T{hour}3000Z\r\nDTEND:20261025T{hour}5000Z\r\n");
    for (mails, here) in [(on("00"), false), (on("01"), true)] {
        let (mut s, account) = with_dav();
        (s.clock.offset, s.clock.zone) = (None, mailcraft_time::Zone::named("Europe/London"));
        s.settle_zone();
        brings(&mut s, account, &[("a.ics", "uid-night", first)]);
        let before = copies(&s, "uid-night");
        let request = mail(&mut s, account, "REQUEST", "uid-night", &mails);
        run(&mut s, "calendar.respond", json!({"message": request, "response": "accept", "send": true}));
        assert_eq!(copies(&s, "uid-night").len(), before.len() + usize::from(here), "{mails}");
        assert_eq!(outbox(&s, account).len(), 1);
    }
}

/// An occurrence named by another zone's clock, on the day after there, is the one at that instant:
/// the calendar server has it, and it isn't put here as well.
#[test]
fn an_occurrence_named_by_another_zones_clock_is_the_one_at_that_instant() {
    let daily = "DTSTART:20261012T230000Z\r\nDTEND:20261013T000000Z\r\nRRULE:FREQ=DAILY;COUNT=9\r\n";
    let times = "DTSTART:20261015T230000Z\r\nDTEND:20261016T000000Z\r\n";
    for named in ["RECURRENCE-ID:20261015T230000Z", "RECURRENCE-ID;TZID=Asia/Tokyo:20261016T080000"] {
        let (mut s, account) = with_dav();
        brings(&mut s, account, &[("a.ics", "uid-late", daily)]);
        let before = copies(&s, "uid-late");
        let request = mail(&mut s, account, "REQUEST", "uid-late", &format!("{named}\r\n{times}"));
        run(&mut s, "calendar.respond", json!({"message": request, "response": "accept", "send": true}));
        assert_eq!(copies(&s, "uid-late"), before, "{named}");
        assert_eq!(outbox(&s, account).len(), 1);
    }
}

/// One day of a whole-day series of this computer, moved by a mail: however the mail names the day, the
/// series leaves that day out, and forwarded later it has the moved one in its place.
#[test]
fn an_accepted_whole_day_stands_in_for_the_day_the_mail_names() {
    for named in [";VALUE=DATE:20261021", ":20261021T000000", ":20261021T000000Z", ";TZID=Europe/Berlin:20261021T000000"] {
        let mut s = Session::at(mailcraft_model::Mailbox::with_local_account("", ""), now(), 0);
        (s.clock.offset, s.clock.zone) = (None, mailcraft_time::Zone::named("America/New_York"));
        s.settle_zone();
        let incoming = json!({"host": "imap.example.org"});
        let account = run(&mut s, "account.add", json!({"email": "ada@example.org", "name": "Ada", "incoming": incoming}))["id"].as_u64().unwrap();
        let daily = "DTSTART;VALUE=DATE:20261015\r\nDTEND;VALUE=DATE:20261016\r\nRRULE:FREQ=DAILY;COUNT=9\r\nEXDATE;VALUE=DATE:20261020\r\n";
        let data = crate::cmd::base64_encode(document("uid-days", daily).as_bytes());
        run(&mut s, "file.import", json!({"name": "c.ics", "data": data}));
        let moved = format!("RECURRENCE-ID{named}\r\nDTSTART;VALUE=DATE:20261026\r\nDTEND;VALUE=DATE:20261027\r\n");
        let request = mail(&mut s, account, "REQUEST", "uid-days", &moved);
        // (And answered once more, which changes the copy.)
        for response in ["accept", "tentative"] {
            run(&mut s, "calendar.respond", json!({"message": request, "response": response, "send": true}));
        }
        let here = copies(&s, "uid-days");
        let series = here.iter().find(|e| e.recurrence.is_some()).unwrap();
        assert_eq!(series.exceptions.iter().map(|day| day.iso()).collect::<Vec<_>>(), ["2026-10-20", "2026-10-21"], "{named}");
        assert_eq!(here.len(), 2, "{named}");
        run(&mut s, "calendar.forward", json!({"id": series.id, "to": "dana@example.org", "send": true}));
        let sent = outbox(&s, account).into_iter().map(|(_, part)| part).find(|part| part.contains("METHOD:PUBLISH")).unwrap();
        assert!(sent.contains("RECURRENCE-ID;VALUE=DATE:20261021") && sent.contains("DTSTART;VALUE=DATE:20261026"), "{named}: {sent}");
        assert!(sent.contains("EXDATE;VALUE=DATE:20261020") && sent.matches("EXDATE").count() == 1, "{named}: {sent}");
    }
}

/// Two calendars have the meeting, one of them as it was before an update: the mail is about the one
/// that is what it says, in whichever order they are looked at, and nothing is put here beside them.
#[test]
fn a_meeting_two_calendars_have_is_the_one_the_mail_says() {
    let old = "DTSTART:20261014T140000Z\r\nDTEND:20261014T150000Z\r\n";
    for current in [false, true] {
        let (mut s, account) = with_dav();
        brings(&mut s, account, &[("a.ics", "uid-two", old)]);
        let first = copies(&s, "uid-two").remove(0);
        let calendar = s.mailbox.calendar(first.calendar).unwrap().clone();
        let other = s.mailbox.alloc_id();
        s.mailbox.calendars.push(mailcraft_model::Calendar { id: other, ..calendar });
        let mut second = Event { id: 0, calendar: other, ..first.clone() };
        second.origin.id.push('2');
        // (The stale one starts earlier, so it is looked at first.)
        if current {
            (second.start, second.end) = (second.start.add_minutes(24 * 60), second.end.add_minutes(24 * 60));
        }
        s.mailbox.add_event(second).unwrap();
        let before = copies(&s, "uid-two");
        let request = mail(&mut s, account, "REQUEST", "uid-two", "");
        run(&mut s, "calendar.respond", json!({"message": request, "response": "accept", "send": true}));
        assert_eq!(copies(&s, "uid-two").len(), before.len() + usize::from(!current), "{current}");
        assert_eq!(outbox(&s, account).len(), 1);
    }
}

/// A calendar server's own event whose `UID` has a `#` in it is another event, and clashes; one that
/// is an occurrence of the meeting the mail is about doesn't.
#[test]
fn only_an_occurrence_of_the_meeting_is_left_out_of_its_clashes() {
    for (servers, more, clashes) in [("u#notes", "", true), ("u#20261015", "", true), ("u", SECOND, false), ("u#notes", SECOND, false)] {
        let (mut s, account) = with_dav();
        // (An occurrence, at the time of the meeting in the mail.)
        let more = more.replace("DTSTART:20261022", "DTSTART:20261015").replace("DTEND:20261022", "DTEND:20261015");
        brings(&mut s, account, &[("a.ics", servers, &more)]);
        let theirs = s.mailbox.events.values().find(|e| e.uid.starts_with("u#")).map(|e| e.id).unwrap();
        let uid = if more.is_empty() { "u" } else { servers };
        let message = mail(&mut s, account, "REQUEST", uid, "");
        let said = run(&mut s, "calendar.invitation", json!({"message": message}));
        let listed = said["conflicts"].as_array().unwrap().iter().any(|c| c["id"].as_u64() == Some(theirs));
        assert_eq!(listed, clashes, "{servers} {more:?}: {said}");
    }
}

/// A JMAP account's own calendar gives each occurrence as an event of its own: a mail about one is
/// about that one, not about the series a calendar server has beside it.
#[test]
fn an_occurrence_a_jmap_calendar_shows_comes_before_a_calendar_servers_series() {
    let (mut s, account) = with_dav();
    let server = mailcraft_model::JmapServer { session: "https://jmap.example/.well-known/jmap".into(), bearer: true };
    let a = s.mailbox.account_mut(account).unwrap();
    (a.kind, a.jmap) = (mailcraft_model::AccountKind::Jmap, Some(server));
    let work = mailcraft_model::remote::RemoteCalendar {
        id: "K1".into(),
        name: "Work".into(),
        rights: mailcraft_model::Rights::Read,
        main: true,
        ..Default::default()
    };
    let list = mailcraft_model::remote::CalendarsDownload {
        account,
        email: "ada@example.org".into(),
        complete: true,
        calendars: vec![work],
        ..Default::default()
    };
    remote::apply_calendars(&mut s, &list).unwrap();
    brings(&mut s, account, &[("a.ics", "uid-weekly", WEEKLY)]);
    serve(&mut s, account, vec![theirs("V1", "uid-weekly", clock(15, 14, 0)), theirs("V2", "uid-weekly", clock(22, 14, 0))]);
    let jmaps = s.mailbox.events.values().find(|e| e.origin.id == "V2").map(|e| e.id);
    assert!(jmaps.is_some());
    for method in ["REQUEST", "CANCEL"] {
        let message = mail(&mut s, account, method, "uid-weekly", SECOND);
        assert_eq!(run(&mut s, "calendar.invitation", json!({"message": message}))["event"].as_u64(), jmaps, "{method}");
    }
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
