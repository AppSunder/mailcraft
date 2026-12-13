// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The pictures of an account whose server stores every message encrypted (#1524): asked of the JMAP
//! host, never of the one that downloads directly, wherever the message is read and however it goes.
//! The names and addresses are invented.

use mailcraft_model::FolderKind;

use super::*;
use crate::jmap_mail::{JmapPictureJob, NoPicture};
use crate::reading::Access;

const SESSION: &str = "https://mail.example.org/jmap/session";
type Asked = Arc<Mutex<Vec<JmapPictureJob>>>;

/// What the JMAP host answers.
type Answer = Result<Vec<u8>, NoPicture>;

/// A window on one message with one picture in each of two accounts: an ordinary one, and one whose server
/// stores every message encrypted. The messages, the host that downloads directly and what the JMAP host
/// was asked for.
fn two_accounts(answer: impl Fn() -> Answer + 'static) -> (Window, [u64; 2], Host, Asked) {
    let (mut app, ids) = app_with(vec![web_message(1, "a@shop.example", "Plain", &web_pictures("plain.example", 1))]);
    let added = app.execute("account.add", json!({"email": "ada@example.org", "kind": "jmap", "jmap": {"session": SESSION, "bearer": true}}));
    let account = added.unwrap()["id"].as_u64().unwrap();
    let mb = &mut app.session.mailbox;
    mb.account_mut(account).unwrap().encrypted_bodies = true;
    let inbox = mb.folders.iter().find(|f| f.account == account && f.kind == FolderKind::Inbox).unwrap().id;
    let there = web_message(2, "b@shop.example", "Encrypted", &web_pictures("enc.example", 1));
    let there = mb.add_message(Message { account, folder: inbox, parts_sealed: true, ..there }).unwrap();
    app.session.mailbox_changed();
    app.passwords.insert(account, "tok-1".into());
    let host = Host::answering(&mut app, |_| Ok(png(40, 30)));
    let asked = Asked::default();
    let sink = asked.clone();
    app.services.jmap_pictures = Some(Box::new(move |job| {
        let (tx, rx) = mpsc::channel();
        tx.send(answer().map_err(NoPicture::words)).unwrap();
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
    let all = [NoPicture::SignIn, NoPicture::Busy, NoPicture::TooLarge, NoPicture::Unreachable, NoPicture::Failed, NoPicture::NotOffered];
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
