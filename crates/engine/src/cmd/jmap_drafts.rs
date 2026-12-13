// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Drafts up to a JMAP server that stores every message encrypted (#1523). To any other JMAP server no draft
//! goes: what is written in one stays on this computer.
//!
//! Such a server can change nothing inside a message, so a draft saved again is a new message there: the host
//! encrypts it to the owner and the server imports it. **The one it had before is deleted only once the
//! answer names the new one**, with the next run, and only while it is a draft still, where it was: another
//! program may have sent it. A draft that couldn't go up, or whose answer was lost, waits: it goes again when it is
//! saved again or at the next start (and one that couldn't be encrypted, when the owner's keys were looked at
//! anew), not at every run, and nothing is deleted for it: the server may have it twice, never not at all.
//!
//! What is here stays the draft as it was written: the server's copy of it is never read back over it.

use mailcraft_model::sync::{GraphMessage, JmapDraftDone, JmapDraftUp, MAX_JMAP_DRAFTS, ServerMessage};
use mailcraft_model::{DraftCopy, FolderKind, Id, Mailbox, Message, Queued};

use super::graph_down::ServerIndex;
use crate::Session;

/// The drafts of `account` that wait to go up, the oldest first, [`MAX_JMAP_DRAFTS`] at the most.
pub(super) fn waiting(s: &Session, account: Id) -> Vec<JmapDraftUp> {
    let mb = &s.mailbox;
    if !mb.account(account).is_some_and(|a| a.encrypted_bodies) {
        return Vec::new();
    }
    let drafts = mb.folder_of_kind(account, FolderKind::Drafts).and_then(|id| mb.folder(id));
    let Some((folder, mailbox)) = drafts.and_then(|f| Some((f.id, Mailbox::jmap_mailbox_of(f, account)?.to_string()))) else { return Vec::new() };
    let failed = |m: &Message| {
        let failed = s.jmap_draft_tries.get(&m.id).and_then(|tries| tries.failed);
        failed.is_some_and(|(saves, _)| m.server_draft.as_ref().is_some_and(|sd| sd.saves == saves))
    };
    let mut waiting: Vec<&Message> =
        mb.messages.values().map(AsRef::as_ref).filter(|m| m.account == account && m.folder == folder && goes_up(m) && !failed(m)).collect();
    waiting.sort_by_key(|m| m.id);
    waiting
        .into_iter()
        // (Read whole, its files with it; one that can't be read waits.)
        .filter_map(|m| {
            Some(JmapDraftUp {
                message: m.id,
                saves: m.server_draft.as_ref()?.saves,
                mailbox: mailbox.clone(),
                mime: Box::new(Message::clone(&*s.loaded_message(m.id).ok()?)),
            })
        })
        .take(MAX_JMAP_DRAFTS)
        .collect()
}

/// Whether `m` is a draft written here that waits to go up. (Never one that is to be Encrypted to others: it
/// stays here on every kind of account; nor one whose own text isn't here.)
fn goes_up(m: &Message) -> bool {
    let unreadable = m.kept.as_deref().is_some_and(|kept| kept.failed);
    let here = !m.local_only && !m.unfetched && !unreadable && !m.parts_sealed && !m.sealed_draft;
    m.draft && here && m.encrypt != Some(true) && m.encrypt_with.is_none() && m.server_draft.as_ref().is_some_and(|sd| sd.pending)
}

/// What is known in this session of a draft's going up. Never saved: at the next start each that waits goes again.
#[derive(Clone, Debug, Default)]
pub(crate) struct DraftTries {
    /// The save its server was last known to have stored.
    stored: u32,
    /// The save that couldn't go up, which isn't tried again at every run; and whether that was for want of
    /// encrypting it.
    failed: Option<(u32, bool)>,
    /// Why, as it was last said: once, not at each save.
    why: String,
}

/// Take in what became of a draft of `account` that went up: whether anything changed here.
pub(super) fn done(s: &mut Session, account: Id, done: &JmapDraftDone, said: &mut Vec<String>) -> bool {
    let Some(m) = s.mailbox.message(done.message) else {
        // (Sent or discarded meanwhile, or not this mailbox's: nothing here says the server's copy may go.)
        s.jmap_draft_tries.remove(&done.message);
        return false;
    };
    if m.account != account {
        // In another account since: this copy goes once the draft is stored there.
        let copy = DraftCopy { mailbox: done.mailbox.clone(), after: Some(m.id) };
        return m.draft && !done.id.is_empty() && delete_there(&mut s.mailbox, account, done.id.clone(), copy);
    }
    let tries = s.jmap_draft_tries.entry(done.message).or_default();
    let saved = m.server_draft.as_ref().map(|sd| (sd.saves, sd.pending));
    let as_it_is = saved.is_some_and(|(saves, _)| saves == done.saves);
    // A later save is stored already: this answer is an older run's. (Never that of the draft as it is now,
    // whose saves may have been counted afresh since.)
    let late = done.saves < tries.stored && !as_it_is;
    if done.id.is_empty() {
        let why = done.why.trim_end_matches('.');
        if done.saves > tries.stored || saved == Some((done.saves, true)) {
            tries.failed = Some((done.saves, done.unsealed));
            if tries.why != why {
                tries.why = why.to_string();
                let subject = super::graph_up::shown(&m.subject);
                said.push(format!("Couldn't save the draft {subject} on the server: {why}. It is kept on this computer."));
            }
        }
        return false;
    }
    let copy = |mailbox: &str| DraftCopy { mailbox: mailbox.to_string(), after: None };
    let has = m.server.as_ref().filter(|has| !has.gone && has.id != done.id).map(|has| (has.id.clone(), copy(&has.folder)));
    let same = m.server.as_ref().is_some_and(|has| has.id == done.id);
    // (More saves than it has: it was in another account meanwhile, and they are counted afresh.)
    let other = saved.is_none_or(|(saves, _)| done.saves > saves);
    // It is kept here in another way now (Encrypt was turned on), or what was stored is older than what the
    // server was given since: what was just stored goes again.
    if !m.draft || m.local_only || ((late || other) && !same) {
        return delete_there(&mut s.mailbox, account, done.id.clone(), copy(&done.mailbox));
    }
    if late || other {
        return false;
    }
    *tries = DraftTries { stored: done.saves, ..Default::default() };
    if let Ok(m) = s.mailbox.message_mut(done.message) {
        m.server = Some(ServerMessage { id: done.id.clone(), folder: done.mailbox.clone(), read: Some(true), ..Default::default() });
        // It waits no longer, unless it was saved again since it was taken up.
        if let Some(sd) = m.server_draft.as_mut().filter(|sd| sd.saves == done.saves) {
            sd.pending = false;
        }
    }
    if let Some((old, copy)) = has {
        delete_there(&mut s.mailbox, account, old, copy);
    }
    true
}

impl Session {
    /// The owner's keys were looked at anew, one perhaps added: drafts that couldn't be encrypted go up again
    /// with the next run.
    pub fn own_keys_changed(&mut self) {
        for tries in self.jmap_draft_tries.values_mut() {
            tries.failed = tries.failed.filter(|(_, unsealed)| !unsealed);
        }
    }
}

/// The next run deletes the copy `id` of a draft from the server, if it is one still ([`JmapChange::DestroyDraft`]).
///
/// [`JmapChange::DestroyDraft`]: mailcraft_model::sync::JmapChange::DestroyDraft
pub(super) fn delete_there(mb: &mut Mailbox, account: Id, id: String, copy: DraftCopy) -> bool {
    let waits = mb.queued.iter().any(|q| matches!(q, Queued::DeleteMessage { account: a, id: queued, .. } if *a == account && *queued == id));
    if !waits {
        mb.queued.push(Queued::DeleteMessage { account, id, kept: None, draft: Some(copy) });
    }
    !waits
}

/// What a window of `mailbox` says of the drafts written here (#1523), before it is taken in as any account's is.
///
/// - Such a draft is this computer's: what its server lists is a copy nobody can write on. Whatever is said of its
///   `$draft`, it stays the draft it is, until its copy turns up in Sent, a draft no more: another program
///   sent it. Saved again since, what is here isn't what was sent: it stays a draft, of which the server has
///   nothing.
/// - An older copy that waits to be deleted, and is no draft any more or lies elsewhere, isn't deleted.
pub(super) fn before_window(mb: &mut Mailbox, index: &mut ServerIndex, account: Id, mailbox: &str, window: &mut [GraphMessage]) {
    if mb.queued.iter().any(|q| matches!(q, Queued::DeleteMessage { account: a, draft: Some(_), .. } if *a == account)) {
        let other = |there: &GraphMessage, copy: &DraftCopy| there.draft == Some(false) || (!copy.mailbox.is_empty() && copy.mailbox != mailbox);
        mb.queued.retain(|q| match q {
            Queued::DeleteMessage { account: a, id, draft: Some(copy), .. } if *a == account => {
                !window.iter().any(|there| there.server.id == *id && other(there, copy))
            }
            _ => true,
        });
    }
    let in_sent = mb.folder_by_server(account, mailbox).and_then(|f| mb.folder(f)).is_some_and(|f| f.kind == FolderKind::Sent);
    for there in window {
        let Some(id) = index.find(mb, account, &there.server.id) else { continue };
        let Some(m) = mb.message(id).filter(|m| mb.is_own_jmap_draft(m)) else { continue };
        if !(in_sent && there.draft == Some(false)) {
            there.draft = Some(true);
        } else if m.server_draft.as_ref().is_some_and(|sd| sd.pending)
            && let Ok(m) = mb.message_mut(id)
        {
            m.server = None;
        }
    }
}
