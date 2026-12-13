// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A contacts server's resource: one whole card, a group, or nothing that can be believed.

use super::*;

const ADA: &str = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ada Example\r\nUID:a\r\nEND:VCARD\r\n";

#[test]
fn one_whole_card_is_somebody() {
    let ServerCard::Person(c) = read_card(ADA) else { panic!("a person") };
    assert_eq!((c.display_name.as_str(), c.uid.as_str()), ("Ada Example", "a"));
    assert!(matches!(read_card(&format!("\u{feff}{}", ADA.replace("\r\n", "\n"))), ServerCard::Person(_)));
}

#[test]
fn a_group_is_no_person() {
    assert_eq!(read_card("BEGIN:VCARD\nVERSION:4.0\nKIND:group\nFN:Family\nMEMBER:urn:uuid:1\nEND:VCARD\n"), ServerCard::Group);
    assert_eq!(read_card("BEGIN:VCARD\nVERSION:3.0\nFN:Family\nX-ADDRESSBOOKSERVER-KIND:group\nEND:VCARD\n"), ServerCard::Group);
}

#[test]
fn a_part_of_a_card_several_or_none_says_nothing() {
    for text in ["", "<html>busy</html>", "BEGIN:VCARD\r\nFN:Ada", &ADA.repeat(2), "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:\r\nEND:VCARD\r\n", "END:VCARD"]
    {
        assert_eq!(read_card(text), ServerCard::Unreadable, "{text}");
    }
}

/// What comes after the card's end is no part of it, nor is what is before such a part all of it.
#[test]
fn a_card_with_something_after_its_end_says_nothing() {
    assert_eq!(read_card("BEGIN:VCARD\nFN:Partial\nEND:VCARD\nFN:Trailing\nEND:VCARD"), ServerCard::Unreadable);
    assert!(matches!(read_card(&format!("{ADA}\r\n \r\n")), ServerCard::Person(_)), "blank lines are nothing");
}

proptest::proptest! {
    #[test]
    fn any_text_is_read_without_a_panic(text in proptest::prelude::any::<String>()) {
        let _ = read_card(&text);
        let _ = read_card(&format!("BEGIN:VCARD\r\n{text}\r\nEND:VCARD\r\n"));
    }
}
