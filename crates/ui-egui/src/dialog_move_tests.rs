// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A dialog can be moved by its title bar, and the next dialog opens centred again. The Rules
//! window could not be moved at all: its frame pinned it to the centre of the window every frame.

use egui::{Event, Modifiers, PointerButton, Pos2, Vec2};
use egui_kittest::kittest::Queryable;
use serde_json::json;

use crate::dialogs::{Dialog, Question};
use crate::people_view::testing::{self, Window};

fn ask(h: &mut Window) {
    let ask = Question::new("Keep Tasks in Step", "Allow it?".to_string(), "Continue", serde_json::Value::Null);
    h.state_mut().dialog = Some(Dialog::Confirm { command: "ui.allowTasks".to_string(), params: json!({"account": 1}), ask: Box::new(ask) });
    h.run_steps(3);
}

/// The window's centre, from its accessibility node (it carries the title as its label).
fn title_at(h: &Window) -> Pos2 {
    h.get_by_label("Keep Tasks in Step").rect().center()
}

/// A point on the title bar: only that part of a window drags it.
fn bar_at(h: &Window) -> Pos2 {
    let rect = h.get_by_label("Keep Tasks in Step").rect();
    Pos2::new(rect.center().x, rect.min.y + 12.0)
}

/// Hands the events to one pass together (`Harness::event` runs a pass for each).
fn in_one_pass<const N: usize>(h: &mut Window, events: [Event; N]) {
    h.input_mut().events.extend(events);
    h.step();
}

fn drag(h: &mut Window, from: Pos2, by: Vec2) {
    h.event(Event::PointerMoved(from));
    h.step();
    h.event(Event::PointerButton { pos: from, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.step();
    for part in 1..=4 {
        h.event(Event::PointerMoved(from + by * (part as f32 / 4.0)));
        h.step();
    }
    h.event(Event::PointerButton { pos: from + by, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(3);
}

#[test]
fn a_dialog_follows_its_title_bar_and_the_next_one_opens_centred() {
    let mut h = testing::window("view.mail");
    let _ = h.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    ask(&mut h);
    let centre = title_at(&h);
    let bar = bar_at(&h);
    drag(&mut h, bar, Vec2::new(-120.0, 60.0));
    let moved = title_at(&h);
    assert!(
        (moved.x - centre.x + 120.0).abs() < 2.0 && (moved.y - centre.y - 60.0).abs() < 2.0,
        "the dialog stayed at {centre:?} after a drag, now at {moved:?}"
    );
    let at = h.get_by_label("Cancel").rect().center();
    h.event(Event::PointerMoved(at));
    h.step();
    for pressed in [true, false] {
        h.event(Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        h.step();
    }
    h.run_steps(3);
    assert!(h.state().dialog.is_none(), "Cancel didn't answer after the dialog was moved");
    ask(&mut h);
    let again = title_at(&h);
    assert!((again.x - centre.x).abs() < 2.0 && (again.y - centre.y).abs() < 2.0, "the next dialog opened at {again:?}, not centred at {centre:?}");
}

#[test]
fn a_drag_that_starts_below_the_title_bar_leaves_the_dialog_where_it_is() {
    let mut h = testing::window("view.mail");
    let _ = h.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    ask(&mut h);
    let centre = title_at(&h);
    let rect = h.get_by_label("Keep Tasks in Step").rect();
    // The empty space beside the text, well under the bar.
    drag(&mut h, Pos2::new(rect.max.x - 6.0, rect.min.y + 44.0), Vec2::new(-120.0, 60.0));
    let after = title_at(&h);
    assert!((after.x - centre.x).abs() < 2.0 && (after.y - centre.y).abs() < 2.0, "the dialog moved from {centre:?} to {after:?}");
}

#[test]
fn a_press_on_the_title_bar_with_the_approach_in_the_same_pass_does_not_move_the_dialog() {
    let mut h = testing::window("view.mail");
    let _ = h.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    ask(&mut h);
    let centre = title_at(&h);
    let bar = bar_at(&h);
    // The pointer arrives and presses in one pass, from far away, and is let go where it landed.
    h.event(Event::PointerMoved(bar + Vec2::new(200.0, 150.0)));
    h.step();
    in_one_pass(
        &mut h,
        [Event::PointerMoved(bar), Event::PointerButton { pos: bar, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }],
    );
    h.event(Event::PointerButton { pos: bar, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(3);
    let after = title_at(&h);
    assert!((after.x - centre.x).abs() < 2.0 && (after.y - centre.y).abs() < 2.0, "a click moved the dialog from {centre:?} to {after:?}");
}

#[test]
fn a_dialog_that_replaces_a_moved_one_at_once_opens_centred() {
    let mut h = testing::window("view.mail");
    let _ = h.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    ask(&mut h);
    let centre = title_at(&h);
    let bar = bar_at(&h);
    drag(&mut h, bar, Vec2::new(-120.0, 60.0));
    let ask = Question::new("Keep Tasks in Step", "Allow it?".to_string(), "Continue", serde_json::Value::Null);
    h.state_mut().set_dialog(Some(Dialog::Confirm { command: "ui.allowTasks".to_string(), params: json!({"account": 1}), ask: Box::new(ask) }));
    h.run_steps(3);
    let again = title_at(&h);
    assert!((again.x - centre.x).abs() < 2.0 && (again.y - centre.y).abs() < 2.0, "the replacement opened at {again:?}, not centred at {centre:?}");
}

#[test]
fn a_window_too_small_for_the_clamp_does_not_panic() {
    let mut h = testing::window("view.mail");
    let _ = h.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    h.set_size(Vec2::new(60.0, 50.0));
    ask(&mut h);
    let bar = bar_at(&h);
    drag(&mut h, bar, Vec2::new(-20.0, 20.0));
}

#[test]
fn a_move_that_arrives_with_the_release_still_counts() {
    let mut h = testing::window("view.mail");
    let _ = h.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    ask(&mut h);
    let centre = title_at(&h);
    let bar = bar_at(&h);
    h.event(Event::PointerMoved(bar));
    h.step();
    h.event(Event::PointerButton { pos: bar, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.step();
    let to = bar + Vec2::new(-90.0, 50.0);
    in_one_pass(
        &mut h,
        [Event::PointerMoved(to), Event::PointerButton { pos: to, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE }],
    );
    h.run_steps(3);
    let moved = title_at(&h);
    assert!((moved.x - centre.x + 90.0).abs() < 2.0 && (moved.y - centre.y - 50.0).abs() < 2.0, "from {centre:?} to {moved:?}");
}

#[test]
fn a_dialog_dragged_past_the_edge_comes_back_as_soon_as_it_is_dragged_back() {
    let mut h = testing::window("view.mail");
    let _ = h.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    ask(&mut h);
    let bar = bar_at(&h);
    drag(&mut h, bar, Vec2::new(0.0, -3000.0));
    let at_top = title_at(&h);
    let bar = bar_at(&h);
    drag(&mut h, bar, Vec2::new(0.0, 10.0));
    let back = title_at(&h);
    assert!((back.y - at_top.y - 10.0).abs() < 2.0, "10 points back moved it from {at_top:?} to {back:?}");
}

#[test]
fn a_press_and_its_move_in_one_pass_take_the_bar_where_it_was_pressed() {
    let mut h = testing::window("view.mail");
    let _ = h.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    ask(&mut h);
    let centre = title_at(&h);
    let bar = bar_at(&h);
    h.event(Event::PointerMoved(bar));
    h.step();
    let to = bar + Vec2::new(0.0, 60.0);
    in_one_pass(
        &mut h,
        [Event::PointerButton { pos: bar, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE }, Event::PointerMoved(to)],
    );
    h.event(Event::PointerButton { pos: to, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(3);
    let moved = title_at(&h);
    assert!((moved.x - centre.x).abs() < 2.0 && (moved.y - centre.y - 60.0).abs() < 2.0, "from {centre:?} to {moved:?}");
}

#[test]
fn a_dialog_that_replaces_a_taller_moved_one_opens_at_the_usual_place() {
    let mut h = testing::window("view.mail");
    let _ = h.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    ask(&mut h);
    let centre = title_at(&h);
    // Moved to the bottom edge, where little room is left for the next one's own height.
    let bar = bar_at(&h);
    drag(&mut h, bar, Vec2::new(0.0, 3000.0));
    let ask = Question::new("Keep Tasks in Step", "Allow it?".to_string(), "Continue", serde_json::Value::Null);
    h.state_mut().set_dialog(Some(Dialog::Confirm { command: "ui.allowTasks".to_string(), params: json!({"account": 1}), ask: Box::new(ask) }));
    h.run_steps(3);
    let again = title_at(&h);
    assert!((again.x - centre.x).abs() < 2.0 && (again.y - centre.y).abs() < 2.0, "the replacement opened at {again:?}, not at {centre:?}");
}

#[test]
fn a_dialog_of_another_kind_assigned_without_the_count_opens_centred() {
    let mut h = testing::window("view.mail");
    let _ = h.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    ask(&mut h);
    let centre = title_at(&h);
    let bar = bar_at(&h);
    drag(&mut h, bar, Vec2::new(-120.0, 60.0));
    // As a list dialog does as it closes: assigned straight, not through `set_dialog`.
    h.state_mut().dialog = Some(Dialog::GoToDate { text: String::new(), error: String::new() });
    h.run_steps(3);
    let again = h.get_by_label("Go to Date").rect().center();
    assert!((again.x - centre.x).abs() < 2.0 && (again.y - centre.y).abs() < 2.0, "the replacement opened at {again:?}, not at {centre:?}");
}

#[test]
fn a_right_press_on_the_title_bar_does_not_take_it() {
    let mut h = testing::window("view.mail");
    let _ = h.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    ask(&mut h);
    let centre = title_at(&h);
    let bar = bar_at(&h);
    h.event(Event::PointerMoved(bar));
    h.step();
    h.event(Event::PointerButton { pos: bar, button: PointerButton::Secondary, pressed: true, modifiers: Modifiers::NONE });
    h.event(Event::PointerMoved(bar + Vec2::new(-100.0, 40.0)));
    h.step();
    h.event(Event::PointerButton {
        pos: bar + Vec2::new(-100.0, 40.0),
        button: PointerButton::Secondary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(3);
    let after = title_at(&h);
    assert!((after.x - centre.x).abs() < 2.0 && (after.y - centre.y).abs() < 2.0, "a right press moved it from {centre:?} to {after:?}");
}

#[test]
fn a_press_a_move_and_the_release_in_one_pass_move_the_dialog() {
    let mut h = testing::window("view.mail");
    let _ = h.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    ask(&mut h);
    let centre = title_at(&h);
    let bar = bar_at(&h);
    h.event(Event::PointerMoved(bar));
    h.step();
    let to = bar + Vec2::new(0.0, 60.0);
    in_one_pass(
        &mut h,
        [
            Event::PointerButton { pos: bar, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
            Event::PointerMoved(to),
            Event::PointerButton { pos: to, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
        ],
    );
    h.run_steps(3);
    let moved = title_at(&h);
    assert!((moved.x - centre.x).abs() < 2.0 && (moved.y - centre.y - 60.0).abs() < 2.0, "from {centre:?} to {moved:?}");
}

#[test]
fn a_click_followed_by_a_move_in_the_same_pass_does_not_move_the_dialog() {
    let mut h = testing::window("view.mail");
    let _ = h.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    ask(&mut h);
    let centre = title_at(&h);
    let bar = bar_at(&h);
    h.event(Event::PointerMoved(bar));
    h.step();
    in_one_pass(
        &mut h,
        [
            Event::PointerButton { pos: bar, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
            Event::PointerButton { pos: bar, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
            Event::PointerMoved(bar + Vec2::new(0.0, 60.0)),
        ],
    );
    h.run_steps(3);
    let after = title_at(&h);
    assert!((after.x - centre.x).abs() < 2.0 && (after.y - centre.y).abs() < 2.0, "a click moved the dialog from {centre:?} to {after:?}");
}

#[test]
fn a_release_off_the_bar_does_not_move_a_grab_that_a_later_press_starts() {
    let mut h = testing::window("view.mail");
    let _ = h.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    ask(&mut h);
    let centre = title_at(&h);
    let bar = bar_at(&h);
    let below = bar + Vec2::new(0.0, 60.0);
    h.event(Event::PointerMoved(below));
    h.step();
    // Let go off the bar, move onto it and press, all in one pass.
    in_one_pass(
        &mut h,
        [
            Event::PointerButton { pos: below, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE },
            Event::PointerMoved(bar),
            Event::PointerButton { pos: bar, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE },
        ],
    );
    let held = title_at(&h);
    assert!((held.y - centre.y).abs() < 2.0, "the dialog jumped from {centre:?} to {held:?} on the press");
}
