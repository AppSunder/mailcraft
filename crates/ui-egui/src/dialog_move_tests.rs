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
