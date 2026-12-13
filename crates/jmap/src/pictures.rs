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

use std::future::poll_fn;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Poll, Waker};

use mailcraft_link::WebLink;

use crate::host::{Host, HostScope};
use crate::{AddressError, Connection, Credentials, Error, HttpExchange, Session, TransportError, judge_response};

/// Why there is no picture, and what that says of the account. Only what the server answered to the account's own
/// request for its session is its word on the credentials: what it answers to a picture's may be the word of
/// the picture's host, whose sender chose it, passed on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// Before the picture was asked for: its address, the credentials, the session.
    Session(Error),
    /// The request for the picture itself.
    Picture(Error),
}

impl Failure {
    /// What went wrong.
    pub fn error(&self) -> &Error {
        match self {
            Failure::Session(error) | Failure::Picture(error) => error,
        }
    }
}

impl From<Error> for Failure {
    fn from(error: Error) -> Failure {
        Failure::Session(error)
    }
}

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

/// A read of an account's session, for everybody who waits for it.
#[derive(Default)]
struct Read(Mutex<(Option<Result<Session, Error>>, Vec<Waker>)>);

/// `of`, locked. (A thread that died holding it left what is still whole.)
fn held<T>(of: &Mutex<T>) -> MutexGuard<'_, T> {
    of.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Read {
    /// What the read came to, once it is over.
    async fn answer(&self) -> Result<Session, Error> {
        poll_fn(|cx| {
            let mut state = held(&self.0);
            if let Some(answer) = &state.0 {
                return Poll::Ready(answer.clone());
            }
            if !state.1.iter().any(|waker| waker.will_wake(cx.waker())) {
                state.1.push(cx.waker().clone());
            }
            Poll::Pending
        })
        .await
    }

    /// The read is over with `answer`, unless it was before.
    fn over(&self, answer: Result<Session, Error>) {
        let waiting = {
            let mut state = held(&self.0);
            state.0.get_or_insert(answer);
            std::mem::take(&mut state.1)
        };
        waiting.into_iter().for_each(Waker::wake);
    }
}

/// An account's read, under way or kept.
struct Kept {
    session: String,
    email: String,
    /// What the read under way goes with; none once it is over.
    with: Option<Credentials>,
    read: Arc<Read>,
}

/// The sessions read for pictures that name a proxy, kept in memory so that a message with many pictures
/// reads its account's once, and the reads under way, so that the first few of them do too. By the address
/// of the session as the account has it, and the account's own.
#[derive(Default)]
pub struct Proxies(Mutex<Vec<Kept>>);

/// A read this call makes. Dropped halfway (its call was given up), nobody goes on waiting for it.
struct Reading<'a> {
    proxies: &'a Proxies,
    read: Arc<Read>,
}

impl Reading<'_> {
    /// The read is over: kept when it names a proxy, and told to those who waited. (Let go of first, so that
    /// nobody who comes after hears that there is none, or of a failure.)
    fn over(&self, answer: Result<Session, Error>) {
        let names_one = |session: &Session| session.encrypted_bodies().is_some_and(|of| matches!(of.image_proxy(), Ok(Some(_))));
        if answer.as_ref().is_ok_and(names_one) {
            for kept in held(&self.proxies.0).iter_mut().filter(|kept| Arc::ptr_eq(&kept.read, &self.read)) {
                kept.with = None;
            }
        } else {
            self.proxies.forget(&self.read);
        }
        self.read.over(answer);
    }
}

impl Drop for Reading<'_> {
    fn drop(&mut self) {
        if held(&self.read.0).0.is_none() {
            self.over(Err(Error::Transport(TransportError::Aborted)));
        }
    }
}

impl Proxies {
    fn forget(&self, read: &Arc<Read>) {
        held(&self.0).retain(|kept| !Arc::ptr_eq(&kept.read, read));
    }

    /// The read to go by for the account `email` at `session`, and whether this call is to make it. One under
    /// way with other credentials is nobody's but theirs: what it is refused says nothing of these.
    fn turn(&self, session: &str, email: &str, credentials: &Credentials) -> (Arc<Read>, bool) {
        let mut all = held(&self.0);
        let mut theirs = all.iter().filter(|kept| kept.session == session && kept.email == email);
        if let Some(kept) = theirs.find(|kept| kept.with.as_ref().is_none_or(|with| with.same(credentials))) {
            return (kept.read.clone(), false);
        }
        let read = Arc::new(Read::default());
        if all.len() >= MAX_KEPT {
            all.remove(0);
        }
        all.push(Kept { session: session.to_owned(), email: email.to_owned(), with: Some(credentials.clone()), read: read.clone() });
        (read, true)
    }

    /// The picture at `url` through the server of the account `email` whose session is at `session`, signed
    /// in with `credentials`. `Ok(None)` when its session, as the server answered it during this call, offers
    /// no proxy: then, and only then, may the host fetch the picture itself.
    ///
    /// That answer is never kept, not for a moment: nothing but the session itself tells that a server offers
    /// a proxy by now, so any picture let past the server on an older word might have gone through it.
    pub async fn picture<H: HttpExchange>(
        &self,
        http: H,
        session: &str,
        email: &str,
        credentials: Credentials,
        url: &str,
    ) -> Result<Option<Vec<u8>>, Failure> {
        // An address no server is asked for costs no sign-in either.
        address(url)?;
        let (read, mine) = self.turn(session, email, &credentials);
        let connection = if mine {
            let reading = Reading { proxies: self, read: read.clone() };
            let connected = Connection::connect(http, session, credentials).await;
            reading.over(connected.as_ref().map(|connection| connection.client().session().clone()).map_err(Clone::clone));
            connected?
        } else {
            Connection::with_session(http, read.answer().await?, credentials)?
        };
        let client = connection.client();
        let Some(request) = client.picture_request(url)? else { return Ok(None) };
        let answer = connection.http().exchange(&request).await.map_err(|error| Failure::Picture(error.into()))?;
        if let Err(error) = judge_response(&request, &answer, client.redactor()) {
            // The proxy may have moved: the session is read again for the next picture. (Not for a busy
            // server, which is to be left alone, nor for a picture too large.)
            if !matches!(error, Error::Busy { .. } | Error::Unusable(_)) {
                self.forget(&read);
            }
            return Err(Failure::Picture(error));
        }
        Ok(Some(answer.into_body()))
    }
}

#[cfg(test)]
mod tests;
