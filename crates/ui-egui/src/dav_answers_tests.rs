// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The question before an answer to a meeting on a calendar server (#209), which tells the
//! organizer by itself: one way of going ahead, and no to it sends nothing.

use mailcraft_engine::Session;
use mailcraft_model::{DavCalendar, DavChange, DavDownload, DavListing, DavRead, DavReadState, Id, Response};
use serde_json::{Value, json};

use crate::dialogs::{Dialog, Question};
use crate::{MailApp, Services};

const NOW: i64 = 1_791_993_600;
const WORK: &str = "https://dav.example.org/cal/ada/work/";

struct Folder(std::path::PathBuf);

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn app(name: &str, schedules: bool, more: &str) -> (MailApp, Id, Folder) {
    let dir = std::env::temp_dir().join(format!("mc-ui-dav-answers-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut a = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), Services::default());
    a.autosave = false;
    a.session.switch_dav(Some("1"));
    a.session.path = Some(dir.join("mailbox.mailcraft"));
    let id = a.execute("account.add", json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}})).unwrap()["id"].as_u64().unwrap();
    a.execute("account.davSet", json!({"id": id, "calendarHomes": ["https://dav.example.org/cal/ada/"]})).unwrap();
    let doc = format!(
        "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:m\r\nDTSTART:20261201T100000Z\r\nDTEND:20261201T110000Z\r\nSUMMARY:Board\r\n{more}ORGANIZER;CN=Bo:mailto:bo@example.org\r\n\
ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:ada@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n"
    );
    let account = a.session.mailbox.account(id).unwrap();
    let work = DavCalendar { href: WORK.into(), name: "Work".into(), schedules: Some(schedules), ..Default::default() };
    let change = DavChange { href: format!("{WORK}m.ics"), etag: "\"1\"".into(), raw: Some(doc), gone: false };
    let download = DavDownload {
        account: id,
        email: account.email.clone(),
        server: account.dav.as_ref().unwrap().identity(&account.email),
        generation: a.session.dav_generation.get(&id).copied().unwrap_or(0),
        listing: Some(DavListing { calendars: vec![work], complete: true, capped: false }),
        collections: vec![DavRead { href: WORK.into(), state: DavReadState::Read, complete: true, changes: vec![change], ..Default::default() }],
        ..Default::default()
    };
    a.execute("sync.applyDav", json!({"result": download})).unwrap();
    let event = a.session.mailbox.events.values().find(|e| e.title == "Board").unwrap().id;
    (a, event, Folder(dir))
}

fn asked(a: &mut MailApp) -> Option<(String, Value, Question)> {
    match a.dialog.take() {
        Some(Dialog::Confirm { command, params, ask }) => Some((command, params, *ask)),
        _ => None,
    }
}

#[test]
fn the_owner_is_told_the_server_tells_the_organizer_and_only_a_yes_sends() {
    let (mut a, event, _folder) = app("yes", true, "");
    assert_eq!(a.run("calendar.respond", json!({"id": event, "response": "accept"})).unwrap()["pending"], "confirm");
    let (command, params, question) = asked(&mut a).unwrap();
    assert!(question.text.contains("the server tells the organizer") && question.text.contains("Bo"), "{}", question.text);
    assert!(question.more.is_empty() && question.note.is_none(), "no answer without telling, and no note");
    assert_eq!((question.action.as_str(), question.with.clone()), ("Send the Response Now", json!({"send": true})));
    assert!(a.session.mailbox.event_changes.is_empty(), "nothing goes before the yes");
    let params = crate::dialogs::answered(&params, &question.with, None);
    crate::dialogs::go_ahead(&mut a, &command, params);
    let change = &a.session.mailbox.event_changes[0];
    assert_eq!((change.response, change.send), (Response::Accepted, true));
}

#[test]
fn a_series_is_asked_about_as_a_whole_and_what_cant_be_answered_is_refused_without_a_question() {
    let (mut a, event, _folder) = app("series", true, "RRULE:FREQ=WEEKLY;COUNT=4\r\n");
    a.execute("calendar.select", json!({"id": event, "day": "2026-12-08"})).unwrap();
    a.run("calendar.respond", json!({"id": event, "response": "decline"})).unwrap();
    let (_, _, question) = asked(&mut a).unwrap();
    assert!(question.text.contains("entire series") && question.more.is_empty(), "{}", question.text);
    // With a day changed on its own, the question doesn't speak for it.
    let mut day = a.session.mailbox.event(event).unwrap().clone();
    (day.id, day.recurrence) = (0, None);
    day.origin.id.push_str("#20261215T100000Z");
    a.session.mailbox.add_event(day).unwrap();
    a.run("calendar.respond", json!({"id": event, "response": "decline"})).unwrap();
    let (_, _, question) = asked(&mut a).unwrap();
    assert!(question.text.contains("answered separately") && !question.text.contains("entire series"), "{}", question.text);
    let day = json!({"id": event, "response": "decline", "scope": "occurrence", "occurrence": "2026-12-08"});
    assert!(a.run("calendar.respond", day).is_err() && asked(&mut a).is_none());

    let (mut a, event, _folder) = app("refused", false, "");
    assert!(a.run("calendar.respond", json!({"id": event, "response": "accept"})).is_err());
    assert!(asked(&mut a).is_none() && a.session.mailbox.event_changes.is_empty());
}

#[test]
fn an_answer_given_up_is_kept_until_the_owner_has_seen_it() {
    let (mut a, event, _folder) = app("kept", true, "");
    let account = a.session.mailbox.event(event).unwrap().origin.account;
    a.execute("calendar.respond", json!({"id": event, "response": "accept", "send": true})).unwrap();
    // The server's settings are put away while the answer waits: the window says which it was.
    let done = a.execute("account.davOff", json!({"id": account})).unwrap();
    a.answers_given_up(account, &done, true);
    assert!(a.said_text().contains("may not have your answer to \"Board\""), "{}", a.said_text());
    a.answers_given_up(account, &json!({"unanswered": ["One\r\nline", "Two"]}), false);
    // Another word in the status bar, and a Send/Receive of the mail that went well, don't wipe it.
    a.status("Something else");
    let kept = |a: &MailApp| a.unanswered_lines(account).count();
    a.note_sync_problems(account, &[], true);
    assert_eq!((kept(&a), a.has_sync_problems()), (3, true));
    assert!(["\"Board\"", "\"One line\"", "\"Two\""].iter().all(|title| a.said_text().contains(title)), "{}", a.said_text());
    // Shown in Send/Receive Progress: it stays while that is open, and goes once it was closed.
    a.run("ui.dialog", json!({"name": "syncProblems"})).unwrap();
    let mut h = egui_kittest::Harness::builder()
        .with_accessibility_check(false)
        .allow_missing_glyphs()
        .with_size(egui::vec2(1280.0, 800.0))
        .build_ui_state(|ui, app: &mut MailApp| crate::sync_panel::show(app, ui.ctx()), a);
    h.run_steps(2);
    let a = h.state_mut();
    a.note_sync_problems(account, &[], true);
    assert_eq!(kept(a), 3);
    a.sync_panel = None;
    a.note_sync_problems(account + 1, &[], true);
    assert_eq!(kept(a), 3, "another account's run");
    a.note_sync_problems(account, &[], true);
    assert_eq!((kept(a), a.has_sync_problems()), (0, false));
}
