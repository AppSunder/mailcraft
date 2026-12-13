// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Answering a meeting on a calendar server (#209): what is asked of the owner first, what goes to
//! the server, and that no answer is given twice, mailed as well, or lost without a word. (With a
//! server in the process: `apps/mailcraft-cli/tests/dav_answers.rs`.)

use mailcraft_model::{
    Address, Attachment, DavAsk, DavCalendar, DavChange, DavDownload, DavListing, DavProblem, DavPutOver, DavRead, DavReadState, DavUpdated, Event,
    FolderKind, Id, Message, Response, ShowAs,
};
use serde_json::{Value, json};

use crate::Session;

const COLLECTION: &str = "https://dav.example.org/cal/ada/work/";

/// A folder of a test's own, gone with it.
struct Kept(std::path::PathBuf);

impl Drop for Kept {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn href() -> String {
    format!("{COLLECTION}m.ics")
}

/// Bo's meeting, where Ada's line is `mine`.
fn meeting(mine: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:m1\r\nDTSTART:20261120T100000Z\r\nDTEND:20261120T110000Z\r\nSUMMARY:Review\r\n\
ORGANIZER:mailto:bo@example.org\r\n{mine}\r\nATTENDEE;PARTSTAT=ACCEPTED:mailto:cy@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

fn said(partstat: &str) -> String {
    meeting(&format!("ATTENDEE;PARTSTAT={partstat};RSVP=TRUE:mailto:ada@example.org"))
}

/// A weekly series of Bo's with one day changed.
fn series(whole: &str, day: &str) -> String {
    let part = |lines: &str, stat: &str, title: &str| {
        format!(
            "BEGIN:VEVENT\r\nUID:s1\r\n{lines}\r\nDURATION:PT1H\r\nSUMMARY:{title}\r\nORGANIZER:mailto:bo@example.org\r\nATTENDEE;PARTSTAT={stat}:mailto:ada@example.org\r\nEND:VEVENT\r\n"
        )
    };
    let master = part("DTSTART:20261102T100000Z\r\nRRULE:FREQ=WEEKLY;COUNT=6", whole, "Weekly");
    let moved = part("RECURRENCE-ID:20261109T100000Z\r\nDTSTART:20261110T100000Z", day, "Moved");
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{master}{moved}END:VCALENDAR\r\n")
}

fn change(etag: &str, raw: &str) -> DavChange {
    DavChange { href: href(), etag: etag.into(), raw: Some(raw.into()), gone: false }
}

fn listing(schedules: Option<bool>) -> DavListing {
    let work = DavCalendar { href: COLLECTION.into(), name: "Work".into(), read_only: false, schedules, ..Default::default() };
    DavListing { calendars: vec![work], complete: true, capped: false }
}

fn run(s: &mut Session, id: &str, params: Value) -> Value {
    s.run(id, &params).unwrap_or_else(|e| panic!("{id} {params}: {e}"))
}

fn refusal(s: &mut Session, id: &str, params: Value) -> String {
    s.run(id, &params).expect_err(&format!("{id} {params} is refused")).to_string()
}

/// A run's end: what the server made of the answers, and what was read.
fn apply(s: &mut Session, account: Id, listing: Option<DavListing>, answered: Option<DavPutOver>, changes: Vec<DavChange>) -> Value {
    let a = s.mailbox.account(account).unwrap();
    let (server, email) = (a.dav.as_ref().unwrap().identity(&a.email), a.email.clone());
    let read = DavRead { href: COLLECTION.into(), state: DavReadState::Read, complete: true, sync_token: "t".into(), changes, ..Default::default() };
    let download = DavDownload {
        account,
        email,
        server,
        generation: s.dav_generation.get(&account).copied().unwrap_or(0),
        listing,
        collections: vec![read],
        answered: answered.map(|outcome| DavUpdated { href: href(), outcome }).into_iter().collect(),
        ..Default::default()
    };
    run(s, "sync.applyDav", json!({"result": download}))
}

fn ask(s: &mut Session, account: Id) -> DavAsk {
    serde_json::from_value(run(s, "sync.davRequest", json!({"account": account}))["ask"].clone()).unwrap()
}

/// Ada's mailbox with the account's calendar read from a server that tells organizers the
/// answers, and `doc` in it under the ETag "1".
fn with(doc: &str) -> (Session, Id, Kept) {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("mc-dav-answers-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::empty();
    s.switch_dav(Some("1"));
    s.clock.offset = Some(0);
    // Sunday 2026-11-01, noon.
    s.clock.now = Some(1_793_534_400);
    s.path = Some(dir.join("mailbox.mailcraft"));
    let params = json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}});
    let account = run(&mut s, "account.add", params)["id"].as_u64().unwrap();
    run(&mut s, "account.davSet", json!({"id": account, "calendarHomes": ["https://dav.example.org/cal/ada/"]}));
    apply(&mut s, account, Some(listing(Some(true))), None, vec![change("\"1\"", doc)]);
    (s, account, Kept(dir))
}

fn titled(s: &Session, title: &str) -> Event {
    s.mailbox.events.values().find(|e| e.title == title).map(|e| Event::clone(e)).unwrap_or_else(|| panic!("no event {title}"))
}

fn answer_of(s: &Session, title: &str) -> Response {
    titled(s, title).attendees.iter().find(|a| a.address.email == "ada@example.org").unwrap().response
}

fn accept(s: &mut Session, title: &str) -> Value {
    let id = titled(s, title).id;
    run(s, "calendar.respond", json!({"id": id, "response": "accept", "send": true}))
}

fn outbox(s: &Session) -> usize {
    s.mailbox.messages.values().filter(|m| s.mailbox.folder(m.folder).is_some_and(|f| f.kind == FolderKind::Outbox)).count()
}

#[test]
fn an_answer_goes_once_and_is_through_when_the_server_shows_it() {
    for (code, word, response) in
        [("accept", "ACCEPTED", Response::Accepted), ("tentative", "TENTATIVE", Response::Tentative), ("decline", "DECLINED", Response::Declined)]
    {
        let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
        let id = titled(&s, "Review").id;
        let told = run(&mut s, "calendar.respond", json!({"id": id, "response": code, "send": true}));
        assert_eq!(told, json!({"id": id, "response": response, "sent": true}));
        // (A declined meeting stays, as it does on the server; how it shows there is untouched.)
        assert_eq!((answer_of(&s, "Review"), titled(&s, "Review").show_as), (response, ShowAs::Busy));
        let going = ask(&mut s, account).answers;
        assert_eq!(going.len(), 1);
        assert_eq!((going[0].href.as_str(), going[0].etag.as_str(), going[0].body.as_str()), (href().as_str(), "\"1\"", said(word).as_str()));
        // The put's own word is not enough: until the meeting is read, nothing is given again.
        let took = apply(&mut s, account, None, Some(DavPutOver::Done), vec![]);
        assert_eq!(took["unanswered"], json!([]));
        let next = ask(&mut s, account);
        assert!(next.answers.is_empty());
        assert!(next.collections[0].known.is_empty() && next.collections[0].sync_token.is_empty(), "the meeting is read again");
        // (The server adds what it made of the sending.)
        let shown = said(word).replace("RSVP=TRUE", "SCHEDULE-STATUS=\"2.0\"");
        let took = apply(&mut s, account, None, None, vec![change("\"2\"", &shown)]);
        assert_eq!((took["sent"].clone(), took["unanswered"].clone()), (json!(1), json!([])));
        assert!(s.mailbox.event_changes.is_empty());
        assert_eq!((answer_of(&s, "Review"), titled(&s, "Review").origin.change_key.as_str()), (response, "\"2\""));
        assert!(ask(&mut s, account).answers.is_empty());
        assert_eq!(outbox(&s), 0, "the server tells the organizer: nothing is mailed");
    }
}

#[test]
fn nothing_goes_without_the_owners_yes_and_what_the_server_cant_do_is_refused() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    let id = titled(&s, "Review").id;
    for (more, words) in [
        (json!({}), "\"send\": true"),
        (json!({"send": false}), "\"send\": true"),
        (json!({"send": true, "comment": "Late"}), "without a note"),
        (json!({"send": true, "propose": {"start": "2026-11-21T10:00", "end": "2026-11-21T11:00"}}), "can't be proposed"),
    ] {
        let mut params = json!({"id": id, "response": "tentative"});
        params.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        assert!(refusal(&mut s, "calendar.respond", params.clone()).contains(words), "{params}");
    }
    assert!(s.mailbox.event_changes.is_empty() && ask(&mut s, account).answers.is_empty());
    assert_eq!(answer_of(&s, "Review"), Response::None);
    // Every other change of the meeting stays refused.
    for (command, params) in [
        ("calendar.edit", json!({"id": id, "title": "Mine", "send": true})),
        ("calendar.move", json!({"id": id, "start": "2026-11-21T10:00", "send": true})),
        ("calendar.delete", json!({"id": id, "send": true})),
        ("calendar.delete", json!({"id": id, "decline": true, "send": true})),
        ("calendar.showAs", json!({"id": id, "value": "free"})),
        ("calendar.reminder", json!({"id": id, "minutes": 5})),
    ] {
        refusal(&mut s, command, params);
    }
    // Switched off, it is as any meeting there.
    s.dav_writes = false;
    refusal(&mut s, "calendar.respond", json!({"id": id, "response": "accept", "send": true}));
}

#[test]
fn a_meeting_is_answered_only_where_the_server_says_it_tells_the_organizer() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    let id = titled(&s, "Review").id;
    let params = json!({"id": id, "response": "accept", "send": true});
    // Said not to be so any more; a listing that doesn't say leaves what is known.
    apply(&mut s, account, Some(listing(Some(false))), None, vec![]);
    assert!(refusal(&mut s, "calendar.respond", params.clone()).contains("doesn't send your answer"));
    apply(&mut s, account, Some(listing(None)), None, vec![]);
    refusal(&mut s, "calendar.respond", params.clone());
    apply(&mut s, account, Some(listing(Some(true))), None, vec![]);
    apply(&mut s, account, Some(listing(None)), None, vec![]);
    run(&mut s, "calendar.respond", params);
}

#[test]
fn a_document_that_doesnt_say_plainly_who_the_owner_is_is_refused() {
    let mine = "ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:ada@example.org";
    for (line, words) in [
        ("X-NOBODY:1".to_string(), "isn't among the people invited"),
        (format!("{mine}\r\nATTENDEE;EMAIL=ada@example.org:/1/principal/"), "doesn't say plainly"),
        ("ATTENDEE;SCHEDULE-AGENT=CLIENT:mailto:ada@example.org".into(), "doesn't send your answer"),
        ("ATTENDEE;SCHEDULE-AGENT=NONE:mailto:ada@example.org".into(), "doesn't send your answer"),
    ] {
        let (mut s, account, _kept) = with(&meeting(&line));
        let id = titled(&s, "Review").id;
        let said = refusal(&mut s, "calendar.respond", json!({"id": id, "response": "accept", "send": true}));
        assert!(said.contains(words), "{said}");
        assert!(ask(&mut s, account).answers.is_empty());
    }
    // Without the document, or a strong ETag to answer over, neither.
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    let params = json!({"id": titled(&s, "Review").id, "response": "accept", "send": true});
    let file = s.path.take();
    assert!(refusal(&mut s, "calendar.respond", params.clone()).contains("hasn't been read whole"));
    s.path = file;
    apply(&mut s, account, None, None, vec![change("W/\"2\"", &said("NEEDS-ACTION"))]);
    assert!(refusal(&mut s, "calendar.respond", params).contains("hasn't been read whole"));
}

#[test]
fn a_changed_mind_before_it_leaves_is_one_answer_and_the_same_answer_is_none() {
    let (mut s, account, _kept) = with(&said("TENTATIVE"));
    let id = titled(&s, "Review").id;
    accept(&mut s, "Review");
    run(&mut s, "calendar.respond", json!({"id": id, "response": "decline", "send": true}));
    assert_eq!(s.mailbox.event_changes.len(), 1);
    // Back to what the server has: nothing is left to send.
    let told = run(&mut s, "calendar.respond", json!({"id": id, "response": "tentative", "send": true}));
    assert_eq!(told["sent"], false);
    assert!(s.mailbox.event_changes.is_empty());
    assert_eq!(answer_of(&s, "Review"), Response::Tentative);
    // Undone before it leaves, it never does; once it has left, it can't be undone or given anew.
    accept(&mut s, "Review");
    run(&mut s, "edit.undo", json!({}));
    assert!(ask(&mut s, account).answers.is_empty());
    accept(&mut s, "Review");
    assert_eq!(ask(&mut s, account).answers.len(), 1);
    assert!(s.run("edit.undo", &json!({})).is_err());
    assert!(refusal(&mut s, "calendar.respond", json!({"id": id, "response": "decline", "send": true})).contains("still on its way"));
}

#[test]
fn an_answer_whose_word_was_lost_is_settled_by_reading_the_meeting() {
    // It had arrived: through, with nothing given again.
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    assert_eq!(ask(&mut s, account).answers.len(), 1);
    apply(&mut s, account, None, Some(DavPutOver::NotNow), vec![]);
    assert!(ask(&mut s, account).answers.is_empty());
    let took = apply(&mut s, account, None, None, vec![change("\"2\"", &said("ACCEPTED"))]);
    assert_eq!((took["sent"].clone(), took["unanswered"].clone()), (json!(1), json!([])));
    assert!(ask(&mut s, account).answers.is_empty());

    // It hadn't: the very version it was made on is still there, so it goes again, after a wait.
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    for round in 0..super::dav_answers::MAX_TRIES {
        s.clock.now = s.clock.now.map(|now| now + 90_000);
        assert_eq!(ask(&mut s, account).answers.len(), 1, "round {round}");
        apply(&mut s, account, None, Some(DavPutOver::NotNow), vec![]);
        assert!(ask(&mut s, account).answers.is_empty());
        let took = apply(&mut s, account, None, None, vec![change("\"1\"", &said("NEEDS-ACTION"))]);
        let last = round + 1 == super::dav_answers::MAX_TRIES;
        assert_eq!(took["unanswered"], if last { json!(["Review"]) } else { json!([]) });
        assert!(ask(&mut s, account).answers.is_empty(), "not at once");
    }
    // Not for ever: given up, the meeting as the server has it.
    assert!(s.mailbox.event_changes.is_empty());
    assert_eq!(answer_of(&s, "Review"), Response::None);
}

#[test]
fn an_answer_the_server_doesnt_take_is_given_up_and_the_owner_told() {
    let other = said("NEEDS-ACTION").replace("SUMMARY:Review", "SUMMARY:Review, moved");
    // Refused; changed there since (the read brings it at once, or at the next run); taken, but
    // the meeting shows another answer; gone.
    let cases: Vec<(DavPutOver, Vec<DavChange>, &str)> = vec![
        (DavPutOver::Refused, vec![], "Review"),
        (DavPutOver::Conflict, vec![change("\"2\"", &other)], "Review, moved"),
        (DavPutOver::NotNow, vec![change("\"2\"", &other)], "Review, moved"),
        (DavPutOver::Done, vec![change("\"2\"", &other)], "Review, moved"),
        (DavPutOver::Conflict, vec![DavChange { href: href(), gone: true, ..Default::default() }], ""),
    ];
    for (outcome, changes, title) in cases {
        let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
        accept(&mut s, "Review");
        ask(&mut s, account);
        let took = apply(&mut s, account, None, Some(outcome), changes);
        assert_eq!(took["unanswered"], json!(["Review"]), "{outcome:?}");
        assert!(s.mailbox.event_changes.is_empty(), "{outcome:?}");
        if title.is_empty() {
            assert!(s.mailbox.events.is_empty());
        } else {
            assert_eq!(answer_of(&s, title), Response::None, "{outcome:?}");
        }
        let next = ask(&mut s, account);
        assert!(next.answers.is_empty(), "{outcome:?}");
        assert!(next.collections[0].sync_token.is_empty(), "{outcome:?}: read again");
    }
    // Changed there with the answer in it already (given elsewhere): that is what was wanted.
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    ask(&mut s, account);
    let took = apply(&mut s, account, None, Some(DavPutOver::Conflict), vec![change("\"2\"", &said("ACCEPTED"))]);
    assert_eq!(took["unanswered"], json!([]));
    assert_eq!(answer_of(&s, "Review"), Response::Accepted);
    // A meeting changed there before the answer left: the owner answered another version.
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    let took = apply(&mut s, account, None, None, vec![change("\"2\"", &other)]);
    assert_eq!(took["unanswered"], json!(["Review"]));
    assert!(ask(&mut s, account).answers.is_empty());
    // Taken, and the server took the declined meeting away: nothing to tell.
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    let id = titled(&s, "Review").id;
    run(&mut s, "calendar.respond", json!({"id": id, "response": "decline", "send": true}));
    ask(&mut s, account);
    let gone = DavChange { href: href(), gone: true, ..Default::default() };
    assert_eq!(apply(&mut s, account, None, Some(DavPutOver::Done), vec![gone])["unanswered"], json!([]));
    assert!(s.mailbox.events.is_empty() && s.mailbox.event_changes.is_empty());
}

#[test]
fn an_answer_that_can_no_longer_be_written_is_given_up_not_kept_for_ever() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    apply(&mut s, account, Some(listing(Some(false))), None, vec![]);
    assert!(s.mailbox.event_changes.is_empty());
    assert_eq!(answer_of(&s, "Review"), Response::None);
    // Its calendar isn't there any more.
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    ask(&mut s, account);
    let none = DavListing { calendars: vec![], complete: true, capped: false };
    let took = apply(&mut s, account, Some(none.clone()), None, vec![]);
    assert_eq!(took["unanswered"], json!(["Review"]));
    apply(&mut s, account, Some(none), None, vec![]);
    assert!(s.mailbox.events.is_empty());
}

#[test]
fn a_series_is_answered_whole_and_a_changed_day_of_it_on_its_own() {
    let doc = series("NEEDS-ACTION", "TENTATIVE");
    let (mut s, account, _kept) = with(&doc);
    let (whole, moved) = (titled(&s, "Weekly"), titled(&s, "Moved"));
    for day in ["2026-11-16", "2026-11-02"] {
        let params = json!({"id": whole.id, "response": "accept", "send": true, "scope": "occurrence", "occurrence": day});
        assert!(refusal(&mut s, "calendar.respond", params).contains("One day of a series"));
    }
    accept(&mut s, "Weekly");
    // (They are one document there: one answer at a time.)
    assert!(refusal(&mut s, "calendar.respond", json!({"id": moved.id, "response": "accept", "send": true})).contains("still on its way"));
    assert_eq!(ask(&mut s, account).answers[0].body, series("ACCEPTED", "TENTATIVE"));
    apply(&mut s, account, None, Some(DavPutOver::Done), vec![change("\"2\"", &series("ACCEPTED", "TENTATIVE"))]);
    assert_eq!((answer_of(&s, "Weekly"), answer_of(&s, "Moved")), (Response::Accepted, Response::Tentative));
    run(&mut s, "calendar.respond", json!({"id": moved.id, "response": "decline", "send": true}));
    let going = ask(&mut s, account).answers;
    assert_eq!((going[0].href.clone(), going[0].etag.as_str(), going[0].body.clone()), (href(), "\"2\"", series("ACCEPTED", "DECLINED")));
    let took = apply(&mut s, account, None, Some(DavPutOver::Done), vec![change("\"3\"", &series("ACCEPTED", "DECLINED"))]);
    assert_eq!(took["unanswered"], json!([]));
    assert_eq!(answer_of(&s, "Moved"), Response::Declined);
}

#[test]
fn an_invitation_to_one_day_alone_is_answered_for_that_day() {
    let doc = said("NEEDS-ACTION").replace("UID:m1\r\n", "UID:m1\r\nRECURRENCE-ID:20261120T100000Z\r\n");
    let (mut s, account, _kept) = with(&doc);
    accept(&mut s, "Review");
    assert_eq!(ask(&mut s, account).answers[0].body, doc.replace("NEEDS-ACTION", "ACCEPTED"));
}

/// Bo's invitation to the meeting, in the Inbox.
fn invitation(s: &mut Session, account: Id) -> Id {
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let ics = said("NEEDS-ACTION").replace("VERSION:2.0\r\n", "VERSION:2.0\r\nMETHOD:REQUEST\r\n");
    let message = Message {
        folder,
        message_id: "i1@example.org".into(),
        from: Address::new("Bo", "bo@example.org"),
        to: vec![Address::new("Ada", "ada@example.org")],
        subject: "Review".into(),
        attachments: vec![Attachment::new("invite.ics", "text/calendar", ics.into_bytes())],
        ..Default::default()
    };
    s.mailbox.add_message(message).unwrap()
}

#[test]
fn the_invitation_in_the_mail_is_answered_through_the_server_and_never_mailed_too() {
    // (A JMAP account's invitations are mailed when no server takes the answer.)
    for jmap in [false, true] {
        let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
        if jmap {
            s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Jmap;
        }
        let message = invitation(&mut s, account);
        let told = run(&mut s, "calendar.invitation", json!({"message": message}));
        assert_eq!(
            (told["answerable"].clone(), told["serverTells"].clone(), told["canPropose"].clone(), told["canSend"].clone()),
            (json!(true), json!(true), json!(false), json!(true)),
            "jmap: {jmap}"
        );
        for more in [json!({"send": false}), json!({}), json!({"send": true, "comment": "Hm"})] {
            let mut params = json!({"message": message, "response": "accept"});
            params.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            refusal(&mut s, "calendar.respond", params);
        }
        let told = run(&mut s, "calendar.respond", json!({"message": message, "response": "accept", "send": true}));
        assert_eq!((told["onServer"].clone(), outbox(&s)), (json!(true), 0), "jmap: {jmap}");
        assert_eq!(ask(&mut s, account).answers.len(), 1);
        // While it is on its way, and once it is through, the message mails nothing either.
        refusal(&mut s, "calendar.respond", json!({"message": message, "response": "accept", "send": true}));
        apply(&mut s, account, None, Some(DavPutOver::Done), vec![change("\"2\"", &said("ACCEPTED"))]);
        let again = run(&mut s, "calendar.respond", json!({"message": message, "response": "accept", "send": true}));
        assert_eq!((again["onServer"].clone(), again["sent"].clone()), (json!(true), json!(false)));
        assert!(ask(&mut s, account).answers.is_empty());
        assert_eq!((outbox(&s), s.mailbox.events.len()), (0, 1), "jmap: {jmap}");
    }
}

#[test]
fn where_the_server_doesnt_tell_the_organizer_the_invitation_is_mailed_and_nothing_put() {
    // Not said to by the server, and by its document.
    for (schedules, doc) in
        [(false, said("NEEDS-ACTION")), (true, meeting("ATTENDEE;SCHEDULE-AGENT=CLIENT;PARTSTAT=NEEDS-ACTION:mailto:ada@example.org"))]
    {
        let (mut s, account, _kept) = with(&doc);
        apply(&mut s, account, Some(listing(Some(schedules))), None, vec![]);
        s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Jmap;
        let message = invitation(&mut s, account);
        let told = run(&mut s, "calendar.invitation", json!({"message": message}));
        assert_eq!((told["serverTells"].clone(), told["answerable"].clone()), (json!(false), json!(true)));
        run(&mut s, "calendar.respond", json!({"message": message, "response": "accept", "send": true}));
        assert_eq!(outbox(&s), 1);
        assert!(ask(&mut s, account).answers.is_empty());
    }
}

#[test]
fn a_forged_invitation_with_the_meetings_id_answers_nothing() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    let message = invitation(&mut s, account);
    s.mailbox.message_mut(message).unwrap().from = Address::new("Bo", "mallory@example.net");
    refusal(&mut s, "calendar.respond", json!({"message": message, "response": "decline", "send": true}));
    assert!(ask(&mut s, account).answers.is_empty());
}

#[test]
fn an_answer_that_goes_with_the_servers_settings_is_named() {
    let elsewhere = json!(["https://other.example.org/cal/ada/"]);
    for left in [false, true] {
        for command in ["account.davSet", "account.davOff"] {
            let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
            accept(&mut s, "Review");
            if left {
                assert_eq!(ask(&mut s, account).answers.len(), 1);
            }
            // The settings saved as they were drop nothing.
            let same = run(&mut s, "account.davSet", json!({"id": account, "calendarHomes": ["https://dav.example.org/cal/ada/"]}));
            assert_eq!((same["unanswered"].clone(), s.mailbox.event_changes.len()), (json!([]), 1));
            let mut params = json!({"id": account});
            if command == "account.davSet" {
                params["calendarHomes"] = elsewhere.clone();
            }
            let told = run(&mut s, command, params);
            assert_eq!(told["unanswered"], json!(["Review"]), "{command}, left: {left}");
            assert!(s.mailbox.event_changes.is_empty());
        }
    }
    // Nothing waited: nothing is named.
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    assert_eq!(run(&mut s, "account.davOff", json!({"id": account}))["unanswered"], json!([]));
}

/// A run that brought nothing of the calendar, and what it stopped at.
fn unread(s: &mut Session, account: Id, problem: DavProblem) -> Value {
    let a = s.mailbox.account(account).unwrap();
    let (server, email) = (a.dav.as_ref().unwrap().identity(&a.email), a.email.clone());
    let generation = s.dav_generation.get(&account).copied().unwrap_or(0);
    run(s, "sync.applyDav", json!({"result": DavDownload { account, email, server, generation, problem, ..Default::default() }}))
}

#[test]
fn an_answer_whose_calendar_is_never_read_is_given_up_but_not_while_the_server_is_away() {
    for outcome in [DavPutOver::NotNow, DavPutOver::Done, DavPutOver::Refused] {
        let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
        accept(&mut s, "Review");
        ask(&mut s, account);
        // The put's own run ended before the calendar was read.
        let a = s.mailbox.account(account).unwrap();
        let download = DavDownload {
            account,
            email: a.email.clone(),
            server: a.dav.as_ref().unwrap().identity(&a.email),
            generation: s.dav_generation.get(&account).copied().unwrap_or(0),
            problem: DavProblem::ServerErrors,
            answered: vec![DavUpdated { href: href(), outcome }],
            ..Default::default()
        };
        assert_eq!(run(&mut s, "sync.applyDav", json!({"result": download}))["unanswered"], json!([]), "{outcome:?}");
        for problem in [DavProblem::Unreachable, DavProblem::WrongPassword, DavProblem::Certificate, DavProblem::Busy] {
            for _ in 0..super::dav_answers::MAX_UNREAD {
                assert_eq!(unread(&mut s, account, problem)["unanswered"], json!([]), "{problem:?}");
            }
        }
        for round in 1..=HOURLY {
            // (Whatever the owner's address leads to answers, and never as a calendar.)
            let problem = [DavProblem::ServerErrors, DavProblem::Redirected, DavProblem::NotCalendarServer][round as usize % 3];
            s.clock.now = s.clock.now.map(|now| now + 3_600);
            let took = unread(&mut s, account, problem);
            let last = round == HOURLY;
            assert_eq!(took["unanswered"], if last { json!(["Review"]) } else { json!([]) }, "{outcome:?}, run {round}");
        }
        assert!(s.mailbox.event_changes.is_empty());
        assert!(ask(&mut s, account).answers.is_empty());
    }
}

#[test]
fn a_changed_day_whose_answer_was_refused_is_read_again_and_can_be_answered() {
    let doc = series("ACCEPTED", "NEEDS-ACTION");
    let (mut s, account, _kept) = with(&doc);
    accept(&mut s, "Moved");
    assert_eq!(ask(&mut s, account).answers.len(), 1);
    let took = apply(&mut s, account, None, Some(DavPutOver::Refused), vec![]);
    assert_eq!(took["unanswered"], json!(["Moved"]));
    let next = ask(&mut s, account);
    assert!(next.collections[0].known.iter().all(|k| k.href != href()), "the document is read again");
    apply(&mut s, account, None, None, vec![change("\"1\"", &doc)]);
    accept(&mut s, "Moved");
    assert_eq!(ask(&mut s, account).answers[0].body, series("ACCEPTED", "ACCEPTED"));
}

#[test]
fn a_refused_answer_that_the_meeting_shows_all_the_same_is_through() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    ask(&mut s, account);
    let took = apply(&mut s, account, None, Some(DavPutOver::Refused), vec![change("\"2\"", &said("ACCEPTED"))]);
    assert_eq!((took["unanswered"].clone(), took["sent"].clone()), (json!([]), json!(1)));
    assert_eq!(answer_of(&s, "Review"), Response::Accepted);
    assert!(s.mailbox.event_changes.is_empty());
}

#[test]
fn runs_that_didnt_read_the_calendar_dont_use_up_the_tries() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    ask(&mut s, account);
    apply(&mut s, account, None, Some(DavPutOver::NotNow), vec![]);
    for _ in 0..6 {
        assert_eq!(unread(&mut s, account, DavProblem::ServerErrors)["unanswered"], json!([]));
    }
    // It never arrived, as the first good read shows: it goes again, after a wait.
    let took = apply(&mut s, account, None, None, vec![change("\"1\"", &said("NEEDS-ACTION"))]);
    assert_eq!(took["unanswered"], json!([]));
    s.clock.now = s.clock.now.map(|now| now + 90_000);
    assert_eq!(ask(&mut s, account).answers.len(), 1);
}

/// Runs an hour apart that make a day, the first of them being its start.
const HOURLY: u32 = 25;

/// `runs` runs `every` seconds apart that the server answered and that didn't read the calendar;
/// whether the answer still waits after them.
fn waits_through(s: &mut Session, account: Id, runs: u32, every: i64) -> bool {
    for _ in 0..runs {
        s.clock.now = s.clock.now.map(|now| now + every);
        let told = unread(s, account, DavProblem::ServerErrors)["unanswered"].clone();
        if told != json!([]) {
            assert_eq!((told, s.mailbox.event_changes.len()), (json!(["Review"]), 0), "given up with a word");
            return false;
        }
    }
    s.mailbox.event_changes.len() == 1
}

fn given(outcome: DavPutOver) -> (Session, Id, Kept) {
    let (mut s, account, kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    ask(&mut s, account);
    apply(&mut s, account, None, Some(outcome), vec![]);
    (s, account, kept)
}

fn turn_clock(s: &mut Session, by: i64) {
    s.clock.now = s.clock.now.map(|now| now.saturating_add(by));
}

#[test]
fn an_outage_gives_no_answer_up_before_a_day_of_runs_that_count() {
    let (mut s, account, _kept) = given(DavPutOver::NotNow);
    assert!(waits_through(&mut s, account, 30, 60), "half an hour of a run a minute");
    // A day without the server: the run that finds it away gives nothing up, nor does the first
    // one that reaches it again.
    turn_clock(&mut s, 86_400);
    assert_eq!((unread(&mut s, account, DavProblem::Unreachable)["unanswered"].clone(), s.mailbox.event_changes.len()), (json!([]), 1));
    assert!(waits_through(&mut s, account, HOURLY - 2, 3_600));
    assert!(!waits_through(&mut s, account, 1, 3_600));
}

#[test]
fn a_clock_that_is_changed_neither_gives_an_answer_up_nor_keeps_it_for_ever() {
    // Set back for one run, then right again; and ahead.
    let (mut s, account, _kept) = given(DavPutOver::NotNow);
    assert!(waits_through(&mut s, account, 30, 60));
    turn_clock(&mut s, -172_800);
    assert!(waits_through(&mut s, account, 1, 60));
    turn_clock(&mut s, 172_800);
    assert!(waits_through(&mut s, account, 30, 60));
    let (mut s, account, _kept) = given(DavPutOver::NotNow);
    assert!(waits_through(&mut s, account, 30, 60));
    turn_clock(&mut s, 1_000_000_000);
    assert!(waits_through(&mut s, account, 30, 60));
    // Set back and left there: it takes a day of runs, no more.
    for back in [-1_000_000_000, i64::MIN] {
        let (mut s, account, _kept) = given(DavPutOver::NotNow);
        assert!(waits_through(&mut s, account, 30, 60));
        turn_clock(&mut s, back);
        assert!(waits_through(&mut s, account, 30, 60));
        assert!(waits_through(&mut s, account, HOURLY - 2, 3_600));
        assert!(!waits_through(&mut s, account, 1, 3_600));
    }
}

#[test]
fn a_good_read_starts_the_day_of_unread_runs_again() {
    let (mut s, account, _kept) = given(DavPutOver::Done);
    // A minute short of a day, then the calendar is read.
    assert!(waits_through(&mut s, account, HOURLY - 1, 3_600));
    assert!(waits_through(&mut s, account, 59, 60));
    assert_eq!(apply(&mut s, account, None, None, vec![change("\"1\"", &said("NEEDS-ACTION"))])["unanswered"], json!([]));
    assert!(waits_through(&mut s, account, 30, 60));
}

#[test]
fn the_day_of_unread_runs_goes_on_after_a_restart() {
    let kept = |s: &Session| serde_json::to_value(&s.mailbox.event_changes[0]).unwrap();
    let keys = ["unread", "unreadAt", "unreadFor"];
    let (mut s, account, _kept) = given(DavPutOver::NotNow);
    assert!(keys.iter().all(|key| kept(&s).get(key).is_none()), "nothing is kept before it is needed");
    assert!(waits_through(&mut s, account, HOURLY - 1, 3_600));
    assert!(keys.iter().all(|key| kept(&s).get(key).is_some()), "{}", kept(&s));
    let before = s.mailbox.event_changes.clone();
    run(&mut s, "file.save", json!({}));
    let path = s.path.clone().unwrap();
    s.mailbox.event_changes.clear();
    run(&mut s, "file.open", json!({"path": path}));
    assert!(s.mailbox.event_changes == before);
    s.switch_dav(Some("1"));
    assert!(!waits_through(&mut s, account, 1, 3_600));
}

/// An appointment of the owner's own, on the same calendar.
const DENTIST: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:d\r\nDTSTART:20261124T100000Z\r\nDTEND:20261124T110000Z\r\nSUMMARY:Dentist\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

fn with_dentist(s: &mut Session, account: Id) {
    apply(s, account, None, None, vec![DavChange { href: format!("{COLLECTION}d.ics"), ..change("\"1\"", DENTIST) }]);
}

fn nothing_goes(ask: &DavAsk) -> bool {
    ask.creates.is_empty() && ask.updates.is_empty() && ask.deletes.is_empty() && ask.answers.is_empty()
}

/// As the desktop app starts: calendar servers are read, and nothing is sent to them.
#[test]
fn while_calendars_are_only_read_nothing_is_queued_or_sent() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    with_dentist(&mut s, account);
    let (dentist, meeting, calendar) = (titled(&s, "Dentist").id, titled(&s, "Review").id, titled(&s, "Dentist").calendar);
    let new = json!({"title": "New", "start": "2026-11-21T10:00", "end": "2026-11-21T11:00", "calendar": calendar});
    let mut invite = new.clone();
    (invite["attendees"], invite["send"]) = (json!("bo@example.org"), json!(true));
    let changes = [
        ("calendar.new", new),
        ("calendar.newMeeting", invite),
        ("calendar.edit", json!({"id": dentist, "title": "Other"})),
        ("calendar.move", json!({"id": dentist, "start": "2026-11-21T10:00"})),
        ("calendar.reminder", json!({"id": dentist, "minutes": 5})),
        ("calendar.private", json!({"id": dentist, "value": true})),
        ("calendar.categorize", json!({"id": dentist, "category": "Red"})),
        ("calendar.copy", json!({"id": dentist, "start": "2026-11-21T10:00"})),
        ("calendar.delete", json!({"id": dentist})),
        ("calendar.delete", json!({"items": [{"id": dentist}]})),
        ("calendar.respond", json!({"id": meeting, "response": "accept", "send": true})),
    ];
    s.switch_dav(None);
    assert!(s.dav_enabled && !s.dav_writes_on());
    let before = s.mailbox.events.clone();
    for (command, params) in changes {
        let said = refusal(&mut s, command, params);
        assert!(said.contains("is on a calendar server: this version reads it but can't send changes to it yet."), "{command}: {said}");
        assert!(s.mailbox.event_changes.is_empty() && s.mailbox.events == before, "{command}");
    }
    // A category given another name everywhere changes here alone, as on any calendar that is only read.
    s.mailbox.event_mut(dentist).unwrap().categories = vec!["Red".into()];
    run(&mut s, "category.set", json!({"name": "Red", "color": "#CC3333"}));
    run(&mut s, "category.rename", json!({"from": "Red", "to": "Blue"}));
    assert!(s.mailbox.event_changes.is_empty());
    // The invitation is answered by mail, and the server's copy stays as it is.
    s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Jmap;
    let message = invitation(&mut s, account);
    let told = run(&mut s, "calendar.invitation", json!({"message": message}));
    assert_eq!((told["serverTells"].clone(), told["onServer"].clone(), told["answerable"].clone()), (json!(false), json!(false), json!(true)));
    run(&mut s, "calendar.respond", json!({"message": message, "response": "accept", "send": true}));
    assert_eq!((outbox(&s), answer_of(&s, "Review")), (1, Response::None));
    assert!(s.mailbox.event_changes.is_empty() && nothing_goes(&ask(&mut s, account)));
}

/// What was queued while changes were sent waits while they aren't.
#[test]
fn what_waits_is_not_sent_while_calendars_are_only_read() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    with_dentist(&mut s, account);
    let (dentist, calendar) = (titled(&s, "Dentist").id, titled(&s, "Dentist").calendar);
    let new = json!({"title": "New", "start": "2026-11-21T10:00", "end": "2026-11-21T11:00", "calendar": calendar});
    let gone = run(&mut s, "calendar.new", new.clone())["id"].as_u64().unwrap();
    run(&mut s, "calendar.edit", json!({"id": dentist, "title": "Other"}));
    accept(&mut s, "Review");
    let waits = s.mailbox.event_changes.clone();
    assert_eq!(waits.len(), 3);
    for (said, sent) in [(None, 0), (Some("0"), 0), (Some("1"), 1)] {
        s.switch_dav(said);
        if said == Some("0") {
            assert!(s.run("sync.davRequest", &json!({"account": account})).is_err());
            continue;
        }
        let ask = ask(&mut s, account);
        assert_eq!((ask.creates.len(), ask.updates.len(), ask.answers.len()), (sent, sent, sent), "{said:?}");
        assert_eq!(nothing_goes(&ask), sent == 0);
    }
    assert_eq!(s.mailbox.event_changes.len(), waits.len(), "{gone}");
    // A deletion waits as well.
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    with_dentist(&mut s, account);
    let dentist = titled(&s, "Dentist").id;
    run(&mut s, "calendar.delete", json!({"id": dentist}));
    s.switch_dav(None);
    assert!(nothing_goes(&ask(&mut s, account)));
    s.switch_dav(Some("1"));
    assert_eq!(ask(&mut s, account).deletes.len(), 1);
}

/// The meeting is on this computer too (answered here before the server showed it): the mail is
/// answered by mail, once, on the copy here; the server's stays as it is and none is put.
#[test]
fn a_meeting_kept_here_as_well_is_answered_by_mail_once() {
    for queued in [false, true] {
        let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
        s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Jmap;
        let here = crate::cmd::calendar::own_calendar_or_new(&mut s).unwrap();
        let server = titled(&s, "Review");
        let copy = Event { id: 0, calendar: here, origin: Default::default(), title: "Here".into(), ..server.clone() };
        let copy = s.mailbox.add_event(copy).unwrap();
        if queued {
            // (Answered on the server's calendar first, and not sent yet: the later answer is the one.)
            run(&mut s, "calendar.respond", json!({"id": server.id, "response": "decline", "send": true}));
            assert_eq!(s.mailbox.event_changes.len(), 1);
        }
        let message = invitation(&mut s, account);
        assert_eq!(run(&mut s, "calendar.invitation", json!({"message": message}))["serverTells"], json!(false));
        let told = run(&mut s, "calendar.respond", json!({"message": message, "response": "accept", "send": true}));
        assert_eq!((told["onServer"].clone(), told["event"].clone(), outbox(&s)), (json!(false), json!(copy), 1), "queued: {queued}");
        assert!(s.mailbox.event_changes.is_empty() && ask(&mut s, account).answers.is_empty(), "queued: {queued}");
        assert!(*s.mailbox.event(server.id).unwrap() == server, "queued: {queued}");
        // Nothing the server sends takes the copy here away, or changes it.
        let kept = s.mailbox.event(copy).unwrap().clone();
        apply(&mut s, account, None, None, vec![change("\"2\"", &said("DECLINED"))]);
        apply(&mut s, account, None, None, vec![DavChange { href: href(), gone: true, ..Default::default() }]);
        assert!(*s.mailbox.event(copy).unwrap() == kept, "queued: {queued}");
        assert!(s.mailbox.event(server.id).is_none());
    }
}

/// An answer whose put is out may have reached the organizer: no mail goes beside it.
#[test]
fn no_mail_goes_while_an_answer_to_the_server_is_out() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Jmap;
    accept(&mut s, "Review");
    ask(&mut s, account);
    s.switch_dav(None);
    let message = invitation(&mut s, account);
    let said_no = refusal(&mut s, "calendar.respond", json!({"message": message, "response": "decline", "send": true}));
    assert!(said_no.contains("still on its way"), "{said_no}");
    assert_eq!(outbox(&s), 0);
    // Reading the meeting settles it, though nothing is sent.
    assert!(nothing_goes(&ask(&mut s, account)));
    apply(&mut s, account, None, None, vec![change("\"2\"", &said("ACCEPTED"))]);
    assert!(s.mailbox.event_changes.is_empty());
    run(&mut s, "calendar.respond", json!({"message": message, "response": "decline", "send": true}));
    assert_eq!(outbox(&s), 1);
}

/// The server has the meeting at another time than the mail: it is the organizer's meeting all the
/// same, and the answer goes there. Another organizer's is not.
#[test]
fn the_servers_copy_at_another_time_takes_the_answer_but_not_another_organizers() {
    let moved = said("NEEDS-ACTION").replace("DTSTART:202611", "DTSTART:202612").replace("DTEND:202611", "DTEND:202612");
    assert_ne!(moved, said("NEEDS-ACTION"));
    for (doc, through) in [(moved.clone(), true), (moved.replace("bo@example.org", "eve@example.org"), false)] {
        for writes in [true, false] {
            let (mut s, account, _kept) = with(&doc);
            s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Jmap;
            if !writes {
                s.switch_dav(None);
            }
            let message = invitation(&mut s, account);
            run(&mut s, "calendar.respond", json!({"message": message, "response": "accept", "send": true}));
            let put = ask(&mut s, account).answers.len();
            assert_eq!((put, outbox(&s)), if through && writes { (1, 0) } else { (0, 1) }, "through: {through}, writes: {writes}");
        }
    }
}

/// A mail's answer to one day of a series is about that day: an answer to the whole series that
/// waits for the server still goes, and one to that day gives way, however the mail names the day.
#[test]
fn an_answer_by_mail_to_one_day_leaves_the_waiting_one_to_the_series() {
    for (title, named) in [("Weekly", ":20261116T100000Z"), ("Moved", ";TZID=Europe/London:20261109T100000")] {
        let (mut s, account, _kept) = with(&series("NEEDS-ACTION", "NEEDS-ACTION"));
        s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Jmap;
        accept(&mut s, title);
        if title == "Moved" {
            // (Here as well, so that the mail is answered by mail.)
            let here = crate::cmd::calendar::own_calendar_or_new(&mut s).unwrap();
            let day = titled(&s, "Moved");
            let copy = Event { id: 0, calendar: here, origin: Default::default(), uid: "s1#20261109T100000".into(), ..day };
            s.mailbox.add_event(copy).unwrap();
        }
        let message = invitation(&mut s, account);
        let start = named.rsplit(':').next().unwrap();
        let ics = format!(
            "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:s1\r\nRECURRENCE-ID{named}\r\nDTSTART:{}Z\r\nDURATION:PT1H\r\nSUMMARY:Day\r\nORGANIZER:mailto:bo@example.org\r\nATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:ada@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n",
            start.trim_end_matches('Z')
        );
        s.mailbox.message_mut(message).unwrap().attachments = vec![Attachment::new("invite.ics", "text/calendar", ics.into_bytes())];
        let told = run(&mut s, "calendar.respond", json!({"message": message, "response": "decline", "send": true}));
        assert_eq!((told["onServer"].clone(), outbox(&s)), (json!(false), 1), "{title}");
        assert_eq!(ask(&mut s, account).answers.len(), usize::from(title == "Weekly"), "{title}");
    }
}

/// The other way round: a mail's answer to the whole series leaves an answer to one changed day
/// that waits for the server, and only the series' own gives way.
#[test]
fn an_answer_by_mail_to_the_series_leaves_the_waiting_one_to_a_changed_day() {
    for (title, left) in [("Moved", 1), ("Weekly", 0)] {
        let (mut s, account, _kept) = with(&series("NEEDS-ACTION", "NEEDS-ACTION"));
        s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Jmap;
        accept(&mut s, title);
        // (Here as well, so that the mail is answered by mail.)
        let here = crate::cmd::calendar::own_calendar_or_new(&mut s).unwrap();
        let copy = Event { id: 0, calendar: here, origin: Default::default(), title: "Here".into(), ..titled(&s, "Weekly") };
        s.mailbox.add_event(copy).unwrap();
        let message = invitation(&mut s, account);
        let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:s1\r\nDTSTART:20261102T100000Z\r\nDURATION:PT1H\r\nRRULE:FREQ=WEEKLY;COUNT=6\r\nSUMMARY:All\r\nORGANIZER:mailto:bo@example.org\r\nATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:ada@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        s.mailbox.message_mut(message).unwrap().attachments = vec![Attachment::new("invite.ics", "text/calendar", ics.as_bytes().to_vec())];
        let told = run(&mut s, "calendar.respond", json!({"message": message, "response": "decline", "send": true}));
        assert_eq!((told["onServer"].clone(), outbox(&s)), (json!(false), 1), "{title}");
        assert_eq!(answer_of(&s, "Moved"), if left == 1 { Response::Accepted } else { Response::None }, "{title}");
        assert_eq!(ask(&mut s, account).answers.len(), left, "{title}");
    }
}

/// The server names a changed day by New York's clock and has it at a time of London's, and the
/// mail names it in UTC: it is the same day all the same, in winter (when London's clock is UTC's)
/// and in summer. Its waiting answer gives way to the mail's, and no mail goes while it is out.
#[test]
fn a_changed_day_is_the_mails_whatever_zones_the_two_sides_write_it_in() {
    for (first, day, moved, named) in [
        ("20261102T100000", "20261109T100000", "20261110T110000", "20261109T150000Z"),
        ("20270607T100000", "20270614T100000", "20270615T110000", "20270614T140000Z"),
    ] {
        let doc = series("NEEDS-ACTION", "NEEDS-ACTION")
            .replace("DTSTART:20261102T100000Z", &format!("DTSTART;TZID=America/New_York:{first}"))
            .replace("RECURRENCE-ID:20261109T100000Z", &format!("RECURRENCE-ID;TZID=America/New_York:{day}"))
            .replace("DTSTART:20261110T100000Z", &format!("DTSTART;TZID=Europe/London:{moved}"));
        for out in [false, true] {
            let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
            (s.clock.offset, s.clock.zone) = (None, mailcraft_time::Zone::named("Europe/London"));
            s.settle_zone();
            apply(&mut s, account, None, None, vec![change("\"2\"", &doc)]);
            s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Jmap;
            accept(&mut s, "Moved");
            // (Here as well, so that the mail is answered by mail.)
            let here = crate::cmd::calendar::own_calendar_or_new(&mut s).unwrap();
            let copy = Event { id: 0, calendar: here, origin: Default::default(), uid: format!("s1#{named}"), ..titled(&s, "Moved") };
            s.mailbox.add_event(copy).unwrap();
            let message = invitation(&mut s, account);
            let ics = format!(
                "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:s1\r\nRECURRENCE-ID:{named}\r\nDTSTART:{named}\r\nDURATION:PT1H\r\nSUMMARY:Day\r\nORGANIZER:mailto:bo@example.org\r\nATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:ada@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
            );
            s.mailbox.message_mut(message).unwrap().attachments = vec![Attachment::new("invite.ics", "text/calendar", ics.into_bytes())];
            let decline = json!({"message": message, "response": "decline", "send": true});
            if out {
                assert_eq!(ask(&mut s, account).answers.len(), 1, "{named}");
                let told = s.run("calendar.respond", &decline);
                assert!(told.as_ref().is_err_and(|e| e.to_string().contains("still on its way")), "{named}: {told:?}");
                assert_eq!(outbox(&s), 0, "{named}");
            } else {
                let told = run(&mut s, "calendar.respond", decline);
                assert_eq!((told["onServer"].clone(), outbox(&s)), (json!(false), 1), "{named}");
                assert!(ask(&mut s, account).answers.is_empty(), "{named}");
            }
        }
    }
}

/// A whole day of a series that was changed on its own, which names itself by its day: the
/// invitation to it is answered through the server, and one from a copy here takes the waiting
/// answer's place.
#[test]
fn a_changed_whole_day_is_the_mails_too() {
    let whole = |text: String| {
        text.replace("DTSTART:20261102T100000Z", "DTSTART;VALUE=DATE:20261102")
            .replace("RECURRENCE-ID:20261109T100000Z", "RECURRENCE-ID;VALUE=DATE:20261109")
            .replace("DTSTART:20261110T100000Z", "DTSTART;VALUE=DATE:20261110")
            .replace("DURATION:PT1H", "DURATION:P1D")
    };
    let plain = whole(series("NEEDS-ACTION", "NEEDS-ACTION"));
    // (The last two: the mail, or the server, has the day written the other way that is read. By the
    // server's name it isn't found as the mail's meeting, but it is the same day: one answer goes.)
    let (short, long) = ("DATE:20261109", "DATE:2026-11-09");
    for (copy, mail, there) in [(false, short, short), (true, short, short), (false, long, short), (false, short, long)] {
        let by_server = !copy && there == short;
        let doc = plain.replace(short, there);
        let (mut s, account, _kept) = with(&doc);
        s.mailbox.account_mut(account).unwrap().kind = mailcraft_model::AccountKind::Jmap;
        let day = titled(&s, "Moved");
        assert!(day.all_day && day.origin.original == Some(1_794_182_400), "midnight of the ninth: {:?}", day.origin);
        if !by_server {
            accept(&mut s, "Moved");
        }
        if copy {
            let here = crate::cmd::calendar::own_calendar_or_new(&mut s).unwrap();
            let origin = mailcraft_model::remote::Origin { original: day.origin.original, ..Default::default() };
            s.mailbox.add_event(Event { id: 0, calendar: here, origin, ..day.clone() }).unwrap();
        }
        let message = invitation(&mut s, account);
        let (head, moved) = doc.split_once("RRULE:FREQ=WEEKLY;COUNT=6").unwrap();
        let moved = &moved[moved.find("BEGIN:VEVENT").unwrap()..];
        assert!(head.contains("BEGIN:VCALENDAR"));
        let ics = format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\n{moved}").replace(there, mail);
        s.mailbox.message_mut(message).unwrap().attachments = vec![Attachment::new("invite.ics", "text/calendar", ics.into_bytes())];
        let told = run(&mut s, "calendar.respond", json!({"message": message, "response": "decline", "send": true}));
        assert_eq!((told["onServer"].clone(), outbox(&s)), (json!(by_server), usize::from(!by_server)), "{mail} {there}");
        let answers = ask(&mut s, account).answers;
        assert_eq!(answers.len(), usize::from(by_server), "{mail} {there}: one way or the other");
        if let Some(answer) = answers.first() {
            assert_eq!(answer.body, doc.replacen("NEEDS-ACTION", "~", 1).replace("NEEDS-ACTION", "DECLINED").replace('~', "NEEDS-ACTION"));
        }
    }
}

/// The pages of one read name a meeting as deleted, and later as there again without the answer
/// that the server took: what it says last is what holds, and the owner is told.
#[test]
fn a_meeting_deleted_and_there_again_in_one_read_is_the_one_that_is_there() {
    for (there, lost) in [("NEEDS-ACTION", json!(["Review"])), ("ACCEPTED", json!([]))] {
        let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
        accept(&mut s, "Review");
        ask(&mut s, account);
        let gone = DavChange { href: href(), gone: true, ..Default::default() };
        let applied = apply(&mut s, account, None, Some(DavPutOver::Done), vec![gone, change("\"3\"", &said(there))]);
        assert_eq!(applied["unanswered"], lost, "{there}");
        assert!(s.mailbox.event_changes.is_empty());
        assert_eq!(answer_of(&s, "Review"), if there == "ACCEPTED" { Response::Accepted } else { Response::None });
    }
}

/// A meeting that went and came back as the version the owner answered, in one read, while the
/// answer waits: it waits on, and goes up once.
#[test]
fn an_answer_outlives_a_deletion_that_the_same_read_takes_back() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    let event = titled(&s, "Review").id;
    let gone = DavChange { href: href(), gone: true, ..Default::default() };
    let applied = apply(&mut s, account, None, None, vec![gone, change("\"1\"", &said("NEEDS-ACTION"))]);
    assert_eq!((applied["unanswered"].clone(), applied["kept"].clone()), (json!([]), json!([])));
    assert_eq!((titled(&s, "Review").id, answer_of(&s, "Review")), (event, Response::Accepted));
    let answers = ask(&mut s, account).answers;
    assert_eq!((answers.len(), answers[0].etag.as_str()), (1, "\"1\""));
    assert!(ask(&mut s, account).answers.is_empty(), "once");
}

/// Runs follow each other within seconds while a first read goes on: an answer the server took and
/// doesn't show yet is not given up for that, only after its tries in their time.
#[test]
fn quick_runs_dont_use_up_the_tries_of_an_answer() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    ask(&mut s, account);
    apply(&mut s, account, None, Some(DavPutOver::Done), vec![]);
    let mut later = |seconds: i64| {
        s.clock.now = s.clock.now.map(|now| now + seconds);
        assert!(ask(&mut s, account).answers.is_empty(), "never put again");
        apply(&mut s, account, None, None, vec![change("\"1\"", &said("NEEDS-ACTION"))])["unanswered"].clone()
    };
    for n in 0..20 {
        assert_eq!(later(5), json!([]), "run {n}");
    }
    let given_up = (0..super::dav_answers::MAX_TRIES).find(|_| later(60) != json!([]));
    assert!(given_up.is_some(), "and not for ever");
}

/// The answer went up while the computer's clock was a year ahead: with the clock right again, it
/// is given up after its tries all the same, not a year later.
#[test]
fn a_clock_that_was_ahead_leaves_no_answer_out_for_ever() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    accept(&mut s, "Review");
    ask(&mut s, account);
    let now = s.clock.now;
    s.clock.now = now.map(|now| now + 365 * 86_400);
    apply(&mut s, account, None, Some(DavPutOver::Done), vec![change("\"1\"", &said("NEEDS-ACTION"))]);
    s.clock.now = now;
    let given_up = (0..super::dav_answers::MAX_TRIES).find(|_| {
        s.clock.now = s.clock.now.map(|now| now + 60);
        assert!(ask(&mut s, account).answers.is_empty(), "never put again");
        apply(&mut s, account, None, None, vec![change("\"1\"", &said("NEEDS-ACTION"))])["unanswered"] != json!([])
    });
    assert!(given_up.is_some());
}

/// A meeting on a calendar that a listing brought after a step of the owner's: undone, the step
/// and the answer go and the calendar stays; done again, the one answer is there to send.
#[test]
fn an_answer_goes_and_comes_back_with_undo_on_a_calendar_that_came_after_a_step() {
    let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
    let late = format!("{}late/", COLLECTION.trim_end_matches("work/"));
    run(&mut s, "calendar.new", json!({"title": "Lunch", "start": "2026-11-20T12:00"}));
    let mut both = listing(Some(true));
    both.calendars.push(DavCalendar { href: late.clone(), name: "Late".into(), schedules: Some(true), ..Default::default() });
    let account_now = s.mailbox.account(account).unwrap();
    let (server, email) = (account_now.dav.as_ref().unwrap().identity(&account_now.email), account_now.email.clone());
    let doc = said("NEEDS-ACTION").replace("SUMMARY:Review", "SUMMARY:Later");
    let there = DavChange { href: format!("{late}m.ics"), etag: "\"1\"".into(), raw: Some(doc), gone: false };
    let read = DavRead { href: late, state: DavReadState::Read, complete: true, sync_token: "t".into(), changes: vec![there], ..Default::default() };
    let generation = s.dav_generation.get(&account).copied().unwrap_or(0);
    let download = DavDownload { account, email, server, generation, listing: Some(both), collections: vec![read], ..Default::default() };
    run(&mut s, "sync.applyDav", json!({"result": download}));
    accept(&mut s, "Later");
    for _ in 0..2 {
        run(&mut s, "edit.undo", json!({}));
    }
    assert!(s.mailbox.events.values().all(|e| e.title != "Lunch") && s.mailbox.event_changes.is_empty());
    assert_eq!(answer_of(&s, "Later"), Response::None);
    for _ in 0..2 {
        run(&mut s, "edit.redo", json!({}));
    }
    assert_eq!((answer_of(&s, "Later"), ask(&mut s, account).answers.len()), (Response::Accepted, 1));
}

/// The server names a changed day by the clock of another zone than the series': sent on, the
/// series has it on that very day, and doesn't skip it.
#[test]
fn a_series_sent_on_names_its_changed_day_as_the_server_does() {
    // (Ten in New York is three in London.)
    for (named, moved) in
        [("TZID=Europe/London:20270614T150000", "Europe/London:20270615T110000"), ("TZID=Asia/Tokyo:20270614T230000", "Asia/Tokyo:20270616T090000")]
    {
        let doc = series("NEEDS-ACTION", "NEEDS-ACTION")
            .replace("DTSTART:20261102T100000Z", "DTSTART;TZID=America/New_York:20270607T100000")
            .replace("RECURRENCE-ID:20261109T100000Z", &format!("RECURRENCE-ID;{named}"))
            .replace("DTSTART:20261110T100000Z", &format!("DTSTART;TZID={moved}"));
        let (mut s, account, _kept) = with(&said("NEEDS-ACTION"));
        (s.clock.offset, s.clock.zone) = (None, mailcraft_time::Zone::named("Europe/London"));
        s.settle_zone();
        apply(&mut s, account, None, None, vec![change("\"2\"", &doc)]);
        let weekly = titled(&s, "Weekly").id;
        run(&mut s, "calendar.forward", json!({"id": weekly, "to": "dana@example.org", "send": true}));
        assert!(s.mailbox.event_changes.is_empty(), "nothing for the server");
        let mail = s.mailbox.messages.values().find(|m| m.subject.starts_with("FW:")).unwrap();
        let mailed = String::from_utf8_lossy(&mail.attachments[0].data).into_owned();
        assert!(mailed.contains("RECURRENCE-ID;TZID=America/New_York:20270614T100000\r\n") && !mailed.contains("EXDATE"), "{named}: {mailed}");
        assert_eq!(mailed.matches("UID:s1\r\n").count(), 2, "{named}: {mailed}");
    }
}
