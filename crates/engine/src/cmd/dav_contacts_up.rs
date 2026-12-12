// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The owner's contact changes going up to a contacts server (CardDAV, #209 D9). They wait in the
//! one queue every server's contact changes do ([`super::contacts_remote`]); this says what is
//! sent of them (`sync.davRequest` with `contacts`: the changes that are due go before a read) and
//! takes in what came of it (`sync.applyDav`).
//!
//! **Into the server's own card.** A change is written into the card the server sent, kept as it
//! came under its ETag ([`crate::dav_cards`]): only the fields the owner changed
//! ([`mailcraft_vcard::edit_card`]), so what MailCraft doesn't know of it stays. With no such
//! card, no ETag to make the change on, or a card it can't be written into without loss, the
//! change is refused before it is noted ([`check`]).
//!
//! **An answer that is lost.** What is sent of a contact is noted beside the waiting change as it
//! is handed out ([`Unsure`]), and only an answer takes that away: one lost with the connection,
//! the job or the program leaves it. Then nothing more of the contact is sent before its card has
//! been looked at, and the same rule as for any read ([`ContactChange::stands`]) says field by
//! field what stands: what the owner changed since it was sent; what didn't arrive, which goes
//! again; else what the server has. A new contact is made at an address chosen once, with the
//! change, so that making it twice makes one.
//!
//! **Changed on the server too** (412). Nothing was written: the card is read, the owner's fields
//! are put on it and go again on the new ETag. A contact deleted here that is another there by
//! then comes back, and that is said. One gone there that was changed here is made again, from its
//! last card where that is still known.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use mailcraft_model::contact_sync::{ContactChange, ContactChangeKind, ContactField, ContactOp, ContactOutcome, ContactResult, Unsure, wait_after};
use mailcraft_model::dav_down::MAX_WRITES;
use mailcraft_model::remote::{ContactsDownload, RemoteContact};
use mailcraft_model::{Contact, DavWrite, DavWriteKind, DavWriteResult, DavWritten, Id, Mailbox};
use mailcraft_vcard::{edit_card, new_card};

use super::contacts_remote::{ContactsApplied, called, give_up, home, merge_contacts};
use super::dav_contacts::{download_of, person_of};
use super::dav_sync::{Took, within};
use super::fail;
use crate::dav_cards::{self, Cards};
use crate::{CmdError, Session};

/// Most bytes of cards one job sends.
const MAX_SENT: usize = 16 << 20;
/// Most cards, and most bytes of them, the session keeps of contacts that went from the server,
/// for one that is made again (an Undo).
const MAX_OLD: usize = 2_000;
const MAX_OLD_BYTES: usize = 16 << 20;

/// The cards of contacts that went from the server, by the contact's id here, so that one made
/// again is made from its own card.
// lean: for the session only, as Undo is; after a restart one that went meanwhile is made again
// from what is kept here of it (no photo). Keep them beside the mailbox if that shows.
#[derive(Debug, Default)]
pub struct OldCards {
    cards: HashMap<Id, String>,
    bytes: usize,
}

impl OldCards {
    fn keep(&mut self, contact: Id, raw: String) {
        self.forget(contact);
        if self.cards.len() >= MAX_OLD || self.bytes.saturating_add(raw.len()) > MAX_OLD_BYTES {
            return;
        }
        self.bytes = self.bytes.saturating_add(raw.len());
        self.cards.insert(contact, raw);
    }

    fn forget(&mut self, contact: Id) {
        if let Some(was) = self.cards.remove(&contact) {
            self.bytes = self.bytes.saturating_sub(was.len());
        }
    }
}

/// The card `href` went from the server: when a change to its contact waits (or its deletion did),
/// it is kept for making the contact again.
pub(super) fn keep_old(s: &mut Session, account: Id, href: &str) {
    let note = s.mailbox.contact_changes.iter().find(|n| n.account == account && n.remote == href && n.kind != ContactChangeKind::Create);
    let (Some(contact), Some(file)) = (note.map(|n| n.contact), s.path.as_deref()) else { return };
    if let Some((_, raw)) = dav_cards::read_any(file, account, href) {
        s.dav_contacts.old.keep(contact, raw);
    }
}

/// The address in the address book `book` a new contact is made at: a name nobody has, chosen
/// once.
pub(super) fn new_place(book: &str) -> String {
    format!("{}/{}.vcf", book.trim_end_matches('/'), uuid())
}

/// A random UUID (RFC 9562 version 4) from the standard library's hash keys, which the system
/// makes at random. It has to be one nobody has, not one nobody could guess.
fn uuid() -> String {
    use std::hash::{BuildHasher, RandomState};
    let part = |n: u8| u128::from(RandomState::new().hash_one((n, std::time::Instant::now())));
    let bits = (part(1) << 64) | part(2);
    let bits = (bits & !(0xf << 76) & !(0x3 << 62)) | (0x4 << 76) | (0x2 << 62);
    let hex = format!("{bits:032x}");
    let piece = |from: usize, to: usize| hex.get(from..to).unwrap_or_default();
    format!("{}-{}-{}-{}-{}", piece(0, 8), piece(8, 12), piece(12, 16), piece(16, 20), piece(20, 32))
}

/// Whether a change can be made on `etag`: a strong one, as a weak one never matches (RFC 9110
/// §13.1.1).
fn usable(etag: &str) -> bool {
    etag.len() > 2 && etag.starts_with('"') && etag.ends_with('"')
}

const NO_CARD: &str = "MailCraft has no copy of this contact's card as its server sent it, so a change could lose something of it";
const NO_TAG: &str = "this contact's server doesn't say which version of it there is, so a change could undo somebody else's";
const NOT_WHOLE: &str = "this can't be written into the contact's card on its server without losing something of it";
const OFF: &str = "changes to contacts on a contacts server are not sent in this version";
/// Why a change waits.
const NO_ANSWER: &str = "the server's answer didn't come: what it has is looked at first";
const NOT_SENT: &str = "the server couldn't be told yet";
const UNREADABLE: &str = "the server's card can't be read";

/// The server's card a change is made into, as it was kept.
fn kept_card(file: Option<&Path>, note: &ContactChange) -> Result<String, CmdError> {
    let etag = note.base.as_deref().map(|b| b.origin.change_key.as_str()).unwrap_or_default();
    if !usable(etag) {
        return Err(fail(NO_TAG));
    }
    file.and_then(|file| dav_cards::read(file, note.account, &note.remote, etag)).ok_or_else(|| fail(NO_CARD))
}

/// Whether the address book takes only vCard 4.0.
fn only_v4(mailbox: &Mailbox, account: Id, book: &str) -> bool {
    mailbox
        .account(account)
        .and_then(|a| a.dav.as_ref())
        .and_then(|d| d.collections.iter().find(|c| c.contacts && c.href == book))
        .is_some_and(|c| c.components.iter().any(|v| v == "4.0") && !c.components.iter().any(|v| v == "3.0"))
}

/// The card `note` sends for the contact as it is here.
fn card_of(s: &Session, note: &ContactChange, here: &Contact) -> Result<String, CmdError> {
    let file = s.path.as_deref();
    if note.kind == ContactChangeKind::Change {
        return edit_card(&kept_card(file, note)?, here, &note.fields).map_err(|_| fail(NOT_WHOLE));
    }
    // One made again, or moved from another address book, from the card it had.
    let source = here.moved_from;
    let moved = || {
        let note = s.mailbox.contact_changes.iter().find(|n| n.contact == source && n.kind == ContactChangeKind::Delete)?;
        kept_card(file, note).ok()
    };
    let old = s.dav_contacts.old.cards.get(&note.contact).cloned().or_else(|| if source == 0 { None } else { moved() });
    if let Some(raw) = old.and_then(|old| edit_card(&old, here, &ContactField::ALL.into_iter().collect()).ok()) {
        return Ok(raw);
    }
    let book = s.mailbox.contact_folder(note.folder).map(|f| f.remote.as_str()).unwrap_or_default();
    let v4 = only_v4(&s.mailbox, note.account, book);
    let uid = if v4 { format!("urn:uuid:{}", uuid()) } else { uuid() };
    new_card(here, &uid, v4).map_err(|_| fail(NOT_WHOLE))
}

/// Refuses what a command changed of contacts on a contacts server when it couldn't be sent: the
/// command then changes nothing. `before` is the mailbox as the command found it.
pub(crate) fn check(s: &Session, before: &Mailbox) -> Result<(), CmdError> {
    if !s.mailbox.accounts.iter().any(mailcraft_model::Account::contacts_in_dav) || s.mailbox.contact_changes == before.contact_changes {
        return Ok(());
    }
    let had: HashMap<Id, &ContactChange> = before.contact_changes.iter().map(|n| (n.contact, n)).collect();
    for note in &s.mailbox.contact_changes {
        if had.get(&note.contact) == Some(&note) && s.mailbox.contact(note.contact) == before.contact(note.contact)
            || !s.mailbox.account(note.account).is_some_and(mailcraft_model::Account::contacts_in_dav)
        {
            continue;
        }
        if !s.dav_writes_on() {
            return Err(fail(OFF));
        }
        match (note.kind, s.mailbox.contact(note.contact)) {
            // (Its card is looked at before anything is sent.)
            (ContactChangeKind::Change, _) if note.unsure.is_some() => Ok(()),
            (ContactChangeKind::Delete, _) => {
                if usable(note.base.as_deref().map_or("", |b| b.origin.change_key.as_str())) {
                    Ok(())
                } else {
                    Err(fail(NO_TAG))
                }
            }
            (_, Some(here)) => card_of(s, note, here).map(|_| ()),
            (_, None) => Ok(()),
        }?;
    }
    Ok(())
}

/// The account of each change that is due to go to a contacts server.
pub fn waiting(s: &Session) -> impl Iterator<Item = Id> + '_ {
    let (on, now) = (s.dav_writes_on(), s.now());
    let held = super::contacts_move::held_deletions(&s.mailbox);
    let due = move |n: &&ContactChange| {
        on && n.next_try <= now
            && !(n.kind == ContactChangeKind::Delete && held.contains(&n.contact))
            && home(&s.mailbox, n.folder).is_some_and(|f| f.writable)
            && s.mailbox.account(n.account).is_some_and(mailcraft_model::Account::contacts_in_dav)
    };
    s.mailbox.contact_changes.iter().filter(due).map(|n| n.account)
}

/// What is sent of the account's changes now, oldest first. Each is noted as sent
/// ([`ContactChange::unsure`]) as it is handed out: whatever becomes of the job, nothing is sent
/// of it again before its card was looked at. One that can't be sent after all is given up and
/// said ([`Took::messages`] of the answer it would have had).
pub(super) fn writes(s: &mut Session, account: Id) -> Vec<DavWrite> {
    if !s.dav_writes_on() {
        return Vec::new();
    }
    let now = s.now();
    let held = super::contacts_move::held_deletions(&s.mailbox);
    let notes: Vec<ContactChange> = s.mailbox.contact_changes.iter().filter(|n| n.account == account && n.next_try <= now).cloned().collect();
    let (mut writes, mut bytes, mut lost) = (Vec::new(), 0usize, Vec::new());
    for note in notes {
        if writes.len() >= MAX_WRITES || bytes >= MAX_SENT {
            break;
        }
        let Some(book) = home(&s.mailbox, note.folder).filter(|f| f.writable && f.account == account).map(|f| f.remote.clone()) else { continue };
        let here = s.mailbox.contact(note.contact).cloned();
        let href = if note.kind == ContactChangeKind::Create { note.place.clone() } else { note.remote.clone() };
        if !within(&book, &href) {
            lost.push((note, NO_CARD.to_string()));
            continue;
        }
        let mut write = DavWrite { contact: note.contact, collection: book, href, ..Default::default() };
        let mut unsure = note.unsure.clone().map(|u| *u).unwrap_or_default();
        match (note.kind, here) {
            (ContactChangeKind::Delete, _) if held.contains(&note.contact) => continue,
            (ContactChangeKind::Delete, _) => {
                write.kind = DavWriteKind::Delete;
                write.etag = note.base.as_deref().map(|b| b.origin.change_key.clone()).unwrap_or_default();
                if !usable(&write.etag) {
                    lost.push((note, NO_TAG.to_string()));
                    continue;
                }
                unsure.deleted = true;
            }
            _ if note.unsure.is_some() => {
                writes.push(write);
                continue;
            }
            (ContactChangeKind::Create, None) => {
                // (Never sent, and not wanted any more.)
                s.mailbox.contact_changes.retain(|n| n.contact != note.contact);
                continue;
            }
            (_, None) => continue,
            (kind, Some(here)) => {
                match card_of(s, &note, &here) {
                    Ok(raw) => write.raw = raw,
                    Err(why) => {
                        lost.push((note, why.to_string()));
                        continue;
                    }
                }
                write.kind = if kind == ContactChangeKind::Create { DavWriteKind::Create } else { DavWriteKind::Change };
                write.etag = note.base.as_deref().map(|b| b.origin.change_key.clone()).unwrap_or_default();
                // (As the card reads back: that is what the server has if it arrives.)
                let card = read_back(&write.raw).unwrap_or_else(|| here.clone());
                unsure = Unsure { sent: Some(Box::new(here)), card: Some(Box::new(card)), ..Default::default() };
            }
        }
        if let Some(n) = s.mailbox.contact_changes.iter_mut().find(|n| n.contact == note.contact) {
            (n.unsure, n.sent, n.tried) = (Some(Box::new(unsure)), true, now);
        }
        bytes = bytes.saturating_add(write.raw.len());
        writes.push(write);
    }
    let mut applied = ContactsApplied::default();
    let gave_up = !lost.is_empty();
    for (note, why) in lost {
        refuse(&mut s.mailbox, &note, &why, &mut applied);
    }
    s.dav_contacts.say.extend(applied.messages);
    if !writes.is_empty() || gave_up {
        // (Kept with the mailbox: what may have been sent is known after a restart too.)
        s.dirty = true;
        s.mailbox_changed();
    }
    writes
}

/// The change `note` is given up: the contact is as the server has it again (one it was to make
/// stays on this computer), and the owner is told why.
fn refuse(mailbox: &mut Mailbox, note: &ContactChange, why: &str, applied: &mut ContactsApplied) {
    let at = mailbox.contact_changes.iter().position(|n| n.contact == note.contact);
    if let Some(n) = at.and_then(|at| mailbox.contact_changes.get_mut(at)) {
        n.unsure = None;
    }
    let sent = note.unsure.as_deref().and_then(|u| u.sent.as_deref()).or_else(|| mailbox.contact(note.contact));
    let values = sent.map(RemoteContact::of).unwrap_or_default();
    let fields: BTreeSet<ContactField> = note.fields.clone();
    let op = ContactOp { kind: note.kind, contact: note.contact, remote: note.remote.clone(), fields, values, ..Default::default() };
    give_up(mailbox, at, &ContactOutcome { op, result: ContactResult::Refused, error: why.to_string(), ..Default::default() }, applied);
}

/// Why a server didn't take a change, from its status.
fn why(status: u16) -> &'static str {
    match status {
        403 => "the server doesn't allow it",
        404 | 409 | 410 => "the address book isn't there",
        413 => "its card is too large for the server",
        507 => "there is no room for it on the server",
        412 => "the server doesn't take changes to this version of it",
        _ => "the server refused its card",
    }
}

/// Takes in what came of the writes of a job.
pub(super) fn take_in(s: &mut Session, account: Id, written: &[DavWritten], took: &mut Took) -> Result<(), CmdError> {
    if written.is_empty() {
        return Ok(());
    }
    let mut cards = s.path.as_deref().map(|file| Cards::open(file, account));
    for one in written.iter().take(MAX_WRITES) {
        take_one(s, account, one, &mut cards, took)?;
    }
    s.dirty = true;
    s.mailbox_changed();
    Ok(())
}

fn take_one(s: &mut Session, account: Id, one: &DavWritten, cards: &mut Option<Cards>, took: &mut Took) -> Result<(), CmdError> {
    let Some(note) = s.mailbox.contact_changes.iter().find(|n| n.account == account && n.contact == one.contact).cloned() else { return Ok(()) };
    let place = if note.kind == ContactChangeKind::Create { &note.place } else { &note.remote };
    // (An answer about another card, or about something that wasn't asked, isn't this one's.)
    if *place != one.href || note.unsure.is_none() || one.card.as_ref().is_some_and(|c| c.href != one.href) {
        return Ok(());
    }
    let sent_card = one.kind != DavWriteKind::Look && one.kind != DavWriteKind::Delete;
    match (one.result, one.card.as_ref()) {
        (DavWriteResult::NotSent, _) => {
            // What was noted as sent wasn't; what an earlier job sent may have arrived still.
            let unsure = match (one.kind, note.unsure) {
                (DavWriteKind::Look, unsure) => unsure,
                (DavWriteKind::Delete, Some(u)) if u.sent.is_some() => Some(Box::new(Unsure { deleted: false, ..*u })),
                _ => None,
            };
            hold(s, one.contact, unsure, NOT_SENT);
        }
        (DavWriteResult::Refused, _) => give_up_on(s, &note, why(one.status), took),
        // (A card just taken that isn't there: to be looked at again.)
        (DavWriteResult::Written, Some(card)) if card.gone && sent_card => hold(s, one.contact, note.unsure, NO_ANSWER),
        (DavWriteResult::Unsure, _) | (_, None) => hold(s, one.contact, note.unsure, NO_ANSWER),
        (_, Some(card)) if card.gone => {
            keep_old(s, account, &one.href);
            if let Some(cards) = cards.as_mut() {
                cards.drop_one(&one.href);
            }
            if note.kind != ContactChangeKind::Create {
                merge(s, account, &note, Vec::new(), vec![one.href.clone()], took)?;
            } else if s.mailbox.contact(note.contact).is_none() {
                // (Not wanted any more, and never made.)
                s.mailbox.contact_changes.retain(|n| n.contact != note.contact);
            } else if let Some(n) = s.mailbox.contact_changes.iter_mut().find(|n| n.contact == note.contact) {
                // It never arrived: it is made now.
                (n.unsure, n.sent) = (None, false);
            }
        }
        (result, Some(card)) => {
            let conflict = result == DavWriteResult::Conflict && note.kind != ContactChangeKind::Create;
            let (Some((theirs, remote)), Some(raw)) = (person_of(card), card.raw.as_deref()) else {
                // (Nobody this can read: a change can't be put on it.)
                if conflict {
                    give_up_on(s, &note, NOT_WHOLE, took);
                } else {
                    hold(s, one.contact, note.unsure, UNREADABLE);
                }
                return Ok(());
            };
            if conflict && note.base.as_deref().is_some_and(|b| b.origin.change_key == card.etag) {
                // (It is the version the change was made on, and the server won't have it.)
                give_up_on(s, &note, why(412), took);
                return Ok(());
            }
            if let Some(cards) = cards.as_mut() {
                cards.keep(&one.href, &card.etag, raw);
            }
            if note.kind == ContactChangeKind::Delete {
                if same_as_known(&note, &theirs) {
                    delete_this(s, &note, theirs);
                    return Ok(());
                }
                // Changed by somebody else: the deletion is given up, and the contact is back.
                s.mailbox.contact_changes.retain(|n| n.contact != note.contact);
                if let Some(base) = note.base.as_deref() {
                    s.mailbox.add_contact(Contact { folder: note.folder, ..base.clone() });
                }
                let name = called(Some(&theirs));
                took.messages.push(said!("{name} was changed on the server after it was deleted here: it is back.", name).to_string());
            } else if let Some(n) = s.mailbox.contact_changes.iter_mut().find(|n| n.contact == note.contact) {
                if conflict {
                    n.unsure = None;
                } else if let Some(unsure) = n.unsure.as_mut() {
                    unsure.arrived = result == DavWriteResult::Written;
                }
                s.dav_contacts.old.forget(note.contact);
            }
            merge(s, account, &note, vec![remote], Vec::new(), took)?;
        }
    }
    Ok(())
}

/// The change waits, longer after each time, with `unsure` of it still to be settled.
fn hold(s: &mut Session, contact: Id, unsure: Option<Box<Unsure>>, why: &str) {
    let now = s.now();
    if let Some(n) = s.mailbox.contact_changes.iter_mut().find(|n| n.contact == contact) {
        n.sent = n.sent && unsure.is_some();
        n.unsure = unsure;
        n.attempts = n.attempts.saturating_add(1);
        n.next_try = now.saturating_add(wait_after(n.attempts, None));
        n.error = why.to_string();
    }
}

fn give_up_on(s: &mut Session, note: &ContactChange, why: &str, took: &mut Took) {
    let mut applied = ContactsApplied::default();
    refuse(&mut s.mailbox, note, why, &mut applied);
    took.messages.extend(applied.messages);
}

/// Whether the card of a contact deleted here, still there under another ETag, says nothing but
/// what was known of it or was sent from here: nobody else changed it.
fn same_as_known(note: &ContactChange, theirs: &Contact) -> bool {
    let sent = note.unsure.as_deref().and_then(|u| u.card.as_deref());
    ContactField::ALL.iter().all(|f| [note.base.as_deref(), sent].into_iter().flatten().any(|c| !f.differs(c, theirs)))
}

/// The contact is deleted as the server has it now.
fn delete_this(s: &mut Session, note: &ContactChange, theirs: Contact) {
    if let Some(n) = s.mailbox.contact_changes.iter_mut().find(|n| n.contact == note.contact)
        && let Some(base) = n.base.as_deref_mut()
    {
        base.origin.change_key.clone_from(&theirs.origin.change_key);
        *base = ContactField::merged(&theirs, base, &ContactField::ALL.into_iter().collect());
        (n.unsure, n.next_try) = (None, 0);
    }
}

/// The contact the card `raw` gives, as the server's copy of it is kept here.
fn read_back(raw: &str) -> Option<Contact> {
    let mailcraft_vcard::ServerCard::Person(c) = mailcraft_vcard::read_card(raw) else { return None };
    let mut remote = RemoteContact::of(&c);
    remote.tidy();
    Some(super::remote::contact_from_remote(&remote))
}

/// One card, or one that is gone, through the merge every read goes through.
fn merge(
    s: &mut Session,
    account: Id,
    note: &ContactChange,
    contacts: Vec<RemoteContact>,
    gone: Vec<String>,
    took: &mut Took,
) -> Result<(), CmdError> {
    let Some(book) = home(&s.mailbox, note.folder).map(|f| f.remote.clone()) else { return Ok(()) };
    let state = s.mailbox.account(account).and_then(|a| a.dav.as_ref()).and_then(|d| d.collections.iter().find(|c| c.contacts && c.href == book));
    let Some(state) = state.cloned() else { return Ok(()) };
    let download = ContactsDownload { contacts, gone, ..download_of(account, &state, s.dav_writes_on()) };
    let merged = merge_contacts(&mut s.mailbox, &download)?;
    took.added += merged.added;
    took.updated += merged.updated;
    took.removed += merged.removed;
    took.messages.extend(merged.messages);
    Ok(())
}
