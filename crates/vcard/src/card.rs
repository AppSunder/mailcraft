// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! One card as a contacts server keeps it: a resource of an address book holds exactly one vCard
//! (RFC 6352 §5.1).

use mailcraft_model::Contact;

use crate::lines::{ContentLine, Lines};

/// What a contacts server's resource holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerCard {
    /// Somebody: one whole card with something in it.
    Person(Box<Contact>),
    /// A group of other cards (`KIND:group`, or Apple's own property for it): no person.
    Group,
    /// Not one whole card (cut short, several, an error page), or one with nothing in it.
    Unreadable,
}

/// Reads the resource `raw`. A text that doesn't begin and end as one card says nothing of what
/// the resource holds: it is [`ServerCard::Unreadable`], never an empty contact.
pub fn read_card(raw: &str) -> ServerCard {
    let trimmed = raw.trim_start_matches('\u{feff}').trim();
    let mut lines = Lines::new(trimmed);
    let (mut first, mut last, mut cards, mut ends, mut group) = (None, String::new(), 0usize, 0usize, false);
    while let Some(line) = lines.next_line(false) {
        if line.trim().is_empty() {
            continue;
        }
        if let Some(line) = ContentLine::parse(&line) {
            let value = line.value.trim();
            cards = cards.saturating_add(usize::from(line.name == "BEGIN" && value.eq_ignore_ascii_case("VCARD")));
            ends = ends.saturating_add(usize::from(line.name == "END" && value.eq_ignore_ascii_case("VCARD")));
            group |= matches!(line.name.as_str(), "KIND" | "X-ADDRESSBOOKSERVER-KIND") && value.eq_ignore_ascii_case("group");
        }
        first.get_or_insert_with(|| line.trim().to_ascii_uppercase());
        last = line;
    }
    let whole = first.as_deref() == Some("BEGIN:VCARD") && last.trim().eq_ignore_ascii_case("END:VCARD") && (cards, ends) == (1, 1);
    if !whole {
        return ServerCard::Unreadable;
    }
    if group {
        return ServerCard::Group;
    }
    match crate::parse(trimmed).pop() {
        Some(contact) => ServerCard::Person(Box::new(contact)),
        None => ServerCard::Unreadable,
    }
}

#[cfg(test)]
#[path = "card_tests.rs"]
mod card_tests;
