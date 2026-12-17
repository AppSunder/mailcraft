// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Writing the owner's changes into a contacts server's own card. Only the properties of the
//! fields that changed are touched; every other line stays byte for byte, folds, photos and
//! properties unknown here included, and so do the parameters, the group and the extra parts of a
//! line whose value changes.
//!
//! The result is read back before it is given out: the changed fields must be what was asked for
//! and everything else what it was, else the change is refused. So a card written in a way this
//! doesn't follow can't be spoiled, only not changed here.
//!
//! vCard 3.0 (RFC 2426) and 4.0 (RFC 6350); a 2.1 card is never changed.

use std::collections::{BTreeSet, HashMap, HashSet};

use mailcraft_model::contact_sync::ContactField;
use mailcraft_model::remote::RemoteContact;
use mailcraft_model::{Contact, Labeled, PostalAddress};

use crate::card::{ServerCard, read_card};
use crate::lines::{ContentLine, Lines, fold};
use crate::read::{birthday, decoded};
use crate::text::{component, escape, multi, single, split, unescape};
use crate::write::{labeled, one_card, phone_type, place_type};

/// Largest card given out, in bytes.
const MAX_CARD: usize = 1 << 20;
/// Most content lines of a card that is changed: a line is looked at several times, on the window's
/// thread.
const MAX_LINES: usize = 10_000;

/// What is said of the other line of its group, and nothing by itself: its label, and the country
/// whose way an address is written in.
const OF_A_GROUP: [&str; 2] = ["X-ABLABEL", "X-ABADR"];

/// The card can't be changed as asked without losing something of it, or would be too large.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CannotEdit;

/// What a server keeps of `c`, cut to the size the mailbox keeps it in.
fn tidy(c: &Contact) -> Contact {
    let mut r = RemoteContact::of(c);
    r.tidy();
    Contact {
        display_name: r.display_name,
        first: r.first,
        middle: r.middle,
        last: r.last,
        nickname: r.nickname,
        company: r.company,
        title: r.title,
        department: r.department,
        emails: r.emails,
        phones: r.phones,
        addresses: r.addresses,
        websites: r.websites,
        birthday: r.birthday,
        notes: r.notes,
        categories: r.categories.unwrap_or_default(),
        ..Contact::default()
    }
}

fn person(raw: &str) -> Result<Contact, CannotEdit> {
    match read_card(raw) {
        ServerCard::Person(c) => Ok(*c),
        _ => Err(CannotEdit),
    }
}

/// Whether `to`, as `kept` here ([`tidy`]), says the same in `fields`: nothing of it was cut short
/// or left out, but blanks, entries with nothing in them and a category said twice.
fn whole(to: &Contact, kept: &Contact, fields: &BTreeSet<ContactField>) -> Result<(), CannotEdit> {
    let line = |t: &str| t.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().to_string();
    let lines = |t: &str| t.chars().filter(|c| matches!(c, '\n' | '\t') || !c.is_control()).collect::<String>().trim().to_string();
    let labeled = |list: &[Labeled]| -> Vec<Labeled> {
        list.iter().map(|l| Labeled { label: line(&l.label), value: line(&l.value) }).filter(|l| !l.value.is_empty()).collect()
    };
    let address = |a: &PostalAddress| PostalAddress {
        label: line(&a.label),
        street: lines(&a.street),
        city: line(&a.city),
        region: line(&a.region),
        postal_code: line(&a.postal_code),
        country: line(&a.country),
    };
    let said = Contact {
        display_name: line(&to.display_name),
        first: line(&to.first),
        middle: line(&to.middle),
        last: line(&to.last),
        nickname: line(&to.nickname),
        company: line(&to.company),
        title: line(&to.title),
        department: line(&to.department),
        emails: labeled(&to.emails),
        phones: labeled(&to.phones),
        addresses: to.addresses.iter().map(address).filter(|a| !a.is_empty()).collect(),
        websites: to.websites.iter().map(|s| line(s)).filter(|s| !s.is_empty()).collect(),
        birthday: to.birthday,
        notes: lines(&to.notes),
        ..Contact::default()
    };
    let names: HashSet<String> = kept.categories.iter().map(|c| c.to_lowercase()).collect();
    let lost = |f: &ContactField| match f {
        ContactField::Categories => to.categories.iter().map(|c| line(c)).any(|c| !c.is_empty() && !names.contains(&c.to_lowercase())),
        f => f.differs(&said, kept),
    };
    if fields.iter().any(lost) { Err(CannotEdit) } else { Ok(()) }
}

/// `c` as it reads back from a card; refused when something of `fields` would be lost on the way.
fn as_written(c: &Contact, fields: &BTreeSet<ContactField>) -> Result<Contact, CannotEdit> {
    let want = tidy(&person(&one_card(&Contact { uid: String::new(), keys: Vec::new(), ..c.clone() }, false))?);
    let given = |list: &[Labeled]| list.iter().filter(|e| !e.value.trim().is_empty()).count();
    let streets = |c: &Contact| c.addresses.iter().map(|a| a.street.clone()).collect::<Vec<_>>();
    let lost = |f: &ContactField| match f {
        ContactField::Emails => want.emails.len() != given(&c.emails),
        // (`tel:` and no number.)
        ContactField::Phones => want.phones.len() != given(&c.phones),
        ContactField::Addresses => streets(&want) != streets(&tidy(c)),
        _ => false,
    };
    if fields.iter().any(lost) { Err(CannotEdit) } else { Ok(want) }
}

/// A card for a contact the server doesn't have yet, under `uid`: vCard 3.0, or 4.0 when the
/// address book takes nothing else. Its keys and whether it is a favourite stay here.
pub fn new_card(c: &Contact, uid: &str, v4: bool) -> Result<String, CannotEdit> {
    let all = ContactField::ALL.into_iter().collect();
    whole(c, &tidy(c), &all)?;
    as_written(c, &all)?;
    let raw = one_card(&Contact { uid: uid.to_string(), keys: Vec::new(), favorite: false, ..c.clone() }, v4);
    if raw.len() <= MAX_CARD { Ok(raw) } else { Err(CannotEdit) }
}

/// The server's card `raw` with `fields` of it as `to` has them. One it reads as already stays as
/// it is written: what is shown of it may be less than it says (a birthday without a year, a list
/// of nicknames).
pub fn edit_card(raw: &str, to: &Contact, fields: &BTreeSet<ContactField>) -> Result<String, CannotEdit> {
    // (Bytes that were no text: they would go back as this.)
    if raw.contains(char::REPLACEMENT_CHARACTER) {
        return Err(CannotEdit);
    }
    let from = person(raw)?;
    let (before, wanted) = (tidy(&from), tidy(to));
    whole(to, &wanted, fields)?;
    let fields: BTreeSet<ContactField> = fields.iter().copied().filter(|f| f.differs(&before, &wanted)).collect();
    let has = |f: ContactField| fields.contains(&f);
    // (A note longer than is kept here would lose its end.)
    if has(ContactField::Notes) && from.notes.trim().chars().count() > before.notes.chars().count() {
        return Err(CannotEdit);
    }
    // (Of the whole contact: `FN`, which a card has to have, may be its first address.)
    let want = as_written(to, &fields)?;
    let mut doc = Doc::read(raw)?;
    let name = [(ContactField::Last, &want.last), (ContactField::First, &want.first), (ContactField::Middle, &want.middle)];
    doc.name(name.map(|(f, value)| has(f).then_some(value.as_str())));
    for (field, property, value) in [
        (ContactField::DisplayName, "FN", &want.display_name),
        (ContactField::Nickname, "NICKNAME", &want.nickname),
        (ContactField::Title, "TITLE", &want.title),
    ] {
        if has(field) {
            doc.text(property, value);
        }
    }
    doc.organisation(has(ContactField::Company).then_some(want.company.as_str()), has(ContactField::Department).then_some(want.department.as_str()));
    for (field, property) in
        [(ContactField::Emails, "EMAIL"), (ContactField::Phones, "TEL"), (ContactField::Addresses, "ADR"), (ContactField::Websites, "URL")]
    {
        if has(field) {
            doc.list(property, items(&before, property).len(), items(&want, property));
        }
    }
    if has(ContactField::Birthday) {
        let day = want.birthday.map(|d| if doc.v4 { d.iso().replace('-', "") } else { d.iso() });
        doc.birthday(day.as_deref());
    }
    if has(ContactField::Notes) {
        doc.notes(&want.notes)?;
    }
    if has(ContactField::Categories) {
        doc.categories(&before.categories, &want.categories)?;
    }
    let out = doc.write(raw.contains("\r\n"));
    // Read back: what was to change did, and nothing else did.
    let after = person(&out)?;
    let expected = ContactField::merged(&want, &before, &fields);
    let same = ContactField::changed(&expected, &tidy(&after)).is_empty()
        && (&after.uid, &after.keys, after.favorite) == (&from.uid, &from.keys, from.favorite);
    if same && out.len() <= MAX_CARD { Ok(out) } else { Err(CannotEdit) }
}

/// What the server's card `raw` says that a contact here has no place for (a photo, a name's
/// suffix, a birthday without a year, a property unknown here), in no order and whatever line it is
/// on; empty when there is nothing. What a program writes of itself (`REV`, `PRODID`) is left out.
pub fn unshown(raw: &str) -> Result<String, CannotEdit> {
    let from = person(raw)?;
    let doc = Doc::read(raw)?;
    let labelled: HashSet<&str> =
        doc.rows.iter().filter(|r| ["EMAIL", "TEL", "ADR", "URL"].iter().any(|p| r.is(p))).map(Row::group).filter(|g| !g.is_empty()).collect();
    let mut once: HashSet<&str> = HashSet::new();
    let mut out: Vec<String> = Vec::new();
    for row in &doc.rows {
        let name = row.text_name();
        let shown = match name {
            "BEGIN" | "END" | "VERSION" | "PRODID" | "REV" | "UID" | "EMAIL" | "TEL" | "ADR" | "URL" | "NOTE" | "CATEGORIES" | "X-ABADR" => true,
            // (The first of these is what is shown.)
            "FN" | "NICKNAME" | "TITLE" | "ORG" => once.insert(name),
            "N" => once.insert(name) && split(&row.value(), ';', 8).iter().skip(3).all(|p| p.trim().is_empty()),
            "BDAY" => birthday(&row.value()).is_some() && once.insert(name),
            "X-ABLABEL" => labelled.contains(row.group()),
            _ => row.text.trim().is_empty(),
        };
        if !shown {
            out.push(row.text.trim().to_string());
        }
    }
    // (And what is cut short here: a long note, a 51st number.)
    if cut_short(&from) {
        out.push("more".to_string());
    }
    out.sort();
    Ok(out.join("\n"))
}

/// Whether the mailbox keeps less of `from`, read from a card, than the card says.
fn cut_short(from: &Contact) -> bool {
    whole(from, &tidy(from), &ContactField::ALL.into_iter().collect()).is_err()
}

/// What the card `raw` says that a contact here doesn't show, down to what is said of an entry that
/// is shown (which number is the preferred one): [`unshown`] and that. To tell whether somebody
/// changed a card, not whether anything of it that matters would be lost: nearly every card has some.
pub fn details(raw: &str) -> Result<String, CannotEdit> {
    let mut out = vec![unshown(raw)?];
    let cut = cut_short(&person(raw)?);
    for row in Doc::read(raw)?.rows {
        let Some(line) = row.line.as_ref() else { continue };
        if line.name == "X-ABADR" {
            out.push(row.text.trim().to_string());
        }
        if !["FN", "N", "NICKNAME", "TITLE", "ORG", "BDAY", "EMAIL", "TEL", "ADR", "URL", "NOTE", "CATEGORIES"].contains(&line.name.as_str()) {
            continue;
        }
        // (How the value is written, and what says nothing: servers write those their own way. Every
        // label counts: one is shown, a second or one that the group's label hides isn't.)
        let types = line.types().into_iter().filter(|t| !matches!(t.as_str(), "INTERNET" | "VOICE"));
        let others = line.params.iter().filter(|p| !["TYPE", "ENCODING", "CHARSET", "VALUE"].contains(&p.name.as_str()));
        let mut said: Vec<String> = types.chain(others.map(|p| format!("{}={}", p.name, p.values.join(",")))).collect();
        // (3.0 and 4.0 say this in two ways.)
        said.iter_mut().filter(|s| *s == "PREF=1").for_each(|s| *s = "PREF".to_string());
        // (Of a card that is cut short here, all of it: what is past that isn't shown.)
        if !said.is_empty() || cut {
            said.sort();
            out.push(format!("{};{}:{}", line.name, said.join(";"), multi(&unescape(&row.value()))));
        }
    }
    out.sort();
    Ok(out.join("\n"))
}

/// Whether the card `raw` is a vCard 4.0, as the editor reads it.
pub fn is_v4(raw: &str) -> bool {
    Doc::read(raw).is_ok_and(|doc| doc.v4)
}

/// An entry of one of a card's lists.
#[derive(Clone, Debug, PartialEq)]
enum Item {
    Labeled(Labeled),
    Address(PostalAddress),
    Site(String),
}

impl Item {
    fn label(&self) -> &str {
        match self {
            Item::Labeled(l) => &l.label,
            Item::Address(a) => &a.label,
            Item::Site(_) => "",
        }
    }

    fn set_label(&mut self, label: &str) {
        match self {
            Item::Labeled(l) => l.label = label.to_string(),
            Item::Address(a) => a.label = label.to_string(),
            Item::Site(_) => {}
        }
    }

    fn text(&self) -> String {
        match self {
            Item::Labeled(l) => l.value.clone(),
            Item::Address(a) => [&a.street, &a.city, &a.region, &a.postal_code, &a.country].map(String::as_str).join(" "),
            Item::Site(s) => s.clone(),
        }
    }

    /// How much this, an entry there was, looks like `new`: whether half of it or more is the same
    /// from its start and its end, whether its label is, and how many characters are.
    fn likeness(&self, new: &Item) -> (bool, bool, usize) {
        let (old, new_text): (Vec<char>, Vec<char>) = (self.text().chars().collect(), new.text().chars().collect());
        let (short, long) = (old.len().min(new_text.len()), old.len().max(new_text.len()));
        let start = old.iter().zip(&new_text).take_while(|(a, b)| a == b).count();
        let end = old.iter().rev().zip(new_text.iter().rev()).take(short - start).take_while(|(a, b)| a == b).count();
        let same = start + end;
        (same > 0 && same * 2 >= long, self.label() == new.label(), same)
    }

    /// The same but for its label.
    fn same_value(&self, other: &Item) -> bool {
        match (self, other) {
            (Item::Labeled(a), Item::Labeled(b)) => a.value == b.value,
            (Item::Address(a), Item::Address(b)) => PostalAddress { label: b.label.clone(), ..a.clone() } == *b,
            (a, b) => a == b,
        }
    }
}

/// The entries `property` gives a contact.
fn items(c: &Contact, property: &str) -> Vec<Item> {
    match property {
        "EMAIL" => c.emails.iter().cloned().map(Item::Labeled).collect(),
        "TEL" => c.phones.iter().cloned().map(Item::Labeled).collect(),
        "ADR" => c.addresses.iter().cloned().map(Item::Address).collect(),
        _ => c.websites.iter().cloned().map(Item::Site).collect(),
    }
}

/// The `TYPE` that says `label` for `property`, if one does.
fn type_of(property: &str, label: &str) -> Option<&'static str> {
    if property == "TEL" { phone_type(label) } else { place_type(label) }
}

/// Whether a `TYPE` says what a label of `property` says.
fn is_label_type(property: &str, kind: &str) -> bool {
    let kind = kind.trim().trim_matches('"').to_ascii_uppercase();
    matches!(kind.as_str(), "WORK" | "HOME" | "OTHER")
        || (property == "TEL" && matches!(kind.as_str(), "CELL" | "MOBILE" | "IPHONE" | "FAX" | "PAGER"))
}

/// A site as a value: an address is not text, so its commas stay as they are.
fn site(value: &str) -> String {
    if value.contains('\\') { escape(value) } else { single(value) }
}

/// Of each entry wanted, which of the entries there `were` it was: the same one, else the same but
/// for its label; else one that stood between the same two others, in the same order, the one most
/// like it, when it looks like it or has its label. Where more of those went than came, the place
/// says nothing: then only one that looks like it, or alone has its label. None for a new one: it never gets what the card says of another
/// entry (that it is the preferred one).
fn matched(were: &[&Item], want: &[Item]) -> Vec<Option<usize>> {
    let mut from: Vec<Option<usize>> = vec![None; want.len()];
    let mut used: HashSet<usize> = HashSet::new();
    for same in [|old: &Item, new: &Item| old == new, |old: &Item, new: &Item| old.same_value(new)] {
        for (new, from) in want.iter().zip(&mut from).filter(|(_, f)| f.is_none()) {
            if let Some((k, _)) = were.iter().enumerate().find(|(k, old)| !used.contains(k) && same(old, new)) {
                used.insert(k);
                *from = Some(k);
            }
        }
    }
    let known = from.clone();
    // What stands between the known ones around entry `j`.
    let between = |from: &[Option<usize>], j: usize| {
        let after = from.iter().take(j).flatten().max().map_or(0, |k| k + 1);
        after..from.iter().skip(j).flatten().min().copied().unwrap_or(were.len())
    };
    for (j, new) in want.iter().enumerate().filter(|(j, _)| known.get(*j).is_some_and(Option::is_none)) {
        let around = between(&known, j);
        let mates: Vec<&Item> =
            want.iter().zip(&known).enumerate().filter(|(i, (_, f))| f.is_none() && between(&known, *i) == around).map(|(_, (w, _))| w).collect();
        let free = |range: std::ops::Range<usize>| range.filter(|k| !used.contains(k)).filter_map(|k| Some((k, *were.get(k)?))).collect::<Vec<_>>();
        let in_place = free(around.clone()).len() <= mates.len();
        let left = free(between(&from, j));
        let alone =
            left.iter().filter(|(_, old)| old.label() == new.label()).count() == 1 && mates.iter().filter(|w| w.label() == new.label()).count() == 1;
        let best = left.into_iter().map(|(k, old)| (k, old.likeness(new))).reduce(|a, b| if b.1 > a.1 { b } else { a });
        if let Some((k, (like, labelled, _))) = best
            && (like || (labelled && (in_place || alone)))
            && let Some(from) = from.get_mut(j)
        {
            used.insert(k);
            *from = Some(k);
        }
    }
    from
}

/// One content line of the card as it was written, with its folds and line break.
struct Row {
    /// What is written for it: as it came, or changed; nothing once it is removed.
    raw: String,
    /// The line unfolded.
    text: String,
    line: Option<ContentLine>,
    /// Lines that go before it.
    before: String,
    /// Lines that go after it.
    after: String,
}

impl Row {
    fn is(&self, property: &str) -> bool {
        !self.raw.is_empty() && self.line.as_ref().is_some_and(|l| l.name == property)
    }

    fn text_name(&self) -> &str {
        self.line.as_ref().map_or("", |l| l.name.as_str())
    }

    fn group(&self) -> &str {
        self.line.as_ref().map_or("", |l| l.group.as_str())
    }

    fn value(&self) -> String {
        self.line.as_ref().map(decoded).unwrap_or_default()
    }

    fn remove(&mut self) {
        self.raw.clear();
    }

    fn head(&self) -> Head {
        Head::of(&self.text)
    }

    /// The line with another value: its parameters stay but for those that said how the old value
    /// was written, and those named in `stale`.
    fn set(&mut self, value: &str, stale: &[&str]) {
        let mut head = self.head();
        head.drop(&["ENCODING", "CHARSET", "VALUE"]);
        head.drop(stale);
        self.raw = head.line(value);
    }
}

/// A line's name and parameters as they were written.
struct Head {
    /// `item1.EMAIL`.
    name: String,
    params: Vec<String>,
    /// The value, as written.
    value: String,
}

impl Head {
    fn of(text: &str) -> Head {
        let (mut quoted, mut from, mut parts) = (false, 0usize, Vec::new());
        for (i, c) in text.char_indices() {
            match c {
                '"' => quoted = !quoted,
                ';' | ':' if !quoted => {
                    parts.push(text.get(from..i).unwrap_or_default().to_string());
                    from = i.saturating_add(1);
                    if c == ':' {
                        break;
                    }
                }
                _ => {}
            }
        }
        let value = text.get(from..).unwrap_or_default().to_string();
        let name = if parts.is_empty() { String::new() } else { parts.remove(0) };
        Head { name, params: parts, value }
    }

    fn key(param: &str) -> Option<String> {
        param.split_once('=').map(|(name, _)| name.trim().to_ascii_uppercase())
    }

    fn drop(&mut self, names: &[&str]) {
        self.params.retain(|p| !Head::key(p).is_some_and(|key| names.contains(&key.as_str())));
    }

    /// Take out the types that say a label of `property`.
    fn drop_label_types(&mut self, property: &str) {
        let params = std::mem::take(&mut self.params);
        self.params = params
            .into_iter()
            .filter_map(|p| match Head::key(&p).as_deref() {
                Some("TYPE") => {
                    let value = p.split_once('=').map(|(_, v)| v).unwrap_or_default().replace('"', "");
                    let left: Vec<&str> = value.split(',').filter(|t| !t.trim().is_empty() && !is_label_type(property, t)).collect();
                    if left.len() == value.split(',').count() {
                        Some(p)
                    } else if left.is_empty() {
                        None
                    } else {
                        Some(format!("TYPE={}", left.join(",")))
                    }
                }
                Some(_) => Some(p),
                // (A bare type, as 2.1 cards have.)
                None => (!is_label_type(property, &p)).then_some(p),
            })
            .collect();
    }

    /// `group` before the name, or none.
    fn regroup(&mut self, group: &str) {
        let name = self.name.rsplit_once('.').map_or(self.name.as_str(), |(_, name)| name).to_string();
        self.name = if group.is_empty() { name } else { format!("{group}.{name}") };
    }

    fn line(&self, value: &str) -> String {
        let mut out = String::new();
        let params: String = self.params.iter().map(|p| format!(";{p}")).collect();
        fold(&mut out, &format!("{}{params}:{value}", self.name));
        out
    }
}

/// A card, line by line.
struct Doc {
    rows: Vec<Row>,
    v4: bool,
    /// The highest `itemN` group so far.
    groups: u32,
}

impl Doc {
    fn read(raw: &str) -> Result<Doc, CannotEdit> {
        let text = raw.strip_prefix('\u{feff}').unwrap_or(raw);
        let mut lines = Lines::new(text);
        let (mut rows, mut at) = (Vec::new(), 0usize);
        while let Some(logical) = lines.next_line(false) {
            if rows.len() >= MAX_LINES {
                return Err(CannotEdit);
            }
            let end = text.len().saturating_sub(lines.left());
            let raw = text.get(at..end).ok_or(CannotEdit)?.to_string();
            at = end;
            rows.push(Row { raw, line: ContentLine::parse(&logical), text: logical, before: String::new(), after: String::new() });
        }
        let named = |name: &str| rows.iter().filter(|r| r.is(name)).count();
        let version = rows.iter().find(|r| r.is("VERSION")).map(|r| r.value().trim().to_string()).unwrap_or_default();
        // (A card inside the card, or another component: its properties are not this one's.)
        if version.starts_with("2.") || named("BEGIN") != 1 || named("END") != 1 {
            return Err(CannotEdit);
        }
        let number = |r: &Row| r.group().strip_prefix("item").and_then(|n| n.parse::<u32>().ok());
        let groups = rows.iter().filter_map(number).max().unwrap_or(0);
        Ok(Doc { v4: version.starts_with("4."), rows, groups })
    }

    /// The card. One whose line breaks an XML document turned into bare ones gets a vCard's own.
    fn write(&self, crlf: bool) -> String {
        let out: String = self.rows.iter().flat_map(|r| [r.before.as_str(), r.raw.as_str(), r.after.as_str()]).collect();
        if crlf { out } else { out.replace("\r\n", "\n").replace('\n', "\r\n") }
    }

    /// Puts `lines` at the end of the card.
    fn add(&mut self, lines: &str) {
        if let Some(end) = self.rows.iter_mut().find(|r| r.is("END")) {
            end.before.push_str(lines);
        }
    }

    fn add_value(&mut self, property: &str, value: &str) {
        let mut line = String::new();
        fold(&mut line, &format!("{property}:{value}"));
        self.add(&line);
    }

    /// The line of `property` that `shown` says is the one read, else the first (an empty one).
    fn find(&self, property: &str, shown: impl Fn(&Row) -> bool) -> Option<usize> {
        self.rows.iter().position(|r| r.is(property) && shown(r)).or_else(|| self.rows.iter().position(|r| r.is(property)))
    }

    fn set(&mut self, at: Option<usize>, property: &str, value: &str, stale: &[&str]) {
        match at.and_then(|at| self.rows.get_mut(at)) {
            Some(row) if value.is_empty() => row.remove(),
            Some(row) => row.set(value, stale),
            None if value.is_empty() => {}
            None => self.add_value(property, value),
        }
    }

    /// A property of one line of text, of which the first with something in it is read.
    fn text(&mut self, property: &str, value: &str) {
        let at = self.find(property, |r| !single(&unescape(&r.value())).is_empty());
        self.set(at, property, &escape(value), &[]);
    }

    /// The last, first and middle name, those given; the title and suffix stay.
    fn name(&mut self, parts: [Option<&str>; 3]) {
        if parts.iter().all(Option::is_none) {
            return;
        }
        let at = self.rows.iter().position(|r| r.is("N"));
        let value = at.and_then(|at| self.rows.get(at)).map(Row::value).unwrap_or_default();
        let mut pieces: Vec<String> = split(&value, ';', 8).into_iter().map(str::to_string).collect();
        pieces.resize(pieces.len().max(5), String::new());
        for (piece, part) in pieces.iter_mut().zip(parts) {
            if let Some(part) = part {
                *piece = escape(part);
            }
        }
        // (A name with nothing in it is still one: 3.0 wants the property.)
        self.set(at, "N", &pieces.join(";"), &["SORT-AS"]);
    }

    fn organisation(&mut self, company: Option<&str>, department: Option<&str>) {
        if company.is_none() && department.is_none() {
            return;
        }
        let at = self.find("ORG", |r| split(&r.value(), ';', 16).iter().any(|p| !component(p, ", ", false).is_empty()));
        let value = at.and_then(|at| self.rows.get(at)).map(Row::value).unwrap_or_default();
        let mut pieces: Vec<String> = split(&value, ';', 16).into_iter().map(str::to_string).collect();
        if let Some(department) = department {
            pieces.truncate(1);
            pieces.push(escape(department));
        }
        if let (Some(company), Some(first)) = (company, pieces.first_mut()) {
            *first = escape(company);
        }
        while pieces.last().is_some_and(String::is_empty) {
            pieces.pop();
        }
        self.set(at, "ORG", &pieces.join(";"), &["SORT-AS"]);
    }

    fn birthday(&mut self, day: Option<&str>) {
        // (One that can't be shown isn't what was taken away.)
        let read = |r: &Row| birthday(&r.value()).is_some();
        let at = self.find("BDAY", read).filter(|at| day.is_some() || self.rows.get(*at).is_some_and(read));
        self.set(at, "BDAY", day.unwrap_or_default(), &["X-APPLE-OMIT-YEAR", "CALSCALE"]);
    }

    /// Whether the lines `at` can become the first of them: none says something else of itself (its
    /// language, which program's it is), or has a group with other lines in it, which would then be
    /// said of the others, or be lost.
    fn joins(&self, at: &[usize]) -> Result<(), CannotEdit> {
        let said = |i: &usize| {
            let params = self.rows.get(*i).and_then(|r| r.line.as_ref()).map(|l| l.params.as_slice()).unwrap_or_default();
            let own = params.iter().filter(|p| !["ENCODING", "CHARSET", "VALUE"].contains(&p.name.as_str()));
            let mut own: Vec<String> = own.map(|p| format!("{}={}", p.name, p.values.join(","))).collect();
            own.sort();
            let group = self.rows.get(*i).map(Row::group).unwrap_or_default();
            let others = !group.is_empty() && self.rows.iter().enumerate().any(|(k, r)| k != *i && r.group() == group);
            (own, if others { group } else { "" })
        };
        if at.windows(2).any(|two| two.first().map(said) != two.last().map(said)) { Err(CannotEdit) } else { Ok(()) }
    }

    /// The note, which is every `NOTE` of the card: written into the first.
    fn notes(&mut self, notes: &str) -> Result<(), CannotEdit> {
        let at: Vec<usize> = (0..self.rows.len()).filter(|i| self.rows.get(*i).is_some_and(|r| r.is("NOTE"))).collect();
        if !notes.is_empty() {
            self.joins(&at)?;
        }
        self.set(at.first().copied(), "NOTE", &escape(notes), &[]);
        for i in at.into_iter().skip(1) {
            self.set(Some(i), "NOTE", "", &[]);
        }
        Ok(())
    }

    /// The categories, which are those of every `CATEGORIES` of the card: written into the first.
    /// One that isn't shown here (past what is kept) stays.
    fn categories(&mut self, shown: &[String], want: &[String]) -> Result<(), CannotEdit> {
        let at: Vec<usize> = (0..self.rows.len()).filter(|i| self.rows.get(*i).is_some_and(|r| r.is("CATEGORIES"))).collect();
        let written: Vec<String> = at.iter().filter_map(|i| self.rows.get(*i)).map(Row::value).collect();
        let pieces: Vec<(&str, String)> =
            written.iter().flat_map(|v| split(v, ',', usize::MAX)).map(|p| (p, single(&unescape(p)))).filter(|(_, name)| !name.is_empty()).collect();
        let mut as_written: HashMap<&str, &str> = HashMap::new();
        for (piece, name) in &pieces {
            as_written.entry(name).or_insert(piece);
        }
        let shown: HashSet<String> = shown.iter().map(|s| s.to_lowercase()).collect();
        let mut all: Vec<String> = want.iter().map(|w| as_written.get(w.as_str()).map_or_else(|| escape(w), |p| p.to_string())).collect();
        all.extend(pieces.iter().filter(|(_, name)| !shown.contains(&name.to_lowercase())).map(|(p, _)| p.to_string()));
        if !all.is_empty() {
            self.joins(&at)?;
        }
        self.set(at.first().copied(), "CATEGORIES", &all.join(","), &[]);
        for i in at.into_iter().skip(1) {
            self.set(Some(i), "CATEGORIES", "", &[]);
        }
        Ok(())
    }

    /// The line that gives a label to `group`.
    fn label_row(&self, group: &str) -> Option<usize> {
        if group.is_empty() { None } else { self.rows.iter().position(|r| r.is("X-ABLABEL") && r.group() == group) }
    }

    /// What each line of `property` gives a contact, as it is kept here, with where it is; a line
    /// that gives nothing is left out. (A label is read once, however many lines go by it.)
    fn items(&self, property: &str) -> Vec<(usize, Item)> {
        let read = |lines: String| crate::parse(&format!("BEGIN:VCARD\r\nVERSION:3.0\r\nFN:x\r\n{lines}\r\nEND:VCARD\r\n")).pop().map(|c| tidy(&c));
        let mut labels: HashMap<&str, String> = HashMap::new();
        for r in self.rows.iter().filter(|r| r.is("X-ABLABEL") && !r.group().is_empty()) {
            if !labels.contains_key(r.group()) {
                let label = read(format!("{}.TEL:1\r\n{}", r.group(), r.text)).and_then(|mut c| c.phones.pop()).map(|l| l.label);
                labels.insert(r.group(), label.unwrap_or_default());
            }
        }
        let one = |r: &Row| {
            let mut item = items(&read(r.text.clone())?, property).pop()?;
            if let Some(label) = labels.get(r.group()) {
                item.set_label(label);
            }
            Some(item)
        };
        self.rows.iter().enumerate().filter(|(_, r)| r.is(property)).filter_map(|(at, r)| Some((at, one(r)?))).collect()
    }

    /// Whether another property than the one at `at` goes by its group's label too. (One unknown
    /// here may: `X-ABRELATEDNAMES` has one.)
    fn shared(&self, at: usize, group: &str) -> bool {
        self.rows.iter().enumerate().any(|(i, r)| i != at && !r.raw.is_empty() && r.group() == group && !OF_A_GROUP.contains(&r.text_name()))
    }

    /// A list of the card: the first `shown` lines that give an entry are its entries here, the
    /// rest of the property's lines stay as they are. Each entry wanted keeps the line it was read
    /// from ([`matched`]), or gets one of its own. The others go, with their group's own labels.
    fn list(&mut self, property: &str, shown: usize, want: Vec<Item>) {
        let mut slots = self.items(property);
        slots.truncate(shown);
        let from = matched(&slots.iter().map(|(_, item)| item).collect::<Vec<_>>(), &want);
        let used: HashSet<usize> = from.iter().flatten().copied().collect();
        for (k, (at, _)) in slots.iter().enumerate() {
            if !used.contains(&k) {
                self.drop_labels(*at);
            }
        }
        let lines: Vec<String> = want
            .iter()
            .zip(&from)
            .map(|(item, from)| match from.and_then(|k| slots.get(k)) {
                Some((at, old)) => self.changed(*at, property, old, item),
                None => self.fresh(property, item),
            })
            .collect();
        let mut lines = lines.into_iter();
        for (at, _) in &slots {
            if let Some(row) = self.rows.get_mut(*at) {
                row.raw = lines.next().unwrap_or_default();
            }
        }
        let rest: String = lines.collect();
        match slots.last().and_then(|(at, _)| self.rows.get_mut(*at)) {
            Some(last) => last.after.push_str(&rest),
            None => self.add(&rest),
        }
    }

    /// The labels of the group of the line at `at`, which goes: they say nothing without it.
    fn drop_labels(&mut self, at: usize) {
        let group = self.rows.get(at).map(|r| r.group().to_string()).unwrap_or_default();
        if group.is_empty() || self.shared(at, &group) {
            return;
        }
        for row in self.rows.iter_mut().filter(|r| r.group() == group && OF_A_GROUP.contains(&r.text_name())) {
            row.remove();
        }
    }

    /// A new line for `item`.
    fn fresh(&mut self, property: &str, item: &Item) -> String {
        let mut out = String::new();
        let value = match item {
            Item::Labeled(l) => escape(&l.value),
            Item::Address(a) => {
                let parts = [&a.city, &a.region, &a.postal_code, &a.country].map(|p| escape(&single(p)));
                format!(";;{};{}", escape(multi(&a.street).trim()), parts.join(";"))
            }
            Item::Site(s) => site(s),
        };
        let kind = (property == "EMAIL" && !self.v4).then_some("INTERNET");
        labeled(&mut out, &mut self.groups, property, kind, type_of(property, item.label()), item.label(), &value);
        out
    }

    /// The line at `at`, which gives `old`, so that it gives `new`.
    fn changed(&mut self, at: usize, property: &str, old: &Item, new: &Item) -> String {
        let Some(row) = self.rows.get(at) else { return String::new() };
        if old == new {
            return row.raw.clone();
        }
        let (mut head, group) = (row.head(), row.group().to_string());
        let mut value = head.value.clone();
        if !old.same_value(new) {
            let written = row.value();
            head.drop(&["ENCODING", "CHARSET", "VALUE"]);
            value = match (old, new) {
                (Item::Address(old), Item::Address(new)) => {
                    head.drop(&["LABEL", "GEO", "TZ"]);
                    let mut pieces: Vec<String> = split(&written, ';', 8).into_iter().map(str::to_string).collect();
                    pieces.resize(pieces.len().max(7), String::new());
                    let changes =
                        [(&old.city, &new.city), (&old.region, &new.region), (&old.postal_code, &new.postal_code), (&old.country, &new.country)];
                    for (piece, (_, new)) in pieces.iter_mut().skip(3).zip(changes).filter(|(_, (old, new))| old != new) {
                        *piece = escape(&single(new));
                    }
                    if old.street != new.street {
                        let street = [String::new(), String::new(), escape(multi(&new.street).trim())];
                        for (piece, street) in pieces.iter_mut().zip(street) {
                            *piece = street;
                        }
                    }
                    pieces.join(";")
                }
                (_, Item::Labeled(new)) => escape(&new.value),
                (_, Item::Site(new)) => site(new),
                _ => return String::new(),
            };
        }
        let mut label_line = String::new();
        if old.label() != new.label() {
            let known = type_of(property, new.label());
            let custom = if known.is_some() { "" } else { new.label() };
            head.drop_label_types(property);
            if let Some(known) = known {
                head.params.push(format!("TYPE={}", if self.v4 { known.to_lowercase() } else { known.to_string() }));
            }
            let labelled = self.label_row(&group);
            let apart = !group.is_empty() && !self.shared(at, &group);
            match labelled {
                Some(i) if apart && custom.is_empty() => self.set(Some(i), "", "", &[]),
                Some(i) if apart => self.set(Some(i), "", &escape(custom), &[]),
                // (The label is another line's too, or there is none.)
                _ => {
                    if labelled.is_some() {
                        head.regroup("");
                    }
                    if !custom.is_empty() {
                        if labelled.is_some() || !apart {
                            self.groups = self.groups.saturating_add(1);
                            head.regroup(&format!("item{}", self.groups));
                        }
                        let group = head.name.rsplit_once('.').map(|(g, _)| g.to_string()).unwrap_or_default();
                        fold(&mut label_line, &format!("{group}.X-ABLabel:{}", escape(custom)));
                    }
                }
            }
        }
        head.line(&value) + &label_line
    }
}

#[cfg(test)]
#[path = "edit_tests.rs"]
mod edit_tests;
