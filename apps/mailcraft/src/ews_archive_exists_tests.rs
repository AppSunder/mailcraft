// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Mail waiting in the Archive of an Exchange server account whose server has an Archive this
//! mailbox isn't tied to (#2797): the folder is found and tied, the mail goes up once, and
//! nothing is made, renamed or deleted on the server. By the window, the host's own runner and the
//! strict stand-in on loopback; every name, address and id is invented.

use mailcraft_engine::Session;
use mailcraft_model::{FolderKind, Id, Mailbox};
use mailcraft_ui_egui::{MailApp, Services};
use serde_json::json;

use crate::ews_mail_flow::{ME, NOW, PASSWORD, Server, USER, send_receive, serve};

const REFUSED: &str = "Couldn't make the folder \"Archive\"";

/// A window with the account added and read once.
fn window(server: &Server) -> (MailApp, Id) {
    let session = Session::at(Mailbox::with_local_account("", ""), NOW, 0);
    let mut app = MailApp::new(session, Services::default());
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    let ctx = egui::Context::default();
    app.services.ews = Some(Box::new(move |job| crate::ews_runner::run_mail(job, &ctx)));
    let added = app.execute("account.add", json!({"email": ME, "kind": "exchange", "ews": {"url": server.url, "username": USER}})).unwrap();
    let account = added["id"].as_u64().unwrap();
    send_receive(&mut app, json!({"account": account, "password": PASSWORD}));
    (app, account)
}

/// The subjects of what lies in the folder `id` on the server, in order.
fn there(server: &Server, id: &str) -> Vec<String> {
    let mut subjects: Vec<String> = server.standin.state().items.iter().filter(|i| i.folder == id).map(|i| i.subject.clone()).collect();
    subjects.sort();
    subjects
}

/// The account's one folder called Archive here, and the subjects in it, in order.
fn here(app: &MailApp, account: Id) -> (Id, Vec<String>) {
    let mb = &app.session.mailbox;
    let named: Vec<Id> = mb.folders.iter().filter(|f| f.account == account && f.name == "Archive").map(|f| f.id).collect();
    let archive = mb.folder_of_kind(account, FolderKind::Archive).unwrap();
    assert_eq!(named, [archive], "one Archive here");
    let mut subjects: Vec<String> = mb.messages_in(archive).map(|m| m.subject.clone()).collect();
    subjects.sort();
    (archive, subjects)
}

fn archive(app: &mut MailApp, subject: &str) {
    let id = app.session.mailbox.messages.values().find(|m| m.subject == subject).map(|m| m.id).unwrap();
    app.run("mail.archive", json!({"ids": [id]})).unwrap();
}

/// Nothing was made, renamed, moved or deleted among the folders of the server.
fn folders_untouched(server: &Server, before: &[String]) {
    let state = server.standin.state();
    let names: Vec<String> = state.folders.iter().map(|f| f.name.clone()).collect();
    assert_eq!(names, before);
}

fn names(server: &Server) -> Vec<String> {
    server.standin.state().folders.iter().map(|f| f.name.clone()).collect()
}

/// The server's Archive as a folder its list leaves out (no folder of mail), or lists, without a
/// word of it in what changed.
fn listed(server: &Server, id: &str, listed: bool) {
    let mut state = server.standin.state();
    let folder = state.folders.iter_mut().find(|f| f.id == id).unwrap();
    folder.class = if listed { "IPF.Note" } else { "IPF.Contact" }.into();
}

#[test]
fn an_archive_the_folder_list_passed_over_is_found_when_the_server_says_it_is_there() {
    let server = serve();
    let there_id = {
        let mut state = server.standin.state();
        state.deliver("inbox", "Kickoff", false);
        state.deliver("inbox", "Budget", true);
        let id = state.add_folder("Archive");
        state.deliver(&id, "Minutes", true);
        id
    };
    listed(&server, &there_id, false);
    let (mut app, account) = window(&server);
    listed(&server, &there_id, true);
    let before = names(&server);
    archive(&mut app, "Kickoff");
    archive(&mut app, "Budget");
    // The first run is refused the folder, and reads the folder list from its start for it.
    send_receive(&mut app, json!({"account": account}));
    let tied = app.session.mailbox.folder_by_server(account, &there_id);
    assert_eq!(tied, app.session.mailbox.folder_of_kind(account, FolderKind::Archive), "found in the same run");
    // The next ones take the mail up, and have nothing more to say.
    for _ in 0..3 {
        send_receive(&mut app, json!({"account": account}));
        assert!(!app.session.sync_status.contains("problem") && !app.session.sync_status.contains(REFUSED), "{}", app.session.sync_status);
        assert_eq!(there(&server, &there_id), ["Budget", "Kickoff", "Minutes"]);
        assert_eq!(here(&app, account).1, ["Budget", "Kickoff", "Minutes"]);
    }
    folders_untouched(&server, &before);
    assert_eq!(mailcraft_engine::cmd::account::unpushed(&app.session, account), 0);
}

#[test]
fn a_folder_here_that_was_renamed_archive_on_the_server_becomes_the_archive() {
    let server = serve();
    let there_id = {
        let mut state = server.standin.state();
        state.deliver("inbox", "Kickoff", false);
        state.deliver("inbox", "Budget", true);
        let id = state.add_folder("Old mail");
        state.deliver(&id, "Minutes", true);
        id
    };
    let (mut app, account) = window(&server);
    archive(&mut app, "Kickoff");
    archive(&mut app, "Budget");
    server.standin.state().rename_folder(&there_id, "Archive");
    let before = names(&server);
    send_receive(&mut app, json!({"account": account}));
    for _ in 0..3 {
        send_receive(&mut app, json!({"account": account}));
        assert!(!app.session.sync_status.contains(REFUSED), "{}", app.session.sync_status);
        assert_eq!(there(&server, &there_id), ["Budget", "Kickoff", "Minutes"]);
        assert_eq!(here(&app, account).1, ["Budget", "Kickoff", "Minutes"]);
    }
    folders_untouched(&server, &before);
}

#[test]
fn an_archive_that_is_never_listed_costs_one_folder_list_a_run_and_keeps_being_told() {
    let server = serve();
    let there_id = {
        let mut state = server.standin.state();
        state.deliver("inbox", "Kickoff", false);
        state.add_folder("Archive")
    };
    listed(&server, &there_id, false);
    let (mut app, account) = window(&server);
    let before = names(&server);
    archive(&mut app, "Kickoff");
    for _ in 0..3 {
        server.standin.state().requests.clear();
        send_receive(&mut app, json!({"account": account}));
        let lists = server.standin.state().requests.iter().filter(|r| r.operation == "SyncFolderHierarchy").count();
        assert_eq!(lists, 1, "the folder list is asked for once, as in any run");
        assert_eq!(here(&app, account).1, ["Kickoff"], "what waits stays here");
        let said = &app.session.sync_progress;
        assert!(format!("{said:?}").contains("Couldn't make the folder"), "the owner is still told");
    }
    assert!(there(&server, &there_id).is_empty());
    folders_untouched(&server, &before);
}
