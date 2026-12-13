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

/// What the owner is asked about a calendar server's events, with changes sent there and without:
/// the answer to a meeting and to its invitation in the mail are, the first only where it can go;
/// a series is never deleted before it is said that the whole of it is meant; and nothing is asked
/// about what is refused.
#[test]
fn an_answer_keeps_its_question_and_what_is_refused_has_none() {
    for writes in [true, false] {
        let (mut a, event, _folder) = app(if writes { "asks-on" } else { "asks-off" }, true, "");
        let (calendar, account) = a.session.mailbox.event(event).map(|e| (e.calendar, e.origin.account)).unwrap();
        // A series of the owner's own there, with its document.
        let doc = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:r\r\nDTSTART:20261201T180000Z\r\nDTEND:20261201T190000Z\r\nSUMMARY:Gym\r\nRRULE:FREQ=WEEKLY;COUNT=4\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let have = a.session.mailbox.account(account).unwrap();
        let change = DavChange { href: format!("{WORK}r.ics"), etag: "\"1\"".into(), raw: Some(doc.into()), gone: false };
        let download = DavDownload {
            account,
            email: have.email.clone(),
            server: have.dav.as_ref().unwrap().identity(&have.email),
            generation: a.session.dav_generation.get(&account).copied().unwrap_or(0),
            collections: vec![DavRead { href: WORK.into(), state: DavReadState::Read, complete: true, changes: vec![change], ..Default::default() }],
            ..Default::default()
        };
        a.execute("sync.applyDav", json!({"result": download})).unwrap();
        let gym = a.session.mailbox.events.values().find(|e| e.title == "Gym").unwrap().id;
        let inbox = a.session.mailbox.folder_of_kind(account, mailcraft_model::FolderKind::Inbox).unwrap();
        let invite = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:m\r\nDTSTART:20261201T100000Z\r\nDTEND:20261201T110000Z\r\nSUMMARY:Board\r\n\
ORGANIZER;CN=Bo:mailto:bo@example.org\r\nATTENDEE:mailto:ada@example.org\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
        let mail = mailcraft_model::Message {
            folder: inbox,
            message_id: "i@example.org".into(),
            from: mailcraft_model::Address::new("Bo", "bo@example.org"),
            attachments: vec![mailcraft_model::Attachment::new("invite.ics", "text/calendar", invite.as_bytes().to_vec())],
            ..Default::default()
        };
        let mail = a.session.mailbox.add_message(mail).unwrap();
        if !writes {
            a.session.switch_dav(None);
        }
        let mut asks = |id: &str, params: Value| {
            a.session.sel.event = Some(gym);
            a.session.sel.event_day = mailcraft_time::Date::new(2026, 12, 8);
            let said = a.run(id, params);
            let question = asked(&mut a).map(|(_, _, question)| question);
            // (What is always refused is never among the ways on.)
            if writes && let Some(q) = question.as_ref().filter(|_| id != "calendar.respond") {
                let mut offered = vec![&q.with];
                offered.extend(q.more.iter().map(|(_, with)| with));
                let only = if id == "calendar.delete" { json!({"scope": "series"}) } else { json!({"send": false}) };
                assert_eq!(offered, vec![&only], "{id}");
            }
            (question.map(|q| q.title), said.is_err())
        };
        let refused = (None, true);
        let only_on = |title: &str| if writes { (Some(title.to_string()), false) } else { refused.clone() };
        let start = "2026-12-03T10:00";
        assert_eq!(asks("calendar.respond", json!({"id": event, "response": "accept"})), only_on("Send a Response?"));
        assert_eq!(asks("calendar.respond", json!({"message": mail, "response": "accept"})), (Some("Send a Response?".into()), false), "{writes}");
        assert_eq!(asks("calendar.delete", json!({"id": gym})), only_on("Delete Recurring Item"));
        assert_eq!(
            asks("calendar.new", json!({"title": "New", "start": start, "attendees": "bo@example.org", "calendar": calendar})),
            only_on("New Meeting")
        );
        for (id, params) in [
            ("calendar.delete", json!({"id": event})),
            ("calendar.move", json!({"id": event, "start": start})),
            ("calendar.move", json!({"id": gym, "start": start})),
            ("calendar.edit", json!({"id": event, "title": "Other"})),
            ("calendar.paste", json!({"items": [{"id": event}], "start": start, "cut": true})),
            ("calendar.paste", json!({"items": [{"id": event}], "start": start, "calendar": calendar})),
        ] {
            assert_eq!(asks(id, params), refused, "{id}, {writes}");
        }
        assert!(a.session.mailbox.event_changes.is_empty(), "nothing before a yes");
        // Forwarding goes by mail, and another time is never offered.
        a.session.view.module = mailcraft_engine::Module::Calendar;
        a.execute("calendar.select", json!({"id": event})).unwrap();
        let home = crate::ribbon::describe_tab(&a, "Home");
        assert!(!home.groups.iter().flat_map(|g| &g.items).any(|item| item.command.as_ref().is_some_and(|(id, _)| *id == "calendar.propose")));
    }
}

/// While another account's calendars still arrive, run after run, an answer waits for its own
/// account's turn and no longer: the runs in between don't put that turn off.
#[test]
fn an_answer_keeps_its_turn_while_another_account_arrives() {
    let (mut a, event, _folder) = app("turn", true, "");
    let first = a.session.mailbox.event(event).unwrap().origin.account;
    let second =
        a.execute("account.add", json!({"email": "bo@example.org", "incoming": {"host": "imap.example.org"}})).unwrap()["id"].as_u64().unwrap();
    a.execute("account.davSet", json!({"id": second, "calendarHomes": ["https://dav.example.org/cal/bo/"]})).unwrap();
    let asked: std::sync::Arc<std::sync::Mutex<Vec<(Id, usize)>>> = Default::default();
    let seen = asked.clone();
    a.services.dav = Some(Box::new(move |job: crate::DavJob| {
        seen.lock().unwrap().push((job.ask.account, job.ask.answers.len()));
        let mut download = DavDownload {
            account: job.ask.account,
            email: job.ask.email.clone(),
            server: job.ask.server.clone(),
            generation: job.ask.generation,
            ..Default::default()
        };
        if job.ask.account == second {
            let change = DavChange { href: "https://dav.example.org/cal/bo/work/a.ics".into(), gone: true, ..Default::default() };
            let href = "https://dav.example.org/cal/bo/work/".to_string();
            download.problem = mailcraft_model::DavProblem::Limits;
            download.collections = vec![DavRead { href, state: DavReadState::Read, changes: vec![change], ..Default::default() }];
        }
        let (send, receive) = std::sync::mpsc::channel();
        send.send(crate::DavDone { download }).unwrap();
        receive
    }));
    let run = |a: &mut MailApp, next: f64| {
        a.dav.next = next;
        a.dav_tick();
        a.dav_tick();
        asked.lock().unwrap().pop().unwrap()
    };
    assert_eq!([run(&mut a, 0.0).0, run(&mut a, 0.0).0], [first, second]);
    a.execute("calendar.respond", json!({"id": event, "response": "accept", "send": true})).unwrap();
    let turn = a.dav.turn;
    assert!(turn <= crate::now_ms() + 60_000.0);
    for _ in 0..20 {
        assert_eq!(run(&mut a, crate::now_ms() - 1.0), (second, 0));
        assert_eq!(a.dav.turn, turn, "not put off");
        assert!(a.dav.next <= turn);
    }
    // The minute is over.
    a.dav.turn = crate::now_ms() - 1.0;
    assert_eq!(run(&mut a, crate::now_ms() - 1.0), (first, 1));
    a.dav.turn = crate::now_ms() - 1.0;
    assert_eq!(run(&mut a, crate::now_ms() - 1.0), (second, 0));
    a.dav.turn = crate::now_ms() - 1.0;
    assert_eq!(run(&mut a, crate::now_ms() - 1.0), (first, 0), "once");
}
