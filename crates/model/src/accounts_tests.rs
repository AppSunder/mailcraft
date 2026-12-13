// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The accounts in one place (#775): the rows of the list and the default account.

use crate::*;

/// An account at `email` of `kind`.
fn account(email: &str, kind: AccountKind) -> Account {
    Account { email: email.into(), kind, ..Default::default() }
}

/// A Microsoft account with a shared mailbox opened through it: the mailbox, the account, the
/// shared mailbox.
fn with_shared() -> (Mailbox, Id, Id) {
    let mut mb = Mailbox::default();
    let owner = mb.add_account(account("a@example.org", AccountKind::Microsoft));
    let shared = mb.add_shared_mailbox(owner, "team@example.org").unwrap();
    (mb, owner, shared)
}

/// A row is its account, and the default account is the first added wherever the owner puts it in
/// the folder pane: one row says so, and only one.
#[test]
fn one_row_is_the_default_account() {
    let mut mb = Mailbox::with_local_account("Ada Lovelace", "a@example.org");
    let a = mb.accounts[0].id;
    let b = mb.add_account(account("b@example.org", AccountKind::Microsoft));
    let shared = mb.add_shared_mailbox(b, "team@example.org").unwrap();
    let defaults = |mb: &Mailbox| mb.account_rows().iter().filter(|row| row.is_default()).map(|row| row.id).collect::<Vec<_>>();
    assert_eq!(defaults(&mb), [a]);
    mb.move_account(a, None).unwrap();
    assert_eq!(mb.account_rows().iter().map(|row| row.id).collect::<Vec<_>>(), [b, shared, a]);
    assert_eq!(defaults(&mb), [a]);
    assert!(mb.default_account_row().is_some_and(|row| row.id == a && row.is_default()));
    assert_eq!(mb.account_row(b).map(|row| (row.email.clone(), row.is_default())), Some(("b@example.org".into(), false)));
    assert!(mb.account_row(424_242).is_none());
    for row in mb.account_rows() {
        assert!(std::ptr::eq(row.account(), mb.account(row.id).unwrap()));
    }
    // Two accounts with one id, as a file may have them: the first added is the default.
    mb.accounts[1].id = a;
    assert_eq!(mb.account_rows().iter().filter(|row| row.is_default()).map(|row| row.email.clone()).collect::<Vec<_>>(), ["a@example.org"]);
    mb.accounts.clear();
    assert!(mb.default_account_row().is_none() && mb.account_rows().is_empty());
}

/// The rows are the accounts of the folder pane's list, in its order, and the default account's
/// row is the default account: after a move, with a shared mailbox whose owner is gone, and with
/// two accounts of one id.
#[test]
fn the_rows_are_the_accounts_in_order() {
    let same = |mb: &Mailbox, when: &str| {
        let (rows, accounts) = (mb.account_rows(), mb.accounts_in_order());
        assert_eq!(rows.len(), accounts.len(), "{when}");
        assert!(rows.iter().zip(&accounts).all(|(row, a)| std::ptr::eq(row.account(), *a)), "{when}");
        match (mb.default_account_row(), mb.default_account()) {
            (Some(row), Some(a)) => assert!(std::ptr::eq(row.account(), a), "{when}"),
            (row, a) => assert!(row.is_none() && a.is_none(), "{when}"),
        }
    };
    same(&Mailbox::default(), "no account");
    let (mut mb, owner, shared) = with_shared();
    let last = mb.add_account(account("b@example.org", AccountKind::Imap));
    same(&mb, "as added");
    mb.move_account(last, Some(owner)).unwrap();
    same(&mb, "moved");
    assert_eq!(mb.account_rows().iter().map(|row| row.id).collect::<Vec<_>>(), [last, owner, shared]);
    assert_eq!(mb.default_account_row().map(|row| row.id), Some(owner));
    mb.account_mut(shared).unwrap().shared_of = Some(424_242);
    same(&mb, "its owner is gone");
    mb.accounts[2].id = owner;
    same(&mb, "one id twice");
}

/// A row says what the list said when it was made: the row of an account that is no shared mailbox
/// holds the account and nothing else of the mailbox.
#[test]
fn a_row_shows_its_account_alone() {
    let (mb, owner, _) = with_shared();
    let shown = format!("{:?}", mb.account_row(owner).unwrap());
    assert!(shown.contains("a@example.org") && !shown.contains("team@example.org"), "{shown}");
}

fn signed(provider: OAuthProvider, directory: Directory) -> Option<OAuth> {
    Some(OAuth { provider, directory, ..Default::default() })
}

fn work() -> Option<OAuth> {
    signed(OAuthProvider::Microsoft, Directory::Organisation)
}

/// The checks the table and the sweep below go through, by name.
type Check = (&'static str, fn(&AccountRow<'_>) -> bool);
const CHECKS: [Check; 13] = [
    ("calendar", |a| a.can_sync_calendar()),
    ("tasks", |a| a.can_sync_tasks()),
    ("contacts", |a| a.can_sync_contacts()),
    ("favorites", |a| a.can_fetch_favorites()),
    ("working_hours", |a| a.can_fetch_working_hours()),
    ("auto_replies", |a| a.can_set_auto_replies()),
    ("free_busy", |a| a.can_see_attendees_free_busy()),
    ("rules", |a| a.can_sync_rules()),
    ("categories", |a| a.can_sync_categories()),
    ("search", |a| a.can_search_mail_on_server()),
    ("shared_calendar", |a| a.can_open_shared_calendar()),
    ("shared_mailbox", |a| a.can_open_shared_mailbox()),
    ("switch_to_graph", |a| a.can_switch_to_graph()),
];

/// What an account that signs in with Microsoft can do, whatever keeps its mail, at a work or
/// school and at home alike.
const SIGNED_IN: [&str; 6] = ["calendar", "tasks", "contacts", "favorites", "working_hours", "auto_replies"];

/// The checks that say yes of the account `id`, in the order above.
fn can(mb: &Mailbox, id: Id) -> Vec<&'static str> {
    let row = mb.account_row(id).unwrap();
    CHECKS.iter().filter(|(_, check)| check(&row)).map(|(name, _)| *name).collect()
}

/// The checks that say yes of an account of `kind` signed in with `oauth`, alone in a mailbox.
fn alone(kind: AccountKind, oauth: Option<OAuth>) -> Vec<&'static str> {
    let mut mb = Mailbox::default();
    let id = mb.add_account(Account { oauth, ..account("ada@example.org", kind) });
    can(&mb, id)
}

const KINDS: [AccountKind; 7] = [
    AccountKind::Local,
    AccountKind::Imap,
    AccountKind::Microsoft,
    AccountKind::Jmap,
    AccountKind::Exchange,
    AccountKind::Zimbra,
    AccountKind::Unknown,
];

/// What an account can do, written out: an account that signs in with Microsoft, one of this
/// computer's too, has what Microsoft keeps beside the mail, and one whose mail goes through
/// Microsoft's server what it keeps for the mail too. Only one at a work or school sees other
/// people's calendars and when they are busy. No other account can do any of it, whatever sign-in
/// a file or a command gives it.
#[test]
fn each_account_can_do_what_the_table_says() {
    let with = |more: &[&'static str]| SIGNED_IN.iter().chain(more).copied().collect::<Vec<_>>();
    assert_eq!(alone(AccountKind::Imap, work()), with(&["free_busy", "shared_calendar", "switch_to_graph"]));
    assert_eq!(alone(AccountKind::Imap, signed(OAuthProvider::Microsoft, Directory::Personal)), with(&["switch_to_graph"]));
    assert_eq!(alone(AccountKind::Microsoft, work()), with(&["free_busy", "rules", "categories", "search", "shared_calendar", "shared_mailbox"]));
    assert_eq!(alone(AccountKind::Microsoft, signed(OAuthProvider::Microsoft, Directory::Personal)), with(&["rules", "categories", "search"]));
    assert_eq!(alone(AccountKind::Local, work()), with(&["free_busy", "shared_calendar"]));
    assert_eq!(alone(AccountKind::Local, signed(OAuthProvider::Microsoft, Directory::Personal)), with(&[]));
    let nothing: [&str; 0] = [];
    for kind in KINDS {
        assert_eq!(alone(kind, None), nothing, "{kind:?} with a password");
        assert_eq!(alone(kind, signed(OAuthProvider::Google, Directory::Unknown)), nothing, "{kind:?} signed in with Google");
        if !matches!(kind, AccountKind::Local | AccountKind::Imap | AccountKind::Microsoft) {
            assert_eq!(alone(kind, work()), nothing, "{kind:?} with a Microsoft sign-in");
        }
    }
}

/// A shared mailbox is read with the sign-in of the account it is opened through: its mail is
/// searched on its server, and nothing else is its own, while that account is here and can open
/// one.
#[test]
fn a_shared_mailbox_can_do_what_its_owner_lets_it() {
    let (mut mb, owner, shared) = with_shared();
    let nothing: [&str; 0] = [];
    assert_eq!(can(&mb, shared), nothing, "its owner has no sign-in");
    mb.account_mut(owner).unwrap().oauth = work();
    assert_eq!(can(&mb, shared), ["search"]);
    // A sign-in of its own, as a file may give it, changes nothing.
    mb.account_mut(shared).unwrap().oauth = work();
    assert_eq!(can(&mb, shared), ["search"]);
    mb.account_mut(owner).unwrap().oauth = signed(OAuthProvider::Microsoft, Directory::Personal);
    assert_eq!(can(&mb, shared), nothing, "a personal account opens none");
    mb.account_mut(owner).unwrap().oauth = work();
    mb.account_mut(owner).unwrap().kind = AccountKind::Imap;
    assert_eq!(can(&mb, shared), nothing, "an IMAP account opens none");
    mb.account_mut(owner).unwrap().kind = AccountKind::Microsoft;
    mb.account_mut(shared).unwrap().email = "not an address".into();
    assert_eq!(can(&mb, shared), nothing, "it has no address to read it by");
    mb.account_mut(shared).unwrap().email = "team@example.org".into();
    mb.account_mut(shared).unwrap().shared_of = Some(424_242);
    assert_eq!(can(&mb, shared), nothing, "its owner is gone");
    mb.account_mut(shared).unwrap().shared_of = Some(shared);
    assert_eq!(can(&mb, shared), nothing, "it names itself");
}

/// A shared mailbox's calendar is kept in step once one of its calendars is ticked, while the
/// account it is opened through is here and signs in with Microsoft.
#[test]
fn a_shared_mailboxs_calendar_is_kept_once_it_is_ticked() {
    let (mut mb, owner, shared) = with_shared();
    mb.account_mut(owner).unwrap().oauth = work();
    let calendar =
        |account, visible| Calendar { name: "Team".into(), visible, origin: Origin { account, ..Default::default() }, ..Default::default() };
    let kept = |mb: &Mailbox| mb.account_row(shared).unwrap().can_sync_calendar();
    assert!(!kept(&mb));
    mb.calendars.push(calendar(owner, true));
    assert!(!kept(&mb), "its owner's calendar is not its own");
    mb.calendars.push(calendar(shared, false));
    assert!(!kept(&mb), "not ticked");
    mb.calendars.push(calendar(shared, true));
    assert!(kept(&mb));
    mb.account_mut(owner).unwrap().oauth = None;
    assert!(!kept(&mb), "nobody signs in for it");
    mb.account_mut(owner).unwrap().oauth = work();
    mb.account_mut(shared).unwrap().shared_of = Some(424_242);
    assert!(!kept(&mb), "its owner is gone");
}

/// The checks that stand for one main has say what it says, for every account the window makes: of
/// each kind, with a password or the sign-in its kind takes, one of this computer's that kept a
/// Microsoft sign-in when its servers were cleared, and a shared mailbox.
#[test]
fn the_checks_say_what_mains_say_of_an_ordinary_account() {
    let mut mb = Mailbox::default();
    for (n, kind) in KINDS.into_iter().enumerate() {
        mb.add_account(account(&format!("plain{n}@example.org"), kind));
    }
    mb.add_account(Account { oauth: work(), ..account("imap@example.org", AccountKind::Imap) });
    mb.add_account(Account { oauth: work(), ..account("here@example.org", AccountKind::Local) });
    mb.add_account(Account { oauth: signed(OAuthProvider::Google, Directory::Unknown), ..account("g@example.org", AccountKind::Imap) });
    let owner = mb.add_account(Account { oauth: work(), ..account("work@example.org", AccountKind::Microsoft) });
    mb.add_account(Account { oauth: signed(OAuthProvider::Microsoft, Directory::Personal), ..account("home@example.org", AccountKind::Microsoft) });
    mb.add_shared_mailbox(owner, "team@example.org").unwrap();
    assert_eq!(mb.account_rows().len(), 13);
    for row in mb.account_rows() {
        let a = row.account();
        // (A Microsoft account with a password is not one MailCraft adds: main's rules check asks
        // no sign-in of it.)
        let ordinary = a.kind != AccountKind::Microsoft || a.is_shared() || a.oauth.is_some();
        assert_eq!(row.can_sync_tasks(), a.keeps_tasks(), "{}", a.email);
        // (An Exchange server account's contacts are kept through its server once one that can be
        // used is set, as its calendar is: none of these has one.)
        let through_server = a.kind == AccountKind::Exchange && a.ews.is_none();
        assert_eq!(row.can_sync_contacts(), a.keeps_contacts() && !through_server, "{}", a.email);
        assert_eq!(row.can_switch_to_graph(), a.on_imap_with_microsoft(), "{}", a.email);
        if ordinary {
            assert_eq!(row.can_sync_rules(), mb.keeps_rules(a.id), "{}", a.email);
        }
    }
}

/// No two checks contradict each other, whatever a file says of an account: every kind, with each
/// sign-in, alone or as a shared mailbox of an account that can or can't open one.
#[test]
fn no_two_checks_contradict_each_other() {
    let sign_ins = [
        None,
        work(),
        signed(OAuthProvider::Microsoft, Directory::Personal),
        signed(OAuthProvider::Microsoft, Directory::Unknown),
        signed(OAuthProvider::Google, Directory::Unknown),
    ];
    let mut seen = 0;
    for kind in KINDS {
        for oauth in &sign_ins {
            for owner_kind in [None, Some(AccountKind::Microsoft), Some(AccountKind::Imap)] {
                for ticked in [false, true] {
                    let mut mb = Mailbox::default();
                    let owner = owner_kind.map(|kind| mb.add_account(Account { oauth: work(), ..account("owner@example.org", kind) }));
                    let id = mb.add_account(Account { oauth: oauth.clone(), shared_of: owner, ..account("ada@example.org", kind) });
                    mb.calendars.push(Calendar { visible: ticked, origin: Origin { account: id, ..Default::default() }, ..Default::default() });
                    let yes = can(&mb, id);
                    let has = |name: &str| yes.contains(&name);
                    let when = format!("{kind:?} {oauth:?} owner {owner_kind:?} ticked {ticked}: {yes:?}");
                    // What Microsoft keeps beside the mail goes together.
                    let beside = SIGNED_IN.iter().skip(1).filter(|name| has(name)).count();
                    assert!(beside == 0 || beside == SIGNED_IN.len() - 1, "{when}");
                    assert!(beside == 0 || has("calendar"), "{when}");
                    // What it keeps for the mail too asks for both.
                    assert_eq!(has("rules"), has("categories"), "{when}");
                    assert!(!has("rules") || (has("tasks") && has("search")), "{when}");
                    // Opening other people's asks for a sign-in, and a shared mailbox for more.
                    // Their time is seen where their calendars can be opened.
                    assert!(!has("shared_calendar") || has("tasks"), "{when}");
                    assert_eq!(has("free_busy"), has("shared_calendar"), "{when}");
                    assert!(!has("shared_mailbox") || (has("shared_calendar") && has("rules")), "{when}");
                    // Mail is on Microsoft's server, or can switch to it: never both.
                    assert!(!(has("switch_to_graph") && has("search")), "{when}");
                    assert!(!has("switch_to_graph") || has("tasks"), "{when}");
                    // A shared mailbox has nothing of its own but its mail and a ticked calendar.
                    if owner.is_some() {
                        assert!(yes.iter().all(|name| ["search", "calendar"].contains(name)), "{when}");
                        assert!(!has("calendar") || (ticked && has("search")), "{when}");
                    }
                    seen += 1;
                }
            }
        }
    }
    assert_eq!(seen, 210);
}

/// The id of [`Mailbox::suitable_account`].
fn pick<'a>(mb: &'a Mailbox, preferred: Option<Id>, check: impl Fn(&AccountRow<'a>) -> bool) -> Option<Id> {
    mb.suitable_account(preferred, check).map(|row| row.id)
}

/// The account to do something with: the preferred one when it is suitable, else the first
/// suitable one down the folder pane, and none when none is.
#[test]
fn the_suitable_account_is_the_preferred_one_or_the_first_down_the_pane() {
    let mut mb = Mailbox::with_local_account("Ada Lovelace", "archive@example.org");
    let archive = mb.accounts[0].id;
    let imap = mb.add_account(Account { oauth: work(), ..account("imap@example.org", AccountKind::Imap) });
    let work_account = mb.add_account(Account { oauth: work(), ..account("work@example.org", AccountKind::Microsoft) });
    // The one in view has no calendar: the first down the pane that has.
    assert_eq!(pick(&mb, Some(archive), AccountRow::can_sync_calendar), Some(imap));
    assert_eq!(pick(&mb, None, AccountRow::can_sync_calendar), Some(imap));
    // The one in view has: it, though it isn't the first.
    assert_eq!(pick(&mb, Some(work_account), AccountRow::can_sync_calendar), Some(work_account));
    assert_eq!(pick(&mb, Some(imap), AccountRow::can_sync_rules), Some(work_account));
    // The owner's order decides, not the order they were added in.
    mb.move_account(work_account, Some(archive)).unwrap();
    assert_eq!(pick(&mb, Some(archive), AccountRow::can_sync_calendar), Some(work_account));
    // An account that isn't here is no preference, and none suitable is none.
    assert_eq!(pick(&mb, Some(424_242), AccountRow::can_sync_rules), Some(work_account));
    assert_eq!(pick(&mb, Some(archive), AccountRow::can_switch_to_graph), Some(imap));
    assert_eq!(pick(&mb, None, |_| false), None);
    assert_eq!(mb.suitable_account(None, AccountRow::is_default).map(|row| row.id), Some(archive));
    assert_eq!(Mailbox::default().suitable_account(Some(archive), |_| true).map(|row| row.id), None);
}

fn sender(email: &str) -> SenderAddress {
    SenderAddress { email: email.into(), ..Default::default() }
}

/// An outgoing server, which an IMAP account sends its mail through.
fn smtp() -> Option<Server> {
    Some(Server { host: "smtp.example.org".into(), port: 587, security: Security::StartTls })
}

/// The row of `account`, alone in a mailbox, shown to `see`.
fn of<T>(account: Account, see: impl Fn(&AccountRow<'_>) -> T) -> T {
    let mut mb = Mailbox::default();
    let id = mb.add_account(account);
    see(&mb.account_row(id).unwrap())
}

/// What stands for a check of the kind says what the kind says, for an account that is read and
/// has what it sends with: a server keeps it, it sends its mail, and its mail kept in full can be
/// limited.
#[test]
fn the_checks_of_the_kind_say_what_the_kind_says() {
    for kind in KINDS {
        let oauth = (kind == AccountKind::Microsoft).then(work).flatten();
        let a = Account { oauth, outgoing: smtp(), ..account("ada@example.org", kind) };
        let said = of(a, |row| (row.has_server(), row.can_send_mail(), row.can_limit_offline_mail()));
        assert_eq!(said, (kind.has_server(), kind.sends_mail(), kind.has_offline_window()), "{kind:?}");
    }
    // Nobody signs in for it, or nothing sends it: its mail can't be sent.
    assert!(!of(account("ada@example.org", AccountKind::Microsoft), |row| row.can_send_mail()));
    assert!(!of(account("ada@example.org", AccountKind::Imap), |row| row.can_send_mail()), "no outgoing server");
    let (mut mb, owner, shared) = with_shared();
    assert!(!mb.account_row(shared).unwrap().can_send_mail(), "its owner has no sign-in");
    mb.account_mut(owner).unwrap().oauth = work();
    assert!(mb.account_row(shared).unwrap().can_send_mail());
    mb.account_mut(shared).unwrap().shared_of = Some(424_242);
    assert!(!mb.account_row(shared).unwrap().can_send_mail(), "its owner is gone");
    // A shared mailbox of another kind, as only a file may have one, isn't read: nor sent.
    let imap = mb.add_account(Account { outgoing: smtp(), ..account("b@example.org", AccountKind::Imap) });
    let desk = mb.add_account(Account { outgoing: smtp(), shared_of: Some(imap), ..account("desk@example.org", AccountKind::Imap) });
    assert!(mb.account_row(imap).unwrap().can_send_mail());
    assert!(!mb.account_row(desk).unwrap().can_send_mail() && mb.account_row(desk).unwrap().sign_in_account().is_none());
}

/// An online archive has no sign-in and no Outbox of its own: its account's sign-in reads it, and
/// its account sends.
#[test]
fn an_online_archive_is_read_through_its_account() {
    let mut mb = Mailbox::default();
    let owner = mb.add_account(account("ada@example.org", AccountKind::Exchange));
    let archive = mb.add_archive(owner).unwrap();
    let said = |mb: &Mailbox, id: Id| mb.account_row(id).map(|row| (row.sign_in_account().map(|a| a.id), row.can_send_mail()));
    assert_eq!(said(&mb, owner), Some((Some(owner), true)));
    assert_eq!(said(&mb, archive), Some((Some(owner), false)));
    // Its account is gone, is itself or can't have one, as only a file may say.
    let imap = mb.add_account(account("b@example.org", AccountKind::Imap));
    for nobody in [424_242, archive, imap] {
        mb.account_mut(archive).unwrap().archive_of = Some(nobody);
        assert_eq!(said(&mb, archive), Some((None, false)), "{nobody}");
    }
}

/// An account's own address is told whatever the letter case and the spaces round it, and an
/// empty one is nobody's. Its other sender addresses aren't its own, and it sends as them too.
#[test]
fn an_accounts_own_address_is_told_whatever_the_case() {
    let mut ada = account(" Ada@Example.org ", AccountKind::Imap);
    ada.sender_addresses = vec![sender("support@example.org")];
    let mut mb = Mailbox::default();
    let id = mb.add_account(ada);
    let (row, ada) = (mb.account_row(id).unwrap(), mb.account(id).unwrap());
    for address in ["ada@example.org", "ADA@EXAMPLE.ORG", "  ada@example.org\t"] {
        assert!(row.is_own_address(address) && mb.is_own_address(address) && ada.sends_as(address), "{address:?}");
    }
    for address in ["", "  ", "ada", "ada+news@example.org", "ada@example.com"] {
        assert!(!row.is_own_address(address) && !mb.is_own_address(address) && !ada.sends_as(address), "{address:?}");
    }
    assert!(!row.is_own_address("support@example.org") && ada.sends_as("Support@example.org"));
    assert!(!of(account("  ", AccountKind::Imap), |row| row.is_own_address("") || row.is_own_address("  ")));
}

/// What an account is called: by its name, and where names may be the same by its address; by the
/// other while it has none.
#[test]
fn an_account_is_called_by_its_name_or_its_address() {
    let called = |name: &str, email: &str| {
        // (Set once it is added: an account added with no name is given one.)
        let mut mb = Mailbox::default();
        let id = mb.add_account(account("ada@example.org", AccountKind::Imap));
        let a = mb.account_mut(id).unwrap();
        (a.name, a.email) = (name.into(), email.into());
        let row = mb.account_row(id).unwrap();
        (row.name_or_address().to_string(), row.address_or_name().to_string())
    };
    let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
    assert_eq!(called(" Work ", " ada@example.org "), pair("Work", "ada@example.org"));
    assert_eq!(called("  ", " ada@example.org "), pair("ada@example.org", "ada@example.org"));
    assert_eq!(called(" Work ", "  "), pair("Work", "Work"));
    assert_eq!(called("", ""), pair("", ""));
}

/// An account is read with its own sign-in, and a shared mailbox with that of the account it is
/// opened through, which is the account whose lists its mail goes by too.
#[test]
fn a_shared_mailbox_is_read_through_the_account_it_is_opened_through() {
    let (mut mb, owner, shared) = with_shared();
    mb.account_mut(owner).unwrap().oauth = work();
    let local = mb.add_account(account("", AccountKind::Local));
    let through = |mb: &Mailbox, id: Id| mb.account_row(id).unwrap().sign_in_account().map(|a| a.id);
    for (id, by) in [(owner, owner), (shared, owner), (local, local)] {
        assert_eq!(through(&mb, id), Some(by));
        assert_eq!(mb.account_row(id).unwrap().junk_owner(), by);
        assert_eq!(mb.junk_owner(id), by);
    }
    // One whose owner is gone, is itself, is another shared mailbox or keeps none: nobody's.
    let second = mb.add_shared_mailbox(owner, "desk@example.org").unwrap();
    for nobody in [424_242, shared, second, local] {
        mb.account_mut(shared).unwrap().shared_of = Some(nobody);
        assert_eq!(through(&mb, shared), None, "{nobody}");
        assert_eq!((mb.account_row(shared).unwrap().junk_owner(), mb.junk_owner(shared)), (nobody, nobody));
    }
}

/// An account goes with its online archive and the shared mailboxes opened through it when it is
/// removed, and with no other account's: what `remove_account` removes.
#[test]
fn an_account_goes_with_its_archive_and_shared_mailboxes() {
    let ids = |rows: Vec<AccountRow<'_>>| rows.iter().map(|row| row.id).collect::<Vec<_>>();
    let with = |mb: &Mailbox, id: Id| ids(mb.rows_removed_with(id));
    let sorted = |mut ids: Vec<Id>| {
        ids.sort_unstable();
        ids
    };
    let removed = |mb: &Mailbox, id: Id| {
        let mut mb = mb.clone();
        let all: Vec<Id> = mb.accounts.iter().map(|a| a.id).collect();
        mb.remove_account(id).unwrap();
        sorted(all.into_iter().filter(|id| mb.account(*id).is_none()).collect())
    };
    let (mut mb, owner, shared) = with_shared();
    let second = mb.add_shared_mailbox(owner, "desk@example.org").unwrap();
    let other = mb.add_account(Account { oauth: work(), ..account("b@example.org", AccountKind::Microsoft) });
    let theirs = mb.add_shared_mailbox(other, "sales@example.org").unwrap();
    assert_eq!(with(&mb, owner), [owner, shared, second]);
    assert_eq!(ids(mb.shared_mailbox_rows(owner)), [shared, second]);
    assert_eq!(with(&mb, other), [other, theirs]);
    assert_eq!(with(&mb, shared), [shared]);
    assert!(mb.shared_mailbox_rows(shared).is_empty() && with(&mb, 424_242).is_empty());
    // An Exchange server account goes with its online archive, first as the pane lists it, and
    // with a shared mailbox a file names it the owner of.
    let exchange = mb.add_account(account("c@example.org", AccountKind::Exchange));
    let team = mb.add_account(Account { shared_of: Some(exchange), ..account("help@example.org", AccountKind::Exchange) });
    let archive = mb.add_archive(exchange).unwrap();
    assert_eq!(with(&mb, exchange), [exchange, archive, team]);
    assert_eq!(with(&mb, archive), [archive]);
    // An account that can't be their owner any more has them all the same: they go with it.
    mb.account_mut(owner).unwrap().kind = AccountKind::Imap;
    assert_eq!(with(&mb, owner), [owner, shared, second]);
    for id in [owner, shared, other, exchange, archive] {
        assert_eq!(sorted(with(&mb, id)), removed(&mb, id), "{id}");
    }
    // Two accounts with one id, until the file is repaired: both go.
    mb.account_mut(team).unwrap().id = other;
    assert_eq!(with(&mb, other), [other, theirs, other]);
    assert_eq!(sorted(with(&mb, other)), removed(&mb, other));
}

/// The account an address is of is found down the folder pane, whatever the letter case and the
/// spaces round it. Nobody's: an empty address, and a sender address.
#[test]
fn the_account_with_an_address_is_the_first_down_the_pane() {
    let mut mb = Mailbox::default();
    let first = mb.add_account(account("ada@example.org", AccountKind::Imap));
    let second = mb.add_account(account(" ADA@example.org", AccountKind::Exchange));
    mb.add_account(account(" ", AccountKind::Local));
    let owner = mb.add_account(Account { oauth: work(), ..account("b@example.org", AccountKind::Microsoft) });
    let shared = mb.add_shared_mailbox(owner, "team@example.org").unwrap();
    mb.account_mut(first).unwrap().sender_addresses = vec![sender("support@example.org")];
    let found = |mb: &Mailbox, address: &str| mb.account_row_with_own_address(address).map(|row| row.id);
    assert_eq!(found(&mb, "\tAda@Example.org "), Some(first));
    mb.move_account(first, None).unwrap();
    assert_eq!(found(&mb, "ada@example.org"), Some(second));
    assert_eq!(found(&mb, "Team@example.org"), Some(shared));
    // An online archive has its account's address: the account is found.
    let exchange = mb.add_account(account("c@example.org", AccountKind::Exchange));
    let archive = mb.add_archive(exchange).unwrap();
    // (Kept before it, as a file may keep them.)
    let at = mb.accounts.iter().position(|a| a.id == archive).unwrap();
    let kept = mb.accounts.remove(at);
    mb.accounts.insert(0, kept);
    assert_eq!(found(&mb, "c@example.org"), Some(exchange));
    for address in ["", "  ", "support@example.org", "ada", "d@example.org"] {
        assert_eq!(found(&mb, address), None, "{address:?}");
    }
}

/// The owner's addresses are every account's, a shared mailbox's too, and the sender addresses in
/// use: each once, down the folder pane. An address is the owner's when it is one of them.
#[test]
fn the_owners_addresses_are_every_accounts() {
    let mine = |mb: &Mailbox| mb.owners_addresses().map(str::to_string).collect::<Vec<_>>();
    let (mut mb, owner, _) = with_shared();
    let imap = mb.add_account(account("b@example.org", AccountKind::Imap));
    mb.add_account(account("", AccountKind::Local));
    mb.add_account(account("new@example.org", AccountKind::Unknown));
    // (Its own address again, one twice in another case, and one with spaces round it, which only
    // a file may have and which is never used.)
    let senders = ["support@example.org", "TEAM@example.org", "b@example.org", "Support@example.org", " padded@example.org "];
    mb.account_mut(imap).unwrap().sender_addresses = senders.into_iter().map(sender).collect();
    // (A list kept for an account that doesn't use one.)
    mb.account_mut(owner).unwrap().sender_addresses = vec![sender("unused@example.org")];
    let expected = ["a@example.org", "team@example.org", "b@example.org", "support@example.org", "new@example.org"];
    assert_eq!(mine(&mb), expected);
    for address in expected {
        assert!(mb.is_owners(address) && mb.is_owners(&format!(" {} ", address.to_uppercase())), "{address}");
    }
    for address in ["", "  ", "unused@example.org", "c@example.org", "padded@example.org", " padded@example.org "] {
        assert!(!mb.is_owners(address), "{address:?}");
    }
    mb.move_account(imap, Some(owner)).unwrap();
    assert_eq!(mine(&mb), ["b@example.org", "support@example.org", "TEAM@example.org", "a@example.org", "new@example.org"]);
    // With one id for all, until the file is repaired, an account's own address is found all the same.
    let mut one_id = mb.clone();
    one_id.account_mut(imap).unwrap().sender_addresses.clear();
    one_id.accounts.iter_mut().for_each(|account| account.id = owner);
    for address in ["team@example.org", "b@example.org", "new@example.org"] {
        let found = one_id.account_row_with_own_address(address).map(|row| row.account().email.as_str());
        assert_eq!(found, Some(address));
        assert!(one_id.is_owners(address) && one_id.owners_addresses().any(|mine| mine == address), "{address}");
    }
    assert!(Mailbox::default().owners_addresses().next().is_none() && !Mailbox::default().is_owners(""));
}

/// An online archive is shown under its account, not down the folder pane as an account of its
/// own: the rows leave it out, its id still gives its row, and it is suitable only when preferred.
#[test]
fn an_online_archive_has_a_row_but_isnt_down_the_pane() {
    let mut mb = Mailbox::default();
    let owner = mb.add_account(account("ada@example.org", AccountKind::Exchange));
    let archive = mb.add_archive(owner).unwrap();
    assert_eq!(mb.account_rows().iter().map(|row| row.id).collect::<Vec<_>>(), vec![owner]);
    assert!(mb.account_row(archive).is_some_and(|row| row.is_archive()));
    assert_eq!(pick(&mb, None, |row| row.id != owner), None);
    assert_eq!(pick(&mb, Some(archive), |_| true), Some(archive));
}

/// The checks of an account at `email` of `kind`, changed by `set`, alone in a mailbox.
fn alone_with(kind: AccountKind, set: impl FnOnce(&mut Account)) -> Vec<&'static str> {
    let mut a = account("ada@example.org", kind);
    set(&mut a);
    let mut mb = Mailbox::default();
    let id = mb.add_account(a);
    can(&mb, id)
}

/// A calendar server (CalDAV) with a calendar home, and one with only a contacts home.
fn calendar_server() -> Option<DavServer> {
    Some(DavServer { calendar_homes: vec!["https://dav.example.org/calendars/ada/".into()], ..Default::default() })
}
fn contacts_server() -> Option<DavServer> {
    Some(DavServer { contact_homes: vec!["https://dav.example.org/contacts/ada/".into()], ..Default::default() })
}

/// An account's calendar is kept in step whichever server keeps it: an Exchange server account's
/// through its server (#962), and one with a calendar server through that (#209). Nothing else
/// of Microsoft's comes with either.
#[test]
fn a_calendar_is_kept_whichever_server_keeps_it() {
    let ews = || Some(EwsServer { url: "https://mail.example.org/EWS/Exchange.asmx".into(), ..Default::default() });
    assert_eq!(alone_with(AccountKind::Exchange, |a| a.ews = ews()), ["calendar", "contacts"]);
    assert!(alone_with(AccountKind::Exchange, |_| {}).is_empty(), "no server set");
    assert!(alone_with(AccountKind::Exchange, |a| a.ews = Some(EwsServer::default())).is_empty(), "a server that can't be used");
    for kind in [AccountKind::Imap, AccountKind::Jmap, AccountKind::Exchange] {
        assert_eq!(alone_with(kind, |a| a.dav = calendar_server()), ["calendar"], "{kind:?}");
        assert!(alone_with(kind, |a| a.dav = contacts_server()).is_empty(), "{kind:?}: a contacts home has no calendar");
    }
    // Settings a file gives an account that may have none are never used.
    for kind in [AccountKind::Local, AccountKind::Microsoft, AccountKind::Zimbra, AccountKind::Unknown] {
        assert!(alone_with(kind, |a| a.dav = calendar_server()).is_empty(), "{kind:?}");
    }
    // An account that signs in with Microsoft keeps it so, a calendar server or not.
    assert_eq!(alone_with(AccountKind::Imap, |a| (a.oauth, a.dav) = (work(), calendar_server())), alone(AccountKind::Imap, work()));
    // Neither a shared mailbox nor an online archive has an Exchange server of its own.
    let mut mb = Mailbox::default();
    let owner = mb.add_account(Account { ews: ews(), ..account("ada@example.org", AccountKind::Exchange) });
    let archive = mb.add_archive(owner).unwrap();
    let shared = mb.add_account(Account { ews: ews(), shared_of: Some(owner), ..account("team@example.org", AccountKind::Exchange) });
    assert_eq!(can(&mb, owner), ["calendar", "contacts"]);
    assert!(can(&mb, archive).is_empty() && can(&mb, shared).is_empty());
    mb.account_mut(archive).unwrap().ews = ews();
    assert!(can(&mb, archive).is_empty(), "an online archive is read through its account's server");
    mb.account_mut(shared).unwrap().dav = calendar_server();
    assert!(can(&mb, shared).is_empty(), "a shared mailbox follows its owner's");
}

/// A JMAP account's contacts are kept in step with its server once the server has listed an
/// address book of it; before that it has nowhere to put a contact. An address book of an account
/// of another kind isn't enough, unless it has a contacts server (CardDAV), which is the same.
#[test]
fn a_jmap_accounts_contacts_are_kept_once_it_has_an_address_book() {
    let mut mb = Mailbox::default();
    let jmap = mb.add_account(account("ada@example.org", AccountKind::Jmap));
    let other = mb.add_account(account("bea@example.org", AccountKind::Imap));
    assert!(!mb.account_row(jmap).unwrap().can_sync_contacts());
    assert!(mb.add_contact_folder(crate::contact_sync::ContactFolder { account: jmap, remote: "book-1".into(), ..Default::default() }).is_some());
    assert!(mb.account_row(jmap).unwrap().can_sync_contacts());
    assert!(mb.add_contact_folder(crate::contact_sync::ContactFolder { account: other, remote: "book-2".into(), ..Default::default() }).is_some());
    assert!(!mb.account_row(other).unwrap().can_sync_contacts());
    mb.account_mut(other).unwrap().dav = contacts_server();
    assert!(mb.account_row(other).unwrap().can_sync_contacts());
    // (An account whose own server keeps its contacts has them there alone.)
    mb.account_mut(jmap).unwrap().dav = contacts_server();
    assert!(!mb.account(jmap).unwrap().contacts_in_dav());
    assert!(alone_with(AccountKind::Imap, |a| a.dav = contacts_server()).is_empty(), "no address book yet");
}

/// An account linked through GNOME Online Accounts doesn't sign in with Microsoft here, whatever
/// its file says: GNOME keeps its sign-in, and main reads nothing of it through Microsoft (its
/// rules, a shared mailbox under it, a Graph run).
#[test]
fn an_account_gnome_signs_in_for_does_nothing_through_microsoft() {
    let goa = || Some(GoaAccount { id: "account_1".into(), provider: "ms_graph".into() });
    for kind in [AccountKind::Imap, AccountKind::Microsoft] {
        assert!(alone_with(kind, |a| (a.oauth, a.goa) = (work(), goa())).is_empty(), "{kind:?}");
    }
    let mut mb = Mailbox::default();
    let id = mb.add_account(Account { oauth: work(), goa: goa(), ..account("ada@example.org", AccountKind::Microsoft) });
    assert_eq!(mb.account_row(id).unwrap().can_sync_rules(), mb.keeps_rules(id));
    assert!(mb.add_shared_mailbox(id, "team@example.org").is_err() && !mb.account_row(id).unwrap().can_open_shared_mailbox());
}

/// Contacts of an address book that stay as the mailbox's own keep their categories' colours, which
/// only the account's list had.
#[test]
fn contacts_kept_as_the_mailboxs_own_bring_their_categories() {
    let mut mb = Mailbox::default();
    let id = mb.add_account(account("ada@example.org", AccountKind::Imap));
    let folder = mb.add_contact_folder(crate::contact_sync::ContactFolder { account: id, remote: "book-1".into(), ..Default::default() }).unwrap();
    let category = |name: &str| crate::Category { name: name.into(), ..mb.categories.first().cloned().unwrap_or_default() };
    let list = vec![category("Rowing"), category("Unused")];
    mb.account_categories.insert(id, list);
    let contact = crate::Contact { display_name: "Grace".into(), folder, categories: vec!["rowing".into()], ..Default::default() };
    let contact = mb.add_contact(contact);
    mb.keep_dav_as_own(id, &["book-1".into()]);
    assert_eq!(mb.contact(contact).unwrap().folder, 0);
    assert!(mb.categories.iter().any(|c| c.name == "Rowing") && !mb.categories.iter().any(|c| c.name == "Unused"));
}
