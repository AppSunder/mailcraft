// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The Reminders window in a window of the system, while the main window has no passes (#771).

use egui::{RawInput, ViewportCommand, pos2, vec2};
use mailcraft_engine::Session;

use super::*;

// Wednesday 2026-10-14 16:00 UTC: the sample has reminders due then.
const NOW: i64 = 1_791_993_600;

fn app() -> MailApp {
    let mut app = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), crate::Services::default());
    app.autosave = false;
    app
}

fn screen() -> Option<egui::Rect> {
    Some(egui::Rect::from_min_size(pos2(0.0, 0.0), vec2(1280.0, 800.0)))
}

/// A pass of the main window, logic and layout, as eframe runs it while the window is on screen;
/// answers the Reminders window's own pass, when it has one.
fn main_pass(ctx: &egui::Context, app: &mut MailApp, time: &mut f64) -> Option<std::sync::Arc<egui::DeferredViewportUiCallback>> {
    *time += 1.0 / 60.0;
    let output = ctx.run_ui(RawInput { screen_rect: screen(), time: Some(*time), ..Default::default() }, |ui| {
        let ctx = ui.ctx().clone();
        app.logic(&ctx);
        app.ui(ui);
    });
    let paint = output.viewport_output.get(&viewport()).and_then(|v| v.viewport_ui_cb.clone());
    output.drop_without_applying_deltas();
    paint
}

/// The main window's logic alone, as eframe runs it while the window is minimized and the
/// compositor gives it no frames; answers the commands it sent to the Reminders window.
fn logic_only(ctx: &egui::Context, app: &mut MailApp) -> Vec<ViewportCommand> {
    let mut output = ctx.run_logic(&RawInput::default(), |ctx| app.logic(ctx));
    output.viewport_commands.remove(&viewport()).unwrap_or_default()
}

/// A pass of the Reminders window of its own, with `events`.
fn reminders_pass(ctx: &egui::Context, paint: &egui::DeferredViewportUiCallback, time: &mut f64, events: Vec<egui::Event>) {
    *time += 1.0 / 60.0;
    let mut input = RawInput {
        viewport_id: viewport(),
        screen_rect: Some(egui::Rect::from_min_size(pos2(0.0, 0.0), vec2(420.0, 300.0))),
        time: Some(*time),
        events,
        ..Default::default()
    };
    input.viewports.insert(viewport(), egui::ViewportInfo::default());
    ctx.run_ui(input, |ui| paint(ui)).drop_without_applying_deltas();
}

fn click(ctx: &egui::Context, paint: &egui::DeferredViewportUiCallback, time: &mut f64, pos: egui::Pos2) {
    reminders_pass(ctx, paint, time, vec![egui::Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        let button = egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        reminders_pass(ctx, paint, time, vec![egui::Event::PointerMoved(pos), button]);
    }
}

/// Dismiss in the Reminders window is carried out by the main window's logic alone, with no
/// pass of the main window; and a window no longer wanted is put out of sight the same way.
#[test]
fn a_reminder_is_dismissed_while_the_main_window_has_no_passes() {
    let mut app = app();
    let ctx = egui::Context::default();
    ctx.set_embed_viewports(false);
    let mut time = 0.0;
    let mut paint = None;
    for _ in 0..6 {
        paint = main_pass(&ctx, &mut app, &mut time).or(paint);
    }
    let paint = paint.expect("the Reminders window has passes of its own");
    let before = app.reminders.showing.clone();
    assert!(before.len() >= 2, "the sample has reminders due: {before:?}");
    let first = before[0].clone();

    // The main window is minimized from here on: its logic runs, its layout doesn't.
    reminders_pass(&ctx, paint.as_ref(), &mut time, Vec::new());
    let row = lock(&app.reminders.shared).hits.iter().find(|(kind, id, _)| *kind == "reminder" && *id == first.event).map(|h| h.2);
    let row = row.expect("the reminder is laid out in its window");
    // Dismiss is at the row's right end.
    click(&ctx, paint.as_ref(), &mut time, pos2(row.max.x - 20.0, row.center().y));
    assert_eq!(lock(&app.reminders.shared).actions, [Action::Dismiss(first.event, first.start.iso())]);
    assert!(logic_only(&ctx, &mut app).is_empty());
    assert!(app.ui.dismissed_reminders.contains(&key_of(&app, &first)));
    assert!(!app.reminders.showing.contains(&first));
    // What the window shows follows at once, for its next pass.
    assert_eq!(lock(&app.reminders.shared).rows.len(), before.len() - 1);
    assert!(lock(&app.reminders.shared).actions.is_empty(), "carried out once");

    // Dismiss All: nothing is left to show, and with no pass of the main window to take the
    // window away it is minimized, once.
    lock(&app.reminders.shared).actions.push(Action::DismissAll);
    assert!(logic_only(&ctx, &mut app).is_empty(), "the main window's next pass may yet take it away");
    assert!(app.reminders.showing.is_empty());
    assert_eq!(logic_only(&ctx, &mut app), [ViewportCommand::Minimized(true)]);
    assert!(logic_only(&ctx, &mut app).is_empty());

    // Back on screen, the main window lets it go.
    assert!(main_pass(&ctx, &mut app, &mut time).is_none());
    assert!(!app.reminders.minimized && !app.reminders.on_screen);
}

/// On screen, the main window's pass takes a window no longer wanted away itself: nothing is
/// minimized. And one that was minimized is made afresh when it is wanted again.
#[test]
fn a_window_on_screen_closes_without_being_minimized() {
    let mut app = app();
    let ctx = egui::Context::default();
    ctx.set_embed_viewports(false);
    let mut time = 0.0;
    for _ in 0..6 {
        main_pass(&ctx, &mut app, &mut time);
    }
    assert!(app.reminders.on_screen);
    lock(&app.reminders.shared).actions.push(Action::Close);
    // Closed with reminders showing: they are put off.
    assert!(main_pass(&ctx, &mut app, &mut time).is_none());
    assert!(app.reminders.showing.is_empty() && !app.reminders.snoozed.is_empty());
    for _ in 0..3 {
        assert!(logic_only(&ctx, &mut app).is_empty());
        main_pass(&ctx, &mut app, &mut time);
    }
    assert!(!app.reminders.minimized);

    // Asked for again after it was minimized: let go for a pass, then made afresh.
    app.reminders.minimized = true;
    app.reminders.asked_for = true;
    assert!(main_pass(&ctx, &mut app, &mut time).is_none());
    assert!(main_pass(&ctx, &mut app, &mut time).is_some());
    // Its Close with nothing due takes the request back.
    lock(&app.reminders.shared).actions.push(Action::Close);
    assert!(main_pass(&ctx, &mut app, &mut time).is_none());
    assert!(!app.reminders.asked_for);
}

/// A reminder of an item that repeats, opened and dismissed, leaves its occurrence selected; a
/// message opened after it opens, and nothing asks about the reminder's series (#1152). Nor does
/// a new appointment's window, or a draft's.
#[test]
fn a_message_opened_after_a_reminder_opens_without_asking_about_the_series() {
    let mut app = app();
    let daily =
        json!({"title": "Daily sync", "start": "2026-10-12T16:10", "end": "2026-10-12T16:30", "recurrence": {"freq": "daily"}, "reminder": 15});
    let daily = app.execute("calendar.new", daily).unwrap()["id"].as_u64().unwrap();
    refresh(&mut app);
    let due = app.reminders.showing.iter().find(|r| r.event == daily).cloned().expect("the series' reminder is due");
    // Opened from the Reminders window, its form closed, and the reminder dismissed.
    open(&mut app, daily, due.start);
    assert_eq!(app.session.sel.event, Some(daily));
    if let Some(window) = app.windows.of_event(daily) {
        app.execute("ui.closeWindow", json!({"window": window})).unwrap();
    }
    app.dialog = None;
    app.execute("ui.dismissReminder", json!({"all": true})).unwrap();
    assert!(app.reminders.showing.is_empty());
    assert_eq!(app.session.sel.event, Some(daily), "the occurrence is still the selected one");

    // Back in the mail, a message is opened.
    app.execute("view.mail", json!({})).unwrap();
    let message = *app.session.mailbox.messages.keys().next().expect("the sample has mail");
    for params in [json!({"message": message}), json!({"new": "appointment"})] {
        assert!(crate::dialogs::confirmation(&app, "ui.openWindow", &params).is_none(), "nothing asked for {params}");
    }
    app.run("ui.openWindow", json!({"message": message})).unwrap();
    assert!(app.dialog.is_none(), "no question about the series: {:?}", app.dialog.as_ref().map(|d| d.name()));
    assert!(app.windows.of_message(message).is_some(), "the message opened");
    assert!(app.windows.of_event(daily).is_none(), "the reminder's item didn't open again");
    // The appointment itself is still asked about, as it is from the calendar.
    assert!(crate::dialogs::confirmation(&app, "ui.openWindow", &json!({"event": daily})).is_some());
}

#[test]
fn a_dismissed_server_reminder_stays_dismissed_when_a_read_gives_it_a_new_id_here() {
    use mailcraft_model::{Event, Origin};
    use mailcraft_time::DateTime;
    let s = Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0);
    let start = DateTime::from_timestamp(NOW, 0);
    let event = Event {
        title: "Exchange reminder".into(),
        start,
        end: start.add_minutes(30),
        reminder_minutes: Some(15),
        uid: "server-uid".into(),
        origin: Origin { account: 1, id: "remote-1".into(), ..Default::default() },
        ..Default::default()
    };
    let mut app = MailApp::new(s, crate::Services::default());
    app.autosave = false;
    let old: Vec<u64> = app.session.mailbox.events.keys().copied().collect();
    for id in old {
        app.session.mailbox.remove_event(id).unwrap();
    }
    let id = app.session.mailbox.add_event(event.clone()).unwrap();
    refresh(&mut app);
    assert!(app.reminders.showing.iter().any(|r| r.event == id));
    assert_eq!(dismiss(&mut app, Some((id, &start.iso()))), 1);
    assert!(app.reminders.showing.is_empty());

    // The same Exchange item read again, now with another local id.
    app.session.mailbox.remove_event(id).unwrap();
    let again = app.session.mailbox.add_event(event).unwrap();
    assert_ne!(again, id);
    refresh(&mut app);
    assert!(app.reminders.showing.is_empty(), "the dismissal follows the server's item, not the local id");
}

/// The sample's events taken out, and `events` put in: their ids here.
fn only(app: &mut MailApp, events: Vec<mailcraft_model::Event>) -> Vec<u64> {
    let old: Vec<u64> = app.session.mailbox.events.keys().copied().collect();
    for id in old {
        app.session.mailbox.remove_event(id).unwrap();
    }
    events.into_iter().map(|e| app.session.mailbox.add_event(e).unwrap()).collect()
}

fn invitation(uid: &str, origin: &str) -> mailcraft_model::Event {
    use mailcraft_time::DateTime;
    let start = DateTime::from_timestamp(NOW, 0);
    mailcraft_model::Event {
        title: "Invited meeting".into(),
        start,
        end: start.add_minutes(30),
        reminder_minutes: Some(15),
        uid: uid.into(),
        origin: mailcraft_model::Origin { account: if origin.is_empty() { 0 } else { 1 }, id: origin.into(), ..Default::default() },
        ..Default::default()
    }
}

/// #2432: a server's event moved to another calendar keeps its dismissal.
#[test]
fn a_dismissed_reminder_stays_dismissed_when_its_event_moves_to_another_calendar() {
    let mut app = app();
    let ids = only(&mut app, vec![invitation("meeting-uid", "remote-1")]);
    let id = ids[0];
    let start = mailcraft_time::DateTime::from_timestamp(NOW, 0).iso();
    refresh(&mut app);
    assert_eq!(dismiss(&mut app, Some((id, &start))), 1);
    assert!(app.reminders.showing.is_empty());
    let other = app.session.mailbox.event(id).unwrap().calendar + 1;
    app.session.mailbox.event_mut(id).unwrap().calendar = other;
    refresh(&mut app);
    assert!(app.reminders.showing.is_empty(), "the move brought the dismissed reminder back");
}

/// #2432: an invitation's UID is the sender's to choose: two kept here only, with the same UID
/// and start, are dismissed one by one.
#[test]
fn local_invitations_sharing_a_uid_are_dismissed_one_by_one() {
    let mut app = app();
    let ids = only(&mut app, vec![invitation("same-uid", ""), invitation("same-uid", "")]);
    let start = mailcraft_time::DateTime::from_timestamp(NOW, 0).iso();
    refresh(&mut app);
    assert_eq!(app.reminders.showing.len(), 2);
    assert_eq!(dismiss(&mut app, Some((ids[0], &start))), 1);
    let left: Vec<u64> = app.reminders.showing.iter().map(|r| r.event).collect();
    assert_eq!(left, vec![ids[1]], "one invitation's dismissal took the other's too");
}

/// Where the texts that start with `start` are drawn.
fn drawn(shapes: &[egui::Shape], start: &str, out: &mut Vec<egui::Rect>) {
    for s in shapes {
        match s {
            egui::Shape::Text(t) if t.galley.text().starts_with(start) => out.push(t.galley.rect.translate(t.pos.to_vec2())),
            egui::Shape::Vec(v) => drawn(v, start, out),
            _ => {}
        }
    }
}

/// A long title stops short of how long ago the reminder was, in a narrow window as in a wide
/// one, with a Join button or without: it used to run under "2 hours ago" until the window was
/// widened.
#[test]
fn a_long_title_stops_short_of_how_long_ago() {
    let _language = crate::i18n::RestoreLanguage::hold();
    let day = mailcraft_time::Date::new(2026, 12, 17).unwrap();
    let start = mailcraft_time::DateTime::new(day, 2, 0, 0).unwrap();
    let title = "Medicine Department Morning Report Meeting with a longer name still";
    let reminder =
        Reminder { event: 1, start, end: start, all_day: false, title: title.into(), location: "Conference Room 4th Floor".into(), minutes: -120 };
    let ago = when(-120);
    for join in [None, Some("https://meet.example.com/1".to_string())] {
        for width in [340.0, 420.0, 640.0] {
            let shared = Mutex::new(Shared { rows: vec![Row { reminder: reminder.clone(), join: join.clone() }], ..Default::default() });
            let ctx = egui::Context::default();
            let input = RawInput { screen_rect: Some(egui::Rect::from_min_size(pos2(0.0, 0.0), vec2(width, 200.0))), ..Default::default() };
            let output = ctx.run_ui(input, |ui| paint(ui, egui::ViewportClass::Deferred, &shared));
            let shapes: Vec<egui::Shape> = output.shapes.iter().map(|c| c.shape.clone()).collect();
            output.drop_without_applying_deltas();
            let (mut titles, mut agos) = (Vec::new(), Vec::new());
            drawn(&shapes, "Medicine", &mut titles);
            drawn(&shapes, &ago, &mut agos);
            assert_eq!((titles.len(), agos.len()), (1, 1), "one title and one \"{ago}\" at {width}: {shapes:?}");
            assert!(
                titles[0].max.x + 4.0 <= agos[0].min.x,
                "at {width} wide (Join: {}), the title ends at {} and \"{ago}\" starts at {}",
                join.is_some(),
                titles[0].max.x,
                agos[0].min.x
            );
        }
    }
}
