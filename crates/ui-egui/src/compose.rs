// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Writing a message: recipients, subject, attachments and the body, in place of the reading pane.

use egui::{Align2, Rect, Sense, Stroke, Ui, pos2, vec2};
use mailcraft_engine::ComposeMode;
use serde_json::json;

use crate::theme::{Tokens, paint_clipped, regular};
use crate::{MailApp, icons};

#[cfg(test)]
mod align_tests;
#[cfg(test)]
mod attachment_tests;
pub(crate) mod editor;
#[cfg(test)]
mod font_tests;
#[cfg(test)]
mod forwarded_logo_tests;
pub(crate) mod from_list;
#[cfg(test)]
mod from_list_tests;
mod picture_size;
#[cfg(test)]
mod picture_tests;
#[cfg(test)]
mod several_tests;
#[cfg(test)]
mod signature_room_tests;
#[cfg(test)]
mod tests;

const MIN_LABEL_WIDTH: f32 = 62.0;

fn header_id(compose: u64, field: &str) -> egui::Id {
    egui::Id::unique("mailcraft-compose-header").with((compose, field))
}

/// The draft's single-line field with the keyboard, if any.
pub(crate) fn focused_header(ctx: &egui::Context, compose: u64) -> Option<egui::Id> {
    let focus = ctx.memory(|m| m.focused())?;
    ["to", "cc", "bcc", "replyTo", "subject"].iter().any(|key| header_id(compose, key) == focus).then_some(focus)
}

/// The Subject line. The text is the same single-line editor as To and Cc, shown so its galley
/// is available for spelling. Its id is [`header_id`], so the ribbon acts on it while it has the
/// keyboard. To and Cc stay on [`recipient_field`].
fn subject_field(app: &mut MailApp, ui: &mut Ui, label: &str, text: &str, label_width: f32) {
    let at = line(ui, label, label_width);
    let id = header_id(app.session.compose_id().unwrap_or_default(), "subject");
    let mut buf = text.to_string();
    let edit = line_edit(&mut buf, id, "", at.width());
    // `Ui::put` is this scope with the text centred in the line. `show` keeps that and yields the galley.
    let out = ui
        .scope_builder(egui::UiBuilder::new().max_rect(at).layout(egui::Layout::centered_and_justified(egui::Direction::TopDown)), |ui| edit.show(ui))
        .inner;
    let replaced = crate::spelling_subject::decorate(app, ui, &out, &buf);
    if !replaced && out.response.changed() {
        let _ = app.execute("compose.set", json!({"subject": buf}));
    }
}

/// A labelled line, with the rule under it; where its text goes.
fn line(ui: &mut Ui, label: &str, label_width: f32) -> Rect {
    let t = Tokens::get(ui.ctx());
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    let end = r.max.x - 12.0;
    let start = (r.min.x + 16.0 + label_width).min(end);
    paint_clipped(ui.painter(), pos2(r.min.x + 16.0, r.center().y), (start - r.min.x - 24.0).max(0.0), label, regular(12.0), t.text_dim);
    ui.painter().line_segment([pos2(r.min.x + 16.0, r.max.y), pos2(r.max.x - 12.0, r.max.y)], Stroke::new(1.0, t.border));
    Rect::from_min_max(pos2(start, r.min.y + 3.0), pos2(end, r.max.y - 3.0))
}

/// The text of a labelled line, `width` wide.
fn line_edit<'t>(text: &'t mut String, id: egui::Id, hint: &str, width: f32) -> egui::TextEdit<'t> {
    egui::TextEdit::singleline(text)
        .id(id)
        .frame(egui::Frame::NONE)
        .hint_text(hint)
        .font(regular(13.0))
        .align(egui::Align2::LEFT_CENTER)
        .desired_width(width)
}

/// What takes the place of the name being typed on a line of recipients when the suggestion
/// `who` is taken: the name and the address, then `; ` for the next one; after a space, unless it
/// is the line's `first`.
/// The name takes at most this much of a suggestion's row; more is cut with an ellipsis.
const SUGGESTED_NAME_WIDTH: f32 = 240.0;

/// A suggestion's row: the name, then the address at the far side. Both stay on one line. egui's
/// own `content(..).description(..)` lets the name be the part that shrinks, so a long address
/// squeezed it to a letter per line (#2352). Here the address is the part that shrinks, and it is
/// cut with an ellipsis; a finite maximum width is what makes egui truncate rather than wrap.
pub(crate) fn suggestion_row(insert: String, who: mailcraft_engine::cmd::compose::Suggestion) -> egui::Suggestion {
    use egui::{Atom, AtomExt as _, RichText};
    let address = Atom::from(RichText::new(who.email).weak()).atom_shrink(true).atom_max_size(vec2(100_000.0, f32::INFINITY));
    let row = egui::Suggestion::new(insert);
    if who.name.is_empty() {
        return row.content(address);
    }
    let name = Atom::from(who.name).atom_max_size(vec2(SUGGESTED_NAME_WIDTH, f32::INFINITY));
    row.content((name, Atom::grow(), address))
}

pub(crate) fn completed(first: bool, who: &mailcraft_engine::cmd::compose::Suggestion) -> String {
    let name: String = who.name.chars().filter(|c| !c.is_control() && !"\"<>".contains(*c)).collect();
    let name = name.trim();
    let written = if name.is_empty() || name.eq_ignore_ascii_case(&who.email) {
        who.email.clone()
    } else if name.contains([',', ';']) {
        format!("\"{name}\" <{}>", who.email)
    } else {
        format!("{name} <{}>", who.email)
    };
    let gap = if first { "" } else { " " };
    format!("{gap}{written}; ")
}

/// A line of recipients (a message's To, Cc and Bcc, a meeting's attendees), `edit`, given the
/// id `id`: as a name is typed in it, egui's list under it suggests who it could be (contacts,
/// then whoever mail was exchanged with). The arrow keys choose; Enter, Tab or a click takes one,
/// and the keyboard stays in the line, after it; Escape closes the list until something else is
/// typed. `offer`: whether anything is suggested now.
pub(crate) fn recipient_line(
    ui: &mut Ui,
    s: &mailcraft_engine::Session,
    id: egui::Id,
    edit: egui::TextEdit<'_>,
    offer: bool,
) -> egui::CompletionOutput {
    let ctx = ui.ctx().clone();
    let shown = id.with("suggestions_shown");
    // The line keeps Tab while the list shows, for the list (below); Shift+Tab still goes back.
    if ctx.data(|d| d.get_temp::<bool>(shown)).unwrap_or(false)
        && ctx.memory(|m| m.has_focus(id))
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, egui::Key::Tab))
    {
        ctx.memory_mut(|m| m.move_focus(egui::FocusDirection::Previous));
    }
    let filter = edit.get_event_filter();
    let mut out = egui::CompletionPopup::new(id).word_boundary(|c| c == ';' || c == ',').align(egui::RectAlign::BOTTOM_START).show(ui, edit, |q| {
        let typed = q.word.trim_start();
        if !offer || typed.trim().is_empty() {
            return Vec::new();
        }
        suggestions(&ctx, s, id, typed).into_iter().map(|who| suggestion_row(completed(q.is_at_start(), &who), who)).collect()
    });
    // The line keeps the keyboard on Escape and Tab while the list is open, for the list, and only
    // then. egui's list asks for it as the list was in the pass before, a pass late both ways: an
    // Escape right after the list came up would go to the window as well, and a Tab right after it
    // closed would be nobody's. (egui changes the filter only of a line that had the keyboard in
    // the pass before.)
    out.text_edit.response.response = crate::text_menu::field(out.text_edit.response.response);
    let open = out.is_open;
    ctx.memory_mut(|m| m.set_focus_lock_filter(id, egui::EventFilter { tab: filter.tab || open, escape: filter.escape || open, ..filter }));
    ctx.data_mut(|d| d.insert_temp(shown, out.is_open));
    out
}

/// The recipients suggested for `typed` on the line `id`. They are asked for again only when what is
/// typed or the mailbox changes ([`Session::rev`], [`Session::openings`]): a line with the
/// keyboard is drawn at least twice a second (its cursor blinks), and asking reads the whole
/// mailbox.
///
/// [`Session::rev`]: mailcraft_engine::Session::rev
/// [`Session::openings`]: mailcraft_engine::Session::openings
fn suggestions(ctx: &egui::Context, s: &mailcraft_engine::Session, id: egui::Id, typed: &str) -> Vec<mailcraft_engine::cmd::compose::Suggestion> {
    type Asked = ((String, u64, u64), Vec<mailcraft_engine::cmd::compose::Suggestion>);
    let kept = id.with("suggestions");
    let asking = (typed.to_string(), s.rev(), s.openings());
    if let Some((at, found)) = ctx.data(|d| d.get_temp::<Asked>(kept))
        && at == asking
    {
        return found;
    }
    let found = mailcraft_engine::cmd::compose::suggest(s, typed, 6);
    ctx.data_mut(|d| d.insert_temp::<Asked>(kept, (asking, found.clone())));
    found
}

/// A recipient line, with the recipient suggestions under it ([`recipient_line`]).
fn recipient_field(app: &mut MailApp, ui: &mut Ui, key: &str, label: &str, text: &str, label_width: f32, focus: bool) {
    let id = header_id(app.session.compose_id().unwrap_or_default(), key);
    let at = line(ui, label, label_width);
    let mut buf = text.to_string();
    let edit = line_edit(&mut buf, id, tl!("Names or addresses, separated by ;"), at.width());
    let layout = egui::Layout::centered_and_justified(egui::Direction::TopDown);
    // Nothing is suggested while a dialog is open (Check Names' choice): one list of people at a
    // time.
    let offer = app.dialog.is_none();
    let out = ui.scope_builder(egui::UiBuilder::new().max_rect(at).layout(layout), |ui| recipient_line(ui, &app.session, id, edit, offer)).inner;
    if focus {
        out.text_edit.response.request_focus();
    }
    // (A suggestion taken changes the text after the line has said whether it changed.)
    if out.accepted.is_some() || out.text_edit.response.changed() {
        let _ = app.execute("compose.set", json!({ key: buf }));
    }
}

/// What the window shows of the message being written besides its body (copied out of the
/// session once a frame, so the commands it runs can change the message meanwhile).
struct Shown {
    id: u64,
    mode: ComposeMode,
    dirty: bool,
    draft: bool,
    account: u64,
    /// The account's sender address it is from (#797); empty for its own.
    from: String,
    to: String,
    cc: String,
    bcc: String,
    reply_to: String,
    subject: String,
    /// Each attachment's name, as it is written to a file (a forward carries the sender's), and size.
    attachments: Vec<(String, String)>,
    quote: bool,
    /// What it will be at Send (#30 R16a): signed with the key named, unsigned (`Ok(None)`), or
    /// to be signed and it can't be yet (why).
    signing: Result<Option<String>, &'static str>,
    /// Delay Delivery: not sent before this time.
    send_at: Option<i64>,
}

impl Shown {
    fn of(app: &MailApp) -> Option<Shown> {
        let c = app.session.compose.as_ref()?;
        Some(Shown {
            id: c.id,
            mode: c.mode,
            send_at: c.send_at,
            dirty: c.dirty,
            draft: c.draft.is_some(),
            account: c.account,
            from: c.from.clone(),
            to: c.to.clone(),
            cc: c.cc.clone(),
            bcc: c.bcc.clone(),
            reply_to: c.reply_to.clone(),
            subject: c.subject.clone(),
            attachments: c
                .attachments
                .iter()
                .map(|a| (mailcraft_engine::opening::file_name(&a.name), mailcraft_model::size_label_in(crate::i18n::current(), a.size() as u64)))
                .collect(),
            quote: c.quote.is_some(),
            signing: mailcraft_engine::cmd::signing::will_sign(&app.session, c)
                .map(|key| key.as_ref().map(mailcraft_model::signing::SigningKey::shown)),
        })
    }
}

/// The message being written in the reading pane.
pub fn show(app: &mut MailApp, ui: &mut Ui) {
    show_in(app, ui, None, true);
}

/// The current message being written: in the reading pane, or in the window of its own numbered
/// `window` (#286), which has its own way to close (and nothing to pop out of). `keyboard`: it may
/// take the keyboard when it has just opened and nothing has it (not one that opened behind the
/// owner's window).
pub(crate) fn show_in(app: &mut MailApp, ui: &mut Ui, window: Option<u64>, keyboard: bool) {
    let t = Tokens::get(ui.ctx());
    let Some(c) = Shown::of(app) else { return };
    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);

    if let Some(warning) = app.session.compose.as_ref().map(|c| c.signature_file_warning.clone()).filter(|w| !w.is_empty()) {
        ui.colored_label(t.orange, warning);
    }
    if app.session.compose.as_ref().is_some_and(|c| c.names_left_out) {
        // (Learnt from what the message opened to: no picture of it is an agent's, `issue_screenshots`.)
        app.decrypted_drawn = Some(app.epoch);
        ui.colored_label(
            t.orange,
            tl!(
                "The message you are answering names people only inside its encryption, in Cc or Reply-To. They were not added to your reply: add them yourself if it should go to them."
            ),
        );
    }
    if app.session.compose.as_ref().is_some_and(|c| c.format == mailcraft_engine::BodyFormat::Plain && c.has_pictures()) {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(t.orange, tl!("Pictures are not included in plain-text messages. Switch to HTML to include them."));
            if ui.button(tl!("Switch to HTML")).clicked() {
                let _ = app.run("compose.formatHtml", json!({}));
            }
        });
    }

    // In the reading pane, what this is and the actions; a window of its own has them in its
    // ribbon, and Send beside the lines, as a message's window has it (#286).
    if window.is_none() {
        action_bar(app, ui, &c, window);
    }
    // A message that just opened has the keyboard: To for a new one, the body for a reply. Not
    // while a dialog is over it: what is typed would go under the dialog, and the keyboard goes
    // back to what had it when the dialog closes (#406).
    let fresh = keyboard && !c.dirty && ui.memory(|m| m.focused().is_none() && m.allows_interaction(ui.layer_id()));

    let requested_to = keyboard
        && ui.memory(|memory| memory.allows_interaction(ui.layer_id()))
        && app.recipient_focus_wanted == app.session.compose_id()
        && app.recipient_focus_wanted.is_some();
    if requested_to {
        app.recipient_focus_wanted = None;
    }
    let focus_to = c.to.is_empty() && (fresh || requested_to);

    if window.is_some() {
        ui.horizontal_top(|ui| {
            send_beside(app, ui);
            ui.vertical(|ui| header(app, ui, &c, focus_to));
        });
    } else {
        header(app, ui, &c, focus_to);
    }

    signing_line(app, ui, &c);
    encryption_line(app, ui);

    // Attachments, with separate targets to open and remove each one.
    if !c.attachments.is_empty() {
        egui::Frame::NONE.inner_margin(egui::Margin { left: 16, right: 12, top: 6, bottom: 6 }).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                for (i, (name, size)) in c.attachments.iter().enumerate() {
                    attachment_chip(app, ui, &t, c.id, i, name, size);
                }
            });
        });
        let r = ui.available_rect_before_wrap();
        ui.painter().line_segment([pos2(r.min.x + 16.0, r.min.y), pos2(r.max.x - 12.0, r.min.y)], Stroke::new(1.0, t.border));
    }

    picture_size::show(app, ui);

    if app.session.enabled("compose.removeForwardHeaders") {
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            if ui.button(tl!("Remove Forwarded Headers")).clicked() {
                let _ = app.execute("compose.removeForwardHeaders", json!({"compose": c.id}));
            }
        });
    }

    // The body takes what is left: the owner's text, and under it the original of a reply or
    // forward in HTML, as the reading pane shows it.
    egui::ScrollArea::vertical().auto_shrink([false, false]).id_salt("compose_body").show(ui, |ui| {
        egui::Frame::NONE.inner_margin(egui::Margin { left: 16, right: 16, top: 10, bottom: 16 }).show(ui, |ui| {
            let below = c.quote || editor::unedited_html_signature(app).is_some();
            // Room to write above what comes under the text; but a signature laid out in the text
            // already ends it, and the original follows it as it goes out: room there would be
            // blank lines under a short signature that the message doesn't have.
            let room = if editor::signature_in_text(app) && c.quote {
                0.0
            } else if below {
                8.0 * 19.0
            } else {
                (ui.available_height() - 26.0).max(8.0 * 19.0)
            };
            editor::show(app, ui, room, fresh && !focus_to);
            signature(app, ui);
            if c.quote {
                ui.add_space(8.0);
                quote_links(app, ui);
                // The original senses the pointer over all of the view it is drawn in: kept to
                // below where it begins, so that it doesn't lie over the owner's text and take a
                // click meant for it (the body then never got the keyboard back, #158).
                let top = ui.cursor().min.y;
                let below = Rect::everything_below(top);
                ui.scope(|ui| {
                    ui.set_clip_rect(ui.clip_rect().intersect(below));
                    crate::reading::show_quote(app, ui);
                });
                app.hit.add("composeQuote", 0, Rect::from_min_max(pos2(ui.min_rect().min.x, top), pos2(ui.min_rect().max.x, ui.cursor().min.y)));
            }
        });
    });
}

/// What the message will be at Send, shown before it (#30 R16a): Digitally signed, with which
/// key and in which form, or why it can't be yet, with a way to choose the key. Nothing for a
/// message that goes unsigned.
fn signing_line(app: &mut MailApp, ui: &mut Ui, c: &Shown) {
    let t = Tokens::get(ui.ctx());
    let (text, problem) = match &c.signing {
        Ok(None) => return,
        Ok(Some(key)) => (crate::i18n::fmt(tl!("Digitally signed at Send with {key} (clear-signed)"), &[("key", key)]), false),
        // (The line itself opens Digital Signatures: it says so, rather than where else it is.)
        Err(why) if *why == mailcraft_engine::cmd::signing::NO_KEY => {
            (tl!("Click here to choose the certificate or key to sign with, or turn Sign off").to_string(), true)
        }
        Err(why) => (crate::i18n::t(why).to_string(), true),
    };
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    let icon = Rect::from_center_size(pos2(r.min.x + 24.0, r.center().y), vec2(16.0, 16.0));
    icons::paint(ui.painter(), icon, "digitalSign", if problem { t.red } else { t.icon }, t.accent);
    let resp = ui.interact(r, ui.scope_id().with("compose_signing"), Sense::click());
    // Read out as what it says, a button that opens Digital Signatures.
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &text));
    let colour = if problem { t.red } else { t.text_dim };
    paint_clipped(ui.painter(), pos2(r.min.x + 40.0, r.center().y), (r.width() - 52.0).max(0.0), &text, regular(12.0), colour);
    if resp.on_hover_text(tl!("Digital Signatures")).clicked() {
        let _ = app.run("ui.dialog", json!({"name": "digitalSignatures", "account": c.account}));
    }
    ui.painter().line_segment([pos2(r.min.x + 16.0, r.max.y), pos2(r.max.x - 12.0, r.max.y)], Stroke::new(1.0, t.border));
}

/// What Encrypt will do to the message at Send, shown before it (#30 R16a): Encrypted, to how many
/// and in which form, or why it can't be; nothing for a message that goes as it is.
fn encryption_line(app: &mut MailApp, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let will = crate::encryption::shown(app);
    let mut line = will.as_ref().and_then(crate::encryption::words);
    // What became of the draft last saved (#30 part 7): kept Encrypted, or on this computer only.
    if let Some(note) = crate::encryption::draft_note(app) {
        line = Some(match line {
            Some((text, problem)) => (format!("{text} · {note}"), problem),
            None => (note, false),
        });
    }
    let Some((text, problem)) = line else { return };
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    let icon = Rect::from_center_size(pos2(r.min.x + 24.0, r.center().y), vec2(16.0, 16.0));
    icons::paint(ui.painter(), icon, "lock", if problem { t.red } else { t.icon }, t.accent);
    let colour = if problem { t.red } else { t.text_dim };
    paint_clipped(ui.painter(), pos2(r.min.x + 40.0, r.center().y), (r.width() - 52.0).max(0.0), &text, regular(12.0), colour);
    // (The whole line on hover, as a long one is cut short; and read out, CodeRabbit on #1116.)
    let resp = ui.interact(r, ui.scope_id().with("compose_encrypting"), Sense::hover());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &text));
    resp.on_hover_text(format!("{}: {text}", tl!("Encrypt")));
    ui.painter().line_segment([pos2(r.min.x + 16.0, r.max.y), pos2(r.max.x - 12.0, r.max.y)], Stroke::new(1.0, t.border));
}

/// Above the original a reply or forward in HTML carries: Edit original makes it text of the
/// message, to be cut, copied and deleted in part as any other, and Remove original leaves it
/// out (#1006). Undo puts it back either way.
fn quote_links(app: &mut MailApp, ui: &mut Ui) {
    let (edit, remove) = ui
        .horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(16.0, 0.0);
            let edit = ui.link(tl!("Edit original")).on_hover_text(tl!(
                "Makes the original part of your text, so that you can cut, copy and delete any of it. Undo puts it back as it was."
            ));
            let remove = ui.link(tl!("Remove original")).on_hover_text(tl!("Leaves the original out of your message. Undo puts it back."));
            (edit, remove)
        })
        .inner;
    app.hit.add("composeEditQuote", 0, edit.rect);
    app.hit.add("composeRemoveQuote", 0, remove.rect);
    ui.add_space(6.0);
    if edit.clicked()
        && let Ok(answer) = app.run("compose.editQuote", json!({}))
    {
        let n = answer["picturesLeftOut"].as_u64().unwrap_or(0);
        if n > 0 {
            app.status(tln!(
                n,
                "{n} picture of the original couldn't be put in your text (from the web, or too large).",
                "{n} pictures of the original couldn't be put in your text (from the web, or too large)."
            ));
        }
    }
    if remove.clicked() {
        let _ = app.run("compose.removeQuote", json!({}));
    }
}

fn attachment_chip(app: &mut MailApp, ui: &mut Ui, t: &Tokens, compose: u64, index: usize, name: &str, size: &str) {
    let command = crate::attachment_open::OPEN_DRAFT;
    let can_open = app.enabled(command);
    let download = app.services.open_file.is_none();
    let label = format!("{name}  ({size})");
    let w = ui.ctx().fonts_mut(|f| f.layout_no_wrap(label.clone(), regular(12.0), t.text).size().x).min(260.0);
    let (rect, _) = ui.allocate_exact_size(vec2(w + 52.0, 26.0), Sense::hover());
    let x = Rect::from_center_size(pos2(rect.max.x - 12.0, rect.center().y), vec2(18.0, 18.0));
    let main = Rect::from_min_max(rect.min, pos2(x.min.x, rect.max.y));
    let id = ui.scope_id().with(("draftAttachment", compose, index));
    let file = ui.interact(main, id, if can_open { Sense::click() } else { Sense::hover() });
    let remove = ui.interact(x, id.with("remove"), Sense::click());
    app.hit.add("draftAttachment", index as u64, main);
    app.hit.add("draftAttachmentRemove", index as u64, x);

    ui.painter().rect(rect, 5.0, t.panel, Stroke::new(1.0, t.border), egui::StrokeKind::Inside);
    if can_open {
        crate::widgets::bg(ui, main.shrink(1.0), &file, file.has_focus(), t);
    }
    icons::paint(ui.painter(), Rect::from_center_size(pos2(rect.min.x + 13.0, rect.center().y), vec2(16.0, 16.0)), "attach", t.icon, t.accent);
    paint_clipped(ui.painter(), pos2(rect.min.x + 26.0, rect.center().y), w, &label, regular(12.0), t.text);
    crate::widgets::bg(ui, x, &remove, remove.has_focus(), t);
    icons::paint(ui.painter(), x.shrink(4.0), "close", t.text_dim, t.accent);
    remove.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tl!("Remove Attachment")));
    if remove.on_hover_text(tl!("Remove")).clicked() {
        let _ = app.execute("compose.removeAttachment", json!({"compose": compose, "index": index}));
    }

    let hint = if !can_open {
        tl!("Attachments can't be opened here.")
    } else if download {
        tl!("Double-click to download {name}")
    } else {
        tl!("Double-click to open {name}")
    };
    let file = file.on_hover_text(crate::i18n::fmt(hint, &[("name", name)]));
    file.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, can_open, &label));
    let params = || json!({"compose": compose, "index": index});
    let pointer_clicked = file.clicked_by(egui::PointerButton::Primary);
    if pointer_clicked {
        file.request_focus();
    }
    // `clicked` also includes keyboard and accessibility activation, which don't need two clicks.
    if can_open && (file.double_clicked() || (file.clicked() && !pointer_clicked)) {
        let _ = app.run(command, params());
    }
    if can_open {
        file.context_menu(|ui| {
            if download {
                crate::widgets::mi(ui, app, "Download", command, params());
            } else {
                crate::widgets::mi(ui, app, "Open", command, params());
            }
        });
    }
}

/// What the message is and its actions, over its lines in the reading pane. The actions use
/// icons when their labels don't fit, and the status can have a line below them.
fn action_bar(app: &mut MailApp, ui: &mut Ui, c: &Shown, window: Option<u64>) {
    use crate::widgets::{icon_button, icon_text_button, icon_text_width, primary_button, primary_button_width};

    const ACTION_ICON: f32 = 16.0;
    const WINDOW_ICON: f32 = 14.0;
    const GAP: f32 = 6.0;
    let t = Tokens::get(ui.ctx());
    let title = match c.mode {
        ComposeMode::New => tl!("New message"),
        ComposeMode::Reply => tl!("Reply"),
        ComposeMode::ReplyAll => tl!("Reply all"),
        ComposeMode::Forward => tl!("Forward"),
        ComposeMode::Draft => tl!("Draft"),
    };
    let state = if c.dirty {
        tl!("Not saved")
    } else if c.draft {
        tl!("Saved to Drafts")
    } else {
        ""
    };
    let status = if state.is_empty() { title.to_string() } else { format!("{title}  {state}") };
    // Delay Delivery is on: said beside the rest, where it can be seen before Send is pressed.
    let status = match c.send_at.filter(|at| *at > app.session.now()) {
        Some(at) => format!("{status}  {}", crate::i18n::fmt(tl!("Delayed until {when}"), &[("when", &crate::send_later::label(app, at))])),
        None => status,
    };
    let tools = [
        ("attach", tl!("Attach"), "ui.attach", true),
        ("saveDraft", tl!("Save draft"), "compose.saveDraft", c.dirty || !c.draft),
        ("discard", tl!("Discard"), "compose.discard", true),
    ];
    let send = tl!("Send");
    let bar = egui::Frame::NONE.inner_margin(egui::Margin::symmetric(12, 9)).show(ui, |ui| {
        let room = ui.available_width();
        ui.set_min_width(room);
        ui.spacing_mut().item_spacing = vec2(GAP, 4.0);
        let send_width = primary_button_width(ui, send) + 10.0 + 8.0 + GAP;
        let status_width = ui.painter().layout_no_wrap(status.clone(), regular(11.5), t.text_dim).size().x;
        let right_width = status_width + GAP + if window.is_none() { 2.0 * (WINDOW_ICON + 8.0 + GAP) } else { 0.0 };
        let recent_width = if app.services.recent_attachments.is_some() { crate::recent_attachments::ARROW + 8.0 + GAP } else { 0.0 };
        let labeled_width = tools.iter().map(|(_, label, _, _)| icon_text_width(ui, label) + GAP).sum::<f32>() + recent_width;
        let labeled = send_width + labeled_width + right_width <= room;
        let stacked = send_width + tools.len() as f32 * (ACTION_ICON + 8.0 + GAP) + recent_width + right_width > room;

        let actions = |app: &mut MailApp, ui: &mut Ui| {
            let shortcut = crate::widgets::shortcut_text(app, "compose.send");
            if primary_button(ui, send, true).on_hover_text(format!("{send} ({shortcut})")).clicked() {
                let _ = app.run("compose.send", json!({}));
            }
            crate::send_later::arrow(ui, app);
            for (icon, label, command, enabled) in tools {
                let button = if labeled { icon_text_button(ui, icon, label, enabled) } else { icon_button(ui, icon, label, ACTION_ICON, enabled) };
                button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
                if enabled && button.clicked() {
                    let _ = app.run(command, json!({}));
                }
                if command == "ui.attach" && app.services.recent_attachments.is_some() {
                    crate::recent_attachments::arrow(ui, app);
                }
            }
        };
        let details = |app: &mut MailApp, ui: &mut Ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if window.is_none() {
                    if icon_button(ui, "close", tl!("Close"), WINDOW_ICON, true).clicked() {
                        let _ = app.run("compose.close", json!({}));
                    }
                    let pop = icon_button(ui, "popOut", tl!("Pop Out"), WINDOW_ICON, true);
                    app.hit.add("composePopOut", 0, pop.rect);
                    if pop.clicked() {
                        let _ = app.run("compose.popOut", json!({}));
                    }
                }
                ui.add(egui::Label::new(egui::RichText::new(&status).font(regular(11.5)).color(t.text_dim)).truncate()).on_hover_text(&status);
            });
        };
        if stacked {
            ui.horizontal_wrapped(|ui| actions(app, ui));
            ui.horizontal(|ui| details(app, ui));
        } else {
            ui.horizontal(|ui| {
                actions(app, ui);
                details(app, ui);
            });
        }
    });
    let r = bar.response.rect;
    ui.painter().line_segment([pos2(r.min.x, r.max.y), pos2(r.max.x, r.max.y)], Stroke::new(1.0, t.border));
}

/// Send, beside the lines of a message in a window of its own, as tall as To and Cc.
fn send_beside(app: &mut MailApp, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let label = tl!("Send");
    let (slot, _) = ui.allocate_exact_size(vec2(84.0, 84.0), Sense::hover());
    let r = Rect::from_min_size(slot.min + vec2(12.0, 8.0), vec2(64.0, 68.0));
    let resp = ui.interact(r, ui.scope_id().with("compose_send_beside"), Sense::click());
    app.hit.add("composeSend", 0, r);
    let fill = if resp.hovered() { t.accent_text } else { t.accent };
    ui.painter().rect_filled(r, 6.0, fill);
    icons::paint(ui.painter(), Rect::from_center_size(pos2(r.center().x, r.min.y + 24.0), vec2(20.0, 20.0)), "send", t.on_accent, t.on_accent);
    ui.painter().text(pos2(r.center().x, r.max.y - 16.0), Align2::CENTER_CENTER, label, crate::theme::medium(12.5), t.on_accent);
    let sc = crate::widgets::shortcut_text(app, "compose.send");
    let resp = resp.on_hover_text(format!("{label} ({sc})"));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
    if resp.clicked() {
        let _ = app.run("compose.send", json!({}));
    }
}

/// The lines of the message: From (when there is a choice), To, Cc, Bcc, Reply to and Subject.
fn header(app: &mut MailApp, ui: &mut Ui, c: &Shown, focus_to: bool) {
    // Ribbon tabs and menus are tools for the text being edited. Clicking through them should
    // leave the field and its selection in place until the chosen action runs.
    let ctx = ui.ctx().clone();
    let keeps_focus = ctx.input(|i| i.pointer.interact_pos()).is_some_and(|pos| app.hit.contains(&["ribbonBand", "ribbonTab", "ribbonPopup"], pos));
    let was = ctx.options(|o| o.input_options.surrender_focus_on);
    if keeps_focus {
        ctx.options_mut(|o| o.input_options.surrender_focus_on = egui::SurrenderFocusOn::Never);
    }
    header_fields(app, ui, c, focus_to);
    if keeps_focus {
        ctx.options_mut(|o| o.input_options.surrender_focus_on = was);
    }
}

fn header_fields(app: &mut MailApp, ui: &mut Ui, c: &Shown, focus_to: bool) {
    let t = Tokens::get(ui.ctx());
    let [from, to, cc, bcc, reply_to, subject] = [tl!("From"), tl!("To"), tl!("Cc"), tl!("Bcc"), tl!("Reply to"), tl!("Subject")];
    // In a narrow pane the translated labels yield space to the address fields.
    let label_limit = ((ui.available_width() - 28.0) / 2.0).max(0.0);
    let label_width = [from, to, cc, bcc, reply_to, subject]
        .into_iter()
        .map(|label| ui.painter().layout_no_wrap(label.to_owned(), regular(12.0), t.text_dim).size().x + 8.0)
        .fold(MIN_LABEL_WIDTH, f32::max)
        .min(label_limit);
    // From, when there is a choice: another account, or another address of one (#797).
    let choice = from_list::has_choice(&app.session.mailbox);
    if choice {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
        paint_clipped(ui.painter(), pos2(r.min.x + 16.0, r.center().y), (label_width - 8.0).max(0.0), from, regular(12.0), t.text_dim);
        let current = from_list::current(&app.session.mailbox, c.account, &c.from);
        let end = r.max.x - 12.0;
        let pick = Rect::from_min_max(pos2((r.min.x + 16.0 + label_width).min(end), r.min.y + 4.0), pos2(end, r.max.y - 4.0));
        app.hit.add("composeFrom", 0, pick);
        let resp = ui.interact(pick, ui.scope_id().with("compose_from"), Sense::click());
        if resp.hovered() {
            ui.painter().rect_filled(pick.expand2(vec2(4.0, 0.0)), 4.0, t.hover);
        }
        paint_clipped(ui.painter(), pos2(pick.min.x, pick.center().y), pick.width(), &format!("{current} ▾"), regular(13.0), t.text);
        // (In the order of the folder pane, #702; an account's other addresses under its own.)
        let choices = from_list::choices(&app.session.mailbox);
        let opening = !egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&resp));
        egui::Popup::menu(&resp).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
            let out = egui::ScrollArea::vertical().max_height(320.0).show(ui, |ui| {
                for choice in choices {
                    let current = from_list::is_current(&choice, c.account, &c.from);
                    let item = ui
                        .horizontal(|ui| {
                            if !choice.from.is_empty() {
                                ui.add_space(14.0);
                            }
                            ui.selectable_label(current, &choice.label)
                        })
                        .inner;
                    if opening && current {
                        item.scroll_to_me_animation(Some(egui::Align::Center), egui::style::ScrollAnimation::none());
                    }
                    if item.clicked() {
                        let _ = app.execute("compose.set", json!({"account": choice.account, "from": choice.from}));
                        ui.close();
                    }
                }
            });
            app.hit.add("composeFromMenu", 0, out.inner_rect);
        });
        ui.painter().line_segment([pos2(r.min.x + 16.0, r.max.y), pos2(r.max.x - 12.0, r.max.y)], Stroke::new(1.0, t.border));
    }
    // Cc and Bcc are shown when asked for (Options › Show Fields), when the message has such
    // recipients, or while the line is edited.
    let compose = app.session.compose_id().unwrap_or_default();
    let show_cc = app.ui.show_cc || !c.cc.is_empty() || ui.memory(|m| m.has_focus(header_id(compose, "cc")));
    let show_bcc = app.ui.show_bcc || !c.bcc.is_empty() || ui.memory(|m| m.has_focus(header_id(compose, "bcc")));
    for (key, label, text, show) in [("to", to, &c.to, true), ("cc", cc, &c.cc, show_cc), ("bcc", bcc, &c.bcc, show_bcc)] {
        if !show {
            continue;
        }
        recipient_field(app, ui, key, label, text, label_width, key == "to" && focus_to);
    }
    // Shown once Direct Replies To sets it, and if the owner empties it while editing it.
    if !c.reply_to.is_empty() || ui.memory(|m| m.has_focus(header_id(compose, "replyTo"))) {
        recipient_field(app, ui, "replyTo", reply_to, &c.reply_to, label_width, false);
    }
    subject_field(app, ui, subject, &c.subject, label_width);
}

/// An HTML signature as it goes out, under the owner's text in place of its simpler copy
/// ([`editor::html_signature`]): read-only, its pictures on the web not fetched, with a way to
/// edit it as text instead, and back while that copy is unedited.
fn signature(app: &mut MailApp, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    let Some(html) = editor::unedited_html_signature(app).map(str::to_string) else { return };
    let parts = app.session.compose.as_ref().and_then(|c| c.signature.as_ref()).map(|s| s.parts.clone()).unwrap_or_default();
    if editor::html_signature(app).is_none() {
        let back = ui
            .link(tl!("Show signature as it is sent"))
            .on_hover_text(tl!("Shows the signature as it was designed again, as long as its text is unchanged"));
        app.hit.add("composeSignatureAsHtml", 0, back.rect);
        if back.clicked() {
            let _ = app.run("compose.signatureAsText", json!({"value": false}));
        }
        return;
    }
    // The last few signatures shown (one a window being written; at least one for each window
    // open, so that none misses every frame), under one key: not one entry in
    // egui's memory for every signature ever shown.
    type Kept = Vec<(egui::Id, std::sync::Arc<mailcraft_model::Message>)>;
    const KEPT: usize = 4;
    let key = egui::Id::unique("mailcraft-compose-signature");
    let part_ids: Vec<_> = parts.iter().map(|p| (&p.content_id, std::sync::Arc::as_ptr(&p.data))).collect();
    let this = egui::Id::unique((&html, part_ids));
    let known = ctx.data(|d| d.get_temp::<Kept>(key)).unwrap_or_default();
    let message = match known.iter().find(|(of, _)| *of == this) {
        Some((_, m)) => m.clone(),
        None => {
            // As it is sent: cleaned.
            let m = std::sync::Arc::new(crate::signatures::html_message_with_parts(&html, &parts));
            let mut known = known;
            if known.len() >= KEPT.max(app.windows.len().saturating_add(2)) {
                known.remove(0);
            }
            known.push((this, m.clone()));
            ctx.data_mut(|d| d.insert_temp(key, known));
            m
        }
    };
    let top = ui.cursor().min.y;
    // Kept to below where it begins, as the quote is, so that it takes no click meant for the text.
    let below = Rect::everything_below(top);
    ui.scope(|ui| {
        ui.set_clip_rect(ui.clip_rect().intersect(below));
        crate::reading::show_plain_view(app, ui, &message, crate::reading::Place::Preview);
    });
    let shown = Rect::from_min_max(pos2(ui.min_rect().min.x, top), pos2(ui.min_rect().max.x, ui.cursor().min.y));
    app.hit.add("composeSignature", 0, shown);
    // From a linked file it is read again for each message: edits made here would be lost.
    let from_file = app.session.compose.as_ref().is_some_and(|c| {
        c.signature_file_warning.is_empty() && c.signature.as_ref().is_some_and(|s| crate::signature_files::setting_for_name(app, &s.name).enabled)
    });
    if from_file {
        return;
    }
    let edit = ui
        .link(tl!("Edit signature as text"))
        .on_hover_text(tl!("The signature is then sent as the simpler text shown here, not as it was designed"));
    app.hit.add("composeSignatureAsText", 0, edit.rect);
    if edit.clicked() {
        let _ = app.run("compose.signatureAsText", json!({"value": true}));
    }
}

#[cfg(test)]
#[path = "recipient_suggest_tests.rs"]
mod recipient_suggest_tests;
