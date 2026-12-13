// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A remembered password of their own for an account's calendar servers (#209), read where it is
//! used: by the DAV job, off the window's thread, each name once in a session.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use mailcraft_engine::Session;
use mailcraft_host::SecretError;
use mailcraft_model::{DavDownload, DavProblem, Id};
use serde_json::json;

use crate::{DavDone, DavJob, MailApp, SecretStore, Services};

const NOW: i64 = 1_791_993_600;
const HOME: &str = "https://dav.example.org";

/// A store that keeps what it is given and counts how often it is asked; with a gate, the first
/// read says when it has copied what it found and waits to be let go before it answers.
#[derive(Default)]
pub(super) struct Store {
    held: Mutex<HashMap<String, String>>,
    pub(super) asked: AtomicUsize,
    gate: Mutex<Option<(std::sync::mpsc::Sender<()>, std::sync::mpsc::Receiver<()>)>>,
}

impl SecretStore for Store {
    fn get(&self, key: &str) -> Option<String> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        let found = self.held.lock().ok()?.get(key).cloned();
        let gate = self.gate.lock().ok()?.take();
        if let Some((copied, go)) = gate {
            let _ = copied.send(());
            let _ = go.recv();
        }
        found
    }
    fn set(&self, key: &str, secret: &str) -> Result<(), SecretError> {
        self.held.lock().map_err(|_| SecretError::Refused)?.insert(key.into(), secret.into());
        Ok(())
    }
    fn delete(&self, key: &str) {
        if let Ok(mut held) = self.held.lock() {
            held.remove(key);
        }
    }
}

type Sent = Arc<Mutex<Vec<HashMap<String, String>>>>;

/// A window with one account whose calendar server has a password of its own (or shares the
/// mail one), a store, and a host that notes the passwords each job was given.
fn app(store: &Arc<Store>, separate: bool) -> (MailApp, Id, Sent) {
    let session = Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0);
    let services = Services { secrets: Some(store.clone()), ..Services::default() };
    let mut a = MailApp::new(session, services);
    a.autosave = false;
    a.session.dav_enabled = true;
    let id = a.execute("account.add", json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}})).unwrap()["id"].as_u64().unwrap();
    a.execute("account.davSet", json!({"id": id, "calendarHomes": [format!("{HOME}/cal/ada/")], "separatePassword": separate})).unwrap();
    let sent: Sent = Arc::default();
    let seen = sent.clone();
    a.services.dav = Some(Box::new(move |job: DavJob| {
        seen.lock().unwrap().push(job.passwords.clone());
        let (send, receive) = std::sync::mpsc::channel();
        let download = DavDownload { account: job.ask.account, email: job.ask.email.clone(), server: job.ask.server.clone(), ..Default::default() };
        send.send(DavDone { download }).unwrap();
        receive
    }));
    (a, id, sent)
}

fn key(a: &MailApp, id: Id) -> String {
    MailApp::dav_secret_key(a.session.mailbox.account(id).unwrap(), HOME).unwrap()
}

/// Tick until a job has started and its answer is taken in (or give up: none was to start).
fn until_a_job(a: &mut MailApp, sent: &Sent) {
    for _ in 0..2_000 {
        a.dav_tick();
        if !sent.lock().unwrap().is_empty() {
            a.dav_tick();
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn a_remembered_password_of_their_own_is_read_and_given_to_the_job() {
    let store = Arc::new(Store::default());
    let (mut a, id, sent) = app(&store, true);
    store.set(&key(&a, id), "own").unwrap();
    until_a_job(&mut a, &sent);
    let sent = sent.lock().unwrap();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].get(HOME).map(String::as_str), Some("own"));
    assert!(a.ui.remembered_keys.contains(&key(&a, id)), "noted for Remove all data");
}

#[test]
fn a_name_is_asked_once_a_session_and_a_miss_stays_a_miss() {
    let store = Arc::new(Store::default());
    let (mut a, _, sent) = app(&store, true);
    until_a_job(&mut a, &sent);
    assert_eq!(store.asked.load(Ordering::SeqCst), 1);
    assert_eq!(sent.lock().unwrap()[0].len(), 0, "nothing to give");
    // The next jobs don't ask again (a locked store would prompt at every one).
    a.dav.next = 0.0;
    a.dav.trouble.clear();
    a.dav_tick();
    a.dav_tick();
    assert_eq!(store.asked.load(Ordering::SeqCst), 1);
}

#[test]
fn another_user_name_asks_for_its_own_name_and_never_gets_the_old_one() {
    let store = Arc::new(Store::default());
    let (mut a, id, sent) = app(&store, true);
    let old = key(&a, id);
    store.set(&old, "old").unwrap();
    a.execute("account.davSet", json!({"id": id, "username": "grace"})).unwrap();
    let new = key(&a, id);
    assert_ne!(old, new);
    until_a_job(&mut a, &sent);
    assert_eq!(sent.lock().unwrap()[0].get(HOME), None);
    assert!(!a.secret_cache.contains_key(&old));
}

#[test]
fn nothing_is_asked_while_remembering_is_off_or_for_a_mailbox_nobody_confirmed() {
    for off in [true, false] {
        let store = Arc::new(Store::default());
        let (mut a, id, sent) = app(&store, true);
        store.set(&key(&a, id), "own").unwrap();
        if off {
            a.ui.remember_sign_in = false;
        } else {
            a.unconfirmed = true;
        }
        until_a_job(&mut a, &sent);
        assert_eq!(store.asked.load(Ordering::SeqCst), 0);
        assert!(sent.lock().unwrap().iter().all(|passwords| passwords.is_empty()));
    }
}

#[test]
fn a_name_with_a_forget_pending_is_not_asked() {
    let store = Arc::new(Store::default());
    let (mut a, id, sent) = app(&store, true);
    let k = key(&a, id);
    store.set(&k, "own").unwrap();
    a.dav_forget_queue.push(k.clone());
    until_a_job(&mut a, &sent);
    assert_eq!(store.asked.load(Ordering::SeqCst), 0);
    assert!(!a.secret_cache.contains_key(&k));
}

#[test]
fn servers_that_share_the_mail_password_need_nothing_read() {
    let store = Arc::new(Store::default());
    let (mut a, id, sent) = app(&store, false);
    a.passwords.insert(id, "mail".into());
    until_a_job(&mut a, &sent);
    assert_eq!(store.asked.load(Ordering::SeqCst), 0);
    assert_eq!(sent.lock().unwrap()[0].get(HOME).map(String::as_str), Some("mail"));
}

/// A window whose host signs in to the home with whatever it is given (`took`), or refuses it.
fn signing_in(store: &Arc<Store>, separate: bool, took: bool) -> (MailApp, Id, Sent) {
    let home = || vec![HOME.to_string()];
    if took {
        answering(store, separate, home(), vec![], DavProblem::None)
    } else {
        answering(store, separate, vec![], home(), DavProblem::WrongPassword)
    }
}

/// A window whose host answers each job with `problem`, and these origins signed in and refused.
fn answering(store: &Arc<Store>, separate: bool, signed_in: Vec<String>, refused: Vec<String>, problem: DavProblem) -> (MailApp, Id, Sent) {
    let (mut a, id, sent) = app(store, separate);
    let seen = sent.clone();
    a.services.dav = Some(Box::new(move |job: DavJob| {
        seen.lock().unwrap().push(job.passwords.clone());
        let (send, receive) = std::sync::mpsc::channel();
        let download = DavDownload {
            account: job.ask.account,
            email: job.ask.email.clone(),
            server: job.ask.server.clone(),
            generation: job.ask.generation,
            signed_in: signed_in.clone(),
            refused: refused.clone(),
            problem,
            ..Default::default()
        };
        send.send(DavDone { download }).unwrap();
        receive
    }));
    (a, id, sent)
}

/// With calendars on two servers, the one that refused its password has it forgotten. The other
/// was never come to: its password stays, held and in the store.
#[test]
fn only_the_password_of_the_server_that_refused_it_is_forgotten() {
    const OTHER: &str = "https://other.example.org";
    for held in [true, false] {
        let store = Arc::new(Store::default());
        let (mut a, id, sent) = answering(&store, true, vec![], vec![OTHER.to_string()], DavProblem::WrongPassword);
        let homes = [format!("{HOME}/cal/ada/"), format!("{OTHER}/cal/ada/")];
        a.execute("account.davSet", json!({"id": id, "calendarHomes": homes, "separatePassword": true})).unwrap();
        let account = a.session.mailbox.account(id).cloned().unwrap();
        let (home, other) = (MailApp::dav_secret_key(&account, HOME).unwrap(), MailApp::dav_secret_key(&account, OTHER).unwrap());
        store.set(&home, "good").unwrap();
        store.set(&other, "bad").unwrap();
        if held {
            a.dav_passwords.insert((id, HOME.into()), "good".into());
            a.dav_passwords.insert((id, OTHER.into()), "bad".into());
        }
        until_a_job(&mut a, &sent);
        assert_eq!(sent.lock().unwrap()[0].len(), 2, "both went to the job");
        assert_eq!((a.dav_password(id, HOME).as_deref(), a.dav_password(id, OTHER)), (Some("good"), None), "held {held}");
        if !held {
            until_forgotten(&mut a, &other);
        }
        assert_eq!(store.held.lock().unwrap().get(&home).map(String::as_str), Some("good"), "held {held}");
    }
}

#[test]
fn a_password_the_server_took_is_remembered_when_the_owner_lets_it_be() {
    let store = Arc::new(Store::default());
    let (mut a, id, sent) = signing_in(&store, true, true);
    a.dav_passwords.insert((id, HOME.into()), "typed".into());
    until_a_job(&mut a, &sent);
    let k = key(&a, id);
    assert_eq!(store.held.lock().unwrap().get(&k).map(String::as_str), Some("typed"));
    assert!(a.ui.remembered_keys.contains(&k), "noted for Remove all data");
    // A new window finds it there: the next session reads it back.
    let (mut b, id, sent) = app(&store, true);
    until_a_job(&mut b, &sent);
    assert_eq!(sent.lock().unwrap()[0].get(HOME).map(String::as_str), Some("typed"));
    assert_eq!(key(&b, id), k);
}

#[test]
fn nothing_is_written_while_remembering_is_off_or_for_a_refused_password() {
    for (remember, took) in [(false, true), (true, false)] {
        let store = Arc::new(Store::default());
        let (mut a, id, sent) = signing_in(&store, true, took);
        a.ui.remember_sign_in = remember;
        a.dav_passwords.insert((id, HOME.into()), "typed".into());
        until_a_job(&mut a, &sent);
        assert!(store.held.lock().unwrap().is_empty(), "remember {remember}, took {took}");
    }
}

#[test]
fn the_mail_password_is_never_written_under_a_calendar_server_s_name() {
    let store = Arc::new(Store::default());
    let (mut a, id, sent) = signing_in(&store, false, true);
    a.passwords.insert(id, "mail".into());
    until_a_job(&mut a, &sent);
    assert_eq!(sent.lock().unwrap()[0].get(HOME).map(String::as_str), Some("mail"));
    assert!(store.held.lock().unwrap().is_empty());
}

#[test]
fn a_password_is_not_written_while_a_forget_is_pending_for_its_name() {
    let store = Arc::new(Store::default());
    let (mut a, id, _) = signing_in(&store, true, true);
    let k = key(&a, id);
    a.dav_forget_queue.push(k.clone());
    a.remember_dav_password(id, HOME, "typed");
    assert!(store.held.lock().unwrap().is_empty());
    a.dav_forget_queue.clear();
    a.remember_dav_password(id, HOME, "typed");
    assert_eq!(store.held.lock().unwrap().get(&k).map(String::as_str), Some("typed"));
}

#[test]
fn a_remembered_password_the_server_refused_is_asked_for_again() {
    let store = Arc::new(Store::default());
    let (mut a, id, sent) = signing_in(&store, true, false);
    store.set(&key(&a, id), "old").unwrap();
    until_a_job(&mut a, &sent);
    assert_eq!(sent.lock().unwrap()[0].get(HOME).map(String::as_str), Some("old"), "it was tried");
    assert_eq!(a.dav_password(id, HOME), None, "not offered again");
    assert_eq!(a.dav_origins_wanting_password(id), vec![HOME.to_string()], "File › Info asks for another");
    assert!(!a.dav_secret_may_come(id, HOME), "and says so: nothing more will come from the store");
    // It goes from the store too, so the next start doesn't try it again.
    let k = key(&a, id);
    until_forgotten(&mut a, &k);
    assert!(store.held.lock().unwrap().get(&k).is_none(), "removed from the store");
    let (mut b, _, sent) = app(&store, true);
    until_a_job(&mut b, &sent);
    assert_eq!(sent.lock().unwrap()[0].get(HOME), None, "the next session doesn't send it");
    // A password typed after it is not touched by the refusal of the remembered one.
    assert!(a.hold_dav_password(id, HOME, "new"));
    assert_eq!(a.dav_password(id, HOME).as_deref(), Some("new"));
}

/// Start the store's read that is wanted, and wait until its answer is taken in.
fn until_read(a: &mut MailApp) {
    assert!(a.dav_secrets_first(), "a read starts");
    for _ in 0..2_000 {
        if !a.dav_secrets_first() && !a.dav.secrets.is_reading() {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("the read never answered");
}

/// Poll the threads forgetting passwords until none is pending for `k`.
fn until_forgotten(a: &mut MailApp, k: &str) {
    for _ in 0..2_000 {
        a.poll_dav_forgetting();
        if !a.dav_forget_pending(k) {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("the forget never finished");
}

#[test]
fn file_info_waits_for_the_store_before_it_asks_for_a_password() {
    let store = Arc::new(Store::default());
    let (mut a, id, sent) = app(&store, true);
    store.set(&key(&a, id), "kept").unwrap();
    assert_eq!(a.dav_origins_wanting_password(id), vec![HOME.to_string()], "nothing read yet");
    assert!(a.dav_secret_may_come(id, HOME), "File › Info doesn't ask before the store was read (started offline)");
    until_a_job(&mut a, &sent);
    assert!(a.dav_origins_wanting_password(id).is_empty(), "the store had it");
    // With nothing in the store, once it was asked, File › Info asks.
    let empty = Arc::new(Store::default());
    let (mut b, id, sent) = app(&empty, true);
    until_a_job(&mut b, &sent);
    assert!(!b.dav_secret_may_come(id, HOME));
    assert_eq!(b.dav_origins_wanting_password(id), vec![HOME.to_string()]);
    // While remembering is off nothing is read, so nothing is waited for.
    let (mut c, id, _) = app(&empty, true);
    c.ui.remember_sign_in = false;
    assert!(!c.dav_secret_may_come(id, HOME));
}

#[test]
fn file_info_waits_only_for_a_read_that_asks_the_name() {
    const OTHER: &str = "https://team.example.org";
    let store = Arc::new(Store::default());
    let (mut a, id, sent) = app(&store, true);
    until_a_job(&mut a, &sent);
    assert!(!a.dav_secret_may_come(id, HOME), "asked, and nothing came");
    // A second server comes, and the read for it waits (a locked store).
    a.execute(
        "account.davSet",
        json!({"id": id, "calendarHomes": [format!("{HOME}/cal/ada/"), format!("{OTHER}/cal/ada/")], "separatePassword": true}),
    )
    .unwrap();
    let (copied, reached) = std::sync::mpsc::channel();
    let (go, wait) = std::sync::mpsc::channel();
    *store.gate.lock().unwrap() = Some((copied, wait));
    assert!(a.dav_secrets_first(), "the read for the second server starts");
    reached.recv().unwrap();
    assert!(a.dav_secret_may_come(id, OTHER), "the read under way asks it");
    assert!(!a.dav_secret_may_come(id, HOME), "the read under way can't bring the first one");
    assert!(a.dav_origins_wanting_password(id).contains(&HOME.to_string()));
    go.send(()).unwrap();
}

#[test]
fn a_read_under_way_when_the_account_is_removed_brings_nothing_back() {
    let store = Arc::new(Store::default());
    let (mut a, id, _) = app(&store, true);
    let k = key(&a, id);
    store.set(&k, "old").unwrap();
    let (copied, reached) = std::sync::mpsc::channel();
    let (go, wait) = std::sync::mpsc::channel();
    *store.gate.lock().unwrap() = Some((copied, wait));
    assert!(a.dav_secrets_first(), "the read starts");
    reached.recv().unwrap();
    // The read has the old password in hand. Meanwhile the account's secrets are forgotten (it
    // is removed), and it comes back (Undo).
    let account = a.session.mailbox.account(id).cloned().unwrap();
    a.forget_secrets(&account, true);
    assert!(store.held.lock().unwrap().get(&k).is_none(), "the store has forgotten it");
    go.send(()).unwrap();
    for _ in 0..2_000 {
        if !a.dav_secrets_first() || !a.dav.secrets.is_reading() {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!a.dav.secrets.is_reading(), "the read has answered and was taken in");
    assert_eq!(a.dav_password(id, HOME), None, "what the read brought from before the forget isn't taken in");
}

#[test]
fn a_read_that_was_under_way_when_its_name_was_forgotten_brings_nothing_back() {
    let store = Arc::new(Store::default());
    let (mut a, id, _) = app(&store, true);
    let k = key(&a, id);
    store.set(&k, "old").unwrap();
    let (copied, reached) = std::sync::mpsc::channel();
    let (go, wait) = std::sync::mpsc::channel();
    *store.gate.lock().unwrap() = Some((copied, wait));
    assert!(a.dav_secrets_first(), "the read starts");
    reached.recv().unwrap();
    // The read has the old password in hand. Meanwhile the servers change and change back: the
    // old name is forgotten, and given again.
    a.execute("account.davSet", json!({"id": id, "username": "grace"})).unwrap();
    a.execute("account.davSet", json!({"id": id, "username": ""})).unwrap();
    assert_eq!(key(&a, id), k);
    for _ in 0..2_000 {
        a.poll_dav_forgetting();
        if !a.dav_forget_pending(&k) {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!a.dav_forget_pending(&k) && store.held.lock().unwrap().get(&k).is_none(), "the forget is done");
    // Only now does the read answer, with what it had.
    go.send(()).unwrap();
    for _ in 0..2_000 {
        if !a.dav_secrets_first() || !a.dav.secrets.is_reading() {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!a.dav.secrets.is_reading(), "the read has answered and was taken in");
    assert_eq!(a.dav_password(id, HOME), None, "what the read brought from before the forget isn't taken in");
}

#[test]
fn a_read_under_way_when_remembering_is_switched_off_brings_nothing_back() {
    let store = Arc::new(Store::default());
    let (mut a, id, _) = app(&store, true);
    let k = key(&a, id);
    store.set(&k, "old").unwrap();
    let (copied, reached) = std::sync::mpsc::channel();
    let (go, wait) = std::sync::mpsc::channel();
    *store.gate.lock().unwrap() = Some((copied, wait));
    assert!(a.dav_secrets_first(), "the read starts");
    reached.recv().unwrap();
    // The read has the old password in hand. Meanwhile the owner switches remembering off, and
    // what was kept goes.
    a.execute("ui.rememberSignIn", json!({"value": false})).unwrap();
    assert!(store.held.lock().unwrap().get(&k).is_none(), "the store has forgotten it");
    go.send(()).unwrap();
    for _ in 0..2_000 {
        if !a.dav_secrets_first() || !a.dav.secrets.is_reading() {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(!a.dav.secrets.is_reading(), "the read has answered and was taken in");
    assert_eq!(a.dav_password(id, HOME), None, "what the read brought from before the switch isn't taken in");
}

/// Settings an account of its kind may not have are never used: nothing of the store is read for
/// them (a locked store would prompt for nothing, #2419).
#[test]
fn no_name_is_read_for_an_account_that_may_have_no_calendar_server() {
    let store = Arc::new(Store::default());
    let (mut a, id, _) = app(&store, true);
    store.set(&key(&a, id), "own").unwrap();
    a.session.mailbox.account_mut(id).unwrap().kind = mailcraft_model::AccountKind::Microsoft;
    assert!(a.session.mailbox.account(id).unwrap().dav.is_some());
    assert!(!a.dav_secrets_first(), "no read starts");
    assert_eq!(store.asked.load(Ordering::SeqCst), 0);
}

/// The store isn't asked for the password of a contacts server that isn't read (the account's own
/// server keeps its contacts), as the owner isn't (`dav_origins_wanting_password`); of one that is
/// read, it is.
#[test]
fn a_contacts_servers_password_is_looked_up_only_when_it_is_read() {
    let store = Arc::new(Store::default());
    let (mut a, id, _) = app(&store, true);
    let book = "https://cards.example.org/ada/";
    a.session.mailbox.account_mut(id).unwrap().kind = mailcraft_model::AccountKind::Exchange;
    a.execute("account.davSet", json!({"id": id, "calendarHomes": [], "contactHomes": [book], "separatePassword": true})).unwrap();
    assert!(!a.dav_secrets_first(), "no read starts");
    a.execute("account.davSet", json!({"id": id, "calendarHomes": [format!("{HOME}/cal/ada/")], "contactHomes": [book], "separatePassword": true}))
        .unwrap();
    // (Once the calendar server's password, forgotten above with its address, is out of the store:
    // that looks into it too.)
    let k = key(&a, id);
    until_forgotten(&mut a, &k);
    let before = store.asked.load(Ordering::SeqCst);
    until_read(&mut a);
    assert_eq!(store.asked.load(Ordering::SeqCst) - before, 1, "the calendar server's alone");
    a.session.mailbox.account_mut(id).unwrap().kind = mailcraft_model::AccountKind::Imap;
    until_read(&mut a);
    assert_eq!(store.asked.load(Ordering::SeqCst) - before, 2, "and the contacts server's, once it is read");
}

/// A contacts server of its own that refuses its password: that one alone is forgotten, held and in
/// the store, and the calendars go on with theirs. The mail password, which is the owner's to
/// change elsewhere, stays, and isn't sent to the contacts server again.
#[test]
fn a_contacts_server_that_refuses_its_password_leaves_the_calendars_theirs() {
    const CARDS: &str = "https://cards.example.org";
    for separate in [true, false] {
        let store = Arc::new(Store::default());
        let (mut a, id, _) = app(&store, separate);
        let homes =
            json!({"id": id, "calendarHomes": [format!("{HOME}/cal/ada/")], "contactHomes": [format!("{CARDS}/ada/")], "separatePassword": separate});
        a.execute("account.davSet", homes).unwrap();
        let account = a.session.mailbox.account(id).cloned().unwrap();
        let (home, cards) = (MailApp::dav_secret_key(&account, HOME).unwrap(), MailApp::dav_secret_key(&account, CARDS).unwrap());
        if separate {
            store.set(&home, "good").unwrap();
            store.set(&cards, "bad").unwrap();
        } else {
            a.passwords.insert(id, "mail".into());
        }
        let jobs: Arc<Mutex<Vec<(bool, Option<String>)>>> = Arc::default();
        let seen = jobs.clone();
        a.services.dav = Some(Box::new(move |job: DavJob| {
            let origin = if job.ask.contacts { CARDS } else { HOME };
            seen.lock().unwrap().push((job.ask.contacts, job.passwords.get(origin).cloned()));
            let (send, receive) = std::sync::mpsc::channel();
            let download = DavDownload {
                account: job.ask.account,
                email: job.ask.email.clone(),
                server: job.ask.server.clone(),
                generation: job.ask.generation,
                contacts: job.ask.contacts,
                signed_in: if job.ask.contacts { vec![] } else { vec![HOME.to_string()] },
                refused: if job.ask.contacts { vec![CARDS.to_string()] } else { vec![] },
                problem: if job.ask.contacts { DavProblem::WrongPassword } else { DavProblem::None },
                ..Default::default()
            };
            send.send(DavDone { download }).unwrap();
            receive
        }));
        for _ in 0..2_000 {
            a.dav.next = 0.0;
            a.dav.contacts.trouble.clear();
            a.dav_tick();
            if jobs.lock().unwrap().iter().filter(|(contacts, _)| !contacts).count() >= 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        a.dav_tick();
        let jobs = jobs.lock().unwrap().clone();
        let password = if separate { ["good", "bad"] } else { ["mail", "mail"] }.map(|p| Some(p.to_string()));
        assert!(jobs.iter().filter(|j| !j.0).all(|j| j.1 == password[0]), "{jobs:?}");
        assert_eq!(jobs.iter().filter(|j| j.0 && j.1 == password[1]).count(), 1, "refused once, and not sent again: {jobs:?}");
        if separate {
            until_forgotten(&mut a, &cards);
            assert_eq!((a.dav_password(id, HOME).as_deref(), a.dav_password(id, CARDS)), (Some("good"), None));
            let held = store.held.lock().unwrap().clone();
            assert_eq!((held.get(&home).map(String::as_str), held.get(&cards)), (Some("good"), None));
        } else {
            assert_eq!(a.passwords.get(&id).map(String::as_str), Some("mail"));
        }
    }
}
