// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Telling the owner of answers to meetings on a calendar server that were given up (#209): in the
//! status bar, and with the problems of Send/Receive until they were seen there.
//!
//! They are kept beside those problems, not among them: a Send/Receive of the mail that goes well
//! clears its account's problems, and it knows nothing of the calendar.

use mailcraft_model::Id;
use serde_json::Value;

use crate::MailApp;

/// The most lines kept; the oldest go first.
const MAX_LINES: usize = 60;

impl MailApp {
    /// Tells the owner of the answers a command gave up (`unanswered`, by title): not shown by the
    /// server, or gone with the server's settings (`settings`).
    pub(crate) fn answers_given_up(&mut self, account: Id, told: &Value, settings: bool) {
        let text = if settings {
            tl!(
                "The calendar server may not have your answer to \"{title}\": its settings were changed before that was known. Look at the meeting there and answer it if you need to."
            )
        } else {
            tl!(
                "The calendar server doesn't show your answer to \"{title}\": the meeting was changed there, or the answer wasn't taken. Look at the meeting and answer it again if you need to."
            )
        };
        // (One line for each, so that every meeting is named. The status bar has the first.)
        let titles = told.get("unanswered").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
        let lines: Vec<String> = titles.map(|title| crate::i18n::fmt(text, &[("title", &crate::people_view::one_line(title, 160))])).collect();
        let Some(first) = lines.first() else { return };
        self.status(first.clone());
        self.dav.unanswered.extend(lines.into_iter().map(|line| (account, line, false)));
        let extra = self.dav.unanswered.len().saturating_sub(MAX_LINES);
        self.dav.unanswered.drain(..extra);
    }

    /// The lines kept for `account`.
    pub(crate) fn unanswered_lines(&self, account: Id) -> impl Iterator<Item = &str> {
        self.dav.unanswered.iter().filter(move |(a, ..)| *a == account).map(|(_, line, _)| line.as_str())
    }

    /// A Send/Receive of `account` went well: what the owner has seen, and closed, goes.
    pub(crate) fn forget_seen_answers(&mut self, account: Id) {
        if self.sync_panel.is_none() {
            self.dav.unanswered.retain(|(a, _, seen)| *a != account || !*seen);
        }
    }
}
