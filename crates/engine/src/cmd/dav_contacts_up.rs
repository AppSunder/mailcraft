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
//! the job or the program leaves it. Then nothing more of the contact is sent, its deletion
//! included, before its card has been looked at: so there is one request at most whose outcome
//! isn't known. A new contact is made at an address chosen once, so that making it twice makes one.
//!
//! **What an answer says** ([`take_one`]) is of the request it answers, whatever the owner has
//! made of the contact since:
//!
//! | answer | to a card sent, or a deletion | to a look |
//! |---|---|---|
//! | not sent | it wasn't: nothing is unknown any more; later again | as before; later again |
//! | no answer | unknown; its card is looked at later | (the same) |
//! | refused | it wasn't done: given up and said, unless the owner wants something else by now | given up |
//! | another by now (412) | it wasn't done: the card there is taken in, and the owner's change goes onto it | |
//! | 412, and no card there | a card sent: it wasn't done. A deletion: it was, perhaps by an earlier try of the same request | |
//! | a card that can't be read | 412: given up and said. Else unknown still: looked at again later, and said once | (the same) |
//! | done | the card there is taken in | the card there is taken in |
//!
//! And a card there is taken in by the rule of any read ([`ContactChange::stands`]), field by
//! field. A contact deleted here that is another there by then comes back, and that is said. One
//! gone there that was changed here, or whose deletion was undone, is made again, from its last
//! card where that is still known, and it is said where it isn't; but not one whose card the
//! server had taken, which is kept on this computer.
//!
//! **A new contact that isn't wanted any more** (deleted, or its move from this computer undone)
//! before it is known whether its card arrived: its note stays as the record of that
//! ([`ContactChange::wanted`]). Found there, the card is deleted as any deleted contact's is: not
//! where somebody changed it, which is said. Wanted again meanwhile (Redo), it is the same one, at
//! the same address.

use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use mailcraft_model::contact_sync::{ContactChange, ContactChangeKind, ContactField, ContactOp, ContactOutcome, ContactResult, Unsure, wait_after};
use mailcraft_model::dav_down::{MAX_WRITES, strong_entity_tag};
use mailcraft_model::remote::{ContactsDownload, RemoteContact};
use mailcraft_model::{Contact, DavWrite, DavWriteKind, DavWriteResult, DavWritten, Id, Mailbox};
use mailcraft_vcard::{edit_card, new_card, unshown};

use super::contacts_remote::{ContactsApplied, called, give_up, home, kept_from, merge_contacts};
use super::dav_contacts::{download_of, person_of, unsent_lines};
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
// from what is shown here of it (no photo), and that is said. Keep them beside the mailbox if it shows.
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

    /// As full as it gets: nothing more is kept.
    #[cfg(test)]
    pub(super) fn fill(&mut self) {
        self.bytes = MAX_OLD_BYTES;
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

/// The address in the address book `book` a new contact is made at: a name nobody has.
fn new_place(book: &str) -> String {
    format!("{}/{}.vcf", book.trim_end_matches('/'), uuid())
}

/// A random UUID (RFC 9562 version 4) from the standard library's hash keys, which the system
/// makes at random and which are others at each call. It has to be one nobody has, not one nobody
/// could guess.
fn uuid() -> String {
    use std::hash::{BuildHasher, RandomState};
    let part = || u128::from(RandomState::new().hash_one(0u8));
    let bits = (part() << 64) | part();
    let bits = (bits & !(0xf << 76) & !(0x3 << 62)) | (0x4 << 76) | (0x2 << 62);
    let hex = format!("{bits:032x}");
    let piece = |from: usize, to: usize| hex.get(from..to).unwrap_or_default();
    format!("{}-{}-{}-{}-{}", piece(0, 8), piece(8, 12), piece(12, 16), piece(16, 20), piece(20, 32))
}

const NO_CARD: &str = "MailCraft has no copy of this contact's card as its server sent it, so a change could lose something of it";
const NO_TAG: &str = "this contact's server doesn't say which version of it there is, so a change could undo somebody else's";
const STILL_SENT: &str = "what was changed of this contact is still being sent to its server: try again shortly";
const NOT_WHOLE: &str = "this can't be written into the contact's card on its server without losing something of it";
const OTHER_VERSION: &str = "the address book doesn't take cards of the version this contact's is in, and changing that could lose something of it";
const MORE: &str = "its card has a photo, or something else that can't be moved to another kind of server and would be lost";
const OFF: &str = "changes to contacts on a contacts server are not sent in this version";
/// Why a change waits.
const NO_ANSWER: &str = "the server's answer didn't come: what it has is looked at first";
const NOT_SENT: &str = "the server couldn't be told yet";
const CHANGED: &str = "it was changed on the server too, and goes again";
const UNREADABLE: &str = "the server's card can't be read";
const NOT_TEXT: &str = "its card on the server has characters that are not text, and they would be lost";

/// Why the server's card `raw` can't be changed.
fn cannot(raw: &str) -> CmdError {
    fail(if raw.contains(char::REPLACEMENT_CHARACTER) { NOT_TEXT } else { NOT_WHOLE })
}

/// The mark of a card ([`Unsure::mark`]): of its lines, as one that came in an XML document has its
/// line breaks written another way. (None in the browser build, which sends nothing.)
fn mark(raw: &str) -> String {
    let lines: String = raw.trim_end().lines().flat_map(|l| [l, "\n"]).collect();
    crate::io::file_sha256(lines.as_bytes()).unwrap_or_default()
}

/// The mark of what the card says that isn't shown here ([`Unsure::rest`]).
fn rest(raw: &str) -> String {
    unshown(raw).map(|rest| mark(&rest)).unwrap_or_default()
}

/// The server's card a change is made into, as it was kept.
fn kept_card(file: Option<&Path>, note: &ContactChange) -> Result<String, CmdError> {
    let etag = note.base.as_deref().map(|b| b.origin.change_key.as_str()).unwrap_or_default();
    if !strong_entity_tag(etag) {
        // (Made there, and its card not looked at yet: [`merge_contacts`].)
        return Err(fail(if etag.is_empty() && note.unsure.is_some() { STILL_SENT } else { NO_TAG }));
    }
    file.and_then(|file| dav_cards::read(file, note.account, &note.remote, etag)).ok_or_else(|| fail(NO_CARD))
}

/// The vCard version the address book takes alone, where it says so.
fn only_version(mailbox: &Mailbox, account: Id, book: &str) -> Option<&'static str> {
    let collections = &mailbox.account(account)?.dav.as_ref()?.collections;
    let takes = &collections.iter().find(|c| c.contacts && c.href == book)?.components;
    let has = |version: &str| takes.iter().any(|v| v == version);
    match (has("3.0"), has("4.0")) {
        (true, false) => Some("3.0"),
        (false, true) => Some("4.0"),
        _ => None,
    }
}

/// `raw`, the card a contact had, as the one `here` is made from in an address book that takes
/// `only` one version: with what differs in it, and everything else as it was.
fn from_old(raw: &str, here: &Contact, only: Option<&str>) -> Result<String, CmdError> {
    let v4 = raw.lines().take(8).any(|l| l.trim().eq_ignore_ascii_case("VERSION:4.0"));
    if only.is_some_and(|only| v4 != (only == "4.0")) {
        return Err(fail(OTHER_VERSION));
    }
    edit_card(raw, here, &ContactField::ALL.into_iter().collect()).map_err(|_| cannot(raw))
}

/// The card `note` sends for the contact as it is here, and whether it is made from what is shown
/// here alone though a server had a card of the contact, whose other properties are lost then.
fn card_of(s: &Session, note: &ContactChange, here: &Contact) -> Result<(String, bool), CmdError> {
    let file = s.path.as_deref();
    if note.kind == ContactChangeKind::Change {
        let raw = kept_card(file, note)?;
        return Ok((edit_card(&raw, here, &note.fields).map_err(|_| cannot(&raw))?, false));
    }
    let book = s.mailbox.contact_folder(note.folder).map(|f| f.remote.as_str()).unwrap_or_default();
    let only = only_version(&s.mailbox, note.account, book);
    // One made again is made from the card it had.
    let old = |id: Id| s.dav_contacts.old.cards.get(&id).and_then(|raw| from_old(raw, here, only).ok());
    if let Some(raw) = old(note.contact) {
        return Ok((raw, false));
    }
    if here.moved_from != 0 {
        // One moved, from that of the contact it leaves behind: while that is still on its server,
        // the move waits for this one, and is refused rather than lose something of it.
        let source = s.mailbox.contact_changes.iter().find(|n| n.contact == here.moved_from && n.kind == ContactChangeKind::Delete);
        if let Some(source) = source.filter(|n| s.mailbox.account(n.account).is_some_and(mailcraft_model::Account::contacts_in_dav)) {
            return Ok((from_old(&kept_card(file, source)?, here, only)?, false));
        }
        if let Some(raw) = old(here.moved_from) {
            return Ok((raw, false));
        }
        if note.again {
            // (The card it was to be moved with went meanwhile: what is shown here isn't all of it.)
            return Err(fail(NO_CARD));
        }
    }
    let v4 = only == Some("4.0");
    let uid = if v4 { format!("urn:uuid:{}", uuid()) } else { uuid() };
    Ok((new_card(here, &uid, v4).map_err(|_| fail(NOT_WHOLE))?, note.again))
}

/// Refuses what a command changed of contacts on a contacts server when it couldn't be sent: the
/// command then changes nothing. `before` is the mailbox as the command found it.
pub(crate) fn check(s: &Session, before: &Mailbox) -> Result<(), CmdError> {
    // (The same notes say nothing: a second edit of a field, or any of a new contact, leaves its note.)
    if s.mailbox.contact_changes.is_empty() || !s.mailbox.accounts.iter().any(mailcraft_model::Account::contacts_in_dav) {
        return Ok(());
    }
    let had: HashMap<Id, &ContactChange> = before.contact_changes.iter().map(|n| (n.contact, n)).collect();
    for note in &s.mailbox.contact_changes {
        // (What only this computer keeps of it, a favourite, isn't sent.)
        let same = match (s.mailbox.contact(note.contact), before.contact(note.contact)) {
            (Some(now), Some(was)) => now.folder == was.folder && ContactField::changed(was, now).is_empty(),
            (now, was) => now.is_none() && was.is_none(),
        };
        if had.get(&note.contact) == Some(&note) && same || !s.mailbox.account(note.account).is_some_and(mailcraft_model::Account::contacts_in_dav) {
            continue;
        }
        if !s.dav_writes_on() {
            return Err(fail(OFF));
        }
        // Moved to a server of another kind, which gets what is shown here alone.
        let goes = |c: &&std::sync::Arc<Contact>| {
            c.moved_from == note.contact
                && home(&s.mailbox, c.folder).and_then(|f| s.mailbox.account(f.account)).is_some_and(|a| !a.contacts_in_dav())
        };
        if note.kind == ContactChangeKind::Delete
            && s.mailbox.contacts.values().any(|c| goes(&c))
            && !unshown(&kept_card(s.path.as_deref(), note)?).is_ok_and(|more| more.is_empty())
        {
            return Err(fail(MORE));
        }
        match (note.kind, s.mailbox.contact(note.contact).filter(|_| note.wanted(&s.mailbox))) {
            // (Its card is looked at before anything is sent.)
            (ContactChangeKind::Delete, _) if note.unsure.is_some() => Ok(()),
            // (One made there whose card wasn't looked at yet: only whether it can be written.)
            (ContactChangeKind::Change, Some(here))
                if note.unsure.is_some() && note.base.as_deref().is_some_and(|b| b.origin.change_key.is_empty()) =>
            {
                new_card(here, "", false).map(|_| ()).map_err(|_| fail(NOT_WHOLE))
            }
            (ContactChangeKind::Delete, _) => {
                if strong_entity_tag(note.base.as_deref().map_or("", |b| b.origin.change_key.as_str())) {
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

/// Gives each new contact that waits for a contacts server the address it is made at, so that it is
/// in the mailbox that is saved before anything is sent: one sent by a program that then stopped
/// with nothing more saved is made once.
pub(crate) fn choose_places(s: &mut Session) {
    if !s.dav_writes_on() {
        return;
    }
    let mailbox = &s.mailbox;
    let dav = |n: &ContactChange| mailbox.account(n.account).is_some_and(mailcraft_model::Account::contacts_in_dav);
    let new = |n: &ContactChange| n.kind == ContactChangeKind::Create && n.place.is_empty() && dav(n);
    let places: Vec<(usize, String)> = mailbox
        .contact_changes
        .iter()
        .enumerate()
        .filter(|(_, n)| new(n))
        .filter_map(|(at, n)| Some((at, new_place(&home(mailbox, n.folder)?.remote))))
        .collect();
    for (at, place) in places {
        if let Some(n) = s.mailbox.contact_changes.get_mut(at) {
            n.place = place;
        }
    }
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
        let here = s.mailbox.contact(note.contact).filter(|_| note.wanted(&s.mailbox)).cloned();
        let href = match note.kind {
            ContactChangeKind::Create if note.place.is_empty() => new_place(&book),
            ContactChangeKind::Create => note.place.clone(),
            _ => note.remote.clone(),
        };
        if !within(&book, &href) {
            lost.push((note, NO_CARD.to_string()));
            continue;
        }
        let mut write = DavWrite { contact: note.contact, collection: book, href, ..Default::default() };
        let mut told = false;
        let unsure = match (note.kind, here) {
            (ContactChangeKind::Delete, _) if held.contains(&note.contact) => continue,
            _ if note.unsure.is_some() => {
                writes.push(write);
                continue;
            }
            (ContactChangeKind::Delete, _) => {
                write.kind = DavWriteKind::Delete;
                write.etag = note.base.as_deref().map(|b| b.origin.change_key.clone()).unwrap_or_default();
                if !strong_entity_tag(&write.etag) {
                    lost.push((note, NO_TAG.to_string()));
                    continue;
                }
                Unsure { deleted: true, ..Default::default() }
            }
            (ContactChangeKind::Create, None) => {
                // (Never sent, and not wanted any more.)
                s.mailbox.contact_changes.retain(|n| n.contact != note.contact);
                continue;
            }
            (_, None) => continue,
            (kind, Some(here)) => {
                match card_of(s, &note, &here) {
                    Ok((raw, bare)) => {
                        if bare {
                            told = true;
                            let name = called(Some(&here));
                            s.dav_contacts.say.push(
                                said!(
                                    "{name} is made again on its server from what is shown here: a photo, or anything else its card had, isn't in it.",
                                    name
                                )
                                .to_string(),
                            );
                        }
                        write.raw = raw;
                    }
                    Err(why) => {
                        lost.push((note, why.to_string()));
                        continue;
                    }
                }
                write.kind = if kind == ContactChangeKind::Create { DavWriteKind::Create } else { DavWriteKind::Change };
                write.etag = note.base.as_deref().map(|b| b.origin.change_key.clone()).unwrap_or_default();
                // (As the card reads back: that is what the server has if it arrives.)
                let card = read_back(&write.raw).unwrap_or_else(|| here.clone());
                Unsure {
                    sent: Some(Box::new(here)),
                    card: Some(Box::new(card)),
                    mark: mark(&write.raw),
                    rest: rest(&write.raw),
                    ..Default::default()
                }
            }
        };
        if let Some(n) = s.mailbox.contact_changes.iter_mut().find(|n| n.contact == note.contact) {
            (n.unsure, n.sent, n.tried, n.again) = (Some(Box::new(unsure)), true, now, n.again && !told);
            if n.kind == ContactChangeKind::Create {
                n.place.clone_from(&write.href);
            }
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

/// What one answer says (the table above).
fn take_one(s: &mut Session, account: Id, one: &DavWritten, cards: &mut Option<Cards>, took: &mut Took) -> Result<(), CmdError> {
    let Some(note) = s.mailbox.contact_changes.iter().find(|n| n.account == account && n.contact == one.contact).cloned() else { return Ok(()) };
    let Some(was) = note.unsure.clone() else { return Ok(()) };
    let place = if note.kind == ContactChangeKind::Create { &note.place } else { &note.remote };
    let (look, put) = (one.kind == DavWriteKind::Look, matches!(one.kind, DavWriteKind::Create | DavWriteKind::Change));
    let asked = look || if put { was.sent.is_some() } else { was.deleted };
    // (An answer about another card, or about something that wasn't asked, isn't this one's.)
    if *place != one.href || !asked || one.card.as_ref().is_some_and(|c| c.href != one.href) {
        return Ok(());
    }
    // Whether the owner still wants what was asked: anything else isn't given up with it.
    let wanted = match one.kind {
        DavWriteKind::Look => true,
        DavWriteKind::Create => note.kind == ContactChangeKind::Create,
        DavWriteKind::Change => note.kind == ContactChangeKind::Change,
        DavWriteKind::Delete => note.kind == ContactChangeKind::Delete,
    };
    let conflict = one.result == DavWriteResult::Conflict;
    let there = one.card.as_ref().filter(|c| !c.gone);
    if one.card.as_ref().is_some_and(|c| c.gone) {
        keep_old(s, account, &one.href);
    }

    // What isn't known after it.
    // (A deletion that found no card may be one that was done at its first try, and tried twice on
    // its way.)
    let twice = conflict && one.kind == DavWriteKind::Delete && there.is_none();
    let undone = !look && !twice && matches!(one.result, DavWriteResult::NotSent | DavWriteResult::Refused | DavWriteResult::Conflict);
    let mut unsure = (!undone).then(|| was.clone());
    let taken = put && (one.result == DavWriteResult::Written || (one.result == DavWriteResult::Unsure && (200..300).contains(&one.status)));
    if let Some(unsure) = unsure.as_mut() {
        unsure.arrived |= taken;
    }
    let arrived = unsure.as_deref().is_some_and(|u| u.arrived);
    let here = note.wanted(&s.mailbox);
    if let Some(at) = s.mailbox.contact_changes.iter().position(|n| n.contact == note.contact) {
        // (A change taken back since it was sent, and a new contact not wanted any more, unless it
        // turns out to be there.)
        let nothing = match note.kind {
            ContactChangeKind::Change => note.fields.is_empty(),
            ContactChangeKind::Create => !here && there.is_none(),
            ContactChangeKind::Delete => false,
        };
        if undone && nothing {
            s.mailbox.contact_changes.remove(at);
        } else if let Some(n) = s.mailbox.contact_changes.get_mut(at) {
            n.unsure.clone_from(&unsure);
        }
    }

    match (one.result, one.card.as_ref()) {
        (DavWriteResult::Refused, _) if look && note.kind == ContactChangeKind::Create && !here => {
            // (Not wanted any more, and whether it is there isn't said.)
            s.mailbox.contact_changes.retain(|n| n.contact != note.contact);
            took.messages.extend(unsent_lines(&s.mailbox, &[(note.contact, ContactChangeKind::Delete)]));
        }
        (DavWriteResult::Refused, _) if wanted => give_up_on(s, &note, why(one.status), took),
        (DavWriteResult::Refused, _) => {}
        (DavWriteResult::NotSent, _) => hold(s, one.contact, NOT_SENT),
        // (A card just taken that isn't there: to be looked at again.)
        (DavWriteResult::Written, Some(card)) if card.gone && put => hold(s, one.contact, NO_ANSWER),
        (DavWriteResult::Unsure, _) | (_, None) => hold(s, one.contact, NO_ANSWER),
        (_, Some(card)) if card.gone => {
            if let Some(cards) = cards.as_mut() {
                cards.drop_one(&one.href);
            }
            if arrived && here {
                took.messages.extend(kept_from(&mut s.mailbox, note.contact));
            } else if note.kind != ContactChangeKind::Create {
                merge(s, account, &note, Vec::new(), vec![one.href.clone()], took)?;
            } else if !here {
                // (Not wanted any more, and not there.)
                s.mailbox.contact_changes.retain(|n| n.contact != note.contact);
            } else {
                // It isn't there: it is made now, or later by a server that says it is.
                if let Some(n) = s.mailbox.contact_changes.iter_mut().find(|n| n.contact == note.contact) {
                    (n.unsure, n.sent) = (None, false);
                }
                if conflict {
                    hold(s, one.contact, NOT_SENT);
                }
            }
        }
        (_, Some(card)) => {
            let (Some((theirs, remote)), Some(raw)) = (person_of(card), card.raw.as_deref()) else {
                // (Nobody this can read: a change can't be put on it. It may be another by the next
                // look; that it waits is said once.)
                if conflict && wanted {
                    give_up_on(s, &note, NOT_WHOLE, took);
                    return Ok(());
                }
                hold(s, one.contact, UNREADABLE);
                let n = s.mailbox.contact_changes.iter_mut().find(|n| n.contact == one.contact);
                if let Some(unsure) = n.and_then(|n| n.unsure.as_deref_mut())
                    && !std::mem::replace(&mut unsure.told, true)
                {
                    let name = called(s.mailbox.contact(note.contact).or(note.base.as_deref()).or(was.sent.as_deref()));
                    took.messages.push(said!("The server's card of {name} can't be read, so what was changed here waits.", name).to_string());
                }
                return Ok(());
            };
            if conflict && wanted && note.base.as_deref().is_some_and(|b| b.origin.change_key == card.etag) {
                // (It is the version the change was made on, and the server won't have it.)
                give_up_on(s, &note, why(412), took);
                return Ok(());
            }
            let note = if note.kind == ContactChangeKind::Create && !here {
                // Made there, and not wanted any more: its deletion is what waits now.
                if let Some(n) = s.mailbox.contact_changes.iter_mut().find(|n| n.contact == note.contact) {
                    n.unsure = Some(was.clone());
                }
                merge(s, account, &note, vec![remote.clone()], Vec::new(), took)?;
                let waits = s.mailbox.contact_changes.iter().find(|n| n.contact == note.contact && n.kind == ContactChangeKind::Delete);
                let Some(waits) = waits.cloned() else { return Ok(()) };
                waits
            } else {
                note
            };
            let deleting = note.kind == ContactChangeKind::Delete;
            let ours = deleting && nobody_else(s, &note, one, &was, &theirs, raw);
            if let Some(cards) = cards.as_mut() {
                cards.keep(&one.href, &card.etag, raw);
            }
            if ours {
                delete_this(s, &note, theirs);
            } else {
                if deleting {
                    // Changed by somebody else: the deletion is given up, and the contact is back.
                    s.mailbox.contact_changes.retain(|n| n.contact != note.contact);
                    if let Some(base) = note.base.as_deref() {
                        s.mailbox.add_contact(Contact { folder: note.folder, ..base.clone() });
                    }
                    let name = called(Some(&theirs));
                    let folder = s.mailbox.contact_folder(note.folder).map(|f| f.name.clone()).unwrap_or_default();
                    took.messages.push(if s.mailbox.contact(note.contact).is_some_and(|c| c.folder != note.folder) {
                        // (Its move there was undone.)
                        said!("{name} was changed on the server before it could be deleted there: it is in {folder} too.", name, folder).to_string()
                    } else {
                        said!("{name} was changed on the server after it was deleted here: it is back.", name).to_string()
                    });
                } else {
                    s.dav_contacts.old.forget(note.contact);
                }
                merge(s, account, &note, vec![remote], Vec::new(), took)?;
            }
            if conflict {
                // (A server whose card is another at every look isn't asked every few seconds.)
                hold(s, one.contact, CHANGED);
            }
        }
    }
    Ok(())
}

/// What still waits of the contact waits longer after each time.
fn hold(s: &mut Session, contact: Id, why: &str) {
    let now = s.now();
    if let Some(n) = s.mailbox.contact_changes.iter_mut().find(|n| n.contact == contact) {
        n.sent = n.sent && n.unsure.is_some();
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

/// Whether nobody but the owner changed the card of a contact deleted here since it was last read:
/// it is still that version, or says to the letter what that one did or what was sent of it. What
/// isn't shown here counts too (a photo). With no copy of that version to tell by, somebody did.
fn nobody_else(s: &Session, note: &ContactChange, one: &DavWritten, was: &Unsure, theirs: &Contact, raw: &str) -> bool {
    let Some(base) = note.base.as_deref() else { return false };
    // (None where a new one turned out to be there: what it was is what was sent.)
    let known = !base.origin.change_key.is_empty();
    if known && base.origin.change_key == theirs.origin.change_key {
        return true;
    }
    if one.result == DavWriteResult::Written {
        // (Read back as the server took it: its own rewriting of it is nobody's change. What isn't
        // shown here somebody may have changed before it was read: it has to be as it was sent.)
        let (sent, now) = (was.rest.as_str(), rest(raw));
        return !now.is_empty()
            && sent == now
            && ContactField::ALL
                .iter()
                .all(|f| (known && !f.differs(base, theirs)) || was.card.as_deref().is_some_and(|card| !f.differs(card, theirs)));
    }
    let now = mark(raw);
    let old = s.path.as_deref().and_then(|file| dav_cards::read(file, note.account, &note.remote, &base.origin.change_key));
    !now.is_empty() && (was.mark == now || old.is_some_and(|old| mark(&old) == now))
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
    let of = |book: &str| s.mailbox.account(account)?.dav.as_ref()?.collections.iter().find(|c| c.contacts && c.href == book).cloned();
    let Some(state) = home(&s.mailbox, note.folder).and_then(|f| of(&f.remote)) else {
        // (The settings don't name its address book now: later, when they do.)
        hold(s, note.contact, NOT_SENT);
        return Ok(());
    };
    let download = ContactsDownload { contacts, gone, ..download_of(account, &state, s.dav_writes_on()) };
    let merged = merge_contacts(&mut s.mailbox, &download)?;
    took.added += merged.added;
    took.updated += merged.updated;
    took.removed += merged.removed;
    took.messages.extend(merged.messages);
    Ok(())
}
