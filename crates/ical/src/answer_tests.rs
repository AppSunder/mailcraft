// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The owner's answer written into a server's document: what changes, what never does, and what
//! is refused.

use mailcraft_model::Response;

use super::*;

const ME: &str = "ada@example.org";

/// A meeting as a server might keep it: people by address and by principal, an alarm that mails
/// the owner (an `ATTENDEE` that is none of the meeting's), folds and another program's lines.
fn meeting(mine: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nX-WR:1\r\nBEGIN:VEVENT\r\nUID:m1\r\nDTSTAMP:20261101T000000Z\r\nSEQUENCE:3\r\nDTSTART:20261120T100000Z\r\n\
SUMMARY:Pl\u{e4}ne ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:{ME}\r\nORGANIZER;CN=\"Bo; the: boss\":mailto:bo@example.org\r\n{mine}\r\n\
ATTENDEE;PARTSTAT=NEEDS-ACTION;CN=Cy:mailto:cy@example.org\r\nX-KEEP;A=\"b;c\":  two  spaces \r\nBEGIN:VALARM\r\nACTION:EMAIL\r\nTRIGGER:-PT5M\r\n\
ATTENDEE:mailto:{ME}\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

fn series() -> String {
    let part = |extra: &str, stat: &str| {
        format!(
            "BEGIN:VEVENT\r\nUID:s1\r\n{extra}\r\nORGANIZER:mailto:bo@example.org\r\nATTENDEE;PARTSTAT={stat};RSVP=TRUE:mailto:{ME}\r\nEND:VEVENT\r\n"
        )
    };
    format!(
        "BEGIN:VCALENDAR\r\n{}{}{}END:VCALENDAR\r\n",
        part("DTSTART:20261102T100000Z\r\nRRULE:FREQ=WEEKLY", "ACCEPTED"),
        part("RECURRENCE-ID:20261109T100000Z\r\nDTSTART:20261110T100000Z", "NEEDS-ACTION"),
        part("RECURRENCE-ID;RANGE=THISANDFUTURE:20261116T100000Z\r\nDTSTART:20261117T100000Z", "NEEDS-ACTION"),
    )
}

#[test]
fn only_the_owners_partstat_changes() {
    for (response, word) in [(Response::Accepted, "ACCEPTED"), (Response::Tentative, "TENTATIVE"), (Response::Declined, "DECLINED")] {
        let line = |word: &str| format!("ATTENDEE;RSVP=TRUE;PARTSTAT={word};CN=Ada:MAILTO:Ada@Example.org");
        let out = answer(&meeting(&line("NEEDS-ACTION")), ME, None, response).unwrap();
        assert_eq!(out, meeting(&line(word)), "byte for byte the same but for the one value");
        assert_eq!(answered(&out, ME, None), Ok(response));
    }
}

#[test]
fn an_attendee_known_by_a_principal_is_found_by_its_email() {
    let line = |word: &str| format!("ATTENDEE;CN=Ada;EMAIL=ada@example.org;PARTSTAT={word}:/123456/principal/");
    assert_eq!(answer(&meeting(&line("NEEDS-ACTION")), ME, None, Response::Accepted).unwrap(), meeting(&line("ACCEPTED")));
    // And is read as the person with that address, not with the principal's path for one.
    let event = crate::parse(&meeting(&line("ACCEPTED")), &|_| 0).events.remove(0);
    assert!(event.attendees.iter().any(|a| a.address.email == ME && a.response == Response::Accepted), "{:?}", event.attendees);
}

#[test]
fn folds_stay_where_they_are_and_one_through_the_value_goes_with_it() {
    let folded = "ATTENDEE;CN=A\r\n da;PARTSTAT=NEEDS\r\n -ACTION;ROLE=REQ-PARTIC\r\n IPANT:mailto:ada@exam\r\n ple.org";
    let after = "ATTENDEE;CN=A\r\n da;PARTSTAT=DECLINED;ROLE=REQ-PARTIC\r\n IPANT:mailto:ada@exam\r\n ple.org";
    assert_eq!(answer(&meeting(folded), ME, None, Response::Declined).unwrap(), meeting(after));
    // A fold right before the value, and one right after it.
    let (folded, after) =
        ("ATTENDEE;PARTSTAT=\r\n TENTATIVE\r\n :mailto:ada@example.org", "ATTENDEE;PARTSTAT=\r\n ACCEPTED\r\n :mailto:ada@example.org");
    assert_eq!(answer(&meeting(folded), ME, None, Response::Accepted).unwrap(), meeting(after));
}

#[test]
fn a_line_without_an_answer_gets_one_and_no_line_grows_too_long() {
    let out = answer(&meeting("ATTENDEE:mailto:ada@example.org"), ME, None, Response::Accepted).unwrap();
    assert_eq!(out, meeting("ATTENDEE;PARTSTAT=ACCEPTED:mailto:ada@example.org"));
    let long = format!("ATTENDEE;CN={}:mailto:ada@example.org", "a".repeat(LINE - 36));
    assert_eq!(long.len(), LINE - 1);
    let out = answer(&meeting(&long), ME, None, Response::Accepted).unwrap();
    assert!(out.contains("ATTENDEE\r\n ;PARTSTAT=ACCEPTED;CN="), "{out}");
    assert_eq!(answered(&out, ME, None), Ok(Response::Accepted));
}

#[test]
fn bare_line_feeds_end_as_a_calendars_lines_do() {
    let crlf = meeting("ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:ada@example.org");
    let out = answer(&crlf.replace("\r\n", "\n"), ME, None, Response::Accepted).unwrap();
    assert_eq!(out, meeting("ATTENDEE;PARTSTAT=ACCEPTED:mailto:ada@example.org"));
}

#[test]
fn a_series_and_a_changed_day_of_it_are_answered_apart() {
    let doc = series();
    let whole = answer(&doc, ME, None, Response::Declined).unwrap();
    assert_eq!(whole, doc.replacen("PARTSTAT=ACCEPTED", "PARTSTAT=DECLINED", 1));
    let day = answer(&doc, ME, Some("20261109T100000Z"), Response::Accepted).unwrap();
    assert_eq!(day, doc.replacen("PARTSTAT=NEEDS-ACTION", "PARTSTAT=ACCEPTED", 1));
    assert_eq!((answered(&day, ME, None), answered(&day, ME, Some("20261109T100000Z"))), (Ok(Response::Accepted), Ok(Response::Accepted)));
    // A day with no component of its own, and one that stands for those after it.
    assert_eq!(answer(&doc, ME, Some("20261123T100000Z"), Response::Accepted), Err(AnswerError::NoSuchDay));
    assert_eq!(answer(&doc, ME, Some("20261116T100000Z"), Response::Accepted), Err(AnswerError::NoSuchDay));
}

#[test]
fn what_is_not_plain_is_refused() {
    let mine = "ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:ada@example.org";
    let cases: Vec<(String, AnswerError)> = vec![
        (meeting("X-NOBODY:1"), AnswerError::NotInvited),
        (meeting("ATTENDEE:mailto:ada@example.org.evil.example"), AnswerError::NotInvited),
        (meeting(&format!("{mine}\r\n{mine}")), AnswerError::Several),
        (meeting(&format!("{mine}\r\nATTENDEE;EMAIL=ada@example.org:/1/principal/")), AnswerError::Several),
        (meeting("ATTENDEE;EMAIL=ada@example.org:mailto:mallory@example.org"), AnswerError::Several),
        (meeting("ATTENDEE;SCHEDULE-AGENT=CLIENT:mailto:ada@example.org"), AnswerError::NotSentByServer),
        (meeting("ATTENDEE;schedule-agent=\"none\":mailto:ada@example.org"), AnswerError::NotSentByServer),
        (meeting("ATTENDEE;SCHEDULE-AGENT=X-LATER:mailto:ada@example.org"), AnswerError::NotSentByServer),
        (meeting(mine).replace("ORGANIZER;", "ORGANIZER;SCHEDULE-AGENT=CLIENT;"), AnswerError::NotSentByServer),
        (meeting(mine).replace("mailto:bo@", "mailto:ada@"), AnswerError::NoOrganizer),
        (meeting(mine).replace("ORGANIZER;", "X-ORGANIZER;"), AnswerError::NoOrganizer),
        (meeting("ATTENDEE;PARTSTAT=DELEGATED;DELEGATED-TO=\"mailto:cy@example.org\":mailto:ada@example.org"), AnswerError::Delegated),
        (meeting("ATTENDEE;PARTSTAT=ACCEPTED;PARTSTAT=DECLINED:mailto:ada@example.org"), AnswerError::Unreadable),
        (meeting(mine).replace("UID:m1\r\n", ""), AnswerError::Unreadable),
        (meeting(mine).replace("END:VCALENDAR\r\n", ""), AnswerError::Unreadable),
        (meeting(mine).replace("Pl\u{e4}ne", "Pl\u{fffd}ne"), AnswerError::Unreadable),
        (meeting(mine).repeat(2), AnswerError::Unreadable),
        (String::new(), AnswerError::Unreadable),
        ("ATTENDEE:mailto:ada@example.org".into(), AnswerError::Unreadable),
    ];
    for (doc, why) in cases {
        assert_eq!(answer(&doc, ME, None, Response::Accepted), Err(why), "{doc}");
    }
    assert_eq!(answer(&meeting(mine), "", None, Response::Accepted), Err(AnswerError::Unreadable));
    assert_eq!(answer(&meeting(mine), ME, None, Response::None), Err(AnswerError::Unreadable));
}

#[test]
fn a_document_cut_or_changed_anywhere_never_panics_and_never_changes_more() {
    let doc = series() + &meeting("ATTENDEE;CN=\u{1F600};PARTSTAT=NEEDS\r\n -ACTION:mailto:ada@example.org");
    for at in (0..doc.len()).filter(|at| doc.is_char_boundary(*at)) {
        let (head, tail) = doc.split_at(at);
        for junk in ["", "\"", ";", ":", "\r\n ", "\n\n", "=", "\u{0}", "BEGIN:VEVENT\r\n"] {
            for text in [head.to_string() + junk, tail.to_string(), format!("{head}{junk}{tail}")] {
                let _ = answer(&text, ME, Some("20261109T100000Z"), Response::Tentative);
            }
        }
    }
    let single = meeting("ATTENDEE;CN=\u{1F600};PARTSTAT=NEEDS\r\n -ACTION:mailto:ada@example.org");
    for at in (0..single.len()).filter(|at| single.is_char_boundary(*at)) {
        let (head, tail) = single.split_at(at);
        if head.ends_with('\r') {
            continue;
        }
        let text = format!("{head}\r\n {tail}");
        // A fold put in anywhere but inside a line break: the same document, answered the same.
        if let Ok(out) = answer(&text, ME, None, Response::Declined) {
            let flat = |s: &str| s.replace("\r\n ", "");
            assert_eq!(flat(&out), flat(&single).replace("\u{1F600};PARTSTAT=NEEDS-ACTION", "\u{1F600};PARTSTAT=DECLINED"), "at {at}");
        }
    }
}
