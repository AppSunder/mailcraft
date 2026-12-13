// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Encrypted messages in the window (#30 part 6): what starts opening one, what an agent can
//! and can't do about one on screen, and what an opened one may fetch. A stand-in host plays the
//! key holders; the messages are invented and their cryptography is the crates' own tests.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use mailcraft_engine::Session;
use mailcraft_engine::decrypt::{DecryptJob, Failure, Plain};
use mailcraft_model::{Id, Mailbox};
use serde_json::json;
use zeroize::Zeroizing;

use super::remote::{Access, access};
use crate::control::{ControlRequest, Outcome};
use crate::decrypting::{DWELL_MS, DecryptHost};
use crate::{MailApp, Services};

/// 2026-11-09.
const NOW: i64 = 1_794_182_400;
const SECRET: &str = "the vault code is 4417";

/// A host that opens nothing by itself: it counts the jobs it is given and keeps their senders,
/// so that a test answers them when it likes.
#[derive(Default)]
struct Stand {
    opened: AtomicUsize,
    answers: Mutex<Vec<(Id, Sender<Result<Plain, Failure>>)>>,
}

impl DecryptHost for Stand {
    fn open(&self, job: DecryptJob) -> Receiver<Result<Plain, Failure>> {
        self.opened.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = channel();
        self.answers.lock().unwrap().push((job.id, tx));
        rx
    }
}

fn smime(subject: &str) -> Vec<u8> {
    format!(
        "From: alice@smime.example\r\nTo: bob@smime.example\r\nSubject: {subject}\r\nMIME-Version: 1.0\r\nContent-Type: application/pkcs7-mime; smime-type=enveloped-data; name=smime.p7m\r\nContent-Transfer-Encoding: base64\r\nContent-Disposition: attachment; filename=smime.p7m\r\n\r\nMA8GCSqGSIb3DQEHA6ACMAA=\r\n"
    )
    .into_bytes()
}

fn plain(authenticated: bool) -> Plain {
    let html = format!(
        "Content-Type: text/html; charset=utf-8\r\n\r\n<p>{SECRET}</p><img src=\"https://tracker.example/p.png\" width=\"40\" height=\"40\">\r\n"
    );
    Plain { data: Zeroizing::new(html.into_bytes()), inline: false, signatures: Vec::new(), authenticated }
}

fn app_with(count: usize) -> (MailApp, Vec<Id>, Arc<Stand>) {
    let mut mb = Mailbox::with_local_account("Bob", "bob@smime.example");
    let inbox = mb.inbox().unwrap();
    let mut ids = Vec::new();
    for i in 0..count {
        let mut m = mailcraft_mime_model::parse_fetched(&smime(&format!("Vault {i}")));
        m.folder = inbox;
        ids.push(mb.add_message(m).unwrap());
    }
    let mut s = Session::at(mb, NOW, 0);
    s.run("folder.select", &json!({"id": inbox})).unwrap();
    let host = Arc::new(Stand::default());
    // (Pictures can be downloaded in this build: the answer is never asked for.)
    let services = Services { decrypting: Some(host.clone()), pictures: Some(Box::new(|_, _| channel().1)), ..Services::default() };
    let mut app = MailApp::new(s, services);
    app.autosave = false;
    app.session.driver.set_auto_sync(false);
    (app, ids, host)
}

fn answer_all(app: &mut MailApp, host: &Stand, authenticated: bool) {
    let waiting: Vec<_> = host.answers.lock().unwrap().drain(..).collect();
    for (_, tx) in waiting {
        tx.send(Ok(plain(authenticated))).unwrap();
    }
    app.tick_decrypting(&egui::Context::default());
}

/// The request `method` as an agent allowed nothing in advance sends it.
fn agent(app: &mut MailApp, method: &str, params: serde_json::Value) -> serde_json::Value {
    let (req, _rx) = ControlRequest::new(method, params);
    match crate::control::handle(app, &egui::Context::default(), &req.from_agent(Vec::new())) {
        Outcome::Done(v) => v,
        _ => json!({"ok": false, "error": "asked"}),
    }
}

/// The owner selects message `id` with their own input (a click on its row, which the window
/// runs as `mail.select`), and the window takes a frame.
fn owner_selects(app: &mut MailApp, id: Id) {
    app.run("mail.select", json!({"id": id})).unwrap();
    frame(app);
}

/// A frame: input is taken in (none injected), and the window looks at what was chosen.
fn frame(app: &mut MailApp) {
    app.raw_input_hook(&mut egui::RawInput::default());
    app.track_choice();
}

/// Frames in which nothing happens.
fn idle(app: &mut MailApp, frames: usize) {
    for _ in 0..frames {
        frame(app);
    }
}

fn stays_closed(app: &mut MailApp, host: &Stand, id: Id) {
    let ctx = egui::Context::default();
    for step in 0..20 {
        assert!(app.opened_view_at(&ctx, id, 1_000.0 + f64::from(step) * 100.0).is_none());
    }
    assert_eq!(host.opened.load(Ordering::SeqCst), 0, "a key holder was asked for a message the owner did not choose");
}

#[test]
fn a_message_an_agent_selected_is_not_opened_until_the_owner_says_so_and_then_it_is_not_in_a_screenshot() {
    let (mut app, ids, host) = app_with(1);
    let ctx = egui::Context::default();
    let id = ids[0];
    // `mail.select` needs nothing from the owner. The window draws the message and, for any other
    // reason, would open it: no key holder is asked.
    let answer = agent(&mut app, "engine.execute", json!({"command": "mail.select", "params": {"id": id}}));
    assert_eq!(answer["ok"], true, "{answer}");
    idle(&mut app, 8);
    stays_closed(&mut app, &host, id);
    assert!(app.decryption_needs_owner(id));
    // The owner's Open: it begins once it has stayed.
    app.owner_opens(id);
    assert!(app.opened_view_at(&ctx, id, 5_000.0).is_none());
    assert!(app.opened_view_at(&ctx, id, 5_000.0 + DWELL_MS + 1.0).is_none());
    assert_eq!(host.opened.load(Ordering::SeqCst), 1);
    answer_all(&mut app, &host, true);
    assert!(app.opened_view_at(&ctx, id, 6_000.0).is_some_and(|m| m.body.text.contains(SECRET)));
    // It is on screen (selected): no screenshot for an agent, and nothing says why but the words.
    assert!(app.decrypted_on_screen());
    let shot = agent(&mut app, "ui.screenshot", json!({}));
    assert_eq!(shot["ok"], false, "{shot}");
    assert!(shot["error"].as_str().unwrap().contains("Encrypted message"), "{shot}");
    // Once it is let go of it is off screen: the screenshot is for the agent again.
    app.session.forget_decryption(id);
    assert!(!app.decrypted_on_screen());
}

#[test]
fn a_window_an_agent_opens_through_engine_execute_never_opens_the_message() {
    let (mut app, ids, host) = app_with(1);
    let id = ids[0];
    // The way the MCP bridge sends every command: nested, with params of its own.
    let answer = agent(&mut app, "engine.execute", json!({"command": "ui.openWindow", "params": {"message": id}}));
    assert_eq!(answer["ok"], true, "{answer}");
    assert!(app.windows.of_message(id).is_some(), "the window did not open: this test shows nothing");
    idle(&mut app, 8);
    stays_closed(&mut app, &host, id);
    assert!(app.decryption_needs_owner(id));
    // The same through `ui.openWindow` itself.
    let (mut app, ids, host) = app_with(1);
    let answer = agent(&mut app, "ui.openWindow", json!({"message": ids[0]}));
    assert_eq!(answer["ok"], true, "{answer}");
    idle(&mut app, 8);
    stays_closed(&mut app, &host, ids[0]);
}

#[test]
fn a_click_or_key_the_control_channel_injected_is_not_the_owners_choice() {
    let (mut app, ids, host) = app_with(2);
    // A click on a row, as `ui.click` injects it: events queued, and the frame takes them in; the
    // row's handler runs `mail.select` in that frame.
    app.synthetic.push(egui::Event::PointerMoved(egui::pos2(10.0, 10.0)));
    app.raw_input_hook(&mut egui::RawInput::default());
    app.run("mail.select", json!({"id": ids[1]})).unwrap();
    // The arrow key, as `ui.key` injects it, a frame later (the list is newest first).
    app.synthetic.push(egui::Event::PointerMoved(egui::pos2(10.0, 10.0)));
    app.raw_input_hook(&mut egui::RawInput::default());
    app.run("mail.next", json!({})).unwrap();
    idle(&mut app, 8);
    stays_closed(&mut app, &host, ids[0]);
    assert!(app.decryption_needs_owner(ids[0]) && app.decryption_needs_owner(ids[1]));
    // The owner's own click, after the channel has been quiet, is theirs: also on the row that
    // is the one in focus already (the one the injected input left selected).
    idle(&mut app, 8);
    assert_eq!(app.session.sel.focus(), Some(ids[0]));
    owner_selects(&mut app, ids[0]);
    assert!(!app.decryption_needs_owner(ids[0]));
    // And the owner's own arrow key.
    app.run("mail.previous", json!({})).unwrap();
    assert_eq!(app.session.sel.focus(), Some(ids[1]));
    assert!(!app.decryption_needs_owner(ids[1]));
    let ctx = egui::Context::default();
    app.opened_view_at(&ctx, ids[0], 9_000.0);
    app.opened_view_at(&ctx, ids[0], 9_000.0 + DWELL_MS + 1.0);
    assert_eq!(host.opened.load(Ordering::SeqCst), 1);
}

#[test]
fn a_selection_nobody_chose_is_not_the_owners_choice_whatever_moved_it() {
    // Undo puts back the selection an agent made.
    let (mut app, ids, host) = app_with(2);
    let (e, p) = (ids[0], ids[1]);
    agent(&mut app, "engine.execute", json!({"command": "mail.select", "params": {"id": e}}));
    agent(&mut app, "engine.execute", json!({"command": "mail.flag", "params": {"id": e}}));
    agent(&mut app, "engine.execute", json!({"command": "mail.select", "params": {"id": p}}));
    idle(&mut app, 8);
    app.run("edit.undo", json!({})).unwrap();
    frame(&mut app);
    assert_eq!(app.session.sel.focus(), Some(e), "the undo did not put the selection back: this shows nothing");
    idle(&mut app, 8);
    stays_closed(&mut app, &host, e);
    // A selection of two that shrinks leaves the other in focus.
    let (mut app, ids, host) = app_with(2);
    agent(&mut app, "engine.execute", json!({"command": "mail.select", "params": {"ids": [ids[0], ids[1]]}}));
    app.session.run("mail.delete", &json!({"ids": [ids[1]]})).unwrap();
    idle(&mut app, 8);
    stays_closed(&mut app, &host, ids[0]);
    assert!(app.decryption_needs_owner(ids[0]));
    // A message in focus when the window starts.
    let (mut app, ids, host) = app_with(1);
    app.session.run("mail.select", &json!({"id": ids[0]})).unwrap();
    idle(&mut app, 8);
    stays_closed(&mut app, &host, ids[0]);
    assert!(app.decryption_needs_owner(ids[0]));
}

#[test]
fn a_message_the_agent_picked_first_is_opened_by_the_owners_own_click() {
    let (mut app, ids, host) = app_with(1);
    let ctx = egui::Context::default();
    agent(&mut app, "engine.execute", json!({"command": "mail.select", "params": {"id": ids[0]}}));
    idle(&mut app, 8);
    // The owner clicks Open (the button's click: not driven).
    app.owner_opens(ids[0]);
    app.opened_view_at(&ctx, ids[0], 2_000.0);
    app.opened_view_at(&ctx, ids[0], 2_000.0 + DWELL_MS + 1.0);
    assert_eq!(host.opened.load(Ordering::SeqCst), 1);
}

#[test]
fn a_screenshot_asked_for_before_a_message_opened_is_refused_when_it_would_be_taken() {
    let (mut app, ids, host) = app_with(1);
    let ctx = egui::Context::default();
    let id = ids[0];
    // The agent asks for a screenshot while nothing is open: it is queued, to be taken in a few frames.
    let (tx, rx_requests) = channel();
    app.control_rx = Some(rx_requests);
    let (req, reply) = ControlRequest::new("ui.screenshot", json!({}));
    tx.send(req.from_agent(Vec::new())).unwrap();
    app.drain_control(&ctx);
    assert_eq!(app.pending_shots.len(), 1, "the screenshot was not queued");
    // Before it is taken the owner selects the message and it opens, in the pane.
    idle(&mut app, 8);
    owner_selects(&mut app, id);
    app.opened_view_at(&ctx, id, 1_000.0);
    app.opened_view_at(&ctx, id, 1_000.0 + DWELL_MS + 1.0);
    answer_all(&mut app, &host, true);
    assert!(app.opened_view_at(&ctx, id, 2_000.0).is_some());
    // The frames go by: the picture is not taken, and the agent is told why.
    for q in &mut app.queued_shots {
        q.1 = 0.0;
    }
    for _ in 0..4 {
        app.issue_screenshots(&ctx);
    }
    let answer = reply.try_recv().expect("the agent was not answered");
    assert_eq!(answer["ok"], false, "{answer}");
    assert!(answer["error"].as_str().unwrap().contains("Encrypted message"), "{answer}");
    assert!(app.pending_shots.is_empty());
    // A frame that was taken before the refusal is not handed over either.
    let (tx, reply) = channel();
    app.pending_shots.push((99, None, true, tx, f64::MAX, Some(0)));
    app.shot_images.lock().unwrap().push((99, Arc::new(egui::ColorImage::example())));
    app.collect_screenshots();
    assert_eq!(reply.try_recv().expect("no answer")["ok"], false);
}

#[test]
fn nothing_is_opened_for_a_message_that_only_went_by_and_only_one_at_a_time() {
    let (mut app, ids, host) = app_with(20);
    let ctx = egui::Context::default();
    for id in &ids {
        app.owner_picks(*id);
    }
    // Arrowing down the folder: each is on screen for a moment.
    for (i, id) in ids.iter().enumerate() {
        assert!(app.opened_view_at(&ctx, *id, 1_000.0 + 20.0 * i as f64).is_none());
    }
    assert_eq!(host.opened.load(Ordering::SeqCst), 0);
    // All of them stayed (twenty windows, say): one is begun, the rest wait for it.
    for id in &ids {
        app.opened_view_at(&ctx, *id, 10_000.0);
    }
    for id in &ids {
        app.opened_view_at(&ctx, *id, 10_000.0 + DWELL_MS + 10.0);
    }
    assert_eq!(host.opened.load(Ordering::SeqCst), 1, "more than one decryption at a time");
    // The one that was begun is done: the next is.
    answer_all(&mut app, &host, true);
    for id in &ids {
        app.opened_view_at(&ctx, *id, 10_500.0);
    }
    assert_eq!(host.opened.load(Ordering::SeqCst), 2);
}

#[test]
fn what_an_opened_message_may_fetch_is_nothing_unless_it_can_tell_it_was_not_changed_and_the_owner_asks() {
    let (mut app, ids, host) = app_with(2);
    let ctx = egui::Context::default();
    // Every switch the owner has: all mail.
    app.ui.download_pictures = true;
    for (id, authenticated) in [(ids[0], false), (ids[1], true)] {
        owner_selects(&mut app, id);
        app.opened_view_at(&ctx, id, 1_000.0);
        app.opened_view_at(&ctx, id, 1_000.0 + DWELL_MS + 1.0);
        answer_all(&mut app, &host, authenticated);
    }
    let view = |app: &MailApp, id| app.session.decrypted_message(id).unwrap();
    // AES-CBC or 3DES: never, not even by the per-message Download pictures.
    let cbc = view(&app, ids[0]);
    assert_eq!(access(&app, &cbc), Access::Blocked);
    assert!(app.run("ui.downloadPictures", json!({"message": ids[0]})).is_err());
    assert_eq!(access(&app, &cbc), Access::Blocked);
    // AES-GCM or OpenPGP: not because of the switch for all mail, only the owner's click for it.
    let gcm = view(&app, ids[1]);
    assert_eq!(access(&app, &gcm), Access::Blocked);
    assert!(app.run("ui.downloadPictures", json!({"message": ids[1]})).is_ok());
    assert_eq!(access(&app, &gcm), Access::Allowed);
    // (The message the window keeps its stored copy of is judged by its number: the same.)
    let stored = app.session.mailbox.messages.get(&ids[0]).unwrap().clone();
    assert_eq!(access(&app, &stored), Access::Blocked);
}

#[test]
fn the_layout_kept_of_a_message_goes_when_the_message_does() {
    let (mut app, ids, host) = app_with(1);
    let ctx = egui::Context::default();
    app.owner_picks(ids[0]);
    app.opened_view_at(&ctx, ids[0], 1_000.0);
    app.opened_view_at(&ctx, ids[0], 1_000.0 + DWELL_MS + 1.0);
    answer_all(&mut app, &host, true);
    let view = app.session.decrypted_message(ids[0]).unwrap();
    // The window laid it out.
    let place = super::Place::Pane;
    let doc = super::view::doc_shown(&ctx, &view, place, false, mailcraft_html::Env::for_pane(600.0, false));
    assert!(!doc.blocks.is_empty());
    app.forget_unopened_layouts(&ctx);
    // The engine lets it go (Try Again, a mailbox opened): the layout is dropped with it.
    app.session.forget_decryption(ids[0]);
    app.forget_unopened_layouts(&ctx);
    let store = super::view::entries_for_tests(&ctx);
    assert_eq!(store, 0, "the text of a message that was let go of is still in the layout cache");
}

#[test]
fn an_agents_screenshots_cannot_outnumber_what_the_window_waits_for() {
    let (mut app, ids, host) = app_with(1);
    let ctx = egui::Context::default();
    let id = ids[0];
    let (tx, rx_requests) = channel();
    app.control_rx = Some(rx_requests);
    // Seventy agents ask while nothing is open (a connection each).
    let replies: Vec<_> = (0..70)
        .map(|_| {
            let (req, reply) = ControlRequest::new("ui.screenshot", json!({}));
            tx.send(req.from_agent(Vec::new())).unwrap();
            reply
        })
        .collect();
    app.drain_control(&ctx);
    let refused_at_once = replies.iter().filter(|r| r.try_recv().is_ok_and(|v| v["ok"] == false)).count();
    assert_eq!(refused_at_once, 70 - app.pending_shots.len(), "the queue has no end");
    assert!(app.pending_shots.len() <= 16);
    // A message opens before any is taken: none of those waiting, the first included, is handed over.
    idle(&mut app, 8);
    owner_selects(&mut app, id);
    app.opened_view_at(&ctx, id, 1_000.0);
    app.opened_view_at(&ctx, id, 1_000.0 + DWELL_MS + 1.0);
    answer_all(&mut app, &host, true);
    assert!(app.opened_view_at(&ctx, id, 2_000.0).is_some());
    for q in &mut app.queued_shots {
        q.1 = 0.0;
    }
    for _ in 0..4 {
        app.issue_screenshots(&ctx);
    }
    assert!(app.pending_shots.is_empty(), "a screenshot was left to be taken");
    let handed_over = replies.iter().filter(|r| r.try_recv().is_ok_and(|v| v["ok"] == true)).count();
    assert_eq!(handed_over, 0);
}

#[test]
fn an_injected_click_on_download_pictures_does_nothing_on_an_opened_message_and_the_owners_does() {
    let (mut app, ids, host) = app_with(1);
    let id = ids[0];
    app.run("mail.select", json!({"id": id})).unwrap();
    app.ui.download_pictures = false;
    let mut harness = super::tests::window(app, (1280.0, 1000.0));
    harness.run_steps(4);
    // The owner has stayed on it: it opens (in real time: the dwell is the clock's).
    std::thread::sleep(std::time::Duration::from_millis(400));
    harness.run_steps(3);
    let waiting: Vec<_> = host.answers.lock().unwrap().drain(..).collect();
    assert_eq!(waiting.len(), 1, "the message was not asked for");
    for (_, tx) in waiting {
        tx.send(Ok(plain(true))).unwrap();
    }
    harness.run_steps(6);
    let view = harness.state().session.decrypted_message(id).expect("not opened");
    assert_eq!(access(harness.state(), &view), Access::Blocked);
    let at = harness.state().hit.rect("downloadPictures", id).expect("no way to ask for the pictures").center();
    // The control channel's click, as `ui.click` by kind makes it.
    let (req, _reply) = ControlRequest::new("ui.click", json!({"kind": "downloadPictures", "id": id}));
    let ctx = harness.ctx.clone();
    crate::control::handle(harness.state_mut(), &ctx, &req);
    harness.run_steps(8);
    assert_eq!(access(harness.state(), &view), Access::Blocked, "an injected click let the pictures come");
    // The owner's.
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        harness.step();
    }
    harness.run_steps(3);
    assert_eq!(access(harness.state(), &view), Access::Allowed);
}

#[test]
fn taking_a_message_out_of_a_selection_does_not_choose_the_one_left_in_focus() {
    let (mut app, ids, _host) = app_with(2);
    let (e, p) = (ids[0], ids[1]);
    // The agent selects both, focus on the second.
    agent(&mut app, "engine.execute", json!({"command": "mail.select", "params": {"id": e}}));
    agent(&mut app, "engine.execute", json!({"command": "mail.select", "params": {"id": p, "extend": true}}));
    idle(&mut app, 8);
    // The owner Ctrl+clicks the second to take it out: focus falls back to the first.
    app.run("mail.select", json!({"id": p, "extend": true})).unwrap();
    frame(&mut app);
    assert_eq!(app.session.sel.focus(), Some(e), "this test shows nothing: focus did not fall back");
    assert!(app.decryption_needs_owner(e), "a message the owner never named was taken as chosen");
}

#[test]
fn an_agents_waiting_screenshots_never_crowd_out_the_owners() {
    let (mut app, _ids, _host) = app_with(1);
    let ctx = egui::Context::default();
    let (tx, rx_requests) = channel();
    app.control_rx = Some(rx_requests);
    let mut agents = Vec::new();
    for _ in 0..20 {
        let (req, reply) = ControlRequest::new("ui.screenshot", json!({}));
        tx.send(req.from_agent(Vec::new())).unwrap();
        agents.push(reply);
    }
    let (req, owner) = ControlRequest::new("ui.screenshot", json!({}));
    tx.send(req).unwrap();
    app.drain_control(&ctx);
    assert!(app.pending_shots.iter().filter(|p| p.5.is_some()).count() <= 16);
    assert!(app.pending_shots.iter().any(|p| p.5.is_none()), "the owner's screenshot was not queued");
    assert!(owner.try_recv().is_err(), "the owner's screenshot was refused");
}

#[test]
fn a_key_that_moves_nothing_in_the_list_does_not_choose_what_an_agent_put_in_focus() {
    let (mut app, ids, host) = app_with(3);
    agent(&mut app, "engine.execute", json!({"command": "mail.last", "params": {}}));
    let e = app.session.sel.focus().expect("the agent's move put a message in focus");
    assert!(ids.contains(&e));
    idle(&mut app, 8);
    // The owner presses End, and Down, on the last row: nothing moves.
    for key in ["mail.last", "mail.next"] {
        app.run(key, json!({})).unwrap();
        frame(&mut app);
        assert_eq!(app.session.sel.focus(), Some(e), "{key} moved the focus: this shows nothing");
    }
    idle(&mut app, 8);
    stays_closed(&mut app, &host, e);
    assert!(app.decryption_needs_owner(e));
    // A key that does move is the owner's choice of where it went.
    app.run("mail.first", json!({})).unwrap();
    let first = app.session.sel.focus().unwrap();
    assert_ne!(first, e);
    assert!(!app.decryption_needs_owner(first));
}

#[test]
fn other_bytes_under_a_message_the_owner_chose_are_not_opened_on_that_choice() {
    let (mut app, ids, host) = app_with(1);
    let id = ids[0];
    owner_selects(&mut app, id);
    assert!(!app.decryption_needs_owner(id));
    // The same id gets other bytes of the same length (a re-download).
    {
        let m = Arc::make_mut(app.session.mailbox.messages.get_mut(&id).unwrap());
        let o = m.original.as_mut().unwrap();
        let mut other = o.data.as_ref().clone();
        let at = other.len() / 2;
        other[at] = if other[at] == b'x' { b'y' } else { b'x' };
        o.data = Arc::new(other);
    }
    idle(&mut app, 8);
    stays_closed(&mut app, &host, id);
    assert!(app.decryption_needs_owner(id), "the earlier choice opened new bytes");
}

#[test]
fn a_message_shown_again_after_another_starts_its_stay_again() {
    let (mut app, ids, host) = app_with(2);
    let ctx = egui::Context::default();
    let (a, b) = (ids[0], ids[1]);
    app.owner_picks(a);
    app.owner_picks(b);
    assert!(app.opened_view_at(&ctx, a, 1_000.0).is_none());
    frame(&mut app);
    assert!(app.opened_view_at(&ctx, b, 1_100.0).is_none());
    frame(&mut app);
    // Back on A, 400 ms after it was first shown but only just now again.
    assert!(app.opened_view_at(&ctx, a, 1_400.0).is_none());
    assert_eq!(host.opened.load(Ordering::SeqCst), 0, "A was opened without staying on screen");
    frame(&mut app);
    app.opened_view_at(&ctx, a, 1_400.0 + DWELL_MS + 1.0);
    assert_eq!(host.opened.load(Ordering::SeqCst), 1, "A stayed and was not opened");
}

#[test]
fn what_the_owner_chose_goes_when_another_mailbox_takes_the_place_of_this_one() {
    let (mut app, ids, _host) = app_with(1);
    owner_selects(&mut app, ids[0]);
    assert!(!app.decryption_needs_owner(ids[0]));
    app.clear_jobs_on_replace();
    assert!(app.decryption_needs_owner(ids[0]), "a choice made in the old mailbox outlived it");
    assert!(app.decrypt_dwell.is_empty() && app.decrypting.is_empty());
}

/// The pictures of an opened Encrypted message that the owner downloads are asked of the host
/// to be held in memory only, never kept on disk (#2413), whatever the switch for keeping says.
#[test]
fn the_pictures_of_an_opened_message_are_never_asked_to_be_kept() {
    let (mut app, ids, host) = app_with(1);
    let id = ids[0];
    let asked: Arc<Mutex<Vec<(String, bool)>>> = Arc::default();
    let sink = asked.clone();
    // Each download fails, as one whose server can't be reached does.
    app.services.pictures = Some(Box::new(move |url: String, keep: bool| {
        sink.lock().unwrap().push((url, keep));
        let (tx, rx) = channel();
        tx.send(Err("its server couldn't be reached".to_string())).unwrap();
        rx
    }));
    let forgotten: Arc<Mutex<Vec<String>>> = Arc::default();
    app.services.picture_cache = Some(Box::new(Cache(forgotten.clone())));
    assert!(app.ui.keep_pictures, "keeping pictures is on by default");
    app.run("mail.select", json!({"id": id})).unwrap();
    let mut harness = super::tests::window(app, (1280.0, 1000.0));
    harness.run_steps(4);
    std::thread::sleep(std::time::Duration::from_millis(400));
    harness.run_steps(3);
    let waiting: Vec<_> = host.answers.lock().unwrap().drain(..).collect();
    assert_eq!(waiting.len(), 1, "the message was not asked for");
    for (_, tx) in waiting {
        tx.send(Ok(plain(true))).unwrap();
    }
    harness.run_steps(6);
    let at = harness.state().hit.rect("downloadPictures", id).expect("no way to ask for the pictures").center();
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
        harness.step();
    }
    harness.run_steps(6);
    let wanted = ("https://tracker.example/p.png".to_string(), false);
    assert_eq!(asked.lock().unwrap().clone(), vec![wanted.clone()]);
    // Nor is the host's cache touched for it when it fails, here or on Try again.
    harness.state_mut().run("ui.retryPictures", json!({"message": id})).unwrap();
    harness.run_steps(6);
    assert_eq!(asked.lock().unwrap().clone(), vec![wanted.clone(), wanted], "Try again asked nothing");
    assert!(forgotten.lock().unwrap().is_empty(), "the host's cache was touched for an opened message's picture");
}

/// A stand-in for the host's picture cache: it notes what it is told to forget.
struct Cache(Arc<Mutex<Vec<String>>>);

impl crate::PictureCache for Cache {
    fn usage(&self) -> (usize, u64) {
        (0, 0)
    }

    fn forget(&self, url: &str) {
        self.0.lock().unwrap().push(url.to_string());
    }

    fn clear(&self) -> Result<(), String> {
        Ok(())
    }
}

/// A picture an opened message was waiting for is not downloaded once the message has been let
/// go of before its turn came: its address came from what the message opened to, and the stored
/// message is judged by the switches, which never stood for it (#2413).
#[test]
fn a_picture_waiting_when_its_opened_message_is_let_go_of_is_not_downloaded() {
    let (mut app, ids, host) = app_with(1);
    let id = ids[0];
    let asked: Arc<Mutex<Vec<(String, bool)>>> = Arc::default();
    let sink = asked.clone();
    app.services.pictures = Some(Box::new(move |url: String, keep: bool| {
        sink.lock().unwrap().push((url, keep));
        channel().1
    }));
    app.run("mail.select", json!({"id": id})).unwrap();
    let mut harness = super::tests::window(app, (1280.0, 1000.0));
    harness.run_steps(4);
    std::thread::sleep(std::time::Duration::from_millis(400));
    harness.run_steps(3);
    for (_, tx) in host.answers.lock().unwrap().drain(..) {
        tx.send(Ok(plain(true))).unwrap();
    }
    harness.run_steps(6);
    let at = harness.state().hit.rect("downloadPictures", id).expect("no way to ask for the pictures").center();
    harness.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    harness.step();
    harness.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    // Frame by frame, until the picture waits for its turn.
    for _ in 0..10 {
        harness.step();
        if harness.state().remote_pictures.waiting_len() > 0 {
            break;
        }
    }
    assert_eq!(harness.state().remote_pictures.waiting_len(), 1, "the picture never waited");
    assert!(asked.lock().unwrap().is_empty());
    // Let go of before its turn, with every switch on.
    harness.state_mut().session.forget_decryption(id);
    harness.state_mut().ui.download_pictures = true;
    harness.run_steps(6);
    assert_eq!(asked.lock().unwrap().clone(), Vec::<(String, bool)>::new(), "a picture of the let-go message was downloaded");
}

/// Try Again asks the owner's key holder again (a PIN or passphrase box): only for the owner's
/// own click, never for one the control channel injected (#2423).
#[test]
fn an_injected_click_on_try_again_does_nothing_and_the_owners_opens_it_again() {
    let (mut app, ids, host) = app_with(1);
    let id = ids[0];
    app.run("mail.select", json!({"id": id})).unwrap();
    let mut harness = super::tests::window(app, (1280.0, 1000.0));
    harness.run_steps(4);
    std::thread::sleep(std::time::Duration::from_millis(400));
    harness.run_steps(3);
    let waiting: Vec<_> = host.answers.lock().unwrap().drain(..).collect();
    assert_eq!(waiting.len(), 1, "the message was not asked for");
    for (_, tx) in waiting {
        tx.send(Err(Failure::Cancelled)).unwrap();
    }
    harness.run_steps(6);
    let failed = |harness: &mut egui_kittest::Harness<'static, MailApp>| {
        matches!(harness.state_mut().session.decryption(id), mailcraft_engine::decrypt::Decryption::Failed(_, Failure::Cancelled))
    };
    assert!(failed(&mut harness));
    let at = harness.state().hit.rect("decryptAgain", id).expect("no Try Again").center();
    let click = |harness: &mut egui_kittest::Harness<'static, MailApp>| {
        for pressed in [true, false] {
            harness.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
            harness.step();
        }
        harness.run_steps(3);
    };
    // A click the control channel injected (the window marks such a frame driven).
    harness.state_mut().driven = true;
    click(&mut harness);
    harness.state_mut().driven = false;
    assert!(failed(&mut harness), "an injected click tried again");
    click(&mut harness);
    assert!(!failed(&mut harness), "the owner's click did not try again");
}

/// Save Picture As on an Encrypted message saves the bytes the window shows, never a part of the
/// stored message that has the picture's address: that one is outside what was encrypted (#2423).
#[test]
fn save_picture_on_an_encrypted_message_sends_the_bytes_shown() {
    let raw = "From: alice@smime.example\r\nTo: bob@smime.example\r\nSubject: Vault\r\nMIME-Version: 1.0\r\n\
        Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\n\
        Content-Type: application/pkcs7-mime; smime-type=enveloped-data; name=smime.p7m\r\nContent-Transfer-Encoding: base64\r\n\
        Content-Disposition: attachment; filename=smime.p7m\r\n\r\nMA8GCSqGSIb3DQEHA6ACMAA=\r\n--b\r\n\
        Content-Type: image/png\r\nContent-ID: <x>\r\nContent-Disposition: inline\r\nContent-Transfer-Encoding: base64\r\n\r\nAAAA\r\n--b--\r\n";
    let mut mb = Mailbox::with_local_account("Bob", "bob@smime.example");
    let inbox = mb.inbox().unwrap();
    let mut m = mailcraft_mime_model::parse_fetched(raw.as_bytes());
    m.folder = inbox;
    let id = mb.add_message(m).unwrap();
    let session = Session::at(mb, NOW, 0);
    let shown = super::layout::PictureItem {
        data: Arc::new(vec![1, 2, 3]),
        alt: String::new(),
        link: None,
        paper: super::colors::Paper::window(&crate::theme::Tokens::light()),
        cid: Some("cid:x".into()),
    };
    let params = super::select::Pick::new(id, &shown).params(&session);
    assert_eq!(params, json!({"data": mailcraft_engine::cmd::base64_encode(&[1, 2, 3])}));
}

/// A meeting invitation beside what was encrypted is listed among the files that weren't, as the
/// notice says: the opened message shows no meeting bar, so the file is the only way to it. Nor
/// does the stored message's meeting part, numbered as the stored message's are, hide a file of
/// what was opened (#2423).
#[test]
fn a_clear_invitation_beside_an_encrypted_message_is_listed_and_hides_no_file() {
    let ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nMETHOD:REQUEST\r\nBEGIN:VEVENT\r\nUID:vault-1@smime.example\r\n\
        DTSTART:20261020T090000Z\r\nDTEND:20261020T100000Z\r\nSUMMARY:Vault review\r\nORGANIZER:mailto:alice@smime.example\r\n\
        ATTENDEE;PARTSTAT=NEEDS-ACTION:mailto:bob@smime.example\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";
    let raw = format!(
        "From: alice@smime.example\r\nTo: bob@smime.example\r\nSubject: Vault\r\nMIME-Version: 1.0\r\n\
        Content-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\n\
        Content-Type: application/pkcs7-mime; smime-type=enveloped-data; name=smime.p7m\r\nContent-Transfer-Encoding: base64\r\n\r\n\
        MA8GCSqGSIb3DQEHA6ACMAA=\r\n--b\r\n\
        Content-Type: text/calendar; method=REQUEST; name=invite.ics\r\nContent-Disposition: attachment; filename=invite.ics\r\n\r\n{ics}\r\n--b--\r\n"
    );
    let (mut app, _, host) = app_with(0);
    let inbox = app.session.mailbox.inbox().unwrap();
    let mut m = mailcraft_mime_model::parse_fetched(raw.as_bytes());
    m.folder = inbox;
    let id = app.session.mailbox.add_message(m).unwrap();
    app.run("mail.select", json!({"id": id})).unwrap();
    let mut harness = super::tests::window(app, (1280.0, 1000.0));
    harness.run_steps(4);
    std::thread::sleep(std::time::Duration::from_millis(400));
    harness.run_steps(3);
    // What was encrypted: text and a file of its own.
    let inner = "Content-Type: multipart/mixed; boundary=i\r\n\r\n--i\r\nContent-Type: text/plain\r\n\r\nSee the file.\r\n--i\r\n\
        Content-Type: application/pdf; name=secret.pdf\r\nContent-Disposition: attachment; filename=secret.pdf\r\nContent-Transfer-Encoding: base64\r\n\r\n\
        JVBERi0xLjQK\r\n--i--\r\n";
    let waiting: Vec<_> = host.answers.lock().unwrap().drain(..).collect();
    assert_eq!(waiting.len(), 1, "the message was not asked for");
    for (_, tx) in waiting {
        tx.send(Ok(Plain { data: Zeroizing::new(inner.as_bytes().to_vec()), inline: false, signatures: Vec::new(), authenticated: true })).unwrap();
    }
    harness.state_mut().tick_decrypting(&egui::Context::default());
    harness.run_steps(6);
    let shown = |harness: &egui_kittest::Harness<'static, MailApp>, text: &str| {
        egui_kittest::kittest::Queryable::query_by_label_contains(harness, text).is_some()
    };
    assert!(shown(&harness, "invite.ics") && shown(&harness, "not encrypted"), "the invitation isn't listed");
    assert!(shown(&harness, "secret.pdf"), "a file of what was encrypted is hidden");
}

/// The list as it is drawn: what a row says of a message that is open, for an account whose server stores
/// every message encrypted (#1520) and for any other; and that it goes with the message.
#[test]
fn the_row_of_an_opened_message_shows_its_words_only_where_the_server_cant_say() {
    for by_server in [true, false] {
        let (mut app, ids, _) = app_with(1);
        app.overlay_scroll_bars = false;
        app.session.mailbox.message_mut(ids[0]).unwrap().parts_sealed = by_server;
        app.session.mailbox_changed();
        let mut harness = egui_kittest::Harness::builder()
            .with_accessibility_check(false)
            .allow_missing_glyphs()
            .with_size(egui::vec2(1280.0, 800.0))
            .with_step_dt(1.0 / 60.0)
            .build_ui_state(
                |ui, app: &mut MailApp| {
                    let ctx = ui.ctx().clone();
                    app.logic(&ctx);
                    app.ui(ui);
                },
                app,
            );
        harness.run_steps(4);
        assert!(harness.state().hit.rect("message", ids[0]).is_some(), "the message is in view");
        let line = |harness: &egui_kittest::Harness<'static, MailApp>| crate::mail_view::remembered_preview(&harness.ctx, ids[0]).unwrap_or_default();
        let clip = |app: &MailApp| crate::reading::row_marks(&app.session, app.session.mailbox.message(ids[0]).unwrap()).1;
        assert!(!line(&harness).contains(SECRET));
        // (Its file is the encrypted message itself: no paperclip where every message has one.)
        assert_eq!(clip(harness.state()), !by_server);
        let s = &mut harness.state_mut().session;
        let job = s.begin_decrypt(ids[0]).unwrap();
        s.finish_decrypt(ids[0], job.token, Ok(plain(true)));
        harness.state_mut().decrypted_drawn = None;
        harness.run_steps(3);
        assert_eq!(line(&harness).contains(SECRET), by_server);
        if by_server {
            assert!(harness.state().decrypted_drawn.is_some(), "a screenshot for an agent waits");
        }
        // Let go of, with its row and the reading pane drawn no more: the line is forgotten.
        harness.state_mut().run("view.readingPane", json!({"value": "off"})).unwrap();
        harness.state_mut().run("view.filter", json!({"value": "flagged"})).unwrap();
        harness.run_steps(3);
        assert_eq!(line(&harness).contains(SECRET), by_server, "kept while it is open");
        harness.state_mut().session.forget_decryption(ids[0]);
        harness.run_steps(3);
        assert!(!line(&harness).contains(SECRET), "the words of a message that was let go of are still in the list");
    }
}

/// A reply whose message names people only inside its encryption (#1520): the window says it left them
/// out, without naming them, and no picture of that is given to an agent.
#[test]
fn a_reply_says_in_the_window_that_people_named_inside_were_left_out() {
    let (mut app, ids, _) = app_with(1);
    app.session.mailbox.message_mut(ids[0]).unwrap().parts_sealed = true;
    app.session.mailbox_changed();
    let job = app.session.begin_decrypt(ids[0]).unwrap();
    let entity = b"Cc: cy@hidden.example\r\nContent-Type: text/plain\r\n\r\nHi\r\n".to_vec();
    app.session.finish_decrypt(
        ids[0],
        job.token,
        Ok(Plain { data: Zeroizing::new(entity), inline: false, signatures: Vec::new(), authenticated: true }),
    );
    app.run("mail.replyAll", json!({"id": ids[0]})).unwrap();
    let mut harness = egui_kittest::Harness::builder()
        .with_accessibility_check(false)
        .allow_missing_glyphs()
        .with_size(egui::vec2(1280.0, 800.0))
        .with_step_dt(1.0 / 60.0)
        .build_ui_state(
            |ui, app: &mut MailApp| {
                let ctx = ui.ctx().clone();
                app.logic(&ctx);
                app.ui(ui);
            },
            app,
        );
    harness.run_steps(4);
    let shown = |harness: &egui_kittest::Harness<'static, MailApp>, text: &str| {
        egui_kittest::kittest::Queryable::query_by_label_contains(harness, text).is_some()
    };
    assert!(shown(&harness, "only inside its encryption"), "the owner isn't told");
    assert!(!shown(&harness, "cy@hidden.example"));
    // Still there once the message is let go of, and an agent's picture waits.
    harness.state_mut().session.forget_decryption(ids[0]);
    harness.state_mut().decrypted_drawn = None;
    harness.run_steps(3);
    assert!(shown(&harness, "only inside its encryption"));
    assert!(harness.state().decrypted_drawn.is_some());
}

/// Why an agent has no screenshot is true of a message open in the window, of a row of the list and of
/// the line in a reply (#1520).
#[test]
fn an_agent_is_told_truly_why_it_has_no_screenshot_of_what_a_message_opened_to() {
    let (mut app, _, _) = app_with(1);
    let (tx, reply) = channel();
    app.pending_shots.push((99, None, true, tx, f64::MAX, Some(0)));
    app.decrypted_drawn = Some(app.epoch);
    app.shot_images.lock().unwrap().push((99, Arc::new(egui::ColorImage::example())));
    app.collect_screenshots();
    let answer = reply.try_recv().unwrap();
    let why = answer["error"].as_str().unwrap();
    assert!(answer["ok"] == false && why.contains("Encrypted message") && !why.contains("was opened"), "{why}");
}
