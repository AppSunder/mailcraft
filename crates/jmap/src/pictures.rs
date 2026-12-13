// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pictures on the web, fetched by the account's server so that their sender never sees the reader (#1524).
//!
//! A server that stores every message encrypted may name an address that fetches a picture for its reader
//! (`imageProxyUrl`, [`EncryptedBodies::image_proxy`](crate::EncryptedBodies::image_proxy)). The owner of
//! such an account is told that no sender learns where they are, so **a host fetches a picture itself only
//! on the server's own word that it offers no such thing**: [`Proxies::picture`] answers `Ok(None)` for that
//! alone, from a session it has read. Every failure (no session, credentials turned down, a busy server, an
//! address that can't be used) is an error, and the picture stays a placeholder.
//!
//! What comes back is as hostile as a picture fetched directly: whether it is one is for whoever decodes it.

use std::sync::{Mutex, MutexGuard, PoisonError};

use mailcraft_link::WebLink;

use crate::host::{Host, HostScope};
use crate::{AddressError, Connection, Credentials, Error, HttpExchange, Session, judge_response};

/// The most sessions kept.
const MAX_KEPT: usize = 16;

/// The address a message gave as the server is asked for it: an `http` or `https` one as a browser writes
/// it, with no user name in it and without the fragment, which nobody is ever sent, and not of this computer
/// or a private network as far as its text tells.
pub(crate) fn address(url: &str) -> Result<String, Error> {
    let link = WebLink::parse(url).ok_or(Error::Address(AddressError::UnsupportedScheme))?;
    let text = link.as_str().split('#').next().unwrap_or_default();
    let authority = text.split_once("://").map_or("", |(_, rest)| rest.split(['/', '?']).next().unwrap_or_default());
    if authority.contains('@') {
        return Err(Error::Address(AddressError::UserInfo));
    }
    if Host::parse(link.host())?.scope() > HostScope::Public {
        return Err(Error::Address(AddressError::LocalFromRemote));
    }
    Ok(text.to_owned())
}

/// The sessions read for pictures that name a proxy, kept in memory so that a message with many pictures
/// reads its account's once. By the address of the session as the account has it, and the account's own.
#[derive(Default)]
pub struct Proxies(Mutex<Vec<(String, String, Session)>>);

impl Proxies {
    fn kept(&self) -> MutexGuard<'_, Vec<(String, String, Session)>> {
        // (A thread that died holding it left a list that is still one.)
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn forget(&self, session: &str, email: &str) {
        self.kept().retain(|(at, of, _)| at != session || of != email);
    }

    /// The picture at `url` through the server of the account `email` whose session is at `session`, signed
    /// in with `credentials`. `Ok(None)` when its session, read in this call, offers no proxy: then, and
    /// only then, may the host fetch the picture itself.
    pub async fn picture<H: HttpExchange>(
        &self,
        http: H,
        session: &str,
        email: &str,
        credentials: Credentials,
        url: &str,
    ) -> Result<Option<Vec<u8>>, Error> {
        // An address no server is asked for costs no sign-in either.
        address(url)?;
        let known = self.kept().iter().find(|(at, of, _)| at == session && of == email).map(|(_, _, known)| known.clone());
        let fresh = known.is_none();
        let connection = match known {
            Some(known) => Connection::with_session(http, known, credentials)?,
            None => Connection::connect(http, session, credentials).await?,
        };
        let client = connection.client();
        let Some(request) = client.picture_request(url)? else { return Ok(None) };
        if fresh {
            self.forget(session, email);
            let mut kept = self.kept();
            if kept.len() >= MAX_KEPT {
                kept.remove(0);
            }
            kept.push((session.to_owned(), email.to_owned(), client.session().clone()));
        }
        let answer = connection.http().exchange(&request).await?;
        if let Err(error) = judge_response(&request, &answer, client.redactor()) {
            // The proxy may have moved: the session is read again for the next picture. (Not for a busy
            // server, which is to be left alone, nor for a picture too large.)
            if !matches!(error, Error::Busy { .. } | Error::Unusable(_)) {
                self.forget(session, email);
            }
            return Err(error);
        }
        Ok(Some(answer.into_body()))
    }
}

#[cfg(test)]
mod tests;
