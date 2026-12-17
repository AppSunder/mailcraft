// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The end of an IMAP folder's list says what the limit left on the server (#2915).

use egui_kittest::kittest::Queryable as _;
use mailcraft_engine::Session;
use mailcraft_model::{Account, AccountKind, FolderKind, Id, Mailbox, Message};
use serde_json::json;

use super::*;
use crate::Services;

const NOW: i64 = 1_791_993_600;

type Window = egui_kittest::Harness<'static, MailApp>;

/// An IMAP account's Inbox of three messages in view, `left` more on the server.
fn window(theme: &str, left: u32) -> (Window, Id) {
    let mut mailbox = Mailbox::with_local_account("", "");
    let account =
        mailbox.add_account(Account { name: "Work".into(), email: "ada@example.org".into(), kind: AccountKind::Imap, ..Default::default() });
    let inbox = mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    for n in 1..=3 {
        let message = Message { folder: inbox, account, uid: n, subject: format!("Message {n}"), date: NOW - i64::from(n), ..Default::default() };
        mailbox.add_message(message).unwrap();
    }
    let f = mailbox.folder_mut(inbox).unwrap();
    (f.remote, f.limit_left_out) = ("INBOX".into(), left);
    let mut app = MailApp::new(Session::at(mailbox, NOW, 0), Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    app.execute("ui.theme", json!({"value": theme})).unwrap();
    app.execute("folder.select", json!({"folder": inbox})).unwrap();
    let mut harness = egui_kittest::Harness::builder()
        .with_accessibility_check(false)
        .allow_missing_glyphs()
        .with_size(vec2(1280.0, 800.0))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(
            |ui, app: &mut MailApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(6);
    (harness, inbox)
}

#[test]
fn the_list_says_how_many_are_here_and_download_all_asks_for_the_rest() {
    for theme in ["light", "dark"] {
        let (mut harness, inbox) = window(theme, 40);
        harness.query_by_label("Showing the newest 3 of 43 messages").expect("the notice");
        if let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") {
            harness.render().unwrap().save(std::path::Path::new(&dir).join(format!("left-on-server-{theme}.png"))).unwrap();
        }
        harness.query_by_label("Download all").expect("the link").click();
        harness.run_steps(3);
        assert!(harness.state().session.mailbox.folder(inbox).unwrap().all_mail, "{theme}");
        assert!(harness.state().hit.rect("downloadAll", 0).is_none());
        harness.query_by_label("The older messages in this folder come with Send/Receive.").expect("what comes next");
    }
}

#[test]
fn nothing_is_said_of_a_whole_folder() {
    let (mut harness, _) = window("light", 0);
    assert!(harness.state().hit.rect("leftOnServer", 0).is_none());
    search(&mut harness, "Message", "folder");
    assert!(harness.state().hit.rect("searchLeftOnServer", 0).is_none());
}

fn search(harness: &mut Window, query: &str, scope: &str) {
    harness.state_mut().execute("view.search", json!({"query": query, "scope": scope})).unwrap();
    harness.run_steps(4);
}

const NOT_SEARCHED: &str = "40 older messages are only on the server and weren't searched.";

/// A search says over its results, or over none, what it couldn't look at; one of a single folder
/// offers the rest of it.
#[test]
fn a_search_says_what_it_could_not_look_at() {
    for theme in ["light", "dark"] {
        for query in ["Message", "nothing has this"] {
            let (mut harness, inbox) = window(theme, 40);
            search(&mut harness, query, "folder");
            harness.query_by_label(NOT_SEARCHED).expect("the notice");
            // The end of the folder's own list isn't there as well.
            assert!(harness.state().hit.rect("leftOnServer", 0).is_none());
            if let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") {
                let name = format!("search-{}-{theme}.png", if query == "Message" { "found" } else { "none" });
                harness.render().unwrap().save(std::path::Path::new(&dir).join(name)).unwrap();
            }
            harness.query_by_label("Download all").expect("the link").click();
            harness.run_steps(3);
            assert!(harness.state().session.mailbox.folder(inbox).unwrap().all_mail);
            // It is still so until the mail comes; there is nothing more to ask for.
            assert!(harness.query_by_label(NOT_SEARCHED).is_some());
            assert!(harness.query_by_label("Download all").is_none());
        }
    }
}

/// A wider search counts every folder it covers, and offers no download of them all at once.
#[test]
fn a_wider_search_counts_its_folders_and_offers_nothing() {
    let (mut harness, inbox) = window("light", 40);
    let session = &mut harness.state_mut().session;
    let account = session.mailbox.folder(inbox).unwrap().account;
    for (kind, left) in [(FolderKind::Archive, 2), (FolderKind::Deleted, 5)] {
        let id = session.mailbox.folder_of_kind(account, kind).unwrap();
        session.mailbox.folder_mut(id).unwrap().limit_left_out = left;
    }
    for scope in ["mailbox", "everywhere"] {
        search(&mut harness, "Message", scope);
        // (Not Deleted Items, which such a search leaves out.)
        harness.query_by_label("42 older messages are only on the server and weren't searched.").unwrap_or_else(|| panic!("{scope}"));
        assert!(harness.query_by_label("Download all").is_none(), "{scope}");
    }
}

/// A filter that leaves the list empty doesn't hide that there is more on the server.
#[test]
fn it_is_said_under_a_filter_with_nothing_to_show() {
    for theme in ["light", "dark"] {
        let (mut harness, inbox) = window(theme, 40);
        harness.state_mut().execute("view.filter", json!({"value": "flagged"})).unwrap();
        harness.run_steps(4);
        assert!(harness.state_mut().session.rows().is_empty());
        harness.query_by_label("Showing the newest 3 of 43 messages").expect("the notice");
        if let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") {
            harness.render().unwrap().save(std::path::Path::new(&dir).join(format!("filter-none-{theme}.png"))).unwrap();
        }
        harness.query_by_label("Download all").expect("the link").click();
        harness.run_steps(3);
        assert!(harness.state().session.mailbox.folder(inbox).unwrap().all_mail);
    }
}

/// All chosen in File › Options: there is nothing left to ask for, only to wait for.
#[test]
fn with_no_limit_the_mail_is_only_waited_for() {
    let (mut harness, _) = window("light", 40);
    harness.state_mut().execute("file.options", json!({"syncLimit": 0})).unwrap();
    harness.run_steps(3);
    assert!(harness.state().hit.rect("leftOnServer", 0).is_some());
    assert!(harness.state().hit.rect("downloadAll", 0).is_none());
}
