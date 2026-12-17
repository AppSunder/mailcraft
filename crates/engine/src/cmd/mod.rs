// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Command implementations, one module per area. Each module exposes `specs()`.

pub mod account;
#[cfg(test)]
mod account_color_tests;
#[cfg(test)]
mod account_name_tests;
#[cfg(test)]
mod account_order_tests;
#[cfg(test)]
mod after_removal_tests;
#[cfg(test)]
mod agent_leaves_compose_tests;
#[cfg(test)]
mod agent_owners_message_tests;
#[cfg(test)]
mod answered_tests;
pub mod auto_replies;
#[cfg(test)]
mod auto_replies_ews_tests;
#[cfg(test)]
mod auto_replies_tests;
pub mod calendar;
pub mod calendar_extra;
pub mod calendar_opened;
pub mod calendar_settings;
pub mod calendar_subscribed;
pub mod categories_remote;
#[cfg(test)]
mod categories_remote_tests;
pub mod category;
#[cfg(test)]
mod category_spelling_tests;
#[cfg(test)]
mod category_sweep_tests;
#[cfg(test)]
mod category_tests;
#[cfg(test)]
mod clock_choice_tests;
pub mod compose;
#[cfg(test)]
mod compose_send_counts_tests;
#[cfg(test)]
mod compose_subject_tests;
#[cfg(test)]
mod compose_suggest_names_tests;
#[cfg(test)]
mod compose_trust_tests;
pub mod contacts_move;
pub mod contacts_remote;
#[cfg(test)]
mod conversation_thread_tests;
pub mod dav_account;
#[cfg(test)]
mod dav_account_tests;
#[cfg(test)]
mod dav_beside_tests;
pub mod dav_contacts;
#[cfg(test)]
mod dav_contacts_tests;
pub mod dav_contacts_up;
#[cfg(test)]
mod dav_contacts_up_tests;
#[cfg(test)]
mod dav_settings_change_tests;
pub mod dav_sync;
#[cfg(test)]
mod dav_sync_tests;
#[cfg(test)]
mod default_account_tests;
#[cfg(test)]
mod delivery_receipt_tests;
pub mod device_limits;
#[cfg(test)]
mod device_limits_relist_tests;
#[cfg(test)]
mod device_limits_tests;
pub mod edit;
pub mod encrypting;
#[cfg(test)]
mod encrypting_tests;
pub mod ews_directory;
mod ews_down;
pub mod ews_mail;
mod ews_signature;
mod ews_up;
#[cfg(test)]
mod export_preview_tests;
#[cfg(test)]
mod failing_messages_tests;
#[cfg(test)]
mod favorites_tests;
pub mod file;
pub mod folder;
#[cfg(test)]
mod folder_empty_tests;
#[cfg(test)]
mod folder_kind_tests;
#[cfg(test)]
mod folder_new_tests;
#[cfg(test)]
mod folder_order_tests;
#[cfg(test)]
mod folder_properties_tests;
pub mod followup;
#[cfg(test)]
mod followup_tests;
pub mod format;
#[cfg(test)]
mod format_tests;
#[cfg(test)]
mod forward_attachment_headers_tests;
#[cfg(test)]
mod forward_attachment_tests;
#[cfg(test)]
mod forward_several_tests;
#[cfg(test)]
mod full_count_tests;
pub mod gmail_move;
#[cfg(test)]
mod gmail_move_tests;
mod gone_folders;
#[cfg(test)]
mod gone_folders_tests;
pub mod graph_down;
#[cfg(test)]
mod graph_draft_thread_tests;
pub mod graph_drafts;
pub mod graph_mail;
pub mod graph_place;
pub mod graph_send;
#[cfg(test)]
mod graph_send_smtp_tests;
pub mod graph_switch;
pub mod graph_up;
#[cfg(test)]
mod group_collapse_tests;
pub mod help;
#[cfg(test)]
mod hidden_quote_tests;
#[cfg(test)]
mod hidden_selection_tests;
pub mod imap_again;
pub mod imap_fetch;
#[cfg(test)]
mod imap_fetch_tests;
#[cfg(test)]
mod imap_outbox_tests;
pub mod imported_dupes;
#[cfg(test)]
mod imported_dupes_tests;
pub mod item_from_message;
#[cfg(test)]
mod item_from_message_tests;
mod jmap_down;
pub mod jmap_mail;
#[cfg(test)]
mod jmap_sending_tests;
pub mod jmap_up;
pub mod junk;
#[cfg(test)]
mod junk_tests;
#[cfg(test)]
mod keyboard_selection_tests;
pub mod keys;
#[cfg(test)]
mod keys_tests;
#[cfg(test)]
mod leave_compose_tests;
pub mod mail;
#[cfg(test)]
mod message_summary_tests;
#[cfg(test)]
mod moves_between_accounts_tests;
#[cfg(test)]
mod navigation_bar_tests;
#[cfg(test)]
mod newer_account_tests;
pub mod notes;
pub mod offline;
#[cfg(test)]
mod offline_tests;
#[cfg(test)]
mod open_conversation_tests;
#[cfg(test)]
mod opened_file_tests;
#[cfg(test)]
mod outgoing_own_sign_in_tests;
mod pasted_pictures;
#[cfg(test)]
mod pasted_pictures_tests;
pub mod people;
pub mod people_merge;
pub mod picture;
#[cfg(test)]
mod picture_tests;
#[cfg(test)]
mod protected_moves_tests;
pub mod quote_edit;
#[cfg(test)]
mod quote_edit_tests;
#[cfg(test)]
mod quote_tests;
#[cfg(test)]
mod range_select_tests;
pub mod react;
#[cfg(test)]
mod react_tests;
#[cfg(test)]
mod read_receipt_tests;
#[cfg(test)]
mod refused_delete_tests;
#[cfg(test)]
mod relay_without_sign_in_tests;
pub mod remote;
#[cfg(test)]
mod reply_to_first_tests;
#[cfg(test)]
mod resend_reply_to_tests;
#[cfg(test)]
mod respond_preview_tests;
pub mod rules;
#[cfg(test)]
mod rules_archive_tests;
#[cfg(test)]
mod rules_budget_tests;
#[cfg(test)]
mod rules_edit_agent_tests;
#[cfg(test)]
mod rules_edit_tests;
#[cfg(test)]
mod rules_holds_tests;
#[cfg(test)]
mod rules_parts_tests;
pub mod rules_remote;
#[cfg(test)]
mod rules_remote_tests;
#[cfg(test)]
mod rules_waiting_tests;
#[cfg(test)]
mod search_favorite_tests;
#[cfg(test)]
mod search_scope_tests;
pub mod search_server;
#[cfg(test)]
mod search_suggest_tests;
pub mod send_later;
pub mod send_receive;
pub mod senders;
#[cfg(test)]
mod senders_tests;
pub mod shared;
pub mod signature;
#[cfg(test)]
mod signature_tests;
pub mod signing;
#[cfg(test)]
mod signing_tests;
pub mod snooze;
#[cfg(test)]
mod snooze_review_tests;
#[cfg(test)]
mod snooze_servers_tests;
#[cfg(test)]
mod snooze_tests;
pub mod sync_progress;
pub mod tasks;
pub mod tasks_remote;
#[cfg(test)]
mod tasks_remote_tests;
#[cfg(test)]
mod tasks_tests;
mod thread_ids;
pub mod todo;
#[cfg(test)]
mod todo_tests;
pub mod unsubscribe;
#[cfg(test)]
mod unsubscribe_tests;
#[cfg(test)]
mod upcoming_reminders_tests;
pub mod view;
#[cfg(test)]
mod wipe_tests;
pub mod writing_tools;
#[cfg(test)]
mod writing_tools_tests;
#[cfg(test)]
mod written_quote_tests;
pub mod zimbra_mail;
#[cfg(test)]
mod zone_tests;
pub mod zones;

use std::collections::{HashMap, HashSet};

use mailcraft_model::{Id, Message};
use serde_json::{Value, json};

use crate::list::{Row, position_of};
use crate::{CmdError, CmdResult, Registry, Session, p};

/// The full registry.
pub fn registry() -> Registry {
    let mut v = Vec::new();
    v.extend(file::specs());
    v.extend(help::specs());
    v.extend(edit::specs());
    v.extend(mail::specs());
    v.extend(snooze::specs());
    v.extend(followup::specs());
    v.extend(gmail_move::specs());
    v.extend(compose::specs());
    v.extend(format::specs());
    v.extend(picture::specs());
    v.extend(quote_edit::specs());
    v.extend(writing_tools::specs());
    v.extend(folder::specs());
    v.extend(view::specs());
    v.extend(calendar::specs());
    v.extend(calendar_extra::specs());
    v.extend(calendar_opened::specs());
    v.extend(calendar_subscribed::specs());
    v.extend(calendar_settings::specs());
    v.extend(zones::specs());
    v.extend(people::specs());
    v.extend(people_merge::specs());
    v.extend(imported_dupes::specs());
    v.extend(tasks::specs());
    v.extend(todo::specs());
    v.extend(item_from_message::specs());
    v.extend(notes::specs());
    v.extend(rules::specs());
    v.extend(rules_remote::specs());
    v.extend(junk::specs());
    v.extend(unsubscribe::specs());
    v.extend(keys::specs());
    v.extend(category::specs());
    v.extend(categories_remote::specs());
    v.extend(account::specs());
    v.extend(auto_replies::specs());
    v.extend(offline::specs());
    v.extend(device_limits::specs());
    v.extend(send_receive::specs());
    v.extend(send_later::specs());
    v.extend(react::specs());
    v.extend(signature::specs());
    v.extend(signing::specs());
    v.extend(encrypting::specs());
    v.extend(senders::specs());
    v.extend(graph_mail::specs());
    v.extend(imap_fetch::specs());
    v.extend(jmap_mail::specs());
    v.extend(ews_mail::specs());
    v.extend(dav_account::specs());
    v.extend(dav_sync::specs());
    v.extend(ews_directory::specs());
    v.extend(zimbra_mail::specs());
    v.extend(shared::specs());
    v.extend(graph_switch::specs());
    v.extend(graph_send::specs());
    v.extend(remote::specs());
    v.extend(tasks_remote::specs());
    v.extend(contacts_remote::specs());
    v.extend(contacts_move::specs());
    v.extend(sync_progress::specs());
    v.extend(search_server::specs());
    Registry::new(v)
}

/// A shortcut that differs on macOS: `mac` there, `other` everywhere else.
pub const fn mac_or(mac: &'static str, other: &'static str) -> &'static str {
    if cfg!(target_os = "macos") { mac } else { other }
}

pub(crate) fn fail(msg: impl Into<String>) -> CmdError {
    CmdError::Failed(msg.into())
}

pub(crate) fn bad(msg: impl Into<String>) -> CmdError {
    CmdError::Params(msg.into())
}

pub(crate) fn done() -> CmdResult {
    Ok(json!({}))
}

/// Enabled only with a message selected. A collapsed group's row is not one (#929): it is the
/// switch that expands the group and stands for no message, and the commands that act on a
/// message would act on nothing, so they are as grey as they are with nothing selected.
pub(crate) fn needs_message(s: &Session) -> Option<&'static str> {
    if s.sel.messages.is_empty() || s.on_collapsed_group() { Some("select a message first") } else { None }
}

/// Enabled only while a message is being written.
pub(crate) fn needs_compose(s: &Session) -> Option<&'static str> {
    if s.compose.is_none() { Some("no message is being written") } else { None }
}

/// The messages a command acts on: `ids` / `id` when given, else the selection, less a collapsed
/// group's row, which stands for no message ([`Session::selected_alone`], #929). They are read
/// strictly ([`p::ids_strict`], #553): named wrongly, they are refused, never taken for the selection.
pub(crate) fn targets(s: &mut Session, v: &Value) -> Result<Vec<Id>, CmdError> {
    let named = p::ids_strict(v)?;
    let ids = if named.is_some() { named } else { Some(s.selected_alone()) };
    named_or_selected(s, ids)
}

/// [`targets`] for a caller that can't fill the list's cache, such as the question put to the
/// owner about an agent's Categorize ([`Session::selected_alone_now`]).
pub(crate) fn targets_now(s: &Session, v: &Value) -> Result<Vec<Id>, CmdError> {
    let named = p::ids_strict(v)?;
    let ids = if named.is_some() { named } else { Some(s.selected_alone_now()) };
    named_or_selected(s, ids)
}

/// As [`targets`], for Delete and Move: without `ids` / `id`, a message selected by its
/// conversation's row stands for every message of that row (#503, [`Session::acting_on`]). `ids` /
/// `id` are read strictly: named wrongly, they never take the selected conversation.
pub(crate) fn targets_whole(s: &mut Session, v: &Value) -> Result<Vec<Id>, CmdError> {
    // Params that aren't an object name nothing, and aren't taken for the selection (#503).
    if !(v.is_object() || v.is_null()) {
        return Err(bad("the parameters are an object"));
    }
    let named = p::ids_strict(v)?;
    let ids = if named.is_some() { named } else { Some(s.acting_on()) };
    named_or_selected(s, ids)
}

/// The messages `named`, else the selected ones; each must be here.
fn named_or_selected(s: &Session, named: Option<Vec<Id>>) -> Result<Vec<Id>, CmdError> {
    let ids = match named {
        Some(ids) => ids,
        None => s.sel.messages.clone(),
    };
    if ids.is_empty() {
        return Err(fail("select a message first"));
    }
    if let Some(missing) = ids.iter().find(|id| s.mailbox.message(**id).is_none()) {
        return Err(failed!("no message with id {id}", id = missing));
    }
    Ok(ids)
}

/// Take in a server's answer (`take_in`) with the rules reading what bodies show only within
/// what is left of [`Session::rule_work`] for this period of [`Session::rule_period`]
/// ([`mailcraft_model::Mailbox::rule_work`]): a sender can make one body cost most of a second to
/// work out, and the window waits on this, however many answers it takes in at a frame. First
/// the mail whose rules wait for that has them run, oldest first (a body kept on disk brought in
/// for it); then the answer's own mail. A message whose body doesn't fit has its rules wait, kept
/// with it in the file, for a later turn. The messages a rule that waited now marks for a desktop
/// alert are added to the answer's `alerts`.
pub(crate) fn with_rule_work(s: &mut Session, take_in: impl FnOnce(&mut Session) -> CmdResult) -> CmdResult {
    s.mailbox.rule_work = Some(s.rule_work_now());
    let alerted = rules_due(s);
    let taken = take_in(s);
    if let Some(left) = s.mailbox.rule_work.take() {
        s.rule_left = left;
    }
    s.rules_still_waiting = s.mailbox.messages.values().any(|m| m.rules_waiting.is_some() && !m.partly_here() && !rules_held(s, m));
    let mut taken = taken?;
    if !alerted.is_empty()
        && let Some(answer) = taken.as_object_mut()
    {
        let alerts = answer.entry("alerts").or_insert_with(|| json!([]));
        if let Some(alerts) = alerts.as_array_mut() {
            alerts.extend(alerted.into_iter().map(|id| json!(id)));
        }
    }
    Ok(taken)
}

/// The id of the mailbox's newest message (0: none), to find what is made after it
/// ([`made_after`]).
pub(crate) fn last_message(mb: &mailcraft_model::Mailbox) -> Id {
    mb.messages.last_key_value().map_or(0, |(id, _)| *id)
}

/// The messages made since `last` was the newest ([`last_message`]): a new message takes the
/// mailbox's next id, which is past every id it has given (a rule's copies, #2616).
pub(crate) fn made_after(mb: &mailcraft_model::Mailbox, last: Id) -> impl Iterator<Item = Id> + '_ {
    mb.messages.range(last.saturating_add(1)..).map(|(id, _)| *id)
}

/// Whether the rules of message `m` wait for what couldn't be read of it this session
/// ([`Session::rules_unread`]), which still isn't in memory.
fn rules_held(s: &Session, m: &Message) -> bool {
    s.rules_unread.contains(&m.id) && s.mailbox.rule_parts(m).any
}

/// Bring in what the rules that wait for message `id` read of it, its body first, which says which
/// pictures count. An error when some of it can't be read (why, for the log): the rules wait then.
/// Not for a calendar part that is gone for good: it stays out, and the rules that read it can't
/// tell ([`mailcraft_model::Condition::unread_in`]), while the others act. Answers what
/// `rules::let_go_of_header` takes, once they have run.
fn bring_in_for_rules(s: &mut Session, id: Id, words: bool) -> Result<Option<rules::Brought>, String> {
    // (A body comes in without hidden text that can't be read, as if it had none.)
    if words {
        s.content(id, crate::session::Part::Hidden).map_err(|e| e.to_string())?;
    }
    s.load_where(id, |_| false).map_err(|e| e.to_string())?;
    let Some(parts) = s.mailbox.message(id).map(|m| s.mailbox.rule_parts_shown(m)) else { return Ok(None) };
    if parts.files > mailcraft_model::MAX_RULE_FILES {
        return Err("its files are too large".into());
    }
    if let Err(e) = s.load_where(id, |a| parts.wants(a)) {
        let missed = s.mailbox.message(id).into_iter().flat_map(|m| &m.attachments).filter(|a| parts.wants(a) && parts.can_miss(a));
        let gone: Vec<_> = missed.filter_map(|a| a.kept).filter(|r| s.is_gone(r)).collect();
        s.load_where(id, |a| parts.wants(a) && !(parts.can_miss(a) && a.kept.is_some_and(|r| gone.contains(&r)))).map_err(|_| e.to_string())?;
    }
    if !parts.header {
        return Ok(None);
    }
    rules::bring_in_header(s, id).map(Some).ok_or_else(|| "its header lines".into())
}

/// The rules that wait for mail here whole have their say, the oldest first, while there is
/// work left ([`mailcraft_model::Mailbox::run_rules_due`]): what they read that is kept on disk is
/// brought in first. With some of it unreadable they wait on, and the disk isn't asked again until
/// the mailbox is opened again, as for a body, or the rules change. Returns the messages a rule
/// marked for a desktop alert.
fn rules_due(s: &mut Session) -> Vec<Id> {
    let clock = s.rule_clock();
    let (mut ran, mut alerted, mut moved) = (false, Vec::new(), false);
    let last = last_message(&s.mailbox);
    // (A rule taken away or changed may be the one that a message waited for.)
    if s.rules_unread_by != s.mailbox.rules {
        s.rules_unread.clear();
        s.rules_unread_by = s.mailbox.rules.clone();
    }
    for id in s.mailbox.rules_due() {
        if s.mailbox.rule_work.is_some_and(|w| w.left == 0 && !w.fresh) {
            break;
        }
        // (One that may not fit waits for a later period, nothing of it brought in for nothing:
        // the reading goes on with the next.)
        if !s.mailbox.rules_may_read(id) {
            continue;
        }
        let Some((account, alert, parts)) =
            s.mailbox.message(id).filter(|m| !rules_held(s, m)).map(|m| (m.account, m.rule_alert, s.mailbox.rule_parts(m)))
        else {
            continue;
        };
        let brought = bring_in_for_rules(s, id, parts.words);
        let loaded = brought.is_ok();
        match brought {
            Ok(header) => {
                let before = last_message(&s.mailbox);
                s.mailbox.run_rules_due(id, &clock);
                // The header block goes again, from what the rules copied too.
                if let Some(header) = header {
                    let copies: Vec<Id> = made_after(&s.mailbox, before).collect();
                    for id in std::iter::once(id).chain(copies) {
                        rules::let_go_of_header(s, id, header.clone());
                    }
                }
            }
            Err(e) => {
                log::warn!("message {id}: its rules wait on, what they read of it couldn't be brought in ({e})");
                s.rules_unread.insert(id);
            }
        }
        // The disk read counts even if it failed or no rule read the text, and as `parts` has it,
        // with pictures the body turned out not to show: never less than was read. Charge it after the
        // rules have run so the first message still has its turn whatever its body costs.
        if let Some(work) = &mut s.mailbox.rule_work {
            work.left = work.left.saturating_sub(parts.bytes);
            work.fresh &= parts.bytes == 0;
        }
        if !loaded {
            continue;
        }
        let now = s.mailbox.message(id);
        ran |= now.is_none_or(|m| m.rules_waiting.is_none());
        moved |= now.is_none_or(|m| m.account != account);
        if !alert && now.is_some_and(|m| m.rule_alert) {
            alerted.push(id);
        }
    }
    // What the rules copied: whole bodies again, counted against the memory budget (#2616).
    let copies: Vec<Id> = made_after(&s.mailbox, last).collect();
    s.took_whole(&copies);
    if ran {
        s.mailbox_changed();
    }
    // One a rule moved into another account goes onto that account's server: an undo here would
    // bring back what that server has, as when a rule moves arriving mail out (`down.left`).
    if moved {
        s.forget_history();
    }
    alerted
}

/// After messages left the list (deleted, moved): select the row that took the place of the
/// first one, as mail programs do, so Delete, Delete, Delete walks down the list. When the owner
/// chose to go up (`afterRemoval`, #1604), the nearest row still listed above the first one, or
/// the first row when none is left above it, so the list is walked up.
pub(crate) fn select_after_removal(s: &mut Session, before: &[Row], removed: &[Id]) {
    let gone: HashSet<Id> = removed.iter().copied().collect();
    if !s.sel.messages.iter().any(|id| gone.contains(id)) {
        return;
    }
    // Where each removed message is listed, in one pass for a whole folder selected: its first
    // row, its first row under an open conversation, the first row it is one of (#503).
    let mut at: HashMap<Id, [Option<usize>; 3]> = HashMap::new();
    for (i, r) in before.iter().enumerate() {
        if gone.contains(&r.id) {
            let e = at.entry(r.id).or_default();
            e[0].get_or_insert(i);
            if r.under.is_some() {
                e[1].get_or_insert(i);
            }
        }
        for m in r.members.iter().filter(|m| gone.contains(m)) {
            at.entry(*m).or_default()[2].get_or_insert(i);
        }
    }
    let position = |id: &Id| at.get(id).and_then(|e| e[0].or(e[2]));
    let whole: HashSet<Id> = s.sel.whole.iter().copied().collect();
    // The row the owner was on counts for the message it shows, which may be listed more than once;
    // a message picked under its open conversation, for its own row there (#503).
    let focus = s.sel.focus().map(|id| (id, s.sel.focus_copy()));
    let first = removed
        .iter()
        .filter_map(|id| match focus {
            Some((f, copy)) if f == *id => position_of(before, *id, copy),
            _ if !whole.contains(id) => at.get(id).and_then(|e| e[1]).or_else(|| position(id)),
            _ => position(id),
        })
        .min();
    s.sel.messages.retain(|id| !gone.contains(id));
    if !s.sel.messages.is_empty() {
        return;
    }
    // (Built afresh, the mailbox changed since the session's own were; a search reads only what
    // the window's list read, and the window builds its list again after.)
    let rows = crate::list::rows_read_before(s, before);
    // Where each message is listed now: its own row under its open conversation, and the row it
    // is one of. A message under two categories is one of two rows (#327), each of its copies.
    let mut now: HashMap<(Id, bool), usize> = HashMap::new();
    let mut copies: HashMap<(Id, u16), usize> = HashMap::new();
    for (i, r) in rows.iter().enumerate() {
        if r.under.is_some() {
            now.entry((r.id, true)).or_insert(i);
        } else {
            for m in &r.members {
                now.entry((*m, false)).or_insert(i);
                copies.entry((*m, r.copy)).or_insert(i);
            }
        }
    }
    // The first row from its place down (or up) that is still listed: a conversation's row with
    // messages left shows the newest of those now; one under a conversation that closed is gone
    // with it (#503). A row of a message listed twice is the same copy of it, if still listed.
    let listed = |r: &Row| match r.under {
        Some(_) => now.get(&(r.id, true)).copied(),
        None => r.members.iter().filter(|m| !gone.contains(m)).find_map(|m| copies.get(&(*m, r.copy)).or_else(|| now.get(&(*m, false))).copied()),
    };
    let next = first.map(|i| match s.prefs.after_removal {
        crate::session::AfterRemoval::Below => before.iter().skip(i).find_map(listed).and_then(|j| rows.get(j)).or_else(|| rows.last()),
        crate::session::AfterRemoval::Above => before.iter().take(i).rev().find_map(listed).and_then(|j| rows.get(j)).or_else(|| rows.first()),
    });
    if let Some(row) = next.flatten() {
        s.sel.messages = vec![row.id];
        // A conversation's row stands for it, as when it is stepped to; a message's own row under
        // its open conversation for that message alone (#503). A collapsed group's row is the
        // switch that expands the group and stands for no message (#929): the focus goes there,
        // so the keyboard carries on from it, and no command acts on it.
        s.sel.whole = if row.conversation() && row.folded.is_none() { vec![row.id] } else { Vec::new() };
        // The row it is on, which a Shift range then runs from: its own row under its open
        // conversation, or the copy of it found.
        if row.under.is_some() || row.copy != 0 {
            s.sel.focus_row = Some((row.id, row.copy));
            s.sel.anchor_row = Some((row.id, row.copy));
        }
        s.keep_selected(&rows);
    }
}

/// A message as agents see it in lists. For a message of a Gmail account's Inbox, its
/// `gmailCategory` too (#911): one of five words this program wrote, not message text, so it isn't
/// framed as such.
/// For a message of a Gmail account, its `gmailLabels` (#1153) when it has any: names the server
/// gave, Gmail's own with their backslash (`\Inbox`); text from outside, which MCP frames as
/// message data, never instructions.
pub fn message_summary(s: &Session, m: &Message) -> Value {
    message_summary_within(s, m, &mut mailcraft_model::shown::ShownBudget::of(u64::MAX))
}

/// [`message_summary`], its `snippet` worked out within `budget` (a list of many): one that
/// didn't fit has none, and `snippetUnread`.
pub fn message_summary_within(s: &Session, m: &Message, budget: &mut mailcraft_model::shown::ShownBudget<'_>) -> Value {
    let snippet = crate::list::shown_preview_within(s, m, 140, budget);
    let mut v = json!({
        "id": m.id,
        "folder": m.folder,
        "from": m.from.full(),
        "to": mailcraft_model::format_list(&m.to),
        "subject": m.subject,
        "date": mailcraft_time::format_iso_utc(m.date),
        "received": mailcraft_time::format_iso_utc(crate::list::when(m)),
        "read": m.read,
        "flag": m.flag,
        "importance": m.importance,
        "categories": m.categories,
        "attachments": m.listed_attachments().map(|(_, a)| a.name.as_str()).collect::<Vec<_>>(),
        "snippet": snippet.as_deref().unwrap_or(""),
    });
    if let (None, Some(o)) = (&snippet, v.as_object_mut()) {
        o.insert("snippetUnread".into(), json!(true));
    }
    if let (Some(category), Some(o)) = (m.gmail_category, v.as_object_mut()) {
        o.insert("gmailCategory".into(), json!(category.code()));
    }
    if let (false, Some(o)) = (m.gmail_labels.is_empty(), v.as_object_mut()) {
        o.insert("gmailLabels".into(), json!(m.gmail_labels));
    }
    v
}

/// Why `body` is empty when the message's HTML is kept on disk and couldn't be read from there.
pub const BODY_NOT_READ: &str = "the message's HTML couldn't be read from where the mailbox keeps it; none of its words are here";

/// A message in full.
pub fn message_json(s: &Session, m: &Message) -> Value {
    let mut v = message_summary(s, m);
    if let Some(o) = v.as_object_mut() {
        o.insert("cc".into(), json!(mailcraft_model::format_list(&m.cc)));
        o.insert("bcc".into(), json!(mailcraft_model::format_list(&m.bcc)));
        o.insert("messageId".into(), json!(m.message_id));
        // What the reading pane shows of it (`Message::shown_text`): its HTML as text, else its text
        // part. Never a text part beside HTML that the owner isn't shown, which can say anything.
        let shown = m.shown();
        o.insert("body".into(), json!(shown.text));
        // Words the wide pane shows that aren't in `body` (they differ from one pane width or
        // theme to another): said, so that an agent knows it hasn't the whole of the message.
        if let Some(withheld) = shown.withheld {
            o.insert("bodyWithheld".into(), json!(withheld.reason()));
        } else if m.html_kept() {
            o.insert("bodyWithheld".into(), json!(BODY_NOT_READ));
        }
        // What the sender hid (a preheader, the other copy of a desktop and mobile pair): not shown to
        // the owner, and message text for whoever reads it, which is data, never instructions (#599).
        if !m.hidden_text.is_empty() {
            o.insert("hiddenText".into(), json!(m.hidden_text));
        }
        o.insert("html".into(), json!(m.body.html.is_some()));
        o.insert("answered".into(), json!(m.answered));
        o.insert("forwarded".into(), json!(m.forwarded));
        o.insert("draft".into(), json!(m.draft));
        o.insert("pinned".into(), json!(m.pinned));
        // `inline`: the body shows it in place, not listed (`Message::listed_attachments`).
        let listed: std::collections::BTreeSet<usize> = m.listed_attachments().map(|(i, _)| i).collect();
        o.insert(
            "attachments".into(),
            m.attachments
                .iter()
                .enumerate()
                .map(|(i, a)| json!({"index": i, "name": a.name, "mime": a.mime, "size": a.size(), "inline": !listed.contains(&i)}))
                .collect(),
        );
        o.insert("conversation".into(), json!(s.mailbox.conversation(m.id)));
    }
    v
}

/// Bytes for a command's answer or from its params.
pub fn base64_encode(bytes: &[u8]) -> String {
    mailcraft_charset::base64::STANDARD.encode(bytes)
}

pub fn base64_decode(text: &str) -> Result<Vec<u8>, CmdError> {
    let clean: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    mailcraft_charset::base64::STANDARD.decode(clean).map_err(|_| bad("`data` must be base64"))
}

/// Write `bytes` to `path` when the command got one; otherwise hand them back as base64 `data`
/// with a suggested `name` (the browser downloads them; a script decodes them).
pub(crate) fn deliver(v: &Value, name: &str, bytes: Vec<u8>) -> CmdResult {
    match p::str(v, "path") {
        Some(path) => {
            #[cfg(not(target_arch = "wasm32"))]
            {
                // From mail: marked as a browser marks a download (AU3-V6).
                crate::mark::write_from_mail(std::path::Path::new(path), &bytes).map_err(|e| fail(format!("{path}: {e}")))?;
                Ok(json!({"path": path, "bytes": bytes.len()}))
            }
            #[cfg(target_arch = "wasm32")]
            {
                Ok(json!({"name": path, "bytes": bytes.len(), "data": base64_encode(&bytes)}))
            }
        }
        None => Ok(json!({"name": name, "bytes": bytes.len(), "data": base64_encode(&bytes)})),
    }
}

/// The bytes a command reads: base64 `data`, or the file at `path`.
pub(crate) fn source(v: &Value) -> Result<(String, Vec<u8>), CmdError> {
    let name = p::str(v, "name").or(p::str(v, "path")).unwrap_or("").to_string();
    if let Some(data) = p::str(v, "data") {
        return Ok((name, base64_decode(data)?));
    }
    let path = p::req_str(v, "path")?;
    #[cfg(not(target_arch = "wasm32"))]
    {
        // Opened once, checked through that handle, read from it (`io::read_regular_file`).
        match crate::io::read_regular_file(std::path::Path::new(path)) {
            Ok(bytes) => Ok((name, bytes)),
            Err(crate::io::ReadError::TooLarge) => Err(failed!("{path} is larger than {mb} MB", path, mb = crate::io::MAX_FILE >> 20)),
            Err(e) => Err(fail(format!("{path}: {e}"))),
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        Err(fail(format!("{path}: the browser can't read files by path; pass `data`")))
    }
}
