// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! New mail the moment it arrives, on IMAP accounts (#276) and on Exchange server accounts: while
//! the window is open and Send/Receive runs by itself, each account whose server can do IDLE (an
//! Exchange server: send notifications) has a connection kept open to its own server, in its
//! Inbox, by the host ([`Services::idle`]). When the server says there
//! is more mail, the account's Send/Receive is queued, quietly, as a change made here is: it is
//! cheap (the Inbox is read first, and folders that haven't changed are passed over), and it
//! brings the mail through the one way mail comes in.
//!
//! - Only accounts a plain mail-server connection serves, with something to sign in with that is
//!   already in memory (a password entered, a token still good): nothing is asked, no page is
//!   opened and the credential store is not read for this.
//! - Never while Send/Receive is off (`syncMinutes` 0, or working offline): an owner who stopped
//!   the timer is not listened for behind their back. Turning it off, removing the account or
//!   closing the mailbox stops the watch.
//! - A server that can't do IDLE, one that refuses the sign-in, and one whose connection keeps
//!   dropping are left alone for a while ([`retry_after`]); the timer brings their mail as ever.
//! - Nothing of a message passes through here: the watch hears a count and says "more mail".
//!
//! JMAP accounts are watched the same way where the host listens to their server's event source
//! (#1522, [`Services::jmap_push`]: the browser build), under the same rules: with the secret that
//! is in memory or the one the host holds ([`MailApp::jmap_secret`]), never for an account whose
//! server turned its secret down until the owner asks for its Send/Receive (a watch whose session
//! turns the secret down is such a refusal: the secret is forgotten and the owner told, as after a
//! run, [`MailApp::jmap_secret_refused`]), and stopped when its
//! server, its address or its secret change. What the server says changed queues the account's
//! Send/Receive, quietly, once, as new mail on an IMAP account does. An event source that alone turns
//! the secret down, when the session has just let it in, ends the watch as a server without push
//! does ([`IdleEnd::NoIdle`]): the secret still reads the mail, so the account keeps to its timer and
//! is listened to again a day later.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};

use mailcraft_model::sync::{IdleEnd, IdleNote, JmapMailRequest, SyncRequest};
use mailcraft_model::{AccountKind, Id};

use crate::MailApp;
use crate::jmap_mail::JmapJob;

/// A watch the host runs: the flag that stops it, and what it says.
pub struct IdleWatch {
    pub stop: Arc<AtomicBool>,
    pub notes: Receiver<IdleNote>,
}

/// The watches under way, and the accounts left alone for a while.
#[derive(Default)]
pub(crate) struct IdleWatches {
    running: HashMap<Id, IdleWatch>,
    /// What each running watch was started with ([`MailApp::idle_key`]): when it changes, the
    /// watch is stopped and made anew.
    keys: HashMap<Id, u64>,
    /// When (the session's clock, seconds) an account may be watched again, and, for a JMAP account,
    /// what its watch was started with: once its server, its address or its secret change, the wait
    /// is over.
    retry: HashMap<Id, (i64, Option<u64>)>,
}

impl IdleWatches {
    /// Stop every watch (another mailbox took the place of the open one, or the window closes).
    pub(crate) fn stop_all(&mut self) {
        for (_, watch) in self.running.drain() {
            watch.stop.store(true, Ordering::Relaxed);
        }
        self.keys.clear();
        self.retry.clear();
    }

    /// Whether a watch is under way for `account`.
    #[cfg(test)]
    pub(crate) fn watching(&self, account: Id) -> bool {
        self.running.contains_key(&account)
    }
}

impl Drop for IdleWatches {
    fn drop(&mut self) {
        self.stop_all();
    }
}

/// How long an account is left alone (seconds) after its watch ended for `end`.
pub(crate) fn retry_after(end: IdleEnd) -> Option<i64> {
    match end {
        // Asked to stop: nothing to retry; whoever stopped it decides.
        IdleEnd::Stopped => None,
        // A server's abilities change rarely.
        IdleEnd::NoIdle => Some(24 * 3600),
        // The same credentials would be refused again; a run renews or asks, and a new token
        // is a new request.
        IdleEnd::Refused => Some(10 * 60),
        IdleEnd::TooOften => Some(3600),
    }
}

impl MailApp {
    /// Every frame: start the watches that should be running, hear the ones that are, and queue
    /// the Send/Receive of an account that has new mail.
    pub(crate) fn idle_tick(&mut self) {
        let now = self.session.now();
        let wanted = self.idle_wanted();
        // Those no longer wanted stop: the timer was turned off, the account removed, the
        // mailbox changed.
        // Nor does one whose account was edited (server, security, user name, sign-in) or whose
        // secret has left memory (signed out, forgotten by the edit): it would go on signing in
        // to what the owner changed.
        let gone: Vec<Id> =
            self.idle.running.keys().copied().filter(|id| !wanted.contains(id) || self.idle.keys.get(id) != self.idle_key(*id).as_ref()).collect();
        for id in gone {
            if let Some(watch) = self.idle.running.remove(&id) {
                watch.stop.store(true, Ordering::Relaxed);
            }
            self.idle.keys.remove(&id);
        }
        // What the running ones say.
        let mut arrived = Vec::new();
        let mut ended: Vec<(Id, Option<IdleEnd>)> = Vec::new();
        for (id, watch) in &self.idle.running {
            loop {
                match watch.notes.try_recv() {
                    Ok(IdleNote::Arrived) => {
                        if !arrived.contains(id) {
                            arrived.push(*id);
                        }
                    }
                    Ok(IdleNote::Ended(end)) => {
                        ended.push((*id, Some(end)));
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    // The thread is gone without a word (it was never started, or it panicked).
                    Err(TryRecvError::Disconnected) => {
                        ended.push((*id, None));
                        break;
                    }
                }
            }
        }
        for (id, end) in ended {
            self.idle.running.remove(&id);
            let key = self.idle.keys.remove(&id);
            let kind = self.session.mailbox.account(id).map(|a| a.kind);
            let jmap = kind == Some(AccountKind::Jmap);
            // A JMAP or Exchange server account whose server turned its secret down is treated as a
            // run that was turned down: the secret is forgotten, the owner is told as a run tells
            // them, and the account waits for the owner's Send/Receive, which asks for it again (the
            // host for its own), and for nothing else: once that clears it, it is listened to again.
            // (An Exchange password that was not forgotten would be sent again every ten minutes:
            // failed sign-ins that lock an account out.)
            let exchange = kind == Some(AccountKind::Exchange);
            if (jmap || exchange) && end == Some(IdleEnd::Refused) {
                self.idle.retry.remove(&id);
                if jmap {
                    self.jmap_secret_refused(id);
                } else if key.is_some() && key == self.idle_key(id) {
                    // (The password the watch went with: one typed meanwhile is kept.)
                    self.ews_password_refused(id);
                } else {
                    // (A guard only: the `gone` filter above has already stopped a watch whose key changed.)
                    continue;
                }
                self.say_turned_down(id);
                continue;
            }
            if let Some(wait) = end.map_or(Some(600), retry_after) {
                self.idle.retry.insert(id, (now.saturating_add(wait), key.filter(|_| jmap)));
            }
        }
        // New mail: the account's run is queued, once.
        for id in arrived {
            // A run already waiting for this account must fetch, not only send what changed here.
            self.session.driver.round.push_only_next.remove(&id);
            if self.session.driver.round.is_queued(id) || !self.can_sync_quietly(id) {
                continue;
            }
            // A round that is under way keeps its rows: the account waits its turn in the queue.
            let begin = !self.session.sync_progress.running();
            self.session.driver.round.queue.push_back((id, true));
            if begin {
                let round = self.session.driver.round.round();
                self.session.sync_progress.begin(&round);
            }
        }
        // Start the ones that should be running and aren't.
        for id in wanted {
            // (One turned down just now was still wanted when this frame began.)
            if self.idle.running.contains_key(&id) || self.jmap_refused.contains(&id) {
                continue;
            }
            let Some(key) = self.idle_key(id) else { continue };
            if self.idle.retry.get(&id).is_some_and(|(at, ended)| now < *at && ended.is_none_or(|ended| ended == key)) {
                continue;
            }
            let jmap = self.session.mailbox.account(id).is_some_and(|a| a.kind == AccountKind::Jmap);
            let watch = if jmap {
                self.push_job(id).zip(self.services.jmap_push.as_ref()).map(|(job, start)| start(job))
            } else {
                self.idle_request(id).zip(self.services.idle.as_ref()).map(|(request, start)| start(request))
            };
            if let Some(watch) = watch {
                self.idle.running.insert(id, watch);
                self.idle.keys.insert(id, key);
            }
        }
    }

    /// The accounts that are to be watched now.
    fn idle_wanted(&self) -> Vec<Id> {
        if (self.services.idle.is_none() && self.services.jmap_push.is_none())
            || !self.session.driver.auto_sync()
            || self.session.prefs.sync_minutes == 0
            || self.offline()
            || self.unconfirmed
        {
            return Vec::new();
        }
        let watched = |a: &&mailcraft_model::Account| match a.kind {
            AccountKind::Imap => self.services.idle.is_some() && a.incoming.is_some(),
            // (One whose server turned its secret down waits for the owner, as its runs do.)
            AccountKind::Jmap => self.services.jmap_push.is_some() && a.jmap.is_some() && !self.jmap_refused.contains(&a.id),
            // An Exchange server account (its server's notifications, `mailcraft_ews::events`): not one
            // its server turned down, and not an online archive, which its owner's watch stands for.
            AccountKind::Exchange => {
                self.services.idle.is_some()
                    && a.ews.is_some()
                    && !self.jmap_refused.contains(&a.id)
                    && self.session.mailbox.archive_owner(a.id).is_none()
            }
            _ => false,
        };
        self.session.mailbox.accounts.iter().filter(|a| !a.is_shared()).filter(watched).map(|a| a.id).collect()
    }

    /// What a watch of `account` is for: the server, the user name, the way of signing in and the
    /// secret that is in memory (a token's own text is left out: it is renewed every hour, and
    /// the connection it opened goes on). `None` while there is nothing to sign in with.
    fn idle_key(&self, account: Id) -> Option<u64> {
        use std::hash::{Hash, Hasher};
        let a = self.session.mailbox.account(account)?;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        if a.kind == AccountKind::Exchange {
            // The server, the user name, the certificate trusted and the password in memory.
            let server = a.ews.as_ref()?;
            (&server.url, &server.username, &server.trusted).hash(&mut hasher);
            self.ews_secret(account).filter(|p| !p.is_empty())?.hash(&mut hasher);
            return Some(hasher.finish());
        }
        if a.kind == AccountKind::Jmap {
            // The session, the address, the kind of secret, and the secret (empty when the host holds it).
            let server = a.jmap.as_ref()?;
            ("jmap", server.session.trim(), server.bearer, a.email.trim(), self.jmap_secret(account)?).hash(&mut hasher);
            return Some(hasher.finish());
        }
        let server = a.incoming.as_ref()?;
        (&server.host, server.port, format!("{:?}", server.security), a.login(), a.oauth.is_some()).hash(&mut hasher);
        if a.oauth.is_some() {
            self.tokens.get(&account)?;
        } else {
            self.passwords.get(&account).filter(|p| !p.is_empty())?.hash(&mut hasher);
        }
        Some(hasher.finish())
    }

    /// What the watch of the JMAP account `account` goes with: its server's session, its address and
    /// the secret at hand ([`MailApp::jmap_secret`]). `None` while there is none.
    fn push_job(&self, account: Id) -> Option<JmapJob> {
        let a = self.session.mailbox.account(account)?;
        let server = a.jmap.as_ref()?;
        let secret = self.jmap_secret(account)?;
        let request =
            JmapMailRequest { account, email: a.email.clone(), session: server.session.clone(), bearer: server.bearer, ..Default::default() };
        Some(JmapJob { request, secret, cancel: Arc::new(AtomicBool::new(false)) })
    }

    /// What the watch of `account` signs in with: the password the owner entered, or a token
    /// that is still good for a while, both from memory. `None` while there is neither.
    fn idle_request(&self, account: Id) -> Option<SyncRequest> {
        let a = self.session.mailbox.account(account)?;
        let mut request = SyncRequest { account: a.clone(), ..Default::default() };
        if a.kind == AccountKind::Exchange {
            request.password = self.ews_secret(account).filter(|p| !p.is_empty())?;
            return Some(request);
        }
        if a.oauth.is_some() {
            let token = self.tokens.get(&account).filter(|t| t.fresh_for(mailcraft_time::now(), 600))?;
            request.access_token = token.access.clone();
        } else {
            request.password = self.passwords.get(&account).filter(|p| !p.is_empty())?.clone();
        }
        Some(request)
    }
}

#[cfg(test)]
#[path = "idle_watch_tests.rs"]
mod tests;
