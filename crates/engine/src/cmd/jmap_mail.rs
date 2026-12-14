// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An account kept in step over JMAP (RFC 8620, RFC 8621), M6.
//!
//! As for IMAP and Microsoft Graph, the engine never talks to a server: [`jmap_mail_request`]
//! (`sync.jmapRequest`) says what a run should send up and read, a host that can reach the server does it
//! (`mailcraft_jmap::sync_mail`, over `fetch` in the browser), and [`apply_jmap_mail`]
//! (`sync.applyJmap`) takes in what it brought back, piece by piece. The same goes for messages
//! fetched whole: [`jmap_fetch_request`] (`sync.jmapFetchRequest`) and [`apply_jmap_fetch`]
//! (`sync.applyJmapFetch`). All four are the host's side of a synchronisation, never an agent's.
//!
//! **Up first, then down.** A run takes up the changes of messages made here since the server
//! last said ([`super::jmap_up`]: marks, moves between the server's mailboxes, deletions for good),
//! sends what waits in the account's Outbox ([`super::graph_send`], as a Microsoft account's is
//! sent), then lists the server's mailboxes and reads a window of each, its newest messages. What
//! became of the changes and of the mail sent comes back with the run, in a piece of its own or
//! with the listing, and is taken in before anything read. The changes of folders (a rename, a
//! move, a deletion) and what is written in a draft don't go up yet
//! ([`mailcraft_model::Mailbox::folder_stays_on_server`]).
//!
//! **What comes back is hostile** (a host may hand over anything): every list and string of a
//! result is held to a size before it is taken in, ids are held to the JMAP alphabet (RFC 8620
//! §1.2), and what only a Graph delta says is passed over (see [`super::jmap_down`]). A result cut
//! that way removes nothing, as a run that went wrong removes nothing.
//!
//! **Taking in** goes the way of a Graph run, by server id, with the same pieces: the listing
//! makes and updates the folders ([`super::graph_mail`]); each window is a page of a folder's
//! messages ([`super::graph_down::take_page`]), and a window that holds all of its mailbox is
//! a complete listing of it ([`mailcraft_model::sync::MessagePage::afresh`]); at the end of a run
//! that went well, what the complete windows of that run left out is gone ([`jmap_down::sweep`]).
//! A mark the server changed comes down, but for one changed here since the server last said
//! (three ways, as for Graph; a flag by its `$flagged` bit alone, since the server keeps no due
//! date and no "complete": [`super::graph_down`]). A folder whose mailbox the server no longer lists goes with its
//! mail, but not a standard folder, nor one holding mail only this computer has
//! ([`jmap_down::keep_what_is_only_here`]).
//!
//! **Calendars** (#1072) are read with a run, after the contacts, when the server offers them: a month
//! back and a year ahead, every quarter of an hour at the most ([`CALENDARS_EVERY`]). They are taken in
//! as a Microsoft account's are (`sync.applyCalendars`, `sync.applyEvents`), and only ever read: every
//! calendar of a JMAP account can only be read here, and none is where an event made without saying
//! where goes ([`super::remote::server_calendar`]).

use std::collections::HashSet;

use mailcraft_model::contact_sync::ContactChangeKind;
use mailcraft_model::sync::{
    GraphFetchResult, JmapCalendarsRequest, JmapContactPlace, JmapContactsRequest, JmapFetchRequest, JmapMailRequest, JmapMailResult, JmapOutcome,
    JmapScope, MAX_JMAP_WINDOW, SendOutcome, SyncPhase,
};
use mailcraft_model::{AccountKind, FolderKind, Id, JmapServer, Mailbox};
use serde_json::{Value, json};

use super::graph_down::{self, Down};
use super::graph_mail::{self, Taken};
use super::jmap_down;
use super::jmap_up::{self, Became, MAX_JMAP_CHANGES, Told};
use super::sync_progress::{self, Piece};
use super::{bad, fail};
use crate::{CmdError, CmdResult, CommandSpec, Session, p};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("sync.jmapRequest", "Send/Receive with JMAP", "Send / Receive", request)
            .pure()
            .params(r#"{"account"?: number, "light"?: bool (the Inbox and the folder on screen only), "background"?: bool} — for an account kept in step over JMAP: answers what a host should read there"#)
            .when(has_jmap_account),
        CommandSpec::new("sync.applyJmap", "Apply Send/Receive with JMAP", "Send / Receive", apply).pure().params(r#"{"result": JmapMailResult}"#),
        CommandSpec::new("sync.jmapFetchRequest", "Download JMAP Messages in Full", "Send / Receive", fetch_request)
            .pure()
            .params(r#"{"account"?: number, "message"?: number (one message, at once), "most"?: number (default 10)} — answers which messages of an account kept in step over JMAP a host should fetch whole: the one asked for, or the next ones in the background (the Inbox's newest that aren't here whole, within the account's Download messages in full)"#)
            .when(has_jmap_account),
        CommandSpec::new("sync.applyJmapFetch", "Apply Downloaded JMAP Messages", "Send / Receive", apply_fetch)
            .pure()
            .params(r#"{"result": GraphFetchResult}"#),
    ]
}

fn has_jmap_account(s: &Session) -> Option<&'static str> {
    if s.mailbox.accounts.iter().any(|a| a.kind == AccountKind::Jmap) { None } else { Some("no account is kept in step over JMAP") }
}

/// The JMAP account a command names, or the first there is.
fn named_account(s: &Session, v: &Value) -> Result<Id, CmdError> {
    p::id(v, "account")
        .or_else(|| s.mailbox.accounts.iter().find(|a| a.kind == AccountKind::Jmap).map(|a| a.id))
        .ok_or_else(|| fail("no account is kept in step over JMAP"))
}

/// The account `account` and its server, when it is a JMAP account whose session address may be
/// used ([`JmapServer::check_session`]: a mailbox file can say anything).
fn jmap_account(mb: &Mailbox, account: Id) -> Result<(&mailcraft_model::Account, &JmapServer), CmdError> {
    let a = mb.account(account).ok_or_else(|| failed!("no account with id {id}", id = account))?;
    if a.kind != AccountKind::Jmap {
        return Err(failed!("{name} isn't kept in step over JMAP", name = a.name));
    }
    let server = a.jmap.as_ref().filter(|server| server.problem().is_none());
    let server = server.ok_or_else(|| failed!("{name} has no JMAP server address that can be used", name = a.name))?;
    Ok((a, server))
}

/// How many of a mailbox's newest messages a run reads: the owner's Messages to download per
/// folder, from 1 to [`MAX_JMAP_WINDOW`] (0, "all", is the most there is).
fn window_of(s: &Session) -> u32 {
    match s.prefs.sync_limit {
        0 => MAX_JMAP_WINDOW,
        n => n.min(MAX_JMAP_WINDOW),
    }
}

/// What a JMAP run of `account` should do. The host adds the secret (a password, or a bearer
/// token), which is never here.
///
/// - **Changes.** What was done to the account's messages here since the server last said, in a
///   run of any scope: [`MAX_JMAP_CHANGES`] at the most, the rest with the next run.
/// - **Sends.** What waits in the account's Outbox and isn't held, each message whole.
/// - **Drafts.** Those saved here that a server which stores every message encrypted is to keep
///   ([`super::jmap_drafts`]).
/// - **Scope.** `light`: the Inbox and the folder on screen, for a run nobody waits on;
///   otherwise every mailbox ([`JmapScope::All`]).
/// - **The listing** of the server's mailboxes comes with a run that reads every mailbox, with
///   the first run of the account (none of its folders is the server's yet), and with any run
///   after a listing that was cut short.
/// - **Known.** For each mailbox read, the server ids of the messages here that the server last
///   said lie there, the newest first and no more than a window: those come with their marks
///   alone, the others whole.
pub fn jmap_mail_request(s: &Session, account: Id, light: bool) -> Result<JmapMailRequest, CmdError> {
    let (a, server) = jmap_account(&s.mailbox, account)?;
    let mb = &s.mailbox;
    let listed = mb.folders.iter().any(|f| f.account == account && f.server.is_some());
    let server_id = |folder: Id| mb.folder(folder).filter(|f| f.account == account).and_then(|f| f.server.as_ref()).map(|server| server.id.clone());
    let inbox = mb.folder_of_kind(account, FolderKind::Inbox).and_then(server_id);
    let scope = if light {
        // (The Inbox is read anyway.)
        let on_screen = server_id(s.view.folder).filter(|id| Some(id) != inbox.as_ref());
        JmapScope::Light { also: on_screen.into_iter().collect() }
    } else {
        JmapScope::All
    };
    let read: Option<Vec<String>> = match &scope {
        JmapScope::Light { also } => Some(inbox.iter().chain(also).cloned().collect()),
        JmapScope::All => None,
    };
    let window = window_of(s);
    Ok(JmapMailRequest {
        account,
        email: a.email.clone(),
        session: server.session.clone(),
        bearer: server.bearer,
        window,
        list_folders: !light || !listed || s.graph_listed_short.contains(&account),
        scope,
        known: jmap_down::known(mb, account, read.as_deref(), usize::try_from(window).unwrap_or(usize::MAX)),
        changes: jmap_up::changes(mb, account, MAX_JMAP_CHANGES).0,
        sends: super::graph_send::sends(s, account),
        drafts: super::jmap_drafts::waiting(s, account),
        encrypted: a.encrypted_bodies,
        // The thread ids of mail listed before they were asked for, in a run of every mailbox (#795).
        threads: if light { Vec::new() } else { super::thread_ids::to_ask(mb, account) },
        contacts: Some(contacts_request(s, account)?),
        calendars: calendars_request(s, account),
        ..Default::default()
    })
}

/// How often a JMAP account's calendars are read, at the most (seconds).
pub const CALENDARS_EVERY: i64 = 900;

/// The calendars part of a JMAP run of `account` (#1072), when it is due: never read in this session,
/// or last read [`CALENDARS_EVERY`] ago. The stretch is the one a Microsoft account's calendar is read
/// for (a month back, a year ahead), and an event with no zone of its own is read in the zone the
/// calendar is shown in.
fn calendars_request(s: &Session, account: Id) -> Option<JmapCalendarsRequest> {
    use crate::sync_driver::calendar::{WIDE_AHEAD, WIDE_BEHIND};
    let now = s.now();
    let due = s.jmap_calendars_read.get(&account).is_none_or(|read| now.saturating_sub(*read) >= CALENDARS_EVERY || *read > now);
    due.then(|| JmapCalendarsRequest { from: now.saturating_sub(WIDE_BEHIND), to: now.saturating_add(WIDE_AHEAD), zone: s.zone().id() })
}

/// How long a new contact whose answer was lost waits for a read to say whether it was made (seconds).
const UNCONFIRMED_FOR: i64 = 86_400;

/// The contacts part of a JMAP run of `account` (#1068, #1076): the changes due to go up, and for
/// each owner of the account's contacts folders where they were read up to. JMAP keeps one state
/// for all of an account's cards, so an owner's folders are read from it only when every one of
/// them was read up to the same; otherwise they are read whole.
fn contacts_request(s: &Session, account: Id) -> Result<JmapContactsRequest, CmdError> {
    let mut places: Vec<JmapContactPlace> = Vec::new();
    for f in s.mailbox.contact_folders.iter().filter(|f| f.account == account) {
        match places.iter_mut().find(|p| p.owner == f.owner) {
            Some(place) => {
                if place.state != f.delta {
                    place.state.clear();
                }
                place.books.push(f.remote.clone());
            }
            None => places.push(JmapContactPlace { owner: f.owner.clone(), state: f.delta.clone(), books: vec![f.remote.clone()] }),
        }
        // A new contact that may have been made, its answer lost: only a whole read says whether
        // it was (changes may not show it), before it goes up again.
        let unsure = s.mailbox.contact_changes.iter().any(|c| c.folder == f.id && c.kind == ContactChangeKind::Create && c.unconfirmed != 0);
        if unsure && let Some(place) = places.iter_mut().find(|p| p.owner == f.owner) {
            place.state.clear();
        }
    }
    Ok(JmapContactsRequest { ops: super::contacts_remote::contact_upload(s, account)?.ops, places })
}

fn request(s: &mut Session, v: &Value) -> CmdResult {
    let account = named_account(s, v)?;
    super::graph_send::hold_kept_encrypted(s, account);
    super::graph_send::hold_until_agreed(s, account);
    // What goes up for a message is the same at every run (`graph_send::date_undated`).
    let now = s.now();
    super::graph_send::date_undated(&mut s.mailbox, account, now);
    let mut request = jmap_mail_request(s, account, p::bool(v, "light").unwrap_or(false))?;
    // A run begins: what one that never came to its end read is no part of it, and neither is
    // what such a run was refused (it would be said at this run's end as if it were its own).
    // Only this account's lines: an Exchange push beside this run keeps its own.
    s.jmap_read.remove(&account);
    s.jmap_said.remove(&account);
    s.jmap_keys_new.remove(&account);
    s.jmap_noted.remove(&account);
    request.background = p::bool(v, "background").unwrap_or(false);
    serde_json::to_value(request).map_err(|e| fail(e.to_string()))
}

/// Which messages of `account` a host should fetch whole: `message` at once (the owner opened it,
/// or is replying to it), else the next `most` in the background: of the Inbox's newest, those
/// that aren't here whole, within the account's Download messages in full ([`jmap_down::fetch_queue`]).
pub fn jmap_fetch_request(s: &Session, account: Id, message: Option<Id>, most: usize) -> Result<JmapFetchRequest, CmdError> {
    let (a, server) = jmap_account(&s.mailbox, account)?;
    let ids = match message {
        Some(id) => {
            let m = s
                .mailbox
                .message(id)
                .filter(|m| m.account == account)
                .ok_or_else(|| failed!("no message with id {id} in {name}", id, name = a.name))?;
            m.server
                .as_ref()
                .filter(|server| (graph_down::still_to_fetch(&s.mailbox, m) || s.asked_for_save(id)) && jmap_down::is_id(&server.id))
                .map(|server| vec![server.id.clone()])
                .unwrap_or_default()
        }
        None => jmap_down::fetch_queue(&s.mailbox, account, most.clamp(1, 100), &s.graph_unfetchable),
    };
    Ok(JmapFetchRequest {
        account,
        email: a.email.clone(),
        session: server.session.clone(),
        bearer: server.bearer,
        ids,
        background: message.is_none(),
    })
}

fn fetch_request(s: &mut Session, v: &Value) -> CmdResult {
    let account = named_account(s, v)?;
    let most = p::id(v, "most").and_then(|n| usize::try_from(n).ok()).unwrap_or(10);
    serde_json::to_value(jmap_fetch_request(s, account, p::id(v, "message"), most)?).map_err(|e| fail(e.to_string()))
}

fn apply(s: &mut Session, v: &Value) -> CmdResult {
    let result: JmapMailResult =
        serde_json::from_value(v.get("result").cloned().ok_or_else(|| bad("`result` is required"))?).map_err(|e| bad(format!("`result`: {e}")))?;
    apply_jmap_mail(s, result)
}

fn apply_fetch(s: &mut Session, v: &Value) -> CmdResult {
    let result: GraphFetchResult =
        serde_json::from_value(v.get("result").cloned().ok_or_else(|| bad("`result` is required"))?).map_err(|e| bad(format!("`result`: {e}")))?;
    apply_jmap_fetch(s, result)
}

/// The account a result is for, when it may take it in: a JMAP account, the one the run was for,
/// and at the server the run read when the result says which (`session`). (An answer for another
/// account, the mailbox having been replaced while the run was under way, would tie this one's
/// folders to a stranger's server; so would an answer from the server an account named before its
/// session address was changed.)
fn receiving(mb: &Mailbox, account: Id, email: &str, session: &str) -> Result<String, CmdError> {
    let a = mb.account(account).ok_or_else(|| failed!("no account with id {id}", id = account))?;
    if a.kind != AccountKind::Jmap {
        return Err(failed!("{name} isn't kept in step over JMAP", name = a.name));
    }
    if !email.is_empty() && !a.email.trim().eq_ignore_ascii_case(email.trim()) {
        return Err(failed!("this Send/Receive was for another account, not for {name}", name = a.name));
    }
    if !session.is_empty() && a.jmap.as_ref().map(|server| server.session.trim()) != Some(session.trim()) {
        return Err(failed!("this Send/Receive was for the server {name} named before", name = a.name));
    }
    Ok(a.name.clone())
}

/// Take in a piece of what a JMAP run brought back (pieces come in the order the run made them,
/// each whole in itself): what became of the changes and of the mail sent, the listing, then the
/// windows, and at the end of a run that went well, the messages that complete windows left out
/// are removed. Not an undo step: the server is the source of truth, but for what was changed here
/// since it last said. The undo history stays: undoing a change that reached the server is another
/// change, which the next run sends ([`crate::undo`]).
///
/// A change the server made is settled; one it refused is put back to how the server has it and
/// said once, here in `errors` and in the status at the run's end ([`jmap_up::change_done`]). A
/// message that went leaves the Outbox; one that didn't, or may have, is held there with what
/// happened ([`super::graph_send::send_done`]).
///
/// The piece is held to sizes first ([`jmap_down::bounded`]); a piece that had to be cut, a run
/// that went wrong, was stopped, or follows a listing that was cut short, removes nothing.
///
/// Answers what it changed, with the keys a Graph run's answer has (`pushed` changes the server
/// made, `sent` messages; `added`, `updated` and `removed` folders; `new`, `changed`, `gone` and
/// `removedMessages` messages; `errors`, `busyFor`, `complete`, `summary`), `authRefused` when the server turned the secret down, and at
/// the end of a run `refused`, how many lines its pieces said of what the server wouldn't do (a
/// run that went well otherwise still has those to show).
pub fn apply_jmap_mail(s: &mut Session, result: JmapMailResult) -> CmdResult {
    let mut taken = apply_jmap_news(s, result);
    let said = super::snooze::after(s);
    super::snooze::tell(&mut taken, said);
    taken
}

fn apply_jmap_news(s: &mut Session, result: JmapMailResult) -> CmdResult {
    let account = result.account;
    let name = receiving(&s.mailbox, account, &result.email, &result.session)?;
    let result = jmap_down::bounded(result);
    // What its server says it stores (#1520), before any of its mail is taken in.
    let encrypted_before = s.mailbox.account(account).is_some_and(|a| a.encrypted_bodies);
    if let Some(encrypted) = result.encrypted_bodies
        && let Some(a) = s.mailbox.account_mut(account).ok().filter(|a| a.encrypted_bodies != encrypted)
    {
        // (Once it said so, what is sent waits for the owner's yes when it no longer does, #1523.)
        (a.encrypted_bodies, a.encrypted_ended) = (encrypted, !encrypted);
        super::graph_send::hold_until_agreed(s, account);
        s.mailbox_changed();
    }
    let mut taken = Taken::default();
    let mut down = Down::of_run(s, account);
    // What became of the changes: the marks before the moves, since a move may give a message a
    // new id, by which an answer about its marks would no longer find it.
    let mut told = Told::default();
    let mut waits_changed = false;
    let moves_last =
        |moves: bool| result.changes.iter().filter(move |done| matches!(done.change, mailcraft_model::sync::JmapChange::Move { .. }) == moves);
    for done in moves_last(false).chain(moves_last(true)) {
        match jmap_up::change_done(&mut s.mailbox, account, done, &mut told) {
            Became::Made => taken.pushed += 1,
            Became::PutBack => taken.updated += 1,
            Became::Waits => {
                waits_changed = true;
                continue;
            }
            Became::Nothing => continue,
        }
        // A message's server id may be new, or the message back: where each is, is looked at afresh.
        if !matches!(done.outcome, JmapOutcome::Done { ref id } if id.is_empty()) {
            s.graph_index = Default::default();
        }
    }
    let mut refused = told.lines();
    // Never changed in silence (#1523).
    if encrypted_before && result.encrypted_bodies == Some(false) {
        refused.push(mailcraft_i18n::fmt(
            s.interface_language
                .t("The server of {name} no longer says that it keeps only encrypted mail: what you send from this account waits in the Outbox until you agree that it keeps a copy it can read"),
            &[("name", &name)],
        ));
    }
    // What was sent: gone from the Outbox, or held there with what happened.
    // A delivery-receipt notice is said with the refusals and is not one of them: the send went.
    let mut notices = Vec::new();
    let mut sent = 0;
    for done in &result.sent {
        let sent_at = s.now();
        if super::graph_send::send_done_at(&mut s.mailbox, account, done, s.interface_language, &mut refused, &mut notices, Some(sent_at)) {
            sent += usize::from(matches!(done.outcome, SendOutcome::Sent));
            taken.updated += 1;
            s.graph_index = Default::default();
        }
    }
    // Drafts the server has now, before its windows list them.
    let mut stored = 0;
    for done in &result.drafts {
        if super::jmap_drafts::done(s, account, done, &mut refused) {
            taken.updated += 1;
            // (Not one whose copy only has to go again.)
            let its = |m: &mailcraft_model::Message| !done.id.is_empty() && m.server.as_ref().is_some_and(|has| has.id == done.id);
            stored += usize::from(s.mailbox.message(done.message).is_some_and(its));
            s.graph_index = Default::default();
        }
    }
    if let Some(listing) = &result.listing {
        down.removed = jmap_down::keep_what_is_only_here(&mut s.mailbox, account, listing);
        graph_mail::take_listing(&mut s.mailbox, account, listing, &mut taken);
        if listing.complete {
            s.graph_listed_short.remove(&account);
        } else {
            s.graph_listed_short.insert(account);
        }
    }
    // The contacts (#1068, #1076): what became of the changes sent, then each address book read.
    let mut contacts_changed = false;
    if let Some(sent) = &result.contacts_sent {
        match super::contacts_remote::apply_contact_outcomes(s, sent) {
            Ok(applied) => refused.extend(applied.messages),
            Err(e) => refused.push(e.to_string()),
        }
    }
    for download in result.contacts.iter().take(mailcraft_model::contact_sync::MAX_CONTACT_FOLDERS) {
        match super::contacts_remote::merge_contacts(&mut s.mailbox, download) {
            Ok(merged) => contacts_changed |= merged.changed(),
            Err(e) => refused.push(e.to_string()),
        }
    }
    // A new contact whose answer was lost waits for a whole read of its book to say whether it was
    // made; a book too big to be read whole (MAX_CONTACTS) never says. After a day it goes up again.
    // lean: it may then be made twice; a stable uid per contact, looked up first, is the upgrade.
    let now = s.now();
    for c in s.mailbox.contact_changes.iter_mut() {
        if c.account == account && c.kind == ContactChangeKind::Create && c.unconfirmed != 0 && now.saturating_sub(c.unconfirmed) > UNCONFIRMED_FOR {
            c.unconfirmed = 0;
            contacts_changed = true;
        }
    }
    // The address books gone from the server: their folders go, what waited to go up stays here.
    let (dropped, kept) = super::contacts_remote::drop_gone_folders(&mut s.mailbox, account, &result.contact_listed);
    contacts_changed |= dropped;
    refused.extend(kept);
    // The calendars (#1072): the list first, then each calendar's events, read only.
    take_calendars(s, account, &result, &mut refused, &mut notices);
    let mut index = std::mem::take(&mut s.graph_index);
    for page in &result.pages {
        // A mailbox that turns up twice in a run is read in part: neither of its windows is taken
        // as all of it, so that nothing in it goes for what one of them lacks.
        let read = s.jmap_read.entry(account).or_default();
        let first = !read.contains_key(&page.folder);
        read.insert(page.folder.clone(), first && page.afresh);
        jmap_down::take_window(&mut s.mailbox, &mut index, account, page, first, &mut down);
    }
    s.graph_index = index;
    down.end_piece(s, account, result.partial);
    // The run's end: what its complete windows left out goes, when it went well (and not after a
    // listing cut short: what left a mailbox may be in one it missed). Either way the next run
    // begins afresh.
    if !result.partial {
        let read: HashSet<String> =
            s.jmap_read.remove(&account).unwrap_or_default().into_iter().filter_map(|(mailbox, whole)| whole.then_some(mailbox)).collect();
        if result.whole && !s.graph_listed_short.contains(&account) {
            jmap_down::sweep(&mut s.mailbox, account, &read, &mut down);
        }
    }
    // The threads of mail listed before they were asked for (#795).
    let threaded = super::thread_ids::take(&mut s.mailbox, account, &result.threads);
    if taken != Taken::default() || down.took_anything() || !result.pages.is_empty() || threaded || waits_changed || contacts_changed {
        s.mailbox_changed();
    }
    // The view stays on a folder that is there.
    if s.mailbox.folder(s.view.folder).is_none() {
        s.view.folder = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap_or(0);
        s.sel.messages.clear();
    }
    let lang = s.interface_language;
    let mut errors = result.errors.clone();
    errors.extend(refused.iter().cloned());
    errors.extend(notices.iter().cloned());
    // With this account, not on the list an Exchange or Graph run drains when it finishes.
    {
        let lines = s.jmap_said.entry(account).or_default();
        lines.extend(refused);
        lines.extend(notices.iter().cloned());
    }
    {
        let noted = s.jmap_noted.entry(account).or_default();
        *noted = noted.saturating_add(notices.len());
    }
    if result.auth_refused {
        errors.insert(0, mailcraft_i18n::fmt(lang.t("The server turned down the sign-in for {name}: sign in again"), &[("name", &name)]));
    }
    // Send/Receive Progress: where the run is, what it brought, what went wrong.
    let step = match (&result.progress, &result.listing, result.sent.is_empty()) {
        (Some(progress), ..) => {
            let name = s.mailbox.folder_by_server(account, &progress.folder).and_then(|f| s.mailbox.folder(f)).map(|f| f.name.as_str());
            Some((SyncPhase::NewMail, sync_progress::shown(name.unwrap_or_default()), progress.read.min(progress.total), progress.total))
        }
        (None, Some(_), _) => Some((SyncPhase::Folders, String::new(), 0, 0)),
        (None, None, false) => Some((SyncPhase::Sending, String::new(), 0, 0)),
        (None, None, true) => None,
    };
    let piece = Piece {
        step,
        folders: result.progress.as_ref().map(|p| (p.number, p.folders)),
        new: down.new,
        sent,
        problems: &errors,
        last: !result.partial,
        stopped: result.stopped,
        timings: None,
    };
    s.sync_progress.take(account, piece);
    let summary = errors.first().cloned().unwrap_or_else(|| "Up to date".to_string());
    // What the server refused in the run, said in the status at its end, once and ahead of
    // anything else. (Each line was in the `errors` of the piece that brought it.)
    let noted = if result.partial { 0 } else { s.jmap_noted.remove(&account).unwrap_or(0) };
    let run_lines = if result.partial { Vec::new() } else { s.jmap_said.remove(&account).unwrap_or_default() };
    let refusals = run_lines.len().saturating_sub(noted);
    if result.partial {
        // Under way: how far it has got.
        if let Some(progress) = &result.progress {
            s.sync_status = graph_down::progress_words(&s.mailbox, account, progress, lang);
        }
    } else {
        let said = match errors.first() {
            _ if !run_lines.is_empty() => run_lines.join(" "),
            Some(first) => first.clone(),
            None if result.stopped => lang.t("Stopped; carries on from here next time").to_string(),
            None => lang.t("Up to date").to_string(),
        };
        let t = s.local_now();
        s.sync_status = format!("{said} — {}", s.time_said(t));
    }
    Ok(json!({
        "pushed": taken.pushed,
        "sent": sent,
        "stored": stored,
        "added": taken.added,
        "updated": taken.updated,
        "removed": taken.removed,
        "errors": errors,
        "refused": refusals,
        "busyFor": result.busy_for,
        "authRefused": result.auth_refused,
        "stopped": result.stopped,
        "complete": result.listing.as_ref().map(|l| l.complete),
        "new": down.new,
        "changed": down.changed,
        "gone": down.gone,
        "removedMessages": down.removed,
        "summary": summary,
    }))
}

/// Take in the calendars a JMAP run read (#1072): the list (`sync.applyCalendars`), then the events of
/// each calendar it holds (`sync.applyEvents`). The events of a calendar the list didn't make are not
/// taken in: the events alone would make a calendar that could be written to. Both say themselves when
/// they changed the mailbox. What the owner is to hear (a waiting change given up, #1090) goes to
/// `notices`, once: a change is given up by the first read that finds it unfit, and no other says it.
fn take_calendars(s: &mut Session, account: Id, result: &JmapMailResult, refused: &mut Vec<String>, notices: &mut Vec<String>) {
    let mut tell = |lines: Vec<String>| {
        for line in lines.into_iter().filter(|line| !line.is_empty()) {
            if !notices.contains(&line) {
                notices.push(line);
            }
        }
    };
    if let Some(list) = &result.calendar_list {
        match super::remote::apply_calendars(s, list) {
            Ok(applied) => tell(
                applied
                    .pointer("/dropped/messages")
                    .and_then(Value::as_array)
                    .map(|lines| lines.iter().filter_map(Value::as_str).map(str::to_string).collect())
                    .unwrap_or_default(),
            ),
            Err(e) => refused.push(e.to_string()),
        }
    }
    for download in result.calendar_events.iter().take(mailcraft_model::remote::MAX_REMOTE_CALENDARS) {
        let remote = download.calendar.trim();
        if !s.mailbox.calendars.iter().any(|c| c.origin.account == account && c.origin.id == remote) {
            continue;
        }
        match super::remote::take_in_events(s, download) {
            Ok(merged) => tell(merged.messages),
            Err(e) => refused.push(e.to_string()),
        }
    }
    // A meeting answered here before the server showed it was put on this computer: now that the
    // server's copy is here, that one goes, and the meeting is there once.
    if !result.calendar_events.is_empty() {
        super::calendar::merge_answered_copies(s, account);
    }
    // (Not when the sign-in was refused: they are read again as soon as the owner has signed in.)
    if result.calendars_read && !result.auth_refused {
        let now = s.now();
        s.jmap_calendars_read.insert(account, now);
    }
}

/// Take in messages of a JMAP account fetched whole, as a Microsoft account's are
/// ([`graph_mail::apply_graph_fetch`]), once the result is held to sizes ([`jmap_down::bounded_fetch`]).
/// Not an undo step. As for a run's pieces, only for the account they were fetched for, and from the
/// server it names now when the result says which (`session`): a server's ids say nothing of another's.
///
/// A message the server said it no longer has stays as it is (its window says whether it is gone,
/// and a run that reads it whole removes it), and the background doesn't ask for it again this
/// session; nor for one the server wouldn't give, as for Graph.
pub fn apply_jmap_fetch(s: &mut Session, result: GraphFetchResult) -> CmdResult {
    let account = result.account;
    receiving(&s.mailbox, account, &result.email, &result.session)?;
    let result = jmap_down::bounded_fetch(result);
    let missing: Vec<(Id, String)> = result.missing.iter().map(|id| (account, id.clone())).collect();
    let answer = graph_mail::apply_graph_fetch(s, result)?;
    s.graph_unfetchable.extend(missing);
    Ok(answer)
}

#[cfg(test)]
#[path = "jmap_drafts_tests.rs"]
mod drafts_tests;
#[cfg(test)]
#[path = "jmap_mail_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "jmap_encrypted_tests.rs"]
mod encrypted_tests;

#[cfg(test)]
#[path = "jmap_up_tests.rs"]
mod up_tests;

#[cfg(test)]
#[path = "jmap_calendars_tests.rs"]
mod calendars_tests;

#[cfg(test)]
#[path = "jmap_flag_tests.rs"]
mod flag_tests;
