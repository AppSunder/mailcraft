// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An account's calendar and contacts servers (CalDAV and CardDAV, #209, spec C4): the settings
//! ([`DavServer`], `Account::dav`) and the commands that set and clear them, and the host's side of
//! a synchronisation, which for now only refuses ([`super::dav_sync`]).
//!
//! The engine asks nothing of any server. `account.davSet` checks the settings as text, as
//! `account.edit` does an Exchange server's, and keeps them; nothing is sent until a host with
//! sockets is asked to look, which it does only for what these settings name. The password is
//! never a setting: the window holds it, per origin ([`DavServer::origins`]), and never lends one
//! origin's to another.
//!
//! A preview ([`Session::dav_enabled`]): on in the desktop app unless it is started with
//! `MAILCRAFT_DAV=0`, off everywhere else. Calendars are only read, unless it is started with
//! `MAILCRAFT_DAV=1` ([`Session::dav_writes_on`]).

use mailcraft_model::{Account, DavServer};
use serde_json::{Value, json};

use super::{bad, fail};
use crate::{CmdError, CmdResult, CommandSpec, Session, p};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("account.davSet", "Calendar and Contacts Server", "File › Info", set)
            .params(r#"{"id": number (an account), "calendarHomes"?: [string] (the https:// addresses of its CalDAV homes, at most 8), "contactHomes"?: [string] (its CardDAV homes), "username"?: string (the name that signs in; empty: the account's address), "trusted"?: string (the SHA-256 fingerprint of the one certificate trusted for these servers besides the system's), "separatePassword"?: bool (the password for them is not the account's own)} — keeps where the account's calendars and contacts are. Checked as text only: https, no user name in an address, not Microsoft's or Google's; nothing is sent. The password is never a setting: it is held per origin, and never borrowed from another. Another home, user name or certificate is another server: what was kept of the old one (each collection's sync state) is forgotten. Answers {"id", "origins": number, "changedServer": bool, "unanswered": [string] (titles of meetings whose answer was still to reach the server: it was given up)}"#)
            .when(switched_on),
        CommandSpec::new("account.davOff", "Stop Using Calendar and Contacts Server", "File › Info", off)
            .params(r#"{"id": number (an account)} — forgets where the account's calendars and contacts server is and what was kept of its collections; nothing is sent and nothing is removed from the server. Answers {"id", "off": bool (the account had one), "unanswered": [string] (titles of meetings whose answer was still to reach the server: it was given up)}"#),
    ]
}

/// Why the feature is out of reach, when it is: the host didn't switch it on.
pub(super) fn switched_on(s: &Session) -> Option<&'static str> {
    if s.dav_enabled { None } else { Some("isn't switched on yet") }
}

/// Whether an account may have calendar and contacts servers of its own
/// ([`Account::may_have_dav`]). The window asks the same before it offers them.
pub fn may_have(a: &Account) -> bool {
    a.may_have_dav()
}

/// The list of addresses a command's `key` holds, over `before`, or an error naming it.
fn homes(v: &Value, key: &str, before: &[String]) -> Result<Vec<String>, CmdError> {
    match v.get(key) {
        None => Ok(before.to_vec()),
        Some(Value::Array(list)) => {
            if list.len() > DavServer::MAX_HOMES {
                return Err(bad(format!("`{key}` has at most {} addresses", DavServer::MAX_HOMES)));
            }
            let mut homes: Vec<String> = Vec::new();
            for entry in list {
                let Value::String(address) = entry else { return Err(bad(format!("`{key}` is a list of strings"))) };
                let address = address.trim().to_string();
                if !homes.contains(&address) {
                    homes.push(address);
                }
            }
            Ok(homes)
        }
        Some(_) => Err(bad(format!("`{key}` is a list of strings"))),
    }
}

fn set(s: &mut Session, v: &Value) -> CmdResult {
    let id = p::req_id(v, "id")?;
    let account = s.mailbox.account(id).ok_or_else(|| failed!("no account with id {id}", id))?;
    if !may_have(account) {
        return Err(fail(
            "this account has no calendar and contacts server of its own: a Microsoft account keeps its calendars through Microsoft, and a shared mailbox follows its owner's",
        ));
    }
    let before = account.dav.clone();
    let mut server = before.clone().unwrap_or_default();
    server.calendar_homes = homes(v, "calendarHomes", &server.calendar_homes)?;
    server.contact_homes = homes(v, "contactHomes", &server.contact_homes)?;
    for (key, field) in [("username", &mut server.username), ("trusted", &mut server.trusted)] {
        match v.get(key) {
            None => {}
            Some(Value::String(text)) => *field = text.trim().to_string(),
            Some(_) => return Err(bad(format!("`{key}` is a string"))),
        }
    }
    match v.get("separatePassword") {
        None => {}
        Some(Value::Bool(separate)) => server.separate_password = *separate,
        Some(_) => return Err(bad("`separatePassword` is true or false")),
    }
    // (An Exchange server account's mail password never goes to these servers: they always have
    // their own, whatever was asked, #1971; nor does a token, a JMAP account's bearer one, #1014,
    // or an OAuth sign-in's, #2408.)
    if account.mail_secret_never_to_dav() {
        server.separate_password = true;
    }
    if let Some((setting, why)) = server.problem() {
        let name = match setting {
            "homes" => "`calendarHomes` and `contactHomes`",
            "username" => "`username`",
            _ => "`trusted`",
        };
        return Err(bad(format!("{name} {why}")));
    }
    // Another server is another place: what the old one said of its collections is not the new
    // one's. (A change of the password flag alone is no other server.)
    let changed = before.as_ref().is_some_and(|was| was.is_another_server(&server));
    let old_collections: Vec<String> =
        if changed { before.iter().flat_map(|was| was.collections.iter().map(|c| c.href.clone())).collect() } else { Vec::new() };
    if changed {
        server.collections.clear();
    }
    let unanswered = super::dav_answers::unsettled(&s.mailbox, id, &old_collections);
    let origins = server.origins().len();
    s.mailbox.account_mut(id)?.dav = Some(server);
    if changed {
        super::dav_sync::forget_account(s, id, &old_collections);
    }
    s.dirty = true;
    Ok(json!({"id": id, "origins": origins, "changedServer": changed, "unanswered": unanswered}))
}

fn off(s: &mut Session, v: &Value) -> CmdResult {
    let id = p::req_id(v, "id")?;
    let account = s.mailbox.account_mut(id).map_err(|_| failed!("no account with id {id}", id))?;
    let old = account.dav.take();
    let had = old.is_some();
    let mut unanswered = Vec::new();
    if let Some(old) = old {
        let collections: Vec<String> = old.collections.iter().map(|c| c.href.clone()).collect();
        unanswered = super::dav_answers::unsettled(&s.mailbox, id, &collections);
        super::dav_sync::forget_account(s, id, &collections);
        s.dirty = true;
    }
    Ok(json!({"id": id, "off": had, "unanswered": unanswered}))
}
