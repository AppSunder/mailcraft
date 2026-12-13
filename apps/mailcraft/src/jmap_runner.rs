// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The desktop's side of a JMAP account (M6): `mailcraft-jmap` runs its requests over
//! [`Transport`], which is one HTTPS exchange of `mailcraft_net::https` at a time, on a thread of
//! the job's own, and the pieces of a run reach the window through a channel. It is the host the
//! browser build has in `apps/mailcraft-web/src/jmap.rs`, with sockets in place of `fetch`.
//!
//! **The credential** is the password, or the bearer token when the account says so, that the window
//! hands over with the job. It lives in memory for the length of the job, goes only to the server
//! the session names (the client holds every address of the session to the session's own origin),
//! is not written anywhere and is in no log line. The desktop holds no credential of its own: a job
//! without one is refused as the server would refuse it, and the window asks the owner.
//!
//! **The connection** is `mailcraft_net::https`'s: TLS checked by the system's verifier, plain
//! `http` only to this machine (for tests), no redirect followed (the client follows the session's
//! own on its origin, RFC 8620 §2.2), no cookie, the answer read within the request's own limit and
//! refused unread past it.
//!
//! **Patience.** Each exchange has a time of its own for connecting and the whole answer, by what
//! it is for ([`patience`]): a session little, an API request more, a message downloaded whole or
//! uploaded to be sent the most, so that a large message on a slow line comes down (or goes up)
//! instead of timing out and being tried again and again.
//!
//! **Waiting.** A server's `Retry-After` given as a date is handed to the client as the seconds until
//! then (the client reads no clock); while this computer's clock is plainly not set yet (before
//! [`CLOCK_SET`], as after a boot that hasn't reached a time server), a date is no answer at all and
//! the client waits as it would without one. A busy server ends the run with how long it asked for,
//! as in the browser; the window waits that long before the next one.
//!
//! **Cancel** is heard before each request: an exchange under way finishes (within its patience)
//! and nothing after it goes. Once heard, it holds for the job ([`Stop`]): the window's Stop flag is
//! shared with the runs after it, which set it back, and a job that has seen it, or whose window no
//! longer listens, stops for good. A job never sets the window's flag itself.

use std::future::{Future, ready};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::time::{Duration, Instant};

use mailcraft_engine::cmd::encrypting::Sealer;
use mailcraft_jmap::connection::busy_seconds;
use mailcraft_jmap::fetch::{failed_fetch, fetch_messages};
use mailcraft_jmap::pictures::{Failure, Proxies};
use mailcraft_jmap::{
    Connection, Credentials, Error, HttpExchange, HttpRequest, HttpResponse, RequestKind, RetryAfter, TransportError, UnixTime, Unusable, failed_run,
    sync_mail_sealing,
};
use mailcraft_model::digital_signature::SignatureFormat;
use mailcraft_model::sync::{GraphFetchResult, JmapFetchRequest, JmapMailRequest, JmapMailResult};
use mailcraft_net::NetError;
use mailcraft_ui_egui::jmap_mail::{JmapFetchJob, JmapJob, JmapPictureJob, NoPicture};

use crate::picture_cache::{self, Cache};

use crate::encrypting::DraftSealer;

/// A job's own stop: the window's flag (Stop, another mailbox opened), which is shared and set back
/// for the next run, latched into one that is the job's alone.
#[derive(Clone)]
pub(crate) struct Stop {
    window: Arc<AtomicBool>,
    mine: Arc<AtomicBool>,
}

impl Stop {
    pub(crate) fn new(window: Arc<AtomicBool>) -> Stop {
        Stop { window, mine: Arc::new(AtomicBool::new(false)) }
    }

    /// Whether the job is to stop; once it is, it stays so.
    pub(crate) fn stopped(&self) -> bool {
        if self.window.load(Ordering::Relaxed) {
            self.mine.store(true, Ordering::Relaxed);
        }
        self.mine.load(Ordering::Relaxed)
    }

    /// Stop this job, and no other (its window no longer listens).
    pub(crate) fn stop(&self) {
        self.mine.store(true, Ordering::Relaxed);
    }

    /// The flag the client reads between its steps: the job's own.
    fn flag(&self) -> &AtomicBool {
        &self.mine
    }
}

/// How long an exchange may take, connecting and the whole answer, by what it is for.
pub(crate) fn patience(kind: RequestKind) -> Duration {
    Duration::from_secs(match kind {
        RequestKind::Session => 30,
        RequestKind::Api => 120,
        // (A message whole: up to the client's 50 MB, at a few hundred KB a second.)
        RequestKind::Download => 300,
        // (A message that goes out, uploaded before it is sent: as large as one downloaded whole.)
        RequestKind::Upload => 300,
        // (The desktop app listens to no event source: the head of an answer alone, as a session's.)
        RequestKind::EventSource => 30,
        // (As long as one downloaded directly.)
        RequestKind::Picture => 30,
    })
}

/// The program's side of each exchange: `mailcraft_net::https`, one connection a request, until the
/// job is called off.
pub(crate) struct Transport {
    stop: Stop,
    /// When all its exchanges together are to be over, if they are.
    until: Option<Instant>,
}

impl Transport {
    pub(crate) fn new(stop: Stop) -> Transport {
        Transport { stop, until: None }
    }

    /// One whose exchanges together are waited for no longer than `all`, whatever holds them up ([`within`]).
    pub(crate) fn within(stop: Stop, all: Duration) -> Transport {
        Transport { stop, until: Instant::now().checked_add(all) }
    }

    fn send(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        if self.stop.stopped() {
            return Err(TransportError::Aborted);
        }
        let patience = patience(request.kind());
        let Some(until) = self.until else { return send(request, patience) };
        let request = request.clone();
        within(until.saturating_duration_since(Instant::now()), move |left| send(&request, patience.min(left)))
    }
}

/// `exchange` on a thread of its own, waited for no longer than `left`, which it is told: looking a name up,
/// connecting and shaking hands have limits of their own, or none, beside the answer's. One that takes longer is
/// left to finish by itself, and what it brings is dropped.
pub(crate) fn within<T: Send + 'static>(
    left: Duration,
    exchange: impl FnOnce(Duration) -> Result<T, TransportError> + Send + 'static,
) -> Result<T, TransportError> {
    if left.is_zero() {
        return Err(TransportError::TimedOut);
    }
    let (tx, rx) = sync_channel(1);
    let spawned = std::thread::Builder::new().name("jmap picture".into()).spawn(move || {
        let _ = tx.send(exchange(left));
    });
    spawned.map_err(|_| TransportError::Other)?;
    rx.recv_timeout(left).map_err(|error| match error {
        RecvTimeoutError::Timeout => TransportError::TimedOut,
        RecvTimeoutError::Disconnected => TransportError::Other,
    })?
}

/// One exchange, on this thread.
fn send(request: &HttpRequest, patience: Duration) -> Result<HttpResponse, TransportError> {
    let fields: Vec<(&str, &str)> = request.fields().collect();
    let answer = mailcraft_net::https::send_with(
        &mailcraft_net::https::Request {
            method: request.method().as_str(),
            url: request.url(),
            fields: &fields,
            body: request.body(),
            max_response: request.max_response_bytes(),
            // No certificate the owner trusts beyond the system's: a JMAP account has none.
            trusted: "",
        },
        patience,
    )
    .map_err(|error| judged(&error))?;
    Ok(response(answer, now()))
}

impl HttpExchange for Transport {
    fn exchange(&self, request: &HttpRequest) -> impl Future<Output = Result<HttpResponse, TransportError>> {
        // (The call blocks, on the job's own thread.)
        ready(self.send(request))
    }
}

/// What a failed exchange is to the client, by its kind: nothing of the error's text goes on.
pub(crate) fn judged(error: &NetError) -> TransportError {
    match error {
        NetError::Certificate(_) | NetError::Tls { .. } => TransportError::Tls,
        NetError::Connect { .. } => TransportError::Unreachable,
        _ if mailcraft_net::https::is_too_slow(error) => TransportError::TimedOut,
        _ if mailcraft_net::https::is_too_long(error) => TransportError::BodyTooLarge,
        _ => TransportError::Other,
    }
}

/// The answer as the client reads it, at `now`: the fields it reads, and a `Retry-After` date as the
/// seconds until then.
pub(crate) fn response(answer: mailcraft_net::https::Response, now: UnixTime) -> HttpResponse {
    let mut response = HttpResponse::new(answer.status, answer.body);
    if let Some(kind) = &answer.content_type {
        response.set_field("Content-Type", kind);
    }
    if let Some(location) = &answer.location {
        response.set_field("Location", location);
    }
    match answer.retry_after.as_deref().and_then(RetryAfter::parse) {
        // A date read against a clock that isn't set yet would be an hour's wait, or none.
        Some(RetryAfter::At(_)) if now < CLOCK_SET => {}
        Some(wait) => response.set_field("Retry-After", &wait.delay_from(now).as_secs().to_string()),
        None => {}
    }
    response
}

/// A time this computer's clock is past once it is set: 2026-01-01T00:00:00Z.
pub(crate) const CLOCK_SET: UnixTime = UnixTime::from_secs(1_767_225_600);

/// The clock, for a `Retry-After` date.
fn now() -> UnixTime {
    UnixTime::from_secs(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_secs()))
}

/// The credentials a job goes with: the secret as a bearer token, or as the password of the
/// account's address. `None` when it can't be sent (empty, or more than a header field takes).
pub(crate) fn credentials(email: &str, bearer: bool, secret: &str) -> Option<Credentials> {
    if secret.is_empty() {
        return None;
    }
    if bearer { Credentials::bearer(secret).ok() } else { Credentials::basic(email.trim(), secret).ok() }
}

/// Runs a Send/Receive of a JMAP account on a thread of its own, handing the pieces to the window as
/// they come.
pub(crate) fn run_mail(job: JmapJob, wake: &egui::Context) -> Receiver<JmapMailResult> {
    // Through a channel short enough that a busy window holds the run back instead of piling pieces up.
    let (tx, rx) = sync_channel(8);
    let wake = wake.clone();
    let spawned = std::thread::Builder::new().name("jmap send/receive".into()).spawn(move || {
        let JmapJob { request, secret, cancel } = job;
        let stop = Stop::new(cancel);
        let mine = stop.clone();
        run_mail_with(&request, &secret, &stop, &mut |piece| {
            // Nobody is listening any more (the window closed, or opened another mailbox): this
            // job stops, and the window's flag is left to the runs after it.
            if tx.send(piece).is_err() {
                mine.stop();
            }
            wake.request_repaint();
        });
    });
    // A dropped sender reads as "stopped unexpectedly" in the app.
    if let Err(e) = spawned {
        log::error!("couldn't start Send/Receive for a JMAP account: {e}");
    }
    rx
}

/// [`run_mail`] on this thread: every piece through `emit`, the last one not partial.
pub(crate) fn run_mail_with(request: &JmapMailRequest, secret: &str, stop: &Stop, emit: &mut dyn FnMut(JmapMailResult)) {
    run_mail_sealing(request, secret, stop, &DraftSealer::looking_with(openpgp_key), emit);
}

/// The owner's own OpenPGP key for `address`: one GnuPG has the secret half of here, whose User ID names the
/// address and which can be encrypted to now. Never a key that only came in with a message.
fn openpgp_key(_: SignatureFormat, address: &str, signing: Option<&str>, now: i64) -> Result<Vec<u8>, String> {
    crate::encrypting::copy_key(address, signing, now)
}

/// [`run_mail_with`], with what encrypts to the owner's own key for a server that keeps only encrypted mail.
fn run_mail_sealing(request: &JmapMailRequest, secret: &str, stop: &Stop, sealer: &DraftSealer, emit: &mut dyn FnMut(JmapMailResult)) {
    let Some(credentials) = credentials(&request.email, request.bearer, secret) else {
        return emit(failed_run(request, &Error::CredentialsRefused));
    };
    let seal = |address: &str, message: &[u8]| sealer.seal(SignatureFormat::OpenPgp, address, message, mailcraft_time::now());
    crate::block_on::block_on(async {
        match Connection::connect(Transport::new(stop.clone()), &request.session, credentials).await {
            Ok(connection) => sync_mail_sealing(&connection, request, Some(&seal), stop.flag(), emit).await,
            // Stopped while signing in: as before anything was read.
            Err(Error::Transport(TransportError::Aborted)) if stop.stopped() => emit(stopped(request)),
            Err(error) => emit(failed_run(request, &error)),
        }
    });
}

/// The last piece of a run stopped before it read anything.
fn stopped(request: &JmapMailRequest) -> JmapMailResult {
    JmapMailResult { account: request.account, email: request.email.clone(), session: request.session.clone(), stopped: true, ..Default::default() }
}

/// Fetches messages of a JMAP account whole on a thread of its own.
///
/// (A fetch's flag is its own: the window makes one for each fetch and only ever sets it, never
/// back, so a stop pressed while a request is on its way is heard before the next one.)
pub(crate) fn run_fetch(job: JmapFetchJob, wake: &egui::Context) -> Receiver<GraphFetchResult> {
    let (tx, rx) = std::sync::mpsc::channel();
    let wake = wake.clone();
    let spawned = std::thread::Builder::new().name("jmap message download".into()).spawn(move || {
        let JmapFetchJob { request, secret, cancel } = job;
        let _ = tx.send(run_fetch_with(&request, &secret, &Stop::new(cancel)));
        wake.request_repaint();
    });
    if let Err(e) = spawned {
        log::error!("couldn't start a download for a JMAP account: {e}");
    }
    rx
}

/// [`run_fetch`] on this thread.
pub(crate) fn run_fetch_with(request: &JmapFetchRequest, secret: &str, stop: &Stop) -> GraphFetchResult {
    let Some(credentials) = credentials(&request.email, request.bearer, secret) else {
        return failed_fetch(request, &Error::CredentialsRefused);
    };
    crate::block_on::block_on(async {
        match Connection::connect(Transport::new(stop.clone()), &request.session, credentials).await {
            Ok(connection) => fetch_messages(&connection, request, stop.flag()).await,
            // Called off while signing in: nothing is read, and nothing is said of it.
            Err(Error::Transport(TransportError::Aborted)) if stop.stopped() => {
                GraphFetchResult { account: request.account, email: request.email.clone(), session: request.session.clone(), ..Default::default() }
            }
            Err(error) => failed_fetch(request, &error),
        }
    })
}

/// The longest a picture may take through the account's server, the session and any wait for another picture's
/// read of it included: with a direct download after it ([`mailcraft_net::pictures::PATIENCE`]), less than
/// the window waits, which has to hear what the server says of the account.
pub(crate) const PICTURE_PATIENCE: Duration = Duration::from_secs(28);

/// A picture of a message in an account whose server stores every message encrypted (#1524), on this
/// thread: one kept in `cache` (it may have come for another account: nobody is asked for it), else through the
/// account's server, else with `direct`, and that **only when the server's own session says it fetches none**. Every
/// failure is why there is no picture, and nothing else is tried. With a job on hold nothing is sent at all.
pub(crate) fn picture(
    job: &JmapPictureJob,
    proxies: &Proxies,
    cache: Option<&Arc<Cache>>,
    direct: impl FnOnce(&str) -> Result<Vec<u8>, String>,
) -> Result<Vec<u8>, NoPicture> {
    picture_cache::picture_with(&job.url, cache, job.keep, |url| {
        if let Some(why) = &job.hold {
            return Err(why.clone());
        }
        let credentials = credentials(&job.email, job.bearer, &job.secret).ok_or(NoPicture::SignIn)?;
        // (A picture has no Stop of its own: the window just stops waiting, as for a direct one.)
        let http = Transport::within(Stop::new(Arc::default()), PICTURE_PATIENCE);
        match crate::block_on::block_on(proxies.picture(http, &job.session, &job.email, credentials, url)) {
            Ok(Some(bytes)) => Ok(bytes),
            Ok(None) => direct(url).map_err(NoPicture::Direct),
            Err(failure) => Err(no_picture(&failure)),
        }
    })
}

/// What a failure is to the owner. Nothing the server said goes on.
fn no_picture(failure: &Failure) -> NoPicture {
    let error = failure.error();
    match error {
        Error::CredentialsRefused if matches!(failure, Failure::Picture(_)) => NoPicture::Denied,
        Error::CredentialsRefused => NoPicture::Refused,
        Error::Busy { .. } => NoPicture::Busy(busy_seconds(error)),
        Error::Unusable(Unusable::BodyTooLarge) => NoPicture::TooLarge,
        Error::Transport(_) => NoPicture::Unreachable,
        _ => NoPicture::Failed,
    }
}

#[cfg(test)]
#[path = "jmap_runner_tests.rs"]
mod tests;
