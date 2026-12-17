// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Sending the owner's contact changes to a contacts server (#209 D9): `PUT`, `DELETE` and the
//! look at a card whose last answer was lost, through the same origins, challenges and caps as a
//! read ([`super::Run::call`]).
//!
//! A change is written only over the version it was made on (`If-Match`), a new card only where
//! nothing is (`If-None-Match: *`), and neither is ever sent twice by itself: an answer that
//! didn't come is said ([`DavWriteResult::Unsure`]), and the engine has the card looked at before
//! anything else is sent of it. After a write that was taken, and after one that was refused
//! because the card is another by now, the card is read back, as what the server has is what the
//! next change is made on.

use mailcraft_dav::http::HttpResponse;
use mailcraft_dav::request::Kind;
use mailcraft_dav::status::{self, Verdict};
use mailcraft_model::dav_down::{MAX_READ, MAX_WRITES};
use mailcraft_model::{DavChange, DavProblem, DavWrite, DavWriteKind, DavWriteResult, DavWritten};

use super::{Fail, Run};

impl Run<'_> {
    /// Sends `writes` in order, until one ends the run. Each has an answer, those it didn't come
    /// to included.
    pub(super) fn send(&mut self, writes: &[DavWrite], out: &mut Vec<DavWritten>) -> Result<(), Fail> {
        for write in writes.iter().take(MAX_WRITES) {
            let mut written = DavWritten { contact: write.contact, kind: write.kind, href: write.href.clone(), ..Default::default() };
            let ended = self.write(write, &mut written);
            out.push(written);
            if ended.is_err() {
                not_sent(writes, out);
                return ended;
            }
        }
        Ok(())
    }

    fn write(&mut self, write: &DavWrite, out: &mut DavWritten) -> Result<(), Fail> {
        out.result = DavWriteResult::NotSent;
        let (Some(site), true) = (self.site_of(&write.href), write.raw.len() <= MAX_READ) else {
            // (Not on an origin of the homes: nothing goes there.)
            out.result = DavWriteResult::Refused;
            return Ok(());
        };
        if !self.inside(site, &write.collection, &write.href) {
            out.result = DavWriteResult::Refused;
            return Ok(());
        }
        let put = match write.kind {
            DavWriteKind::Look => return self.read_back(site, write, out, DavWriteResult::Looked),
            // (At the address asked, or the one on the same origin the server sent it on to.)
            DavWriteKind::Create => self.call(site, &write.href, &|ep, url| {
                let (folder, file) = url.rsplit_once('/').unwrap_or_default();
                let name = file.strip_suffix(".vcf").unwrap_or_default();
                ep.put_create(Kind::AddressBook, &format!("{folder}/"), name, &write.raw).map(|(_, request)| request)
            }),
            DavWriteKind::Change => {
                self.call(site, &write.href, &|ep, url| ep.put_change(Kind::AddressBook, &write.collection, url, &write.etag, &write.raw))
            }
            DavWriteKind::Delete => self.call(site, &write.href, &|ep, url| ep.delete(&write.collection, url, &write.etag)),
        };
        let response = match put {
            Ok(response) => response,
            Err(fail) => {
                if self.unsure {
                    out.result = DavWriteResult::Unsure;
                    self.errors = true;
                } else if matches!(fail, Fail::Skip) {
                    // (A request that can't be made: it never will be.)
                    out.result = DavWriteResult::Refused;
                }
                return if let Fail::Stop(problem) = fail { Err(Fail::Stop(problem)) } else { Ok(()) };
            }
        };
        out.status = response.status();
        match response.status() {
            // (Taken to be done later, or not (RFC 9110 §15.3.3): its card is looked at.)
            202 => {
                (out.result, out.status) = (DavWriteResult::Unsure, 0);
                Ok(())
            }
            200..=299 if write.kind == DavWriteKind::Delete => {
                out.result = DavWriteResult::Written;
                out.card = Some(gone(&write.href));
                Ok(())
            }
            200..=299 => self.read_back(site, write, out, DavWriteResult::Written),
            // (What isn't there is where the server sent it on to: that says nothing of the card.)
            404 | 410 if write.kind != DavWriteKind::Create && self.redirected => {
                self.errors = true;
                Ok(())
            }
            404 | 410 if write.kind != DavWriteKind::Create => {
                out.result = if write.kind == DavWriteKind::Delete { DavWriteResult::Written } else { DavWriteResult::Conflict };
                out.card = Some(gone(&write.href));
                Ok(())
            }
            412 => self.read_back(site, write, out, DavWriteResult::Conflict),
            // (Locked, or not now: it did nothing, and may later.)
            423 | 425 => {
                self.errors = true;
                Ok(())
            }
            // (The server's own trouble, or it gave up waiting: it may have done what was asked.)
            408 | 500..=599 if !matches!(response.status(), 501 | 507) => {
                out.result = DavWriteResult::Unsure;
                self.errors = true;
                Ok(())
            }
            _ => {
                out.result = DavWriteResult::Refused;
                Ok(())
            }
        }
    }

    /// The card as the server has it now, with `result`: what the write came to. When it can't be
    /// had, the write stands and the card is to be looked at again; a change that was refused for
    /// the version it was made on is known not to be done all the same.
    fn read_back(&mut self, site: usize, write: &DavWrite, out: &mut DavWritten, result: DavWriteResult) -> Result<(), Fail> {
        let unread = match (result, write.kind) {
            (DavWriteResult::Looked, _) => DavWriteResult::NotSent,
            (DavWriteResult::Conflict, DavWriteKind::Change) => DavWriteResult::Conflict,
            _ => DavWriteResult::Unsure,
        };
        out.result = unread;
        let response = match self.call(site, &write.href, &|ep, url| ep.get(url)) {
            Ok(response) => response,
            Err(Fail::Stop(problem)) => return Err(Fail::Stop(problem)),
            Err(_) => return Ok(()),
        };
        match status::classify(&response, self.now) {
            Verdict::Done if response.body().len() <= MAX_READ => {
                let etag = etag_of(&response);
                let raw = String::from_utf8_lossy(response.body()).into_owned();
                // (The run's bytes are the same as a read's: what is left is for the next one.)
                self.raw = self.raw.saturating_add(raw.len());
                (out.result, out.card) = (result, Some(DavChange { href: write.href.clone(), etag, raw: Some(raw), gone: false }));
                if self.raw > self.limits.raw_bytes {
                    return Err(Fail::Stop(DavProblem::Limits));
                }
            }
            Verdict::Gone if !self.redirected => (out.result, out.card) = (result, Some(gone(&write.href))),
            _ => self.errors = true,
        }
        Ok(())
    }
}

fn gone(href: &str) -> DavChange {
    DavChange { href: href.to_string(), gone: true, ..Default::default() }
}

fn etag_of(response: &HttpResponse) -> String {
    response.header("etag").unwrap_or_default().to_string()
}

/// The writes the run didn't come to: none of them went out.
pub(super) fn not_sent(writes: &[DavWrite], out: &mut Vec<DavWritten>) {
    let left = writes.iter().skip(out.len()).take(MAX_WRITES);
    let answers: Vec<DavWritten> = left
        .map(|w| DavWritten { contact: w.contact, kind: w.kind, href: w.href.clone(), result: DavWriteResult::NotSent, ..Default::default() })
        .collect();
    out.extend(answers);
}
