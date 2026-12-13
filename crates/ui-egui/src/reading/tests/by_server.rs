// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The pictures of an account whose server stores every message encrypted (#1524): asked of the JMAP
//! host, never of the one that downloads directly, wherever the message is read and however it goes.
//! The names and addresses are invented.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use mailcraft_model::FolderKind;
use mailcraft_model::sync::JmapMailResult;

use super::*;
use crate::jmap_mail::{JmapJob, JmapPictureJob, NoPicture};
use crate::reading::Access;
use crate::reading::remote::AT_A_TIME;

const SESSION: &str = "https://mail.example.org/jmap/session";
type Asked = Arc<Mutex<Vec<JmapPictureJob>>>;

/// What the JMAP host answers.
type Answer = Result<Vec<u8>, NoPicture>;

/// A window on one message with one picture in each of two accounts: an ordinary one, and one whose server
/// stores every message encrypted. The messages, the host that downloads directly and what the JMAP host
/// was asked for.
fn two_accounts(answer: impl Fn() -> Answer + 'static) -> (Window, [u64; 2], Host, Asked) {
    with_pictures(1, answer)
}

/// [`two_accounts`], the encrypted message with `n` pictures.
fn with_pictures(n: usize, answer: impl Fn() -> Answer + 'static) -> (Window, [u64; 2], Host, Asked) {
    let (mut app, ids) = app_with(vec![web_message(1, "a@shop.example", "Plain", &web_pictures("plain.example", 1))]);
    let added = app.execute("account.add", json!({"email": "ada@example.org", "kind": "jmap", "jmap": {"session": SESSION, "bearer": true}}));
    let account = added.unwrap()["id"].as_u64().unwrap();
    let mb = &mut app.session.mailbox;
    mb.account_mut(account).unwrap().encrypted_bodies = true;
    let inbox = mb.folders.iter().find(|f| f.account == account && f.kind == FolderKind::Inbox).unwrap().id;
    let there = web_message(2, "b@shop.example", "Encrypted", &web_pictures("enc.example", n));
    let there = mb.add_message(Message { account, folder: inbox, parts_sealed: true, ..there }).unwrap();
    app.session.mailbox_changed();
    app.passwords.insert(account, "tok-1".into());
    let host = Host::answering(&mut app, |_| Ok(png(40, 30)));
    let asked = Asked::default();
    let sink = asked.clone();
    app.services.jmap_pictures = Some(Box::new(move |job| {
        let (tx, rx) = mpsc::channel();
        // (As a host does: with a job on hold, the server isn't asked.)
        tx.send(job.hold.clone().map_or_else(&answer, Err)).unwrap();
        sink.lock().unwrap().push(job);
        rx
    }));
    (window(app, (1280.0, 1000.0)), [ids[0], there], host, asked)
}

fn open(harness: &mut Window, id: u64) {
    select(harness, id);
    harness.state_mut().run("ui.downloadPictures", json!({"message": id})).unwrap();
    harness.run_steps(10);
}

fn urls(asked: &Asked) -> Vec<String> {
    asked.lock().unwrap().iter().map(|job| job.url.clone()).collect()
}

#[test]
fn each_accounts_pictures_go_their_own_way_and_only_when_asked() {
    let (mut harness, [plain, encrypted], host, asked) = two_accounts(|| Ok(png(40, 30)));
    for id in [plain, encrypted] {
        select(&mut harness, id);
        assert_eq!(shown(&harness, id), (0, 1, 1));
    }
    assert!(host.asked().is_empty() && asked.lock().unwrap().is_empty(), "asked for before the owner asked");
    open(&mut harness, plain);
    assert!(asked.lock().unwrap().is_empty(), "an ordinary account's picture went to the JMAP host");
    open(&mut harness, encrypted);
    assert_eq!((shown(&harness, plain), shown(&harness, encrypted)), ((1, 0, 0), (1, 0, 0)));
    assert_eq!(host.asked(), ["https://plain.example/p/0.png"]);
    let asked = asked.lock().unwrap();
    let [job] = &asked[..] else { panic!("{} jobs", asked.len()) };
    assert_eq!((job.url.as_str(), job.email.as_str(), job.session.as_str()), ("https://enc.example/p/0.png", "ada@example.org", SESSION));
    assert_eq!((job.bearer, job.secret.as_str(), job.keep), (true, "tok-1", true));
}

#[test]
fn a_failure_is_a_placeholder_and_so_is_its_retry_never_a_direct_download() {
    let all = [
        NoPicture::SignIn,
        NoPicture::TooLarge,
        NoPicture::Unreachable,
        NoPicture::Failed,
        NoPicture::NotOffered,
        NoPicture::Direct("not found".into()),
    ];
    for answer in all.map(Err).into_iter().chain([Ok(b"<html>not a picture".to_vec()), Ok(Vec::new()), Ok(vec![0; 9 * 1024 * 1024])]) {
        let (mut harness, [_, id], host, asked) = two_accounts(move || answer.clone());
        open(&mut harness, id);
        assert_eq!(shown(&harness, id), (0, 1, 1));
        assert!(says(&harness, "A picture couldn't be downloaded."));
        harness.state_mut().run("ui.retryPictures", json!({"message": id})).unwrap();
        harness.run_steps(8);
        assert_eq!(urls(&asked).len(), 2, "Try again asks the server again");
        assert!(host.asked().is_empty(), "{:?}", host.asked());
    }
}

#[test]
fn with_no_host_for_it_or_offline_or_signed_out_nothing_is_downloaded_directly() {
    let (mut harness, [plain, id], host, asked) = two_accounts(|| Ok(png(40, 30)));
    harness.state_mut().session.prefs.offline = true;
    open(&mut harness, id);
    assert!(asked.lock().unwrap().is_empty());
    harness.state_mut().session.prefs.offline = false;
    harness.state_mut().passwords.clear();
    harness.run_steps(6);
    assert_eq!(asked.lock().unwrap().iter().map(|job| job.secret.clone()).collect::<Vec<_>>(), [""], "the host says what is missing");
    assert!(host.asked().is_empty());

    let (mut harness2, [_, id], host2, _) = two_accounts(|| Ok(png(40, 30)));
    harness2.state_mut().services.jmap_pictures = None;
    harness2.state_mut().ui.download_pictures = true;
    select(&mut harness2, id);
    assert!(harness2.state_mut().run("ui.downloadPictures", json!({"message": id})).is_err());
    harness2.run_steps(6);
    assert!(says(&harness2, "This build can't download them."));
    assert!(host2.asked().is_empty());
    // And the other way round, as in the browser: only such an account has its pictures.
    let app = harness.state_mut();
    app.services.pictures = None;
    assert_eq!(crate::reading::remote::access(app, &app.session.mailbox.message(plain).unwrap().clone()), Access::Unavailable);
    assert_ne!(crate::reading::remote::access(app, &app.session.mailbox.message(id).unwrap().clone()), Access::Unavailable);
}

#[test]
fn its_own_window_a_reply_a_forward_and_a_print_ask_no_other_way() {
    for command in ["mail.reply", "mail.forward"] {
        let (mut harness, [_, id], host, asked) = two_accounts(|| Ok(png(40, 30)));
        harness.state_mut().ui.download_pictures = true;
        harness.state_mut().execute("ui.openWindow", json!({"message": id})).unwrap();
        harness.run_steps(6);
        assert_eq!(urls(&asked), ["https://enc.example/p/0.png"], "{command}");
        harness.state_mut().run("ui.clearPictureCache", json!({})).unwrap();
        harness.state_mut().execute(command, json!({"id": id})).unwrap();
        harness.run_steps(6);
        harness.state_mut().run("file.print", json!({"id": id})).unwrap();
        harness.run_steps(6);
        assert!(urls(&asked).len() > 1, "{command}: the quote asked for nothing, which shows nothing");
        assert!(host.asked().iter().all(|url| !url.contains("enc.example")), "{command}: {:?}", host.asked());
    }
}

/// The account's flag, and not the message's own (`parts_sealed`, which goes with a message wherever it is put):
/// a copy in an ordinary account has no server to ask, and one of an ordinary message has.
#[test]
fn the_account_a_message_lies_in_now_decides() {
    let (mut harness, [plain, encrypted], host, asked) = two_accounts(|| Ok(png(40, 30)));
    let mb = &harness.state().session.mailbox;
    let folder = |id: u64| mb.message(id).unwrap().folder;
    let (ordinary, kept) = (folder(plain), folder(encrypted));
    let app = harness.state_mut();
    app.session.run("mail.copy", &json!({"ids": [encrypted], "folder": ordinary})).unwrap();
    app.session.run("mail.copy", &json!({"ids": [plain], "folder": kept})).unwrap();
    let mb = &app.session.mailbox;
    let copy = |subject: &str, of: u64| mb.messages.values().find(|m| m.subject == subject && m.id != of).map(|m| (m.id, m.account)).unwrap();
    let (from_encrypted, from_plain) = (copy("Encrypted", encrypted), copy("Plain", plain));
    assert_eq!(from_encrypted.1, mb.message(plain).unwrap().account);
    assert_eq!(from_plain.1, mb.message(encrypted).unwrap().account);
    open(&mut harness, from_plain.0);
    open(&mut harness, from_encrypted.0);
    assert_eq!((urls(&asked), host.asked()), (vec!["https://plain.example/p/0.png".into()], vec!["https://enc.example/p/0.png".into()]));
}

fn account_of(harness: &Window, id: u64) -> u64 {
    harness.state().session.mailbox.message(id).unwrap().account
}

/// How many pictures the server itself was to be asked for: not those the host was only to look in its cache for.
fn sent(asked: &Asked) -> usize {
    asked.lock().unwrap().iter().filter(|job| job.hold.is_none()).count()
}

/// What the account's server last said of itself isn't the owner's change: undone or redone with one, the
/// account's pictures would go past its server.
#[test]
fn an_undo_or_a_redo_of_something_older_never_sends_the_pictures_past_the_server() {
    let (mut harness, [plain, id], host, asked) = two_accounts(|| Ok(png(40, 30)));
    let account = account_of(&harness, id);
    let app = harness.state_mut();
    let told = |app: &mut MailApp, says| app.session.mailbox.account_mut(account).unwrap().encrypted_bodies = says;
    told(app, false);
    app.session.run("mail.flag", &json!({"id": plain})).unwrap();
    told(app, true);
    assert!(app.session.undo());
    open(&mut harness, id);
    assert_eq!((sent(&asked), host.asked().len()), (1, 0), "after the undo");
    let app = harness.state_mut();
    told(app, false);
    assert!(app.session.redo() && app.session.undo());
    told(app, true);
    assert!(app.session.redo());
    app.run("ui.clearPictureCache", json!({})).unwrap();
    open(&mut harness, id);
    assert_eq!((sent(&asked), host.asked().len()), (2, 0), "after the redo");
}

#[test]
fn a_refused_password_is_sent_for_no_more_pictures_until_the_owner_gives_another() {
    for held in [false, true] {
        let (mut harness, [_, id], host, asked) = with_pictures(40, || Err(NoPicture::Refused));
        let account = account_of(&harness, id);
        if held {
            // (As in a browser whose page holds the credential: there is none to forget.)
            let app = harness.state_mut();
            app.passwords.clear();
            app.services.jmap_host_credentials = Some(Box::new(|_| true));
        }
        open(&mut harness, id);
        harness.run_steps(30);
        assert_eq!(sent(&asked), AT_A_TIME, "only those already on their way (held: {held})");
        assert_eq!(shown(&harness, id).0, 0);
        let app = harness.state_mut();
        assert!(app.jmap_refused.contains(&account) && !app.passwords.contains_key(&account) && !app.can_sync_quietly(account));
        assert!(app.account_problem_lines(account).iter().any(|line| line.contains("turned down the sign-in")));
        // Not by Try again either, nor once the pictures were let go of and are shown again.
        app.run("ui.retryPictures", json!({"message": id})).unwrap();
        harness.run_steps(20);
        harness.state_mut().run("ui.clearPictureCache", json!({})).unwrap();
        harness.run_steps(20);
        assert_eq!(sent(&asked), AT_A_TIME);
        // Another one given: asked again.
        harness.state_mut().adopt_password(account, "tok-2".into());
        harness.state_mut().run("ui.retryPictures", json!({"message": id})).unwrap();
        harness.run_steps(2);
        assert!(sent(&asked) > AT_A_TIME);
        assert!(host.asked().is_empty());
    }
}

/// A host that keeps its answers back until told: what a picture on its way says late.
type Late = Rc<RefCell<Vec<mpsc::Sender<Answer>>>>;

fn answering_late(harness: &mut Window) -> Late {
    let late = Late::default();
    let kept = late.clone();
    harness.state_mut().services.jmap_pictures = Some(Box::new(move |_| {
        let (tx, rx) = mpsc::channel();
        kept.borrow_mut().push(tx);
        rx
    }));
    late
}

#[test]
fn a_refusal_that_comes_late_is_heard_but_never_of_a_password_given_since() {
    // The pictures were let go of while on their way: the refusal still counts.
    let (mut harness, [_, id], _, _) = two_accounts(|| Ok(png(40, 30)));
    let account = account_of(&harness, id);
    let late = answering_late(&mut harness);
    open(&mut harness, id);
    harness.state_mut().run("ui.clearPictureCache", json!({})).unwrap();
    harness.run_steps(2);
    late.borrow()[0].send(Err(NoPicture::Refused)).unwrap();
    harness.run_steps(2);
    assert!(harness.state().jmap_refused.contains(&account));

    // The window gave up on it (the computer slept): so does it then.
    let (mut harness, [_, id], _, _) = two_accounts(|| Ok(png(40, 30)));
    let late = answering_late(&mut harness);
    open(&mut harness, id);
    harness.state_mut().remote_pictures.age(120_000.0);
    harness.run_steps(2);
    assert_eq!(harness.state().remote_pictures.flying(), 0);
    late.borrow()[0].send(Err(NoPicture::Refused)).unwrap();
    harness.run_steps(2);
    assert!(harness.state().jmap_refused.contains(&account));

    // Another password since: the old one's refusal says nothing of it.
    let (mut harness, [_, id], _, _) = two_accounts(|| Ok(png(40, 30)));
    let late = answering_late(&mut harness);
    open(&mut harness, id);
    harness.state_mut().adopt_password(account, "tok-2".into());
    late.borrow()[0].send(Err(NoPicture::Refused)).unwrap();
    harness.run_steps(4);
    let app = harness.state();
    assert!(!app.jmap_refused.contains(&account) && app.passwords.get(&account).is_some_and(|p| p == "tok-2"));

    // Nor, of a credential the host holds, does one refused along with another that was heard already.
    let (mut harness, [_, id], _, _) = with_pictures(2, || Ok(png(40, 30)));
    harness.state_mut().passwords.clear();
    harness.state_mut().services.jmap_host_credentials = Some(Box::new(|_| true));
    let late = answering_late(&mut harness);
    open(&mut harness, id);
    late.borrow()[0].send(Err(NoPicture::Refused)).unwrap();
    harness.run_steps(2);
    assert!(harness.state().jmap_refused.contains(&account));
    harness.state_mut().jmap_refused.remove(&account);
    late.borrow()[1].send(Err(NoPicture::Refused)).unwrap();
    harness.run_steps(2);
    assert!(!harness.state().jmap_refused.contains(&account));
}

#[test]
fn a_busy_server_is_asked_for_no_more_pictures_until_the_time_it_named_has_passed() {
    for (said, wait) in [(Some(90), 90), (None, 60), (Some(u32::MAX), 3600), (Some(0), 1)] {
        let busy = Rc::new(Cell::new(true));
        let is = busy.clone();
        let (mut harness, [_, id], host, asked) = with_pictures(20, move || if is.get() { Err(NoPicture::Busy(said)) } else { Ok(png(40, 30)) });
        open(&mut harness, id);
        harness.run_steps(20);
        // (A second is soon over, also in a test.)
        if wait > 1 {
            assert_eq!(sent(&asked), AT_A_TIME, "{said:?}");
            assert_eq!(shown(&harness, id).0, 0);
            harness.state_mut().remote_pictures.age(f64::from(wait - 20) * 1000.0);
            harness.state_mut().run("ui.retryPictures", json!({"message": id})).unwrap();
            harness.run_steps(20);
            assert_eq!(sent(&asked), AT_A_TIME, "{said:?}: not yet, and waiting isn't put off by trying");
            harness.state_mut().remote_pictures.age(20_000.0);
        } else {
            harness.state_mut().remote_pictures.age(1_000.0);
        }
        busy.set(false);
        harness.state_mut().run("ui.retryPictures", json!({"message": id})).unwrap();
        harness.run_steps(40);
        assert_eq!(shown(&harness, id).0, 20, "{said:?}");
        assert!(host.asked().is_empty());
        assert!(!harness.state().jmap_refused.contains(&account_of(&harness, id)));
    }
}

/// The Send/Receives the host was handed, for the test to answer. None starts by itself.
type Runs = Rc<RefCell<Vec<(JmapJob, mpsc::Sender<JmapMailResult>)>>>;

fn running(harness: &mut Window) -> Runs {
    let runs = Runs::default();
    let kept = runs.clone();
    let app = harness.state_mut();
    app.session.driver.set_auto_sync(false);
    app.services.jmap = Some(Box::new(move |job| {
        let (tx, rx) = mpsc::channel();
        kept.borrow_mut().push((job, tx));
        rx
    }));
    runs
}

/// The run under way ends, `whole` or not.
fn end(harness: &mut Window, runs: &Runs, whole: bool) {
    let (job, tx) = runs.borrow_mut().pop().unwrap();
    tx.send(JmapMailResult { account: job.request.account, email: job.request.email.clone(), whole, ..Default::default() }).unwrap();
    harness.run_steps(4);
    assert!(!harness.state().syncing());
}

fn try_again(harness: &mut Window, id: u64) {
    harness.state_mut().run("ui.retryPictures", json!({"message": id})).unwrap();
    harness.run_steps(40);
}

/// A 401 to the picture's own request may be what the picture's host said, passed on: no sender signs the owner out.
#[test]
fn a_picture_the_server_refuses_holds_the_accounts_pictures_and_nothing_else() {
    for by_password in [false, true] {
        let denies = Rc::new(Cell::new(true));
        let does = denies.clone();
        let (mut harness, [_, id], host, asked) = with_pictures(20, move || if does.get() { Err(NoPicture::Denied) } else { Ok(png(40, 30)) });
        let account = account_of(&harness, id);
        let runs = running(&mut harness);
        let app = harness.state_mut();
        let folder = app.session.mailbox.message(id).unwrap().folder;
        let other = web_message(3, "c@shop.example", "Another", &web_pictures("other.example", 1));
        let other = app.session.mailbox.add_message(Message { account, folder, parts_sealed: true, ..other }).unwrap();
        app.session.mailbox_changed();
        open(&mut harness, id);
        harness.run_steps(30);
        assert_eq!((sent(&asked), shown(&harness, id).0), (AT_A_TIME, 0), "only those already on their way");
        // Nothing more is sent for a picture with that token, of this message or another.
        try_again(&mut harness, id);
        open(&mut harness, other);
        assert_eq!((sent(&asked), shown(&harness, other).0), (AT_A_TIME, 0));
        assert!(says(&harness, "A picture couldn't be downloaded."));
        // And the account is signed in as before.
        let app = harness.state();
        assert!(app.passwords.get(&account).is_some_and(|p| p == "tok-1") && app.jmap_refused.is_empty() && app.can_sync_quietly(account));
        assert!(!app.account_problem_lines(account).iter().any(|line| line.contains("turned down the sign-in")));
        denies.set(false);
        if by_password {
            harness.state_mut().adopt_password(account, "tok-2".into());
        } else {
            // A Send/Receive that doesn't go well settles nothing; one that does, with that token, does.
            for (whole, then) in [(false, AT_A_TIME), (true, AT_A_TIME + 1)] {
                harness.state_mut().execute("ui.sync", json!({"account": account})).unwrap();
                assert_eq!(runs.borrow()[0].0.secret, "tok-1");
                end(&mut harness, &runs, whole);
                try_again(&mut harness, other);
                assert_eq!(sent(&asked), then, "whole: {whole}");
            }
        }
        open(&mut harness, id);
        try_again(&mut harness, id);
        assert_eq!(shown(&harness, id).0, 20);
        assert!(host.asked().is_empty(), "{:?}", host.asked());
    }
}

#[test]
fn a_send_receive_already_under_way_says_nothing_of_a_picture_refused_since() {
    let (mut harness, [_, id], _, _) = two_accounts(|| Ok(png(40, 30)));
    let account = account_of(&harness, id);
    let runs = running(&mut harness);
    let late = answering_late(&mut harness);
    open(&mut harness, id);
    harness.state_mut().execute("ui.sync", json!({"account": account})).unwrap();
    late.borrow()[0].send(Err(NoPicture::Denied)).unwrap();
    harness.run_steps(4);
    let holds: Rc<RefCell<Vec<Option<NoPicture>>>> = Default::default();
    let kept = holds.clone();
    harness.state_mut().services.jmap_pictures = Some(Box::new(move |job| {
        let (tx, rx) = mpsc::channel();
        kept.borrow_mut().push(job.hold.clone());
        tx.send(job.hold.map_or_else(|| Ok(png(40, 30)), Err)).unwrap();
        rx
    }));
    end(&mut harness, &runs, true);
    try_again(&mut harness, id);
    harness.state_mut().execute("ui.sync", json!({"account": account})).unwrap();
    end(&mut harness, &runs, true);
    try_again(&mut harness, id);
    assert_eq!(*holds.borrow(), [Some(NoPicture::Denied), None]);
    assert_eq!(shown(&harness, id), (1, 0, 0));
}

#[test]
fn what_one_account_is_told_holds_no_other_at_the_same_address() {
    for why in [NoPicture::Busy(Some(90)), NoPicture::Denied] {
        let (mut harness, [_, id], host, _) = two_accounts(|| Ok(png(40, 30)));
        let app = harness.state_mut();
        let added = app.execute("account.add", json!({"email": "bo@example.org", "kind": "jmap", "jmap": {"session": SESSION, "bearer": true}}));
        let account = added.unwrap()["id"].as_u64().unwrap();
        let mb = &mut app.session.mailbox;
        mb.account_mut(account).unwrap().encrypted_bodies = true;
        let inbox = mb.folders.iter().find(|f| f.account == account && f.kind == FolderKind::Inbox).unwrap().id;
        let his = web_message(3, "b@shop.example", "His", &web_pictures("his.example", 1));
        let his = mb.add_message(Message { account, folder: inbox, parts_sealed: true, ..his }).unwrap();
        app.session.mailbox_changed();
        // (The same token even.)
        app.passwords.insert(account, "tok-1".into());
        app.services.jmap_pictures = Some(Box::new(move |job| {
            let (tx, rx) = mpsc::channel();
            tx.send(if job.email == "ada@example.org" { Err(why.clone()) } else { job.hold.map_or_else(|| Ok(png(40, 30)), Err) }).unwrap();
            rx
        }));
        open(&mut harness, id);
        assert_eq!(shown(&harness, id).0, 0);
        open(&mut harness, his);
        assert_eq!(shown(&harness, his), (1, 0, 0));
        assert!(host.asked().is_empty());
    }
}

#[test]
fn a_clock_set_back_neither_holds_the_pictures_for_longer_nor_lets_a_busy_server_be_asked() {
    let busy = Rc::new(Cell::new(true));
    let is = busy.clone();
    let (mut harness, [_, id], _, asked) = with_pictures(20, move || if is.get() { Err(NoPicture::Busy(Some(90))) } else { Ok(png(40, 30)) });
    open(&mut harness, id);
    harness.run_steps(30);
    assert_eq!(sent(&asked), AT_A_TIME);
    // Two hours back: what was noted is further off than a server can ask for, so it is asked again,
    harness.state_mut().remote_pictures.age(-7_200_000.0);
    try_again(&mut harness, id);
    assert_eq!(sent(&asked), 2 * AT_A_TIME);
    // and what it answers now counts.
    try_again(&mut harness, id);
    assert_eq!(sent(&asked), 2 * AT_A_TIME);
    busy.set(false);
    harness.state_mut().remote_pictures.age(90_000.0);
    try_again(&mut harness, id);
    assert_eq!(shown(&harness, id).0, 20);
}

#[test]
fn options_says_which_pictures_this_build_can_show() {
    for (direct, by_server, says_so) in [
        (false, true, Some("This build shows pictures only in an account whose server downloads them: in others they stay placeholders.")),
        (false, false, Some("This build can't download pictures: they stay placeholders.")),
        (true, true, None),
    ] {
        let (mut harness, _, _, _) = two_accounts(|| Ok(png(40, 30)));
        let app = harness.state_mut();
        if !direct {
            app.services.pictures = None;
        }
        if !by_server {
            app.services.jmap_pictures = None;
        }
        app.execute("ui.backstage", json!({"value": true, "page": "options"})).unwrap();
        harness.run_steps(6);
        for line in [
            "This build shows pictures only in an account whose server downloads them: in others they stay placeholders.",
            "This build can't download pictures: they stay placeholders.",
        ] {
            assert_eq!(says(&harness, line), says_so == Some(line), "{direct} {by_server}: {line}");
        }
    }
}
