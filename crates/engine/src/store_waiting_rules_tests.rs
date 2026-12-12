// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Rules that wait for their turn (#2146) decide of mail whose content went back to disk
//! meanwhile (#2616), or that was opened again with it there, as they would have as it arrived:
//! what they read of it besides its body (calendar parts, header lines, pictures) is brought in.

use std::collections::BTreeMap;
use std::time::Duration;

use mailcraft_model::sync::{FolderDelta, SyncResult};
use mailcraft_model::{Address, FolderKind, HeaderBlock, HeaderLine};

use super::*;

/// No more work is given while this is the period.
const NEVER: Duration = Duration::from_secs(1 << 20);

fn calendar(method: &str, len: usize) -> Vec<u8> {
    let mut ics = format!("BEGIN:VCALENDAR\r\nMETHOD:{method}\r\n").into_bytes();
    ics.resize(len.max(ics.len()), b'x');
    ics
}

fn picture(bytes: &[u8], mime: &str) -> Attachment {
    let mut data = bytes.to_vec();
    data.resize(4 << 10, 7);
    Attachment { inline: true, content_id: "pic@example.org".into(), ..Attachment::new("pic", mime, data) }
}

/// New mail, one message for each thing a rule can read that is kept outside memory. The body of
/// each is small enough to stay in the mailbox file, and `tag`'s own: what one shows is remembered
/// across the program, and costs the rules nothing again.
fn mail(tag: &str) -> Vec<Message> {
    let make = |subject: &str, change: &dyn Fn(&mut Message)| {
        let mut m = Message {
            from: Address::new("Zoe Park", "zoe@example.org"),
            subject: subject.into(),
            read_header: "From: Zoe Park <zoe@example.org>\n".into(),
            ..Default::default()
        };
        m.body.html = Some(format!("<!-- {tag} --><p>{subject}</p><img src=\"cid:pic@example.org\">"));
        change(&mut m);
        m
    };
    let lines = |line: &str| {
        let filler = HeaderLine { at: 0, name: "X-Filler".into(), value: "f".repeat(2 << 10) };
        HeaderBlock::of(&[filler, HeaderLine { at: 1, name: line.into(), value: "yes".into() }])
    };
    let mut mail = vec![
        make("first", &|_| ()),
        make("invitation", &|m| m.attachments.push(Attachment::new("invite.ics", "text/calendar", calendar("REQUEST", 4 << 10)))),
        make("large invitation", &|m| {
            let large = calendar("REQUEST", crate::session::MAX_CALENDAR_PART + 1);
            m.attachments.push(Attachment::new("invite.ics", "text/calendar", large));
        }),
        make("answer", &|m| m.attachments.push(Attachment::new("reply.ics", "text/calendar", calendar("REPLY", 4 << 10)))),
        // (With a long text: a message goes back to disk for its body or a file, its header with it.)
        make("listed", &|m| {
            m.header_block = lines("X-Team-List");
            m.body.text = "Long. ".repeat(400);
        }),
        make("not listed", &|m| m.header_block = lines("X-Other-List")),
        // As a version from before the mark stayed on the message kept it.
        make("away", &|m| {
            m.header_block = HeaderBlock::of(&[
                HeaderLine { at: 0, name: "X-Filler".into(), value: "f".repeat(2 << 10) },
                HeaderLine { at: 1, name: "Auto-Submitted".into(), value: "auto-replied".into() },
            ]);
        }),
        // Shown in place though it isn't called a picture; called one, and none by its bytes.
        make("picture", &|m| m.attachments.push(picture(b"\x89PNG\r\n\x1a\n", "application/octet-stream"))),
        make("no picture", &|m| m.attachments.push(picture(b"plain", "image/png"))),
        // All it shows is the picture, so its text part isn't shown.
        make("only a picture", &|m| {
            m.body.text = "A quixotic plan.".into();
            m.body.html = Some(format!("<!-- {tag} --><img src=\"cid:pic@example.org\">"));
            m.attachments.push(picture(b"\x89PNG\r\n\x1a\n", "application/octet-stream"));
        }),
        make("only no picture", &|m| {
            m.body.text = "A quixotic plan.".into();
            m.body.html = Some(format!("<!-- {tag} --><img src=\"cid:pic@example.org\">"));
            m.attachments.push(picture(b"plain", "image/png"));
        }),
        make("hidden", &|m| m.hidden_text = "quixotic ".repeat(400)),
    ];
    for (n, m) in mail.iter_mut().enumerate() {
        m.uid = n as u32 + 2;
        m.message_id = format!("{}@example.org", m.uid);
    }
    mail
}

/// A session at `path` with `mail` come into an account's Inbox and the rules that file it,
/// within `work` ([`Session::rule_work`]).
fn arrived(path: &Path, mail: Vec<Message>, work: u64) -> Session {
    let mut s = Session::empty();
    let servers = json!({"email": "ada@example.org", "incoming": {"host": "imap.example.org"}});
    let account = s.run("account.add", &servers).unwrap()["id"].as_u64().unwrap();
    let inbox = |uid_seen: u32, new: Vec<Message>| FolderDelta {
        remote: "INBOX".into(),
        kind: FolderKind::Inbox,
        uid_validity: 7,
        uid_seen,
        new,
        complete: true,
        ..Default::default()
    };
    let sync =
        |s: &mut Session, delta| crate::cmd::account::apply_sync(s, SyncResult { account, folders: vec![delta], ..Default::default() }).unwrap();
    sync(&mut s, inbox(1, Vec::new()));
    let mut rule = |name: &str, conditions: serde_json::Value| {
        let to = s.mailbox.add_folder(account, None, name).unwrap();
        s.run("rules.add", &json!({"name": name, "conditions": [conditions], "actions": [{"type": "moveTo", "value": to}], "stop": true})).unwrap();
    };
    rule("Words", json!({"type": "bodyContains", "value": "quixotic"}));
    rule("Meetings", json!({"type": "meetingRequest"}));
    rule("Lists", json!({"type": "headerContains", "value": "x-team-list"}));
    rule("Away", json!({"type": "automaticReply"}));
    rule("Files", json!({"type": "hasAttachment"}));
    (s.rule_work, s.rule_period) = (work, NEVER);
    s.path = Some(path.to_path_buf());
    let last = mail.len() as u32 + 1;
    sync(&mut s, inbox(last, mail));
    s
}

/// The folder each message is in, by its subject.
fn filed(s: &Session) -> BTreeMap<String, String> {
    s.mailbox.messages.values().map(|m| (m.subject.clone(), s.mailbox.folder(m.folder).unwrap().name.clone())).collect()
}

fn waiting(s: &Session) -> Vec<String> {
    s.mailbox.messages.values().filter(|m| m.rules_waiting.is_some()).map(|m| m.subject.clone()).collect()
}

/// Saved, and past the memory budget: what it holds goes back to disk, as a download lets it go.
fn evicted(path: &Path, s: &mut Session) {
    save(path, &s.mailbox).unwrap();
    s.loaded_budget = 1;
    let ids: Vec<Id> = s.mailbox.messages.keys().copied().collect();
    for _ in 0..2 {
        s.took_whole(&ids);
    }
    let folder = s.mailbox.inbox().unwrap();
    let next = Message { folder, subject: "next".into(), hidden_text: "n".repeat(INLINE_MAX + 1), ..Default::default() };
    let next = s.mailbox.add_message(next).unwrap();
    s.took_whole(&[next]);
    s.mailbox.messages.remove(&next);
}

fn all_on_disk(s: &Session) -> bool {
    s.mailbox.messages.values().all(|m| m.hidden_text.is_empty() && m.attachments.iter().all(|a| !a.is_loaded()))
}

fn filed_as_on_arrival(tag: &str, to_disk: impl Fn(&Path, Session) -> Session) {
    let tmp = Temp::new(tag);
    let path = tmp.file();
    let at_once = filed(&arrived(&path, mail("at once"), u64::MAX));
    assert_eq!(
        at_once.iter().map(|(m, f)| (m.as_str(), f.as_str())).collect::<Vec<_>>(),
        [
            ("answer", "Files"),
            ("away", "Away"),
            ("first", "Inbox"),
            ("hidden", "Words"),
            ("invitation", "Meetings"),
            ("large invitation", "Meetings"),
            ("listed", "Lists"),
            ("no picture", "Files"),
            ("not listed", "Inbox"),
            ("only a picture", "Inbox"),
            ("only no picture", "Files"),
            ("picture", "Inbox"),
        ]
    );
    let s = arrived(&path, mail(tag), 1);
    assert_eq!(waiting(&s).len(), mail(tag).len() - 1, "all but the first wait");
    let mut s = to_disk(&path, s);
    assert!(all_on_disk(&s));
    let in_memory =
        |s: &Session| s.mailbox.messages.values().filter(|m| !m.header_block.none_in_memory()).map(|m| m.subject.clone()).collect::<Vec<_>>();
    let headers = in_memory(&s);
    assert!(!headers.contains(&"listed".to_string()), "{headers:?}");
    // One message a turn, then none.
    (s.rule_work, s.rule_period) = (1, Duration::ZERO);
    for left in (0..mail(tag).len() - 1).rev() {
        s.rules_tick();
        assert_eq!(waiting(&s).len(), left);
    }
    assert!(!s.rules_still_waiting);
    assert_eq!(filed(&s), at_once);
    assert_eq!(in_memory(&s), headers, "the header lines brought in are let go of");
}

#[test]
fn rules_that_waited_decide_of_mail_gone_back_to_disk_as_when_it_arrived() {
    filed_as_on_arrival("waiting-evicted", |path, mut s| {
        evicted(path, &mut s);
        s
    });
}

#[test]
fn rules_that_waited_decide_of_mail_opened_again_as_when_it_arrived() {
    filed_as_on_arrival("waiting-reopened", |path, s| {
        save(path, &s.mailbox).unwrap();
        clear_cache();
        session_without_bodies(path)
    });
}

/// A part that can't be read back is no part that doesn't match: the rules wait on, asking the
/// disk once a session, hold nobody else up, and have their say when it can be read at the next
/// opening.
#[test]
fn rules_wait_on_for_a_part_that_cant_be_read() {
    let tmp = Temp::new("waiting-unread");
    let path = tmp.file();
    let at_once = filed(&arrived(&path, mail("at once"), u64::MAX));
    let s = arrived(&path, mail("unread"), 1);
    save(&path, &s.mailbox).unwrap();
    drop(s);
    clear_cache();
    let mut s = session_without_bodies(&path);
    let (blobs, away) = (blob_dir(&path), path.with_extension("away"));
    fs::rename(&blobs, &away).unwrap();
    (s.rule_work, s.rule_period) = (1, Duration::ZERO);
    // (The marked text of "away" and the calendar parts among them: all of it is gone.)
    for _ in 0..mail("unread").len() {
        s.rules_tick();
    }
    let still = waiting(&s);
    assert_eq!(still, mail("unread").iter().skip(1).map(|m| m.subject.clone()).collect::<Vec<_>>());
    assert!(filed(&s).values().all(|f| f == "Inbox"));
    assert!(!s.rules_still_waiting, "the window doesn't come back for them");
    // The disk isn't asked again this session.
    fs::rename(&away, &blobs).unwrap();
    let loads = s.loads();
    s.rules_tick();
    assert_eq!((waiting(&s), s.loads()), (still, loads));
    // Mail that comes meanwhile has its rules' say.
    let account = s.mailbox.accounts[0].id;
    let late = Message { uid: 90, subject: "late".into(), ..mail("unread").swap_remove(1) };
    let delta = FolderDelta { remote: "INBOX".into(), kind: FolderKind::Inbox, uid_validity: 7, uid_seen: 90, new: vec![late], ..Default::default() };
    crate::cmd::account::apply_sync(&mut s, SyncResult { account, folders: vec![delta], ..Default::default() }).unwrap();
    assert_eq!(filed(&s)["late"], "Meetings");
    let late = s.mailbox.messages.values().find(|m| m.subject == "late").unwrap().id;
    s.mailbox.messages.remove(&late);

    save(&path, &s.mailbox).unwrap();
    clear_cache();
    let mut s = session_without_bodies(&path);
    s.rule_period = Duration::ZERO;
    s.rules_tick();
    assert!(waiting(&s).is_empty());
    assert_eq!(filed(&s), at_once);
}

/// What is brought in for rules that wait is charged to the work of the period (#2146) and
/// counted against the memory budget (#2616).
#[test]
fn parts_brought_in_for_waiting_rules_are_charged_and_counted() {
    const LEN: usize = 512 << 10;
    let tmp = Temp::new("waiting-charged");
    let path = tmp.file();
    let mail = (0..4)
        .map(|n| {
            let mut m = mail(&format!("charged {n}")).swap_remove(1);
            (m.uid, m.subject, m.message_id) = (n + 2, format!("invitation {n}"), format!("{n}@example.org"));
            let mut ics = calendar("REQUEST", LEN);
            ics.push(n as u8);
            m.attachments = vec![Attachment::new("invite.ics", "text/calendar", ics)];
            m
        })
        .collect();
    let mut s = arrived(&path, mail, 1);
    evicted(&path, &mut s);
    clear_cache();
    s.loaded_budget = LEN as u64 + 1024;
    // Room for one and a half of them: one a turn, whatever its small body leaves.
    (s.rule_work, s.rule_period) = (LEN as u64 * 3 / 2, Duration::ZERO);
    for left in [2, 1, 0] {
        s.rules_tick();
        assert_eq!(waiting(&s).len(), left);
        let held: usize = s.mailbox.messages.values().flat_map(|m| &m.attachments).map(|a| a.data.len()).sum();
        assert!(s.resident_bytes() >= held as u64, "{} counted, {held} held", s.resident_bytes());
        // (One that a rule just moved can go back once a save has written it.)
        save(&path, &s.mailbox).unwrap();
    }
    assert!(s.resident_bytes() <= 2 * s.loaded_budget, "{}", s.resident_bytes());
}

/// How a part of a message comes to be unreadable.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Lost {
    /// Its file isn't in the content folder, which is there.
    Gone,
    /// The content folder can't be looked in (a drive not there now).
    Away,
}

/// Two messages whose rules wait, opened again with everything on disk, `change` made to the
/// second and `rules` in place of the usual ones; then what the second keeps on disk lost, its
/// small body being in the mailbox file. The second once its rules had a turn, and its folder's name.
fn without_its_files(tag: &str, lost: Lost, rules: &[serde_json::Value], change: impl Fn(&mut Message)) -> (Message, String) {
    let tmp = Temp::new(tag);
    let path = tmp.file();
    let mut two = mail(tag);
    two.truncate(2);
    two[0].attachments = vec![Attachment::new("notes.txt", "text/plain", vec![b'n'; 4 << 10])];
    two[1].attachments.clear();
    change(&mut two[1]);
    let mut s = arrived(&path, two, 1);
    let id = s.mailbox.messages.values().find(|m| m.subject == "invitation").unwrap().id;
    assert!(s.mailbox.message(id).unwrap().rules_waiting.is_some());
    s.mailbox.rules.clear();
    for rule in rules {
        s.run("rules.add", rule).unwrap();
    }
    save(&path, &s.mailbox).unwrap();
    clear_cache();
    let mut s = session_without_bodies(&path);
    let m = s.mailbox.message(id).unwrap();
    assert!(!m.body_is_kept() && m.attachments.iter().all(|a| !a.is_loaded()));
    let dir = blob_dir(&path);
    match lost {
        Lost::Away => fs::remove_dir_all(&dir).unwrap(),
        Lost::Gone => {
            for r in m.attachments.iter().filter_map(|a| a.kept) {
                fs::remove_file(blob_path(&dir, &Digest(r.sha256)).unwrap().1).unwrap();
            }
            super::headers::packs(&path).iter().for_each(|pack| fs::remove_file(pack).unwrap());
        }
    }
    s.rule_period = Duration::ZERO;
    s.rules_tick();
    assert!(!s.rules_still_waiting);
    let m = s.mailbox.message(id).unwrap();
    (m.clone(), s.mailbox.folder(m.folder).unwrap().name.clone())
}

/// The folder the second message of [`without_its_files`] is in, `None` while its rules wait.
fn filed_without_its_files(tag: &str, lost: Lost, rules: &[serde_json::Value], change: impl Fn(&mut Message)) -> Option<String> {
    let (m, folder) = without_its_files(tag, lost, rules, change);
    m.rules_waiting.is_none().then_some(folder)
}

/// A picture that can't be read holds only rules that turn on it: those that read words or
/// attachments, and only when the body asks for it (#2616).
#[test]
fn a_missing_picture_the_body_doesnt_show_holds_no_rule() {
    let delete = |condition: serde_json::Value| [json!({"name": "Bin", "conditions": [condition], "actions": [{"type": "delete"}]})];
    let words = delete(json!({"type": "bodyContains", "value": "quixotic"}));
    let files = delete(json!({"type": "hasAttachment"}));
    let with = |tag: &'static str, body: &'static str| {
        move |m: &mut Message| {
            m.body.html = Some(format!("<!-- {tag} --><p>quixotic</p>{body}"));
            m.attachments.push(picture(b"\x89PNG\r\n\x1a\n", "image/png"));
        }
    };
    let bin = Some("Deleted Items".to_string());
    assert_eq!(filed_without_its_files("pic-words", Lost::Gone, &words, with("pic-words", "")), bin);
    assert_eq!(filed_without_its_files("pic-files", Lost::Gone, &files, with("pic-files", "")), bin);
    let img = "<img src=\"cid:pic@example.org\">";
    assert_eq!(filed_without_its_files("pic-words-shown", Lost::Gone, &words, with("pic-words-shown", img)), None);
    assert_eq!(filed_without_its_files("pic-files-shown", Lost::Gone, &files, with("pic-files-shown", img)), None);
}

/// A calendar part that can't be read now holds only a rule that may turn on it: not one another
/// condition or exception leaves the message out of, nor one after a rule that takes it and stops.
#[test]
fn a_missing_calendar_part_holds_only_rules_that_may_turn_on_it() {
    let from = |who: &str| json!({"type": "fromContains", "value": who});
    let meeting = json!({"type": "meetingRequest"});
    let rule = |conditions: Vec<serde_json::Value>, exceptions: Vec<serde_json::Value>, action: &str, stop: bool| json!({"name": action, "conditions": conditions, "exceptions": exceptions, "actions": [{"type": action}], "stop": stop});
    let bin = |stop| rule(vec![from("zoe")], vec![], "delete", stop);
    let held = |tag: &str, rules: &[serde_json::Value]| {
        filed_without_its_files(tag, Lost::Away, rules, |m| {
            m.attachments.push(Attachment::new("invite.ics", "text/calendar", calendar("REQUEST", 4 << 10)))
        })
        .is_none()
    };
    assert!(!held("ics-other-sender", &[rule(vec![from("bob"), meeting.clone()], vec![], "flag", false), bin(false)]));
    assert!(!held("ics-excepted", &[rule(vec![meeting.clone()], vec![from("zoe")], "flag", false), bin(false)]));
    assert!(!held("ics-stopped", &[bin(true), rule(vec![meeting.clone()], vec![], "flag", false)]));
    let may = [rule(vec![from("zoe"), meeting.clone()], vec![], "flag", false), bin(false)];
    assert!(held("ics-may", &may));
    // Gone for good, it holds none: the one that reads it can't tell, and the other acts.
    let (m, folder) = without_its_files("ics-may-gone", Lost::Gone, &may, |m| {
        m.attachments.push(Attachment::new("invite.ics", "text/calendar", calendar("REQUEST", 4 << 10)));
    });
    assert_eq!((folder.as_str(), m.flag, m.rules_waiting), ("Deleted Items", mailcraft_model::FlagStatus::None, None));
    assert!(held("ics-before", &[rule(vec![meeting.clone()], vec![], "flag", true), bin(true)]));
    // What a rule before it changes may let one take it after all.
    let mark = json!({"name": "Mark", "conditions": [from("zoe")], "actions": [{"type": "flag"}]});
    assert!(held("ics-flagged", &[mark, rule(vec![json!({"type": "flagged"}), meeting], vec![], "markRead", false)]));
}

/// A calendar part that is gone for good holds no rule: one that reads it can't tell, and doesn't
/// act, as a condition or as an exception; the others do. A header block that can't be read always
/// has them wait: its pack may only be put away, or rewritten by another program (#2616).
#[test]
fn a_calendar_part_gone_for_good_leaves_only_the_rules_that_read_it_undecided() {
    let zoe = json!({"type": "fromContains", "value": "zoe"});
    let bin = json!({"name": "Bin", "conditions": [zoe], "actions": [{"type": "delete"}]});
    let reads = [
        ("ics", json!({"type": "meetingRequest"}), true),
        ("header", json!({"type": "headerContains", "value": "x-team-list"}), false),
        ("reply", json!({"type": "automaticReply"}), false),
    ];
    let change = |m: &mut Message| {
        m.attachments.push(Attachment::new("invite.ics", "text/calendar", calendar("REQUEST", 4 << 10)));
        let line = |at, name: &str, value: &str| HeaderLine { at, name: name.into(), value: value.into() };
        m.header_block =
            HeaderBlock::of(&[line(0, "X-Filler", &"f".repeat(2 << 10)), line(1, "X-Team-List", "yes"), line(2, "Auto-Submitted", "auto-replied")]);
    };
    for (part, condition, runs) in reads {
        let flag = json!({"name": "Flag", "conditions": [condition], "actions": [{"type": "flag"}], "stop": true});
        for (order, rules) in [("before", [flag.clone(), bin.clone()]), ("after", [bin.clone(), flag.clone()])] {
            for lost in [Lost::Gone, Lost::Away] {
                let (m, folder) = without_its_files(&format!("{lost:?}-{part}-{order}"), lost, &rules, change);
                let runs = runs && lost == Lost::Gone;
                assert_eq!((m.rules_waiting.is_none(), folder == "Deleted Items"), (runs, runs), "{part} {order} {lost:?}");
                assert_eq!(m.flag, mailcraft_model::FlagStatus::None, "{part} {order} {lost:?}");
            }
        }
        let mut spared = bin.clone();
        spared["exceptions"] = json!([condition]);
        let filed = filed_without_its_files(&format!("gone-{part}-except"), Lost::Gone, &[spared], change);
        assert_eq!(filed.as_deref(), runs.then_some("Inbox"), "{part}");
    }
}

/// The content folder, where what `.0` names can't be read just now.
struct Busy(ContentRef);

impl crate::io::ContentSource for Busy {
    fn fetch(&self, path: &Path, r: &ContentRef) -> Result<Arc<Vec<u8>>, String> {
        if *r == self.0 { Err("the file is in use by another program".into()) } else { fetch(path, r) }
    }
}

/// The rules of a message wait for a file in use; once the rule that reads it is gone, the others
/// have their say, with another part of the message still on disk.
#[test]
fn a_changed_rule_lets_the_rules_that_wait_for_a_part_try_again() {
    let tmp = Temp::new("waiting-rule-removed");
    let path = tmp.file();
    let mut two = mail("rule-removed");
    two.truncate(2);
    two[1].header_block = mail("rule-removed").into_iter().find(|m| m.subject == "listed").unwrap().header_block;
    let s = arrived(&path, two, 1);
    save(&path, &s.mailbox).unwrap();
    clear_cache();
    let mut s = session_without_bodies(&path);
    s.rule_period = Duration::ZERO;
    let ics = s.mailbox.messages.values().find_map(|m| m.attachments.first()).unwrap().kept.unwrap();
    s.content_source = Some(Arc::new(Busy(ics)));
    for _ in 0..2 {
        s.rules_tick();
        assert_eq!(waiting(&s), ["invitation"]);
    }
    let rule = s.mailbox.rules.iter().find(|r| r.name == "Meetings").unwrap().id;
    s.run("rules.remove", &json!({"id": rule})).unwrap();
    s.rules_tick();
    assert!(waiting(&s).is_empty());
    assert_eq!(filed(&s)["invitation"], "Lists");
}

/// An empty file whose content can't be read is asked for once too, though it has no bytes.
#[test]
fn an_empty_part_that_cant_be_read_is_asked_for_once() {
    let tmp = Temp::new("waiting-empty");
    let path = tmp.file();
    let mut two = mail("empty");
    two.retain(|m| m.subject == "first" || m.subject == "picture");
    let s = arrived(&path, two, 1);
    save(&path, &s.mailbox).unwrap();
    clear_cache();
    let mut s = session_without_bodies(&path);
    s.rule_period = Duration::ZERO;
    let id = s.mailbox.messages.values().find(|m| m.subject == "picture").unwrap().id;
    let empty = Ref::of(&[]).to_model();
    Arc::make_mut(s.mailbox.messages.get_mut(&id).unwrap()).attachments[0].kept = Some(empty);
    s.content_source = Some(Arc::new(Busy(empty)));
    s.rules_tick();
    assert_eq!(waiting(&s), ["picture"]);
    assert!(!s.rules_still_waiting, "the window doesn't come back for it");
    let loads = s.loads();
    s.rules_tick();
    assert_eq!(s.loads(), loads);
}
