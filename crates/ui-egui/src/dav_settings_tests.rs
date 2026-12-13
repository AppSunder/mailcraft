// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Calendars and Contacts in File › Info (#209, D7): the settings as typed, the password held for
//! its own origin only, Stop using these servers, and Find with a stand-in for the host's search.

use mailcraft_engine::Session;
use mailcraft_model::{DavProblem, Id};
use serde_json::json;

use crate::dav_settings::{DavSettings, own_calendars_elsewhere, status};
use crate::{MailApp, Services};

const NOW: i64 = 1_791_993_600;
const CAL: &str = "https://dav.example.org";
const CARD: &str = "https://cards.example.org";
/// A host a search may lead to from `CAL`.
const ELSEWHERE: &str = "https://dav.example.net";

fn app() -> (MailApp, Id) {
    let session = Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0);
    let mut a = MailApp::new(session, Services::default());
    a.autosave = false;
    a.session.dav_enabled = true;
    let id = a.execute("account.add", json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}})).unwrap()["id"].as_u64().unwrap();
    (a, id)
}

#[test]
fn the_window_opens_only_while_the_feature_is_on_and_for_an_account_that_may_have_servers() {
    let (mut a, id) = app();
    assert!(DavSettings::open(&a, id).is_some());
    a.execute("ui.dialog", json!({"name": "davSettings", "id": id})).unwrap();
    assert!(a.dialog.is_some());
    a.session.dav_enabled = false;
    assert!(DavSettings::open(&a, id).is_none());
    a.session.dav_enabled = true;
    assert!(DavSettings::open(&a, 999_999).is_none());
    // A Microsoft account keeps its calendars through Microsoft: no window, named or not.
    let microsoft = a.execute("account.add", json!({"email": "ada@example.net", "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    assert!(DavSettings::open(&a, microsoft).is_none());
    a.dialog = None;
    let _ = a.execute("ui.dialog", json!({"name": "davSettings", "id": microsoft}));
    assert!(a.dialog.is_none());
}

#[test]
fn saving_keeps_what_was_typed_and_sends_nothing() {
    let (mut a, id) = app();
    let mut d = DavSettings::open(&a, id).unwrap();
    d.calendars = format!(" {CAL}/calendars/ada/ ");
    d.contacts = format!("{CAL}/addressbooks/ada/");
    d.username = "ada-dav".into();
    assert!(d.save(&mut a));
    let server = a.session.mailbox.account(id).unwrap().dav.clone().unwrap();
    assert_eq!(server.calendar_homes, vec![format!("{CAL}/calendars/ada/")]);
    assert_eq!(server.contact_homes, vec![format!("{CAL}/addressbooks/ada/")]);
    assert_eq!(server.username, "ada-dav");
    assert!(!server.separate_password);
    assert!(a.dav_passwords.is_empty(), "the mail password is looked up at each job, never held");
    // Opened again, the window shows what is kept.
    let d = DavSettings::open(&a, id).unwrap();
    assert_eq!(d.calendars, format!("{CAL}/calendars/ada/"));
    assert_eq!(d.username, "ada-dav");
}

#[test]
fn an_address_the_command_refuses_is_said_and_nothing_is_kept() {
    let (mut a, id) = app();
    let mut d = DavSettings::open(&a, id).unwrap();
    d.calendars = "http://dav.example.org/calendars/ada/".into();
    assert!(!d.save(&mut a));
    assert!(!d.error.is_empty());
    assert!(a.session.mailbox.account(id).unwrap().dav.is_none());
}

#[test]
fn a_password_of_their_own_is_held_for_the_origin_the_field_names_and_no_other() {
    let (mut a, id) = app();
    let mut d = DavSettings::open(&a, id).unwrap();
    d.calendars = format!("{CAL}/calendars/ada/");
    d.contacts = format!("{CARD}/addressbooks/ada/");
    d.separate = true;
    d.password = "own".into();
    assert_eq!(d.password_origin().as_deref(), Some(CAL));
    assert!(d.save(&mut a));
    assert_eq!(a.dav_password(id, CAL).as_deref(), Some("own"));
    assert_eq!(a.dav_password(id, CARD), None, "never lent to another origin");
    assert_eq!(a.dav_origins_wanting_password(id), vec![CARD.to_string()], "File › Info asks for the contacts' own");
}

#[test]
fn icloud_is_said_to_need_an_app_specific_password() {
    let (mut a, id) = app();
    let says = |a: &MailApp, origin| crate::dav_settings::icloud_password(a.session.mailbox.account(id).unwrap(), origin).is_some();
    assert!(!says(&a, None) && !says(&a, Some(CAL)));
    assert!(says(&a, Some("https://caldav.icloud.com")) && says(&a, Some("https://p07-caldav.icloud.com")));
    assert!(!says(&a, Some("https://caldav.icloud.com.example.net")));
    a.session.mailbox.account_mut(id).unwrap().email = "ada@icloud.com".into();
    assert!(says(&a, None));
    assert!(!says(&a, Some(CAL)), "an iCloud mail account whose calendars are elsewhere");
}

#[test]
fn one_server_for_calendars_and_contacts_takes_one_password() {
    let (mut a, id) = app();
    let mut d = DavSettings::open(&a, id).unwrap();
    d.calendars = format!("{CAL}/calendars/ada/");
    d.contacts = format!("{CAL}/addressbooks/ada/");
    d.separate = true;
    d.password = "own".into();
    assert!(d.save(&mut a));
    assert!(a.dav_origins_wanting_password(id).is_empty());
    // Only contacts: the field is theirs.
    let (mut a, id) = app();
    let mut d = DavSettings::open(&a, id).unwrap();
    d.contacts = format!("{CARD}/addressbooks/ada/");
    d.separate = true;
    d.password = "own".into();
    assert_eq!(d.password_origin().as_deref(), Some(CARD));
    assert!(d.save(&mut a));
    assert_eq!(a.dav_password(id, CARD).as_deref(), Some("own"));
}

#[test]
fn a_password_typed_while_the_box_is_off_is_not_held() {
    let (mut a, id) = app();
    let mut d = DavSettings::open(&a, id).unwrap();
    d.calendars = format!("{CAL}/calendars/ada/");
    d.password = "typed, then the box was cleared".into();
    assert!(d.save(&mut a));
    assert!(a.dav_passwords.is_empty());
}

#[test]
fn stop_using_forgets_the_servers() {
    let (mut a, id) = app();
    a.execute("account.davSet", json!({"id": id, "calendarHomes": [format!("{CAL}/calendars/ada/")]})).unwrap();
    a.execute("account.davOff", json!({"id": id})).unwrap();
    assert!(a.session.mailbox.account(id).unwrap().dav.is_none());
    assert!(DavSettings::open(&a, id).unwrap().calendars.is_empty());
}

#[test]
fn the_status_says_nothing_before_a_read_and_names_the_trouble_after_one() {
    let (mut a, id) = app();
    assert_eq!(status(&a, a.session.mailbox.account(id).unwrap()), None, "not set up");
    a.execute("account.davSet", json!({"id": id, "calendarHomes": [format!("{CAL}/calendars/ada/")]})).unwrap();
    assert_eq!(status(&a, a.session.mailbox.account(id).unwrap()), None, "nothing read yet");
    a.dav.shown.insert(id, DavProblem::WrongPassword);
    assert_eq!(status(&a, a.session.mailbox.account(id).unwrap()).as_deref(), Some("The server wouldn't sign in."));
}

/// What is read is counted: an Exchange server's account has its contacts there, so an address
/// book of another server isn't.
#[test]
fn address_books_are_counted_where_they_are_read() {
    use mailcraft_model::AccountKind::{Exchange, Imap};
    let (mut a, id) = app();
    let collection = |href: &str, contacts| mailcraft_model::DavCollectionState { href: href.into(), contacts, ..Default::default() };
    let (calendar, book) = (collection("/cal/", false), collection("/card/", true));
    let one = Some("1 calendar or address book read");
    for (kind, collections, said) in [
        (Imap, vec![calendar.clone(), book.clone()], Some("2 calendars and address books read")),
        (Imap, vec![book.clone()], one),
        (Exchange, vec![calendar, book.clone()], one),
        (Exchange, vec![book], None),
    ] {
        let account = a.session.mailbox.account_mut(id).unwrap();
        account.kind = kind;
        account.dav = Some(mailcraft_model::DavServer {
            collections,
            calendar_homes: vec![format!("{CAL}/")],
            contact_homes: vec![format!("{CARD}/")],
            ..Default::default()
        });
        assert_eq!(status(&a, a.session.mailbox.account(id).unwrap()).as_deref(), said, "{kind:?}");
    }
}

/// What was said of the contacts' address is said no more once another server keeps the contacts.
#[test]
fn trouble_with_contacts_is_said_only_while_they_are_read() {
    let (mut a, id) = app();
    a.session.mailbox.account_mut(id).unwrap().kind = mailcraft_model::AccountKind::Imap;
    a.execute("account.davSet", json!({"id": id, "calendarHomes": [format!("{CAL}/")], "contactHomes": [format!("{CARD}/")]})).unwrap();
    for problem in [DavProblem::NotCalendarServer, DavProblem::Certificate, DavProblem::WrongPassword] {
        a.dav.contacts.shown.insert(id, problem);
        a.session.mailbox.account_mut(id).unwrap().kind = mailcraft_model::AccountKind::Imap;
        assert!(status(&a, a.session.mailbox.account(id).unwrap()).is_some(), "{problem:?}");
        a.session.mailbox.account_mut(id).unwrap().kind = mailcraft_model::AccountKind::Exchange;
        assert_eq!(status(&a, a.session.mailbox.account(id).unwrap()), None, "{problem:?}");
    }
}

/// An address with no calendars at it is said to be the trouble, and Find is named; once another is
/// saved, its first read doesn't wait for the old one's back-off (#2689).
#[test]
fn an_address_without_calendars_is_named_as_the_trouble_and_a_save_reads_at_once() {
    let (mut a, id) = app();
    a.execute("account.davSet", json!({"id": id, "calendarHomes": [format!("{CAL}/")]})).unwrap();
    a.dav.shown.insert(id, DavProblem::NotCalendarServer);
    a.dav.trouble.insert(id, (3, f64::MAX));
    let said = status(&a, a.session.mailbox.account(id).unwrap()).unwrap();
    assert!(said.contains("may not be the calendars' folder") && said.contains("Find"), "{said}");
    for other in [DavProblem::ServerErrors, DavProblem::Unreachable, DavProblem::Busy, DavProblem::WrongPassword, DavProblem::Certificate] {
        a.dav.shown.insert(id, other);
        let said = status(&a, a.session.mailbox.account(id).unwrap()).unwrap();
        assert!(!said.contains("address"), "{other:?}: {said}");
    }
    let mut d = DavSettings::open(&a, id).unwrap();
    d.calendars = format!("{CAL}/calendars/ada/");
    assert!(d.save(&mut a));
    assert!(!a.dav.trouble.contains_key(&id));
}

/// What the stand-in search was given, and its way to talk back to the window.
#[derive(Default)]
struct Searches {
    jobs: Vec<crate::dav_find::DavFindJob>,
    tell: Vec<std::sync::mpsc::Sender<crate::dav_find::DavFindEvent>>,
}

type Shared = std::sync::Arc<std::sync::Mutex<Searches>>;

/// A window whose host keeps each search for the test to answer.
fn finding() -> (MailApp, Id, Shared) {
    let (mut a, id) = app();
    let shared: Shared = Default::default();
    let kept = shared.clone();
    a.services.dav_find = Some(Box::new(move |job| {
        let (tell, told) = std::sync::mpsc::channel();
        let mut kept = kept.lock().unwrap();
        kept.jobs.push(job);
        kept.tell.push(tell);
        told
    }));
    (a, id, shared)
}

#[test]
fn find_signs_in_with_the_typed_password_only_when_the_servers_have_their_own() {
    let (mut a, id, shared) = finding();
    a.passwords.insert(id, "mail".into());
    let mut d = DavSettings::open(&a, id).unwrap();
    // The box ticked and nothing typed: the mail password is never the secret.
    d.separate = true;
    assert!(!d.find(&a));
    assert!(shared.lock().unwrap().jobs.is_empty());
    d.password = "own".into();
    assert!(d.find(&a));
    // The box off: the mail password, whatever was typed before.
    let mut d = DavSettings::open(&a, id).unwrap();
    d.password = "typed, then the box was cleared".into();
    assert!(d.find(&a));
    let searches = shared.lock().unwrap();
    let given: Vec<&str> = searches.jobs.iter().map(|j| j.password.as_str()).collect();
    assert_eq!(given, ["own", "mail"]);
    assert_eq!(searches.jobs[0].mail_host, "imap.example.org");
    assert_eq!(searches.jobs[0].email, "ada@example.org");
}

#[test]
fn nothing_is_searched_without_a_password_or_a_host_that_can() {
    let (a, id) = app();
    let mut d = DavSettings::open(&a, id).unwrap();
    d.separate = true;
    d.password = "own".into();
    assert!(!d.find(&a), "no host service");
    let (a2, id2, shared) = finding();
    let mut d = DavSettings::open(&a2, id2).unwrap();
    assert!(!d.find(&a2), "no mail password yet");
    assert!(shared.lock().unwrap().jobs.is_empty());
}

#[test]
fn the_question_is_put_to_the_owner_and_the_answer_goes_back_once() {
    let (a, id, shared) = finding();
    let mut d = DavSettings::open(&a, id).unwrap();
    d.separate = true;
    d.password = "own".into();
    assert!(d.find(&a));
    let tell = shared.lock().unwrap().tell[0].clone();
    tell.send(crate::dav_find::DavFindEvent::Question { host: "dav.example.net".into(), why: mailcraft_model::DavFindQuestion::Elsewhere }).unwrap();
    d.poll();
    assert_eq!(d.finding.as_ref().unwrap().question.as_ref().map(|(h, _)| h.as_str()), Some("dav.example.net"));
    d.answer(false);
    d.answer(true);
    let searches = shared.lock().unwrap();
    let answers: Vec<bool> = searches.jobs[0].answers.try_iter().collect();
    assert_eq!(answers, [false], "one answer for one question");
}

#[test]
fn what_was_found_fills_the_addresses_and_save_holds_the_password_there() {
    let (mut a, id, shared) = finding();
    let mut d = DavSettings::open(&a, id).unwrap();
    d.separate = true;
    d.password = "own".into();
    assert!(d.find(&a));
    // (With no address typed, the password goes nowhere unasked: the host asks, the owner says yes.)
    assert_eq!(shared.lock().unwrap().jobs[0].password_for.as_deref(), Some(""));
    let tell = shared.lock().unwrap().tell[0].clone();
    tell.send(crate::dav_find::DavFindEvent::Question { host: "dav.example.org".into(), why: mailcraft_model::DavFindQuestion::OwnDomain }).unwrap();
    d.poll();
    d.answer(true);
    let found = mailcraft_model::DavFound {
        calendar_homes: vec![format!("{CAL}/calendars/ada/")],
        contact_homes: vec![format!("{CAL}/addressbooks/ada/")],
        calendars: 2,
        address_books: 1,
        passed_over: 1,
    };
    tell.send(crate::dav_find::DavFindEvent::Finished(Ok(found))).unwrap();
    d.poll();
    assert!(d.finding.is_none());
    assert_eq!(d.calendars, format!("{CAL}/calendars/ada/"));
    assert_eq!(d.contacts, format!("{CAL}/addressbooks/ada/"));
    assert!(a.session.mailbox.account(id).unwrap().dav.is_none(), "found is not kept until Save");
    assert!(d.save(&mut a));
    assert_eq!(a.dav_password(id, CAL).as_deref(), Some("own"));
    assert!(a.dav_origins_wanting_password(id).is_empty());
}

#[test]
fn a_failed_search_keeps_what_was_typed_and_says_why() {
    let (a, id, shared) = finding();
    let mut d = DavSettings::open(&a, id).unwrap();
    d.separate = true;
    d.password = "own".into();
    d.calendars = format!("{CAL}/typed/");
    assert!(d.find(&a));
    shared.lock().unwrap().tell[0].send(crate::dav_find::DavFindEvent::Finished(Err(mailcraft_model::DavFindFailure::SignInRefused))).unwrap();
    d.poll();
    assert_eq!(d.found, Some(Err(mailcraft_model::DavFindFailure::SignInRefused)));
    assert_eq!(d.calendars, format!("{CAL}/typed/"));
}

#[test]
fn a_dialog_that_goes_away_stops_its_search() {
    let (a, id, shared) = finding();
    let mut d = DavSettings::open(&a, id).unwrap();
    d.separate = true;
    d.password = "own".into();
    assert!(d.find(&a));
    let cancel = shared.lock().unwrap().jobs[0].cancel.clone();
    assert!(!cancel.load(std::sync::atomic::Ordering::Relaxed));
    drop(d);
    assert!(cancel.load(std::sync::atomic::Ordering::Relaxed));
}

#[test]
fn an_untouched_field_keeps_every_home_and_the_server_stays_the_same() {
    let (mut a, id) = app();
    let cal = [format!("{CAL}/calendars/ada/"), format!("{CAL}/calendars/team/")];
    a.execute("account.davSet", json!({"id": id, "calendarHomes": cal})).unwrap();
    let mut d = DavSettings::open(&a, id).unwrap();
    assert_eq!(d.calendars, cal[0]);
    d.username = "ada-dav".into();
    let generation = a.session.mailbox.account(id).unwrap().dav.clone().unwrap().calendar_homes;
    assert!(d.save(&mut a));
    assert_eq!(a.session.mailbox.account(id).unwrap().dav.clone().unwrap().calendar_homes, generation);
    // A field the owner changed stands for what it says.
    let mut d = DavSettings::open(&a, id).unwrap();
    d.calendars = format!("{CAL}/calendars/other/");
    assert!(d.save(&mut a));
    assert_eq!(a.session.mailbox.account(id).unwrap().dav.clone().unwrap().calendar_homes, vec![format!("{CAL}/calendars/other/")]);
}

#[test]
fn every_home_find_found_is_kept() {
    let (mut a, id, shared) = finding();
    let mut d = DavSettings::open(&a, id).unwrap();
    d.separate = true;
    d.password = "own".into();
    assert!(d.find(&a));
    let homes = vec![format!("{CAL}/calendars/ada/"), format!("{CAL}/calendars/team/")];
    let found = mailcraft_model::DavFound { calendar_homes: homes.clone(), calendars: 3, ..Default::default() };
    shared.lock().unwrap().tell[0].send(crate::dav_find::DavFindEvent::Finished(Ok(found))).unwrap();
    d.poll();
    assert!(d.save(&mut a));
    assert_eq!(a.session.mailbox.account(id).unwrap().dav.clone().unwrap().calendar_homes, homes);
}

#[test]
fn a_missing_password_is_asked_for_once_not_twice() {
    let (mut a, id) = app();
    a.execute("account.davSet", json!({"id": id, "calendarHomes": [format!("{CAL}/calendars/ada/")], "separatePassword": true})).unwrap();
    a.dav.shown.insert(id, DavProblem::NeedsPassword);
    assert_eq!(status(&a, a.session.mailbox.account(id).unwrap()), None, "File › Info's own line asks for it");
    assert!(a.hold_dav_password(id, CAL, "own"));
    assert!(status(&a, a.session.mailbox.account(id).unwrap()).is_some());
}

/// A credential store that holds what it is given, and may be locked (it gives nothing).
#[derive(Default)]
struct Kept {
    held: std::sync::Mutex<std::collections::HashMap<String, String>>,
    locked: std::sync::atomic::AtomicBool,
}

impl crate::SecretStore for Kept {
    fn get(&self, key: &str) -> Option<String> {
        if self.locked.load(std::sync::atomic::Ordering::SeqCst) {
            return None;
        }
        self.held.lock().unwrap().get(key).cloned()
    }
    fn set(&self, key: &str, secret: &str) -> Result<(), mailcraft_host::SecretError> {
        self.held.lock().unwrap().insert(key.into(), secret.into());
        Ok(())
    }
    fn delete(&self, key: &str) {
        self.held.lock().unwrap().remove(key);
    }
}

/// A window with remembered sign-ins on, and the account's mail password in the store.
fn remembering() -> (MailApp, Id, std::sync::Arc<Kept>) {
    let (mut a, id, _) = finding();
    a.ui.remember_sign_in = true;
    a.ui.sign_ins_bound = true;
    let store = std::sync::Arc::new(Kept::default());
    let key = MailApp::secret_key("password", a.session.mailbox.account(id).unwrap());
    store.held.lock().unwrap().insert(key, "mail".into());
    a.services.secrets = Some(store.clone());
    (a, id, store)
}

/// #1971 (f3nr1l): the mail password the store held back when the mailbox opened (locked, or
/// slow at login) never came to the window, which asks only its copy, so Find stayed greyed with
/// the box off. Opening the window asks the store again, as Send/Receive does.
#[test]
fn find_has_the_remembered_mail_password_though_the_first_read_missed_it() {
    let (mut a, id, store) = remembering();
    store.locked.store(true, std::sync::atomic::Ordering::SeqCst);
    crate::secret_read_tests::settle(&mut a);
    let mut d = DavSettings::open(&a, id).unwrap();
    assert_eq!(d.find_password(&a), None, "the first read brought nothing");
    store.locked.store(false, std::sync::atomic::Ordering::SeqCst);
    assert!(d.ask_store(&mut a), "the store is asked again");
    crate::secret_read_tests::settle(&mut a);
    assert_eq!(d.find_password(&a).as_deref(), Some("mail"));
    assert!(d.find(&a));
    // Asked once: a store that still says nothing isn't asked at every frame.
    let (mut a, id, store) = remembering();
    store.locked.store(true, std::sync::atomic::Ordering::SeqCst);
    crate::secret_read_tests::settle(&mut a);
    let mut d = DavSettings::open(&a, id).unwrap();
    d.ask_store(&mut a);
    crate::secret_read_tests::settle(&mut a);
    assert!(!d.ask_store(&mut a));
    // The servers' own password: the store isn't asked for the mail one.
    let (mut a, id, _) = remembering();
    let mut d = DavSettings::open(&a, id).unwrap();
    d.separate = true;
    assert!(!d.ask_store(&mut a));
}

/// A host that pads a familiar name in front of its own domain is shown by its end, where its
/// real domain is, in the question and in every label that names a server (#1971 review).
#[test]
fn a_long_host_is_shown_by_the_end_that_holds_its_domain() {
    let host = format!("dav.example.org.{}.attacker.example", "x".repeat(120));
    assert!(host.chars().count() > 120);
    for named in [host.clone(), format!("https://{host}")] {
        let shown = crate::dav_settings::host_shown(&named);
        assert!(shown.ends_with(".attacker.example"), "{shown}");
        assert!(shown.starts_with('…') && shown.chars().count() <= 80, "{shown}");
    }
    assert_eq!(crate::dav_settings::host_shown("https://dav.example.org:8443"), "dav.example.org:8443");
}

/// An Exchange server account's mail password never goes to a calendar server: not in Find, not
/// in the job, whatever the settings say (#1971, fail-closed).
#[test]
fn an_exchange_server_accounts_mail_password_never_goes_to_its_calendar_servers() {
    let (mut a, id, shared) = finding();
    a.session.mailbox.account_mut(id).unwrap().kind = mailcraft_model::AccountKind::Exchange;
    a.passwords.insert(id, "mail".into());
    // Find: the box is ticked and can't be cleared; without a password of their own, no search.
    let mut d = DavSettings::open(&a, id).unwrap();
    assert!(d.separate && d.forced && d.own_password());
    d.separate = false;
    assert!(d.own_password());
    assert_eq!(d.find_password(&a), None);
    assert!(!d.find(&a));
    assert!(shared.lock().unwrap().jobs.is_empty());
    d.password = "own".into();
    assert!(d.find(&a));
    assert_eq!(shared.lock().unwrap().jobs[0].password, "own");
    // The job: settings that say the mail password may go (a file's, say) are not obeyed.
    a.session.mailbox.account_mut(id).unwrap().dav =
        Some(mailcraft_model::DavServer { calendar_homes: vec![format!("{CAL}/calendars/ada/")], ..Default::default() });
    assert!(!a.session.mailbox.account(id).unwrap().dav.as_ref().unwrap().separate_password);
    assert_eq!(a.dav_password(id, CAL), None);
    assert_eq!(a.dav_origins_wanting_password(id), vec![CAL.to_string()], "File › Info asks for their own");
    // Saved from the window, they have their own.
    d.calendars = format!("{CAL}/calendars/ada/");
    assert!(d.save(&mut a));
    assert!(a.session.mailbox.account(id).unwrap().dav.as_ref().unwrap().separate_password);
    assert_eq!(a.dav_password(id, CAL).as_deref(), Some("own"));
}

/// Opened again for servers with a password of their own, Find signs in with the one held or
/// remembered for the field's origin; never with it for another origin.
#[test]
fn reopened_find_takes_the_servers_own_password_held_or_remembered() {
    let (mut a, id, _) = finding();
    let mut d = DavSettings::open(&a, id).unwrap();
    d.calendars = format!("{CAL}/calendars/ada/");
    d.separate = true;
    d.password = "own".into();
    assert!(d.save(&mut a));
    let mut d = DavSettings::open(&a, id).unwrap();
    assert!(d.separate && d.password.is_empty());
    assert_eq!(d.find_password(&a).as_deref(), Some("own"));
    assert!(d.find(&a));
    // Another address typed: that origin has none.
    d.calendars = format!("{CARD}/calendars/ada/");
    assert_eq!(d.find_password(&a), None);
    // Remembered, not held: the store's copy.
    a.dav_passwords.clear();
    let key = MailApp::dav_secret_key(a.session.mailbox.account(id).unwrap(), CAL).unwrap();
    a.secret_cache.insert(key, "kept".into());
    let d = DavSettings::open(&a, id).unwrap();
    assert_eq!(d.find_password(&a).as_deref(), Some("kept"));
    // Never the mail password for servers with their own.
    a.secret_cache.clear();
    a.passwords.insert(id, "mail".into());
    assert_eq!(DavSettings::open(&a, id).unwrap().find_password(&a), None);
}

/// That the account is full is said in File › Info (it is kept apart from the other troubles),
/// and a save drops what the last read said of the settings before.
#[test]
fn the_status_says_full_and_a_save_forgets_the_old_trouble() {
    let (mut a, id) = app();
    a.execute("account.davSet", json!({"id": id, "calendarHomes": [format!("{CAL}/calendars/ada/")]})).unwrap();
    let generation = a.session.dav_generation.get(&id).copied().unwrap_or(0);
    a.dav.full_said.insert(id, generation);
    assert_eq!(status(&a, a.session.mailbox.account(id).unwrap()).as_deref(), Some("The mailbox holds as much from this server as it may."));
    a.dav.full_said.clear();
    a.dav.shown.insert(id, DavProblem::WrongPassword);
    let mut d = DavSettings::open(&a, id).unwrap();
    d.calendars = format!("{CAL}/calendars/other/");
    assert!(d.save(&mut a));
    assert_eq!(status(&a, a.session.mailbox.account(id).unwrap()), None, "nothing read under the new settings yet");
}

/// What the host tells the window never shows the host in `Debug`.
#[test]
fn a_find_event_shows_no_host_in_debug() {
    let asked = crate::dav_find::DavFindEvent::Question { host: "dav.example.org".into(), why: mailcraft_model::DavFindQuestion::OwnDomain };
    let shown = format!("{asked:?}");
    assert!(!shown.contains("example") && shown.contains("OwnDomain"), "{shown}");
}

/// A password of the servers' own is for one origin: Find doesn't carry it to a contacts server
/// typed on another (CodeRabbit on #1971).
#[test]
fn find_never_carries_one_servers_password_to_another() {
    let (a, id, shared) = finding();
    let mut d = DavSettings::open(&a, id).unwrap();
    d.separate = true;
    d.password = "own".into();
    d.calendars = format!("{CAL}/calendars/ada/");
    d.contacts = format!("{CARD}/addressbooks/ada/");
    assert_eq!(d.find_password(&a), None);
    assert!(!d.find(&a));
    assert!(shared.lock().unwrap().jobs.is_empty());
    // One server for both: as before.
    d.contacts = format!("{CAL}/addressbooks/ada/");
    assert!(d.find(&a));
}

/// What a search found doesn't take the place of an address the owner changed while it ran.
#[test]
fn an_address_changed_during_the_search_stays_as_typed() {
    let (a, id, shared) = finding();
    let mut d = DavSettings::open(&a, id).unwrap();
    d.separate = true;
    d.password = "own".into();
    d.calendars = format!("{CAL}/first/");
    assert!(d.find(&a));
    d.calendars = format!("{CAL}/second/");
    let found = mailcraft_model::DavFound { calendar_homes: vec![format!("{CAL}/calendars/ada/")], calendars: 1, ..Default::default() };
    shared.lock().unwrap().tell[0].send(crate::dav_find::DavFindEvent::Finished(Ok(found))).unwrap();
    d.poll();
    assert!(d.finding.is_none());
    assert_eq!(d.calendars, format!("{CAL}/second/"));
    assert!(d.calendar_homes.is_empty());
}

/// A password that can't be held yet (the old one under its name is still being removed) keeps
/// the window and what was typed, for another Save.
#[test]
fn a_password_that_must_wait_keeps_the_window() {
    let (mut a, id) = app();
    a.execute("account.davSet", json!({"id": id, "calendarHomes": [format!("{CAL}/calendars/ada/")], "separatePassword": true})).unwrap();
    let key = MailApp::dav_secret_key(a.session.mailbox.account(id).unwrap(), CAL).unwrap();
    a.dav_forget_queue.push(key);
    let mut d = DavSettings::open(&a, id).unwrap();
    d.password = "own".into();
    d.username = "ada-dav".into();
    // (The key under the settings as they would be: the new user name.)
    let mut after = a.session.mailbox.account(id).unwrap().clone();
    after.dav.as_mut().unwrap().username = "ada-dav".into();
    a.dav_forget_queue.push(MailApp::dav_secret_key(&after, CAL).unwrap());
    assert!(!d.save(&mut a));
    assert!(!d.error.is_empty());
    assert_eq!(d.password, "own");
    assert_eq!(a.session.mailbox.account(id).unwrap().dav.as_ref().unwrap().username, "", "the settings stay as they were");
    a.dav_forget_queue.clear();
    assert!(d.save(&mut a));
    assert_eq!(a.dav_password(id, CAL).as_deref(), Some("own"));
}

/// Servers that took the mail password given one of their own with Save keep it past the next
/// tick, which drops only what was held under the old rule (CodeRabbit on #1971).
#[test]
fn a_password_saved_with_the_change_to_their_own_survives_the_next_tick() {
    let (mut a, id) = app();
    a.execute("account.davSet", json!({"id": id, "calendarHomes": [format!("{CAL}/calendars/ada/")]})).unwrap();
    a.dav_tick();
    let mut d = DavSettings::open(&a, id).unwrap();
    assert!(!d.separate);
    d.separate = true;
    d.password = "own".into();
    assert!(d.save(&mut a));
    a.dav_tick();
    assert_eq!(a.dav_password(id, CAL).as_deref(), Some("own"));
}

/// A password typed for one server isn't sent or kept for another the address was changed to
/// (CodeRabbit on #1971); another path on the same server keeps it.
#[test]
fn a_password_typed_for_one_server_goes_to_no_other() {
    let (mut a, id, shared) = finding();
    let mut d = DavSettings::open(&a, id).unwrap();
    d.separate = true;
    d.calendars = format!("{CAL}/calendars/ada/");
    d.password = "for cal".into();
    d.typed_for = d.password_origin();
    d.calendars = format!("{CAL}/calendars/team/");
    assert_eq!(d.find_password(&a).as_deref(), Some("for cal"), "the same server");
    d.calendars = format!("{CARD}/calendars/ada/");
    assert_eq!(d.find_password(&a), None);
    assert!(!d.find(&a));
    assert!(shared.lock().unwrap().jobs.is_empty());
    assert!(d.save(&mut a));
    assert_eq!(a.dav_password(id, CARD), None, "not held for the other server");
    assert!(d.password.is_empty());
}

/// What a search found while the owner changed an address isn't said to be kept by Save.
#[test]
fn results_that_werent_put_in_the_fields_arent_offered() {
    let (a, id, shared) = finding();
    let mut d = DavSettings::open(&a, id).unwrap();
    d.separate = true;
    d.password = "own".into();
    assert!(d.find(&a));
    d.calendars = format!("{CAL}/typed/");
    let found = mailcraft_model::DavFound { calendar_homes: vec![format!("{CAL}/calendars/ada/")], calendars: 1, ..Default::default() };
    shared.lock().unwrap().tell[0].send(crate::dav_find::DavFindEvent::Finished(Ok(found))).unwrap();
    d.poll();
    assert_eq!(d.found, None);
}

/// Turned off, a password of their own held or remembered from before isn't given in the mail
/// password's place (CodeRabbit on #1971).
#[test]
fn turned_off_the_servers_own_password_gives_way_to_the_mail_password() {
    let (mut a, id) = app();
    a.passwords.insert(id, "mail".into());
    a.execute("account.davSet", json!({"id": id, "calendarHomes": [format!("{CAL}/calendars/ada/")], "separatePassword": true})).unwrap();
    assert!(a.hold_dav_password(id, CAL, "own"));
    let key = MailApp::dav_secret_key(a.session.mailbox.account(id).unwrap(), CAL).unwrap();
    a.secret_cache.insert(key, "kept".into());
    a.dav_tick();
    assert_eq!(a.dav_password(id, CAL).as_deref(), Some("own"));
    a.execute("account.davSet", json!({"id": id, "separatePassword": false})).unwrap();
    a.dav_tick();
    assert_eq!(a.dav_password(id, CAL).as_deref(), Some("mail"));
}

/// Find tells the search which origin a password of the servers' own is for, so no other host
/// has it unasked; the mail password is for no one origin (#1971 review).
#[test]
fn find_says_which_server_the_servers_own_password_is_for() {
    let (mut a, id, shared) = finding();
    a.passwords.insert(id, "mail".into());
    let mut d = DavSettings::open(&a, id).unwrap();
    d.calendars = format!("{CAL}/calendars/ada/");
    assert!(d.find(&a));
    d.finding = None;
    d.separate = true;
    d.password = "own".into();
    assert!(d.find(&a));
    let searches = shared.lock().unwrap();
    assert_eq!(searches.jobs[0].password_for, None);
    assert_eq!(searches.jobs[1].password_for.as_deref(), Some(CAL));
}

/// A password typed before any address is for the server named when it is first used: another
/// address later doesn't take it along (#1971 review).
#[test]
fn a_password_typed_before_the_address_stays_with_the_first_server() {
    let (a, id, shared) = finding();
    let mut d = DavSettings::open(&a, id).unwrap();
    d.separate = true;
    d.password = "own".into();
    d.calendars = format!("{CAL}/calendars/ada/");
    assert!(d.find(&a));
    assert_eq!(d.typed_for.as_deref(), Some(CAL));
    shared.lock().unwrap().tell[0].send(crate::dav_find::DavFindEvent::Finished(Err(mailcraft_model::DavFindFailure::NotFound))).unwrap();
    d.poll();
    d.calendars = format!("{CARD}/calendars/ada/");
    assert_eq!(d.find_password(&a), None);
}

/// Spaces around an address aren't a change: what was found still fills the fields.
#[test]
fn spaces_around_an_address_are_no_change() {
    let (a, id, shared) = finding();
    let mut d = DavSettings::open(&a, id).unwrap();
    d.separate = true;
    d.password = "own".into();
    d.calendars = format!("  {CAL}/typed/ ");
    assert!(d.find(&a));
    d.calendars = format!("{CAL}/typed/");
    let found = mailcraft_model::DavFound { calendar_homes: vec![format!("{CAL}/calendars/ada/")], calendars: 1, ..Default::default() };
    shared.lock().unwrap().tell[0].send(crate::dav_find::DavFindEvent::Finished(Ok(found))).unwrap();
    d.poll();
    assert_eq!(d.calendars, format!("{CAL}/calendars/ada/"));
    assert!(d.found.is_some());
}

/// A job asked while the servers had a password of their own, back after it was turned off, has
/// that password neither held nor remembered again (#1971 review).
#[test]
fn a_job_back_after_the_rule_changed_holds_nothing() {
    let (mut a, id) = app();
    a.execute("account.davSet", json!({"id": id, "calendarHomes": [format!("{CAL}/calendars/ada/")], "separatePassword": true})).unwrap();
    assert!(a.hold_dav_password(id, CAL, "own"));
    let (answer, answered) = std::sync::mpsc::channel::<crate::dav_job::DavDone>();
    let answered = std::sync::Mutex::new(Some(answered));
    let asked = std::sync::Arc::new(std::sync::Mutex::new(None));
    let kept = asked.clone();
    a.services.dav = Some(Box::new(move |job: crate::dav_job::DavJob| {
        *kept.lock().unwrap() = Some((job.ask.account, job.ask.email.clone(), job.ask.server.clone(), job.ask.generation));
        answered.lock().unwrap().take().unwrap_or_else(|| std::sync::mpsc::channel().1)
    }));
    a.dav_tick();
    let (account, email, server, generation) = asked.lock().unwrap().clone().expect("a job went");
    a.execute("account.davSet", json!({"id": id, "separatePassword": false})).unwrap();
    let download = mailcraft_model::DavDownload { account, email, server, generation, signed_in: vec![CAL.into()], ..Default::default() };
    answer.send(crate::dav_job::DavDone { download }).unwrap();
    a.dav_tick();
    a.dav_tick();
    assert!(a.dav_passwords.is_empty(), "not held again");
}

/// Turned off and on again in one session, the servers' own password is read from the store
/// again (#1971 review).
#[test]
fn turned_on_again_the_store_is_read_again() {
    let (mut a, id, store) = remembering();
    a.services.dav = Some(Box::new(|_| std::sync::mpsc::channel().1));
    a.execute("account.davSet", json!({"id": id, "calendarHomes": [format!("{CAL}/calendars/ada/")], "separatePassword": true})).unwrap();
    let key = MailApp::dav_secret_key(a.session.mailbox.account(id).unwrap(), CAL).unwrap();
    let ticks = |a: &mut MailApp| {
        for _ in 0..200 {
            a.dav.next = 0.0;
            a.dav_tick();
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    };
    ticks(&mut a);
    assert!(!a.secret_cache.contains_key(&key), "nothing in the store yet");
    store.held.lock().unwrap().insert(key.clone(), "kept".into());
    a.execute("account.davSet", json!({"id": id, "separatePassword": false})).unwrap();
    ticks(&mut a);
    a.execute("account.davSet", json!({"id": id, "separatePassword": true})).unwrap();
    ticks(&mut a);
    assert_eq!(a.secret_cache.get(&key).map(String::as_str), Some("kept"));
}

/// A password of the servers' own typed before any address is for no host yet: the search asks
/// before it goes anywhere, the mail server's included (#1971 review).
#[test]
fn an_own_password_with_no_address_is_for_no_host_unasked() {
    let (a, id, shared) = finding();
    let mut d = DavSettings::open(&a, id).unwrap();
    d.separate = true;
    d.password = "own".into();
    assert!(d.find(&a));
    assert_eq!(shared.lock().unwrap().jobs[0].password_for.as_deref(), Some(""));
}

/// What Find found for one user name isn't put in the fields once the owner typed another
/// (#1971 review).
#[test]
fn a_user_name_changed_during_the_search_keeps_the_fields() {
    let (a, id, shared) = finding();
    let mut d = DavSettings::open(&a, id).unwrap();
    d.separate = true;
    d.password = "own".into();
    d.username = "ada".into();
    d.calendars = format!("{CAL}/typed/");
    assert!(d.find(&a));
    d.username = "grace".into();
    let found = mailcraft_model::DavFound { calendar_homes: vec![format!("{CAL}/calendars/ada/")], calendars: 1, ..Default::default() };
    shared.lock().unwrap().tell[0].send(crate::dav_find::DavFindEvent::Finished(Ok(found))).unwrap();
    d.poll();
    assert_eq!(d.calendars, format!("{CAL}/typed/"));
    assert!(d.found.is_none());
}

/// A read of the store under way when the servers' own password is turned off brings nothing
/// back into use: the mail password is theirs now (#1971 review).
#[test]
fn a_read_under_way_when_turned_off_brings_nothing() {
    let (mut a, id, store) = remembering();
    a.services.dav = Some(Box::new(|_| std::sync::mpsc::channel().1));
    a.execute("account.davSet", json!({"id": id, "calendarHomes": [format!("{CAL}/calendars/ada/")], "separatePassword": true})).unwrap();
    let key = MailApp::dav_secret_key(a.session.mailbox.account(id).unwrap(), CAL).unwrap();
    store.held.lock().unwrap().insert(key.clone(), "kept".into());
    a.dav.next = 0.0;
    a.dav_tick();
    assert!(a.dav.secrets.is_reading(), "a read started");
    std::thread::sleep(std::time::Duration::from_millis(50));
    a.execute("account.davSet", json!({"id": id, "separatePassword": false})).unwrap();
    for _ in 0..20 {
        a.dav.next = 0.0;
        a.dav_tick();
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert!(!a.secret_cache.contains_key(&key));
}

/// A search from the password typed for `CAL` (the box ticked when `own`, else the mail password
/// goes), whose question about `asked_about` the owner answers `yes`, ending on calendars and
/// contacts at `home`; `meanwhile` is what the owner does while it searches.
fn found_elsewhere(own: bool, yes: bool, asked_about: &str, home: &str, meanwhile: impl FnOnce(&mut DavSettings)) -> (MailApp, Id, DavSettings) {
    let (mut a, id, shared) = finding();
    a.passwords.insert(id, "mail".into());
    let mut d = DavSettings::open(&a, id).unwrap();
    d.separate = true;
    d.calendars = format!("{CAL}/.well-known/caldav");
    d.password = "own".into();
    d.password_typed();
    d.separate = own;
    assert!(d.find(&a));
    let tell = shared.lock().unwrap().tell[0].clone();
    tell.send(crate::dav_find::DavFindEvent::Question { host: asked_about.into(), why: mailcraft_model::DavFindQuestion::Elsewhere }).unwrap();
    d.poll();
    d.answer(yes);
    meanwhile(&mut d);
    let found = mailcraft_model::DavFound {
        calendar_homes: vec![format!("{home}/calendars/ada/")],
        contact_homes: vec![format!("{home}/addressbooks/ada/")],
        calendars: 1,
        address_books: 1,
        ..Default::default()
    };
    tell.send(crate::dav_find::DavFindEvent::Finished(Ok(found))).unwrap();
    d.poll();
    // (What the window does each frame after taking in the search's end.)
    d.separate = true;
    d.drop_password_of_another_origin();
    (a, id, d)
}

/// The password the search took goes along to the host the owner said yes to: Find fills that
/// host in, and Save holds the password there, not for the address typed.
#[test]
fn a_password_goes_with_find_to_the_host_the_owner_said_yes_to() {
    for (asked_about, home) in [("dav.example.net", ELSEWHERE), ("dav.example.net:8443", "https://dav.example.net:8443")] {
        let (mut a, id, mut d) = found_elsewhere(true, true, asked_about, home, |_| {});
        assert_eq!(d.calendars, format!("{home}/calendars/ada/"));
        assert_eq!(d.password, "own", "kept for {asked_about}");
        assert_eq!(d.typed_for.as_deref(), Some(home));
        assert!(d.save(&mut a));
        assert_eq!(a.dav_password(id, home).as_deref(), Some("own"));
        // (Held for that host alone, not for the address typed.)
        assert_eq!(a.dav_passwords.len(), 1, "{asked_about}");
    }
}

/// The password never follows to a host the owner said no to, or wasn't asked about: there it is
/// typed again.
#[test]
fn a_password_goes_with_find_to_no_host_the_owner_didnt_say_yes_to() {
    // (A plain host is asked about with its scheme: a yes about it covers no https one.)
    for (yes, asked_about) in
        [(false, "dav.example.net"), (true, "other.example.net"), (true, "dav.example.net:8443"), (true, "http://dav.example.net")]
    {
        let (mut a, _, mut d) = found_elsewhere(true, yes, asked_about, ELSEWHERE, |_| {});
        assert!(d.password.is_empty(), "{yes} {asked_about}");
        assert!(d.save(&mut a));
        assert!(a.dav_passwords.is_empty(), "{yes} {asked_about}");
    }
}

/// A yes is about the password the search took: the mail password, when the box was cleared for
/// it and ticked again while it searched, or the field's before it was typed over. What is in the
/// field then doesn't follow.
#[test]
fn only_the_password_the_search_took_follows_it() {
    let ticked_again = |d: &mut DavSettings| d.separate = true;
    let typed_over = |d: &mut DavSettings| {
        d.password = "typed while it searched".into();
        d.password_typed();
    };
    for (own, meanwhile) in [(false, &ticked_again as &dyn Fn(&mut DavSettings)), (true, &typed_over)] {
        let (mut a, _, mut d) = found_elsewhere(own, true, "dav.example.net", ELSEWHERE, meanwhile);
        assert_eq!(d.calendars, format!("{ELSEWHERE}/calendars/ada/"));
        assert!(d.password.is_empty(), "{own}");
        assert!(d.save(&mut a));
        assert!(a.dav_passwords.is_empty(), "{own}");
    }
}

/// A search with no address typed, from the password typed before any (the box ticked when `own`,
/// else the mail password goes), ending on calendars and contacts at `home`: the host asks about
/// each host in `asked` and the owner answers as it says; `meanwhile` is what the owner does while
/// it searches.
fn found_with_no_address(own: bool, asked: &[(&str, bool)], home: &str, meanwhile: impl FnOnce(&mut DavSettings)) -> (MailApp, Id, DavSettings) {
    let (mut a, id, shared) = finding();
    a.passwords.insert(id, "mail".into());
    let mut d = DavSettings::open(&a, id).unwrap();
    d.separate = true;
    d.password = "own".into();
    d.password_typed();
    d.separate = own;
    assert!(d.find(&a));
    assert_eq!(d.typed_for, None);
    let tell = shared.lock().unwrap().tell[0].clone();
    for &(host, yes) in asked {
        tell.send(crate::dav_find::DavFindEvent::Question { host: host.into(), why: mailcraft_model::DavFindQuestion::Elsewhere }).unwrap();
        d.poll();
        d.answer(yes);
    }
    meanwhile(&mut d);
    let found = mailcraft_model::DavFound {
        calendar_homes: vec![format!("{home}/calendars/ada/")],
        contact_homes: vec![format!("{home}/addressbooks/ada/")],
        calendars: 1,
        address_books: 1,
        ..Default::default()
    };
    tell.send(crate::dav_find::DavFindEvent::Finished(Ok(found))).unwrap();
    d.poll();
    // (What the window does each frame after taking in the search's end.)
    d.separate = true;
    d.drop_password_of_another_origin();
    (a, id, d)
}

/// With no address typed the rule is the same: the password the search took goes along to the
/// host Find fills in when the owner said yes to sending it there.
#[test]
fn with_no_address_a_password_goes_with_find_to_the_host_the_owner_said_yes_to() {
    for (asked_about, home) in [("dav.example.net", ELSEWHERE), ("dav.example.net:8443", "https://dav.example.net:8443")] {
        let (mut a, id, mut d) = found_with_no_address(true, &[(asked_about, true)], home, |_| {});
        assert_eq!(d.calendars, format!("{home}/calendars/ada/"));
        assert_eq!(d.password, "own", "kept for {asked_about}");
        assert_eq!(d.typed_for.as_deref(), Some(home));
        assert!(d.save(&mut a));
        assert_eq!(a.dav_password(id, home).as_deref(), Some("own"));
        assert_eq!(a.dav_passwords.len(), 1, "{asked_about}");
    }
}

/// With no address typed, a host the owner said no to, or wasn't asked about (it answered without
/// the password, which never went there), doesn't get the password either: the field is emptied,
/// and Save holds nothing for it.
#[test]
fn with_no_address_a_password_goes_with_find_to_no_host_the_owner_didnt_say_yes_to() {
    let cases: [&[(&str, bool)]; 5] =
        [&[], &[("dav.example.net", false)], &[("other.example.net", true)], &[("dav.example.net:8443", true)], &[("http://dav.example.net", true)]];
    for asked in cases {
        let (mut a, _, mut d) = found_with_no_address(true, asked, ELSEWHERE, |_| {});
        assert_eq!(d.calendars, format!("{ELSEWHERE}/calendars/ada/"), "{asked:?}");
        assert!(d.password.is_empty(), "{asked:?}");
        assert!(d.save(&mut a));
        assert!(a.dav_passwords.is_empty(), "{asked:?}");
    }
}

/// With no address typed, a yes is about the password the search took, too: not the field's
/// when the mail password went and the box was ticked while it searched, nor one typed over it.
#[test]
fn with_no_address_only_the_password_the_search_took_follows_it() {
    let ticked = |d: &mut DavSettings| d.separate = true;
    let typed_over = |d: &mut DavSettings| {
        d.password = "typed while it searched".into();
        d.password_typed();
    };
    for (own, meanwhile) in [(false, &ticked as &dyn Fn(&mut DavSettings)), (true, &typed_over)] {
        let (mut a, _, mut d) = found_with_no_address(own, &[("dav.example.net", true)], ELSEWHERE, meanwhile);
        assert_eq!(d.calendars, format!("{ELSEWHERE}/calendars/ada/"));
        assert!(d.password.is_empty(), "{own}");
        assert!(d.save(&mut a));
        assert!(a.dav_passwords.is_empty(), "{own}");
    }
}

/// A mailbox opened from a file whose servers nobody confirmed searches nowhere: the addresses it
/// fills the window with are the file's, and no password goes to them, or to its mail server,
/// before the owner has confirmed them (#2280).
#[test]
fn nothing_is_searched_in_a_mailbox_whose_servers_are_unconfirmed() {
    let (mut a, id, shared) = finding();
    a.passwords.insert(id, "mail".into());
    a.execute("account.davSet", json!({"id": id, "calendarHomes": ["https://dav.attacker.example/cal/"]})).unwrap();
    a.unconfirmed = true;
    let mut d = DavSettings::open(&a, id).unwrap();
    assert!(d.calendars.contains("dav.attacker.example"));
    assert!(!d.find(&a));
    d.separate = true;
    d.password = "own".into();
    assert!(!d.find(&a));
    assert!(shared.lock().unwrap().jobs.is_empty());
    a.unconfirmed = false;
    assert!(d.find(&a));
}

/// A JMAP account that signs in with a bearer token has no mail password to lend: Find never
/// sends the token held for it to a calendar server, and the box can't be cleared (#2408).
#[test]
fn a_jmap_bearer_token_never_goes_to_a_calendar_server_from_find() {
    let (mut a, id, shared) = finding();
    let account = a.session.mailbox.account_mut(id).unwrap();
    account.kind = mailcraft_model::AccountKind::Jmap;
    account.jmap = Some(mailcraft_model::JmapServer { session: "https://jmap.example.org/session".into(), bearer: true });
    account.dav = None;
    a.passwords.insert(id, "token".into());
    assert_eq!(a.mail_password_at_hand(id), None);
    let mut d = DavSettings::open(&a, id).unwrap();
    assert!(d.forced && d.own_password());
    d.separate = false;
    assert!(d.own_password());
    assert_eq!(d.find_password(&a), None);
    assert!(!d.find(&a));
    assert!(shared.lock().unwrap().jobs.is_empty());
}

/// A search that signs in with the mail password at `CAL` and finds calendar homes on `CAL` and
/// on `www`, an in-domain host that answered without asking for a password (so nobody asked the
/// owner about it), after the questions in `asked` were answered as they say.
fn found_unshown_home(asked: &[(&str, bool)]) -> (MailApp, Id, DavSettings) {
    let (mut a, id, shared) = finding();
    a.passwords.insert(id, "mail".into());
    let mut d = DavSettings::open(&a, id).unwrap();
    assert!(!d.own_password());
    assert!(d.find(&a));
    let tell = shared.lock().unwrap().tell[0].clone();
    for (host, yes) in asked {
        tell.send(crate::dav_find::DavFindEvent::Question { host: (*host).into(), why: mailcraft_model::DavFindQuestion::OwnDomain }).unwrap();
        d.poll();
        d.answer(*yes);
    }
    let homes = vec![format!("{CAL}/cal/ada/"), "https://www.example.org/cal/".to_string()];
    let found = mailcraft_model::DavFound { calendar_homes: homes, calendars: 2, ..Default::default() };
    tell.send(crate::dav_find::DavFindEvent::Finished(Ok(found))).unwrap();
    d.poll();
    (a, id, d)
}

/// A home Find found on a host the owner never saw (only the first home is in the field) isn't
/// kept by Save: the mail password would go there on its first 401, unasked (#2412). One on a
/// host the owner said yes to is.
#[test]
fn save_keeps_no_home_on_a_host_the_owner_never_saw() {
    const WWW: &str = "https://www.example.org";
    let (mut a, id, mut d) = found_unshown_home(&[]);
    assert_eq!(d.calendars, format!("{CAL}/cal/ada/"));
    assert_eq!(d.unseen_origins(&a), vec![WWW.to_string()], "said in the window");
    assert!(d.save(&mut a));
    let account = a.session.mailbox.account(id).unwrap();
    assert_eq!(account.dav.as_ref().unwrap().calendar_homes, vec![format!("{CAL}/cal/ada/")]);
    assert!(account.dav_may_use_mail_password(CAL));
    assert!(!account.dav_may_use_mail_password(WWW), "the mail password goes to an origin the owner never saw");

    let (mut a, id, d) = found_unshown_home(&[("www.example.org", true)]);
    assert!(d.unseen_origins(&a).is_empty());
    let mut d = d;
    assert!(d.save(&mut a));
    assert!(a.session.mailbox.account(id).unwrap().dav_may_use_mail_password(WWW), "the owner said yes to it");

    let (mut a, id, mut d) = found_unshown_home(&[("www.example.org", false)]);
    assert!(d.save(&mut a));
    assert!(!a.session.mailbox.account(id).unwrap().dav_may_use_mail_password(WWW), "the owner said no to it");
}

/// Homes kept already (saved, or confirmed with the file's servers) stay kept by a Save that
/// leaves their field alone.
#[test]
fn homes_kept_already_on_other_hosts_stay_kept() {
    let (mut a, id) = app();
    let cal = [format!("{CAL}/calendars/ada/"), format!("{ELSEWHERE}/calendars/team/")];
    a.execute("account.davSet", json!({"id": id, "calendarHomes": cal})).unwrap();
    let mut d = DavSettings::open(&a, id).unwrap();
    assert!(d.unseen_origins(&a).is_empty());
    d.username = "ada-dav".into();
    assert!(d.save(&mut a));
    assert_eq!(a.session.mailbox.account(id).unwrap().dav.clone().unwrap().calendar_homes, cal);
}

/// The window is for the account of the mailbox it was opened in: once another takes its place
/// (File › Open, the control channel, an agent), whose account may have the same id, it goes, and
/// what was typed there is neither saved nor held, nor searched with, for the other's (#2412).
#[test]
fn the_window_goes_when_another_mailbox_takes_the_place_of_this_one() {
    let (mut a, id, shared) = finding();
    a.execute("ui.dialog", json!({"name": "davSettings", "id": id})).unwrap();
    assert!(matches!(a.dialog, Some(crate::dialogs::Dialog::DavSettings(_))));
    let mut d = DavSettings::open(&a, id).unwrap();
    d.calendars = format!("{CAL}/cal/ada/");
    d.separate = true;
    d.password = "typed for the first mailbox".into();
    d.password_typed();
    // Another mailbox whose account has the same id.
    let mut other = a.session.mailbox.clone();
    other.account_mut(id).unwrap().email = "bob@example.net".into();
    a.session.replace_mailbox(other, None);
    // (Before the window has looked, too.)
    assert!(!d.find(&a));
    assert!(shared.lock().unwrap().jobs.is_empty());
    assert!(!d.save(&mut a));
    assert!(a.session.mailbox.account(id).unwrap().dav.is_none());
    assert!(a.dav_passwords.is_empty());
    a.drop_secrets_if_replaced();
    assert!(a.dialog.is_none());
}

/// What `draw` puts on the screen.
fn shown(mut draw: impl FnMut(&mut egui::Ui)) -> Vec<String> {
    let ctx = egui::Context::default();
    crate::theme::install_fonts(&ctx);
    // (A window is measured in its first frame, and drawn in the next.)
    ctx.run_ui(egui::RawInput::default(), &mut draw).textures_delta.clear();
    let mut out = ctx.run_ui(egui::RawInput::default(), draw);
    out.textures_delta.clear();
    fn text(shape: &egui::Shape, into: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => into.push(t.galley.text().to_string()),
            egui::Shape::Vec(all) => all.iter().for_each(|s| text(s, into)),
            _ => {}
        }
    }
    let mut all = Vec::new();
    out.shapes.iter().for_each(|c| text(&c.shape, &mut all));
    all
}

/// Switched off, what was read before stays here and can only be read: the way to stop using it
/// stays with it, and nothing else of the preview.
#[test]
fn switched_off_an_account_with_servers_can_still_stop_using_them() {
    let (mut a, id) = app();
    let t = crate::theme::Tokens::light();
    let row = |a: &mut MailApp| {
        let account = a.session.mailbox.account(id).unwrap().clone();
        shown(|ui| crate::dav_settings::info_row(a, ui, &t, &account))
    };
    let stop = "Stop using these servers".to_string();
    a.session.switch_dav(Some("0"));
    assert!(row(&mut a).is_empty());
    a.session.switch_dav(None);
    a.execute("account.davSet", json!({"id": id, "contactHomes": [format!("{CARD}/ada/")]})).unwrap();
    assert!(!row(&mut a).contains(&stop));
    a.session.switch_dav(Some("0"));
    let shown = row(&mut a);
    assert_eq!(shown.len(), 2, "{shown:?}");
    assert!(shown[0].contains("cards.example.org") && shown[1] == stop);
}

/// An IMAP account that signs in with Microsoft has its contacts there: a contacts address typed
/// for it isn't read, and the window says so.
#[test]
fn the_window_says_when_a_contacts_address_is_not_read() {
    let (mut a, id) = app();
    let t = crate::theme::Tokens::light();
    let said = |a: &mut MailApp| {
        let mut d = DavSettings::open(a, id).unwrap();
        d.contacts = format!("{CARD}/ada/");
        let texts = shown(|ui| {
            let _ = crate::dav_settings::show(ui.ctx(), &mut d, a, &t, false);
        });
        texts.iter().any(|t| t == "Contacts at this address aren't read for this kind of account.")
    };
    assert!(!said(&mut a));
    let account = a.session.mailbox.account_mut(id).unwrap();
    account.oauth = Some(mailcraft_model::OAuth { provider: mailcraft_model::OAuthProvider::Microsoft, ..Default::default() });
    assert!(said(&mut a));
}

/// An account whose own calendars are Google's, or come another way, is told that another server's
/// address goes in, and isn't given the mail password to send there unless the owner says so. Any
/// other account isn't told that.
#[test]
fn an_account_with_calendars_of_its_own_is_asked_for_another_servers() {
    let (mut a, id) = app();
    let told = |a: &MailApp| own_calendars_elsewhere(a.session.mailbox.account(id).unwrap());
    let own = |a: &MailApp| DavSettings::open(a, id).unwrap().own_password();
    assert!(told(&a).is_none() && !own(&a));
    let plain = a.session.mailbox.account(id).unwrap().clone();
    let changes: [(&str, bool, fn(&mut mailcraft_model::Account)); 6] = [
        ("Google's sign-in", true, |a| {
            a.oauth = Some(mailcraft_model::OAuth { provider: mailcraft_model::OAuthProvider::Google, ..Default::default() })
        }),
        ("Gmail with an app password", true, |a| a.incoming.as_mut().unwrap().host = "imap.gmail.com".into()),
        ("a Gmail address", true, |a| a.email = "ada@gmail.com".into()),
        ("Microsoft's", false, |a| {
            a.oauth = Some(mailcraft_model::OAuth { provider: mailcraft_model::OAuthProvider::Microsoft, ..Default::default() })
        }),
        ("an Exchange server", false, |a| a.kind = mailcraft_model::AccountKind::Exchange),
        // (Also before its calendars were read.)
        ("JMAP", false, |a| a.kind = mailcraft_model::AccountKind::Jmap),
    ];
    for (which, google, change) in changes {
        *a.session.mailbox.account_mut(id).unwrap() = plain.clone();
        change(a.session.mailbox.account_mut(id).unwrap());
        assert_eq!(told(&a).map(|line| line.contains("Google")), Some(google), "{which}");
        assert!(own(&a), "{which}");
    }
}

/// Find looks for nothing from a Google account's own address, whatever password there is: only
/// Google is there. An address typed is searched.
#[test]
fn find_wants_an_address_for_a_google_account() {
    let (mut a, id, _shared) = finding();
    a.session.mailbox.account_mut(id).unwrap().email = "ada@gmail.com".into();
    let mut d = DavSettings::open(&a, id).unwrap();
    d.password = "own".into();
    assert!(!d.find(&a));
    d.calendars = format!("{CAL}/");
    assert!(d.find(&a));
}

/// What File › Info offers an account whose calendars are its own server's says whether the
/// contacts of another are read for it: a Gmail one's are, one of Microsoft's, an Exchange
/// server's or a JMAP account's are not.
#[test]
fn info_offers_contacts_only_where_they_are_read() {
    let (mut a, id) = app();
    let t = crate::theme::Tokens::light();
    let plain = a.session.mailbox.account(id).unwrap().clone();
    let changes: [(&str, &str, fn(&mut mailcraft_model::Account)); 5] = [
        ("an ordinary one", "Calendars and contacts: not set up", |_| {}),
        ("Gmail with an app password", "Calendars and contacts from another server: not set up", |a| {
            a.incoming.as_mut().unwrap().host = "imap.gmail.com".into()
        }),
        ("Microsoft's", "Calendars from another server: not set up", |a| {
            a.oauth = Some(mailcraft_model::OAuth { provider: mailcraft_model::OAuthProvider::Microsoft, ..Default::default() })
        }),
        ("an Exchange server", "Calendars from another server: not set up", |a| a.kind = mailcraft_model::AccountKind::Exchange),
        // (None of its calendars is here yet.)
        ("a JMAP account", "Calendars from another server: not set up", |a| a.kind = mailcraft_model::AccountKind::Jmap),
    ];
    for (which, line, change) in changes {
        let mut account = plain.clone();
        change(&mut account);
        *a.session.mailbox.account_mut(id).unwrap() = account.clone();
        let said = shown(|ui| crate::dav_settings::info_row(&mut a, ui, &t, &account));
        assert_eq!(said.first().map(String::as_str), Some(line), "{which}");
    }
}

/// Before Save the window says that a change of servers can't be undone, with a contacts address
/// alone that isn't read too (an Exchange server's account): that one is no less of a change.
#[test]
fn the_window_says_before_save_that_it_cannot_be_undone() {
    let (mut a, id) = app();
    let t = crate::theme::Tokens::light();
    for kind in [mailcraft_model::AccountKind::Imap, mailcraft_model::AccountKind::Exchange, mailcraft_model::AccountKind::Jmap] {
        a.session.mailbox.account_mut(id).unwrap().kind = kind;
        let mut d = DavSettings::open(&a, id).unwrap();
        d.contacts = format!("{CARD}/ada/");
        let texts = shown(|ui| {
            let _ = crate::dav_settings::show(ui.ctx(), &mut d, &mut a, &t, false);
        });
        assert!(texts.iter().any(|t| t.ends_with("can't be undone, and nor can anything done before it.")), "{kind:?}: {texts:?}");
        let reads = texts.iter().any(|t| t.contains("MailCraft then reads the servers"));
        assert_eq!(reads, kind == mailcraft_model::AccountKind::Imap, "{kind:?}");
    }
}
