// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Answering a meeting that is on a calendar server (#209): Accept, Tentative and Decline, and no
//! other change to a meeting.
//!
//! The answer is written into the server's own document, where it changes the owner's `PARTSTAT`
//! and nothing else ([`mailcraft_ical::answer`]), and the server tells the organizer (RFC 6638).
//! So nothing is mailed from here, and an answer is taken only where the server said it does that
//! (`DavCollectionState::schedules`), for a document that says who the owner is in it, and with
//! the owner's yes (`"send": true`).
//!
//! **Never two answers, and none lost.** Each is put once, over the version the owner answered
//! (`If-Match`). What the server made of it is not taken from the word of the put alone: the
//! meeting is read again, and the answer is through when the server's document shows it. Until
//! then it is *out* ([`EventChange::out`]) and is not put again; only a read that shows the very
//! version it was made on says that it never arrived. Anything else gives it up: the meeting shows
//! as the server has it, and the owner is told.

use mailcraft_ical::AnswerError;
use mailcraft_model::dav_down::MAX_READ;
use mailcraft_model::remote::{EventChange, EventChangeKind, MAX_EVENT_OPS};
use mailcraft_model::{DavAsk, DavAskCollection, DavDownload, DavProblem, DavPutOver, DavReadState, DavUpdate, Event, Id, Mailbox, Response};
use serde_json::{Value, json};

use super::calendar::Part;
use super::dav_sync::{Took, raw, resource_of, within};
use super::{bad, fail, remote};
use crate::{CmdError, CmdResult, Session, p};

/// An answer that still isn't seen on the server after this many tries is given up.
pub(super) const MAX_TRIES: u32 = 5;
/// Each at least this long (seconds) after the one before: runs follow each other within seconds
/// while there is much to read, and a server may take a moment to show an answer.
const TRY_EVERY: i64 = 30;
/// And one whose calendar the server answers for, but never to the end, after this many runs and
/// this long (seconds) between them: a server that is down often answers with errors, and is asked
/// every minute. The time is added up from run to run, at most an hour for each, so that neither a
/// day without the server nor a clock that is changed counts as one.
pub(super) const MAX_UNREAD: u32 = 20;
const UNREAD_FOR: u32 = 86_400;
const UNREAD_STEP: i64 = 3_600;

/// Whether answers may go to calendar servers: the one look at the switch for all of this.
fn answers_on(s: &Session) -> bool {
    s.dav_writes_on()
}

/// The event is kept in a calendar of an account's calendar server, whatever may be done there.
pub(crate) fn on_calendar_server(mailbox: &Mailbox, e: &Event) -> bool {
    !e.origin.id.is_empty()
        && mailbox.calendar(e.calendar).is_some_and(|c| {
            c.origin.account == e.origin.account
                && mailbox
                    .account(c.origin.account)
                    .and_then(|a| a.dav.as_ref())
                    .is_some_and(|d| d.collections.iter().any(|k| !k.contacts && k.href == c.origin.id))
        })
}

/// Somebody else's meeting on a calendar server, which is answered here and nowhere else.
pub fn is_theirs(s: &Session, e: &Event) -> bool {
    answers_on(s) && e.origin.guest && on_calendar_server(&s.mailbox, e)
}

/// The answer that waits for the resource of `e`, or is on its way.
fn waiting<'a>(mailbox: &'a Mailbox, e: &Event) -> Option<&'a EventChange> {
    mailbox.event_changes.iter().find(|c| is_answer(c, e.origin.account) && resource_of(&c.remote) == resource_of(&e.origin.id))
}

fn is_answer(c: &EventChange, account: Id) -> bool {
    c.account == account && c.kind == EventChangeKind::Respond
}

fn on_its_way() -> CmdError {
    fail("An answer to this meeting is still on its way to the calendar server. Let Send/Receive finish, then answer again.")
}

/// Whether an answer to the meeting goes through its calendar server, which tells the organizer:
/// never to be mailed from here as well.
pub fn takes(s: &Session, e: &Event) -> bool {
    is_theirs(s, e) && (waiting(&s.mailbox, e).is_some() || ready(s, e).is_ok())
}

/// Whether days of the series `e` were changed on their own: they keep the answer they have when the
/// series is answered.
pub fn changed_days(mailbox: &Mailbox, e: &Event) -> bool {
    let href = resource_of(&e.origin.id);
    let day = |o: &Event| o.id != e.id && o.origin.account == e.origin.account && resource_of(&o.origin.id) == href;
    !href.is_empty() && mailbox.events.values().any(|o| day(o))
}

/// The titles of the meetings whose answers go with the calendar server of `account` that has
/// `collections`: not sent yet, or sent and not seen there.
pub(super) fn unsettled(mailbox: &Mailbox, account: Id, collections: &[String]) -> Vec<String> {
    let ours = |c: &&EventChange| is_answer(c, account) && collections.iter().any(|k| within(k, resource_of(&c.remote)));
    mailbox.event_changes.iter().filter(ours).map(|c| c.base.as_deref().map(|b| b.title.clone()).unwrap_or_default()).collect()
}

/// The server's document of a meeting, and the owner's place in it.
struct Place {
    doc: String,
    me: String,
    /// The changed day of a series it is (`RECURRENCE-ID`), or none.
    day: Option<String>,
    /// What the owner has answered there.
    said: Response,
}

/// Where the owner's answer to `e` is in `doc`, its server's document.
fn place(doc: String, me: &str, e: &Event) -> Result<Place, AnswerError> {
    let written = || e.uid.rsplit_once('#').map(|(_, day)| day.to_string()).ok_or(AnswerError::NoSuchDay);
    let at = |day: Option<String>| mailcraft_ical::answered(&doc, me, day.as_deref()).map(|said| (day, said));
    let found = if resource_of(&e.origin.id) == e.origin.id {
        // (A document may hold nothing but a changed day: the owner is invited to that day alone.)
        match at(None) {
            Err(AnswerError::NoSuchDay) => at(Some(written()?)),
            found => found,
        }
    } else {
        at(Some(written()?))
    };
    let (day, said) = found?;
    Ok(Place { doc, me: me.to_string(), day, said })
}

/// The owner's place in the document of `e` that is kept here, or why the meeting can't be
/// answered through its server, in words.
fn ready(s: &Session, e: &Event) -> Result<Place, CmdError> {
    let mailbox = &s.mailbox;
    let account = mailbox.account(e.origin.account).ok_or_else(|| fail("the account is gone"))?;
    let home = mailbox.calendar(e.calendar).map(|c| c.origin.id.as_str()).unwrap_or_default();
    let schedules = account.dav.as_ref().is_some_and(|d| d.collections.iter().any(|c| c.href == home && c.schedules));
    if !remote::dav_addable(mailbox, e.calendar) {
        remote::writable(mailbox, e.calendar)?;
    }
    if !schedules {
        return Err(words(AnswerError::NotSentByServer));
    }
    let unread = || fail("This meeting hasn't been read whole from the calendar server yet. Let Send/Receive finish, then answer it.");
    // (An ETag that is weak, or none, can't tell the server which version the answer is to.)
    if !e.origin.change_key.starts_with('"') {
        return Err(unread());
    }
    let doc = s.path.as_deref().and_then(|file| raw::read(file, e.origin.account, resource_of(&e.origin.id))).ok_or_else(unread)?;
    place(doc, account.email.trim(), e).map_err(words)
}

/// Why an answer can't be written into a document, in words.
fn words(why: AnswerError) -> CmdError {
    match why {
        AnswerError::Unreadable | AnswerError::Several | AnswerError::Delegated => fail(
            "The calendar server's document of this meeting doesn't say plainly which answer is yours, so it can't be answered from here: answer it on the server.",
        ),
        AnswerError::NotInvited => fail("Your address isn't among the people invited to this meeting, so it can't be answered from here."),
        AnswerError::NoOrganizer => fail("You organize this meeting, so there is nobody to send an answer to."),
        AnswerError::NotSentByServer => fail(
            "The calendar server doesn't send your answer to the organizer of this meeting, so it can't be answered from the calendar: answer it on the server.",
        ),
        AnswerError::NoSuchDay => one_day(),
    }
}

fn one_day() -> CmdError {
    fail(
        "One day of a series on a calendar server can be answered from here only when that day was changed on its own. Answer the whole series, or that day on the server.",
    )
}

/// `calendar.respond` for a meeting on a calendar server; `None` for any other event.
pub(super) fn meeting(s: &Session, id: Id) -> Option<Event> {
    s.mailbox.event(id).filter(|e| is_theirs(s, e)).cloned()
}

/// Notes the owner's answer to the meeting `e`, for the next run to put on its server.
pub(super) fn respond(s: &mut Session, v: &Value, e: &Event) -> CmdResult {
    let response = Response::parse(p::req_str(v, "response")?)
        .filter(|r| *r != Response::None)
        .ok_or_else(|| bad("`response` is accept, tentative or decline"))?;
    if super::calendar::part(s, e, v)? != Part::Series {
        return Err(one_day());
    }
    if v.get("propose").is_some_and(|asked| !asked.is_null()) {
        return Err(fail("Another time can't be proposed through a calendar server: write to the organizer instead."));
    }
    let place = ready(s, e)?;
    if !super::calendar::comment(v).is_empty() {
        return Err(fail(
            "A calendar server sends your answer without a note. Nothing was sent: answer without one, and write to the organizer instead.",
        ));
    }
    if p::bool(v, "send") != Some(true) {
        return Err(fail(
            "The calendar server tells the organizer your answer by itself. Nothing was changed or sent. Say that this is meant with \"send\": true.",
        ));
    }
    // One that hasn't left yet may still be changed; one that has is waited for.
    let before = match waiting(&s.mailbox, e) {
        Some(c) if c.out.is_none() && c.event == e.id && c.remote == e.origin.id => c.base.as_deref().cloned(),
        Some(_) => {
            return Err(on_its_way());
        }
        None => {
            remote::room_for_change(&s.mailbox)?;
            None
        }
    };
    let before = before.unwrap_or_else(|| e.clone());
    s.mailbox.event_changes.retain(|c| !(is_answer(c, e.origin.account) && c.remote == e.origin.id));
    let event = s.mailbox.event_mut(e.id)?;
    *event = Event { id: e.id, ..before.clone() };
    // (What the server has already is no answer to send: the organizer would hear nothing.)
    if place.said == response {
        return Ok(json!({"id": e.id, "response": response, "sent": false}));
    }
    mailcraft_ical::answer(&place.doc, &place.me, place.day.as_deref(), response).map_err(words)?;
    for who in event.attendees.iter_mut().filter(|who| who.address.email.trim().eq_ignore_ascii_case(&place.me)) {
        who.response = response;
    }
    s.mailbox.event_changes.push(EventChange {
        account: e.origin.account,
        kind: EventChangeKind::Respond,
        event: e.id,
        remote: e.origin.id.clone(),
        base: Some(Box::new(before)),
        send: true,
        response,
        ..Default::default()
    });
    Ok(json!({"id": e.id, "response": response, "sent": true}))
}

/// The owner answers by mail the meeting that `events` are the calendar server's copies of: an
/// answer to it that waits here to go to the server isn't sent as well. Refused while one is on
/// its way, since the organizer may have it already.
pub(super) fn give_way(s: &mut Session, events: &[Id]) -> Result<(), CmdError> {
    let of_it = |c: &EventChange| c.kind == EventChangeKind::Respond && events.contains(&c.event);
    let waits: Vec<EventChange> = s.mailbox.event_changes.iter().filter(|c| of_it(c)).cloned().collect();
    if waits.iter().any(|c| c.out.is_some()) {
        return Err(on_its_way());
    }
    for c in waits {
        if let (Ok(event), Some(base)) = (s.mailbox.event_mut(c.event), c.base.as_deref())
            && event.origin == base.origin
        {
            *event = Event { id: c.event, ..base.clone() };
        }
        s.mailbox.event_changes.retain(|o| !(is_answer(o, c.account) && o.remote == c.remote));
    }
    Ok(())
}

/// The document an answer is put as; `None` when it can't be any more.
fn written(s: &Session, c: &EventChange) -> Option<(String, String)> {
    let (e, base) = (s.mailbox.event(c.event).filter(|e| e.origin.id == c.remote)?, c.base.as_deref()?);
    // (As the owner answered it: what the server sent since is another version.)
    if e.origin.change_key != base.origin.change_key {
        return None;
    }
    let place = ready(s, e).ok()?;
    let body = mailcraft_ical::answer(&place.doc, &place.me, place.day.as_deref(), c.response).ok()?;
    Some((base.origin.change_key.clone(), body))
}

/// The answers the next run puts ([`DavAsk::answers`]). The meeting of one that is out already is
/// asked for anew instead, whatever is known of it here: its answer is in the server's document.
pub(super) fn asked(s: &Session, account: Id, collections: &mut [DavAskCollection]) -> Vec<DavUpdate> {
    let now = s.now();
    let mut out = Vec::new();
    for c in s.mailbox.event_changes.iter().filter(|c| is_answer(c, account)) {
        let href = resource_of(&c.remote);
        let Some(collection) = collections.iter_mut().find(|k| within(&k.href, href)) else { continue };
        if c.out.is_some() {
            collection.known.retain(|k| k.href != href);
            collection.sync_token.clear();
            collection.ctag.clear();
        } else if answers_on(s)
            && c.retry_at <= now
            && out.len() < MAX_EVENT_OPS
            && let Some((etag, body)) = written(s, c)
        {
            out.push(DavUpdate { collection: collection.href.clone(), href: href.to_string(), etag, body });
        }
    }
    out
}

/// The host has the answers of `ask` now: each is out, and can't be taken back here.
// lean: noted in the mailbox, which is saved a moment later; after a crash in between the answer
// is put once more over the same ETag, which a server that took it refuses.
pub(super) fn handed_out(s: &mut Session, ask: &DavAsk) {
    if ask.answers.is_empty() {
        return;
    }
    for c in s.mailbox.event_changes.iter_mut().filter(|c| is_answer(c, ask.account) && c.out.is_none()) {
        if ask.answers.iter().any(|a| a.href == resource_of(&c.remote)) {
            c.out = Some(DavPutOver::NotNow);
        }
    }
    s.forget_history();
    s.dirty = true;
    s.mailbox_changed();
}

/// What a download says of a meeting.
enum Look<'a> {
    /// Nothing, though its collection was read to the end (`true`) or not.
    Nothing(bool),
    Gone,
    Here {
        etag: &'a str,
        raw: &'a str,
    },
}

fn look<'a>(download: &'a DavDownload, collection: &str, href: &str) -> Look<'a> {
    if download.listing.as_ref().is_some_and(|l| l.complete && !l.capped && l.calendars.iter().all(|c| c.href != collection)) {
        return Look::Gone;
    }
    let Some(read) = download.collections.iter().find(|r| r.href == collection && r.state != DavReadState::Skipped) else {
        return Look::Nothing(false);
    };
    if read.state == DavReadState::Unchanged {
        return Look::Nothing(true);
    }
    // (What it says of the meeting last: the pages of one read may say that it went, and then that
    // it is there.)
    match read.changes.iter().rev().find(|c| c.href == href) {
        Some(c) if c.gone => Look::Gone,
        Some(c) => Look::Here { etag: &c.etag, raw: c.raw.as_deref().filter(|raw| raw.len() <= MAX_READ).unwrap_or_default() },
        None if read.members.as_ref().is_some_and(|m| m.iter().all(|m| m != href)) => Look::Gone,
        None => Look::Nothing(read.complete),
    }
}

/// Whether something answered at the server's address in a run that ended so. One that was away,
/// busy or didn't let the owner in says nothing of an answer, however often. (A network's own
/// sign-in page doesn't have the server's certificate: it is `Certificate`, not another answer.)
fn reached(problem: DavProblem) -> bool {
    !matches!(
        problem,
        DavProblem::Unreachable
            | DavProblem::Certificate
            | DavProblem::Busy
            | DavProblem::NeedsPassword
            | DavProblem::WrongPassword
            | DavProblem::UnsupportedSignIn
    )
}

/// What became of an answer.
enum Fate {
    Waits,
    /// It is to be put again.
    Again,
    /// The server shows it.
    Through,
    /// It isn't on the server, or that can't be told.
    Lost,
}

/// Settles the answers of `account` by what a download brought, before the meetings in it are
/// taken in. Whether anything changed.
pub(super) fn settle(s: &mut Session, account: Id, download: &DavDownload, took: &mut Took) -> bool {
    let Some(owner) = s.mailbox.account(account) else { return false };
    let me = owner.email.trim().to_string();
    let homes: Vec<String> = owner.dav.iter().flat_map(|d| d.collections.iter()).filter(|c| !c.contacts).map(|c| c.href.clone()).collect();
    let answers: Vec<EventChange> = s.mailbox.event_changes.iter().filter(|c| is_answer(c, account)).cloned().collect();
    let (now, mut changed) = (s.now(), false);
    for mut c in answers {
        let href = resource_of(&c.remote).to_string();
        let Some(home) = homes.iter().find(|home| within(home, &href)) else { continue };
        let was = c.clone();
        let outcome = c.out.and_then(|_| download.answered.iter().find(|a| a.href == href)).map(|a| a.outcome);
        if let Some(said) = outcome.filter(|said| *said != DavPutOver::NotNow) {
            c.out = Some(said);
        }
        let base = c.base.as_deref();
        let seen = look(download, home, &href);
        if !matches!(seen, Look::Nothing(false)) {
            (c.unread, c.unread_at, c.unread_for) = (0, None, 0);
        }
        let mut never_read = false;
        // (While the answer is out, `retry_at` is when it may next count as not seen. One further
        // off was noted by a clock that was ahead.)
        let not_seen = |failures: &mut u32, next: &mut i64| {
            if *next <= now || *next > now.saturating_add(TRY_EVERY) {
                (*failures, *next) = (failures.saturating_add(1), now.saturating_add(TRY_EVERY));
            }
        };
        let fate = match (c.out, seen) {
            // (A server may take a meeting off its calendar once it has the answer.)
            (Some(DavPutOver::Done), Look::Gone) => Fate::Through,
            (_, Look::Gone) => Fate::Lost,
            (out, Look::Here { etag, raw }) => {
                let said = base.and_then(|base| place(raw.to_string(), &me, base).ok()).map(|place| place.said);
                let same = !etag.is_empty() && base.is_some_and(|base| base.origin.change_key == etag);
                match out {
                    _ if said == Some(c.response) => Fate::Through,
                    None if same => Fate::Waits,
                    Some(DavPutOver::NotNow) if same => Fate::Again,
                    // (Taken, and not seen yet: looked for again.)
                    Some(DavPutOver::Done) if same => {
                        not_seen(&mut c.failures, &mut c.retry_at);
                        Fate::Waits
                    }
                    _ => Fate::Lost,
                }
            }
            (None, Look::Nothing(_)) if written(s, &c).is_none() => Fate::Lost,
            (None, Look::Nothing(_)) => Fate::Waits,
            // (Nothing changed there: what was refused isn't in it. Unread, it is looked at first.)
            (Some(DavPutOver::Refused), Look::Nothing(true)) => Fate::Lost,
            (Some(_), Look::Nothing(whole)) => {
                if outcome.is_none() && whole {
                    not_seen(&mut c.failures, &mut c.retry_at);
                } else if outcome.is_none() && reached(download.problem) {
                    c.unread = c.unread.saturating_add(1);
                    let since = now.saturating_sub(c.unread_at.unwrap_or(now)).clamp(0, UNREAD_STEP);
                    c.unread_for = c.unread_for.saturating_add(u32::try_from(since).unwrap_or(0));
                    c.unread_at = Some(now);
                    never_read = c.unread >= MAX_UNREAD && c.unread_for >= UNREAD_FOR;
                }
                Fate::Waits
            }
        };
        let fate = match fate {
            Fate::Again => {
                c.failures = c.failures.saturating_add(1);
                c.retry_at = now.saturating_add(remote::wait_after(c.failures, None));
                c.out = None;
                Fate::Waits
            }
            fate => fate,
        };
        let fate = if (c.failures >= MAX_TRIES || never_read) && matches!(fate, Fate::Waits) { Fate::Lost } else { fate };
        match fate {
            Fate::Waits | Fate::Again => {
                if c != was
                    && let Some(slot) = s.mailbox.event_changes.iter_mut().find(|k| **k == was)
                {
                    *slot = c;
                    changed = true;
                }
                continue;
            }
            Fate::Through => took.sent = took.sent.saturating_add(1),
            Fate::Lost => {
                if let Some(base) = base
                    && let Ok(e) = s.mailbox.event_mut(c.event)
                    && e.origin.id == c.remote
                {
                    *e = Event { id: e.id, calendar: e.calendar, ..base.clone() };
                }
                took.unanswered.push(base.map(|b| b.title.clone()).unwrap_or_default());
            }
        }
        // (Read again whole unless this download brings it: a token shows only what changed since.
        // The document is fetched when none of its events has an ETag: the series and its days.)
        let of_it: Vec<Id> =
            s.mailbox.events.values().filter(|e| e.origin.account == account && resource_of(&e.origin.id) == href).map(|e| e.id).collect();
        for id in of_it {
            if let Ok(e) = s.mailbox.event_mut(id) {
                e.origin.change_key.clear();
            }
        }
        took.reread.push(href);
        took.told = true;
        s.mailbox.event_changes.retain(|k| *k != was);
        changed = true;
    }
    changed
}
