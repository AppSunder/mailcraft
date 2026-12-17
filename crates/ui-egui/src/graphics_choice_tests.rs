// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! File › Options › General › Graphics: the command, `ui.json`, and when the option is shown.

use egui_kittest::kittest::Queryable as _;
use mailcraft_engine::Session;
use serde_json::json;

use crate::graphics_choice::Graphics;
use crate::theme::Appearance;
use crate::{MailApp, Services, UiState};

const NOW: i64 = 1_791_993_600;
const RESTART: &str = "Quit and reopen MailCraft to use this graphics processor.";

fn app(started: Option<Graphics>) -> MailApp {
    let services = Services { graphics: started, ..Services::default() };
    let mut a = MailApp::new(Session::at(mailcraft_engine::sample::mailbox(NOW, 0), NOW, 0), services);
    a.autosave = false;
    a
}

#[test]
fn the_command_sets_the_choice_and_refuses_anything_else() {
    let mut a = app(None);
    assert_eq!(a.ui.graphics, Graphics::Integrated);
    for (value, graphics) in [("dedicated", Graphics::Dedicated), (" integrated ", Graphics::Integrated), ("dedicated", Graphics::Dedicated)] {
        assert_eq!(a.execute("ui.graphics", json!({"value": value})).unwrap()["value"], graphics.code());
        assert_eq!(a.ui.graphics, graphics);
    }
    for junk in [json!({}), json!(null), json!([]), json!({"value": "fast"}), json!({"value": true}), json!({"value": ["dedicated"]})] {
        assert!(a.execute("ui.graphics", junk).is_err());
    }
    assert_eq!(a.ui.graphics, Graphics::Dedicated);
}

#[test]
fn the_choice_is_saved_and_a_missing_or_unreadable_one_is_integrated() {
    let saved = serde_json::to_value(UiState { graphics: Graphics::Dedicated, ..UiState::default() }).unwrap();
    assert_eq!(saved["graphics"], "dedicated");
    let back: UiState = serde_json::from_value(saved).unwrap();
    assert_eq!(back.graphics, Graphics::Dedicated);
    let old: UiState = serde_json::from_value(json!({"theme": "dark"})).unwrap();
    assert_eq!((old.graphics, old.theme), (Graphics::Integrated, Appearance::Dark));
    for junk in [json!("fast"), json!(5), json!(null), json!([1]), json!({"a": 1}), json!(true)] {
        let bad: UiState = serde_json::from_value(json!({"theme": "dark", "graphics": junk})).unwrap();
        assert_eq!((bad.graphics, bad.theme), (Graphics::Integrated, Appearance::Dark));
    }
}

fn options_page(theme: &str, started: Option<Graphics>) -> egui_kittest::Harness<'static, MailApp> {
    let mut a = app(started);
    a.session.driver.set_auto_sync(false);
    a.execute("ui.theme", json!({"value": theme})).unwrap();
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
            a,
        );
    harness.run_steps(4);
    let _ = harness.state_mut().execute("ui.dismissReminder", json!({"all": true}));
    harness.state_mut().execute("ui.backstage", json!({"value": true, "page": "options"})).unwrap();
    harness.run_steps(4);
    harness
}

#[test]
fn options_has_no_choice_with_one_graphics_processor() {
    let harness = options_page("light", None);
    assert!(harness.state().hit.rect("optionAnimations", 0).is_some());
    assert!(harness.state().hit.rect("optionGraphics", 0).is_none());
}

/// With both, the choice is there, and says it waits for the next start until it is put back.
#[test]
fn the_choice_is_in_options_and_says_it_needs_a_new_start() {
    for theme in ["light", "dark"] {
        let mut harness = options_page(theme, Some(Graphics::Integrated));
        assert!(harness.query_by_label(RESTART).is_none());
        let pos = harness.state().hit.rect("optionGraphics", 0).expect("the choice in File › Options").center();
        harness.event(egui::Event::PointerMoved(pos));
        harness.step();
        for pressed in [true, false] {
            harness.event(egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
            harness.step();
        }
        harness.run_steps(3);
        harness.query_by_label("Dedicated").expect("its items").click();
        harness.run_steps(3);
        assert_eq!(harness.state().ui.graphics, Graphics::Dedicated, "{theme}");
        assert!(harness.query_by_label(RESTART).is_some());
        if let Ok(dir) = std::env::var("MAILCRAFT_SHOTS_DIR") {
            harness.render().unwrap().save(std::path::Path::new(&dir).join(format!("graphics-{theme}.png"))).unwrap();
        }
        harness.state_mut().execute("ui.graphics", json!({"value": "integrated"})).unwrap();
        harness.run_steps(3);
        assert!(harness.query_by_label(RESTART).is_none());
    }
}
