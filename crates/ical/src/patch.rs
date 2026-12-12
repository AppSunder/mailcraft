// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! An event changed here, written into the document a calendar server sent (#209 D6):
//! only the properties that changed here are replaced; every other line of the document (alarms,
//! attachments, another program's own properties, the zones it names) is kept as it came, folded
//! as it came (RFC 5545 section 3.1).

/// The properties of the event that are always written anew: the stamps of a change.
const STAMPS: [&str; 2] = ["DTSTAMP", "LAST-MODIFIED"];

/// Most alarms looked at for the one the reminder is (as many as the reader keeps).
const MAX_ALARMS: usize = 16;

/// Most lines a document may have to be changed here (a document is at most a megabyte).
const MAX_LINES: usize = 100_000;

/// One content line with the lines folded into it, as they came, and its name in upper case.
struct Group<'a> {
    lines: Vec<&'a str>,
    name: String,
}

fn groups(doc: &str) -> Option<Vec<Group<'_>>> {
    let mut out: Vec<Group<'_>> = Vec::new();
    for (n, line) in doc.split('\n').enumerate() {
        if n >= MAX_LINES {
            return None;
        }
        let line = line.strip_suffix('\r').unwrap_or(line);
        if line.starts_with([' ', '\t']) {
            // (A folded line goes with the one before; one with none before is no document.)
            out.last_mut()?.lines.push(line);
            continue;
        }
        if line.is_empty() {
            continue;
        }
        let name = line.split([':', ';']).next().unwrap_or_default().trim().to_ascii_uppercase();
        out.push(Group { lines: vec![line], name });
    }
    Some(out)
}

/// The value of a group's first line after its name and parameters (`BEGIN:VEVENT` → `VEVENT`).
fn value<'a>(g: &Group<'a>) -> &'a str {
    g.lines.first().and_then(|l| l.split_once(':')).map(|(_, v)| v.trim()).unwrap_or_default()
}

/// The components a document's groups are in, for each group: the path of `BEGIN`s it is under.
fn paths(groups: &[Group<'_>]) -> Option<Vec<Vec<String>>> {
    let mut stack: Vec<String> = Vec::new();
    let mut out = Vec::with_capacity(groups.len());
    for g in groups {
        match g.name.as_str() {
            "BEGIN" => {
                out.push(stack.clone());
                if stack.len() >= 16 {
                    return None;
                }
                stack.push(value(g).to_ascii_uppercase());
            }
            "END" => {
                let ends = value(g).to_ascii_uppercase();
                if stack.last() != Some(&ends) {
                    return None;
                }
                stack.pop();
                out.push(stack.clone());
            }
            _ => out.push(stack.clone()),
        }
    }
    stack.is_empty().then_some(out)
}

fn is_event(path: &[String]) -> bool {
    path.len() == 2 && path.first().is_some_and(|c| c == "VCALENDAR") && path.get(1).is_some_and(|c| c == "VEVENT")
}

/// Whether a group is a line of one of the event's alarms, or begins or ends one.
fn in_alarm(g: &Group<'_>, path: &[String]) -> bool {
    path.get(2).is_some_and(|c| c == "VALARM")
        || (is_event(path) && matches!(g.name.as_str(), "BEGIN" | "END") && value(g).eq_ignore_ascii_case("VALARM"))
}

fn events(groups: &[Group<'_>]) -> usize {
    groups.iter().filter(|g| g.name == "BEGIN" && value(g).eq_ignore_ascii_case("VEVENT")).count()
}

/// A document's zones: each one's `TZID` and the groups of its block.
fn zones(groups: &[Group<'_>], paths: &[Vec<String>]) -> Vec<(String, std::ops::Range<usize>)> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < groups.len() {
        let top = paths.get(at).is_some_and(|p| p.len() == 1);
        if top && groups.get(at).is_some_and(|g| g.name == "BEGIN" && value(g).eq_ignore_ascii_case("VTIMEZONE")) {
            let start = at;
            let mut tzid = String::new();
            while at < groups.len() {
                let Some(g) = groups.get(at) else { break };
                if g.name == "TZID" && paths.get(at).is_some_and(|p| p.len() == 2) {
                    tzid = value(g).to_string();
                }
                at += 1;
                if g.name == "END" && value(g).eq_ignore_ascii_case("VTIMEZONE") && paths.get(at - 1).is_some_and(|p| p.len() == 1) {
                    break;
                }
            }
            out.push((tzid, start..at));
            continue;
        }
        at += 1;
    }
    out
}

/// The groups of the alarm of `groups` that MailCraft shows as the event's reminder: the first
/// the reader takes one from. Each is read by itself, with the event's times and the zones.
fn reminder_alarm(groups: &[Group<'_>], paths: &[Vec<String>]) -> Option<std::ops::Range<usize>> {
    let mut alarms: Vec<std::ops::Range<usize>> = Vec::new();
    let mut start = None;
    for (at, (g, p)) in groups.iter().zip(paths).enumerate() {
        if !is_event(p) || !in_alarm(g, p) {
            continue;
        }
        if g.name == "BEGIN" {
            start = Some(at);
        } else if let Some(from) = start.take() {
            alarms.push(from..at + 1);
            if alarms.len() >= MAX_ALARMS {
                break;
            }
        }
    }
    let lines = |range: std::ops::Range<usize>| groups.get(range).into_iter().flatten().flat_map(|g| g.lines.iter().copied());
    let times = groups.iter().zip(paths).filter(|(g, p)| is_event(p) && TIMES.contains(&g.name.as_str())).flat_map(|(g, _)| g.lines.iter().copied());
    let mut head: Vec<&str> = vec!["BEGIN:VCALENDAR"];
    head.extend(zones(groups, paths).into_iter().flat_map(|(_, range)| lines(range)));
    head.push("BEGIN:VEVENT");
    head.extend(times);
    alarms.into_iter().find(|alarm| {
        let mut doc = head.clone();
        doc.extend(lines(alarm.clone()));
        doc.extend(["END:VEVENT", "END:VCALENDAR", ""]);
        crate::parse(&doc.join("\r\n"), &|_| 0).events.first().is_some_and(|e| e.reminder_minutes.is_some())
    })
}

/// What a calendar server's document of one event holds that decides whether the event read from
/// it shows all of it (#209 D6): a reader keeps what it knows and skips the rest, so a meeting
/// whose people it can't name, or days it doesn't read, would otherwise look like one appointment.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shape {
    /// How many events (`VEVENT`) the document has, a day of a series changed on its own included.
    pub events: usize,
    /// Whether people are in it (`ORGANIZER`, `ATTENDEE`), however they are named.
    pub people: bool,
    /// Whether it gives days of its own: `RDATE`, `EXRULE`, `RECURRENCE-ID`.
    pub own_days: bool,
    /// How many rules (`RRULE`) it has.
    pub rules: usize,
}

/// The [`Shape`] of `raw`; `None` when it is no calendar whose components open and close in turn.
pub fn shape(raw: &str) -> Option<Shape> {
    let groups = groups(raw)?;
    let paths = paths(&groups)?;
    let mut out = Shape { events: events(&groups), ..Shape::default() };
    for (g, path) in groups.iter().zip(&paths) {
        if !is_event(path) {
            continue;
        }
        match g.name.as_str() {
            "ORGANIZER" | "ATTENDEE" => out.people = true,
            "RDATE" | "EXRULE" | "RECURRENCE-ID" => out.own_days = true,
            "RRULE" => out.rules = out.rules.saturating_add(1),
            _ => {}
        }
    }
    Some(out)
}

/// The properties that say when the event is: named together in what changed, or not at all.
pub const TIMES: [&str; 3] = ["DTSTART", "DTEND", "DURATION"];

/// `raw` (the server's document of one event) with the event's `changed` properties (`SUMMARY`,
/// [`TIMES`], `CATEGORIES`…) taken from `fresh` (a document [`crate::write_in`] made of the event
/// as it is now), its stamps new, its `SEQUENCE` one higher, and, with the times, the zones `fresh`
/// names that `raw` lacks added; everything else as it came. `VALARM` gives the alarm that is the
/// reminder the trigger of `fresh`'s (added when there is none, dropped when `fresh` has none);
/// every other alarm stays. `None` when either is not a whole calendar of exactly one event (a
/// series with changed occurrences is not changed this way).
pub fn patch_event(raw: &str, fresh: &str, changed: &[&str]) -> Option<String> {
    let (old, new) = (groups(raw)?, groups(fresh)?);
    let (old_paths, new_paths) = (paths(&old)?, paths(&new)?);
    let top = |p: &Vec<String>| is_event(p);
    if events(&old) != 1 || events(&new) != 1 || !old_paths.iter().any(top) || !new_paths.iter().any(top) {
        return None;
    }
    let wanted = |g: &Group<'_>, p: &[String]| is_event(p) && (STAMPS.contains(&g.name.as_str()) || changed.contains(&g.name.as_str()));
    let alarms = changed.contains(&"VALARM");
    let new_alarm: Vec<&Group<'_>> = new.iter().zip(&new_paths).filter(|(g, p)| alarms && in_alarm(g, p)).map(|(g, _)| g).collect();
    let mut trigger = new_alarm.iter().find(|g| g.name == "TRIGGER");
    let stays = trigger.is_some();
    let reminder = if alarms { reminder_alarm(&old, &old_paths) } else { None };
    // (A new one goes before the others: the reader takes the first as the reminder.)
    let mut adding = if reminder.is_none() { new_alarm.as_slice() } else { &[] };
    let taken: Vec<&Group<'_>> = new.iter().zip(&new_paths).filter(|(g, p)| wanted(g, p)).map(|(g, _)| g).collect();
    let have: Vec<String> = zones(&old, &old_paths).into_iter().map(|(tzid, _)| tzid).collect();
    let missing: Vec<std::ops::Range<usize>> = if changed.contains(&"DTSTART") { zones(&new, &new_paths) } else { Vec::new() }
        .into_iter()
        .filter(|(tzid, _)| !tzid.is_empty() && !have.contains(tzid))
        .map(|(_, r)| r)
        .collect();
    let sequence = old
        .iter()
        .zip(&old_paths)
        .find(|(g, p)| is_event(p) && g.name == "SEQUENCE")
        .and_then(|(g, _)| value(g).parse::<u32>().ok())
        .map_or(1, |n| n.saturating_add(1));
    let mut out = String::with_capacity(raw.len().saturating_add(fresh.len()));
    let mut push = |line: &str| {
        out.push_str(line);
        out.push_str("\r\n");
    };
    for (at, (g, path)) in old.iter().zip(&old_paths).enumerate() {
        let opens_event = g.name == "BEGIN" && value(g).eq_ignore_ascii_case("VEVENT");
        if opens_event {
            for range in &missing {
                for line in new.get(range.clone()).into_iter().flatten().flat_map(|g| g.lines.iter()) {
                    push(line);
                }
            }
        }
        // (The END of the event is the event's own line: its path is the calendar's.)
        let closes_event = g.name == "END" && value(g).eq_ignore_ascii_case("VEVENT") && path.len() == 1;
        if closes_event || (g.name == "BEGIN" && in_alarm(g, path) && is_event(path)) {
            for line in std::mem::take(&mut adding).iter().flat_map(|g| g.lines.iter()) {
                push(line);
            }
        }
        if closes_event {
            for line in taken.iter().flat_map(|g| g.lines.iter()) {
                push(line);
            }
            push(&format!("SEQUENCE:{sequence}"));
        }
        if reminder.as_ref().is_some_and(|r| r.contains(&at)) {
            // The reminder: all of it stays but when it goes off, and that it was seen.
            if !stays || (path.len() == 3 && g.name == "ACKNOWLEDGED") {
                continue;
            }
            if path.len() == 3 && g.name == "TRIGGER" {
                for line in trigger.take().into_iter().flat_map(|t| t.lines.iter()) {
                    push(line);
                }
                continue;
            }
        }
        let replaced = wanted(g, path) || (is_event(path) && g.name == "SEQUENCE");
        if !replaced {
            for line in &g.lines {
                push(line);
            }
        }
    }
    Some(out)
}

#[cfg(test)]
#[path = "patch_tests.rs"]
mod tests;
