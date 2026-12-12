// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The host's half of answering a meeting on a calendar server (#209): whether the server tells
//! the organizer by itself (RFC 6638), and the owner's answer put into its document.

use mailcraft_dav::status::{self, Verdict};
use mailcraft_model::{DavAsk, DavDownload};

use super::Run;

/// What a server that sends answers by itself says in its `DAV` header (RFC 6638 section 2).
const AUTO_SCHEDULE: &str = "calendar-auto-schedule";

impl Run<'_> {
    /// The owner's answers, each put once over its resource while that has the ETag it was read
    /// with, as a change is ([`Run::updates`]): never through a redirect, and never sent a second
    /// time here when the connection fails. The read that follows shows what the server made of it.
    pub(super) fn answers(&mut self, ask: &DavAsk, out: &mut DavDownload) {
        if ask.answers.is_empty() {
            return;
        }
        let only = DavAsk { updates: ask.answers.clone(), ..Default::default() };
        let mut got = DavDownload::default();
        self.updates(&only, &mut got);
        out.answered = got.updated;
    }

    /// Asks each listed calendar the owner may write to whether its server sends the answers to
    /// meetings (`OPTIONS`): said of the calendar itself, not of its home, since one in it may not
    /// be for meetings. Last of a run, so that a server that stumbles over it has been read; what
    /// isn't answered is left as it was known ([`mailcraft_model::DavCalendar::schedules`]).
    pub(super) fn ask_scheduling(&mut self, out: &mut DavDownload) {
        let wait = self.wait;
        for calendar in out.listing.iter_mut().flat_map(|listing| listing.calendars.iter_mut()).filter(|c| !c.read_only) {
            let Some(site) = self.site_of(&calendar.href) else { continue };
            let Ok(response) = self.call(site, &calendar.href, &|ep, url| ep.options(url)) else { continue };
            if !self.redirected && status::classify(&response, self.now) == Verdict::Done {
                calendar.schedules = Some(status::dav_classes(&response).iter().any(|class| class == AUTO_SCHEDULE));
            }
        }
        // (What it was asked to wait here holds up nothing else.)
        self.wait = wait;
    }
}

#[cfg(test)]
#[path = "dav_answers_tests.rs"]
mod tests;
