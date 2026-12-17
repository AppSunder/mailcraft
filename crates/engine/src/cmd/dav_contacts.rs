// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An account's contacts kept on a contacts server (CardDAV, RFC 6352) (#209): the contacts half
//! of `sync.davRequest` and `sync.applyDav` ([`super::dav_sync`] has the calendars' half).
//!
//! **Down (D8).** Each address book is a contacts folder of the account, named on the server by
//! its address; each resource in it is one vCard (RFC 6352 §5.1), a contact here under the
//! resource's address and ETag (`Origin::id`, `Origin::change_key`). What was read goes through
//! the one merge every server's contacts do ([`super::contacts_remote::merge_contacts`]). The card
//! itself is kept as it came ([`crate::dav_cards`]). A group of cards is no person, and is passed
//! over.
//!
//! **Gone only on the server's word.** A contact goes when a read says its card is gone, or when a
//! whole listing of its address book doesn't name it; an address book, when a whole listing of the
//! homes doesn't. A read that failed, stopped short or was capped, and a card that can't be read,
//! never remove anything. The sync token and change tag move only with a read of which everything
//! was taken in here.
//!
//! **Up (D9)** is [`super::dav_contacts_up`]: what the owner changed goes in a job of its own,
//! before the next read.
//!
//! Everything in an answer is hostile: an address must be inside its address book, on an origin
//! of the account's homes; counts, sizes and texts are capped, for each card and for the account.

use std::collections::{HashMap, HashSet};

use mailcraft_model::contact_sync::{ContactChange, ContactChangeKind, FolderOwner, MAX_CONTACT_FOLDERS, RemoteContactFolder};
use mailcraft_model::dav_down::{MAX_ACCOUNT_RESOURCES, MAX_ACCOUNT_TEXT, MAX_CHANGES, MAX_KNOWN, MAX_READ, MAX_RESOURCES};
use mailcraft_model::remote::{ContactsDownload, MAX_KEY, RemoteContact};
use mailcraft_model::sync::JmapContactPlace;
use mailcraft_model::{
    Account, Contact, DavAsk, DavAskCollection, DavChange, DavCollectionState, DavDownload, DavKnown, DavListing, DavProblem, DavRead, DavReadState,
    DavServer, Id, Mailbox, origin_of,
};
use mailcraft_vcard::ServerCard;
use serde_json::{Value, json};

use super::contacts_remote::{drop_gone_folders, merge_contacts};
use super::dav_sync::{Seen, Took, settings_of, within};
use super::fail;
use crate::dav_cards::{Cards, sweep};
use crate::{CmdError, CmdResult, Session};

/// An account's contacts are read this often (seconds).
const EVERY: i64 = 900;
/// Its address books are listed again after this many seconds.
const RELIST_AFTER: i64 = 3_600;
/// A card without an ETag, or one that isn't kept here as it came, is read again after this many
/// seconds.
const REREAD_AFTER: i64 = 86_400;
/// At most this many cards an account is remembered by in [`Memory`].
const MAX_SEEN: usize = 50_000;

/// What the session remembers of each account's contacts server ([`Session::dav_contacts`]).
#[derive(Debug, Default)]
pub struct Memory {
    /// When its address books were last listed (Unix seconds).
    listed: HashMap<Id, i64>,
    /// When it was last asked; none when its last read left something to go on with.
    asked: HashMap<Id, i64>,
    /// Its place in the order the accounts were asked in (the one asked longest ago is next, also
    /// when another has something left to go on with every time), and how many times it was, so
    /// that each address book has its turn at being read first.
    turns: HashMap<Id, (u64, usize)>,
    /// Cards read in that no contact here tells the state of: `bare` (it gave no contact: not read
    /// again until it changes), without an ETag, or not kept as it came (both read again after a
    /// day).
    seen: HashMap<Id, HashMap<String, Seen>>,
    /// The cards of contacts that went from the server ([`super::dav_contacts_up`]).
    pub(super) old: super::dav_contacts_up::OldCards,
    /// What the owner is yet to hear of changes that couldn't be sent.
    pub(super) say: Vec<String>,
}

impl Memory {
    pub(super) fn forget(&mut self, account: Id) {
        self.listed.remove(&account);
        self.asked.remove(&account);
        self.turns.remove(&account);
        self.seen.remove(&account);
    }

    /// The account is due again: its last run ended in trouble that says nothing of its contacts,
    /// or before it got to them. The host's own back-off says when.
    pub fn ask_again(&mut self, account: Id) {
        self.asked.remove(&account);
    }

    fn note(&mut self, account: Id, href: &str, seen: Option<Seen>) {
        let cards = self.seen.entry(account).or_default();
        match seen {
            Some(seen) if cards.len() < MAX_SEEN || cards.contains_key(href) => {
                cards.insert(href.to_string(), seen);
            }
            _ => {
                cards.remove(href);
            }
        }
    }
}

/// The contacts folders of `account` that are address books of its contacts server.
fn books(mailbox: &Mailbox, account: Id) -> HashMap<&str, Id> {
    let folders = mailbox.contact_folders.iter().filter(|f| f.account == account && origin_of(&f.remote).is_some());
    folders.map(|f| (f.remote.as_str(), f.id)).collect()
}

/// Its address books are `keep` alone now: the others go from here ([`drop_gone_folders`]). A
/// folder that isn't an address book (left from a sign-in with Microsoft, say) is no business of
/// the contacts server's, and stays.
fn keep_books(mailbox: &mut Mailbox, account: Id, mut keep: Vec<String>) -> (bool, Vec<String>) {
    let others = mailbox.contact_folders.iter().filter(|f| f.account == account && origin_of(&f.remote).is_none());
    keep.extend(others.map(|f| f.remote.clone()));
    drop_gone_folders(mailbox, account, &[JmapContactPlace { owner: FolderOwner::Own, books: keep, ..Default::default() }])
}

/// The address books of the account that are here, whatever its settings say it has: Undo and Redo
/// put the settings back as a step had them, and leave the address books as they are. None when
/// another server keeps its contacts (JMAP, an Exchange server).
pub(super) fn books_here(mailbox: &Mailbox, account: Id) -> Vec<String> {
    if !mailbox.account(account).is_some_and(mailcraft_model::Account::contacts_in_dav) {
        return Vec::new();
    }
    books(mailbox, account).into_keys().map(str::to_string).collect()
}

/// The changes waiting to go to the address books `hrefs` of the account, before those stop being
/// used: the owner is told what became of them ([`unsent_lines`]).
pub(super) fn unsent(mailbox: &Mailbox, account: Id, hrefs: &[String]) -> Vec<(Id, ContactChangeKind)> {
    let folders: HashSet<Id> = books(mailbox, account).into_iter().filter(|(href, _)| hrefs.iter().any(|h| h == href)).map(|(_, id)| id).collect();
    // (A new one that isn't wanted any more is to go from there, as a deleted one is.)
    let kind = |n: &ContactChange| if n.wanted(mailbox) { n.kind } else { ContactChangeKind::Delete };
    mailbox.contact_changes.iter().filter(|n| folders.contains(&n.folder)).map(|n| (n.contact, kind(n))).collect()
}

/// What became of the changes `unsent` once their address books went from here. A line a kind,
/// with how many, however many there were.
pub(super) fn unsent_lines(mailbox: &Mailbox, unsent: &[(Id, ContactChangeKind)]) -> Vec<String> {
    let deleted = unsent.iter().filter(|(_, kind)| *kind == ContactChangeKind::Delete).count();
    let here = |id: Id| mailbox.contact(id).is_some_and(|c| c.folder == 0);
    let kept = unsent.iter().filter(|(id, kind)| *kind != ContactChangeKind::Delete && here(*id)).count();
    let back = unsent.len() - deleted - kept;
    let mut lines = Vec::new();
    if kept > 0 {
        lines.push(said!("Contacts kept on this computer, because what was changed in them wasn't sent: {n}.", n = kept).to_string());
    }
    if back > 0 {
        lines.push(said!("Contacts that stay where they were, because they weren't moved to the server yet: {n}.", n = back).to_string());
    }
    if deleted > 0 {
        lines.push(said!("Contacts deleted here that may still be on the server, because it wasn't told: {n}.", n = deleted).to_string());
    }
    lines
}

/// The address books `hrefs` of the account go from here (its settings were taken away or name
/// another server), with their contacts; one with a change not sent yet stays on this computer.
/// Whether anything went.
pub(super) fn forget_books(s: &mut Session, account: Id, hrefs: &HashSet<&str>) -> bool {
    let stay = books(&s.mailbox, account).into_keys().filter(|href| !hrefs.contains(href)).map(str::to_string).collect();
    let gone = keep_books(&mut s.mailbox, account, stay).0;
    s.dav_contacts.listed.remove(&account);
    s.dav_contacts.ask_again(account);
    if let Some(seen) = s.dav_contacts.seen.get_mut(&account) {
        seen.retain(|_, r| !hrefs.contains(r.collection.as_str()));
    }
    sweep_cards(s, account);
    gone
}

/// The account's contacts aren't kept on a contacts server any more, and stay here: what is kept
/// beside them for reading it goes.
pub(super) fn forget_cards(s: &mut Session, account: Id) {
    s.dav_contacts.forget(account);
    sweep_cards(s, account);
}

/// Lets go of the cards of contacts that aren't here any more, nor waiting to go from the server.
fn sweep_cards(s: &Session, account: Id) {
    let Some(file) = s.path.as_deref() else { return };
    let waiting = s.mailbox.contact_changes.iter().filter(|n| n.account == account && !n.remote.is_empty()).map(|n| n.remote.clone());
    let contacts = s.mailbox.contacts.values().filter(|c| c.origin.account == account && !c.origin.id.is_empty());
    sweep(file, account, &contacts.map(|c| c.origin.id.clone()).chain(waiting).collect());
}

// ---- asking ---------------------------------------------------------------------------------

pub(super) fn request(s: &mut Session, v: &Value) -> CmdResult {
    let wanted = v.get("account").and_then(Value::as_u64);
    let skip: HashSet<u64> =
        v.get("skip").and_then(Value::as_array).map(|list| list.iter().take(1_000).filter_map(Value::as_u64).collect()).unwrap_or_default();
    let now = s.now();
    let last = |id: Id| s.dav_contacts.asked.get(&id).copied();
    let changed: HashSet<Id> = super::dav_contacts_up::waiting(s).collect();
    let due = |id: Id| changed.contains(&id) || last(id).is_none_or(|at| now.saturating_sub(at) >= EVERY || at > now);
    if !s.mailbox.accounts.iter().any(mailcraft_model::Account::contacts_in_dav) {
        return Err(fail("no account has a contacts server"));
    }
    let account = s
        .mailbox
        .accounts
        .iter()
        .filter(|a| a.contacts_in_dav() && !skip.contains(&a.id) && wanted.map_or_else(|| due(a.id), |id| id == a.id))
        .min_by_key(|a| (s.dav_contacts.turns.get(&a.id).map_or(0, |(place, _)| *place), a.id));
    let Some(id) = account.map(|a| a.id) else { return Ok(json!({"ask": null})) };
    // (What the owner changed goes first, and alone: the next turn reads.)
    let writes = super::dav_contacts_up::writes(s, id);
    let messages = std::mem::take(&mut s.dav_contacts.say);
    if writes.is_empty() {
        start_afresh(s, id);
    }
    let account = s.mailbox.account(id).ok_or_else(|| fail("no such account"))?;
    let Some(server) = account.dav.as_ref() else { return Ok(json!({"ask": null})) };
    if !writes.is_empty() {
        return Ok(json!({"ask": DavAsk { writes, ..ask_of(s, account, server) }, "messages": messages}));
    }
    let listed = s.dav_contacts.listed.get(&id).copied().unwrap_or(0);
    let here = books(&s.mailbox, id);
    let states: Vec<&DavCollectionState> =
        server.collections.iter().filter(|c| c.contacts && here.contains_key(c.href.as_str())).take(DavServer::MAX_COLLECTIONS).collect();
    let list_homes =
        v.get("relist").and_then(Value::as_bool).unwrap_or(false) || states.is_empty() || now.saturating_sub(listed) >= RELIST_AFTER || listed > now;
    let mut collections: Vec<DavAskCollection> = states
        .iter()
        .map(|c| DavAskCollection { href: c.href.clone(), sync_token: c.sync_token.clone(), ctag: c.ctag.clone(), known: Vec::new() })
        .collect();
    // (Each in its turn is the first: one that uses up what a run brings, every time, keeps none
    // of the others waiting for good.)
    let times = s.dav_contacts.turns.get(&id).map_or(0, |(_, times)| *times);
    let first = times.checked_rem(collections.len()).unwrap_or(0);
    collections.rotate_left(first);
    let by_folder: HashMap<Id, usize> =
        collections.iter().enumerate().filter_map(|(at, c)| here.get(c.href.as_str()).map(|folder| (*folder, at))).collect();
    let cards = s.path.as_deref().map(|file| Cards::open(file, id));
    let none = HashMap::new();
    let seen = s.dav_contacts.seen.get(&id).unwrap_or(&none);
    let recent = |href: &str| seen.get(href).is_some_and(|r| r.at <= now && now.saturating_sub(r.at) < REREAD_AFTER);
    // What gave no contact is here too, as far as fetching goes (and before the contact of an
    // earlier version, which it would otherwise be fetched again for at every read).
    for (href, r) in seen.iter().filter(|(_, r)| r.bare) {
        let Some(ask) = collections.iter_mut().find(|c| c.href == r.collection) else { continue };
        if r.etag.is_empty() && !recent(href) {
            // (Read again, as a contact without a version is below.)
            (ask.sync_token, ask.ctag) = (String::new(), String::new());
        } else if ask.known.len() < MAX_KNOWN {
            ask.known.push(DavKnown { href: href.clone(), etag: r.etag.clone() });
        }
    }
    for c in s.mailbox.contacts.values().filter(|c| c.origin.account == id && !c.origin.id.is_empty()) {
        let (Some(at), href, etag) = (by_folder.get(&c.folder), &c.origin.id, &c.origin.change_key) else { continue };
        let Some(ask) = collections.get_mut(*at) else { continue };
        if ask.known.len() >= MAX_KNOWN || seen.get(href).is_some_and(|r| r.bare) {
            continue;
        }
        let kept = cards.as_ref().is_none_or(|cards| cards.has(href));
        if (etag.is_empty() || !kept) && !recent(href) {
            // Read again: with nothing to go on from, the address book is listed whole and what
            // isn't known is fetched.
            (ask.sync_token, ask.ctag) = (String::new(), String::new());
        } else {
            ask.known.push(DavKnown { href: href.clone(), etag: etag.clone() });
        }
    }
    // (Deleted here and not yet there: nothing new of it is wanted.)
    for n in s.mailbox.contact_changes.iter().filter(|n| n.account == id && n.kind == ContactChangeKind::Delete) {
        if let Some(ask) = by_folder.get(&n.folder).and_then(|at| collections.get_mut(*at))
            && ask.known.len() < MAX_KNOWN
        {
            ask.known.push(DavKnown { href: n.remote.clone(), etag: n.base.as_deref().map(|b| b.origin.change_key.clone()).unwrap_or_default() });
        }
    }
    let no_room = s.mailbox.contact_folders.iter().filter(|f| f.account == id).count() >= MAX_CONTACT_FOLDERS;
    let ask = DavAsk { list_homes, collections, no_room, ..ask_of(s, account, server) };
    s.dav_contacts.asked.insert(id, now);
    let place = s.dav_contacts.turns.values().map(|(place, _)| *place).max().unwrap_or(0).saturating_add(1);
    s.dav_contacts.turns.insert(id, (place, times.wrapping_add(1)));
    Ok(json!({"ask": ask, "messages": messages}))
}

/// The address books that passed a changed card over ([`DavCollectionState::afresh`]) have nothing
/// to go on from once no deletion waits for them: they are listed whole then.
fn start_afresh(s: &mut Session, account: Id) {
    let deletes = s.mailbox.contact_changes.iter().filter(|n| n.kind == ContactChangeKind::Delete);
    let waits: HashSet<Id> = deletes.map(|n| n.folder).collect();
    let free: HashSet<String> =
        books(&s.mailbox, account).into_iter().filter(|(_, f)| !waits.contains(f)).map(|(href, _)| href.to_string()).collect();
    let Some(dav) = s.mailbox.account_mut(account).ok().and_then(|a| a.dav.as_mut()) else { return };
    for c in dav.collections.iter_mut().filter(|c| c.contacts && c.afresh && free.contains(&c.href)) {
        (c.sync_token, c.ctag, c.afresh) = (String::new(), String::new(), false);
        s.dirty = true;
    }
}

/// What every job of the account's contacts says: whose it is, its homes and how to sign in.
fn ask_of(s: &Session, account: &Account, server: &DavServer) -> DavAsk {
    DavAsk {
        account: account.id,
        email: account.email.trim().to_string(),
        username: if server.username.trim().is_empty() { account.email.trim().to_string() } else { server.username.trim().to_string() },
        trusted: server.trusted.clone(),
        homes: server.contact_homes.clone(),
        contacts: true,
        server: server.identity(&account.email),
        generation: s.dav_generation.get(&account.id).copied().unwrap_or(0),
        ..Default::default()
    }
}

// ---- taking in ------------------------------------------------------------------------------

pub(super) fn take_in(s: &mut Session, download: &DavDownload) -> Result<Took, CmdError> {
    let (account, server) = settings_of(s, download)?;
    if !s.mailbox.account(account).is_some_and(mailcraft_model::Account::contacts_in_dav) {
        return Err(fail("this account has no contacts server"));
    }
    let mut took = Took::default();
    super::dav_contacts_up::take_in(s, account, &download.written, &mut took)?;
    let now = s.now();
    let mut cards = s.path.as_deref().map(|file| Cards::open(file, account));
    let origins: HashSet<String> = server.contact_homes.iter().filter_map(|h| origin_of(h)).collect();
    let ok_book = |href: &str| DavServer::check_home(href).is_ok() && origin_of(href).is_some_and(|o| origins.contains(&o));
    let mut changed = false;
    if let Some(listing) = &download.listing {
        changed |= take_listing(s, account, listing, &ok_book, &mut took)?;
        if listing.complete {
            s.dav_contacts.listed.insert(account, now);
        }
    }
    let mut room = Room::default();
    for c in s.mailbox.contacts.values().filter(|c| c.origin.account == account && !c.origin.id.is_empty()) {
        room.put(c.origin.id.clone(), text_size(c));
    }
    let mut done: HashSet<&str> = HashSet::new();
    // (A run that brought all it may stopped before the address books after it.)
    let mut more = download.problem == DavProblem::Limits && download.collections.iter().any(|c| !c.changes.is_empty());
    for read in download.collections.iter().take(DavServer::MAX_COLLECTIONS) {
        if read.state != DavReadState::Read {
            continue;
        }
        let state = s.mailbox.account(account).and_then(|a| a.dav.as_ref()).and_then(|d| d.collections.iter().find(|c| c.href == read.href));
        let folder = books(&s.mailbox, account).get(read.href.as_str()).copied();
        let (Some(state), Some(folder)) = (state.filter(|c| c.contacts && ok_book(&c.href)).cloned(), folder) else {
            took.skipped += 1;
            continue;
        };
        // (One read twice in one download is taken in once.)
        if !done.insert(read.href.as_str()) {
            took.skipped += 1;
            continue;
        }
        let before = (took.added, took.updated, took.removed);
        let all = take_read(s, Book { account, folder, state: &state, now }, read, &mut cards, &mut room, &mut took)?;
        let altered = before != (took.added, took.updated, took.removed);
        changed |= altered;
        // (Beside a card the server fails with every time, the deletions of its page come again at
        // every read, and are nothing new.)
        let brought = if download.problem == DavProblem::ServerErrors { altered } else { !read.changes.is_empty() };
        more |= !read.complete && brought;
        if !all {
            continue;
        }
        let kept = |t: &String| if t.chars().count() <= DavServer::MAX_TOKEN { t.clone() } else { String::new() };
        let (token, tag) = (kept(&read.sync_token), kept(&read.ctag));
        if let Some(c) = s.mailbox.account_mut(account)?.dav.as_mut().and_then(|d| d.collections.iter_mut().find(|c| c.href == read.href)) {
            let tag = if read.complete { tag } else { c.ctag.clone() };
            // (One that stopped short with nothing to go on from leaves the token where it was.)
            let token = if read.complete || !token.is_empty() { token } else { c.sync_token.clone() };
            // (Part of the way, though nothing was new here: the rest isn't left for a quarter of an hour.)
            more |= !read.complete && token != c.sync_token;
            if (&c.sync_token, &c.ctag) != (&token, &tag) {
                (c.sync_token, c.ctag) = (token, tag);
                changed = true;
            }
        }
    }
    if more && !took.full {
        // It goes on at the next turn, not in a quarter of an hour.
        s.dav_contacts.asked.remove(&account);
    }
    drop(cards);
    if download.listing.as_ref().is_some_and(|l| l.complete && !l.capped) {
        sweep_cards(s, account);
    }
    if changed {
        s.dirty = true;
        s.mailbox_changed();
    }
    if download.problem != DavProblem::None {
        // (Nothing that names the account or the server.)
        log::info!("a contacts server's read ended early: {:?}", download.problem);
    }
    Ok(took)
}

/// A download of the address book `state` into its folder: made, or brought up to date, with
/// nothing in it yet.
pub(super) fn download_of(account: Id, state: &DavCollectionState, writes: bool) -> ContactsDownload {
    let folder = RemoteContactFolder { id: state.href.clone(), name: state.name.clone(), writable: may_write(state, writes), ..Default::default() };
    ContactsDownload { account, folder: Some(folder), ..Default::default() }
}

/// Whether contacts of the address book may be changed here: changes may go up at all
/// ([`Session::dav_writes_on`]), and the server says the owner may (one that says nothing is taken
/// to say no).
fn may_write(state: &DavCollectionState, on: bool) -> bool {
    on && !state.read_only
}

/// The person `change` brings, as kept here and as the merge takes it: none for a card that is
/// nobody (a group), can't be read, or is past a cap.
pub(super) fn person_of(change: &DavChange) -> Option<(Contact, RemoteContact)> {
    let raw = change.raw.as_deref().filter(|r| r.len() <= MAX_READ && change.etag.len() <= MAX_KEY)?;
    let ServerCard::Person(c) = mailcraft_vcard::read_card(raw) else { return None };
    let mut remote = RemoteContact { id: change.href.clone(), change_key: change.etag.clone(), ..RemoteContact::of(&c) };
    remote.tidy();
    let here = super::remote::contact_from_remote(&remote);
    (!here.name().is_empty()).then_some((here, remote))
}

/// The address books the homes list: each is a contacts folder here. One no longer listed goes
/// only when the listing is whole: it went to its end, nothing was capped, and every address book
/// in it was taken in. Whether anything changed.
fn take_listing(s: &mut Session, account: Id, listing: &DavListing, ok_book: &dyn Fn(&str) -> bool, took: &mut Took) -> Result<bool, CmdError> {
    let mut whole = listing.complete && !listing.capped && listing.calendars.len() <= DavServer::MAX_COLLECTIONS;
    let mut listed: Vec<DavCollectionState> = Vec::new();
    for book in listing.calendars.iter().take(DavServer::MAX_COLLECTIONS) {
        if !ok_book(&book.href) || book.href.len() > MAX_KEY {
            took.skipped += 1;
            whole = false;
        } else if listed.iter().all(|l| l.href != book.href) {
            // (No control or format character.)
            let name = mailcraft_names::incoming(&book.name, mailcraft_model::MAX_NAME).unwrap_or_default();
            listed.push(DavCollectionState {
                href: book.href.clone(),
                name: if name.trim().is_empty() { "Contacts".to_string() } else { name.trim().to_string() },
                contacts: true,
                read_only: book.read_only,
                components: book.components.iter().take(16).cloned().collect(),
                ..Default::default()
            });
        }
    }
    let mut changed = false;
    if whole {
        let keep: HashSet<&str> = listed.iter().map(|l| l.href.as_str()).collect();
        let contacts = s.mailbox.contacts.len();
        let (gone, lines) = keep_books(&mut s.mailbox, account, keep.iter().map(|h| h.to_string()).collect());
        took.removed += contacts.saturating_sub(s.mailbox.contacts.len());
        took.messages.extend(lines);
        changed |= gone;
        if let Some(d) = s.mailbox.account_mut(account)?.dav.as_mut() {
            let had = d.collections.len();
            d.collections.retain(|c| !c.contacts || keep.contains(c.href.as_str()));
            changed |= had != d.collections.len();
        }
        if let Some(seen) = s.dav_contacts.seen.get_mut(&account) {
            seen.retain(|_, r| keep.contains(r.collection.as_str()));
        }
    }
    let here: HashSet<String> = books(&s.mailbox, account).into_keys().map(str::to_string).collect();
    for book in listed {
        let Some(d) = s.mailbox.account_mut(account)?.dav.as_mut() else { break };
        let fits = d.collections.len() < DavServer::MAX_COLLECTIONS;
        match d.collections.iter_mut().find(|c| c.contacts && c.href == book.href) {
            Some(c) => {
                if (&c.name, c.read_only, &c.components) != (&book.name, book.read_only, &book.components) {
                    (c.name, c.read_only, c.components) = (book.name.clone(), book.read_only, book.components.clone());
                    changed = true;
                }
                // (Its folder went, and its contacts with it: what was read of it is read again.)
                if !here.contains(&c.href) && !(c.sync_token.is_empty() && c.ctag.is_empty()) {
                    (c.sync_token, c.ctag) = (String::new(), String::new());
                    changed = true;
                }
            }
            None if fits => {
                d.collections.push(book.clone());
                changed = true;
            }
            None => {
                (took.skipped, took.full) = (took.skipped.saturating_add(1), true);
                continue;
            }
        }
        let download = download_of(account, &book, s.dav_writes_on());
        match merge_contacts(&mut s.mailbox, &download) {
            Ok(merged) if merged.checked => (took.calendars, changed) = (took.calendars.saturating_add(1), true),
            Ok(_) => {}
            Err(_) => (took.skipped, took.full) = (took.skipped.saturating_add(1), true),
        }
    }
    Ok(changed)
}

/// What the account's contacts from its server take up here: their text in bytes, by address.
/// Both how many and how much are capped.
#[derive(Default)]
struct Room {
    sizes: HashMap<String, usize>,
    text: usize,
}

impl Room {
    fn put(&mut self, href: String, size: usize) {
        self.text = self.text.saturating_add(size).saturating_sub(self.sizes.insert(href, size).unwrap_or(0));
    }

    fn drop_one(&mut self, href: &str) {
        self.text = self.text.saturating_sub(self.sizes.remove(href).unwrap_or(0));
    }

    /// Whether a contact of `size` finds room in place of what is under `href`.
    fn takes(&self, href: &str, size: usize) -> bool {
        let old = self.sizes.get(href);
        (old.is_some() || self.sizes.len() < MAX_ACCOUNT_RESOURCES)
            && self.text.saturating_sub(old.copied().unwrap_or(0)).saturating_add(size) <= MAX_ACCOUNT_TEXT
    }
}

/// The text of a contact, in bytes.
fn text_size(c: &Contact) -> usize {
    let names = [&c.display_name, &c.first, &c.middle, &c.last, &c.nickname, &c.company, &c.title, &c.department, &c.notes];
    let labeled = c.emails.iter().chain(&c.phones).map(|l| l.label.len().saturating_add(l.value.len()));
    let places = c.addresses.iter().map(|a| [&a.label, &a.street, &a.city, &a.region, &a.postal_code, &a.country].iter().map(|t| t.len()).sum());
    names
        .iter()
        .map(|t| t.len())
        .chain(labeled)
        .chain(places)
        .chain(c.websites.iter().chain(&c.categories).map(String::len))
        .fold(0, usize::saturating_add)
}

/// The address book a read is of, and where its contacts go.
struct Book<'a> {
    account: Id,
    folder: Id,
    state: &'a DavCollectionState,
    now: i64,
}

/// Takes in what one address book's read brought. Whether all of it was (or can never be: an
/// address outside the book, a card that can't be read): the read's token may then be kept.
fn take_read(s: &mut Session, book: Book<'_>, read: &DavRead, cards: &mut Option<Cards>, room: &mut Room, took: &mut Took) -> Result<bool, CmdError> {
    let Book { account, folder, state, now } = book;
    let mut all = read.changes.len() <= MAX_CHANGES;
    let mut passed = false;
    let mut download = ContactsDownload { read_at: now, ..download_of(account, state, s.dav_writes_on()) };
    // (A later page may name an address again, deleted and there again or the other way round: the
    // last word stands, so that what is there again is the contact it was, with the owner's change
    // that waits for it.)
    let named: HashMap<&str, usize> = read.changes.iter().take(MAX_CHANGES).enumerate().map(|(n, c)| (c.href.as_str(), n)).collect();
    let mut went: HashSet<&str> = HashSet::new();
    for (n, change) in read.changes.iter().take(MAX_CHANGES).enumerate() {
        let href = change.href.as_str();
        if !within(&state.href, href) {
            took.skipped += 1;
            continue;
        }
        if named.get(href) != Some(&n) {
            if change.gone {
                went.insert(href);
            }
            continue;
        }
        if change.gone {
            download.gone.push(change.href.clone());
            super::dav_contacts_up::keep_old(s, account, href);
            room.drop_one(href);
            s.dav_contacts.note(account, href, None);
            if let Some(cards) = cards.as_mut() {
                cards.drop_one(href);
            }
            continue;
        }
        let raw = change.raw.as_deref().filter(|r| r.len() <= MAX_READ && change.etag.len() <= MAX_KEY);
        let seen = |bare| Seen { collection: state.href.clone(), etag: change.etag.clone(), at: now, bare };
        let (Some((contact, remote)), Some(raw)) = (person_of(change), raw) else {
            // Nobody this can show: what is here of it stays, and it isn't read again until it
            // changes. (An ETag past the cap is none: read again after a day.) But for a contact
            // that was deleted before this came in its place: one with no change of the owner's, which
            // is settled with the card that is there when it goes.
            took.skipped += 1;
            let waits = || s.mailbox.contact_changes.iter().any(|n| n.account == account && n.remote == href);
            if went.contains(href) && !waits() {
                download.gone.push(change.href.clone());
                super::dav_contacts_up::keep_old(s, account, href);
            }
            let mut seen = seen(true);
            if seen.etag.len() > MAX_KEY {
                seen.etag.clear();
            }
            s.dav_contacts.note(account, href, Some(seen));
            continue;
        };
        let size = text_size(&contact);
        if !room.takes(href, size) {
            (took.skipped, took.full, all) = (took.skipped.saturating_add(1), true, false);
            continue;
        }
        room.put(change.href.clone(), size);
        download.contacts.push(remote);
        // (Deleted or moved here and not yet there: the card it was deleted as stays, to make the
        // moved one from and to see whether somebody changed it since. One that did change isn't
        // taken in, so it is read again once the deletion doesn't wait: the contact may be back.)
        let going = s.mailbox.contact_changes.iter().find(|n| n.kind == ContactChangeKind::Delete && n.account == account && n.remote == href);
        passed |= going.is_some_and(|n| n.base.as_deref().is_none_or(|b| b.origin.change_key != change.etag));
        let kept = cards.as_mut().is_none_or(|cards| (going.is_some() && cards.has(href)) || cards.keep(href, &change.etag, raw));
        s.dav_contacts.note(account, href, (change.etag.is_empty() || !kept).then(|| seen(false)));
    }
    if passed && let Some(d) = s.mailbox.account_mut(account)?.dav.as_mut() {
        d.collections.iter_mut().filter(|c| c.contacts && c.href == state.href).for_each(|c| c.afresh = true);
    }
    // What a whole listing of the address book doesn't name is gone.
    let mut emptied = false;
    if let Some(members) = read.members.as_ref().filter(|m| m.len() <= MAX_RESOURCES) {
        let present: HashSet<&str> = members.iter().map(String::as_str).chain(named.keys().copied()).collect();
        let here: Vec<String> =
            s.mailbox.contacts.values().filter(|c| c.folder == folder && c.origin.account == account).map(|c| c.origin.id.clone()).collect();
        let gone: Vec<String> = here.iter().filter(|href| !href.is_empty() && !present.contains(href.as_str())).cloned().collect();
        // (A listing that takes all there is is believed, but its token isn't kept: the next
        // read looks again.)
        emptied = !gone.is_empty() && gone.len() == here.len();
        for href in &gone {
            super::dav_contacts_up::keep_old(s, account, href);
            room.drop_one(href);
            if let Some(cards) = cards.as_mut() {
                cards.drop_one(href);
            }
        }
        download.gone.extend(gone);
        if let Some(seen) = s.dav_contacts.seen.get_mut(&account) {
            seen.retain(|href, r| r.collection != state.href || present.contains(href.as_str()));
        }
    }
    let merged = merge_contacts(&mut s.mailbox, &download)?;
    took.added += merged.added;
    took.updated += merged.updated;
    took.removed += merged.removed;
    took.skipped += merged.skipped;
    took.messages.extend(merged.messages);
    Ok(all && !emptied)
}
