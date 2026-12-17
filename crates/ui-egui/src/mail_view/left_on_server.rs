// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! At the end of an IMAP folder's list (#2915): that Messages to download per folder left some of
//! its mail on the server, how many messages are here of how many, and Download all, which asks
//! for the rest of this folder (`folder.downloadAll`). Over the results of a search, how many
//! messages it couldn't look at for the same reason, with Download all when it is of one folder.

use egui::{Align2, Rect, Sense, Stroke, Ui, pos2, vec2};
use mailcraft_model::{AccountKind, Id};
use serde_json::json;

use super::TEXT_LEFT;
use crate::MailApp;
use crate::theme::{Tokens, paint_clipped, regular};

/// The line that says it, and the link's.
const NOTE_H: f32 = 28.0;
const LINK_H: f32 = 28.0;

/// What the limit left out of the folder in view.
struct LeftOut {
    folder: Id,
    account: Id,
    messages: usize,
    /// All of it was asked for already, and comes with Send/Receive.
    asked: bool,
}

fn left_out(app: &MailApp) -> Option<LeftOut> {
    let s = &app.session;
    // (A list of every account's mail is no one folder's.)
    if mailcraft_engine::unified::of(s).is_some() {
        return None;
    }
    let f = s.mailbox.folder(s.view.folder).filter(|f| f.limit_left_out > 0)?;
    s.mailbox.account(f.account).filter(|a| a.kind == AccountKind::Imap)?;
    Some(LeftOut {
        folder: f.id,
        account: f.account,
        messages: usize::try_from(f.limit_left_out).unwrap_or(usize::MAX),
        asked: f.all_mail || s.prefs.sync_limit == 0,
    })
}

/// How tall it is; 0 when there is nothing to say.
pub(super) fn height(app: &MailApp) -> f32 {
    match left_out(app) {
        Some(left) if left.asked => NOTE_H,
        Some(_) => NOTE_H + LINK_H,
        None => 0.0,
    }
}

pub(super) fn show(app: &mut MailApp, ui: &mut Ui, rect: Rect) {
    let Some(left) = left_out(app) else { return };
    let t = Tokens::get(ui.ctx());
    let x = rect.min.x + TEXT_LEFT;
    let said = if left.asked {
        tl!("The older messages in this folder come with Send/Receive.").to_string()
    } else {
        let here = app.session.folder_counts().folder(left.folder).total;
        let total = here.saturating_add(left.messages);
        crate::i18n::fmt(tl!("Showing the newest {here} of {total} messages"), &[("here", &here.to_string()), ("total", &total.to_string())])
    };
    let note = Rect::from_min_size(rect.min, vec2(rect.width(), NOTE_H));
    paint_clipped(ui.painter(), pos2(x, note.center().y), (rect.max.x - x - 10.0).max(0.0), &said, regular(12.0), t.text_dim);
    let resp = ui.interact(note, ui.scope_id().with("left_on_server"), Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &said));
    resp.on_hover_text(tl!("File › Options › Messages to download per folder says how many of each folder's newest messages are downloaded."));
    app.hit.add("leftOnServer", 0, note);
    if left.asked {
        return;
    }
    download_link(app, ui, pos2(x, note.max.y + 4.0), &left, &t);
}

/// While a search is on: the messages of the folders it covers that are on their servers alone,
/// which it hasn't looked at. A search of one folder offers the rest of that folder; a wider one
/// only says how many, as one click would bring down the rest of every folder.
pub(super) fn search_notice(app: &mut MailApp, ui: &mut Ui) {
    if app.session.view.search.trim().is_empty() {
        return;
    }
    let n = app.session.left_on_server_in_view();
    if n == 0 {
        return;
    }
    let t = Tokens::get(ui.ctx());
    let one_folder = if app.session.view.scope == mailcraft_engine::Scope::Folder { left_out(app) } else { None };
    let said =
        tln!(n, "{n} older message is only on the server and wasn't searched.", "{n} older messages are only on the server and weren't searched.");
    let shown = egui::Frame::NONE.inner_margin(egui::Margin { left: 12, right: 12, top: 4, bottom: 4 }).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(egui::RichText::new(said).font(regular(11.5)).color(t.text_dim));
        if let Some(left) = one_folder.filter(|left| !left.asked) {
            ui.add_space(4.0);
            let at = ui.cursor().min;
            let link = download_link(app, ui, at, &left, &t);
            ui.allocate_rect(link, Sense::hover());
        }
    });
    app.hit.add("searchLeftOnServer", 0, shown.response.rect);
}

/// Download all, with its top left corner at `at`: asks for the rest of the folder, and starts a
/// Send/Receive of its account. Where it is.
fn download_link(app: &mut MailApp, ui: &mut Ui, at: egui::Pos2, left: &LeftOut, t: &Tokens) -> Rect {
    let text = tl!("Download all");
    let font = regular(12.5);
    let galley = ui.painter().layout_no_wrap(text.to_string(), font.clone(), t.accent_text);
    let at = Rect::from_min_size(at, galley.size());
    let resp = ui.interact(at.expand(4.0), ui.scope_id().with("download_all"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let resp = resp
        .on_hover_text(tl!("Downloads the rest of this folder, and keeps all of it on this computer from now on. Other folders stay as they are."));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text));
    app.hit.add("downloadAll", 0, at);
    ui.painter().text(at.left_center(), Align2::LEFT_CENTER, text, font, t.accent_text);
    if resp.hovered() || resp.has_focus() {
        ui.painter().line_segment([pos2(at.min.x, at.max.y + 1.0), pos2(at.max.x, at.max.y + 1.0)], Stroke::new(1.0, t.accent_text));
    }
    if resp.clicked() && app.run("folder.downloadAll", json!({"id": left.folder})).is_ok() {
        let _ = app.run("ui.sync", json!({"account": left.account}));
    }
    at
}
