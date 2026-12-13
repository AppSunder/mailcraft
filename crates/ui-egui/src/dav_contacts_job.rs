// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The contacts' turn of the calendars and contacts server job ([`crate::dav_job`], #209): which
//! of the two the next job is, and the trouble of an account's contacts server, kept apart from
//! its calendars': they may be two servers, and one that fails holds only its own reads up.
//!
//! Passwords, what is held of them and what a refusal does are the job's, the same for both. A
//! refused password holds both up when the contacts are on a server of the calendars' too, so
//! that it is never sent there again by the other one's turn.

use std::collections::HashMap;

use mailcraft_model::{DavAsk, DavProblem, Id, origin_of};
use serde_json::{Value, json};

use crate::MailApp;

/// What the window remembers of the contacts' jobs; as the same names in
/// [`crate::dav_job::DavSync`] for the calendars'.
#[derive(Default)]
pub(crate) struct ContactsTurn {
    /// The last job (the one in flight, while one is) was the contacts'.
    pub(crate) last: bool,
    /// The last job that any account might have was the contacts' (not one in between, for an
    /// account with more to come).
    last_turn: bool,
    pub(crate) trouble: HashMap<Id, (u32, f64)>,
    pub(crate) refused: HashMap<Id, (u64, f64)>,
    pub(crate) shown: HashMap<Id, DavProblem>,
}

impl ContactsTurn {
    /// The account's settings or password are new: what its old ones came to is not theirs.
    pub(crate) fn afresh(&mut self, account: Id) {
        self.trouble.remove(&account);
        self.shown.remove(&account);
    }
}

impl MailApp {
    /// What the next job asks: the calendars and the contacts by turns, each while something of
    /// its is due. `skip` are the accounts whose calendars are passed over for now, `refused`
    /// those that refused what both would be given; `between` the turns, only what has more to come
    /// is asked, and what was changed here is sent.
    pub(crate) fn next_dav_ask(&mut self, skip: &[Id], refused: &[Id], now: f64, between: bool) -> Option<DavAsk> {
        // (What the calendars' server refused says nothing of another one for the contacts.)
        let mut held: Vec<Id> = refused.iter().copied().filter(|id| !self.dav_contacts_apart(*id)).collect();
        held.extend(self.dav.contacts.trouble.keys().copied().filter(|id| self.dav_waits(*id, true, now)));
        for id in self.dav.contacts.refused.keys().copied().collect::<Vec<Id>>() {
            if self.dav_still_refused(id, self.dav.contacts.refused.get(&id).copied(), now) {
                held.push(id);
            } else {
                self.dav.contacts.refused.remove(&id);
            }
        }
        // (What has more to come, and what the owner changed: that waits for no other account.)
        if between {
            let changed: Vec<Id> = mailcraft_engine::cmd::dav_contacts_up::waiting(&self.session).collect();
            let accounts = self.session.mailbox.accounts.iter().map(|a| a.id);
            held.extend(accounts.filter(|id| !self.dav.arriving(*id, true) && !changed.contains(id)));
        }
        let last = if between { self.dav.contacts.last } else { self.dav.contacts.last_turn };
        // (Nor for the calendars.)
        let first = !last || self.dav_contacts_due(&held);
        for contacts in [first, !first] {
            let skip = if contacts { held.as_slice() } else { skip };
            let Ok(asked) = self.session.run("sync.davRequest", &json!({"skip": skip, "contacts": contacts})) else { continue };
            self.say_dav_messages(&asked);
            if let Some(ask) = asked.get("ask").and_then(|ask| serde_json::from_value::<DavAsk>(ask.clone()).ok()) {
                self.dav.contacts.last = contacts;
                if !between {
                    self.dav.contacts.last_turn = contacts;
                }
                return Some(ask);
            }
        }
        None
    }

    /// Whether a contact changed here is due to go to the contacts server of an account that isn't
    /// `held`.
    pub(crate) fn dav_contacts_due(&self, held: &[Id]) -> bool {
        mailcraft_engine::cmd::dav_contacts_up::waiting(&self.session).any(|account| !held.contains(&account))
    }

    /// Says what an answer of the engine's has for the owner, in one go: the status bar holds one.
    pub(crate) fn say_dav_messages(&mut self, answer: &Value) {
        let lines: Vec<&str> = answer.get("messages").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
        if !lines.is_empty() {
            self.status(lines.join(" "));
        }
    }

    /// Whether the account's contacts homes are all on servers its calendars aren't on.
    pub(crate) fn dav_contacts_apart(&self, account: Id) -> bool {
        self.session.mailbox.account(account).and_then(|a| a.dav.as_ref()).is_some_and(|d| {
            let calendars: Vec<String> = d.calendar_homes.iter().filter_map(|h| origin_of(h)).collect();
            d.contact_homes.iter().filter_map(|h| origin_of(h)).all(|o| !calendars.contains(&o))
        })
    }

    /// What a contacts job came to: its account's next turn, and what the owner is told (once for
    /// each kind of trouble, naming the account and nothing of the server).
    pub(crate) fn note_dav_contacts(&mut self, account: Id, problem: DavProblem, wait: f64, now: f64) {
        if matches!(problem, DavProblem::None | DavProblem::Limits) {
            self.dav.contacts.afresh(account);
            return;
        }
        if matches!(problem, DavProblem::Full | DavProblem::ServerErrors) {
            self.dav.contacts.trouble.remove(&account);
        } else {
            // (The back-off says when, not the quarter of an hour: another password ends it.)
            self.session.dav_contacts.ask_again(account);
            let failing = self.dav.contacts.trouble.get(&account).map_or(0, |(n, _)| *n).saturating_add(1);
            self.dav.contacts.trouble.insert(account, (failing, now + crate::dav_job::backoff(failing, wait)));
        }
        if self.dav.contacts.shown.insert(account, problem) == Some(problem) {
            return;
        }
        let said = match problem {
            DavProblem::WrongPassword | DavProblem::NeedsPassword | DavProblem::UnsupportedSignIn => {
                tl!("The contacts server of {account} wouldn't sign in. MailCraft will try again later, or when the password changes.")
            }
            DavProblem::Certificate => {
                tl!("The contacts server of {account} has a certificate that isn't trusted, so nothing was sent to it.")
            }
            DavProblem::NotCalendarServer => tl!("No contacts were found at the address kept for {account}. File › Info says what to do."),
            DavProblem::ServerErrors => {
                tl!("The contacts server of {account} answered with errors, so some contacts may be out of date. MailCraft will try again later.")
            }
            DavProblem::Full => tl!("MailCraft holds as much from the contacts server of {account} as it can: some contacts were left out."),
            _ => return,
        };
        let name = self
            .session
            .mailbox
            .account(account)
            .map(|a| if a.name.trim().is_empty() { a.email.trim().to_string() } else { a.name.trim().to_string() })
            .unwrap_or_default();
        self.status(crate::i18n::fmt(said, &[("account", name.as_str())]));
    }
}
