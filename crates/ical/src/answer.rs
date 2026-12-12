// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The owner's answer to a meeting, written into the document a calendar server keeps of it
//! (#209). A server that schedules sends the organizer the answer when the owner's `PARTSTAT`
//! changes (RFC 6638 section 3.2.2.3), so that one value is all that changes here: every other
//! byte of the document stays as it came (RFC 5545 section 3.1 folding included).
//!
//! The document is a server's, so hostile: what isn't plain is refused ([`AnswerError`]), never
//! guessed at.

use std::ops::Range;

use mailcraft_model::Response;

/// Most lines, and the longest unfolded line, a document may have to be answered in (a document is
/// at most a megabyte).
const MAX_LINES: usize = 100_000;
const MAX_LINE: usize = 64 * 1024;
/// How deep components may be nested.
const MAX_DEPTH: usize = 16;
/// The longest physical line RFC 5545 section 3.1 asks for, in octets without its break.
const LINE: usize = 75;

/// Why an answer can't be written into a document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnswerError {
    /// Not one whole calendar that this can change without losing anything.
    Unreadable,
    /// The address is not among the people invited.
    NotInvited,
    /// More than one of the people invited may be the owner.
    Several,
    /// The owner organizes the meeting, or it names no organizer to answer.
    NoOrganizer,
    /// The document says its server doesn't send the answer (`SCHEDULE-AGENT` other than `SERVER`).
    NotSentByServer,
    /// The owner passed the invitation on to somebody else.
    Delegated,
    /// The document has no such changed day of the series.
    NoSuchDay,
}

/// One content line: where it is in the document, and its text without the folds.
struct Line {
    span: Range<usize>,
    text: String,
}

/// A parameter of a line: its name in upper case, its value without quotes, and where the value
/// is (with its quotes) in the line's text.
struct Param {
    name: String,
    value: String,
    at: Range<usize>,
}

/// A line taken apart.
struct Property {
    name: String,
    params: Vec<Param>,
    value: String,
}

/// Where the owner's answer is in a document, and what it says.
struct Found {
    /// The line of the owner's `ATTENDEE`.
    line: Line,
    /// Where its `PARTSTAT` value is in the line's text; `None` when it has none.
    partstat: Option<Range<usize>>,
    /// The length of the property's name, after which a new parameter goes.
    name: usize,
    response: Response,
}

fn lines(doc: &str) -> Result<Vec<Line>, AnswerError> {
    let mut out: Vec<Line> = Vec::new();
    let mut at = 0usize;
    for (n, raw) in doc.split_inclusive('\n').enumerate() {
        if n >= MAX_LINES {
            return Err(AnswerError::Unreadable);
        }
        let end = at.saturating_add(raw.len());
        let text = unbroken(raw);
        if let Some(more) = text.strip_prefix([' ', '\t']) {
            let last = out.last_mut().ok_or(AnswerError::Unreadable)?;
            last.text.push_str(more);
            last.span.end = end;
            if last.text.len() > MAX_LINE {
                return Err(AnswerError::Unreadable);
            }
        } else {
            if text.len() > MAX_LINE {
                return Err(AnswerError::Unreadable);
            }
            out.push(Line { span: at..end, text: text.to_string() });
        }
        at = end;
    }
    Ok(out)
}

/// A physical line without its break.
fn unbroken(raw: &str) -> &str {
    let raw = raw.strip_suffix('\n').unwrap_or(raw);
    raw.strip_suffix('\r').unwrap_or(raw)
}

/// A line taken apart at the `;`, `=` and `:` that are outside quotes.
fn property(text: &str) -> Option<Property> {
    let mut quoted = false;
    let mut cuts: Vec<usize> = Vec::new();
    let mut colon = None;
    for (at, c) in text.char_indices() {
        match c {
            '"' => quoted = !quoted,
            ';' if !quoted => cuts.push(at),
            ':' if !quoted => {
                colon = Some(at);
                break;
            }
            _ => {}
        }
    }
    let colon = colon?;
    let name = text.get(..cuts.first().copied().unwrap_or(colon))?.to_ascii_uppercase();
    let mut params = Vec::new();
    for (n, from) in cuts.iter().enumerate() {
        let (from, to) = (from.checked_add(1)?, cuts.get(n + 1).copied().unwrap_or(colon));
        let eq = from.checked_add(text.get(from..to)?.find('=')?)?;
        let at = eq.checked_add(1)?..to;
        let value = text.get(at.clone())?;
        params.push(Param { name: text.get(from..eq)?.to_ascii_uppercase(), value: value.trim_matches('"').to_string(), at });
    }
    Some(Property { name, params, value: text.get(colon + 1..)?.to_string() })
}

impl Property {
    /// The value of a parameter given once; an error for one given twice, which means nothing.
    fn param(&self, name: &str) -> Result<Option<&Param>, AnswerError> {
        let mut named = self.params.iter().filter(|p| p.name == name);
        match (named.next(), named.next()) {
            (found, None) => Ok(found),
            _ => Err(AnswerError::Unreadable),
        }
    }

    /// Whether the person of the line has the address `me`: by its `mailto:`, and by its `EMAIL`
    /// when it is known by another kind of address (RFC 7986 section 6.2). One that has it in the
    /// one place and somebody else's in the other is nobody to be sure of.
    fn is(&self, me: &str) -> Result<bool, AnswerError> {
        let value = self.value.trim();
        let mailto = value.get(..7).filter(|s| s.eq_ignore_ascii_case("mailto:")).and_then(|_| value.get(7..));
        let by_value = mailto.map(|address| address.trim().eq_ignore_ascii_case(me));
        let by_email = self.param("EMAIL")?.map(|p| p.value.trim().eq_ignore_ascii_case(me));
        match (by_value, by_email) {
            (Some(a), Some(b)) if a != b => Err(AnswerError::Several),
            (a, b) => Ok(a.or(b) == Some(true)),
        }
    }

    /// Whether the server does the sending for this person: no `SCHEDULE-AGENT`, or `SERVER`. Any
    /// other value, one nobody knows included, is as `NONE` (RFC 6638 section 7.1).
    fn sent_by_server(&self) -> Result<bool, AnswerError> {
        Ok(self.param("SCHEDULE-AGENT")?.is_none_or(|p| p.value.trim().eq_ignore_ascii_case("SERVER")))
    }
}

/// An event of the document while it is read.
#[derive(Default)]
struct Component {
    uid: Option<String>,
    /// `RECURRENCE-ID` as written: a changed day of a series.
    day: Option<String>,
    /// It stands for every day after it too (`RANGE`).
    range: bool,
    /// Whether it has an organizer, and that is the owner.
    organizer: Option<bool>,
    /// The owner's own line or lines.
    mine: Vec<(Line, Property)>,
}

/// The owner's (`me`) line in the event that `day` names: the changed day with that
/// `RECURRENCE-ID`, or (`None`) the meeting or series itself.
fn find(doc: &str, me: &str, day: Option<&str>) -> Result<Found, AnswerError> {
    let me = me.trim();
    // (A replacement character stands for bytes that were lost on the way here: written back, they
    // would be lost on the server too.)
    if me.is_empty() || doc.contains(['\u{fffd}', '\0']) {
        return Err(AnswerError::Unreadable);
    }
    let mut stack: Vec<String> = Vec::new();
    let mut events: Vec<Component> = Vec::new();
    let mut calendars = 0usize;
    for line in lines(doc)? {
        if line.text.is_empty() {
            continue;
        }
        let Some(p) = property(&line.text) else { return Err(AnswerError::Unreadable) };
        let in_event = matches!(stack.as_slice(), [a, b] if a == "VCALENDAR" && b == "VEVENT");
        match p.name.as_str() {
            "BEGIN" | "END" if !p.params.is_empty() => return Err(AnswerError::Unreadable),
            "BEGIN" => {
                let kind = p.value.trim().to_ascii_uppercase();
                if stack.len() >= MAX_DEPTH {
                    return Err(AnswerError::Unreadable);
                }
                match (stack.is_empty(), kind.as_str()) {
                    (true, "VCALENDAR") => calendars = calendars.saturating_add(1),
                    (true, _) => return Err(AnswerError::Unreadable),
                    (false, "VEVENT") if stack.len() == 1 => events.push(Component::default()),
                    _ => {}
                }
                stack.push(kind);
            }
            "END" => {
                if stack.pop() != Some(p.value.trim().to_ascii_uppercase()) {
                    return Err(AnswerError::Unreadable);
                }
            }
            _ if stack.is_empty() => return Err(AnswerError::Unreadable),
            _ if !in_event => {}
            name => {
                let Some(event) = events.last_mut() else { return Err(AnswerError::Unreadable) };
                match name {
                    "UID" if event.uid.is_some() => return Err(AnswerError::Unreadable),
                    "UID" => event.uid = Some(p.value.trim().to_string()),
                    "RECURRENCE-ID" if event.day.is_some() => return Err(AnswerError::Unreadable),
                    "RECURRENCE-ID" => {
                        event.range = p.param("RANGE")?.is_some();
                        event.day = Some(p.value.trim().to_string());
                    }
                    "ORGANIZER" => {
                        // (The server decides by every organizer line of the document, section 7.1.)
                        if !p.sent_by_server()? {
                            return Err(AnswerError::NotSentByServer);
                        }
                        if event.organizer.is_some() {
                            return Err(AnswerError::Unreadable);
                        }
                        event.organizer = Some(p.is(me)?);
                    }
                    "ATTENDEE" if p.is(me)? => event.mine.push((line, p)),
                    _ => {}
                }
            }
        }
    }
    // One calendar, whole, of one meeting.
    let uid = events.first().and_then(|e| e.uid.clone());
    if !stack.is_empty() || calendars != 1 || uid.as_ref().is_none_or(String::is_empty) || events.iter().any(|e| e.uid != uid) {
        return Err(AnswerError::Unreadable);
    }
    let mut named = events.into_iter().filter(|e| match (day, &e.day) {
        (None, None) => true,
        (Some(day), Some(have)) => have.eq_ignore_ascii_case(day.trim()),
        _ => false,
    });
    let event = match (named.next(), named.next()) {
        (Some(one), None) => one,
        (Some(_), Some(_)) => return Err(AnswerError::Unreadable),
        (None, _) => return Err(AnswerError::NoSuchDay),
    };
    if event.range {
        return Err(AnswerError::NoSuchDay);
    }
    if event.organizer != Some(false) {
        return Err(AnswerError::NoOrganizer);
    }
    let mut mine = event.mine.into_iter();
    let (line, p) = match (mine.next(), mine.next()) {
        (Some(one), None) => one,
        (Some(_), Some(_)) => return Err(AnswerError::Several),
        (None, _) => return Err(AnswerError::NotInvited),
    };
    if !p.sent_by_server()? {
        return Err(AnswerError::NotSentByServer);
    }
    let partstat = p.param("PARTSTAT")?;
    let said = partstat.map(|p| p.value.trim().to_ascii_uppercase()).unwrap_or_default();
    if said == "DELEGATED" || p.param("DELEGATED-TO")?.is_some() {
        return Err(AnswerError::Delegated);
    }
    let response = match said.as_str() {
        "ACCEPTED" => Response::Accepted,
        "TENTATIVE" => Response::Tentative,
        "DECLINED" => Response::Declined,
        _ => Response::None,
    };
    Ok(Found { partstat: partstat.map(|p| p.at.clone()), name: p.name.len(), line, response })
}

/// What the owner (`me`, a mail address) has answered in a calendar server's document `doc`: to the
/// meeting or series itself, or (`day`) to the day of it that has that `RECURRENCE-ID`. An error
/// when the answer could not be written there either ([`answer`]).
pub fn answered(doc: &str, me: &str, day: Option<&str>) -> Result<Response, AnswerError> {
    find(doc, me, day).map(|found| found.response)
}

/// `doc` with the owner's answer in it: the `PARTSTAT` of the owner's own `ATTENDEE`, and nothing
/// else. (A line that came with a bare line feed, as XML hands lines over, ends in CR LF again, as
/// every line of a calendar does: RFC 5545 section 3.1.)
pub fn answer(doc: &str, me: &str, day: Option<&str>, response: Response) -> Result<String, AnswerError> {
    let word = match response {
        Response::Accepted => "ACCEPTED",
        Response::Tentative => "TENTATIVE",
        Response::Declined => "DECLINED",
        Response::None => return Err(AnswerError::Unreadable),
    };
    let found = find(doc, me, day)?;
    let (at, new) = match &found.partstat {
        Some(at) => (at.clone(), word.to_string()),
        None => (found.name..found.name, format!(";PARTSTAT={word}")),
    };
    let at = raw_range(doc, &found.line.span, at).ok_or(AnswerError::Unreadable)?;
    let (before, after) = (doc.get(..at.start).ok_or(AnswerError::Unreadable)?, doc.get(at.end..).ok_or(AnswerError::Unreadable)?);
    // (A fold where the new value would make the line longer than lines are to be, unless its
    // writer doesn't keep to that.)
    let head = before.rsplit('\n').next().unwrap_or_default().len();
    let tail = unbroken(after.split_inclusive('\n').next().unwrap_or_default()).len();
    let was = head.saturating_add(at.end.saturating_sub(at.start)).saturating_add(tail);
    let fold = was <= LINE && head.saturating_add(new.len()).saturating_add(tail) > LINE;
    let mut out = String::with_capacity(doc.len().saturating_add(64));
    for part in [before, if fold { "\r\n " } else { "" }, new.as_str(), after] {
        for piece in part.split_inclusive('\n') {
            match piece.strip_suffix('\n') {
                Some(text) => {
                    out.push_str(text.strip_suffix('\r').unwrap_or(text));
                    out.push_str("\r\n");
                }
                None => out.push_str(piece),
            }
        }
    }
    Ok(out)
}

/// Where `at`, a range of a line's text without its folds, is in the document itself. Folds inside
/// the range go with it; one at either end stays.
fn raw_range(doc: &str, span: &Range<usize>, at: Range<usize>) -> Option<Range<usize>> {
    let mut seen = 0usize;
    let mut raw = span.start;
    let (mut start, mut end) = (None, None);
    for (n, physical) in doc.get(span.clone())?.split_inclusive('\n').enumerate() {
        let skip = usize::from(n > 0);
        let len = unbroken(physical).len().checked_sub(skip)?;
        let from = raw.checked_add(skip)?;
        if start.is_none() && at.start <= seen.checked_add(len)? && (at.start < seen + len || at.is_empty()) {
            start = Some(from.checked_add(at.start.checked_sub(seen)?)?);
        }
        if end.is_none() && at.end <= seen.checked_add(len)? {
            end = Some(from.checked_add(at.end.checked_sub(seen)?)?);
        }
        seen = seen.checked_add(len)?;
        raw = raw.checked_add(physical.len())?;
    }
    let (start, end) = (start?, end?);
    (start <= end).then_some(start..end)
}

#[cfg(test)]
#[path = "answer_tests.rs"]
mod tests;
