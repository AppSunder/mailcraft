// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Drafts up to a JMAP server that stores every message encrypted (#1523). To any other JMAP server no draft
//! goes: what is written in one stays on this computer.
//!
//! Such a server can change nothing inside a message, so a draft saved again is a new message there: the host
//! encrypts it to the owner and the server imports it. **The one it had before is deleted only once the
//! answer names the new one**, with the next run. A draft whose answer was lost is left as it is until it is
//! saved again, and nothing is deleted for it: the server may have it twice, never not at all.
//!
//! What is here stays the draft as it was written: the server's copy of it is never read back over it.

use mailcraft_model::sync::{JmapDraftDone, JmapDraftUp, MAX_JMAP_DRAFTS, ServerMessage};
use mailcraft_model::{FolderKind, Id, Mailbox, Message, Queued};

use crate::Session;

/// The drafts of `account` that wait to go up, the oldest first, [`MAX_JMAP_DRAFTS`] at the most.
pub(super) fn waiting(s: &Session, account: Id) -> Vec<JmapDraftUp> {
    let mb = &s.mailbox;
    if !mb.account(account).is_some_and(|a| a.encrypted_bodies) {
        return Vec::new();
    }
    let drafts = mb.folder_of_kind(account, FolderKind::Drafts).and_then(|id| mb.folder(id));
    let Some((folder, mailbox)) = drafts.and_then(|f| Some((f.id, Mailbox::jmap_mailbox_of(f, account)?.to_string()))) else { return Vec::new() };
    let mut waiting: Vec<&Message> =
        mb.messages.values().map(AsRef::as_ref).filter(|m| m.account == account && m.folder == folder && goes_up(m)).collect();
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

/// Take in what became of a draft of `account` that went up: whether anything changed here.
pub(super) fn done(s: &mut Session, account: Id, done: &JmapDraftDone, said: &mut Vec<String>) -> bool {
    if done.id.is_empty() {
        let subject = s.mailbox.message(done.message).filter(|m| m.account == account).map(|m| super::graph_up::shown(&m.subject));
        let why = done.why.trim_end_matches('.');
        if let Some(subject) = subject
            && s.jmap_draft_said.insert(account, why.to_string()).as_deref() != Some(why)
        {
            said.push(format!("Couldn't save the draft {subject} on the server: {why}. It is kept on this computer."));
        }
        return settle(&mut s.mailbox, account, done);
    }
    s.jmap_draft_said.remove(&account);
    let mb = &mut s.mailbox;
    let Some(m) = mb.message(done.message).filter(|m| m.account == account) else {
        // (Sent or discarded meanwhile, or not this mailbox's: nothing here says the server's copy may go.)
        return false;
    };
    // It is kept here in another way now (Encrypt was turned on): what was just stored goes again.
    if !m.draft || m.local_only {
        return delete_there(mb, account, done.id.clone());
    }
    let old = m.server.as_ref().filter(|old| !old.gone && old.id != done.id).map(|old| old.id.clone());
    let server = ServerMessage { id: done.id.clone(), folder: done.mailbox.clone(), read: Some(true), ..Default::default() };
    if let Ok(m) = mb.message_mut(done.message) {
        m.server = Some(server);
    }
    if let Some(old) = old {
        delete_there(mb, account, old);
    }
    settle(mb, account, done);
    true
}

/// The draft waits no longer, unless it was saved again since it was taken up.
fn settle(mb: &mut Mailbox, account: Id, done: &JmapDraftDone) -> bool {
    if !mb.message(done.message).is_some_and(|m| m.account == account) {
        return false;
    }
    let Ok(m) = mb.message_mut(done.message) else { return false };
    let Some(sd) = m.server_draft.as_mut().filter(|sd| sd.pending && sd.saves == done.saves) else { return false };
    sd.pending = false;
    true
}

/// The next run deletes `id` from the server.
fn delete_there(mb: &mut Mailbox, account: Id, id: String) -> bool {
    let queued = Queued::DeleteMessage { account, id, kept: None };
    let new = !mb.queued.contains(&queued);
    if new {
        mb.queued.push(queued);
    }
    new
}
