// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Where an account's calendar and contacts servers are (CalDAV and CardDAV; [`DavServer`], held
//! by [`crate::Account::dav`]), what is known of each of their collections, and what the settings
//! must be before anything of the owner's is sent there (#209, spec C4, ADR 0026).
//!
//! Settings are checked as text, as an [`crate::EwsServer`]'s are: that takes no network library,
//! so the engine and the browser build can do it, and a host that is about to connect checks them
//! again, since a mailbox file is hostile too.
//!
//! **The password is per origin.** A DAV server's password is never kept here, and never borrowed
//! from another origin: a home and every collection is on an origin (scheme, host and port,
//! [`origin_of`]), and what a host holds for one origin is sent to that origin alone
//! ([`DavServer::origins`] lists them; the credential store names an entry by address, origin,
//! user name and pinned certificate).

use serde::{Deserialize, Serialize};

use crate::{Rgb, is_exchange_online, is_google_host, is_microsoft_domain};

/// What is known of one calendar or address book of the server, between two runs (ADR 0026): kept
/// in the mailbox file with the account, written in the same step as the events or contacts it
/// brought, so that a crash can't leave a token ahead of the data. Not a setting: an edit of the
/// settings leaves it as it is, unless the server changes, which forgets it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DavCollectionState {
    /// The collection's address, absolute (it may be on another origin than the home: iCloud's).
    /// Never written to a log.
    pub href: String,
    /// What the server calls it.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// An address book (CardDAV), else a calendar.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub contacts: bool,
    /// The colour the server gave it, when it did.
    #[serde(skip_serializing_if = "Option::is_none", deserialize_with = "crate::sync::lenient")]
    pub color: Option<Rgb>,
    /// The owner may not change what is in it (`current-user-privilege-set`, or not known yet).
    pub read_only: bool,
    /// The kinds of component it holds (`VEVENT`, `VTODO`), as `supported-calendar-component-set`
    /// said; empty when it didn't say. Of an address book: the vCard versions it takes
    /// (`supported-address-data`).
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::sync::lenient_list")]
    pub components: Vec<String>,
    /// Where the collection's changes go on from (RFC 6578), opaque; empty before the first read.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sync_token: String,
    /// The collection's change tag (`getctag`), opaque, for a server without sync tokens.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub ctag: String,
    /// Of an address book: a card that had changed was passed over, as its contact's deletion
    /// waited. It is read from the start once none waits any more.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub afresh: bool,
}

/// Nothing is known of the owner's rights until the server has said, so a collection starts, and a
/// file that doesn't say reads, as read-only.
impl Default for DavCollectionState {
    fn default() -> Self {
        DavCollectionState {
            href: String::new(),
            name: String::new(),
            contacts: false,
            color: None,
            read_only: true,
            components: Vec::new(),
            sync_token: String::new(),
            ctag: String::new(),
            afresh: false,
        }
    }
}

/// The address and name stay out of debug output, which may reach a log.
impl std::fmt::Debug for DavCollectionState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DavCollectionState")
            .field("href", &!self.href.is_empty())
            .field("contacts", &self.contacts)
            .field("read_only", &self.read_only)
            .field("sync_token", &!self.sync_token.is_empty())
            .finish()
    }
}

/// The calendar and contacts servers of an account. Plain settings: the password is given by
/// whoever holds the connection, per origin, and is never kept here.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DavServer {
    /// The addresses of the calendar homes (`calendar-home-set`), absolute, at most
    /// [`DavServer::MAX_HOMES`]; empty: no calendars. They may name the organisation's servers,
    /// so they are never written to a log; [`DavServer::check_home`] says whether one may be used.
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::sync::lenient_list")]
    pub calendar_homes: Vec<String>,
    /// The addresses of the contacts homes (`addressbook-home-set`), as above.
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::sync::lenient_list")]
    pub contact_homes: Vec<String>,
    /// The name the account signs in with; empty means the account's own (its address).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub username: String,
    /// The SHA-256 fingerprint (64 hexadecimal digits) of the one certificate the owner chose to
    /// trust for this account although the system doesn't; empty when none is. Never an "ignore
    /// errors" switch.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub trusted: String,
    /// The password for these servers is not the account's own: the owner gave one for them.
    /// Either way it is held, and sent, per origin.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub separate_password: bool,
    /// What is known of each collection, at most [`DavServer::MAX_COLLECTIONS`]. Not a setting.
    #[serde(skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::sync::lenient_list")]
    pub collections: Vec<DavCollectionState>,
    /// What a later version wrote here that this one doesn't know, kept as it was so that saving
    /// here doesn't lose it.
    #[serde(flatten, skip_serializing_if = "serde_json::Map::is_empty")]
    pub other: serde_json::Map<String, serde_json::Value>,
}

/// Only whether each field is set: an address, a name and a fingerprint stay out of debug output,
/// which may reach a log.
impl std::fmt::Debug for DavServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DavServer")
            .field("calendar_homes", &self.calendar_homes.len())
            .field("contact_homes", &self.contact_homes.len())
            .field("username", &!self.username.is_empty())
            .field("trusted", &!self.trusted.is_empty())
            .field("separate_password", &self.separate_password)
            .field("collections", &self.collections.len())
            .field("other", &!self.other.is_empty())
            .finish()
    }
}

impl DavServer {
    /// Longest address, in characters.
    pub const MAX_ADDRESS: usize = 2048;
    /// Most homes of each kind.
    pub const MAX_HOMES: usize = 8;
    /// Most collections an account keeps state for (spec Q18).
    pub const MAX_COLLECTIONS: usize = 50;
    /// Longest user name, in characters.
    pub const MAX_USERNAME: usize = crate::EwsServer::MAX_USERNAME;

    /// Whether `address` may be a DAV home or collection address: `Ok`, or why not, in words that
    /// follow the setting's name. `https://` only (plain `http://` to this computer only, for
    /// tests), no control character, space or backslash, no user name in front of the server, a
    /// plausible server name and port, and not Microsoft's (a Microsoft account signs in on
    /// Microsoft's page) nor Google's (a password never goes there: Google signs in with a token).
    pub fn check_home(address: &str) -> Result<(), &'static str> {
        let host = crate::jmap_server::accepted(address)?;
        if is_exchange_online(host) || is_microsoft_domain(host) {
            return Err("is on a Microsoft server: Microsoft 365 and Outlook.com is added as a Microsoft account, not as a calendar server");
        }
        if is_google_host(host) {
            return Err("is on a Google server: a password is never sent there");
        }
        Ok(())
    }

    /// Whether `name` may be a user name (as [`crate::EwsServer::check_username`]).
    pub fn check_username(name: &str) -> Result<(), &'static str> {
        crate::EwsServer::check_username(name)
    }

    /// Whether `fingerprint` is none, or a SHA-256 fingerprint as 64 hexadecimal digits.
    pub fn check_fingerprint(fingerprint: &str) -> Result<(), &'static str> {
        crate::EwsServer::check_fingerprint(fingerprint)
    }

    /// Whether `homes` may be a list of homes: not too many, each one usable.
    pub fn check_homes(homes: &[String]) -> Result<(), &'static str> {
        if homes.len() > Self::MAX_HOMES {
            return Err("names more than 8 homes");
        }
        homes.iter().try_for_each(|home| Self::check_home(home))
    }

    /// Why these settings can't be used, when they can't: the setting at fault (`homes`,
    /// `username`, `trusted`) and why, in words that follow its name.
    pub fn problem(&self) -> Option<(&'static str, &'static str)> {
        if self.calendar_homes.is_empty() && self.contact_homes.is_empty() {
            return Some(("homes", "need a calendar or contacts address"));
        }
        Self::check_homes(&self.calendar_homes)
            .err()
            .or_else(|| Self::check_homes(&self.contact_homes).err())
            .map(|why| ("homes", why))
            .or_else(|| Self::check_username(&self.username).err().map(|why| ("username", why)))
            .or_else(|| Self::check_fingerprint(&self.trusted).err().map(|why| ("trusted", why)))
    }

    /// The origins the server's homes and collections are on, each once, in the order met: where a
    /// password may be asked for and held, one per origin ([`origin_of`]). Addresses that can't
    /// be used name none.
    pub fn origins(&self) -> Vec<String> {
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut origins: Vec<String> = Vec::new();
        let named = self.calendar_homes.iter().chain(&self.contact_homes).map(String::as_str).chain(self.collections.iter().map(|c| c.href.as_str()));
        for address in named {
            if let Some(origin) = origin_of(address)
                && seen.insert(origin.clone())
            {
                origins.push(origin);
            }
        }
        origins
    }

    /// The origins of the homes the owner's settings name, each once: the only origins the
    /// account's mail password may go to ([`DavServer::may_use_mail_password`]). A collection's
    /// origin is not here for being named in a server's answer.
    pub fn home_origins(&self) -> Vec<String> {
        let mut origins: Vec<String> = Vec::new();
        for origin in self.calendar_homes.iter().chain(&self.contact_homes).filter_map(|home| origin_of(home)) {
            if !origins.contains(&origin) {
                origins.push(origin);
            }
        }
        origins
    }

    /// Whether the account's own (mail) password may be sent to `origin` ([`origin_of`] form), as
    /// far as the settings say: the owner didn't give these servers a password of their own, and
    /// `origin` is one a home of the settings is on. (Settings that came in a file were put right
    /// by [`DavServer::repair`] when it was read, so a home here is one a password may go to.) The
    /// account's kind has the last word: [`crate::Account::dav_may_use_mail_password`].
    pub fn may_use_mail_password(&self, origin: &str) -> bool {
        !self.separate_password && self.home_origins().iter().any(|home| home == origin)
    }

    /// Longest sync token or change tag kept, in characters (a longer one is the server's
    /// mistake, or a file's).
    pub const MAX_TOKEN: usize = 1024;
    /// Most component names a collection keeps, and the longest.
    const MAX_COMPONENTS: usize = 16;
    const MAX_COMPONENT: usize = 64;

    /// Puts right what a hostile or damaged mailbox file may hold, so that nothing in it costs
    /// more than the limits say and no address survives that a password could not be sent to:
    /// homes and collections whose address fails [`DavServer::check_home`] (plain http to another
    /// computer, a Microsoft or Google host, user info) are dropped, each address is kept once,
    /// homes are cut to [`DavServer::MAX_HOMES`] and collections to
    /// [`DavServer::MAX_COLLECTIONS`], texts are cut to their limits, and a pin that isn't a
    /// fingerprint is forgotten (the system alone then judges the certificate). Whether anything
    /// changed. A user name that can't be used is left for [`DavServer::problem`] to say.
    pub fn repair(&mut self) -> bool {
        let before = (self.calendar_homes.len(), self.contact_homes.len(), self.collections.len(), self.trusted.clone());
        let mut changed = false;
        for homes in [&mut self.calendar_homes, &mut self.contact_homes] {
            let mut seen = std::collections::HashSet::new();
            homes.retain(|home| Self::check_home(home).is_ok() && seen.insert(home.clone()));
            if homes.len() > Self::MAX_HOMES {
                homes.truncate(Self::MAX_HOMES);
            }
        }
        let mut seen = std::collections::HashSet::new();
        self.collections.retain(|c| Self::check_home(&c.href).is_ok() && seen.insert(c.href.clone()));
        self.collections.truncate(Self::MAX_COLLECTIONS);
        for c in &mut self.collections {
            if c.name.chars().nth(crate::MAX_NAME).is_some() {
                c.name = c.name.chars().take(crate::MAX_NAME).collect();
                changed = true;
            }
            for token in [&mut c.sync_token, &mut c.ctag] {
                if token.chars().nth(Self::MAX_TOKEN).is_some() {
                    token.clear();
                    changed = true;
                }
            }
            let components = c.components.len();
            c.components.truncate(Self::MAX_COMPONENTS);
            c.components.retain(|name| name.chars().count() <= Self::MAX_COMPONENT);
            changed |= c.components.len() != components;
        }
        if Self::check_fingerprint(&self.trusted).is_err() {
            self.trusted.clear();
        }
        changed || before != (self.calendar_homes.len(), self.contact_homes.len(), self.collections.len(), self.trusted.clone())
    }

    /// The name of the server the first home is on (`dav.example.org`), when the address may be
    /// used: for telling the owner which server it is, without the rest of the address.
    pub fn host(&self) -> Option<&str> {
        self.calendar_homes.iter().chain(&self.contact_homes).find_map(|home| crate::jmap_server::accepted(home).ok())
    }

    /// What a read of these calendars is made under, for the account at `email`: the address, the
    /// name that signs in, the pinned certificate and the calendar homes. A read made under one
    /// identity is never taken in under another ([`crate::DavAsk::server`]): a job that went out
    /// before the settings changed brings the old server's calendars, or the old user's. Held in
    /// memory only, and never logged.
    pub fn identity(&self, email: &str) -> String {
        let email = email.trim().to_lowercase();
        let user = self.user(&email);
        let mut out = format!("{email}\n{user}\n{}", self.trusted.trim().to_lowercase());
        for home in &self.calendar_homes {
            out.push('\n');
            out.push_str(home.trim());
        }
        out
    }

    /// Whether `other` is another server than this: other homes, another user name or another
    /// pinned certificate. What was kept for the old one (the collections' tokens, the secrets
    /// held for it) is not given to the new.
    ///
    /// [`DavServer::left_by`] says what of it goes.
    pub fn is_another_server(&self, other: &DavServer) -> bool {
        let homes = |s: &DavServer| {
            let mut all: Vec<(bool, String)> = s
                .calendar_homes
                .iter()
                .map(|h| (false, h.trim().to_string()))
                .chain(s.contact_homes.iter().map(|h| (true, h.trim().to_string())))
                .collect();
            all.sort();
            all
        };
        homes(self) != homes(other) || !self.signs_in_as(other)
    }

    /// The name that signs in to this server, for the account at `email`.
    fn user(&self, email: &str) -> String {
        if self.username.trim().is_empty() { email.trim().to_lowercase() } else { self.username.trim().to_string() }
    }

    /// Whether `other` is another server than this ([`DavServer::is_another_server`]), or the account,
    /// at `email` then and at `other_email` in `other`, signs in to it under another name: without a
    /// user name of its own that is its address.
    pub fn is_another_place(&self, email: &str, other: &DavServer, other_email: &str) -> bool {
        self.is_another_server(other) || self.user(email) != other.user(other_email)
    }

    /// Whether `other` has the same user name and the same pinned certificate.
    fn signs_in_as(&self, other: &DavServer) -> bool {
        self.username.trim() == other.username.trim() && self.trusted.trim().to_lowercase() == other.trusted.trim().to_lowercase()
    }

    /// The collections (their addresses) that go when these settings become `now`. All of them
    /// under another user name or certificate; else only those of a kind (calendars, contacts)
    /// that lost a home, and of that only those under none of the homes it has now.
    pub fn left_by(&self, now: &DavServer) -> Vec<String> {
        self.collections.iter().filter(|c| self.leaves(now, &c.href, c.contacts)).map(|c| c.href.clone()).collect()
    }

    /// Whether the collection at `href`, of that kind, goes when these settings become `now`.
    pub fn leaves(&self, now: &DavServer, href: &str, contacts: bool) -> bool {
        // (One server may be written in several ways, [`origin_of`], and so may a path, [`plain_path`],
        // and a query, [`plain_text`].)
        let place = |address: &str| {
            let address = address.trim();
            let (_, rest) = address.split_once("://")?;
            // (Only the path is a path: dot segments in a query are none.)
            let (path, query) = rest.split_at(rest.find(['?', '#']).unwrap_or(rest.len()));
            let path = path.split_once('/').map_or("", |(_, path)| path);
            let query = plain_text(query, b"/?#").unwrap_or_else(|| query.to_string());
            Some((origin_of(address)?, plain_path(path) + &query))
        };
        let homes = |s: &DavServer| -> Vec<(String, String)> {
            let homes = if contacts { &s.contact_homes } else { &s.calendar_homes };
            homes.iter().filter_map(|h| place(h)).collect()
        };
        let (was, stay) = (homes(self), homes(now));
        let here = place(href);
        let under = |(origin, path): &(String, String)| {
            here.as_ref().is_some_and(|(o, p)| {
                o == origin && (path.is_empty() || p.strip_prefix(path.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')))
            })
        };
        !self.signs_in_as(now) || (!was.iter().all(|h| stay.contains(h)) && !stay.iter().any(under))
    }
}

/// `path` (after the first `/`) as the reader of a server's answers writes one, without a `/` at its
/// end: escapes that aren't needed undone and the others in capitals, what needs one escaped, and
/// dot segments gone. One that can't be written so (an escape cut short, `..` past the root) is as
/// it was: it is no other than itself.
fn plain_path(path: &str) -> String {
    let plain = || {
        let mut out: Vec<String> = Vec::new();
        for raw in path.split('/') {
            let segment = plain_text(raw, b"")?;
            match segment.as_str() {
                "." => {}
                ".." => drop(out.pop()?),
                _ => out.push(segment),
            }
        }
        Some(out.join("/"))
    };
    plain().unwrap_or_else(|| path.to_string()).trim_end_matches('/').to_string()
}

/// `text` (a path's segment, or a query with what stands `bare` in one) with the escapes that aren't
/// needed undone and the others in capitals, and what needs one escaped. `None` when an escape is cut
/// short. An escape of a character with a meaning of its own (`&`, `/`) stays: it means another thing.
fn plain_text(text: &str, bare: &[u8]) -> Option<String> {
    let (mut out, mut bytes) = (String::new(), text.bytes());
    while let Some(b) = bytes.next() {
        let mut digit = || bytes.next().and_then(|b| char::from(b).to_digit(16)).and_then(|d| u8::try_from(d).ok());
        let (b, escaped) = if b == b'%' { (digit()?.checked_mul(16)?.checked_add(digit()?)?, true) } else { (b, false) };
        let needs_none = b.is_ascii_alphanumeric() || b"-._~".contains(&b) || (!escaped && (b"!$&'()*+,;=:@".contains(&b) || bare.contains(&b)));
        if needs_none { out.push(char::from(b)) } else { out.push_str(&format!("%{b:02X}")) }
    }
    Some(out)
}

/// The origin of `address` (`https://dav.example.org`, `https://dav.example.org:8443`): the scheme
/// and host in lower case and the port when it isn't the scheme's own; `None` when the address
/// may not be used ([`DavServer::check_home`] says why: Microsoft's and Google's hosts have no origin). Two addresses with the same origin share
/// a password; one with another origin never does.
pub fn origin_of(address: &str) -> Option<String> {
    use crate::jmap_server::{after_scheme, split_authority};
    // (The refusals of a home are the origin's too: no password is ever held for Microsoft's or
    // Google's hosts.)
    DavServer::check_home(address).ok()?;
    let (scheme, default_port, rest) =
        if let Some(rest) = after_scheme(address, "https://") { ("https", "443", rest) } else { ("http", "80", after_scheme(address, "http://")?) };
    let authority = rest.get(..rest.find(['/', '?', '#']).unwrap_or(rest.len()))?;
    let (host, port) = split_authority(authority).ok()?;
    // (An IPv6 address in its canonical form: `[::1]` and `[0:0:0:0:0:0:0:1]` are one host.)
    let host = match host.strip_prefix('[').and_then(|inside| inside.strip_suffix(']')).map(str::parse::<std::net::Ipv6Addr>) {
        Some(Ok(ip)) => format!("[{ip}]"),
        _ => host.to_ascii_lowercase().trim_end_matches('.').to_string(),
    };
    Some(match port.filter(|port| port.trim_start_matches('0') != default_port) {
        Some(port) => format!("{scheme}://{host}:{}", port.trim_start_matches('0')),
        None => format!("{scheme}://{host}"),
    })
}

impl crate::Account {
    /// Whether an account of this kind may have calendar and contacts servers of its own: one that
    /// has mail servers or a server of its own (IMAP, JMAP, Exchange server), not a Microsoft account
    /// (Microsoft Graph keeps its calendars) nor one that only lives here, nor a shared mailbox
    /// (which follows its owner's), nor an online archive (which has no server or sign-in of its
    /// own, and no line in Confirm servers, #2412). Settings that a file gives any other account
    /// are never used: nothing is read from them and no password goes there, so that every host a
    /// secret may go to is one Confirm servers shows (#2280). The one place this is decided.
    pub fn may_have_dav(&self) -> bool {
        !self.is_shared()
            && !self.is_archive()
            && matches!(self.kind, crate::AccountKind::Imap | crate::AccountKind::Jmap | crate::AccountKind::Exchange)
    }

    /// Whether the account's contacts are kept on a contacts server (CardDAV) its settings name.
    /// Not those of an account whose own server keeps them (Exchange server, JMAP): each contacts
    /// folder belongs to one server, and what waits to be sent for the account goes to that one.
    pub fn contacts_in_dav(&self) -> bool {
        self.may_have_contacts_in_dav() && self.dav.as_ref().is_some_and(|d| !d.contact_homes.is_empty())
    }

    /// The origins of its servers that are signed in to, each once: the calendar homes', and the
    /// contact homes' when its contacts are read there. The password of any other is neither asked
    /// for nor looked up.
    pub fn dav_read_origins(&self) -> Vec<String> {
        let Some(server) = self.dav.as_ref() else { return Vec::new() };
        let contacts = server.contact_homes.iter().filter(|_| self.contacts_in_dav());
        let read: Vec<String> = server.calendar_homes.iter().chain(contacts).filter_map(|home| origin_of(home)).collect();
        server.home_origins().into_iter().filter(|origin| read.contains(origin)).collect()
    }

    /// Whether a contacts server named in the account's settings is read: no other server keeps
    /// its contacts (an Exchange server, a JMAP server, Microsoft for one that signs in there).
    pub fn may_have_contacts_in_dav(&self) -> bool {
        self.may_have_dav() && self.kind == crate::AccountKind::Imap && !self.keeps_contacts()
    }

    /// Whether the account's mail secret never goes to a calendar or contacts server, whatever a
    /// setting, a file or the window says: an Exchange server (EWS) account's password (often the
    /// owner's password for a whole organisation), and a secret that is a token rather than a
    /// password: a JMAP account's bearer token, an OAuth sign-in's, one GNOME Online Accounts
    /// holds (#2408). The one place this is decided.
    pub fn mail_secret_never_to_dav(&self) -> bool {
        self.kind == crate::AccountKind::Exchange
            || (self.kind == crate::AccountKind::Jmap && self.jmap.as_ref().is_some_and(|j| j.bearer))
            || self.oauth.is_some()
            || self.goa.is_some()
    }

    /// Whether the account's calendar and contacts servers sign in with a password of their own:
    /// the owner said so, or its mail secret never goes to them
    /// ([`crate::Account::mail_secret_never_to_dav`]). Fail-closed: such servers always want
    /// their own.
    pub fn dav_own_password(&self) -> bool {
        self.mail_secret_never_to_dav() || self.dav.as_ref().is_some_and(|d| d.separate_password)
    }

    /// Whether the account's mail password may be sent to `origin` ([`origin_of`] form): never for
    /// an account that may have no such servers ([`crate::Account::may_have_dav`]), nor for
    /// one whose mail secret never goes to them ([`crate::Account::dav_own_password`]), else as its settings say
    /// ([`DavServer::may_use_mail_password`]). The one place this is decided.
    pub fn dav_may_use_mail_password(&self, origin: &str) -> bool {
        self.may_have_dav() && !self.dav_own_password() && self.dav.as_ref().is_some_and(|d| d.may_use_mail_password(origin))
    }
}

/// A [`DavServer`] from a mailbox file, or none when what the file holds isn't one, put right
/// ([`DavServer::repair`]) as it is read.
pub(crate) fn lenient_repaired<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<DavServer>, D::Error> {
    let mut server = crate::sync::lenient::<D, DavServer>(deserializer)?;
    if let Some(server) = server.as_mut() {
        server.repair();
    }
    Ok(server)
}

#[cfg(test)]
#[path = "dav_server_tests.rs"]
mod dav_server_tests;
