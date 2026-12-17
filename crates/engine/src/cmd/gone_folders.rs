// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An IMAP account's folders that its server no longer lists: renamed or deleted there by
//! another program (#2208). See [`settle`].

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use mailcraft_model::sync::{RemoteFlags, same_category};
use mailcraft_model::{Action, FlagStatus, FolderKind, Id, Importance, MailIdentity, Mailbox, Message, PREVIEW_CHARS, Pending};

use super::account::{MAX_NUMBERED, numbered, waiting_messages};

/// Complete listings in a row that must leave a folder out before it is taken for gone: one
/// may be wrong once ([`mailcraft_model::Folder::unlisted_runs`]).
const GONE_AFTER: u8 = 2;

/// Most names one line names; the rest are counted.
const MAX_NAMED: usize = 10;

/// Most messages of the same Message-ID looked at as a message's copy.
const MAX_ALIKE: usize = 8;

/// What becomes of `account`'s folders that [`GONE_AFTER`] complete listings in a row left out.
/// Called by the host's last piece of a run that went through without a problem and listed every
/// folder. Fail-closed; when in doubt a folder stays. The invariants:
/// - Nothing is settled until every folder the server lists has been read whole here (no gap the
///   limit left, no message that keeps failing), and this run read each to its end: before that,
///   a renamed folder's mail may not have come down under its new name.
/// - Another user's or a shared folder (RFC 2342), or one neither a listing nor the server's
///   namespaces have said whose it is, is never settled, and never holds a copy: what is there
///   is theirs to delete.
/// - A message whose Gmail category was changed here and not sent has no copy.
/// - A kept tree that would be too deep under `Kept from` stays as it is. A reply or forward not
///   sent yet that answers a message that goes answers its copy.
/// - Nothing the owner has is lost. A message goes only when the account has its copy, a message
///   of the server's in a folder the server still lists (not in Deleted Items or Junk, nor
///   anywhere under them, with nothing waiting to move or delete it), found by Gmail's id or by
///   the Message-ID with the same sender, date, subject and people, and the same content: the
///   same attachments and every part byte for byte, or the same preview when either is only a
///   preview here.
///   What it keeps only here ([`Local`]: categories, follow-up, due date, completed flag,
///   importance, pin, warnings dismissed, a to-do made of it) goes to the copy; when the copy has
///   a value of its own that differs, or another message here gave that copy something else, it
///   isn't taken for its copy.
/// - A message changed here that the server wasn't told of (read, flag, attachments removed),
///   one never on the server, one put back after a refused copy, one snoozed, has no copy.
/// - Each gone folder is taken with everything under it. Whatever under it is still listed, is
///   not an ordinary folder (a standard folder never goes), or follows no server mailbox, keeps
///   it all as it is. So does anything still owed to the server: a change waiting to go up out of
///   its mailbox, a move or a placing into it, a copy made into it, a message being moved out.
/// - Gone folders whose mail all has a copy (or that are empty) are removed, with that mail.
///   Those holding mail without one become folders of this computer's, under `Kept from
///   <address>`, with that mail (no longer the server's: never made there again); what of it is
///   only a preview here is marked incomplete.
/// - A rule that files into a folder that went, or was kept on this computer, is turned off:
///   it would file the server's new mail out of the account, or nowhere.
///
/// Returns the lines that tell the owner, and whether anything changed.
pub(super) fn settle(mb: &mut Mailbox, account: Id, lang: mailcraft_i18n::Lang) -> (Vec<String>, Option<HashMap<Id, Id>>) {
    let gone: HashSet<Id> = mb.folders.iter().filter(|f| f.account == account && f.unlisted_runs >= GONE_AFTER).map(|f| f.id).collect();
    if gone.is_empty() {
        return (Vec::new(), None);
    }
    // One pass over the folders and one over the messages (#991: thousands of folders).
    let owed: HashSet<&str> = mb.pending.iter().filter(|p| p.account() == account).map(|p| p.source().0).collect();
    let deleting: HashSet<(&str, u32)> =
        mb.pending.iter().filter(|p| p.account() == account && matches!(p, Pending::Delete { .. })).map(Pending::source).collect();
    let mut children: HashMap<Id, Vec<Id>> = HashMap::new();
    let mut names: HashMap<Id, &str> = HashMap::new();
    let mut tops: Vec<Id> = Vec::new();
    let (mut can_go, mut stuck, mut holds_copies) = (HashSet::new(), HashSet::new(), HashMap::new());
    let mut caught_up = true;
    let mut up: HashMap<Id, (Option<Id>, FolderKind)> = HashMap::new();
    for f in mb.folders.iter().filter(|f| f.account == account) {
        up.insert(f.id, (f.parent, f.kind));
        if let Some(parent) = f.parent {
            children.entry(parent).or_default().push(f.id);
        }
        if gone.contains(&f.id) {
            names.insert(f.id, f.name.as_str());
            if f.parent.is_none_or(|p| !gone.contains(&p)) {
                tops.push(f.id);
            }
            // Another user's or a shared folder that went is theirs to have gone, or the owner's
            // rights to it: it stays as it is, as does one no listing has said of.
            if f.kind == FolderKind::Custom && !f.remote.is_empty() && f.theirs == Some(false) {
                can_go.insert(f.id);
            }
            if owed.contains(f.remote.as_str()) {
                stuck.insert(f.id);
            }
        } else if !f.remote.is_empty() && !f.unlisted && !f.holds_only {
            caught_up &= f.whole == Some(true) && f.uid_gaps.is_empty() && f.failing.is_empty();
            // A copy in another's or a shared folder is theirs: they may delete it.
            if f.theirs == Some(false) {
                holds_copies.insert(f.id, f.remote.as_str());
            }
        }
    }
    if !caught_up {
        return (Vec::new(), None);
    }
    // Not in Deleted Items or Junk, nor anywhere under them (a folder deleted here goes under
    // Deleted Items as it is): what is there is on its way out.
    let in_bin = |id: Id| {
        let mut at = Some(id);
        for _ in 0..=mailcraft_model::MAX_FOLDER_DEPTH {
            let Some((parent, kind)) = at.and_then(|id| up.get(&id)) else { return false };
            if matches!(kind, FolderKind::Deleted | FolderKind::Junk) {
                return true;
            }
            at = *parent;
        }
        true
    };
    holds_copies.retain(|id, _| !in_bin(*id));
    let waiting = waiting_messages(mb, account);
    let copies_made: HashSet<Id> = mb
        .queued
        .iter()
        .filter_map(|q| match q {
            mailcraft_model::Queued::CopyMessage { account: a, copy, .. } if *a == account => Some(*copy),
            _ => None,
        })
        .collect();
    // A message waiting to be placed on another server goes back to the folder it came from
    // when that server refuses it: that folder is still needed, empty or not.
    for q in &mb.queued {
        if let mailcraft_model::Queued::PlaceMessage { from: Some(from), .. } = q
            && gone.contains(from)
        {
            stuck.insert(*from);
        }
    }
    let mut by_gmail: HashMap<u64, Id> = HashMap::new();
    let mut by_message_id: HashMap<&str, Vec<Id>> = HashMap::new();
    let mut held: HashMap<Id, Vec<Id>> = HashMap::new();
    // (Every message in a gone folder, whatever account it says it is of.)
    for m in mb.messages.values() {
        if let Some(remote) = holds_copies.get(&m.folder)
            && m.uid != 0
            && !waiting.contains(&m.id)
            && m.moving_out.is_none()
            && !deleting.contains(&(*remote, m.uid))
        {
            if m.gmail_id != 0 {
                by_gmail.entry(m.gmail_id).or_insert(m.id);
            }
            if !m.message_id.is_empty() {
                let alike = by_message_id.entry(m.message_id.as_str()).or_default();
                if alike.len() < MAX_ALIKE {
                    alike.push(m.id);
                }
            }
        }
        if gone.contains(&m.folder) {
            held.entry(m.folder).or_default().push(m.id);
            if waiting.contains(&m.id) || copies_made.contains(&m.id) || m.moving_out.is_some() {
                stuck.insert(m.folder);
            }
        }
    }
    // The messages that may be `m`'s copy: the same mail, by Gmail's id or by its Message-ID and
    // what it says of itself, and the same content. None for a message changed here.
    let candidates = |m: &Message| -> Vec<Id> {
        let told = m.uid != 0
            && m.returned == 0
            && m.attachments_changed_here.is_none()
            && m.snooze.is_none()
            && m.gmail_category == m.gmail_synced
            && m.synced == Some(RemoteFlags::of(m, m.uid));
        if !told {
            return Vec::new();
        }
        let seen = MailIdentity::of(m);
        let by_id = by_gmail.get(&m.gmail_id).filter(|_| m.gmail_id != 0).copied();
        let alike = by_message_id.get(m.message_id.as_str()).into_iter().flatten().copied().filter(|c| mb.message(*c).is_some_and(|c| seen.fits(c)));
        by_id.into_iter().chain(alike).filter(|c| mb.message(*c).is_some_and(|c| same_mail(m, c))).collect()
    };
    // A `Kept from <address>` that is there already, and the names under it; one is made only
    // for a folder that is kept.
    let of = mb.account(account).cloned();
    let mut kept_in = of.as_ref().and_then(|of| super::graph_switch::kept_folder_there(mb, of));
    let mut taken: HashSet<String> = kept_in
        .as_ref()
        .map(|k| mb.folders.iter().filter(|f| f.parent == Some(k.folder)).map(|f| f.name.to_lowercase()).collect())
        .unwrap_or_default();
    // (One made goes at the top of this computer's folders.)
    let kept_depth = kept_in.as_ref().map_or(1, |k| mb.depth(k.folder));
    // What each copy is to have of what is kept only here, from the trees taken so far: a copy
    // two messages here go to takes the second only when that adds nothing to what the first
    // gave it.
    let mut promised: HashMap<Id, Local> = HashMap::new();
    // The topmost gone folders, each with everything under it, when all of it can be settled; its
    // mail, each message with its copy, or none; and the name it is kept under, if it is.
    let mut units: Vec<(Id, Vec<Id>, Vec<(Id, Id)>, Vec<Id>, Option<String>)> = Vec::new();
    tops.sort_unstable();
    for top in tops {
        // The tree, a level at a time, and how many levels it has.
        let (mut tree, mut level, mut height) = (vec![top], 0, 0usize);
        while level < tree.len() && tree.len() <= mb.folders.len() {
            let next: Vec<Id> = tree.get(level..).unwrap_or_default().iter().filter_map(|f| children.get(f)).flatten().copied().collect();
            (level, height) = (tree.len(), height.saturating_add(1));
            tree.extend(next);
        }
        if !tree.iter().all(|f| can_go.contains(f) && !stuck.contains(f)) {
            continue;
        }
        // What this tree would give the copies: taken only with the tree.
        let mut claims: HashMap<Id, Local> = HashMap::new();
        let (mut carried, mut only_here) = (Vec::new(), Vec::new());
        for id in tree.iter().filter_map(|f| held.get(f)).flatten().copied() {
            let Some(m) = mb.message(id) else { continue };
            let found = candidates(m).into_iter().find_map(|c| {
                let claimed = claims.get(&c).or_else(|| promised.get(&c));
                let base = match claimed {
                    Some(base) => base.clone(),
                    None => Local::of(mb.message(c)?),
                };
                let after = base.with(m)?;
                (claimed.is_none() || after == base).then_some((c, after))
            });
            match found {
                Some((copy, after)) => {
                    claims.insert(copy, after);
                    carried.push((id, copy));
                }
                None => only_here.push(id),
            }
        }
        let mut kept_as = None;
        if !only_here.is_empty() {
            // Under `Kept from` it is one folder further down: one that would be too deep there
            // stays as it is, as does one with no name left.
            if kept_depth.saturating_add(height) > mailcraft_model::MAX_FOLDER_DEPTH {
                continue;
            }
            let name = names.get(&top).copied().unwrap_or_default();
            let Some(free) = (1..=MAX_NUMBERED).map(|n| numbered(name, n)).find(|n| !taken.contains(&n.to_lowercase())) else { continue };
            taken.insert(free.to_lowercase());
            kept_as = Some(free);
        }
        promised.extend(claims);
        units.push((top, tree, carried, only_here, kept_as));
    }
    let names: HashMap<Id, String> = names.into_iter().map(|(id, name)| (id, name.to_string())).collect();
    // Done at once: thousands of folders may go.
    let (mut removed, mut kept): (Vec<String>, Vec<String>) = (Vec::new(), Vec::new());
    let (mut going, mut staying, mut staying_mail) = (HashSet::new(), HashSet::new(), Vec::new());
    // Each message that goes to its copy, by the copy.
    let mut moved_to: HashMap<Id, Id> = HashMap::new();
    // The messages that go with their folders.
    let mut going_mail: HashSet<Id> = HashSet::new();
    let mut renamed: HashMap<Id, String> = HashMap::new();
    for (top, tree, carried, only_here, kept_as) in units {
        let name = names.get(&top).cloned().unwrap_or_default();
        if let Some(free) = kept_as {
            if kept_in.is_none() {
                kept_in = of.as_ref().and_then(|of| super::graph_switch::kept_folder_again(mb, of).ok());
            }
            // No folder to keep them in: nothing is settled, as what was promised the copies
            // counted on these trees too.
            if kept_in.is_none() {
                return (Vec::new(), None);
            }
            renamed.insert(top, free);
            staying.extend(tree);
            staying_mail.extend(only_here);
            kept.push(name);
        } else {
            going_mail.extend(tree.iter().filter_map(|f| held.get(f)).flatten().copied());
            going.extend(tree);
            removed.push(name);
        }
        moved_to.extend(carried);
    }
    let changed = !going.is_empty() || !staying.is_empty();
    // Rules that file into them (#566: a rule moves mail across accounts) are turned off.
    let mut off: Vec<String> = Vec::new();
    for rule in mb.rules.iter_mut().filter(|r| r.enabled) {
        let into = |f: &Id| going.contains(f) || staying.contains(f);
        if rule.actions.iter().any(|a| matches!(a, Action::MoveTo(f) | Action::CopyTo(f) if into(f))) {
            rule.enabled = false;
            off.push(rule.name.clone());
        }
    }
    // What is kept only here goes to the copies; then, in one pass each, the to-dos made of the
    // messages that go follow them to their copies (or are let go of), and the messages go.
    for copy in moved_to.values().copied().collect::<HashSet<Id>>() {
        if let (Some(local), Ok(c)) = (promised.remove(&copy), mb.message_mut(copy)) {
            local.put(c);
        }
    }
    for task in mb.tasks.values_mut() {
        let Some(of) = task.message else { continue };
        if let Some(copy) = moved_to.get(&of) {
            Arc::make_mut(task).message = Some(*copy);
        } else if going_mail.contains(&of) {
            Arc::make_mut(task).message = None;
        }
    }
    // A reply or forward not sent yet answers the copy.
    let answering: Vec<Id> = mb
        .messages
        .values()
        .filter(|m| m.answers.as_ref().is_some_and(|a| moved_to.contains_key(&a.message) || a.also.iter().any(|a| moved_to.contains_key(&a.message))))
        .map(|m| m.id)
        .collect();
    for id in answering {
        if let Ok(m) = mb.message_mut(id)
            && let Some(a) = m.answers.as_mut()
        {
            if let Some(copy) = moved_to.get(&a.message) {
                a.message = *copy;
            }
            for a in &mut a.also {
                if let Some(copy) = moved_to.get(&a.message) {
                    a.message = *copy;
                }
            }
        }
    }
    let gone_mail = |id: &Id| moved_to.contains_key(id) || going_mail.contains(id);
    mb.messages.retain(|id, _| !gone_mail(id));
    mb.pending.retain(|p| !matches!(p, Pending::Move { message, .. } if gone_mail(message)));
    mb.remove_folders(&going.into_iter().collect::<Vec<_>>());
    if let Some(to) = kept_in.as_ref().filter(|_| !staying.is_empty()) {
        // Kept: the owner's names, favourite marks and order; nothing of the server's mailbox.
        for f in mb.folders.iter_mut().filter(|f| staying.contains(&f.id)) {
            if let Some(free) = renamed.remove(&f.id) {
                f.set_parent(Some(to.folder));
                f.name = free;
            }
            f.account = to.account;
            f.remote.clear();
            (f.uid_validity, f.uid_seen, f.uid_from, f.uid_gaps, f.imap_status) = (0, 0, 0, Vec::new(), None);
            (f.limit_left_out, f.all_mail) = (0, false);
            (f.failing, f.whole, f.server, f.unlisted, f.unlisted_runs) = (Default::default(), None, None, false, 0);
            f.awaiting_listing = false;
        }
        for id in staying_mail {
            if let Ok(m) = mb.message_mut(id) {
                let folder = m.folder;
                m.lies_in(folder, to.account, 0, None);
                m.left_gmail_inbox();
                // What is only a preview here can't be fetched any more.
                m.incomplete |= m.unfetched || m.not_downloaded > 0;
                (m.server, m.moving_out, m.returned) = (None, None, 0);
            }
        }
    }
    let kept_name = kept_in.and_then(|k| mb.folder(k.folder)).map(|f| f.name.clone()).unwrap_or_default();
    (said(lang, &removed, &kept, &kept_name, &off), changed.then_some(moved_to))
}

/// The lines that tell the owner what [`settle`] did.
fn said(lang: mailcraft_i18n::Lang, removed: &[String], kept: &[String], kept_in: &str, off: &[String]) -> Vec<String> {
    let named = |names: &[String]| {
        let mut shown: Vec<String> = names.iter().take(MAX_NAMED).map(|n| format!("\"{}\"", super::sync_progress::shown(n))).collect();
        if names.len() > MAX_NAMED {
            shown.push("…".into());
        }
        shown.join(", ")
    };
    let count = |names: &[String]| u64::try_from(names.len()).unwrap_or(u64::MAX);
    let mut said = Vec::new();
    if !removed.is_empty() {
        let n = count(removed);
        let text = lang.tn(
            n,
            "{n} folder was removed because its mail server no longer has it: {names}",
            "{n} folders were removed because their mail server no longer has them: {names}",
        );
        said.push(mailcraft_i18n::fmt(text, &[("n", &n.to_string()), ("names", &named(removed))]));
    }
    if !kept.is_empty() {
        let n = count(kept);
        let text = lang.tn(
            n,
            "{n} folder is no longer on its mail server; it's kept on this computer in \"{kept}\", with the mail only this computer has: {names}",
            "{n} folders are no longer on their mail server; they're kept on this computer in \"{kept}\", with the mail only this computer has: {names}",
        );
        said.push(mailcraft_i18n::fmt(text, &[("n", &n.to_string()), ("kept", &super::sync_progress::shown(kept_in)), ("names", &named(kept))]));
    }
    if !off.is_empty() {
        let n = count(off);
        let text = lang.tn(
            n,
            "{n} rule was turned off because the folder it files into is no longer on the mail server: {names}",
            "{n} rules were turned off because the folders they file into are no longer on the mail server: {names}",
        );
        said.push(mailcraft_i18n::fmt(text, &[("n", &n.to_string()), ("names", &named(off))]));
    }
    said
}

/// Whether `c` holds what `m` does: the same attachments and every part byte for byte, or the same
/// preview when either is only a preview here. Anything taken out of either, or a message only partly
/// here otherwise, is not the same.
fn same_mail(m: &Message, c: &Message) -> bool {
    if m.parts_removed || c.parts_removed || m.incomplete || c.incomplete || m.not_downloaded != c.not_downloaded {
        return false;
    }
    let files = |x: &Message| x.attachments.iter().map(|a| (a.name.clone(), a.mime.clone())).collect::<Vec<_>>();
    if files(m) != files(c) {
        return false;
    }
    // Only a preview of the copy says nothing of the rest of a whole message here.
    if c.unfetched && !m.unfetched {
        return false;
    }
    if m.unfetched {
        let preview = |x: &Message| if x.unfetched { x.body.text.clone() } else { crate::list::preview(x, PREVIEW_CHARS) };
        return preview(m) == preview(c);
    }
    match (content(m), content(c)) {
        (Some(mine), Some(theirs)) => mine.len() == theirs.len() && mine.into_iter().zip(theirs).all(|(a, b)| a.same(b)),
        _ => false,
    }
}

/// A part of a message: its bytes, or the size and SHA-256 they are kept under outside memory.
#[derive(Clone, Copy)]
pub(super) enum Part<'a> {
    Here(&'a [u8]),
    Kept(mailcraft_model::ContentRef),
}

impl Part<'_> {
    pub(super) fn same(self, other: Part<'_>) -> bool {
        match (self, other) {
            (Part::Here(a), Part::Here(b)) => a == b,
            (Part::Kept(a), Part::Kept(b)) => a.len == b.len && a.sha256 == b.sha256,
            // The size first: no hash of a part that can't be the same.
            (Part::Here(bytes), Part::Kept(k)) | (Part::Kept(k), Part::Here(bytes)) => {
                u64::try_from(bytes.len()).is_ok_and(|n| n == k.len) && sha256(bytes).is_some_and(|h| h == k.sha256)
            }
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn sha256(bytes: &[u8]) -> Option<[u8; 32]> {
    Some(crate::words::sha256(bytes))
}

// lean: the browser build keeps nothing outside memory, so this never decides there; a hash
// there would need a dependency for it.
#[cfg(target_arch = "wasm32")]
fn sha256(_: &[u8]) -> Option<[u8; 32]> {
    None
}

/// What a whole message says, part by part: text, HTML, hidden text, the original of a signed or
/// encrypted one, and each attachment. `None` when a part couldn't be brought in.
fn content(m: &Message) -> Option<Vec<Part<'_>>> {
    let kept = m.kept.as_deref();
    if kept.is_some_and(|k| k.failed) {
        return None;
    }
    fn part(bytes: &[u8], kept: Option<mailcraft_model::ContentRef>) -> Part<'_> {
        match kept {
            Some(k) if bytes.is_empty() => Part::Kept(k),
            _ => Part::Here(bytes),
        }
    }
    let mut out = vec![
        part(m.body.text.as_bytes(), kept.and_then(|k| k.text)),
        part(m.body.html.as_deref().unwrap_or_default().as_bytes(), kept.and_then(|k| k.html)),
        part(m.hidden_text.as_bytes(), kept.and_then(|k| k.hidden)),
    ];
    if let Some(original) = &m.original {
        out.push(part(&original.data, original.kept));
    }
    out.extend(m.attachments.iter().map(|a| part(&a.data, a.kept)));
    Some(out)
}

/// What a message keeps on this computer alone, that its server isn't told of (an IMAP server
/// keeps no categories, follow-up, due date, completed flag, importance set here, pin or
/// warnings dismissed): what goes to its copy.
#[derive(Clone, Debug, PartialEq)]
struct Local {
    categories: Vec<String>,
    follow_up: Option<mailcraft_model::FollowUp>,
    flag: FlagStatus,
    flag_due: Option<i64>,
    importance: Importance,
    pinned: bool,
    warnings_dismissed: Vec<String>,
}

impl Local {
    fn of(m: &Message) -> Local {
        Local {
            categories: m.categories.clone(),
            follow_up: m.follow_up,
            flag: m.flag,
            flag_due: m.flag_due,
            importance: m.importance,
            pinned: m.pinned,
            warnings_dismissed: m.warnings_dismissed.clone(),
        }
    }

    /// This, with what `m` keeps only here added; `None` when the two differ (one isn't chosen
    /// over the other). A flag `m` has from its server is the server's, not `m`'s own.
    fn with(&self, m: &Message) -> Option<Local> {
        let mut out = self.clone();
        let same = |a: &[String], b: &[String]| a.len() == b.len() && a.iter().all(|x| b.iter().any(|y| same_category(x, y)));
        if !m.categories.is_empty() {
            if out.categories.is_empty() {
                out.categories.clone_from(&m.categories);
            } else if !same(&m.categories, &out.categories) {
                return None;
            }
        }
        out.follow_up = merged(m.follow_up, out.follow_up)?;
        out.flag_due = merged(m.flag_due, out.flag_due)?;
        out.flag = match (m.flag, out.flag) {
            (a, b) if a == b => b,
            (FlagStatus::Complete, FlagStatus::None) => FlagStatus::Complete,
            (FlagStatus::None, b) => b,
            _ => return None,
        };
        if m.importance != out.importance {
            return None;
        }
        out.pinned |= m.pinned;
        for w in &m.warnings_dismissed {
            if !out.warnings_dismissed.contains(w) {
                out.warnings_dismissed.push(w.clone());
            }
        }
        Some(out)
    }

    fn put(self, c: &mut Message) {
        (c.categories, c.follow_up, c.flag, c.flag_due) = (self.categories, self.follow_up, self.flag, self.flag_due);
        (c.importance, c.pinned, c.warnings_dismissed) = (self.importance, self.pinned, self.warnings_dismissed);
    }
}

/// `mine` added to `theirs`: `None` when both have one and they differ.
fn merged<T: PartialEq>(mine: Option<T>, theirs: Option<T>) -> Option<Option<T>> {
    match (mine, theirs) {
        (Some(a), Some(b)) if a != b => None,
        (Some(a), None) => Some(Some(a)),
        (_, theirs) => Some(theirs),
    }
}
