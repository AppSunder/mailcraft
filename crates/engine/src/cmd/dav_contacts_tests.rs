// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Contacts down from a contacts server (#209 D8): what is asked, what is taken in, and what is
//! never believed.

use mailcraft_model::{DavCalendar, DavChange, DavDownload, DavListing, DavRead, DavReadState, Id};
use serde_json::{Value, json};

use crate::Session;

const HOME: &str = "https://dav.example.org/card/ada/";
const BOOK: &str = "https://dav.example.org/card/ada/people/";

fn session() -> (Session, Id) {
    let mut s = Session::empty();
    s.dav_enabled = true;
    s.clock.offset = Some(0);
    let id = s
        .run("account.add", &json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}, "outgoing": {"host": "smtp.example.org"}}))
        .unwrap()["id"]
        .as_u64()
        .unwrap();
    s.run("account.davSet", &json!({"id": id, "contactHomes": [HOME]})).unwrap();
    (s, id)
}

/// A session whose mailbox is in a file, so that the cards are kept beside it.
fn kept_session(name: &str) -> (Session, Id, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("mailcraft-dav-contacts-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (mut s, id) = session();
    s.path = Some(dir.join("box.mailcraft"));
    (s, id, dir)
}

fn card(uid: &str, name: &str) -> String {
    format!("BEGIN:VCARD\r\nVERSION:3.0\r\nUID:{uid}\r\nFN:{name}\r\nEMAIL;TYPE=HOME:{uid}@example.org\r\nEND:VCARD\r\n")
}

fn href(name: &str) -> String {
    format!("{BOOK}{name}")
}

fn change(name: &str, etag: &str, raw: &str) -> DavChange {
    DavChange { href: href(name), etag: etag.into(), raw: Some(raw.into()), gone: false }
}

fn gone(name: &str) -> DavChange {
    DavChange { href: href(name), gone: true, ..Default::default() }
}

fn listing_of(books: &[&str], complete: bool) -> DavListing {
    let calendars = books.iter().map(|b| DavCalendar { href: (*b).into(), name: "People".into(), read_only: false, ..Default::default() }).collect();
    DavListing { calendars, complete, capped: false }
}

/// A read: with `listed`, of a whole listing of the address book; else of changes alone.
fn read(changes: Vec<DavChange>, listed: bool, complete: bool, token: &str) -> DavRead {
    let members = listed.then(|| changes.iter().filter(|c| !c.gone).map(|c| c.href.clone()).collect());
    DavRead { href: BOOK.into(), state: DavReadState::Read, complete, sync_token: token.into(), ctag: String::new(), changes, members }
}

fn download(s: &Session, id: Id, listing: Option<DavListing>, collections: Vec<DavRead>) -> DavDownload {
    let a = s.mailbox.account(id).unwrap();
    let server = a.dav.as_ref().unwrap().identity(&a.email);
    let generation = s.dav_generation.get(&id).copied().unwrap_or(0);
    DavDownload { account: id, email: "ada@example.org".into(), server, generation, contacts: true, listing, collections, ..Default::default() }
}

fn apply(s: &mut Session, id: Id, listing: Option<DavListing>, reads: Vec<DavRead>) -> Value {
    let download = download(s, id, listing, reads);
    s.run("sync.applyDav", &json!({"result": download})).unwrap()
}

fn first(s: &mut Session, id: Id) -> Value {
    let changes = vec![change("a.vcf", "\"1\"", &card("a", "Ada")), change("b.vcf", "\"2\"", &card("b", "Bea"))];
    apply(s, id, Some(listing_of(&[BOOK], true)), vec![read(changes, true, true, "tok-1")])
}

fn names(s: &Session) -> Vec<String> {
    let mut names: Vec<String> = s.mailbox.contacts.values().map(|c| c.name()).collect();
    names.sort();
    names
}

fn token(s: &Session, id: Id) -> String {
    s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections[0].sync_token.clone()
}

fn ask(s: &mut Session, v: Value) -> Value {
    let mut params = json!({"contacts": true});
    params.as_object_mut().unwrap().extend(v.as_object().unwrap().clone());
    s.run("sync.davRequest", &params).unwrap()["ask"].clone()
}

#[test]
fn it_asks_the_contacts_homes_and_tells_what_is_here() {
    let (mut s, id) = session();
    let asked = ask(&mut s, json!({}));
    assert_eq!((asked["contacts"].clone(), asked["listHomes"].clone(), asked["homes"].clone()), (json!(true), json!(true), json!([HOME])));
    assert!(ask(&mut s, json!({})).is_null(), "asked a moment ago: in a quarter of an hour");
    first(&mut s, id);
    let asked = ask(&mut s, json!({"account": id}));
    assert_eq!(asked["listHomes"], false);
    assert_eq!(asked["collections"][0]["syncToken"], "tok-1");
    assert_eq!(asked["collections"][0]["known"].as_array().unwrap().len(), 2);
    // The calendars' request is as it was: the account has no calendar home.
    assert!(s.run("sync.davRequest", &json!({})).is_err());
}

#[test]
fn address_books_are_contacts_folders_that_can_only_be_read_yet() {
    let (mut s, id) = session();
    let said = first(&mut s, id);
    assert_eq!((said["added"].clone(), said["calendars"].clone(), said["problem"].clone()), (json!(2), json!(1), json!("none")));
    assert_eq!(names(&s), ["Ada", "Bea"]);
    let folder = s.mailbox.contact_folders.iter().find(|f| f.account == id).unwrap().clone();
    assert_eq!((folder.remote.as_str(), folder.name.as_str(), folder.writable), (BOOK, "People", false));
    let ada = s.mailbox.contacts.values().find(|c| c.name() == "Ada").unwrap().clone();
    assert_eq!((ada.origin.id.as_str(), ada.origin.change_key.as_str(), ada.folder), (href("a.vcf").as_str(), "\"1\"", folder.id));
    assert_eq!(crate::cmd::people::contact_accounts(&s.mailbox), [id]);
    for (command, params) in [
        ("people.edit", json!({"id": ada.id, "company": "X"})),
        ("people.delete", json!({"id": ada.id})),
        ("people.new", json!({"firstName": "Cleo", "folder": folder.id})),
    ] {
        assert!(s.run(command, &params).is_err(), "{command}");
    }
    assert!(s.mailbox.contact_changes.is_empty());
    // One made without saying where is kept on this computer, and no folder is made up for it.
    s.run("people.new", &json!({"displayName": "Cleo"})).unwrap();
    assert_eq!(s.mailbox.contacts.values().find(|c| c.name() == "Cleo").unwrap().folder, 0);
    assert_eq!(s.mailbox.contact_folders.len(), 1);
}

#[test]
fn a_contact_goes_only_on_the_servers_word_or_a_whole_listing() {
    let (mut s, id) = session();
    first(&mut s, id);
    for complete in [false, true] {
        apply(&mut s, id, None, vec![read(vec![], false, complete, "t")]);
    }
    // A listing too long to be one, a read that failed and a card that can't be read say nothing.
    let mut long = read(vec![], true, false, "");
    long.members = Some((0..=mailcraft_model::dav_down::MAX_RESOURCES).map(|n| href(&n.to_string())).collect());
    let failed = DavRead { href: BOOK.into(), state: DavReadState::Skipped, members: Some(vec![]), ..Default::default() };
    let broken = read(vec![change("a.vcf", "\"9\"", "<html>busy</html>"), change("b.vcf", "\"9\"", "BEGIN:VCARD\r\nFN:Cut")], true, true, "t");
    for one in [long, failed, broken] {
        apply(&mut s, id, None, vec![one]);
        assert_eq!(names(&s), ["Ada", "Bea"]);
    }
    apply(&mut s, id, None, vec![read(vec![gone("b.vcf")], false, true, "t2")]);
    assert_eq!(names(&s), ["Ada"]);
    let more = apply(&mut s, id, None, vec![read(vec![change("c.vcf", "\"3\"", &card("c", "Cleo"))], true, false, "")]);
    assert_eq!((more["removed"].clone(), names(&s)), (json!(1), vec!["Cleo".to_string()]));
}

#[test]
fn a_whole_listing_that_empties_the_book_is_looked_at_again() {
    let (mut s, id) = session();
    first(&mut s, id);
    apply(&mut s, id, None, vec![read(vec![], true, true, "tok-2")]);
    assert!(names(&s).is_empty());
    assert_eq!(token(&s, id), "tok-1", "its token isn't kept");
}

#[test]
fn an_address_book_goes_only_with_a_whole_listing() {
    let (mut s, id) = session();
    first(&mut s, id);
    let outside = "https://evil.example/card/people/";
    let capped = DavListing { capped: true, ..listing_of(&[], true) };
    for listing in [listing_of(&[], false), capped, listing_of(&[outside], true)] {
        apply(&mut s, id, Some(listing), vec![]);
        assert_eq!((names(&s).len(), s.mailbox.contact_folders.len()), (2, 1));
    }
    apply(&mut s, id, Some(listing_of(&[], true)), vec![]);
    assert!(names(&s).is_empty() && s.mailbox.contact_folders.is_empty());
    assert!(s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections.is_empty());
}

#[test]
fn groups_nameless_cards_and_addresses_outside_the_book_are_passed_over() {
    let (mut s, id) = session();
    let group = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Family\r\nX-ADDRESSBOOKSERVER-KIND:group\r\nEND:VCARD\r\n";
    let nobody = "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:n\r\nNOTE:only a note\r\nEND:VCARD\r\n";
    let mut elsewhere = change("a.vcf", "\"1\"", &card("a", "Ada"));
    elsewhere.href = "https://dav.example.org/card/eve/a.vcf".into();
    let mut up = change("../../eve/a.vcf", "\"1\"", &card("a", "Ada"));
    up.href = href("../../eve/a.vcf");
    let changes = vec![change("g.vcf", "\"1\"", group), change("n.vcf", "\"1\"", nobody), elsewhere, up];
    let said = apply(&mut s, id, Some(listing_of(&[BOOK], true)), vec![read(changes, true, true, "tok-1")]);
    assert_eq!((said["added"].clone(), said["skipped"].clone()), (json!(0), json!(4)));
    // They aren't fetched again until they change: named as here under their ETag.
    let asked = ask(&mut s, json!({"account": id}));
    assert_eq!(asked["collections"][0]["known"].as_array().unwrap().len(), 2);
}

#[test]
fn a_read_made_under_earlier_settings_is_refused() {
    let (mut s, id) = session();
    let old = download(&s, id, Some(listing_of(&[BOOK], true)), vec![]);
    s.run("account.davSet", &json!({"id": id, "username": "ada"})).unwrap();
    assert!(s.run("sync.applyDav", &json!({"result": old})).is_err());
    assert!(s.mailbox.contact_folders.is_empty());
}

#[test]
fn turning_the_server_off_takes_what_it_gave_and_nothing_else() {
    let (mut s, id) = session();
    first(&mut s, id);
    s.run("people.new", &json!({"displayName": "Mine"})).unwrap();
    s.run("account.davOff", &json!({"id": id})).unwrap();
    assert_eq!(names(&s), ["Mine"]);
    assert!(s.mailbox.contact_folders.is_empty());
}

#[test]
fn an_account_whose_own_server_keeps_its_contacts_is_not_asked() {
    let (mut s, id) = session();
    s.mailbox.account_mut(id).unwrap().kind = mailcraft_model::AccountKind::Exchange;
    assert!(s.run("sync.davRequest", &json!({"contacts": true})).is_err());
}

#[test]
fn too_much_text_is_left_out_said_and_asked_for_again() {
    let (mut s, id) = session();
    // (Each card's text is capped too, so it takes many.)
    let note = "n".repeat(99_000);
    let many = mailcraft_model::dav_down::MAX_ACCOUNT_TEXT / 99_000 + 5;
    let changes: Vec<DavChange> = (0..many)
        .map(|n| change(&format!("{n}.vcf"), "\"1\"", &format!("BEGIN:VCARD\r\nVERSION:3.0\r\nFN:P{n}\r\nNOTE:{note}{note}\r\nEND:VCARD\r\n")))
        .collect();
    let said = apply(&mut s, id, Some(listing_of(&[BOOK], true)), vec![read(changes, true, true, "tok-1")]);
    assert_eq!(said["problem"], "full");
    let text: usize = s.mailbox.contacts.values().map(|c| c.notes.len()).sum();
    assert!(text <= mailcraft_model::dav_down::MAX_ACCOUNT_TEXT && s.mailbox.contacts.len() < many);
    assert_eq!(token(&s, id), "", "what found no room is asked for again");
}

#[test]
fn the_card_is_kept_as_it_came_with_its_etag_and_read_again_when_it_is_missing() {
    let (mut s, id, dir) = kept_session("kept");
    first(&mut s, id);
    let cards = dir.join("box.mailcraft.dav").join(id.to_string()).join("cards");
    crate::dav_raw::settle();
    let file = cards.join(crate::dav_raw::name_of(&href("a.vcf")));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), format!("\"1\"\n{}", card("a", "Ada")));
    std::fs::remove_file(&file).unwrap();
    let asked = ask(&mut s, json!({"account": id}));
    // The address book is listed whole, and the one card that is missing is fetched.
    assert!(asked["collections"][0]["syncToken"].is_null() || asked["collections"][0]["syncToken"] == "");
    assert_eq!(asked["collections"][0]["known"], json!([{"href": href("b.vcf"), "etag": "\"2\""}]));
    apply(&mut s, id, None, vec![read(vec![change("a.vcf", "\"1\"", &card("a", "Ada"))], false, true, "tok-2")]);
    crate::dav_raw::settle();
    assert!(file.exists());
    apply(&mut s, id, None, vec![read(vec![gone("a.vcf")], false, true, "tok-3")]);
    crate::dav_raw::settle();
    assert!(!file.exists());
    s.run("account.davOff", &json!({"id": id})).unwrap();
    crate::dav_raw::settle();
    assert!(!cards.exists());
    let _ = std::fs::remove_dir_all(dir);
}

/// What was read of the contacts server since a step stays through its undo and redo: an address
/// book listed since is read on from where it was, and nothing is read a second time.
#[test]
fn an_undo_leaves_the_address_books_and_where_their_reads_were() {
    let (mut s, id) = session();
    first(&mut s, id);
    s.run("people.new", &json!({"displayName": "Cleo"})).unwrap();
    let second = format!("{HOME}work/");
    let mut of_second = read(vec![], true, true, "tok-w");
    of_second.href = second.clone();
    apply(&mut s, id, Some(listing_of(&[BOOK, &second], true)), vec![read(vec![gone("b.vcf")], false, true, "tok-2"), of_second]);
    for step in ["edit.undo", "edit.redo"] {
        s.run(step, &json!({})).unwrap();
        let asked = ask(&mut s, json!({"account": id}));
        let mut tokens: Vec<String> =
            asked["collections"].as_array().unwrap().iter().map(|c| c["syncToken"].as_str().unwrap_or_default().to_string()).collect();
        tokens.sort();
        assert_eq!((asked["listHomes"].clone(), tokens), (json!(false), vec!["tok-2".to_string(), "tok-w".to_string()]), "{step}");
        assert!(!names(&s).contains(&"Bea".to_string()), "{step}");
    }
}

/// A run that brought all it may goes on at the next turn, though what it read was whole: the
/// address books after it weren't looked at. Each is the first in its turn.
#[test]
fn a_run_that_stopped_at_its_limits_goes_on_at_the_next_turn() {
    let (mut s, id) = session();
    let second = format!("{HOME}work/");
    ask(&mut s, json!({}));
    let mut brought =
        download(&s, id, Some(listing_of(&[BOOK, &second], true)), vec![read(vec![change("a.vcf", "\"1\"", &card("a", "Ada"))], true, true, "t")]);
    brought.problem = mailcraft_model::DavProblem::Limits;
    s.run("sync.applyDav", &json!({"result": brought})).unwrap();
    let firsts: Vec<Value> = (0..2)
        .map(|_| {
            let asked = ask(&mut s, json!({}));
            assert!(asked.is_object(), "due at once");
            s.dav_contacts.ask_again(id);
            asked["collections"][0]["href"].clone()
        })
        .collect();
    assert_ne!(firsts[0], firsts[1]);
}

/// A read by changes that got part of the way, with nothing in it that is new here, goes on at the
/// next turn too; one that got nowhere is asked for in its quarter of an hour.
#[test]
fn a_read_that_got_part_of_the_way_goes_on_though_it_brought_nothing() {
    for (token, goes_on) in [("tok-2", true), ("tok-1", false)] {
        let (mut s, id) = session();
        first(&mut s, id);
        assert!(ask(&mut s, json!({})).is_object());
        let mut brought = download(&s, id, None, vec![read(vec![], false, false, token)]);
        brought.problem = mailcraft_model::DavProblem::Limits;
        s.run("sync.applyDav", &json!({"result": brought})).unwrap();
        assert_eq!(super::dav_contacts_tests::token(&s, id), token);
        let next = ask(&mut s, json!({}));
        assert_eq!(next["collections"][0]["syncToken"] == token, goes_on, "{next}");
    }
}

/// A read that names one address more than once, on one page and on a later one: the last word
/// stands. What is there again is the contact it was, with what only this computer keeps of it.
#[test]
fn the_last_word_on_an_address_named_twice_stands() {
    let group = "BEGIN:VCARD\r\nVERSION:4.0\r\nKIND:group\r\nFN:Team\r\nEND:VCARD\r\n";
    for (changes, left) in [
        (vec![gone("a.vcf"), change("a.vcf", "\"1\"", &card("a", "Ada"))], vec!["Ada", "Bea"]),
        (vec![gone("a.vcf"), change("a.vcf", "\"3\"", &card("a", "Ada Two"))], vec!["Ada Two", "Bea"]),
        (vec![change("a.vcf", "\"3\"", &card("a", "Ada Two")), gone("a.vcf")], vec!["Bea"]),
        (vec![gone("a.vcf"), change("a.vcf", "\"3\"", group)], vec!["Bea"]),
        (
            vec![change("c.vcf", "\"1\"", &card("c", "Cleo")), gone("c.vcf"), change("c.vcf", "\"2\"", &card("c", "Cleo Two"))],
            vec!["Ada", "Bea", "Cleo Two"],
        ),
    ] {
        let (mut s, id) = session();
        first(&mut s, id);
        let ada = s.mailbox.contacts.values().find(|c| c.name() == "Ada").unwrap().id;
        s.mailbox.contact_mut(ada).unwrap().favorite = true;
        apply(&mut s, id, None, vec![read(changes, false, true, "tok-2")]);
        assert_eq!((names(&s), token(&s, id).as_str()), (left.iter().map(|n| n.to_string()).collect(), "tok-2"));
        assert_eq!(s.mailbox.contact(ada).is_some_and(|c| c.favorite), left[0].starts_with("Ada"), "{left:?}");
    }
}

/// A card the server fails with every time, beside a deletion that so comes again at every read:
/// once that has nothing new, the address book is read in its quarter of an hour. While there is
/// something new, it goes on at the next turn.
#[test]
fn a_card_that_always_fails_does_not_have_the_book_read_every_minute() {
    let (mut s, id) = session();
    first(&mut s, id);
    for (changes, goes_on) in [
        (vec![gone("b.vcf"), change("c.vcf", "\"1\"", &card("c", "Cleo"))], true),
        (vec![gone("b.vcf"), change("d.vcf", "\"1\"", &card("d", "Dana"))], true),
        (vec![gone("b.vcf")], false),
    ] {
        ask(&mut s, json!({"account": id}));
        let mut brought = download(&s, id, None, vec![read(changes, false, false, "tok-1")]);
        brought.problem = mailcraft_model::DavProblem::ServerErrors;
        s.run("sync.applyDav", &json!({"result": brought})).unwrap();
        assert_eq!(ask(&mut s, json!({})).is_object(), goes_on);
    }
    assert_eq!(names(&s), ["Ada", "Cleo", "Dana"]);
}

/// A card that gave no contact and has no ETag is read again after a day: the address book is then
/// listed, whatever its marks, or the server would only say that nothing changed.
#[test]
fn an_unreadable_card_without_an_etag_has_its_book_listed_again_after_a_day() {
    let (mut s, id) = session();
    s.clock.now = Some(1_791_993_600);
    apply(&mut s, id, Some(listing_of(&[BOOK], true)), vec![read(vec![change("x.vcf", "", "<html>busy</html>")], true, true, "tok-1")]);
    for (later, token, known) in [(60, json!("tok-1"), 1), (2 * 86_400, json!(null), 0)] {
        s.clock.now = Some(1_791_993_600 + later);
        let asked = ask(&mut s, json!({"account": id}));
        let book = &asked["collections"][0];
        let got = if book["syncToken"] == "" { json!(null) } else { book["syncToken"].clone() };
        assert_eq!((got, book["known"].as_array().map_or(0, Vec::len)), (token, known), "{asked}");
    }
}

/// Without a user name the account's address signs in to the contacts server: no step goes back past
/// another one, with what was read under it.
#[test]
fn another_address_that_signs_in_is_not_undone() {
    for (username, undone) in [("", false), ("ada", true)] {
        let (mut s, id) = session();
        s.run("account.davSet", &json!({"id": id, "username": username})).unwrap();
        s.run("account.edit", &json!({"id": id, "email": "eve@example.org"})).unwrap();
        let _ = s.run("edit.undo", &json!({}));
        assert_eq!(s.mailbox.account(id).unwrap().email == "ada@example.org", undone, "{username:?}");
    }
}

/// With as many collections as an account holds, an undo leaves every address book where its read
/// was: what makes room is a calendar the server no longer lists.
#[test]
fn an_undo_at_the_cap_drops_no_address_books_read() {
    let (mut s, id) = session();
    let most = mailcraft_model::DavServer::MAX_COLLECTIONS;
    let state = |href: String, contacts: bool| mailcraft_model::DavCollectionState { href, contacts, sync_token: "t".into(), ..Default::default() };
    let books = |n: usize| (0..n).map(|n| state(format!("{HOME}{n}/"), true)).collect::<Vec<_>>();
    let calendar = |name: &str| state(format!("https://dav.example.org/cal/ada/{name}/"), false);
    let set = |s: &mut Session, list: Vec<mailcraft_model::DavCollectionState>| {
        s.mailbox.account_mut(id).unwrap().dav.as_mut().unwrap().collections = list;
    };
    let mut then = vec![calendar("gone"), calendar("work")];
    then.extend(books(most - 2));
    set(&mut s, then);
    s.run("people.new", &json!({"displayName": "Cleo"})).unwrap();
    let mut now = vec![calendar("work")];
    now.extend(books(most - 1));
    set(&mut s, now.clone());
    s.run("edit.undo", &json!({})).unwrap();
    assert_eq!(s.mailbox.account(id).unwrap().dav.as_ref().unwrap().collections, now);
}

/// Forgetting what came from the server changes the file also when only the marks to read on from
/// were there.
#[test]
fn forgetting_only_the_marks_is_a_change_to_save() {
    let (mut s, id) = session();
    s.dirty = false;
    s.run("sync.forgetRemote", &json!({"account": id})).unwrap();
    assert!(!s.dirty, "there was nothing");
    let state = mailcraft_model::DavCollectionState { href: BOOK.into(), contacts: true, ..Default::default() };
    s.mailbox.account_mut(id).unwrap().dav.as_mut().unwrap().collections.push(state);
    s.run("sync.forgetRemote", &json!({"account": id})).unwrap();
    assert!(s.dirty);
}
