// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The stand-in as a server that schedules (RFC 6638): it says so, takes nothing from an attendee
//! but the attendee's own answer, and counts the answers it would send to organizers.

use super::{DAV_HEADER, StandIn, State, error_body};
use crate::http::HttpResponse;

/// An answer the server would have sent to a meeting's organizer (an iTIP `REPLY`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    /// The resource it is about.
    pub name: String,
    /// `ACCEPTED`, `TENTATIVE` or `DECLINED`.
    pub partstat: String,
    /// The day of a series it is for (`RECURRENCE-ID`), or none.
    pub day: Option<String>,
}

impl StandIn {
    /// Says `calendar-auto-schedule` in its `DAV` header from now on, and acts on it; or not.
    pub fn set_scheduling(&self, on: bool) {
        self.lock().scheduling = on;
    }
    /// The answers it would have sent, in order.
    pub fn replies(&self) -> Vec<Reply> {
        self.lock().replies.clone()
    }
}

/// The `DAV` header of an `OPTIONS` answer.
pub(super) fn classes(s: &State) -> String {
    if s.scheduling { format!("{DAV_HEADER}, calendar-schedule, calendar-auto-schedule") } else { DAV_HEADER.into() }
}

/// The document's lines without folds, each with how many events began before it.
fn lines(doc: &str) -> Vec<(usize, String)> {
    let mut event = 0;
    let flat = doc.replace("\r\n ", "").replace("\r\n\t", "");
    flat.split("\r\n")
        .map(|line| {
            event += usize::from(line == "BEGIN:VEVENT");
            (event, line.to_string())
        })
        .collect()
}

/// A line's answer, and the line without it.
fn partstat(line: &str) -> (String, String) {
    let Some((head, tail)) = line.split_once(";PARTSTAT=") else { return (String::new(), line.into()) };
    let end = tail.find([';', ':']).unwrap_or(tail.len());
    let (stat, rest) = (tail.get(..end).unwrap_or(""), tail.get(end..).unwrap_or(""));
    (stat.into(), format!("{head}{rest}"))
}

/// What a `PUT` over a meeting somebody else organizes comes to: `None` goes on, with the answers
/// it makes the server send noted; a change of anything but the owner's own answer is refused
/// (`allowed-attendee-scheduling-object-change`, RFC 6638 section 3.2.4.4).
pub(super) fn put(s: &mut State, index: usize, name: &str, data: &str) -> Option<HttpResponse> {
    if !s.scheduling {
        return None;
    }
    let old = s.colls.get(index)?.members.get(name)?.body.clone();
    let owner = format!("mailto:{}", s.user).to_ascii_lowercase();
    let (by_semicolon, by_colon) = (format!(";email={};", s.user).to_ascii_lowercase(), format!(";email={}:", s.user).to_ascii_lowercase());
    let owners = |line: &str| {
        let line = line.to_ascii_lowercase();
        line.ends_with(&owner) || line.contains(&by_semicolon) || line.contains(&by_colon)
    };
    let (before, after) = (lines(&old), lines(data));
    if !before.iter().any(|(_, l)| l.starts_with("ORGANIZER") && !owners(l)) {
        return None;
    }
    let mut replies = Vec::new();
    for ((event, was), (_, is)) in before.iter().zip(&after) {
        if was == is {
            continue;
        }
        let ((_, was), (stat, rest)) = (partstat(was), partstat(is));
        if !was.starts_with("ATTENDEE") || !owners(&was) || was != rest {
            return Some(error_body(403, "c:allowed-attendee-scheduling-object-change"));
        }
        let day = after.iter().filter(|(e, _)| e == event).find_map(|(_, l)| l.strip_prefix("RECURRENCE-ID"));
        let day = day.and_then(|l| l.split_once(':')).map(|(_, v)| v.to_string());
        replies.push(Reply { name: name.into(), partstat: stat, day });
    }
    if before.len() != after.len() {
        return Some(error_body(403, "c:allowed-attendee-scheduling-object-change"));
    }
    let by_server = |l: &String| !l.contains("SCHEDULE-AGENT") || l.contains("SCHEDULE-AGENT=SERVER");
    if before.iter().filter(|(_, l)| l.starts_with("ORGANIZER")).all(|(_, l)| by_server(l)) {
        s.replies.extend(replies);
    }
    None
}
