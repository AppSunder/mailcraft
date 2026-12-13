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
use crate::text::{component, escape, single, split, unescape};
use crate::write::{labeled, one_card, phone_type, place_type};

/// Largest card given out, in bytes.
const MAX_CARD: usize = 1 << 20;
/// Most content lines of a card that is changed: a line is looked at several times, on the window's
/// thread.
const MAX_LINES: usize = 10_000;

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

/// `c` as it reads back from a card, and whether an address of it would be lost on the way.
fn as_written(c: &Contact) -> Result<Contact, CannotEdit> {
    let want = tidy(&person(&one_card(&Contact { uid: String::new(), keys: Vec::new(), ..c.clone() }, false))?);
    let given = c.emails.iter().filter(|e| !e.value.trim().is_empty()).count();
    if want.emails.len() == given { Ok(want) } else { Err(CannotEdit) }
}

/// A card for a contact the server doesn't have yet, under `uid`: vCard 3.0, or 4.0 when the
/// address book takes nothing else. Its keys and whether it is a favourite stay here.
pub fn new_card(c: &Contact, uid: &str, v4: bool) -> Result<String, CannotEdit> {
    as_written(c)?;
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
    let fields: BTreeSet<ContactField> = fields.iter().copied().filter(|f| f.differs(&before, &wanted)).collect();
    let has = |f: ContactField| fields.contains(&f);
    // (A note longer than is kept here would lose its end.)
    if has(ContactField::Notes) && from.notes.trim().chars().count() > before.notes.chars().count() {
        return Err(CannotEdit);
    }
    let want = if has(ContactField::Emails) { as_written(to)? } else { as_written(&Contact { emails: Vec::new(), ..to.clone() })? };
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
        doc.notes(&want.notes);
    }
    if has(ContactField::Categories) {
        doc.categories(&before.categories, &want.categories);
    }
    let out = doc.write(raw.contains("\r\n"));
    // Read back: what was to change did, and nothing else did.
    let after = person(&out)?;
    let expected = ContactField::merged(&want, &before, &fields);
    let same = ContactField::changed(&expected, &tidy(&after)).is_empty()
        && (&after.uid, &after.keys, after.favorite) == (&from.uid, &from.keys, from.favorite);
    if same && out.len() <= MAX_CARD { Ok(out) } else { Err(CannotEdit) }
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

    /// The note, which is every `NOTE` of the card: written into the first.
    fn notes(&mut self, notes: &str) {
        let at: Vec<usize> = (0..self.rows.len()).filter(|i| self.rows.get(*i).is_some_and(|r| r.is("NOTE"))).collect();
        self.set(at.first().copied(), "NOTE", &escape(notes), &[]);
        for i in at.into_iter().skip(1) {
            self.set(Some(i), "NOTE", "", &[]);
        }
    }

    /// The categories, which are those of every `CATEGORIES` of the card: written into the first.
    /// One that isn't shown here (past what is kept) stays.
    fn categories(&mut self, shown: &[String], want: &[String]) {
        let at: Vec<usize> = (0..self.rows.len()).filter(|i| self.rows.get(*i).is_some_and(|r| r.is("CATEGORIES"))).collect();
        let written: Vec<String> = at.iter().filter_map(|i| self.rows.get(*i)).map(Row::value).collect();
        let pieces: Vec<(&str, String)> =
            written.iter().flat_map(|v| split(v, ',', usize::MAX)).map(|p| (p, single(&unescape(p)))).filter(|(_, name)| !name.is_empty()).collect();
        let shown: HashSet<String> = shown.iter().map(|s| s.to_lowercase()).collect();
        let mut all: Vec<String> =
            want.iter().map(|w| pieces.iter().find(|(_, name)| name == w).map_or_else(|| escape(w), |(p, _)| p.to_string())).collect();
        all.extend(pieces.iter().filter(|(_, name)| !shown.contains(&name.to_lowercase())).map(|(p, _)| p.to_string()));
        self.set(at.first().copied(), "CATEGORIES", &all.join(","), &[]);
        for i in at.into_iter().skip(1) {
            self.set(Some(i), "CATEGORIES", "", &[]);
        }
    }

    /// The line that gives a label to `group`.
    fn label_row(&self, group: &str) -> Option<usize> {
        if group.is_empty() { None } else { self.rows.iter().position(|r| r.is("X-ABLABEL") && r.group() == group) }
    }

    /// What the line at `at` gives a contact, as it is kept here; none when it gives nothing.
    /// `labels` is the label line of each group.
    fn item(&self, at: usize, property: &str, labels: &HashMap<&str, usize>) -> Option<Item> {
        let row = self.rows.get(at)?;
        let label = labels.get(row.group()).and_then(|i| self.rows.get(*i)).map_or("", |r| r.text.as_str());
        let alone = crate::parse(&format!("BEGIN:VCARD\r\nVERSION:3.0\r\nFN:x\r\n{}\r\n{label}\r\nEND:VCARD\r\n", row.text)).pop()?;
        items(&tidy(&alone), property).pop()
    }

    /// Whether another property than the one at `at` goes by its group's label too.
    fn shared(&self, at: usize, group: &str) -> bool {
        self.rows.iter().enumerate().any(|(i, r)| i != at && !r.raw.is_empty() && r.group() == group && !r.text_name().starts_with("X-"))
    }

    /// A list of the card: the first `shown` lines that give an entry are its entries here, the
    /// rest of the property's lines stay as they are. Each entry wanted keeps the line it was read
    /// from: its own, else the one in its place. With fewer wanted than there were the places say
    /// nothing: then the one line left with its label, and else a line of its own, never what
    /// another line says of another entry (that it is the preferred one). The others go, with their
    /// group's own labels.
    fn list(&mut self, property: &str, shown: usize, want: Vec<Item>) {
        let mut labels: HashMap<&str, usize> = HashMap::new();
        for (i, r) in self.rows.iter().enumerate().filter(|(_, r)| r.is("X-ABLABEL") && !r.group().is_empty()) {
            labels.entry(r.group()).or_insert(i);
        }
        let slots: Vec<(usize, Item)> = (0..self.rows.len())
            .filter(|i| self.rows.get(*i).is_some_and(|r| r.is(property)))
            .filter_map(|i| self.item(i, property, &labels).map(|item| (i, item)))
            .take(shown)
            .collect();
        let mut from: Vec<Option<usize>> = vec![None; want.len()];
        let mut used: HashSet<usize> = HashSet::new();
        let fewer = want.len() < slots.len();
        for pass in 0..3 {
            for (j, item) in want.iter().enumerate() {
                if from.get(j).is_none_or(Option::is_some) {
                    continue;
                }
                let left = |label: &str| want.iter().zip(&from).filter(|(w, f)| f.is_none() && w.label() == label).count();
                let alone = pass == 2 && fewer && left(item.label()) == 1;
                let mut found = slots.iter().enumerate().filter(|(k, (_, old))| {
                    !used.contains(k)
                        && match pass {
                            0 => old == item,
                            1 => old.same_value(item),
                            _ if fewer => alone && old.label() == item.label(),
                            _ => *k == j,
                        }
                });
                let first = found.next();
                if alone && found.next().is_some() {
                    continue;
                }
                if let (Some((k, _)), Some(source)) = (first, from.get_mut(j)) {
                    used.insert(k);
                    *source = Some(k);
                }
            }
        }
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
        for row in self.rows.iter_mut().filter(|r| r.group() == group && r.text_name().starts_with("X-AB")) {
            row.remove();
        }
    }

    /// A new line for `item`.
    fn fresh(&mut self, property: &str, item: &Item) -> String {
        let mut out = String::new();
        let value = match item {
            Item::Labeled(l) => escape(&l.value),
            Item::Address(a) => {
                let parts = [&a.street, &a.city, &a.region, &a.postal_code, &a.country].map(|p| escape(&single(p)));
                format!(";;{}", parts.join(";"))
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
                        let street = [String::new(), String::new(), escape(&single(&new.street))];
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
