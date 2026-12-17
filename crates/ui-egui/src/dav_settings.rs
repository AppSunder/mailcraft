// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Calendars and Contacts (#209, D7): where an account's calendars and contacts are kept, the
//! name they sign in with, and whether they have a password of their own, in File › Info.
//!
//! The dialog collects what `account.davSet` takes and runs it; Stop using these servers runs
//! `account.davOff`. Saving sends nothing itself: the DAV job reads the servers right after, on
//! its own (`dav_job.rs`). Find is the only thing here that sends: the host searches from the typed addresses, or
//! from the account's domain (`dav_find.rs`), asks before the password may go to a host that
//! isn't the owner's, and fills in the homes it found; the owner then saves them. A password typed here is never a command's parameter. It is held in memory for the origin
//! the field names ([`MailApp::hold_dav_password`]), and for no other: calendars and contacts on
//! one server (Infomaniak's) share it, and contacts on another server ask for their own in File ›
//! Info (`dav_password_ask.rs`). It is remembered only once that server took it, as the owner
//! allows (`dav_secret_read.rs`).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};

use egui::Ui;
use mailcraft_engine::cmd::dav_account::may_have;
use mailcraft_model::{
    Account, AccountKind, DavFindFailure, DavFindQuestion, DavFound, DavProblem, Id, OAuthProvider, is_google_host, origin_of, provider,
};
use serde_json::json;

use crate::dav_find::{DavFindEvent, DavFindJob};

use crate::MailApp;
use crate::dialogs::{buttons, window};
use crate::theme::{Tokens, regular};

/// The dialog's state: what the owner is typing.
pub struct DavSettings {
    pub(crate) account: Id,
    pub(crate) calendars: String,
    pub(crate) contacts: String,
    /// The whole lists of homes the two fields stand for (what is kept, or what Find found): the
    /// field shows the first, and an untouched field keeps them all.
    pub(crate) calendar_homes: Vec<String>,
    pub(crate) contact_homes: Vec<String>,
    pub(crate) username: String,
    /// The servers want a password of their own (not the account's mail password).
    pub(crate) separate: bool,
    /// They always do, whatever the box says: the account's mail secret never goes to them
    /// ([`mailcraft_model::Account::mail_secret_never_to_dav`]).
    pub(crate) forced: bool,
    /// The password for [`DavSettings::password_origin`], when the servers have their own.
    pub(crate) password: String,
    /// The origin the field named when the password was typed (`None` before an address was), or
    /// the one Find filled in after the owner said yes to sending the password there.
    pub(crate) typed_for: Option<String>,
    /// The owner clicked the eye: the password is shown until the next click or the dialog's end.
    shown: bool,
    pub(crate) error: String,
    /// The search under way, when the owner pressed Find.
    pub(crate) finding: Option<Finding>,
    /// How the last search ended.
    pub(crate) found: Option<Result<DavFound, DavFindFailure>>,
    /// The credential store was asked again for the mail password ([`DavSettings::ask_store`]).
    store_asked: bool,
    /// The origins the owner saw named besides the fields' own: the addresses a search was asked
    /// with and the hosts the owner said yes to in its questions. A home Find found elsewhere isn't
    /// kept ([`DavSettings::unseen_origins`], #2412).
    seen: Vec<String>,
    /// The mailbox it was opened in ([`mailcraft_engine::Session::openings`]): in another, whose
    /// account may have the same id (#503), it does nothing and goes (#2412).
    opening: u64,
}

/// A search under way: what the host tells, where the owner's answers go, and the question open.
pub(crate) struct Finding {
    events: Receiver<DavFindEvent>,
    answers: Sender<bool>,
    cancel: Arc<AtomicBool>,
    pub(crate) question: Option<(String, DavFindQuestion)>,
    /// The addresses and user name the search was asked with: what it found fills the fields
    /// only while they are what the owner left there.
    asked: (String, String, String),
    /// The hosts the owner said yes to sending the password to, as the questions named them.
    agreed: Vec<String>,
    /// The search took the field's password, and it hasn't been typed over since: only that one
    /// may follow to a host the owner said yes to (not the mail password, nor one typed while it
    /// searched).
    carried: bool,
}

/// A dialog that goes away stops its search.
impl Drop for DavSettings {
    fn drop(&mut self) {
        if let Some(finding) = &self.finding {
            finding.cancel.store(true, Ordering::Relaxed);
        }
    }
}

/// What became of the dialog this frame.
pub enum Outcome {
    Open,
    Close,
}

/// The most characters of a host's name shown in a question or a label.
const HOST_SHOWN: usize = 80;

/// The host of an origin (or a bare host), as it is shown before a password may go there
/// (`dav.example.org`, with its port when it has one): whole when it fits, else its end, which
/// holds the domain it is in (`…example.org.attacker.example`).
pub(crate) fn host_shown(origin: &str) -> String {
    crate::account_setup::host_shown(origin.strip_prefix("https://").unwrap_or(origin), HOST_SHOWN)
}

impl DavSettings {
    pub(crate) fn name(&self) -> &'static str {
        "davSettings"
    }

    /// For the account `account`, with its settings as they are. `None` while the feature is off,
    /// or for an account that can't have them (`account.davSet`'s own rule).
    pub(crate) fn open(app: &MailApp, account: Id) -> Option<Self> {
        if !app.session.dav_enabled {
            return None;
        }
        let a = app.session.mailbox.account(account).filter(|a| may_have(a))?;
        let server = a.dav.as_ref();
        let first = |homes: Option<&Vec<String>>| homes.and_then(|h| h.first()).cloned().unwrap_or_default();
        Some(Self {
            account,
            calendars: first(server.map(|s| &s.calendar_homes)),
            contacts: first(server.map(|s| &s.contact_homes)),
            calendar_homes: server.map(|s| s.calendar_homes.clone()).unwrap_or_default(),
            contact_homes: server.map(|s| s.contact_homes.clone()).unwrap_or_default(),
            username: server.map(|s| s.username.clone()).unwrap_or_default(),
            // (Another server than the account's own has another password, unless the owner says not.)
            separate: a.dav_own_password() || (server.is_none() && own_calendars_elsewhere(a).is_some()),
            forced: a.mail_secret_never_to_dav(),
            password: String::new(),
            typed_for: None,
            shown: false,
            error: String::new(),
            finding: None,
            found: None,
            store_asked: false,
            seen: Vec::new(),
            opening: app.session.openings(),
        })
    }

    /// A password typed before any address is for the server named when it is first used (Find,
    /// Save): from then on it is that server's. Find filling the address in makes it that host's
    /// only after the owner's yes to sending it there (`follow_agreed`).
    pub(crate) fn bind_typed_password(&mut self) {
        if self.typed_for.is_none() && !self.password.is_empty() {
            self.typed_for = self.password_origin();
        }
    }

    /// A password typed for one origin isn't kept for another: once the address names another
    /// server, the field is emptied for that server's own. (Find filling in a host the owner said
    /// yes to sending this password to makes it that host's first: `follow_agreed`.)
    pub(crate) fn drop_password_of_another_origin(&mut self) {
        if self.typed_for.is_some() && self.typed_for != self.password_origin() {
            self.password.clear();
            self.typed_for = None;
        }
    }

    /// Whether the servers sign in with a password of their own (the box, or an account whose
    /// mail secret never goes to them, whose servers always do).
    pub(crate) fn own_password(&self) -> bool {
        self.separate || self.forced
    }

    /// The password Find signs in with: when the servers have their own, the one typed, else the
    /// one held or remembered for the field's origin; otherwise the account's mail password as the
    /// window has it. `None` when there is none yet.
    pub(crate) fn find_password(&self, app: &MailApp) -> Option<String> {
        if self.own_password() {
            // (A password is for one origin: never sent to a contacts server typed on another.)
            if self.contacts_elsewhere() {
                return None;
            }
            if !self.password.is_empty() {
                // (Typed for another server: not this one's.)
                let theirs = self.typed_for.is_none() || self.typed_for == self.password_origin();
                return theirs.then(|| self.password.clone());
            }
            return self.password_origin().and_then(|origin| app.dav_own_password_at_hand(self.account, &origin));
        }
        app.mail_password_at_hand(self.account)
    }

    /// The servers take the mail password and the window has none at hand: its copy comes only
    /// from the store's read when the mailbox opened, a Send/Receive the owner started, or one
    /// typed, so one the store held back then (locked, slow) would never come. Opening this window
    /// is the owner's act, as Send/Receive is: the store is asked again, once (a locked one may
    /// ask to be unlocked). Whether a read is out.
    pub(crate) fn ask_store(&mut self, app: &mut MailApp) -> bool {
        if self.own_password() || app.mail_password_at_hand(self.account).is_some() {
            return false;
        }
        if !self.store_asked && app.store_may_know(self.account) {
            self.store_asked = true;
            app.start_secret_read(false);
        }
        app.secret_read.is_some()
    }

    /// Start the search: from the typed addresses, else from the account's domain. Nothing is
    /// sent before this. False when the host can't search, there is no password, or the mailbox
    /// came from a file whose servers the owner hasn't confirmed: the addresses filled in, and the
    /// mail server, are the file's (#2280).
    pub(crate) fn find(&mut self, app: &MailApp) -> bool {
        if app.unconfirmed || self.replaced(app) {
            return false;
        }
        // (Typed before an address, the password is for the server the address names now.)
        self.bind_typed_password();
        let (Some(search), Some(password)) = (app.services.dav_find.as_ref(), self.find_password(app)) else { return false };
        let Some(a) = app.session.mailbox.account(self.account).filter(|a| !self.needs_address(a)) else { return false };
        let (answers, asked) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let job = DavFindJob {
            email: a.email.trim().to_string(),
            mail_host: a.incoming.as_ref().map(|s| s.host.trim().to_string()).unwrap_or_default(),
            username: self.username.trim().to_string(),
            password,
            calendars: self.calendars.trim().to_string(),
            contacts: self.contacts.trim().to_string(),
            trusted: a.dav.as_ref().map(|s| s.trusted.clone()).unwrap_or_default(),
            // (The servers' own password is for its origin alone: no other host has it unasked,
            // the mail server and a known provider's included.)
            password_for: self.own_password().then(|| self.password_origin().unwrap_or_default()),
            cancel: cancel.clone(),
            answers: asked,
        };
        self.error.clear();
        self.found = None;
        let asked = (self.calendars.trim().to_string(), self.contacts.trim().to_string(), self.username.trim().to_string());
        // (With the box ticked, a password in the field is the one `find_password` gave.)
        let carried = self.own_password() && !self.password.is_empty();
        self.finding = Some(Finding { events: search(job), answers, cancel, question: None, asked, agreed: Vec::new(), carried });
        true
    }

    /// The owner typed in the password field: it is for the server the field names now, and one
    /// typed while a search is out isn't what the search took.
    pub(crate) fn password_typed(&mut self) {
        self.typed_for = self.password_origin();
        if let Some(finding) = self.finding.as_mut() {
            finding.carried = false;
        }
    }

    /// Take in what the host told since the last frame.
    pub(crate) fn poll(&mut self) {
        let Some(finding) = self.finding.as_mut() else { return };
        loop {
            match finding.events.try_recv() {
                Ok(DavFindEvent::Question { host, why }) => finding.question = Some((host, why)),
                Ok(DavFindEvent::Finished(end)) => {
                    // (An address or user name the owner changed while it searched stays as typed.)
                    let (calendars, contacts, username) = &finding.asked;
                    let untouched = (calendars.as_str(), contacts.as_str(), username.as_str())
                        == (self.calendars.trim(), self.contacts.trim(), self.username.trim());
                    let (agreed, carried) = (std::mem::take(&mut finding.agreed), finding.carried);
                    if let Ok(found) = &end
                        && untouched
                    {
                        if let Some(home) = found.calendar_homes.first() {
                            self.calendars = home.clone();
                            self.calendar_homes = found.calendar_homes.clone();
                        }
                        if let Some(home) = found.contact_homes.first() {
                            self.contacts = home.clone();
                            self.contact_homes = found.contact_homes.clone();
                        }
                        // (The hosts the owner saw: typed, or said yes to. A question names a host
                        // with its port when that isn't 443, and a plain one with its scheme,
                        // which then makes no https origin.)
                        let named = agreed.iter().map(|host| format!("https://{host}/")).chain([calendars.clone(), contacts.clone()]);
                        let seen: Vec<String> = named.filter_map(|address| origin_of(&address)).collect();
                        self.seen.extend(seen);
                        self.follow_agreed(carried, &agreed);
                    }
                    // (What wasn't put in the fields isn't offered as found: Save wouldn't keep it.)
                    self.found = if untouched || end.is_err() { Some(end) } else { None };
                    self.finding = None;
                    return;
                }
                Err(TryRecvError::Empty) => return,
                // (The host stopped without an end: said as nothing found.)
                Err(TryRecvError::Disconnected) => {
                    self.found = Some(Err(DavFindFailure::Unreachable));
                    self.finding = None;
                    return;
                }
            }
        }
    }

    /// The owner's answer to the open question.
    pub(crate) fn answer(&mut self, yes: bool) {
        if let Some(finding) = self.finding.as_mut()
            && let Some((host, _)) = finding.question.take()
        {
            if yes {
                finding.agreed.push(host);
            }
            let _ = finding.answers.send(yes);
        }
    }

    /// Find filled the field in with a home on another host than the one the password was typed
    /// for, or typed before any address: when the search took that password and the owner said yes
    /// to sending it to that host, the password is that host's now, as the field's label says. A
    /// host the owner said no to, or wasn't asked about, doesn't get it, nor does one typed or
    /// ticked for while it searched: the field is emptied for that host's own password (one typed
    /// for another host when the window next looks, `drop_password_of_another_origin`; one typed
    /// before any address now, as nothing else would keep it from the host Find filled in).
    fn follow_agreed(&mut self, carried: bool, agreed: &[String]) {
        let Some(now) = self.password_origin() else { return };
        if self.password.is_empty() || self.typed_for.as_deref() == Some(now.as_str()) {
            return;
        }
        // (A question names an https host with its port when that isn't 443, as an origin does,
        // and a plain one with its scheme, which no yes here covers.)
        let yes = carried && now.strip_prefix("https://").is_some_and(|host| agreed.iter().any(|yes| yes.eq_ignore_ascii_case(host)));
        if yes {
            self.typed_for = Some(now);
        } else if self.typed_for.is_none() {
            self.password.clear();
        }
    }

    /// The origin the password field is for: the calendars', else the contacts'.
    pub(crate) fn password_origin(&self) -> Option<String> {
        origin_of(self.calendars.trim()).or_else(|| origin_of(self.contacts.trim()))
    }

    /// Whether the contacts are on another server than the calendars (which asks for its own).
    fn contacts_elsewhere(&self) -> bool {
        let card = origin_of(self.contacts.trim());
        card.is_some() && origin_of(self.calendars.trim()).is_some_and(|cal| Some(cal) != card)
    }

    /// Whether Find has nothing to look for until an address is typed: a Google account's own domain
    /// and mail server lead only to Google, which is never asked.
    fn needs_address(&self, a: &Account) -> bool {
        self.calendars.trim().is_empty() && self.contacts.trim().is_empty() && is_google(a)
    }

    /// Whether a contacts address is all there is.
    fn contacts_alone(&self) -> bool {
        self.calendars.trim().is_empty() && !self.contacts.trim().is_empty()
    }

    /// Whether another mailbox took the place of the one the window was opened in.
    pub(crate) fn replaced(&self, app: &MailApp) -> bool {
        app.session.openings() != self.opening
    }

    /// The homes Save keeps (calendars, contacts), and the origins of those it doesn't. A field
    /// as it was stands for its whole list, one the owner changed for what it says. Of a list,
    /// only the homes on an origin the owner saw are kept: the fields', one kept already (saved,
    /// or listed in Confirm servers), one a search was asked with or the owner said yes to. Any
    /// other, which Find found on a host that answered without a password, would be given the
    /// mail password on its first 401 with no one having seen it (#2412).
    fn homes(&self, app: &MailApp) -> ((Vec<String>, Vec<String>), Vec<String>) {
        let kept = app.session.mailbox.account(self.account).and_then(|a| a.dav.as_ref()).map(|d| d.home_origins()).unwrap_or_default();
        let fields = [origin_of(self.calendars.trim()), origin_of(self.contacts.trim())];
        let seen = |origin: &String| kept.contains(origin) || self.seen.contains(origin) || fields.iter().flatten().any(|f| f == origin);
        let mut unseen: Vec<String> = Vec::new();
        let mut homes = |field: &str, list: &[String]| match field.trim() {
            "" => vec![],
            typed if list.first().is_some_and(|first| first == typed) => {
                let mut keep = vec![typed.to_string()];
                for home in list.iter().skip(1) {
                    match origin_of(home) {
                        Some(origin) if seen(&origin) => keep.push(home.clone()),
                        Some(origin) if !unseen.contains(&origin) => unseen.push(origin),
                        _ => {}
                    }
                }
                keep
            }
            typed => vec![typed.to_string()],
        };
        let calendars = homes(&self.calendars, &self.calendar_homes);
        let contacts = homes(&self.contacts, &self.contact_homes);
        ((calendars, contacts), unseen)
    }

    /// The origins of homes Find found that Save doesn't keep: the owner never saw them named.
    pub(crate) fn unseen_origins(&self, app: &MailApp) -> Vec<String> {
        self.homes(app).1
    }

    /// Keep the settings, and hold the password typed for its origin. False, with the reason in
    /// [`DavSettings::error`], when the command refused them.
    pub(crate) fn save(&mut self, app: &mut MailApp) -> bool {
        if self.replaced(app) {
            return false;
        }
        self.bind_typed_password();
        self.drop_password_of_another_origin();
        let (calendar_homes, contact_homes) = self.homes(app).0;
        // (A password that couldn't be held under the new settings (the old one under that name is
        // still being removed) is known before anything is kept: the settings stay as they were,
        // and the window, with what was typed, for another Save.)
        let typed = self.own_password() && !self.password.is_empty();
        if typed
            && let Some(origin) = self.password_origin()
            && let Some(mut after) = app.session.mailbox.account(self.account).cloned()
        {
            let mut server = after.dav.clone().unwrap_or_default();
            (server.calendar_homes, server.contact_homes, server.username) =
                (calendar_homes.clone(), contact_homes.clone(), self.username.trim().to_string());
            after.dav = Some(server);
            if MailApp::dav_secret_key(&after, &origin).is_some_and(|key| app.dav_forget_pending(&key)) {
                self.error = tl!("MailCraft is still removing the old password for this server. Try Save again in a moment.").to_string();
                return false;
            }
        }
        let params = json!({
            "id": self.account,
            "calendarHomes": calendar_homes,
            "contactHomes": contact_homes,
            "username": self.username.trim(),
            "separatePassword": self.own_password(),
        });
        if let Err(e) = app.execute("account.davSet", params) {
            self.error = e;
            return false;
        }
        // (A change of the rule drops what was held under the old one now, not at the next tick,
        // which would take the password typed with it for an old one.)
        app.note_dav_own_password(self.account);
        if typed
            && let Some(origin) = self.password_origin()
            && !app.hold_dav_password(self.account, &origin, &self.password)
        {
            // (Kept, but the password couldn't be: the window stays, with it, for another Save.)
            self.error = tl!("MailCraft is still removing the old password for this server. Try Save again in a moment.").to_string();
            return false;
        }
        // (The settings are new: the job may look at once, and what the last one said of the old
        // ones is not theirs.)
        // (Unless they are the ones a server refused, which still holds its reads up.)
        if !app.dav_still_refused(self.account, app.dav.refused.get(&self.account).copied(), crate::now_ms()) {
            app.dav.shown.remove(&self.account);
        }
        app.dav.trouble.remove(&self.account);
        app.dav_contacts_afresh(self.account);
        app.dav.next = 0.0;
        true
    }
}

/// What the preview does and doesn't do (#209).
fn preview(app: &MailApp) -> &'static str {
    if app.session.dav_writes_on() {
        return tl!("Preview: calendars are read-only for now.");
    }
    tl!("Preview: calendars and contacts are read-only for now.")
}

/// What iCloud wants for a password, when the server at `origin` is iCloud's, or, before there is
/// an address, when the account `a` is.
pub(crate) fn icloud_password(a: &Account, origin: Option<&str>) -> Option<&'static str> {
    let icloud = match origin {
        Some(origin) => provider::is_icloud_dav(origin.strip_prefix("https://").unwrap_or(origin)),
        None => {
            let domain = a.email.rsplit('@').next().unwrap_or_default();
            provider::dav_by_domain(domain)
                .or_else(|| provider::dav_by_imap_host(a.incoming.as_ref().map(|s| s.host.as_str()).unwrap_or_default()))
                .is_some_and(|p| p.service == "iCloud")
        }
    };
    icloud.then(|| tl!("iCloud needs an app-specific password, not your Apple Account password."))
}

/// A small dim line under a field.
fn hint(ui: &mut Ui, t: &Tokens, text: &str) {
    ui.label(egui::RichText::new(text).color(t.text_dim).size(11.0));
}

/// What the account's last read of its calendar servers came to, in words; `None` before any did.
pub(crate) fn status(app: &MailApp, a: &Account) -> Option<String> {
    let server = a.dav.as_ref()?;
    // (A refused password that holds reads up first, whichever's it is: the owner can give another.)
    let now = crate::now_ms();
    let (dav, refusal) = (&app.dav, Some(&DavProblem::WrongPassword));
    let holds =
        |contacts: bool, refused: Option<&(u64, f64)>| app.dav_still_refused(a.id, refused.copied(), now) || app.dav_waits(a.id, contacts, now);
    // (What was last said of contacts counts only while they are read.)
    let contacts = dav.contacts.shown.get(&a.id).filter(|_| a.contacts_in_dav());
    let refused = (dav.shown.get(&a.id) == refusal && holds(false, dav.refused.get(&a.id)))
        || (contacts == refusal && holds(true, dav.contacts.refused.get(&a.id)));
    // (Then the calendars' trouble: the contacts' may be the same one.)
    let trouble = refusal.copied().filter(|_| refused).or_else(|| app.dav_trouble(a.id)).or_else(|| {
        contacts.copied().filter(|p| {
            // (What is said of an address without calendars is of the calendars' folder.)
            *p != DavProblem::NotCalendarServer
        })
    });
    let contacts_missing = contacts == Some(&DavProblem::NotCalendarServer);
    let said = match trouble {
        None if contacts_missing => {
            tl!("No contacts were found at the contacts address: it may not be the address books' folder. Check it in Change….")
        }
        // (File › Info's own line asks for a password nothing here has.)
        Some(DavProblem::NeedsPassword) if !app.dav_origins_wanting_password(a.id).is_empty() => return None,
        Some(DavProblem::NeedsPassword | DavProblem::WrongPassword | DavProblem::UnsupportedSignIn) => tl!("The server wouldn't sign in."),
        Some(DavProblem::Certificate) => tl!("The server's certificate isn't trusted, so nothing was sent to it."),
        Some(DavProblem::Unreachable | DavProblem::Busy) => tl!("The server couldn't be reached. MailCraft tries again later."),
        Some(DavProblem::NotCalendarServer) => {
            tl!(
                "No calendars were found at this address: it may not be the calendars' folder. Find, in Change…, looks for the right one. If that finds nothing, clear the address and try Find again."
            )
        }
        Some(DavProblem::Redirected | DavProblem::Refused) => {
            tl!("The address doesn't lead to calendars or contacts. Check it in Change….")
        }
        Some(DavProblem::ServerErrors) => tl!("The server answered some requests with errors. MailCraft asks again later."),
        Some(DavProblem::Full) => tl!("The mailbox holds as much from this server as it may."),
        Some(DavProblem::None | DavProblem::Limits) | None => {
            // (Address books only where they are read: an Exchange server's account has its contacts there.)
            let n = server.collections.iter().filter(|c| !c.contacts || a.contacts_in_dav()).count();
            if n == 0 {
                return None;
            }
            return Some(tln!(n, "{n} calendar or address book read", "{n} calendars and address books read"));
        }
    };
    Some(said.to_string())
}

pub fn show(ctx: &egui::Context, d: &mut DavSettings, app: &mut MailApp, t: &Tokens, enter: bool) -> Outcome {
    let watch = app.secret_watch();
    let Some(account) = app.session.mailbox.account(d.account).cloned().filter(|_| !d.replaced(app)) else { return Outcome::Close };
    let who = account.email.trim().to_string();
    let set_up = account.dav.is_some();
    let remember = app.ui.remember_sign_in;
    d.poll();
    d.drop_password_of_another_origin();
    // (The store's answer comes without waking the window: it looks again soon.)
    if d.ask_store(app) {
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
    }
    let can_find =
        app.services.dav_find.is_some() && !d.needs_address(&account) && !app.unconfirmed && d.finding.is_none() && d.find_password(app).is_some();
    let (mut submit, mut close, mut stop, mut find, mut answer) = (false, false, false, false, None);
    let open = window(ctx, tl!("Calendars and Contacts"), 480.0, |ui| {
        ui.label(crate::i18n::fmt(tl!("Where the calendars and contacts of {account} are kept"), &[("account", &who)]));
        hint(ui, t, preview(app));
        let elsewhere = own_calendars_elsewhere(&account);
        if let Some(line) = elsewhere {
            hint(ui, t, line);
        }
        ui.label(tl!("Calendars"));
        crate::text_menu::field(
            ui.add(egui::TextEdit::singleline(&mut d.calendars).hint_text("https://dav.example.org/calendars/ada/").desired_width(f32::INFINITY)),
        );
        ui.label(tl!("Contacts"));
        crate::text_menu::field(
            ui.add(egui::TextEdit::singleline(&mut d.contacts).hint_text("https://dav.example.org/addressbooks/ada/").desired_width(f32::INFINITY)),
        );
        hint(ui, t, tl!("The https:// addresses your provider gives for calendars (CalDAV) and contacts (CardDAV). Either may be left empty."));
        // (Its own server keeps them: an Exchange server's, a JMAP account's, Microsoft's.)
        let reads_contacts = account.may_have_contacts_in_dav();
        let unread = !reads_contacts && d.contacts_alone();
        if !reads_contacts && !d.contacts.trim().is_empty() {
            hint(ui, t, tl!("Contacts at this address aren't read for this kind of account."));
        }
        ui.label(tl!("User name"));
        crate::text_menu::field(ui.add(egui::TextEdit::singleline(&mut d.username).hint_text(who.as_str()).desired_width(f32::INFINITY)));
        hint(ui, t, tl!("Leave it empty to sign in with the account's address."));
        if d.forced {
            d.separate = true;
        }
        ui.add_enabled(!d.forced, egui::Checkbox::new(&mut d.separate, tl!("These servers have a password of their own")));
        if d.forced {
            let exchange = app.session.mailbox.account(d.account).is_some_and(|a| a.kind == AccountKind::Exchange);
            let why = if exchange {
                tl!("An Exchange server account's password never goes to these servers: they need their own.")
            } else {
                tl!("This account's sign-in never goes to these servers: they need a password of their own.")
            };
            hint(ui, t, why);
        }
        if d.own_password() {
            // (Before an address is typed or found, the field is for the server Find will find.)
            let room = egui::Margin::from(ui.spacing().button_padding);
            match d.password_origin() {
                Some(origin) => ui.label(crate::i18n::fmt(tl!("Password for {server}"), &[("server", &host_shown(&origin))])),
                None => ui.label(tl!("Password")),
            };
            if crate::secret_field::field(ui, &mut d.password, &mut d.shown, watch, room, |edit| edit).changed() {
                d.password_typed();
            }
            if reads_contacts && d.contacts_elsewhere() {
                hint(ui, t, tl!("The contacts are on another server: File › Info asks for its password."));
            }
            // (A server nothing is read from isn't signed in to: its password is never taken, nor kept.)
            let said = if remember && !unread {
                tl!("Once the server has taken it, MailCraft keeps it in your system's credential store, as File › Options lets it.")
            } else {
                tl!("MailCraft keeps it in memory until you close the app. It is never written to disk.")
            };
            hint(ui, t, said);
        } else {
            hint(ui, t, tl!("The account's mail password is used, and only for these addresses."));
            if app.mail_password_at_hand(d.account).is_none() && app.secret_read.is_none() {
                hint(
                    ui,
                    t,
                    tl!("MailCraft doesn't have the account's mail password yet: Send/Receive asks for it. Or tick the box above and type it here."),
                );
            }
        }
        if let Some(line) = icloud_password(&account, d.password_origin().as_deref()) {
            hint(ui, t, line);
        }
        if app.services.dav_find.is_some() {
            ui.horizontal(|ui| {
                let tip = if app.unconfirmed {
                    tl!("This mailbox was opened from a file: confirm its servers first")
                } else if let Some(line) = elsewhere.filter(|_| d.needs_address(&account)) {
                    line
                } else if d.own_password() && d.contacts_elsewhere() {
                    tl!("Find signs in to one server at a time: leave one of the two addresses empty, or save and give each server its password in File › Info.")
                } else if d.find_password(app).is_none() {
                    tl!("Give the password first.")
                } else {
                    tl!("Look for the servers now.")
                };
                // (A greyed button says why too: egui shows a disabled one's own text only.)
                find = ui.add_enabled(can_find, egui::Button::new(tl!("Find"))).on_hover_text(tip).on_disabled_hover_text(tip).clicked();
                if d.finding.is_some() {
                    ui.spinner();
                    ui.label(tl!("Searching…"));
                }
            });
            hint(
                ui,
                t,
                tl!(
                    "Find asks the typed addresses, or else public name servers and the usual places for your address's domain. The password goes only to a server of yours that asks for it, or one you agree to."
                ),
            );
        }
        if let Some((host, why)) = d.finding.as_ref().and_then(|f| f.question.clone()) {
            ui.label(crate::i18n::fmt(crate::dav_find::question(why), &[("host", &host_shown(&host))]));
            ui.horizontal(|ui| {
                if ui.button(tl!("Send It There")).clicked() {
                    answer = Some(true);
                }
                if ui.button(tl!("Don't Send")).clicked() {
                    answer = Some(false);
                }
            });
        }
        match &d.found {
            Some(Ok(found)) => {
                let line = crate::i18n::fmt(
                    tl!("Found {calendars} and {books}. Save keeps them."),
                    &[
                        ("calendars", &tln!(found.calendars, "{n} calendar", "{n} calendars")),
                        ("books", &tln!(found.address_books, "{n} address book", "{n} address books")),
                    ],
                );
                hint(ui, t, &line);
                let unseen = d.unseen_origins(app);
                if !unseen.is_empty() {
                    let hosts: Vec<String> = unseen.iter().map(|o| host_shown(o)).collect();
                    hint(
                        ui,
                        t,
                        &crate::i18n::fmt(
                            tl!("Save doesn't keep what was found on {hosts}: MailCraft didn't ask you about it. Type its address to use it."),
                            &[("hosts", &hosts.join(", "))],
                        ),
                    );
                }
                if found.passed_over > 0 {
                    hint(
                        ui,
                        t,
                        &tln!(
                            found.passed_over,
                            "{n} other item isn't read (a task list, a plain file)",
                            "{n} other items aren't read (task lists, plain files)"
                        ),
                    );
                }
            }
            Some(Err(failure)) => {
                ui.label(egui::RichText::new(crate::dav_find::said(*failure)).color(t.red));
            }
            None => {}
        }
        if let Some(line) = status(app, &account) {
            hint(ui, t, &line);
        }
        if !d.error.is_empty() {
            ui.label(egui::RichText::new(d.error.as_str()).color(t.red));
        }
        if set_up {
            stop = ui.link(tl!("Stop using these servers")).on_hover_text(stop_tip()).clicked();
        }
        if !unread {
            hint(ui, t, tl!("Saving sends nothing itself. MailCraft then reads the servers on its own."));
        }
        hint(ui, t, tl!("Giving an account other servers can't be undone, and nor can anything done before it."));
        let ready = !(d.calendars.trim().is_empty() && d.contacts.trim().is_empty());
        let (ok, cancel) = buttons(ui, tl!("Save"), ready);
        submit = ok || (enter && ready);
        close = cancel;
    });
    if !open || close {
        return Outcome::Close;
    }
    if let Some(yes) = answer {
        d.answer(yes);
    }
    if find {
        d.find(app);
    }
    if stop {
        return match app.execute("account.davOff", json!({"id": d.account})) {
            Ok(_) => Outcome::Close,
            Err(e) => {
                d.error = e;
                Outcome::Open
            }
        };
    }
    if submit && d.save(app) {
        return Outcome::Close;
    }
    Outcome::Open
}

fn stop_tip() -> &'static str {
    tl!(
        "Forget these addresses and what was read from them. The calendars and contacts on the servers stay as they are. This can't be undone, and nor can anything done before it."
    )
}

/// Where the account's calendars and contacts are, in a line.
fn server_line(a: &Account) -> String {
    let host = a.dav.as_ref().and_then(|server| server.home_origins().first().map(|o| host_shown(o))).unwrap_or_default();
    crate::i18n::fmt(tl!("Calendars and contacts: {server}"), &[("server", &host)])
}

/// Whether the account is Google's, as Find would end its search: the calendars of one can't be read
/// this way, so another server's address is needed.
fn is_google(a: &Account) -> bool {
    let domain = a.email.rsplit_once('@').map_or("", |(_, domain)| domain);
    is_google_host(domain)
        || a.incoming.as_ref().is_some_and(|server| is_google_host(&server.host))
        || a.oauth.as_ref().is_some_and(|o| o.provider == OAuthProvider::Google)
}

/// What to say of an account whose own calendars don't come from a calendar server set up here: a
/// Google one's can't, and a Microsoft sign-in's, an Exchange server's and a JMAP account's come
/// another way. The calendars it is given here are on another server. `None` for any other account.
pub(crate) fn own_calendars_elsewhere(a: &Account) -> Option<&'static str> {
    if is_google(a) {
        return Some(tl!("Google's calendars and contacts can't be read this way. Type the addresses of another server that keeps some for you."));
    }
    let another_way =
        a.oauth.as_ref().is_some_and(|o| o.provider == OAuthProvider::Microsoft) || matches!(a.kind, AccountKind::Exchange | AccountKind::Jmap);
    another_way.then(|| tl!("This isn't for the account's own calendars. Type the address of another server that keeps calendars for you."))
}

/// The account's line in File › Info: where its calendars and contacts are and how the last read
/// went, with a way to set them up or change them. While the feature is off, only what is set up,
/// with a way to stop using it: what was read before stays here and can't be changed.
pub(crate) fn info_row(app: &mut MailApp, ui: &mut Ui, t: &Tokens, a: &Account) {
    if !app.session.dav_enabled && a.dav.is_some() {
        ui.horizontal(|ui| {
            ui.add_space(36.0);
            ui.label(egui::RichText::new(server_line(a)).font(regular(11.5)).color(t.text_dim));
            if ui.link(tl!("Stop using these servers")).on_hover_text(stop_tip()).clicked()
                && let Err(e) = app.execute("account.davOff", json!({"id": a.id}))
            {
                app.status(e);
            }
        });
        ui.add_space(4.0);
    }
    if !app.session.dav_enabled || !may_have(a) {
        return;
    }
    let status = status(app, a);
    ui.horizontal(|ui| {
        ui.add_space(36.0);
        let (line, link) = match a.dav.as_ref() {
            None if own_calendars_elsewhere(a).is_some() => {
                // (Its contacts too, but for one whose own server keeps them.)
                let line = if a.may_have_contacts_in_dav() {
                    tl!("Calendars and contacts from another server: not set up")
                } else {
                    tl!("Calendars from another server: not set up")
                };
                (line.to_string(), tl!("Set Up…"))
            }
            None => (tl!("Calendars and contacts: not set up").to_string(), tl!("Set Up…")),
            Some(_) => (server_line(a), tl!("Change…")),
        };
        ui.label(egui::RichText::new(line).font(regular(11.5)).color(t.text_dim));
        if ui.link(link).on_hover_text(tl!("Where this account's calendars and contacts are kept")).clicked() {
            let _ = app.run("ui.dialog", json!({"name": "davSettings", "id": a.id}));
        }
    });
    for line in [Some(preview(app).to_string()), status].into_iter().flatten() {
        ui.horizontal(|ui| {
            ui.add_space(36.0);
            ui.label(egui::RichText::new(line).font(regular(11.5)).color(t.text_dim));
        });
    }
    ui.add_space(4.0);
}
