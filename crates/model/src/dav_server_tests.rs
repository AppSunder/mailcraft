// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
use super::*;
use crate::{Account, AccountKind};

fn server() -> DavServer {
    DavServer {
        calendar_homes: vec!["https://dav.example.org/cal/ada/".into()],
        contact_homes: vec!["https://dav.example.org/card/ada/".into()],
        username: "ada".into(),
        trusted: "ab".repeat(32),
        separate_password: true,
        collections: vec![DavCollectionState {
            href: "https://dav.example.org/cal/ada/work/".into(),
            name: "Work".into(),
            color: Some(Rgb(1, 2, 3)),
            components: vec!["VEVENT".into()],
            sync_token: "TOKEN-1".into(),
            ctag: "CTAG-1".into(),
            ..Default::default()
        }],
        other: Default::default(),
    }
}

#[test]
fn https_homes_may_be_used() {
    for good in ["https://dav.example.org/cal/", "HTTPS://Dav.Example.org:8443/cal/", "http://localhost:8080/dav/", "https://example.org"] {
        assert_eq!(DavServer::check_home(good), Ok(()), "{good}");
    }
}

#[test]
fn other_homes_are_refused() {
    for bad in [
        "",
        "http://dav.example.org/cal/",
        "ftp://dav.example.org/",
        "https://user:pw@dav.example.org/cal/",
        "https://dav.example.org/a b",
        "https://dav.example.org\\x",
        "https:///cal",
        "https://dav.example.org:0/",
        "https://dav.example.org/\u{0}",
        "https://outlook.office365.com/dav/",
        "https://calendar.hotmail.com/",
        "https://apidata.googleusercontent.com/caldav/v2/",
        "https://www.googleapis.com/carddav/v1/",
    ] {
        assert!(DavServer::check_home(bad).is_err(), "{bad:?}");
    }
    assert!(DavServer::check_home(&format!("https://example.org/{}", "a".repeat(3000))).is_err());
    // A name that only looks like Microsoft's or Google's is somebody else's.
    for ok in ["https://evil-google.com/dav/", "https://outlook.abc.com/dav/", "https://notgmail.com/"] {
        assert!(DavServer::check_home(ok).is_ok(), "{ok}");
    }
}

#[test]
fn the_settings_are_checked_as_text() {
    assert_eq!(server().problem(), None);
    assert_eq!(DavServer::default().problem().map(|p| p.0), Some("homes"));
    let many = DavServer { calendar_homes: (0..9).map(|n| format!("https://dav.example.org/{n}/")).collect(), ..server() };
    assert_eq!(many.problem().map(|p| p.0), Some("homes"));
    assert_eq!(DavServer { contact_homes: vec!["http://dav.example.org/".into()], ..server() }.problem().map(|p| p.0), Some("homes"));
    assert_eq!(DavServer { username: "ada\r\nBcc: x".into(), ..server() }.problem().map(|p| p.0), Some("username"));
    assert_eq!(DavServer { trusted: "nope".into(), ..server() }.problem().map(|p| p.0), Some("trusted"));
    // Either kind of home alone will do.
    assert_eq!(DavServer { contact_homes: Vec::new(), ..server() }.problem(), None);
    assert_eq!(DavServer { calendar_homes: Vec::new(), ..server() }.problem(), None);
}

#[test]
fn a_password_belongs_to_an_origin() {
    assert_eq!(origin_of("https://Dav.Example.org/cal/").as_deref(), Some("https://dav.example.org"));
    assert_eq!(origin_of("https://dav.example.org:443/x").as_deref(), Some("https://dav.example.org"));
    assert_eq!(origin_of("https://dav.example.org:8443/x").as_deref(), Some("https://dav.example.org:8443"));
    assert_eq!(origin_of("https://dav.example.org./x").as_deref(), Some("https://dav.example.org"));
    assert_eq!(origin_of("http://localhost:8080/x").as_deref(), Some("http://localhost:8080"));
    assert_eq!(origin_of("http://[::1]:8080/x").as_deref(), Some("http://[::1]:8080"));
    // Another host, port or scheme is another origin; a lookalike is not the same one.
    assert_ne!(origin_of("https://dav.example.org/"), origin_of("https://dav.example.org:444/"));
    assert_ne!(origin_of("https://dav.example.org/"), origin_of("https://dav.example.org.evil.example/"));
    assert_eq!(origin_of("https://user@dav.example.org/"), None);
    assert_eq!(origin_of("not an address"), None);
}

#[test]
fn origins_are_listed_once_each_homes_and_collections_alike() {
    let mut s = server();
    s.collections.push(DavCollectionState { href: "https://p12-caldav.example.net/ada/home/".into(), ..Default::default() });
    s.collections.push(DavCollectionState { href: "https://p12-caldav.example.net/ada/other/".into(), ..Default::default() });
    s.collections.push(DavCollectionState { href: "https://user:pw@bad.example.net/".into(), ..Default::default() });
    assert_eq!(s.origins(), ["https://dav.example.org", "https://p12-caldav.example.net"]);
    assert_eq!(DavServer::default().origins(), Vec::<String>::new());
    assert_eq!(s.host(), Some("dav.example.org"));
}

#[test]
fn a_changed_server_is_told_from_a_changed_setting() {
    let a = server();
    let mut b = a.clone();
    b.collections.clear();
    b.separate_password = false;
    assert!(!a.is_another_server(&b), "a password flag and the state are not the server");
    for other in [
        DavServer { calendar_homes: vec!["https://dav2.example.org/cal/".into()], ..server() },
        DavServer { contact_homes: Vec::new(), ..server() },
        DavServer { username: "grace".into(), ..server() },
        DavServer { trusted: String::new(), ..server() },
    ] {
        assert!(a.is_another_server(&other));
    }
    assert!(a.is_another_server(&DavServer { username: " ADA ".into(), ..server() }), "case counts");
    assert!(!a.is_another_server(&DavServer { username: " ada ".into(), ..server() }));
}

#[test]
fn debug_output_shows_no_address_name_token_or_fingerprint() {
    let text = format!("{:?}", server());
    for word in ["example", "ada", "abab", "TOKEN", "CTAG", "Work", "ada@"] {
        assert!(!text.contains(word), "{word}: {text}");
    }
    let text = format!("{:?}", server().collections[0]);
    assert!(!text.contains("example") && !text.contains("TOKEN") && !text.contains("Work"), "{text}");
}

#[test]
fn an_account_keeps_its_dav_settings_in_the_mailbox_file() {
    let account = Account { id: 4, email: "ada@example.org".into(), kind: AccountKind::Imap, dav: Some(server()), ..Default::default() };
    let json = serde_json::to_string(&account).unwrap();
    assert!(json.contains(r#""dav":{"#) && json.contains("TOKEN-1") && json.contains(r#""separatePassword":true"#), "{json}");
    assert_eq!(serde_json::from_str::<Account>(&json).unwrap(), account);
    assert!(!serde_json::to_string(&Account::default()).unwrap().contains("dav"));
    // The server's state is not a secret but no password is ever among it.
    assert!(!json.to_lowercase().contains("password\":\""), "{json}");
}

#[test]
fn damaged_dav_settings_cost_only_themselves() {
    for odd in ["5", "\"https://dav.example.org\"", "[]", "null", r#"{"calendarHomes":5}"#, r#"{"trusted":[]}"#, r#"{"collections":"x"}"#] {
        let read: Account = serde_json::from_str(&format!(r#"{{"id":4,"email":"ada@example.org","kind":"imap","dav":{odd}}}"#)).unwrap();
        assert_eq!(read.kind, AccountKind::Imap, "{odd}");
        assert!(read.dav.as_ref().is_none_or(|server| server.problem().is_some()), "{odd}: {:?}", read.dav);
    }
    // One damaged collection, or home, is left out and the rest stays.
    let read: DavServer = serde_json::from_str(
        r#"{"calendarHomes":["https://dav.example.org/cal/", 7],"collections":[{"href":"https://dav.example.org/c/","syncToken":"T"}, 5, {"href":3}]}"#,
    )
    .unwrap();
    assert_eq!((read.calendar_homes.len(), read.collections.len()), (1, 1));
    assert_eq!(read.collections[0].sync_token, "T");
}

#[test]
fn what_a_later_version_wrote_is_kept_and_an_earlier_one_reads_the_file() {
    // A later version's file: the server has a field this one doesn't know. It survives a read
    // and a write.
    let text = r#"{"calendarHomes":["https://dav.example.org/cal/"],"futureThing":{"a":[1,2]},"collections":[]}"#;
    let read: DavServer = serde_json::from_str(text).unwrap();
    assert!(read.other.contains_key("futureThing"));
    let back = serde_json::to_string(&read).unwrap();
    assert!(back.contains(r#""futureThing":{"a":[1,2]}"#), "{back}");
    // A build from before `dav` read the file by ignoring it (every account field is optional):
    // the account is the same account, as a file from before has it.
    #[derive(Deserialize)]
    #[serde(default, rename_all = "camelCase")]
    struct Older {
        id: u64,
        email: String,
        kind: AccountKind,
    }
    impl Default for Older {
        fn default() -> Self {
            Older { id: 0, email: String::new(), kind: AccountKind::Local }
        }
    }
    let account = Account { id: 4, email: "ada@example.org".into(), kind: AccountKind::Imap, dav: Some(server()), ..Default::default() };
    let older: Older = serde_json::from_str(&serde_json::to_string(&account).unwrap()).unwrap();
    assert_eq!((older.id, older.email.as_str(), older.kind), (4, "ada@example.org", AccountKind::Imap));
}

#[test]
fn a_user_name_is_another_user_when_its_case_differs() {
    let a = DavServer { username: "Ada".into(), ..server() };
    assert!(a.is_another_server(&DavServer { username: "ada".into(), ..server() }));
    assert!(!a.is_another_server(&DavServer { username: " Ada ".into(), ..server() }));
}

#[test]
fn no_origin_exists_for_microsoft_or_google() {
    for address in [
        "https://outlook.office365.com/dav/",
        "https://calendar.hotmail.com/",
        "https://apidata.googleusercontent.com/caldav/v2/",
        "https://www.googleapis.com/carddav/v1/",
        "https://mail.gmail.com/",
    ] {
        assert_eq!(origin_of(address), None, "{address}");
    }
    // A file that names such a home gets no origin from it, so no password is ever held for it.
    let s = DavServer { calendar_homes: vec!["https://www.googleapis.com/x/".into()], ..server() };
    assert_eq!(s.origins(), ["https://dav.example.org"]);
    assert!(origin_of("https://evil-google.com/").is_some());
}

#[test]
fn a_collection_is_read_only_until_the_server_says_otherwise() {
    assert!(DavCollectionState::default().read_only);
    let read: DavCollectionState = serde_json::from_str(r#"{"href":"https://dav.example.org/c/"}"#).unwrap();
    assert!(read.read_only);
    let read: DavCollectionState = serde_json::from_str(r#"{"href":"https://dav.example.org/c/","readOnly":false}"#).unwrap();
    assert!(!read.read_only);
    let list: DavServer = serde_json::from_str(r#"{"collections":[{"href":"https://dav.example.org/c/"}]}"#).unwrap();
    assert!(list.collections[0].read_only);
}

#[test]
fn ipv6_hosts_are_one_origin_in_any_spelling() {
    assert_eq!(origin_of("http://[::1]:8080/x"), origin_of("http://[0:0:0:0:0:0:0:1]:8080/y"));
    assert_eq!(origin_of("http://[0:0:0:0:0:0:0:1]:8080/y").as_deref(), Some("http://[::1]:8080"));
    assert_eq!(origin_of("http://[::1]/").as_deref(), Some("http://[::1]"));
}

/// A mailbox file's account with a server of this many homes and collections, some of them
/// addresses a password must never go to.
fn hostile(n: usize) -> String {
    let mut collections: Vec<String> = (0..n).map(|i| format!(r#"{{"href":"https://h{i}.example.org/c/","syncToken":"T"}}"#)).collect();
    for bad in
        ["http://attacker.example/c/", "https://www.googleapis.com/c/", "https://outlook.office365.com/c/", "https://u:p@x.example/c/", "nonsense"]
    {
        collections.insert(0, format!(r#"{{"href":"{bad}"}}"#));
    }
    let homes: Vec<String> = (0..200).map(|i| format!(r#""https://home{i}.example.org/""#)).collect();
    format!(
        r#"{{"id":4,"email":"ada@example.org","kind":"imap","dav":{{"calendarHomes":["http://attacker.example/", {}],"contactHomes":[{}],"trusted":"nope","collections":[{}]}}}}"#,
        homes.join(","),
        homes.join(","),
        collections.join(",")
    )
}

#[test]
fn a_hostile_file_is_cut_to_the_limits_and_to_addresses_a_password_may_go_to() {
    let account: Account = serde_json::from_str(&hostile(200_000)).unwrap();
    let dav = account.dav.unwrap();
    assert_eq!((dav.calendar_homes.len(), dav.contact_homes.len(), dav.collections.len()), (8, 8, DavServer::MAX_COLLECTIONS));
    assert!(dav.calendar_homes.iter().all(|h| h.contains("home")), "{:?}", dav.calendar_homes);
    assert!(dav.collections.iter().all(|c| c.href.contains(".example.org/c/") && !c.href.contains("attacker")));
    assert_eq!(dav.trusted, "", "a pin that is no fingerprint trusts nothing");
    assert!(dav.origins().len() <= 8 + DavServer::MAX_COLLECTIONS);
    assert_eq!(dav.problem(), None);
}

#[test]
fn repair_holds_a_server_made_another_way_to_the_same_limits() {
    let mut s = server();
    s.collections = (0..500)
        .map(|i| DavCollectionState { href: format!("https://h{i}.example.org/"), sync_token: "x".repeat(2000), ..Default::default() })
        .collect();
    s.calendar_homes.push("http://attacker.example/".into());
    s.calendar_homes.push(s.calendar_homes[0].clone());
    assert!(s.repair());
    assert_eq!((s.calendar_homes.len(), s.collections.len()), (1, DavServer::MAX_COLLECTIONS));
    assert!(s.collections.iter().all(|c| c.sync_token.is_empty()));
    assert!(!s.repair(), "nothing more to put right");
    // And the mailbox's own repair does it for its accounts.
    let mut mb = crate::Mailbox::with_local_account("Ada", "ada@example.org");
    let mut big = server();
    big.collections = (0..500).map(|i| DavCollectionState { href: format!("https://h{i}.example.org/"), ..Default::default() }).collect();
    big.contact_homes.push("https://www.googleapis.com/x/".into());
    // (An account that may have such servers: one that only lives here has its dropped.)
    mb.accounts[0].kind = crate::AccountKind::Imap;
    mb.accounts[0].dav = Some(big);
    let fixed = mb.repair();
    assert!(fixed.iter().any(|f| f.contains("calendar and contacts")), "{fixed:?}");
    let dav = mb.accounts[0].dav.as_ref().unwrap();
    assert_eq!((dav.collections.len(), dav.contact_homes.len()), (DavServer::MAX_COLLECTIONS, 1));
}

#[test]
fn repair_says_so_when_only_components_were_cut() {
    let mut s = server();
    s.collections[0].components = (0..40).map(|i| format!("C{i}")).collect();
    assert!(s.repair());
    assert_eq!(s.collections[0].components.len(), 16);
    s.collections[0].components = vec!["VEVENT".into(), "X".repeat(200)];
    assert!(s.repair());
    assert_eq!(s.collections[0].components, ["VEVENT"]);
    assert!(!s.repair());
}

/// An Exchange server account's mail password never goes to a calendar or contacts server, even
/// when its settings (a file's, say) say the servers take it.
#[test]
fn an_exchange_server_accounts_mail_password_never_goes_to_its_calendar_servers() {
    let origin = "https://dav.example.org";
    let mail_password = DavServer { separate_password: false, ..server() };
    let imap = Account { id: 4, email: "ada@example.org".into(), kind: AccountKind::Imap, dav: Some(mail_password.clone()), ..Default::default() };
    assert!(imap.dav_may_use_mail_password(origin));
    assert!(!imap.dav_own_password());
    let exchange = Account { kind: AccountKind::Exchange, ..imap };
    assert!(!exchange.dav_may_use_mail_password(origin));
    assert!(exchange.dav_own_password(), "its servers always want a password of their own");
}

/// Settings dropped from an account that may have none (a file written when an account edited to
/// such a kind kept them) leave nothing pointing at them: the calendars their server gave, and the
/// events in them, stay as the mailbox's own, not as copies of a server nothing reads (#2280 review).
#[test]
fn repair_keeps_what_dropped_settings_gave_as_the_mailboxs_own() {
    const WORK: &str = "https://dav.example.org/cal/ada/work/";
    let mut mb = crate::Mailbox::with_local_account("Ada", "ada@example.org");
    let id = mb.accounts[0].id;
    mb.accounts[0].kind = AccountKind::Microsoft;
    mb.accounts[0].dav = Some(DavServer { collections: vec![DavCollectionState { href: WORK.into(), ..Default::default() }], ..server() });
    let origin = |id_text: &str| crate::Origin { account: id, id: id_text.into(), ..Default::default() };
    let calendar = mb.alloc_id();
    mb.calendars.push(crate::Calendar { id: calendar, name: "Work".into(), origin: origin(WORK), rights: crate::Rights::Read, ..Default::default() });
    let event = mb.add_event(crate::Event { title: "A".into(), calendar, origin: origin(&format!("{WORK}a.ics")), ..Default::default() }).unwrap();
    // (Microsoft's own calendar of the account is left alone.)
    let graph = mb.alloc_id();
    mb.calendars.push(crate::Calendar { id: graph, name: "Calendar".into(), origin: origin("AAMkGraph"), ..Default::default() });
    mb.event_changes.push(crate::remote::EventChange { account: id, event, remote: format!("{WORK}a.ics"), ..Default::default() });
    mb.event_changes.push(crate::remote::EventChange {
        account: id,
        kind: crate::remote::EventChangeKind::Delete,
        remote: format!("{WORK}gone.ics"),
        ..Default::default()
    });
    let deeper = crate::remote::EventChange { remote: format!("{WORK}more/gone.ics"), ..mb.event_changes[1].clone() };
    let of_a_series = crate::remote::EventChange { remote: String::new(), series: format!("{WORK}gone.ics"), ..deeper.clone() };
    mb.event_changes.extend([deeper, of_a_series]);
    // An address book its settings don't list, and Microsoft's own folder.
    let book = |remote: &str| crate::contact_sync::ContactFolder { account: id, remote: remote.into(), ..Default::default() };
    let (cards, people) =
        (mb.add_contact_folder(book("https://dav.example.org/card/ada/")).unwrap(), mb.add_contact_folder(book("AAMkPeople")).unwrap());
    let in_folder = |folder| crate::Contact { display_name: "Grace".into(), folder, ..Default::default() };
    let (kept, graphs) = (mb.add_contact(in_folder(cards)), mb.add_contact(in_folder(people)));
    mb.repair();
    assert_eq!((mb.contact(kept).unwrap().folder, mb.contact(graphs).unwrap().folder), (0, people));
    assert!(mb.contact_folders.iter().all(|f| f.id != cards) && mb.contact_folders.iter().any(|f| f.id == people));
    assert!(mb.accounts[0].dav.is_none());
    assert!(mb.event_changes.is_empty(), "nothing of it goes to a server");
    let work = mb.calendars.iter().find(|c| c.id == calendar).unwrap();
    assert!(work.origin.is_local() && work.rights == crate::Rights::default());
    assert!(mb.event(event).unwrap().origin.is_local());
    assert_eq!(mb.calendars.iter().find(|c| c.id == graph).unwrap().origin.id, "AAMkGraph");
}

/// An account's own list of categories is not the one the mailbox's own calendars use: what the
/// kept events were tagged with comes along, with its colour, and the shared list wins a name it
/// has already (#2280 review).
#[test]
fn repair_keeps_the_category_colours_of_what_dropped_settings_gave() {
    const WORK: &str = "https://dav.example.org/cal/ada/work/";
    let blue = Rgb(0, 0, 255);
    let red = Rgb(255, 0, 0);
    let build = |shared: Vec<crate::Category>| {
        let mut mb = crate::Mailbox::with_local_account("Ada", "ada@example.org");
        let id = mb.accounts[0].id;
        mb.accounts[0].kind = AccountKind::Microsoft;
        mb.accounts[0].dav = Some(DavServer { collections: vec![DavCollectionState { href: WORK.into(), ..Default::default() }], ..server() });
        mb.account_categories.insert(id, vec![crate::Category { name: "Blue team".into(), color: blue }]);
        mb.categories = shared;
        let origin = crate::Origin { account: id, id: WORK.into(), ..Default::default() };
        let calendar = mb.alloc_id();
        mb.calendars.push(crate::Calendar { id: calendar, name: "Work".into(), origin, ..Default::default() });
        let event = mb.add_event(crate::Event { title: "A".into(), calendar, categories: vec!["Blue team".into()], ..Default::default() }).unwrap();
        mb.repair();
        let colour = mb.category_color_of(mb.event_account(mb.event(event).unwrap()), "Blue team");
        (mb, colour)
    };
    let (mb, colour) = build(Vec::new());
    assert!(mb.accounts[0].dav.is_none());
    assert_eq!(colour, blue);
    let (mb, colour) = build(vec![crate::Category { name: "blue team".into(), color: red }]);
    assert_eq!(colour, red, "the shared list's colour stays");
    assert_eq!(mb.categories.len(), 1);
}

/// A JMAP account that signs in with a bearer token has no mail password to lend: the token is
/// never sent to a calendar or contacts server as one, whatever its settings (a file's, say) say.
#[test]
fn a_jmap_accounts_bearer_token_never_goes_to_its_calendar_servers() {
    let origin = "https://dav.example.org";
    let mail_password = DavServer { separate_password: false, ..server() };
    let jmap = |bearer| Account {
        id: 5,
        email: "ada@example.org".into(),
        kind: AccountKind::Jmap,
        jmap: Some(crate::JmapServer { session: "https://jmap.example.org/session".into(), bearer }),
        dav: Some(mail_password.clone()),
        ..Default::default()
    };
    // (A password the owner chose to share with the servers goes, as an IMAP account's does.)
    assert!(jmap(false).dav_may_use_mail_password(origin));
    assert!(!jmap(false).dav_own_password());
    assert!(!jmap(true).dav_may_use_mail_password(origin));
    assert!(jmap(true).dav_own_password(), "a bearer token is no password for other servers");
}

/// #2408: an account whose mail secret is a token (an OAuth sign-in, one GNOME Online Accounts
/// holds), like an Exchange server account's password, never lends it to its calendar servers.
#[test]
fn a_token_sign_in_never_goes_to_its_calendar_servers() {
    let origin = "https://dav.example.org";
    let imap = || Account {
        id: 6,
        email: "ada@example.org".into(),
        kind: AccountKind::Imap,
        dav: Some(DavServer { separate_password: false, ..server() }),
        ..Default::default()
    };
    assert!(!imap().mail_secret_never_to_dav() && imap().dav_may_use_mail_password(origin));
    let oauth = Account { oauth: Some(crate::OAuth::default()), ..imap() };
    let goa = Account { goa: Some(crate::GoaAccount { id: "x".into(), provider: "imap_smtp".into() }), ..imap() };
    for a in [oauth, goa] {
        assert!(a.mail_secret_never_to_dav() && a.dav_own_password() && !a.dav_may_use_mail_password(origin));
    }
}

/// Only what was under a home that went goes, and everything under another sign-in.
#[test]
fn what_a_change_of_the_settings_leaves() {
    let state = |href: &str, contacts: bool| crate::DavCollectionState { href: href.into(), contacts, ..Default::default() };
    let (cal, card, odd) = ("https://dav.example.org/cal/ada/work/", "https://dav.example.org/card/ada/people/", "https://dav.example.org/shared/x/");
    let was = DavServer {
        calendar_homes: vec!["https://dav.example.org/cal/ada/".into(), "https://dav.example.org/cal/team/".into()],
        contact_homes: vec!["https://dav.example.org/card/ada/".into()],
        collections: vec![state(cal, false), state(odd, false), state(card, true)],
        ..Default::default()
    };
    let now = |calendars: &[&str], contacts: &[&str]| DavServer {
        calendar_homes: calendars.iter().map(|h| h.to_string()).collect(),
        contact_homes: contacts.iter().map(|h| h.to_string()).collect(),
        ..Default::default()
    };
    let (ada, team, book) = ("https://dav.example.org/cal/ada", "https://dav.example.org/cal/team/", "https://dav.example.org/card/ada/");
    assert!(was.left_by(&now(&[team, ada], &[book])).is_empty(), "the same homes");
    assert!(was.left_by(&now(&[team, ada, "https://b.example.org/"], &[book])).is_empty(), "one more");
    assert_eq!(was.left_by(&now(&[ada], &[book])), [odd], "nothing says whose home it was in");
    assert_eq!(was.left_by(&now(&[team], &[book])), [cal, odd]);
    assert_eq!(was.left_by(&now(&["https://dav.example.org/cal/ad", team], &[book])), [cal, odd], "a home ends at a segment");
    assert_eq!(was.left_by(&now(&[ada, team], &[])), [card]);
    let over = "https://dav.example.org/card/";
    assert!(was.left_by(&now(&[ada, team], &[over])).is_empty(), "under a home that came");
    assert_eq!(was.left_by(&now(&[ada, team, over], &[])), [card], "of its own kind");
    assert_eq!(was.left_by(&DavServer { username: "eve".into(), ..now(&[ada, team], &[book]) }).len(), 3);
    assert_eq!(was.left_by(&DavServer { trusted: "ab".into(), ..now(&[ada, team], &[book]) }).len(), 3);
}

/// One home written another way is the same home: the server's name in capitals, its own port, a
/// dot after it, escapes the path doesn't need, dot segments.
#[test]
fn a_home_written_another_way_is_the_same_home() {
    let book = "https://dav.example.org/card/ada/people/";
    let was = |home: &str| DavServer {
        contact_homes: vec![home.into(), "https://cards.example.net/ada/".into()],
        collections: vec![crate::DavCollectionState { href: book.into(), contacts: true, ..Default::default() }],
        ..Default::default()
    };
    let now = |home: &str| DavServer { contact_homes: vec![home.into()], ..Default::default() };
    let ways = [
        "https://dav.example.org/card/ada/",
        "https://DAV.example.org/card/ada",
        "https://dav.example.org:443/card/ada/",
        "https://dav.example.org/card/",
        "https://dav.example.org/card/%61da/",
        "https://dav.example.org/x/../card/./ada/",
    ];
    for a in ways {
        for b in ways {
            assert!(was(a).left_by(&now(b)).is_empty(), "{a} {b}");
        }
        for other in [
            "https://dav.example.org:8443/card/ada/",
            "https://dav.example.org/Card/ada/",
            "https://cards.example.org/card/ada/",
            "https://dav.example.org/card/ada%2Fpeople/",
            "https://dav.example.org/other/?x=/../../card/ada/",
            "https://dav.example.org?x=/card/ada/",
        ] {
            assert_eq!(was(a).left_by(&now(other)), [book], "{a} {other}");
        }
    }
}

/// A query's escapes are written in several ways too, as the reader takes them: what one stands for
/// is undone only where it means the same, and dot segments and slashes are text there.
#[test]
fn a_query_written_another_way_is_the_same_query() {
    let at = |query: &str| DavServer {
        contact_homes: vec![format!("https://dav.example.org/card/{query}")],
        collections: vec![crate::DavCollectionState { href: "https://dav.example.org/card/people/".into(), contacts: true, ..Default::default() }],
        ..Default::default()
    };
    let gone = |a: &str, b: &str| !at(a).left_by(&at(b)).is_empty();
    for (a, b) in [("?x=a", "?x=%61"), ("?x=%2f", "?x=%2F"), ("?x=\"", "?x=%22"), ("?%7Ex=./a", "?~x=%2E/a")] {
        assert!(!gone(a, b) && !gone(b, a), "{a} {b}");
    }
    for (a, b) in [
        ("?x=a", "?x=b"),
        ("?x=a&y=b", "?x=a%26y=b"),
        ("?x=a", "?x%3Da"),
        ("?x=a/b", "?x=a%2Fb"),
        ("?x=a+b", "?x=a%2Bb"),
        ("?x=?", "?x=%3F"),
        ("?x=%", "?x=%25"),
        ("?x=a#b", "?x=a%23b"),
        ("?x=b/../a", "?x=a"),
        ("?x=./a", "?x=a"),
        ("?x=a/", "?x=a"),
        ("?x=%2561", "?x=%61"),
    ] {
        assert!(gone(a, b) && gone(b, a), "{a} {b}");
    }
}

/// A home can itself be the address book or calendar: it
/// stays while that home does, and when a wider home is narrowed to it.
#[test]
fn a_home_that_is_itself_a_collection_keeps_it() {
    let (people, work) = ("https://dav.example.org/ada/people/", "https://dav.example.org/ada/work/");
    for contacts in [true, false] {
        let with = |homes: &[&str]| {
            let homes: Vec<String> = homes.iter().map(|h| h.to_string()).collect();
            let collections =
                [people, work].iter().map(|href| crate::DavCollectionState { href: href.to_string(), contacts, ..Default::default() }).collect();
            if contacts {
                DavServer { contact_homes: homes, collections, ..Default::default() }
            } else {
                DavServer { calendar_homes: homes, collections, ..Default::default() }
            }
        };
        for now in [people, "https://dav.example.org/ada/people"] {
            assert_eq!(with(&[people, work]).left_by(&with(&[now])), [work], "one of two taken away");
            assert_eq!(with(&["https://dav.example.org/ada/"]).left_by(&with(&[now])), [work], "narrowed to one");
        }
        assert_eq!(with(&[people, work]).left_by(&with(&["https://dav.example.org/ada/peop"])), [people, work], "no part of a name");
    }
}

/// Without a user name the account's address signs in: another address is another place, and with
/// one it isn't.
#[test]
fn another_address_is_another_place_only_where_it_signs_in() {
    let bare = DavServer::default();
    assert!(bare.is_another_place("ada@example.org", &bare, "eve@example.org"));
    assert!(!bare.is_another_place("ada@example.org", &bare, " Ada@Example.org"));
    let named = DavServer { username: "ada".into(), ..Default::default() };
    assert!(!named.is_another_place("ada@example.org", &named, "eve@example.org"));
    assert!(named.is_another_place("ada@example.org", &bare, "ada@example.org"));
}

/// A file's settings on an account that may have none go, and its server's calendars are the mailbox's
/// own then, also one that the settings don't list.
#[test]
fn a_repair_keeps_the_calendars_of_dropped_settings_as_the_mailboxes_own() {
    let mut mailbox = crate::Mailbox::with_local_account("", "");
    let account = mailbox.accounts[0].id;
    mailbox.accounts[0].dav = Some(server());
    assert!(!mailbox.accounts[0].may_have_dav());
    for (id, name) in [(900, "work"), (901, "trips")] {
        let origin = crate::Origin { account, id: format!("https://dav.example.org/cal/ada/{name}/"), ..Default::default() };
        mailbox.calendars.push(crate::Calendar { id, name: name.into(), origin, rights: crate::Rights::Read, ..Default::default() });
    }
    mailbox.repair();
    assert!(mailbox.accounts[0].dav.is_none());
    for name in ["work", "trips"] {
        let calendar = mailbox.calendars.iter().find(|c| c.name == name).unwrap();
        assert!(calendar.origin.is_local() && calendar.can_edit(), "{name}: {calendar:?}");
    }
}
