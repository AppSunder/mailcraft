// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An event changed here, written into the server's document: only what changed is replaced.
use super::*;
use proptest::prelude::*;

/// A server's document of one event, with what MailCraft doesn't read: an alarm, an attachment,
/// another program's property, a long folded line, and a zone.
const RAW: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Example//Server//EN\r\nBEGIN:VTIMEZONE\r\nTZID:Europe/Berlin\r\nBEGIN:STANDARD\r\nDTSTART:19701025T030000\r\nTZOFFSETFROM:+0200\r\nTZOFFSETTO:+0100\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nUID:abc-1\r\nDTSTAMP:20261101T080000Z\r\nDTSTART;TZID=Europe/Berlin:20261201T100000\r\nDTEND;TZID=Europe/Berlin:20261201T110000\r\nSUMMARY:Alt\r\nLOCATION:Raum 1\r\nSEQUENCE:3\r\nX-APPLE-TRAVEL-ADVISORY-BEHAVIOR:AUTOMATIC\r\nATTACH;FMTTYPE=application/pdf:https://example.org/a-very-long-address-that-is-folded-over\r\n -two-lines.pdf\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:Erinnerung\r\nTRIGGER:-PT15M\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

/// What the writer makes of the event as it is now: another title and time, no location, and a
/// zone the server's document doesn't have.
const FRESH: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//MailCraft//MailCraft//EN\r\nBEGIN:VTIMEZONE\r\nTZID:Europe/Berlin\r\nEND:VTIMEZONE\r\nBEGIN:VTIMEZONE\r\nTZID:Asia/Bangkok\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\nTZOFFSETFROM:+0700\r\nTZOFFSETTO:+0700\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\nBEGIN:VEVENT\r\nUID:abc-1\r\nDTSTAMP:20261122T120000Z\r\nDTSTART;TZID=Asia/Bangkok:20261202T090000\r\nDTEND;TZID=Asia/Bangkok:20261202T100000\r\nSUMMARY:Neu\r\nDESCRIPTION:Mit Notiz\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

#[test]
fn only_what_changed_is_replaced_and_everything_else_stays_as_it_came() {
    let out = patch_event(RAW, FRESH, &["SUMMARY", "LOCATION", "DESCRIPTION", "DTSTART", "DTEND", "DURATION"]).unwrap();
    for kept in [
        "X-APPLE-TRAVEL-ADVISORY-BEHAVIOR:AUTOMATIC",
        "ATTACH;FMTTYPE=application/pdf:https://example.org/a-very-long-address-that-is-folded-over\r\n -two-lines.pdf",
        "BEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:Erinnerung\r\nTRIGGER:-PT15M\r\nEND:VALARM",
        "PRODID:-//Example//Server//EN",
        "UID:abc-1",
    ] {
        assert!(out.contains(kept), "{kept} kept:\n{out}");
    }
    assert!(out.contains("SUMMARY:Neu") && !out.contains("SUMMARY:Alt"));
    assert!(out.contains("DTSTART;TZID=Asia/Bangkok:20261202T090000") && !out.contains("20261201T100000"));
    assert!(out.contains("DESCRIPTION:Mit Notiz"), "the event's own description, not the alarm's");
    assert!(!out.contains("LOCATION:"), "a location taken away is gone");
    assert!(out.contains("SEQUENCE:4") && !out.contains("SEQUENCE:3"));
    assert!(out.contains("DTSTAMP:20261122T120000Z") && !out.contains("DTSTAMP:20261101"));
    // The zone it now names is added once, before the event; the one it had stays as it was.
    assert_eq!(out.matches("TZID:Asia/Bangkok").count(), 1);
    assert_eq!(out.matches("BEGIN:VTIMEZONE").count(), 2);
    assert!(out.contains("TZOFFSETFROM:+0200"), "the server's own zone, not the writer's empty one");
    assert!(out.find("TZID:Asia/Bangkok") < out.find("BEGIN:VEVENT"));
    // And it reads back as the changed event.
    let events = crate::parse(&out, &|_| 0).events;
    assert_eq!(events.len(), 1);
    assert_eq!(events.first().map(|e| e.title.as_str()), Some("Neu"));
}

#[test]
fn what_else_changed_is_taken_too_and_the_reminder_is_set_anew() {
    let fresh = FRESH.replace(
        "END:VEVENT",
        "CATEGORIES:Arbeit\r\nCLASS:PRIVATE\r\nRRULE:FREQ=WEEKLY\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:Reminder\r\nTRIGGER:-PT30M\r\nEND:VALARM\r\nEND:VEVENT",
    );
    let raw = RAW.replace("SEQUENCE:3", "SEQUENCE:3\r\nCATEGORIES:Alt\r\nRRULE:FREQ=DAILY");
    let out = patch_event(&raw, &fresh, &["CATEGORIES", "CLASS", "RRULE", "VALARM"]).unwrap();
    for (now, gone) in [("CATEGORIES:Arbeit", "CATEGORIES:Alt"), ("RRULE:FREQ=WEEKLY", "RRULE:FREQ=DAILY"), ("TRIGGER:-PT30M", "TRIGGER:-PT15M")] {
        assert!(out.contains(now) && !out.contains(gone), "{now} instead of {gone}:\n{out}");
    }
    assert!(out.contains("CLASS:PRIVATE"));
    assert_eq!(out.matches("BEGIN:VALARM").count(), 1);
    assert_eq!(out.matches("END:VALARM").count(), 1);
    // Not named: what the server has stays.
    let out = patch_event(&raw, &fresh, &[]).unwrap();
    assert!(out.contains("CATEGORIES:Alt") && out.contains("TRIGGER:-PT15M") && !out.contains("CLASS:"));
    // Taken away: the alarm is gone.
    let out = patch_event(&raw, FRESH, &["VALARM"]).unwrap();
    assert!(!out.contains("VALARM"), "{out}");
}

#[test]
fn a_document_of_more_than_one_event_or_out_of_order_is_not_changed() {
    let two = RAW.replace(
        "END:VEVENT\r\nEND:VCALENDAR",
        "END:VEVENT\r\nBEGIN:VEVENT\r\nUID:abc-1\r\nRECURRENCE-ID:20261208T100000Z\r\nEND:VEVENT\r\nEND:VCALENDAR",
    );
    assert!(patch_event(&two, FRESH, &[]).is_none());
    assert!(patch_event("BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nEND:VCALENDAR\r\n", FRESH, &[]).is_none());
    assert!(patch_event(" folded first\r\n", FRESH, &[]).is_none());
    assert!(patch_event(RAW, "", &[]).is_none());
    // An event inside another component, which nothing would be written into.
    let inside = RAW.replace("BEGIN:VEVENT", "BEGIN:X-FOO\r\nBEGIN:VEVENT").replace("END:VEVENT", "END:VEVENT\r\nEND:X-FOO");
    assert!(patch_event(&inside, FRESH, &["SUMMARY"]).is_none());
}

#[test]
fn what_did_not_change_is_not_written_anew() {
    // A title with a joiner, a place and a description with parameters: only the time changed.
    let raw = RAW.replace("SUMMARY:Alt\r\n", "SUMMARY;LANGUAGE=fa:می\u{200c}خواهم 👩\u{200d}🚀\r\nDESCRIPTION;ALTREP=\"cid:x\":Lang\r\n");
    let out = patch_event(&raw, FRESH, &TIMES).unwrap();
    for kept in ["SUMMARY;LANGUAGE=fa:می\u{200c}خواهم 👩\u{200d}🚀", "DESCRIPTION;ALTREP=\"cid:x\":Lang", "LOCATION:Raum 1"] {
        assert!(out.contains(kept), "{kept} kept:\n{out}");
    }
    assert!(out.contains("20261202T090000") && !out.contains("20261201T100000") && !out.contains("SUMMARY:Neu"));
    // Only the title: the times stay as the server wrote them, and no zone is added.
    let out = patch_event(RAW, FRESH, &["SUMMARY"]).unwrap();
    assert!(out.contains("SUMMARY:Neu") && out.contains("DTSTART;TZID=Europe/Berlin:20261201T100000") && !out.contains("Bangkok"), "{out}");
}

#[test]
fn a_changed_reminder_leaves_the_other_alarms() {
    let alarm = |action: &str, rest: &str| format!("BEGIN:VALARM\r\nACTION:{action}\r\n{rest}END:VALARM\r\n");
    // A placeholder and one after the start (the reader takes neither), the reminder, an e-mail.
    let none = alarm("NONE", "TRIGGER;VALUE=DATE-TIME:19760401T005545Z\r\n");
    let late = alarm("DISPLAY", "TRIGGER:PT5M\r\n");
    let mail = alarm("EMAIL", "TRIGGER:-P1D\r\nATTENDEE:mailto:ada@example.org\r\n");
    let own = alarm("AUDIO", "ACKNOWLEDGED:20261101T080000Z\r\nTRIGGER:-PT15M\r\nX-OWN:kept\r\n");
    let start = RAW.find("BEGIN:VALARM").unwrap();
    let end = RAW.find("END:VEVENT").unwrap();
    let with = |alarms: &str| format!("{}{alarms}{}", &RAW[..start], &RAW[end..]);
    let raw = with(&format!("{none}{late}{own}{mail}"));
    let minutes = |doc: &str| crate::parse(doc, &|_| 0).events[0].reminder_minutes;
    assert_eq!(minutes(&raw), Some(15));
    let fresh = FRESH.replace("END:VEVENT", "BEGIN:VALARM\r\nACTION:DISPLAY\r\nDESCRIPTION:Reminder\r\nTRIGGER:-PT30M\r\nEND:VALARM\r\nEND:VEVENT");
    let out = patch_event(&raw, &fresh, &["VALARM"]).unwrap();
    assert!(out.contains(&format!("{none}{late}")) && out.contains(&mail), "{out}");
    assert!(out.contains("BEGIN:VALARM\r\nACTION:AUDIO\r\nTRIGGER:-PT30M\r\nX-OWN:kept\r\nEND:VALARM\r\n"), "{out}");
    assert_eq!((out.matches("BEGIN:VALARM").count(), minutes(&out)), (4, Some(30)));
    // Taken away: that one alone goes.
    let out = patch_event(&raw, FRESH, &["VALARM"]).unwrap();
    assert!(out.contains(&format!("{none}{late}{mail}")) && !out.contains("X-OWN"), "{out}");
    // None to change: a new one is added, and is what is read.
    let out = patch_event(&with(&format!("{none}{late}")), &fresh, &["VALARM"]).unwrap();
    assert!(out.contains(&format!("{none}{late}")), "{out}");
    assert_eq!(minutes(&out), Some(30));
    assert_eq!(minutes(&patch_event(&with(""), &fresh, &["VALARM"]).unwrap()), Some(30));
}

proptest! {
    #[test]
    fn any_text_never_panics(raw in ".{0,400}", fresh in ".{0,400}") {
        let _ = (patch_event(&raw, &fresh, &[]), shape(&raw), shape(&RAW.replace("SUMMARY:Alt", &raw)));
        let _ = patch_event(&raw, FRESH, &[]);
        let _ = patch_event(RAW, &fresh, &["VALARM"]);
        let _ = patch_event(&RAW.replace("TRIGGER:-PT15M", &raw), FRESH, &["VALARM", "DTSTART"]);
    }
}

/// What decides whether an event read from a document shows all of it (#209 D6): the events, the
/// people and the days of its own the document has, not what a reader makes of them.
#[test]
fn a_documents_shape_is_what_it_says_not_what_is_read_of_it() {
    let with = |extra: &str| RAW.replace("SUMMARY:Alt\r\n", &format!("SUMMARY:Alt\r\n{extra}"));
    let one = Shape { events: 1, ..Shape::default() };
    assert_eq!(shape(RAW), Some(one.clone()));
    // An organizer alone counts, and so does a person named by no address.
    for people in ["ORGANIZER:urn:uuid:77aa\r\n", "ATTENDEE;PARTSTAT=ACCEPTED:urn:uuid:5f0c\r\n"] {
        assert_eq!(shape(&with(people)), Some(Shape { people: true, ..one.clone() }), "{people}");
    }
    // Somebody an alarm writes to is not a person of the event.
    let mail = "BEGIN:VALARM\r\nACTION:EMAIL\r\nATTENDEE:mailto:ada@example.org\r\nTRIGGER:-PT1H\r\nEND:VALARM\r\nEND:VEVENT";
    assert_eq!(shape(&RAW.replace("END:VEVENT", mail)), Some(one.clone()));
    for days in ["RDATE:20261203T090000Z\r\n", "EXRULE:FREQ=DAILY;COUNT=2\r\n", "recurrence-id:20261201T090000Z\r\n"] {
        assert_eq!(shape(&with(days)), Some(Shape { own_days: true, ..one.clone() }), "{days}");
    }
    assert_eq!(shape(&with("RRULE:FREQ=HOURLY\r\nRRULE:FREQ=DAILY\r\n")), Some(Shape { rules: 2, ..one.clone() }));
    let second = "BEGIN:VEVENT\r\nUID:abc-2\r\nEND:VEVENT\r\nEND:VCALENDAR";
    assert_eq!(shape(&RAW.replace("END:VCALENDAR", second)), Some(Shape { events: 2, ..one }));
    assert_eq!(shape(&RAW.replace("END:VEVENT\r\n", "")), None, "a component left open");
}
