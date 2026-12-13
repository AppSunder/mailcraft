// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The contacts' turn of the calendars and contacts server job (#209 D8): one job at a time, by
//! turns, and one server's trouble holding up only its own.

use std::sync::{Arc, Mutex};

use mailcraft_engine::Session;
use mailcraft_model::{DavCalendar, DavChange, DavDownload, DavListing, DavProblem, DavRead, DavReadState, Id};
use serde_json::json;

use crate::{DavDone, DavJob, MailApp, Services};

const NOW: i64 = 1_791_993_600;
const CALENDARS: &str = "https://cal.example.org";
const CONTACTS: &str = "https://cards.example.org";

/// The jobs a host was given: whether each was the contacts'.
type Jobs = Arc<Mutex<Vec<bool>>>;

fn app(contacts: &str, problem: DavProblem) -> (MailApp, Id, Jobs) {
    let session = Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0);
    let mut a = MailApp::new(session, Services::default());
    a.autosave = false;
    a.session.dav_enabled = true;
    let id = a.execute("account.add", json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}})).unwrap()["id"].as_u64().unwrap();
    a.execute("account.davSet", json!({"id": id, "calendarHomes": [format!("{CALENDARS}/ada/")], "contactHomes": [format!("{contacts}/ada/")]}))
        .unwrap();
    a.passwords.insert(id, "mail".into());
    let jobs: Jobs = Arc::default();
    let seen = jobs.clone();
    a.services.dav = Some(Box::new(move |job: DavJob| {
        seen.lock().unwrap().push(job.ask.contacts);
        let (send, receive) = std::sync::mpsc::channel();
        let mut download = DavDownload {
            account: job.ask.account,
            email: job.ask.email.clone(),
            server: job.ask.server.clone(),
            generation: job.ask.generation,
            contacts: job.ask.contacts,
            ..Default::default()
        };
        if job.ask.contacts {
            download.problem = problem;
            if problem == DavProblem::None {
                let book = format!("{}people/", job.ask.homes[0]);
                let card = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Grace Example\r\nEND:VCARD\r\n";
                download.listing = Some(DavListing {
                    calendars: vec![DavCalendar { href: book.clone(), name: "People".into(), ..Default::default() }],
                    complete: true,
                    capped: false,
                });
                download.collections = vec![DavRead {
                    href: book.clone(),
                    state: DavReadState::Read,
                    complete: true,
                    changes: vec![DavChange { href: format!("{book}g.vcf"), etag: "\"1\"".into(), raw: Some(card.into()), gone: false }],
                    members: Some(vec![format!("{book}g.vcf")]),
                    ..Default::default()
                }];
            }
        }
        send.send(DavDone { download }).unwrap();
        receive
    }));
    (a, id, jobs)
}

/// The next job's start, and its answer.
fn turn(a: &mut MailApp) {
    a.dav.next = 0.0;
    a.dav_tick();
    a.dav_tick();
}

#[test]
fn contacts_and_calendars_take_turns_and_contacts_are_read_every_quarter_of_an_hour() {
    let (mut a, id, jobs) = app(CONTACTS, DavProblem::None);
    for _ in 0..4 {
        turn(&mut a);
    }
    assert_eq!(*jobs.lock().unwrap(), [true, false, false, false]);
    assert!(a.session.mailbox.contacts.values().any(|c| c.name() == "Grace Example" && c.origin.account == id));
}

#[test]
fn a_contacts_server_in_trouble_holds_up_its_own_reads_alone_and_is_said_once() {
    let (mut a, id, jobs) = app(CONTACTS, DavProblem::Unreachable);
    for _ in 0..3 {
        turn(&mut a);
    }
    assert_eq!(*jobs.lock().unwrap(), [true, false, false]);
    assert!(a.dav.trouble.is_empty() && a.dav.contacts.trouble.contains_key(&id));
    assert_eq!(a.dav_trouble(id), None);
    let account = a.session.mailbox.account(id).unwrap().clone();
    assert_eq!(crate::dav_settings::status(&a, &account).as_deref(), Some("The server couldn't be reached. MailCraft tries again later."));
    // New settings are tried at once.
    a.execute("account.davSet", json!({"id": id, "username": "ada"})).unwrap();
    turn(&mut a);
    assert_eq!(jobs.lock().unwrap().last(), Some(&true));
}

#[test]
fn a_refused_password_isnt_sent_again_to_the_same_server_by_either_turn() {
    let (mut a, _, jobs) = app(CALENDARS, DavProblem::WrongPassword);
    for _ in 0..3 {
        turn(&mut a);
    }
    assert_eq!(*jobs.lock().unwrap(), [true], "one server for both");
    let (mut a, _, jobs) = app(CONTACTS, DavProblem::WrongPassword);
    for _ in 0..3 {
        turn(&mut a);
    }
    assert_eq!(*jobs.lock().unwrap(), [true, false, false], "the calendars' own server took no refusal");
}

#[test]
fn a_contacts_job_that_ended_without_an_answer_is_the_contacts_trouble() {
    let (mut a, id, _) = app(CONTACTS, DavProblem::None);
    a.services.dav = Some(Box::new(|_| std::sync::mpsc::channel().1));
    turn(&mut a);
    assert!(a.dav.trouble.is_empty() && a.dav.contacts.trouble.contains_key(&id));
}

/// A contact changed here goes up seconds later and before anything else, each time a server's
/// trouble allows it, and never while changes aren't sent (#209 D9).
#[test]
fn a_changed_contact_goes_first_and_soon() {
    let (mut a, id, jobs) = app(CONTACTS, DavProblem::None);
    // (Cards are kept beside a mailbox's file; a new one needs none.)
    a.session.switch_dav(Some("1"));
    for _ in 0..2 {
        turn(&mut a);
    }
    let folder = a.session.mailbox.contact_folders.iter().find(|f| f.account == id).unwrap().clone();
    assert!(folder.writable);
    let before = jobs.lock().unwrap().len();
    let soon = |a: &MailApp| a.dav.next - crate::now_ms() < 6_000.0;
    a.dav_tick();
    assert!(!soon(&a));
    a.execute("people.new", json!({"displayName": "Ada Example", "folder": folder.id})).unwrap();
    a.session.switch_dav(None);
    a.dav_tick();
    assert!(!soon(&a), "changes aren't sent");
    a.session.switch_dav(Some("1"));
    a.dav_tick();
    assert!(soon(&a));
    turn(&mut a);
    assert_eq!(jobs.lock().unwrap()[before..], [true]);
    // Its server in trouble: the calendars have their turn, and nothing is hurried.
    a.dav.contacts.trouble.insert(id, (1, crate::now_ms() + 600_000.0));
    for note in &mut a.session.mailbox.contact_changes {
        note.next_try = 0;
    }
    turn(&mut a);
    assert_eq!(jobs.lock().unwrap()[before..], [true, false]);
    a.dav_tick();
    assert!(!soon(&a));
}

#[test]
fn what_became_of_a_change_is_said() {
    let (mut a, _, _) = app(CONTACTS, DavProblem::None);
    a.say_dav_messages(&json!({"messages": ["The contact is back.", 7]}));
    assert_eq!(a.status_msg.as_ref().map(|(s, _)| s.as_str()), Some("The contact is back."));
}

/// A run that ended for want of a password, or of a server, says nothing of when the contacts
/// were last read: what puts that right is tried at once, not in a quarter of an hour.
#[test]
fn a_password_typed_after_a_run_that_wanted_one_starts_a_read_at_once() {
    for problem in [DavProblem::NeedsPassword, DavProblem::Unreachable, DavProblem::WrongPassword] {
        let (mut a, id, jobs) = app(CONTACTS, problem);
        turn(&mut a);
        turn(&mut a);
        assert_eq!(*jobs.lock().unwrap(), [true, false], "{problem:?}");
        turn(&mut a);
        assert_eq!(jobs.lock().unwrap().iter().filter(|c| **c).count(), 1, "{problem:?}: its back-off holds");
        a.execute("account.davSet", json!({"id": id, "separatePassword": true})).unwrap();
        assert!(a.hold_dav_password(id, CONTACTS, "another"));
        a.dav_contacts_afresh(id);
        for _ in 0..2 {
            turn(&mut a);
        }
        assert_eq!(jobs.lock().unwrap().iter().filter(|c| **c).count(), 2, "{problem:?}");
    }
}

/// A window whose calendars are on `calendars` and contacts on `contacts`, and a host whose answers
/// to the calendars' jobs and the contacts' are these: the trouble, and the servers that refused.
fn answering(calendars: &[&str], contacts: &[&str], answers: [(DavProblem, &[&str]); 2]) -> (MailApp, Id, Jobs) {
    let (mut a, id, jobs) = app(CONTACTS, DavProblem::None);
    let homes = |on: &[&str]| on.iter().map(|o| format!("{o}/ada/")).collect::<Vec<_>>();
    a.execute("account.davSet", json!({"id": id, "calendarHomes": homes(calendars), "contactHomes": homes(contacts)})).unwrap();
    let answers = answers.map(|(problem, refused)| (problem, refused.iter().map(|o| o.to_string()).collect::<Vec<_>>()));
    let seen = jobs.clone();
    a.services.dav = Some(Box::new(move |job: DavJob| {
        let contacts = job.ask.contacts;
        seen.lock().unwrap().push(contacts);
        let (problem, refused) = answers[usize::from(contacts)].clone();
        let (send, receive) = std::sync::mpsc::channel();
        let gone = DavChange { href: format!("{}work/x", job.ask.homes[0]), gone: true, ..Default::default() };
        let brought = DavRead { href: format!("{}work/", job.ask.homes[0]), state: DavReadState::Read, changes: vec![gone], ..Default::default() };
        let download = DavDownload {
            account: job.ask.account,
            email: job.ask.email.clone(),
            server: job.ask.server.clone(),
            generation: job.ask.generation,
            collections: if problem == DavProblem::Limits { vec![brought] } else { Vec::new() },
            contacts,
            problem,
            refused,
            ..Default::default()
        };
        send.send(DavDone { download }).unwrap();
        receive
    }));
    (a, id, jobs)
}

/// A refused password holds up both where both would give it to the server that refused it, and
/// only the one whose server it is where they merely share another.
#[test]
fn a_refusal_holds_up_those_that_would_ask_that_server_again() {
    let (fine, refused): (DavProblem, DavProblem) = (DavProblem::None, DavProblem::WrongPassword);
    let both: &[&str] = &[CALENDARS, CONTACTS];
    for (calendars, contacts, by_contacts, origin, other_goes_on) in [
        (&[CALENDARS][..], both, true, CONTACTS, true),
        (&[CALENDARS][..], both, true, CALENDARS, false),
        (both, &[CONTACTS][..], false, CALENDARS, true),
        (both, &[CONTACTS][..], false, CONTACTS, false),
        (&[CALENDARS][..], &[CONTACTS][..], false, CALENDARS, true),
        (&[CALENDARS][..], &[CALENDARS][..], false, CALENDARS, false),
        // (A job that didn't say which refused: any they share may have.)
        (&[CALENDARS][..], both, true, "", false),
    ] {
        let by = [origin];
        let by: &[&str] = if origin.is_empty() { &[] } else { &by };
        let answers = if by_contacts { [(fine, &[][..]), (refused, by)] } else { [(refused, by), (fine, &[][..])] };
        let (mut a, _, jobs) = answering(calendars, contacts, answers);
        // (The one that is refused has the first turn.)
        a.dav.contacts = crate::dav_contacts_job::ContactsTurn::after(!by_contacts);
        for _ in 0..4 {
            turn(&mut a);
        }
        let jobs = jobs.lock().unwrap();
        assert_eq!(jobs[0], by_contacts);
        assert_eq!(jobs.iter().filter(|c| **c == by_contacts).count(), 1, "{calendars:?} {contacts:?} {origin}: sent once");
        assert_eq!(jobs.contains(&!by_contacts), other_goes_on, "{calendars:?} {contacts:?} {origin}");
    }
}

/// Calendars that have more to come go on soon, though a contacts server of its own can't be
/// reached, or one that isn't theirs refuses the password.
#[test]
fn calendars_that_still_arrive_go_on_when_another_contacts_server_fails() {
    let (down, refused) = (DavProblem::Unreachable, DavProblem::WrongPassword);
    for (contacts, problem, by, goes_on) in [
        (&[CONTACTS][..], down, &[][..], true),
        (&[CALENDARS][..], down, &[][..], false),
        (&[CALENDARS, CONTACTS][..], down, &[][..], false),
        (&[CALENDARS, CONTACTS][..], refused, &[CONTACTS][..], true),
        (&[CALENDARS, CONTACTS][..], refused, &[CALENDARS][..], false),
    ] {
        let (mut a, id, jobs) = answering(&[CALENDARS], contacts, [(DavProblem::Limits, &[]), (problem, by)]);
        a.dav.contacts = crate::dav_contacts_job::ContactsTurn::after(true);
        turn(&mut a);
        turn(&mut a);
        assert_eq!(*jobs.lock().unwrap(), [false, true], "{contacts:?} {problem:?} {by:?}");
        assert_eq!(a.dav.arriving(id, false), goes_on, "{contacts:?} {problem:?} {by:?}");
    }
}

/// An account whose contacts wait, and that has nothing still to come, is passed over once: the
/// engine reads so many accounts to pass over, and the last would be asked after all.
#[test]
fn every_account_to_pass_over_fits_in_what_the_engine_is_told() {
    let (mut a, id, _) = app(CONTACTS, DavProblem::None);
    let one = a.session.mailbox.account(id).unwrap().clone();
    let mut ids: Vec<Id> = a.session.mailbox.accounts.iter().map(|a| a.id).collect();
    while ids.len() < 1_000 {
        let id = a.session.mailbox.alloc_id();
        a.session.mailbox.accounts.push(mailcraft_model::Account { id, ..one.clone() });
        ids.push(id);
    }
    let now = crate::now_ms();
    a.dav.contacts.trouble = ids.iter().take(2).map(|id| (*id, (1, now + 60_000.0))).collect();
    assert!(a.next_dav_ask(&ids, now, true).is_none());
}

/// A window nobody touches is woken for the next read, and not for nothing.
#[test]
fn an_idle_window_is_woken_for_the_next_read() {
    let (mut a, _, jobs) = app(CONTACTS, DavProblem::None);
    turn(&mut a);
    assert_eq!(jobs.lock().unwrap().len(), 1);
    let left = a.dav_due_in().unwrap().as_secs();
    assert!((50..=60).contains(&left), "{left}");
    a.dav.next = 0.0;
    assert_eq!(a.dav_due_in(), Some(std::time::Duration::from_secs(1)), "never at once, over and over");
    a.services.dav = None;
    assert_eq!(a.dav_due_in(), None);
}

/// The refused password typed and saved again doesn't take away what is said of it while it still
/// holds the reads up; another one does.
#[test]
fn a_refusal_stays_said_while_the_same_password_is_given_again() {
    for calendars in [false, true] {
        let mut answers: [(DavProblem, &[&str]); 2] = [(DavProblem::None, &[]); 2];
        answers[usize::from(!calendars)] = (DavProblem::WrongPassword, &[CONTACTS]);
        let homes: [&[&str]; 2] = if calendars { [&[CONTACTS], &[]] } else { [&[], &[CONTACTS]] };
        let (mut a, id, jobs) = answering(homes[0], homes[1], answers);
        a.execute("account.davSet", json!({"id": id, "separatePassword": true})).unwrap();
        a.note_dav_own_password(id);
        assert!(a.hold_dav_password(id, CONTACTS, "theirs"));
        turn(&mut a);
        assert_eq!(jobs.lock().unwrap().len(), 1);
        for (password, said) in [("theirs", true), ("another", false)] {
            let mut d = crate::dav_settings::DavSettings::open(&a, id).unwrap();
            d.password = password.into();
            assert!(d.save(&mut a), "{}", d.error);
            let account = a.session.mailbox.account(id).unwrap().clone();
            let status = crate::dav_settings::status(&a, &account);
            assert_eq!(status.as_deref() == Some("The server wouldn't sign in."), said, "{calendars} {password}: {status:?}");
        }
    }
}

/// A password that is refused is what the owner can do something about: it is said before the other
/// kind's errors, for as long as it holds the reads up.
#[test]
fn a_refused_password_is_said_before_the_others_errors() {
    for other in [DavProblem::ServerErrors, DavProblem::Full] {
        let (mut a, id, jobs) = answering(&[CALENDARS], &[CONTACTS], [(other, &[]), (DavProblem::WrongPassword, &[CONTACTS])]);
        turn(&mut a);
        turn(&mut a);
        assert_eq!(jobs.lock().unwrap().len(), 2);
        let account = a.session.mailbox.account(id).unwrap().clone();
        let said = |a: &MailApp| crate::dav_settings::status(a, &account).unwrap();
        assert_eq!(said(&a), "The server wouldn't sign in.", "{other:?}");
        (a.dav.contacts.refused, a.dav.contacts.trouble) = Default::default();
        assert_ne!(said(&a), "The server wouldn't sign in.", "{other:?}: it holds nothing up any more");
    }
}

/// Stop using a contacts server with changes still to send: the window says what became of them.
#[test]
fn stopping_with_changes_still_to_send_says_what_became_of_them() {
    let (mut a, id, _) = app(CONTACTS, DavProblem::None);
    a.session.switch_dav(Some("1"));
    for _ in 0..2 {
        turn(&mut a);
    }
    let folder = a.session.mailbox.contact_folders.iter().find(|f| f.account == id).unwrap().id;
    a.execute("people.new", json!({"displayName": "Ada Example", "folder": folder})).unwrap();
    a.execute("account.davOff", json!({"id": id})).unwrap();
    let said = a.status_msg.as_ref().map(|(s, _)| s.clone()).unwrap_or_default();
    assert!(said.contains("kept on this computer") && said.ends_with(": 1."), "{said}");
}

/// A job whose answer can't be taken in (the password's rule changed while it was out, or its
/// thread died) read nothing: the contacts are due again at once, not in a quarter of an hour.
#[test]
fn a_contacts_job_that_came_to_nothing_is_asked_again_at_once() {
    for died in [true, false] {
        let (mut a, id, jobs) = app(CONTACTS, DavProblem::None);
        // (Settings changed once already: an answer says under which it was asked.)
        a.execute("account.davSet", json!({"id": id, "username": "ada"})).unwrap();
        let answers = a.services.dav.take();
        let seen = jobs.clone();
        let (hold, held) = std::sync::mpsc::channel::<DavDone>();
        let held = Mutex::new(Some(held));
        a.services.dav = Some(Box::new(move |job: DavJob| {
            seen.lock().unwrap().push(job.ask.contacts);
            held.lock().unwrap().take().unwrap()
        }));
        a.dav.next = 0.0;
        a.dav_tick();
        assert_eq!(*jobs.lock().unwrap(), [true]);
        if died {
            drop(hold);
        } else {
            a.execute("account.davSet", json!({"id": id, "separatePassword": true})).unwrap();
            hold.send(DavDone { download: DavDownload { account: id, contacts: true, ..Default::default() } }).unwrap();
        }
        a.dav_tick();
        a.services.dav = answers;
        // (Trouble has its own back-off, which isn't what this is about.)
        a.dav.contacts.trouble.clear();
        for origin in [CALENDARS, CONTACTS] {
            a.hold_dav_password(id, origin, "theirs");
        }
        for _ in 0..2 {
            turn(&mut a);
        }
        assert_eq!(jobs.lock().unwrap().iter().filter(|c| **c).count(), 2, "its thread died: {died}");
    }
}

/// An account whose jobs keep dying waits its back-off, and another's contacts are read meanwhile.
#[test]
fn one_accounts_dying_jobs_leave_the_others_contacts_their_turn() {
    let (mut a, first, _) = app(CONTACTS, DavProblem::None);
    // (Settings changed once already: an answer says under which it was asked.)
    a.execute("account.davSet", json!({"id": first, "username": "ada"})).unwrap();
    let second =
        a.execute("account.add", json!({"email": "grace@example.org", "incoming": {"host": "imap.example.org"}})).unwrap()["id"].as_u64().unwrap();
    a.execute("account.davSet", json!({"id": second, "contactHomes": [format!("{CONTACTS}/grace/")]})).unwrap();
    a.passwords.insert(second, "mail".into());
    let answers = a.services.dav.take().unwrap();
    let asked: Arc<Mutex<Vec<(Id, bool)>>> = Arc::default();
    let seen = asked.clone();
    a.services.dav = Some(Box::new(move |job: DavJob| {
        seen.lock().unwrap().push((job.ask.account, job.ask.contacts));
        if job.ask.account == first { std::sync::mpsc::channel().1 } else { answers(job) }
    }));
    for _ in 0..8 {
        turn(&mut a);
    }
    let count = |what| asked.lock().unwrap().iter().filter(|j| **j == what).count();
    assert_eq!((count((first, true)), count((second, true))), (1, 1), "{:?}", asked.lock().unwrap());
    assert!(a.session.mailbox.contacts.values().any(|c| c.origin.account == second));
}

/// Each of the two that needed a password waits only while there is none, whatever the other came to.
#[test]
fn a_password_typed_after_the_contacts_needed_one_ends_their_back_off() {
    let (mut a, id, jobs) = app(CONTACTS, DavProblem::NeedsPassword);
    for _ in 0..3 {
        turn(&mut a);
    }
    assert_eq!(*jobs.lock().unwrap(), [true, false, false]);
    a.passwords.insert(id, "another".into());
    turn(&mut a);
    assert_eq!(jobs.lock().unwrap().last(), Some(&true));
}

/// While one account's address books still arrive, the jobs in between are for them alone, and
/// the turns any account may have still come to the other's contacts and to the calendars.
#[test]
fn an_address_book_that_still_arrives_hurries_nothing_else_and_starves_nobody() {
    let (mut a, first, _) = app(CONTACTS, DavProblem::None);
    let second =
        a.execute("account.add", json!({"email": "bo@example.org", "incoming": {"host": "imap.example.org"}})).unwrap()["id"].as_u64().unwrap();
    a.execute("account.davSet", json!({"id": second, "calendarHomes": [format!("{CALENDARS}/bo/")], "contactHomes": [format!("{CONTACTS}/bo/")]}))
        .unwrap();
    a.passwords.insert(second, "mail".into());
    let asked: Arc<Mutex<Vec<(Id, bool)>>> = Arc::default();
    let seen = asked.clone();
    a.services.dav = Some(Box::new(move |job: DavJob| {
        seen.lock().unwrap().push((job.ask.account, job.ask.contacts));
        let (send, receive) = std::sync::mpsc::channel();
        let mut download = DavDownload {
            account: job.ask.account,
            email: job.ask.email.clone(),
            server: job.ask.server.clone(),
            generation: job.ask.generation,
            contacts: job.ask.contacts,
            ..Default::default()
        };
        if job.ask.account == first && job.ask.contacts {
            let book = format!("{}people/", job.ask.homes[0]);
            let change = DavChange { href: format!("{book}a.vcf"), gone: true, ..Default::default() };
            download.problem = DavProblem::Limits;
            download.collections = vec![DavRead { href: book, state: DavReadState::Read, changes: vec![change], ..Default::default() }];
        }
        send.send(DavDone { download }).unwrap();
        receive
    }));
    turn(&mut a);
    assert_eq!(*asked.lock().unwrap(), [(first, true)]);
    asked.lock().unwrap().clear();
    let mut turns = Vec::new();
    for _ in 0..6 {
        for _ in 0..3 {
            assert!(a.dav.next < crate::now_ms() + 10_000.0, "there is more");
            a.dav.next = crate::now_ms() - 1.0;
            a.dav_tick();
            a.dav_tick();
        }
        assert_eq!(std::mem::take(&mut *asked.lock().unwrap()), [(first, true); 3], "in between");
        (a.dav.next, a.dav.turn) = (crate::now_ms() - 1.0, crate::now_ms() - 1.0);
        a.dav_tick();
        a.dav_tick();
        turns.extend(std::mem::take(&mut *asked.lock().unwrap()));
    }
    for (account, contacts) in [(first, false), (second, false), (second, true)] {
        assert!(turns.contains(&(account, contacts)), "{account} {contacts}: {turns:?}");
    }
}

/// A contact changed here waits for no other account's address book that still arrives, nor does
/// sending it end what was still to come of its own account's.
#[test]
fn a_changed_contact_goes_up_between_what_still_arrives() {
    let (mut a, first, _) = app(CONTACTS, DavProblem::None);
    a.session.switch_dav(Some("1"));
    let second =
        a.execute("account.add", json!({"email": "bo@example.org", "incoming": {"host": "imap.example.org"}})).unwrap()["id"].as_u64().unwrap();
    a.execute("account.davSet", json!({"id": second, "contactHomes": [format!("{CONTACTS}/bo/")]})).unwrap();
    a.passwords.insert(second, "mail".into());
    let asked: Arc<Mutex<Vec<(Id, bool)>>> = Arc::default();
    let seen = asked.clone();
    a.services.dav = Some(Box::new(move |job: DavJob| {
        seen.lock().unwrap().push((job.ask.account, !job.ask.writes.is_empty()));
        let (send, receive) = std::sync::mpsc::channel();
        let mut download = DavDownload {
            account: job.ask.account,
            email: job.ask.email.clone(),
            server: job.ask.server.clone(),
            generation: job.ask.generation,
            contacts: job.ask.contacts,
            ..Default::default()
        };
        for w in &job.ask.writes {
            download.written.push(mailcraft_model::DavWritten {
                contact: w.contact,
                kind: w.kind,
                href: w.href.clone(),
                result: mailcraft_model::DavWriteResult::NotSent,
                ..Default::default()
            });
        }
        if job.ask.contacts && job.ask.writes.is_empty() {
            let book = format!("{}people/", job.ask.homes[0]);
            let calendars = vec![DavCalendar { href: book.clone(), name: "People".into(), ..Default::default() }];
            download.listing = Some(DavListing { calendars, complete: true, capped: false });
            if job.ask.account == first {
                let change = DavChange { href: format!("{book}a.vcf"), gone: true, ..Default::default() };
                download.problem = DavProblem::Limits;
                download.collections = vec![DavRead { href: book, state: DavReadState::Read, changes: vec![change], ..Default::default() }];
            }
        }
        send.send(DavDone { download }).unwrap();
        receive
    }));
    for _ in 0..6 {
        turn(&mut a);
    }
    for account in [second, first] {
        let folder = a.session.mailbox.contact_folders.iter().find(|f| f.account == account).unwrap().id;
        a.execute("people.new", json!({"displayName": "Ada Example", "folder": folder})).unwrap();
        asked.lock().unwrap().clear();
        for _ in 0..4 {
            a.dav.next = crate::now_ms() - 1.0;
            assert!(a.dav.turn > crate::now_ms() + 20_000.0, "in between");
            a.dav_tick();
            a.dav_tick();
        }
        let asked = asked.lock().unwrap().clone();
        assert!(asked[..2].contains(&(account, true)), "{asked:?}");
        assert_eq!(asked.iter().filter(|a| **a == (first, false)).count(), 3, "{asked:?}");
    }
}
