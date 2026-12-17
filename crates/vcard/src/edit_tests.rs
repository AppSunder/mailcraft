// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The owner's changes written into a server's own card: what isn't known here survives byte for
//! byte, and a change that would lose something is refused.

use mailcraft_time::Date;

use super::*;

/// A card as an address book that groups its properties exports it.
const CARD: &str = "BEGIN:VCARD\r\n\
VERSION:3.0\r\n\
PRODID:-//Example//Contacts//EN\r\n\
N:Okafor;Nadia;Chidi,Rose;Dr.;PhD\r\n\
FN:Dr. Nadia Okafor\r\n\
X-PHONETIC-LAST-NAME:o-KA-for\r\n\
ORG:Example Research\\, Inc.;Field Lab;Unit 7\r\n\
item1.EMAIL;type=INTERNET;type=WORK;type=pref:nadia.okafor@example.org\r\n\
item2.EMAIL;type=INTERNET:nadia@family.example.org\r\n\
item2.X-ABLabel:Family\r\n\
TEL;type=CELL;type=VOICE;type=pref:+1 (555) 010-0142\r\n\
item3.TEL:+1 555 010 0143\r\n\
item3.X-ABLabel:_$!<Other>!$_\r\n\
item4.ADR;type=WORK;type=pref:;Suite 300;41 Harbor Road;Riverton;CA;94000;USA\r\n\
item4.X-ABADR:us\r\n\
item5.URL;type=pref:https\\://example.org/~nadia\r\n\
item5.X-ABLabel:_$!<HomePage>!$_\r\n\
NOTE:Met at the 2024 symposium.\\nPrefers e-mail\\, not calls; see the long thread about the field s\r\n tation.\r\n\
CATEGORIES:Research,Field Team\\, West\r\n\
PHOTO;ENCODING=b;TYPE=JPEG:AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8gISIjJCUmJygpKissLS4vMDEyMzQ1\r\n Njc4OTo7PD0+P0BB\r\n\
X-SOCIALPROFILE;type=example:https://social.example.org/nadia\r\n\
UID:7f1c2f6e-0001\r\n\
END:VCARD\r\n";

fn of(raw: &str) -> Contact {
    tidy(&person(raw).unwrap())
}

/// `raw` changed by `change`, and the lines that went and came.
fn edit(raw: &str, change: impl Fn(&mut Contact)) -> (String, Vec<String>, Vec<String>) {
    let from = of(raw);
    let mut to = from.clone();
    change(&mut to);
    let fields = ContactField::changed(&from, &to);
    let out = edit_card(raw, &to, &fields).unwrap();
    assert!(ContactField::changed(&of(&out), &to).is_empty(), "{out}");
    let lines = |t: &str| -> Vec<String> { t.split_inclusive("\r\n").map(|l| l.trim_end().to_string()).collect() };
    let (old, new) = (lines(raw), lines(&out));
    let went = old.iter().filter(|l| !new.contains(l)).cloned().collect();
    let came = new.iter().filter(|l| !old.contains(l)).cloned().collect();
    (out, went, came)
}

#[test]
fn only_the_lines_of_what_changed_change() {
    let (_, went, came) = edit(CARD, |c| c.emails[0].value = "nadia@new.example.org".into());
    assert_eq!(went, ["item1.EMAIL;type=INTERNET;type=WORK;type=pref:nadia.okafor@example.org"]);
    assert_eq!(came, ["item1.EMAIL;type=INTERNET;type=WORK;type=pref:nadia@new.example.org"]);
    let (_, went, came) = edit(CARD, |c| c.last = "Example".into());
    assert_eq!((went, came), (vec!["N:Okafor;Nadia;Chidi,Rose;Dr.;PhD".to_string()], vec!["N:Example;Nadia;Chidi,Rose;Dr.;PhD".to_string()]));
    let (_, _, came) = edit(CARD, |c| c.company = "Acme; Sons".into());
    assert_eq!(came, [r"ORG:Acme\; Sons;Field Lab;Unit 7"]);
    let (_, _, came) = edit(CARD, |c| c.addresses[0].city = "Lakeside".into());
    assert_eq!(came, ["item4.ADR;type=WORK;type=pref:;Suite 300;41 Harbor Road;Lakeside;CA;94000;U", " SA"]);
    let (_, _, came) = edit(CARD, |c| c.websites[0] = "https://example.org/a,b".into());
    assert_eq!(came, ["item5.URL;type=pref:https://example.org/a,b"]);
    let (_, went, came) = edit(CARD, |c| {
        c.title = "Lead".into();
        c.birthday = Date::new(1985, 4, 12);
    });
    assert_eq!((went.len(), came), (0, vec!["TITLE:Lead".to_string(), "BDAY:1985-04-12".to_string()]));
}

#[test]
fn entries_that_go_take_their_labels_and_new_ones_get_a_group_of_their_own() {
    let (_, went, came) = edit(CARD, |c| {
        c.emails.remove(1);
    });
    assert_eq!(went, ["item2.EMAIL;type=INTERNET:nadia@family.example.org", "item2.X-ABLabel:Family"]);
    assert!(came.is_empty());
    let (_, went, came) = edit(CARD, |c| {
        c.phones.push(Labeled::new("Car", "1"));
        c.phones.push(Labeled::new("home", "2"));
    });
    assert!(went.is_empty());
    assert_eq!(came, ["item6.TEL:1", "item6.X-ABLabel:Car", "TEL;TYPE=HOME:2"]);
    // Removing the first leaves every other line as it was.
    let (_, went, came) = edit(CARD, |c| {
        c.phones.remove(0);
    });
    assert_eq!((went.len(), came.len()), (1, 0));
    // So does putting them in another order.
    let (_, went, came) = edit(CARD, |c| c.emails.reverse());
    assert!(went.is_empty() && came.is_empty());
}

#[test]
fn a_label_changes_where_the_card_says_it() {
    let (_, went, came) = edit(CARD, |c| c.emails[1].label = "School".into());
    assert_eq!((went, came), (vec!["item2.X-ABLabel:Family".to_string()], vec!["item2.X-ABLabel:School".to_string()]));
    let (_, went, came) = edit(CARD, |c| c.emails[1].label = "home".into());
    assert_eq!((went.len(), came), (2, vec!["item2.EMAIL;type=INTERNET;TYPE=HOME:nadia@family.example.org".to_string()]));
    let (_, _, came) = edit(CARD, |c| c.phones[0].label = "fax".into());
    assert_eq!(came, ["TEL;type=VOICE;type=pref;TYPE=FAX:+1 (555) 010-0142"]);
    let (_, _, came) = edit(CARD, |c| c.phones[0].label = "Boat".into());
    assert_eq!(came, ["item6.TEL;type=VOICE;type=pref:+1 (555) 010-0142", "item6.X-ABLabel:Boat"]);
    let shared = CARD.replace("TEL;type=CELL", "item2.TEL;type=CELL");
    let (_, went, came) = edit(&shared, |c| c.emails[1].label = "School".into());
    assert_eq!(went.len(), 1, "the other's label stays");
    assert_eq!(came, ["item6.EMAIL;type=INTERNET:nadia@family.example.org", "item6.X-ABLabel:School"]);
}

#[test]
fn notes_and_categories_on_several_lines_become_one() {
    let many = CARD.replace("UID:", "NOTE:Second.\r\nCATEGORIES:Speakers\r\nUID:");
    let (out, ..) = edit(&many, |c| c.notes = "One\nTwo, three".into());
    assert!(out.contains("NOTE:One\\nTwo\\, three\r\n") && out.matches("NOTE:").count() == 1);
    let (out, ..) = edit(&many, |c| {
        c.categories.remove(0);
        c.categories.push("New".into());
    });
    assert!(out.contains("CATEGORIES:Field Team\\, West,Speakers,New\r\n") && out.matches("CATEGORIES").count() == 1);
    let (out, ..) = edit(&many, |c| c.notes.clear());
    assert!(!out.contains("NOTE"));
}

#[test]
fn version_4_cards_are_written_as_4() {
    let card = "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Mei Tanaka\r\nTEL;VALUE=uri;TYPE=\"voice,cell\";PREF=1:tel:+81-90-5550-0101\r\nBDAY:19910704\r\nADR;TYPE=home;LABEL=\"1; Sakura: Tokyo\":;;1 Sakura;Minato;Tokyo;105;Japan\r\nEND:VCARD\r\n";
    let (_, _, came) = edit(card, |c| {
        c.phones[0].value = "+81 3".into();
        c.birthday = Date::new(1991, 7, 5);
        c.addresses[0].street = "2 Sakura".into();
        c.emails.push(Labeled::new("work", "mei@example.org"));
    });
    assert_eq!(
        came,
        [
            "TEL;TYPE=\"voice,cell\";PREF=1:+81 3",
            "BDAY:19910705",
            "ADR;TYPE=home:;;2 Sakura;Minato;Tokyo;105;Japan",
            "EMAIL;TYPE=WORK:mei@example.org"
        ]
    );
    let new = new_card(&of(card), "urn:uuid:1", true).unwrap();
    assert!(new.contains("VERSION:4.0\r\n") && new.contains("BDAY:19910704\r\n") && new.contains("UID:urn:uuid:1\r\n"), "{new}");
}

#[test]
fn bare_line_breaks_become_a_cards_own_and_nothing_else_moves() {
    let bare = CARD.replace("\r\n", "\n");
    let from = of(&bare);
    let to = Contact { nickname: "Nadi".into(), ..from.clone() };
    let out = edit_card(&bare, &to, &ContactField::changed(&from, &to)).unwrap();
    assert_eq!(out, CARD.replace("END:VCARD", "NICKNAME:Nadi\r\nEND:VCARD"));
}

#[test]
fn what_would_be_lost_is_refused() {
    let edit = |raw: &str, change: &dyn Fn(&mut Contact)| {
        let from = of(raw);
        let mut to = from.clone();
        change(&mut to);
        edit_card(raw, &to, &ContactField::changed(&from, &to))
    };
    // An old card, a card in a card, a note longer than is kept here.
    assert_eq!(edit("BEGIN:VCARD\r\nVERSION:2.1\r\nFN:A\r\nEND:VCARD\r\n", &|c| c.title = "T".into()), Err(CannotEdit));
    assert_eq!(edit(&CARD.replace("UID:", "BEGIN:X\r\nNOTE:x\r\nEND:X\r\nUID:"), &|c| c.title = "T".into()), Err(CannotEdit));
    let long = CARD.replace("NOTE:", &format!("NOTE:{}", "n".repeat(100_001)));
    assert_eq!(edit(&long, &|c| c.notes = "short".into()), Err(CannotEdit));
    assert!(edit(&long, &|c| c.title = "T".into()).is_ok(), "another field can change");
    // An address that isn't one would be gone from the server's card.
    assert_eq!(edit(CARD, &|c| c.emails[0].value = "nobody".into()), Err(CannotEdit));
    // One that isn't shown here stays.
    let odd = CARD.replace("UID:", "EMAIL:nobody\r\nUID:");
    assert!(edit(&odd, &|c| c.emails.clear()).unwrap().contains("EMAIL:nobody\r\n"));
    let big = CARD.replace("PHOTO;ENCODING=b;TYPE=JPEG:", &format!("X-BIG:{}\r\nPHOTO;ENCODING=b;TYPE=JPEG:", "n".repeat(MAX_CARD)));
    assert!(edit(&big, &|c| c.title = "T".into()).is_err());
}

#[test]
fn a_new_card_has_its_uid_and_neither_keys_nor_the_favourite_mark() {
    let mut c = of(CARD);
    c.favorite = true;
    let raw = new_card(&c, "u-1", false).unwrap();
    assert!(raw.contains("UID:u-1\r\n") && raw.contains("VERSION:3.0\r\n") && !raw.contains("FAVORITE"));
    assert!(ContactField::changed(&of(&raw), &of(CARD)).is_empty());
    c.emails.push(Labeled::new("", "nobody"));
    assert_eq!(new_card(&c, "u-1", false), Err(CannotEdit));
}

fn all() -> BTreeSet<ContactField> {
    ContactField::ALL.into_iter().collect()
}

/// A card made again or moved is written with every field: one it reads as already isn't touched,
/// as what is shown of it may be less than it says.
#[test]
fn what_is_shown_as_less_than_it_says_stays_as_it_is_written() {
    let card = CARD
        .replace("N:Okafor", "N;SORT-AS=\"Okafor,Nadia\":Okafor")
        .replace("UID:", "NICKNAME:Nadi,Doc\r\nUID:")
        .replace("ORG:Example", "ORG;SORT-AS=\"Example\":Example");
    for birthday in ["BDAY:--0412", "BDAY;VALUE=text:circa 1800", "BDAY;X-APPLE-OMIT-YEAR=1604:1604-04-12", "BDAY:1985-04"] {
        let card = card.replace("UID:", &format!("{birthday}\r\nUID:"));
        assert_eq!(edit_card(&card, &of(&card), &all()).unwrap(), card);
        let out = edit_card(&card, &Contact { title: "Lead".into(), ..of(&card) }, &all()).unwrap();
        assert_eq!(out, card.replace("END:VCARD", "TITLE:Lead\r\nEND:VCARD"), "{birthday}");
    }
    // A note longer than is kept here is no reason to refuse when it isn't what changed.
    let long = CARD.replace("NOTE:", &format!("NOTE:{}", "n".repeat(100_001)));
    assert!(edit_card(&long, &Contact { title: "Lead".into(), ..of(&long) }, &all()).is_ok());
    // A birthday taken away is the one that was shown.
    let two = CARD.replace("UID:", "BDAY:--0412\r\nBDAY:1985-04-12\r\nUID:");
    let out = edit_card(&two, &Contact { birthday: None, ..of(&two) }, &all()).unwrap();
    assert!(out.contains("BDAY:--0412\r\n") && !out.contains("1985"));
}

/// Bytes that were no text are in the copy as this character: written back, it would take their place.
#[test]
fn a_card_whose_bytes_were_not_text_is_not_edited() {
    let card = CARD.replace("X-PHONETIC-LAST-NAME:o-KA-for", "X-PHONETIC-LAST-NAME:o-\u{fffd}");
    assert_eq!(edit_card(&card, &Contact { title: "Lead".into(), ..of(&card) }, &all()), Err(CannotEdit));
}

/// The new number isn't the preferred one because the one before it was.
#[test]
fn an_entry_changed_while_another_goes_keeps_its_own_line() {
    let (_, went, came) = edit(CARD, |c| {
        c.phones.remove(0);
        c.phones[0].value = "1".into();
    });
    assert_eq!((went.len(), came), (2, vec!["item3.TEL:1".to_string()]));
    // Which of two alike it was can't be told: a line of its own.
    let alike = CARD.replace("item3.TEL:", "TEL;type=CELL;X-NOTE=b:").replace("item3.X-ABLabel:_$!<Other>!$_\r\n", "");
    let (out, ..) = edit(&alike, |c| {
        c.phones.remove(0);
        c.phones[0].value = "1".into();
    });
    assert!(out.contains("\r\nTEL;TYPE=CELL:1\r\n") && out.matches("TEL").count() == 1, "{out}");
    // One added beside a changed one leaves each in its place.
    let (_, _, came) = edit(CARD, |c| {
        c.phones[0].value = "1".into();
        c.phones.push(Labeled::new("home", "2"));
    });
    assert_eq!(came, ["TEL;type=CELL;type=VOICE;type=pref:1", "TEL;TYPE=HOME:2"]);
}

/// What can't be kept as it is asked for is refused, also where it would only be added: never
/// written shorter, nor left out.
#[test]
fn what_would_be_cut_or_left_out_is_refused() {
    let long = "n".repeat(501);
    let cases: [(&str, &dyn Fn(&mut Contact)); 12] = [
        ("a bad address added", &|c| c.emails.push(Labeled::new("", "no address"))),
        ("an address too long", &|c| c.emails.push(Labeled::new("", format!("{}@example.org", "a".repeat(260))))),
        ("a 51st address", &|c| c.emails = (0..51).map(|i| Labeled::new("", format!("a{i}@example.org"))).collect()),
        ("a 51st number", &|c| c.phones = (0..51).map(|i| Labeled::new("", i.to_string())).collect()),
        ("a number too long", &|c| c.phones.push(Labeled::new("", long.clone()))),
        ("a label too long", &|c| c.phones.push(Labeled::new(long.clone(), "7"))),
        ("a 51st site", &|c| c.websites = (0..51).map(|i| format!("https://example.org/{i}")).collect()),
        ("a 51st postal address", &|c| {
            c.addresses = (0..51).map(|i| PostalAddress { city: format!("c{i}"), ..Default::default() }).collect();
        }),
        ("a street too long", &|c| c.addresses.push(PostalAddress { street: long.clone(), ..Default::default() })),
        ("a title too long", &|c| c.title.clone_from(&long)),
        ("notes too long", &|c| c.notes = "n".repeat(100_001)),
        ("a category too long", &|c| c.categories.push("n".repeat(1_000))),
    ];
    for (which, change) in cases {
        let mut to = of(CARD);
        change(&mut to);
        let fields = ContactField::changed(&of(CARD), &to);
        assert_eq!(fields.len(), 1, "{which}");
        assert_eq!(edit_card(CARD, &to, &fields), Err(CannotEdit), "{which}");
        assert_eq!(new_card(&to, "u", false), Err(CannotEdit), "{which}, new");
    }
    // Blanks, an entry with nothing in it and a category said twice are nothing lost.
    let mut to = of(CARD);
    to.title = " Judge ".into();
    to.phones.push(Labeled::new("home", " "));
    to.categories.extend(["Club".to_string(), "club".to_string()]);
    let out = of(&edit_card(CARD, &to, &all()).unwrap());
    assert_eq!((out.title.as_str(), out.phones.len()), ("Judge", of(CARD).phones.len()));
}

/// With an entry gone, another changed and a third added at once, none gets the line of the one
/// that went (and is the preferred one by it).
#[test]
fn an_entry_that_went_leaves_its_line_to_nobody() {
    let card = |lines: &str| format!("BEGIN:VCARD\r\nVERSION:3.0\r\nFN:x\r\n{lines}END:VCARD\r\n");
    let two = card("TEL;TYPE=CELL,PREF:+44 20 7946 0001\r\nTEL;TYPE=CELL;X-B=1:+44 20 7946 0555\r\n");
    let three = two.replace("END:", "TEL;TYPE=WORK;X-C=1:9\r\nEND:");
    let phone = |label: &str, value: &str| Labeled::new(label, value);
    let (b, d) = (phone("mobile", "+44 20 7946 0556"), phone("mobile", "+44 161 496 0000"));
    for (raw, want) in [(&two, vec![b.clone(), d.clone()]), (&three, vec![b.clone(), phone("work", "9"), d.clone()])] {
        let mut to = of(raw);
        to.phones = want;
        let out = edit_card(raw, &to, &all()).unwrap();
        assert!(!out.contains("PREF") && out.contains("X-B=1:+44 20 7946 0556\r\n"), "{out}");
    }
    // By its label, where the number is all new.
    let labels = two.replacen("TYPE=CELL;X-B", "TYPE=WORK;X-B", 1);
    let mut to = of(&labels);
    to.phones = vec![phone("work", "5"), phone("home", "6")];
    let out = edit_card(&labels, &to, &all()).unwrap();
    assert!(!out.contains("PREF") && out.contains("X-B=1:5\r\n"), "{out}");
    // Both changed where they are keep theirs.
    let mut to = of(&two);
    to.phones = vec![phone("mobile", "+44 20 7946 0002"), phone("mobile", "+44 20 7946 0666")];
    let out = edit_card(&two, &to, &all()).unwrap();
    assert!(out.contains("TEL;TYPE=CELL,PREF:+44 20 7946 0002\r\n") && out.contains("X-B=1:+44 20 7946 0666\r\n"), "{out}");
}

/// A card of as many grouped lines as fit is edited (or refused) in a moment: it is done on the
/// window's thread.
#[test]
fn a_hostile_card_takes_no_time() {
    let line = "a.TEL:\r\n";
    let full = line.repeat(MAX_LINES - 10);
    let label = format!("a.X-ABLabel:{}\r\n", "L".repeat(900_000));
    let names = |from: usize, n: usize| (from..from + n).map(|i| format!("c{i}")).collect::<Vec<_>>().join(",");
    for filler in [
        full,
        line.repeat(MAX_CARD / line.len() - 20),
        (0..MAX_CARD / 40).map(|i| format!("g{i}.TEL:\r\ng{i}.X-ABLabel:L{i}\r\n")).collect(),
        // One long label, and every line its own: with nothing in them, and with something.
        format!("{label}{}", line.repeat(MAX_LINES - 100)),
        format!("{label}{}", (0..90).map(|i| format!("a.TEL:{i}\r\na.EMAIL:a{i}@example.org\r\n")).collect::<String>()),
        format!("CATEGORIES:{}\r\n", names(0, 100_000)),
    ] {
        let card = format!("BEGIN:VCARD\r\nVERSION:3.0\r\nFN:x\r\n{filler}b.TEL:5\r\nb.X-ABLabel:Boat\r\nEND:VCARD\r\n");
        let mut to = of(&card);
        assert!(!to.phones.is_empty());
        to.phones[0].value = "6".into();
        to.categories.push("mine".into());
        let start = std::time::Instant::now();
        let _ = edit_card(&card, &to, &all());
        assert!(start.elapsed() < std::time::Duration::from_secs(5), "{:?}", start.elapsed());
    }
}

/// What goes by a group's label beside the entry that goes stays, and so does the label.
#[test]
fn an_entry_that_goes_takes_nothing_of_its_groups_others() {
    let raw = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:x\r\nitem1.TEL:5\r\nitem1.X-ABRELATEDNAMES:Ben\r\nitem1.X-ABLabel:Brother\r\nEND:VCARD\r\n";
    let (out, went, _) = edit(raw, |c| c.phones.clear());
    assert_eq!(went, ["item1.TEL:5"], "{out}");
    // With nothing else in the group, its label goes with it.
    let (_, went, _) = edit(&raw.replace("item1.X-ABRELATEDNAMES:Ben\r\n", ""), |c| c.phones.clear());
    assert_eq!(went, ["item1.TEL:5", "item1.X-ABLabel:Brother"]);
}

/// A street of two lines is written as two, in a new card, a new entry and a changed one.
#[test]
fn a_street_of_two_lines_stays_two() {
    let two = PostalAddress { street: "1 Oak St\nApt 2, rear".into(), city: "Riverton".into(), ..Default::default() };
    let c = Contact { display_name: "x".into(), addresses: vec![two.clone()], ..Default::default() };
    for v4 in [false, true] {
        assert_eq!(of(&new_card(&c, "u", v4).unwrap()).addresses, std::slice::from_ref(&two));
    }
    let (_, _, came) = edit(CARD, |c| c.addresses.push(two.clone()));
    assert_eq!(came, ["ADR:;;1 Oak St\\nApt 2\\, rear;Riverton;;;"]);
    let (out, ..) = edit(CARD, |c| c.addresses[0].street.clone_from(&two.street));
    assert_eq!(of(&out).addresses[0].street, two.street);
}

#[test]
fn what_a_contact_here_has_no_place_for_is_told() {
    let card = |lines: &str| format!("BEGIN:VCARD\r\nVERSION:3.0\r\nPRODID:p\r\nREV:1\r\nUID:u\r\nN:B;A;;;\r\nFN:A B\r\n{lines}END:VCARD\r\n");
    let plain = "item1.TEL;TYPE=CELL:5\r\nitem1.X-ABLabel:Boat\r\nBDAY:1990-04-12\r\nNOTE:n\r\nCATEGORIES:a,b\r\n";
    assert_eq!(unshown(&card(plain)), Ok(String::new()));
    for (line, more) in [
        ("PHOTO;ENCODING=b:AAEC\r\n", "PHOTO;ENCODING=b:AAEC"),
        ("X-PHONETIC-FIRST-NAME:a\r\n", "X-PHONETIC-FIRST-NAME:a"),
        ("BDAY:--0412\r\n", "BDAY:--0412"),
        ("NICKNAME:c\r\nNICKNAME:d\r\n", "NICKNAME:d"),
    ] {
        assert_eq!(unshown(&card(line)), Ok(more.to_string()));
    }
    assert!(!unshown(&card("").replace("N:B;A;;;", "N:B;A;;Dr.;")).unwrap().is_empty());
    assert!(!unshown(&card(&format!("NOTE:{}\r\n", "n".repeat(100_001)))).unwrap().is_empty());
    // In whatever order, and folded in whatever way.
    let one = card("PHOTO;ENCODING=b:AAEC\r\nX-A:1\r\n");
    assert_eq!(unshown(&one), unshown(&card("X-A:1\r\nPHOTO;ENCODING=b:AA\r\n EC\r\n").replace("REV:1", "REV:2")));
    assert!(unshown("no card").is_err());
}

/// What is said of an entry that is shown: told apart from what is lost, and the same however a
/// server writes what says nothing.
#[test]
fn the_details_of_what_is_shown_tell_a_changed_card() {
    let card = |tel: &str| format!("BEGIN:VCARD\r\nVERSION:3.0\r\nFN:x\r\n{tel}\r\nEND:VCARD\r\n");
    let plain = details(&card("TEL;TYPE=HOME:5")).unwrap();
    assert_eq!(details(&card("TEL;TYPE=\"home,voice\";VALUE=text:5")).unwrap(), plain);
    for more in ["TEL;TYPE=HOME;PREF=1:5", "TEL;TYPE=HOME,pref:5", "TEL;TYPE=HOME;X-SOURCE=b:5"] {
        assert_ne!(details(&card(more)).unwrap(), plain, "{more}");
        assert_eq!(unshown(&card(more)), Ok(String::new()), "{more}: nothing that keeps it from being moved");
    }
    assert_eq!(details(&card("TEL;PREF=1:5")), details(&card("TEL;TYPE=PREF:5")));
    // A second label isn't shown, nor is the one that a label of the group's hides.
    let label = "\r\nitem1.X-ABLabel:Boat";
    for (one, other) in [("EMAIL;TYPE=HOME:a@example.org", "EMAIL;TYPE=HOME,OTHER:a@example.org"), ("item1.TEL;TYPE=HOME:5", "item1.TEL;TYPE=WORK:5")]
    {
        let (one, other) = (card(&format!("{one}{label}")), card(&format!("{other}{label}")));
        assert!(ContactField::changed(&of(&one), &of(&other)).is_empty() && details(&one) != details(&other), "{other}");
    }
    assert!(details("no card").is_err());
}

/// Past what is kept of a card here, what it says is compared whole.
#[test]
fn a_change_past_what_is_kept_here_is_told() {
    let card = |lines: &str| format!("BEGIN:VCARD\r\nVERSION:3.0\r\nFN:x\r\n{lines}END:VCARD\r\n");
    let note = |end: &str| card(&format!("NOTE:{}{end}\r\n", "n".repeat(100_001)));
    let phones = |last: &str| card(&format!("{}TEL:{last}\r\n", "TEL:5\r\n".repeat(50)));
    for (one, other) in [(note("a"), note("b")), (note("a\\nb"), note("a b")), (phones("6"), phones("7"))] {
        assert!(ContactField::changed(&of(&one), &of(&other)).is_empty(), "shown as the same");
        assert_ne!(details(&one).unwrap(), details(&other).unwrap());
    }
    // However it is folded.
    let long = note("a");
    assert_eq!(details(&long).unwrap(), details(&long.replace("nnnna", "nn\r\n nna")).unwrap());
}

#[test]
fn the_version_is_read_from_the_whole_line() {
    let card = |version: &str| format!("BEGIN:VCARD\r\n{version}\r\nFN:x\r\nEND:VCARD\r\n");
    assert!(is_v4(&card("VERSION:4.0")) && is_v4(&card("VERSION:4.\r\n 0")));
    assert!(!is_v4(&card("VERSION:3.0")) && !is_v4("no card"));
}

/// A number that is only a scheme reads back as none: the one there isn't taken away for it.
#[test]
fn a_number_that_would_not_read_back_is_refused() {
    let mut c = of(CARD);
    let fields = [ContactField::Phones].into_iter().collect();
    c.phones[0].value = "tel:".into();
    assert_eq!(edit_card(CARD, &c, &fields), Err(CannotEdit));
    assert_eq!(new_card(&c, "u", false), Err(CannotEdit));
    // Another field can be changed all the same, and a number after the scheme is one.
    c.title = "Judge".into();
    assert!(edit_card(CARD, &c, &[ContactField::Title].into_iter().collect()).is_ok());
    c.phones[0].value = "tel:+15550100".into();
    assert_eq!(of(&edit_card(CARD, &c, &fields).unwrap()).phones[0].value, "+15550100");
}

/// A card has to have `FN`: with no name left it is the first address.
#[test]
fn a_name_taken_away_leaves_the_address_as_one() {
    let raw = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Ada\r\nEMAIL:ada@example.org\r\nNOTE:n\r\nEND:VCARD\r\n";
    let to = Contact { display_name: String::new(), ..of(raw) };
    let out = edit_card(raw, &to, &[ContactField::DisplayName].into_iter().collect()).unwrap();
    assert!(out.contains("FN:ada@example.org\r\n"), "{out}");
}

/// A new number in the place of one that went is not the preferred one for that.
#[test]
fn a_new_entry_gets_nothing_of_the_one_whose_place_it_has() {
    let raw = "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:x\r\nTEL;TYPE=home;PREF=1:111\r\nTEL;TYPE=work;X-A=b:222\r\nEND:VCARD\r\n";
    let (out, ..) = edit(raw, |c| c.phones = vec![Labeled::new("mobile", "999"), Labeled::new("work", "223")]);
    assert!(!out.contains("PREF") && out.contains("TEL;TYPE=work;X-A=b:223\r\n") && out.contains(":999\r\n"), "{out}");
    // One whose label stays is the same one with another number.
    let (out, ..) = edit(raw, |c| c.phones[0].value = "999".into());
    assert!(out.contains("TEL;TYPE=home;PREF=1:999\r\n"), "{out}");
}

/// Lines that say something of themselves aren't made one with others.
#[test]
fn lines_with_something_of_their_own_are_not_joined() {
    let card = |lines: &str| format!("BEGIN:VCARD\r\nVERSION:4.0\r\nFN:x\r\n{lines}END:VCARD\r\n");
    let change = |raw: &str, f: &dyn Fn(&mut Contact), field| {
        let mut c = of(raw);
        f(&mut c);
        edit_card(raw, &c, &[field].into_iter().collect())
    };
    let more = |c: &mut Contact| c.categories.push("Friends".into());
    let raw = card("CATEGORIES:Work\r\nCATEGORIES;PID=1:Club\r\n");
    assert_eq!(change(&raw, &more, ContactField::Categories), Err(CannotEdit));
    assert!(change(&raw, &|c| c.categories.clear(), ContactField::Categories).is_ok());
    assert!(change(&raw.replace(";PID=1", ""), &more, ContactField::Categories).is_ok());
    assert!(change(&card("CATEGORIES;PID=1:Club\r\n"), &more, ContactField::Categories).unwrap().contains("CATEGORIES;PID=1:Club,Friends"));
    // Nor are those of groups that say something else too; a group of one line says nothing.
    let grouped = "item1.CATEGORIES:Work\r\nitem2.CATEGORIES:Club\r\n";
    assert!(change(&card(grouped), &more, ContactField::Categories).is_ok());
    assert_eq!(change(&card(&format!("{grouped}item2.X-FOO:b\r\n")), &more, ContactField::Categories), Err(CannotEdit));
    let same = "item1.CATEGORIES:Work\r\nitem1.CATEGORIES:Club\r\nitem1.X-FOO:b\r\n";
    assert!(change(&card(same), &more, ContactField::Categories).is_ok());
    let grouped = card("NOTE:One\r\nitem2.NOTE:Two\r\nitem2.X-FOO:b\r\n");
    assert_eq!(change(&grouped, &|c| c.notes = "Three".into(), ContactField::Notes), Err(CannotEdit));
    let notes = card("NOTE:One\r\nNOTE;LANGUAGE=fr:Deux\r\n");
    assert_eq!(change(&notes, &|c| c.notes = "Three".into(), ContactField::Notes), Err(CannotEdit));
    assert!(change(&notes, &|c| c.notes.clear(), ContactField::Notes).is_ok());
}

proptest::proptest! {
    #[test]
    fn a_change_is_made_whole_or_refused(junk in "(\\PC|[\n;:,\\\\\"=]){0,60}", name in "\\PC{0,20}", phone in "\\PC{1,20}", pick in 0usize..4) {
        let raw = match pick {
            0 => CARD.replace("UID:", &format!("X-JUNK:{}\r\nUID:", junk.replace('\n', " "))),
            1 => CARD.replace("item3.TEL", &format!("{}\r\nitem3.TEL", junk)),
            2 => CARD.replace("type=CELL", &junk.replace('\n', "")),
            _ => format!("BEGIN:VCARD\r\nFN:x\r\n{junk}\r\nEND:VCARD\r\n"),
        };
        let Ok(from) = person(&raw) else { return Ok(()) };
        let from = tidy(&from);
        let mut to = from.clone();
        to.last = name.clone();
        to.notes = junk;
        to.phones.push(Labeled::new(name, phone));
        let fields = ContactField::changed(&from, &to);
        if let Ok(out) = edit_card(&raw, &to, &fields) {
            let after = of(&out);
            for f in ContactField::ALL.into_iter().filter(|f| !fields.contains(f)) {
                proptest::prop_assert!(!f.differs(&after, &from), "{f:?}");
            }
        }
    }
}
