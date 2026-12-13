// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Every calendar command on what a calendar server keeps (#209), as a default install has it:
//! read and never written to. None notes a change for a server nothing is sent to, none changes the
//! server's events here, and one that answers that it did something has done it.

use mailcraft_model::{Account, AccountKind, Address, Attachment, Event, EwsServer, FolderKind, Id, JmapServer, Message, OAuth, OAuthProvider};
use serde_json::{Value, json};

use crate::Session;
use crate::cmd::dav_sync_tests::{apply, change, listing, read};
use crate::cmd::remote::from_dav;

/// Wednesday 2026-10-14, 16:00 UTC.
const NOW: i64 = 1_791_993_600;

/// Bo's meeting, at two on the 15th: what the server has, and what the mail about it says.
const MEETING: &str = "UID:meeting\r\nSUMMARY:Design review\r\nDTSTART:20261015T140000Z\r\nDTEND:20261015T150000Z\r\n\
    ORGANIZER;CN=Bo Marsh:mailto:bo@example.org\r\nATTENDEE;CN=Ada:mailto:ada@example.org\r\nCATEGORIES:Travel\r\n";
/// Ada's own, with Bo invited.
const OWN: &str = "UID:own\r\nSUMMARY:Planning\r\nDTSTART:20261016T090000Z\r\nDTEND:20261016T100000Z\r\n\
    ORGANIZER;CN=Ada:mailto:ada@example.org\r\nATTENDEE;CN=Bo Marsh:mailto:bo@example.org\r\n";
/// Bo's series, at ten in New York: the clocks there go back on 1 November.
const SERIES: &str = "UID:series\r\nSUMMARY:Weekly\r\nDTSTART;TZID=America/New_York:20261015T100000\r\nDTEND;TZID=America/New_York:20261015T110000\r\n\
    RRULE:FREQ=WEEKLY;COUNT=8\r\nORGANIZER;CN=Bo Marsh:mailto:bo@example.org\r\nATTENDEE;CN=Ada:mailto:ada@example.org\r\n";

fn ics(method: &str, event: &str) -> String {
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{method}BEGIN:VEVENT\r\n{event}END:VEVENT\r\nEND:VCALENDAR\r\n")
}

struct World {
    s: Session,
    account: Id,
    /// The calendar server's calendar, and this computer's own.
    calendar: Id,
    here: Id,
    meeting: Id,
    own: Id,
    series: Id,
    /// An appointment of this computer's own.
    local: Id,
    request: Id,
    cancel: Id,
}

fn mail(s: &mut Session, account: Id, method: &str) -> Id {
    let folder = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    let part = ics(&format!("METHOD:{method}\r\n"), MEETING);
    let message = Message {
        folder,
        message_id: format!("{method}@example.org"),
        from: Address::new("Bo Marsh", "bo@example.org"),
        to: vec![Address::new("Ada", "ada@example.org")],
        subject: "Design review".into(),
        attachments: vec![Attachment::new("invite.ics", "text/calendar", part.into_bytes())],
        ..Default::default()
    };
    s.mailbox.add_message(message).unwrap()
}

/// An account of each kind that may have a calendar server beside its own.
const KINDS: [&str; 4] = ["IMAP", "Microsoft", "Exchange", "JMAP"];

fn world(which: &str) -> World {
    world_in(which, None).0
}

/// What [`world`] has, the events of `more` beside them, and the folder of its file. With
/// `writes`, changes are sent to the calendar server, which tells organizers the answers.
fn world_in(which: &str, writes: Option<&[(&str, &str)]>) -> (World, Option<Kept>) {
    let mut s = Session::at(mailcraft_model::Mailbox::with_local_account("", ""), NOW, 0);
    s.switch_dav(writes.map(|_| "1"));
    assert!(s.dav_enabled && s.dav_writes_on() == writes.is_some());
    // (The server's documents are kept beside the mailbox's file: changes are written into them.)
    let kept = writes.map(|_| Kept::new());
    s.path = kept.as_ref().map(|kept| kept.0.join("mailbox.mailcraft"));
    let incoming = json!({"host": "imap.example.org"});
    let added = s.run("account.add", &json!({"email": "ada@example.org", "name": "Ada", "incoming": incoming})).unwrap();
    let account = added["id"].as_u64().unwrap();
    let a: &mut Account = s.mailbox.account_mut(account).unwrap();
    match which {
        "Microsoft" => a.oauth = Some(OAuth { provider: OAuthProvider::Microsoft, ..Default::default() }),
        "Exchange" => {
            (a.kind, a.ews) =
                (AccountKind::Exchange, Some(EwsServer { url: "https://exchange.example.org/EWS/Exchange.asmx".into(), ..Default::default() }));
        }
        "JMAP" => {
            (a.kind, a.jmap) = (AccountKind::Jmap, Some(JmapServer { session: "https://jmap.example/.well-known/jmap".into(), bearer: true }));
        }
        _ => {}
    }
    s.run("account.davSet", &json!({"id": account, "calendarHomes": ["https://dav.example.org/cal/ada/"]})).unwrap();
    s.run("category.set", &json!({"name": "Travel", "color": "#2E8B57"})).unwrap();
    let local = s.run("calendar.new", &json!({"title": "Lunch", "start": "2026-10-20T12:00", "end": "2026-10-20T13:00"})).unwrap()["id"].as_u64();
    let documents = [("m.ics", MEETING), ("o.ics", OWN), ("s.ics", SERIES)];
    let documents = documents.iter().chain(writes.unwrap_or_default());
    let changes = documents.map(|(name, event)| change(name, "\"1\"", &ics("", event))).collect();
    let mut listing = listing();
    listing.calendars[0].schedules = writes.map(|_| true);
    apply(&mut s, account, Some(listing), vec![read(changes, true, true, "token")]);
    let find = |uid: &str| s.mailbox.events.values().find(|e| e.uid == uid).map(|e| e.id).unwrap();
    let (meeting, own, series) = (find("meeting"), find("own"), find("series"));
    let calendar = s.mailbox.event(meeting).unwrap().calendar;
    assert!(from_dav(&s.mailbox, s.mailbox.calendar(calendar).unwrap()));
    let local = local.unwrap();
    let here = s.mailbox.event(local).unwrap().calendar;
    assert_ne!(here, calendar);
    let (request, cancel) = (mail(&mut s, account, "REQUEST"), mail(&mut s, account, "CANCEL"));
    (World { s, account, calendar, here, meeting, own, series, local, request, cancel }, kept)
}

/// A folder of the test's own, gone with it.
struct Kept(std::path::PathBuf);

impl Kept {
    fn new() -> Kept {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("mc-dav-commands-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Kept(dir)
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn servers(s: &Session, calendar: Id) -> Vec<Event> {
    s.mailbox.events.values().filter(|e| e.calendar == calendar).map(|e| (**e).clone()).collect()
}

fn outbox(s: &Session) -> Vec<Message> {
    let boxes: Vec<Id> = s.mailbox.folders.iter().filter(|f| f.kind == FolderKind::Outbox).map(|f| f.id).collect();
    s.mailbox.messages.values().filter(|m| boxes.contains(&m.folder)).map(|m| (**m).clone()).collect()
}

type Done = Box<dyn Fn(&Session, &Value) -> bool>;

/// What becomes of a command.
enum Then {
    /// It answers with an error.
    Refused,
    /// One message waits in the Outbox, its subject beginning so, and the answer says that no
    /// server does it.
    Mailed(&'static str),
    /// It did this, here.
    Did(Done),
}

fn did(done: impl Fn(&Session, &Value) -> bool + 'static) -> Then {
    Then::Did(Box::new(done))
}

/// What to run of the command `id` on the server's calendar and its events, and what becomes of it.
/// Nothing for a command this doesn't know, which fails the test: say here what a new one does.
fn cases(id: &str, w: &World, which: &str) -> Vec<(Value, Then)> {
    use Then::{Mailed, Refused};
    let World { account, calendar, here, meeting, own, series, local, request, cancel, .. } = *w;
    let microsoft = which == "Microsoft";
    let day = "2026-11-05";
    // A change, of each of the server's events and of one day of its series.
    let each = |more: Value| -> Vec<(Value, Then)> {
        let one = json!({"scope": "occurrence", "occurrence": day});
        [(meeting, None), (own, None), (series, None), (series, Some(one))]
            .into_iter()
            .map(|(event, part)| {
                let mut v = json!({"id": event, "send": true});
                for fields in [Some(more.clone()), part].into_iter().flatten() {
                    v.as_object_mut().unwrap().extend(fields.as_object().unwrap().clone());
                }
                (v, Refused)
            })
            .collect()
    };
    let mailed = |items: Vec<(Value, Then)>, subject: &'static str| items.into_iter().map(|(v, _)| (v, Mailed(subject))).collect::<Vec<_>>();
    let composing = || did(|s, said| said["composing"] == true && s.compose.is_some());
    let new_here = move |title: &'static str| {
        did(move |s: &Session, said: &Value| {
            let made = said["id"].as_u64().and_then(|id| s.mailbox.event(id));
            made.is_some_and(|e| e.title == title && e.calendar == here && e.origin.is_local())
        })
    };
    let lists =
        |key: &'static str| did(move |_, said: &Value| said[key].as_array().is_some_and(|all| all.iter().any(|e| e["id"].as_u64() == Some(meeting))));
    let at = json!({"start": "2026-10-21T10:00", "end": "2026-10-21T11:00"});
    let with = |base: &Value, more: Value| {
        let mut v = base.clone();
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        v
    };
    match id {
        // ---- changes of an event ----
        "calendar.edit" => {
            let mut all = each(json!({"title": "Other"}));
            all.extend(each(json!({"calendar": here})));
            all.extend(each(json!({"categories": ["Travel", "Home"]})));
            all.push((json!({"id": local, "calendar": calendar}), Refused));
            all
        }
        "calendar.move" => each(json!({"start": "2026-10-21T10:00"})),
        "calendar.delete" => {
            let mut all = each(json!({}));
            all.extend(each(json!({"decline": true})));
            all.push((json!({"items": [{"id": meeting}, {"id": series, "day": day}], "send": true}), Refused));
            all.push((json!({"items": [{"id": meeting}, {"id": local}], "send": true, "decline": true}), Refused));
            all
        }
        "calendar.showAs" => each(json!({"value": "free"})),
        "calendar.reminder" => each(json!({"minutes": 5})),
        "calendar.private" => each(json!({"value": true})),
        "calendar.categorize" => each(json!({"category": "Home", "value": true})),
        "calendar.importance" => each(json!({"value": "high"})),
        "calendar.responseOptions" => each(json!({"allowProposals": false})),
        "calendar.teamsMeeting" => each(json!({"value": true})),
        // ---- answers and mail ----
        "calendar.respond" => {
            let mut all = each(json!({"response": "accept"}));
            all.extend(each(json!({"response": "decline"})));
            all.push((json!({"message": request, "response": "accept", "send": true}), Mailed("Accepted:")));
            all.push((json!({"message": request, "response": "decline", "send": true}), Mailed("Declined:")));
            all
        }
        "calendar.propose" => {
            let mut all = each(at.clone());
            all.push((with(&at, json!({"message": request, "send": true})), Mailed("Another time proposed:")));
            all
        }
        "calendar.forward" => mailed(each(json!({"to": "dana@example.org"})), "FW:"),
        "calendar.contactAttendees" | "calendar.respondEmail" => vec![(json!({"id": meeting}), composing())],
        "calendar.email" => vec![(json!({"calendar": calendar}), composing())],
        "calendar.invitation" => {
            vec![(json!({"message": request}), did(move |_, said| said["event"].as_u64() == Some(meeting) && said["onServer"] == false))]
        }
        "calendar.removeCancelled" => vec![(json!({"message": cancel}), Refused)],
        "calendar.showInvitation" => vec![(json!({"message": request}), did(move |s, _| s.sel.event == Some(meeting)))],
        // ---- new events and copies ----
        "calendar.new" => vec![
            (with(&at, json!({"title": "New"})), new_here("New")),
            (with(&at, json!({"title": "New", "calendar": calendar})), Refused),
            (with(&at, json!({"title": "New", "calendar": calendar, "attendees": "bo@example.org", "send": true})), Refused),
            (with(&at, json!({"title": "New", "calendar": calendar, "attendees": "bo@example.org", "send": false})), new_here("New")),
        ],
        "calendar.newMeeting" => vec![
            (with(&at, json!({"title": "New", "attendees": "bo@example.org"})), new_here("New")),
            (with(&at, json!({"title": "New", "calendar": calendar, "attendees": "bo@example.org", "send": true})), Refused),
        ],
        "calendar.copy" => vec![
            (with(&at, json!({"id": meeting})), Refused),
            (with(&at, json!({"id": meeting, "calendar": here})), new_here("Design review")),
            (with(&at, json!({"id": local, "calendar": calendar})), Refused),
        ],
        "calendar.paste" => {
            let items = json!({"items": [{"id": meeting}, {"id": series, "day": day}], "start": "2026-10-21T10:00", "send": true});
            let pasted = did(move |s, _| s.mailbox.events.values().filter(|e| e.calendar == here && e.id != local).count() == 2);
            vec![
                (with(&items, json!({"calendar": here})), pasted),
                (with(&items, json!({"calendar": calendar})), Refused),
                (with(&items, json!({"cut": true})), Refused),
                (with(&items, json!({"cut": true, "calendar": here})), Refused),
                (json!({"items": [{"id": local}], "start": "2026-10-21T10:00", "cut": true, "calendar": calendar}), Refused),
            ]
        }
        "calendar.fromMessage" => vec![(json!({"id": request}), new_here("Design review"))],
        "calendar.moveToAccount" => vec![(json!({"send": true}), Refused), (json!({"calendar": calendar, "send": true}), Refused)],
        // ---- what is read ----
        "calendar.get" => vec![(json!({"id": meeting}), did(|_, said| said["title"] == "Design review"))],
        "calendar.list" => vec![(json!({"from": "2026-10-15", "to": "2026-10-15", "calendars": [calendar]}), lists("events"))],
        "calendar.search" => vec![(json!({"query": "review"}), lists("events"))],
        "calendar.proposals" => vec![(json!({"id": meeting}), did(|_, said| said["organizes"] == false && said["proposals"] == json!([])))],
        "calendar.tracking" => {
            vec![(json!({"id": meeting}), did(|_, said| said["organizes"] == false)), (json!({"id": own}), did(|_, said| said["organizes"] == true))]
        }
        "calendar.join" => vec![(json!({"id": meeting}), Refused)],
        "calendar.freeBusy" => {
            let asks = did(|_, said| said["ask"]["people"] == json!(["bo@example.org"]));
            vec![(json!({"people": ["bo@example.org"], "from": "2026-10-15T09:00", "to": "2026-10-15T17:00"}), asks)]
        }
        "calendar.timeZones" => vec![(json!({"id": series}), did(|_, said| said["zones"].as_array().is_some_and(|zones| !zones.is_empty())))],
        "calendar.calendars" => {
            let read_only = did(move |_, said| {
                let groups = said["groups"].as_array().unwrap().iter().flat_map(|g| g["calendars"].as_array().unwrap().clone());
                groups.into_iter().any(|c| c["id"].as_u64() == Some(calendar) && c["readOnly"] == true && c["current"] == false)
            });
            vec![(json!({}), read_only)]
        }
        // ---- what is selected and shown ----
        "calendar.select" => vec![(json!({"id": meeting}), did(move |s, _| s.sel.event == Some(meeting)))],
        "calendar.selectAll" => vec![(json!({}), did(move |s, _| s.sel.events.iter().any(|e| e.id == meeting)))],
        "calendar.setCurrent" => vec![(json!({"id": calendar}), did(move |s, _| s.view.in_calendar == calendar))],
        "calendar.showCalendar" => {
            let hidden = did(move |s, _| s.mailbox.calendar(calendar).is_some_and(|c| !c.visible));
            vec![(json!({"id": calendar, "value": false}), hidden)]
        }
        "calendar.showOnly" => {
            let only = did(move |s, _| s.mailbox.calendars.iter().all(|c| c.visible == (c.id == calendar)));
            vec![(json!({"id": calendar}), only)]
        }
        "calendar.color" => {
            let colored = did(move |s, _| s.mailbox.calendar(calendar).is_some_and(|c| c.shown_color().hex().eq_ignore_ascii_case("#AA3377")));
            vec![(json!({"id": calendar, "color": "#AA3377"}), colored)]
        }
        "calendar.deleteAnsweredRequests" => vec![(json!({"value": true}), did(|s, _| s.prefs.delete_answered_requests))],
        // ---- calendars ----
        "calendar.addCalendar" => vec![(json!({"name": "Trips"}), did(|s, _| s.mailbox.calendars.iter().any(|c| c.name == "Trips" && c.is_own())))],
        "calendar.removeCalendar" | "calendar.unsubscribe" | "calendar.removeShared" | "calendar.refreshSubscribed" => {
            vec![(json!({"id": calendar}), Refused)]
        }
        "calendar.subscriptionSettings" => vec![(json!({"id": calendar, "intervalMinutes": 60}), Refused)],
        "calendar.subscribe" => {
            let subscribed = did(|s, _| s.mailbox.calendars.iter().any(|c| c.is_subscribed()));
            vec![(json!({"address": "https://calendars.example.org/a.ics"}), subscribed)]
        }
        "calendar.openShared" => {
            let opened = did(move |s, _| s.mailbox.account(account).is_some_and(|a| a.opened_calendars.len() == 1));
            vec![(json!({"address": "bo@example.org"}), if microsoft { opened } else { Refused })]
        }
        "calendar.hideListedCopy" => vec![(json!({"address": "bo@example.org"}), Refused)],
        // ---- categories ----
        "category.set" => {
            let recolored = did(|s, _| s.mailbox.category_of(0, "Travel").is_some_and(|c| c.color.hex().eq_ignore_ascii_case("#AA3377")));
            vec![(json!({"name": "Travel", "color": "#AA3377"}), recolored)]
        }
        "category.rename" => {
            let renamed = did(|s, _| s.mailbox.category_of(0, "Trips").is_some() && s.mailbox.category_of(0, "Travel").is_none());
            vec![(json!({"from": "Travel", "to": "Trips"}), renamed)]
        }
        "category.remove" => vec![(json!({"name": "Travel"}), did(|s, _| s.mailbox.category_of(0, "Travel").is_none()))],
        "category.list" => vec![(json!({}), did(|_, said| said["categories"].as_array().is_some_and(|all| !all.is_empty())))],
        "category.addToOutlook" => vec![(json!({"account": account, "name": "Travel"}), Refused)],
        // ---- the way back ----
        // (Of the appointment this computer's own calendar was given.)
        "edit.undo" => vec![(json!({}), did(move |s, _| s.mailbox.event(local).is_none()))],
        "edit.redo" => vec![(json!({}), did(move |s, _| s.mailbox.event(local).is_some()))],
        _ => Vec::new(),
    }
}

/// Every calendar and category command, with Undo and Redo: what it is run on is the server's.
#[test]
fn no_command_leaves_a_calendar_server_a_change_that_is_never_sent() {
    let mut wrong: Vec<String> = Vec::new();
    for which in KINDS {
        let registry = Session::at(mailcraft_model::Mailbox::default(), NOW, 0).registry;
        let ids: Vec<&str> = registry.all().iter().map(|spec| spec.id).collect();
        let ids = ids.into_iter().filter(|id| id.starts_with("calendar.") || id.starts_with("category.") || matches!(*id, "edit.undo" | "edit.redo"));
        for id in ids {
            let many = cases(id, &world(which), which).len();
            if many == 0 {
                wrong.push(format!("{id}: no params here: say what it does with a calendar server's events"));
            }
            for nth in 0..many {
                let mut w = world(which);
                let (params, then) = cases(id, &w, which).swap_remove(nth);
                if id.starts_with("edit.") {
                    // (The step to undo: the appointment, made again after the read.)
                    w.s.mailbox.remove_event(w.local).unwrap();
                    let made = w.s.run("calendar.new", &json!({"title": "Lunch", "start": "2026-10-20T12:00"})).unwrap()["id"].as_u64();
                    w.local = made.unwrap();
                    if id == "edit.redo" {
                        w.s.run("edit.undo", &json!({})).unwrap();
                    }
                }
                let then = if id.starts_with("edit.") { cases(id, &w, which).swap_remove(nth).1 } else { then };
                let before = servers(&w.s, w.calendar);
                let said = w.s.run(id, &params);
                let mut says = |what: &str| wrong.push(format!("{which}: {id} {params}: {what}: {said:?}"));
                if !w.s.mailbox.event_changes.is_empty() {
                    says("a change waits that nothing sends");
                }
                let mut after = servers(&w.s, w.calendar);
                if matches!(id, "category.rename" | "category.remove") {
                    // (The list is this computer's: what is shown here follows it, as in every
                    // calendar that is only read, and the server's copy keeps the old name.)
                    for (now, was) in after.iter_mut().zip(&before) {
                        now.categories.clone_from(&was.categories);
                    }
                }
                if after != before {
                    says("the server's events changed");
                }
                let waiting = outbox(&w.s);
                match (&said, then) {
                    (Err(_), Then::Refused) if waiting.is_empty() => {}
                    (Ok(answer), Then::Mailed(subject)) => {
                        let one = matches!(waiting.as_slice(), [mail] if mail.subject.starts_with(subject));
                        if !one || answer["onServer"] != false {
                            says("not mailed from here");
                        }
                    }
                    (Ok(answer), Then::Did(done)) if waiting.is_empty() => {
                        if !done(&w.s, answer) {
                            says("not done");
                        }
                    }
                    _ => says("something else came of it"),
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// What is sent on says what, when and where, and nobody else who is invited: the whole series, or
/// one day of it at the time that day has, on the far side of a change of clocks too.
#[test]
fn a_calendar_servers_meeting_is_sent_on_as_mail_with_the_item() {
    let part = |s: &Session| String::from_utf8_lossy(&outbox(s)[0].attachments[0].data).into_owned();
    let forward = |event: fn(&World) -> Id, more: Value| {
        let mut w = world("IMAP");
        let mut v = json!({"id": event(&w), "to": "dana@example.org", "send": true, "comment": "For you."});
        v.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let said = w.s.run("calendar.forward", &v).unwrap();
        assert_eq!((said["to"].as_u64(), said["onServer"].as_bool()), (Some(1), Some(false)));
        let mail = outbox(&w.s).remove(0);
        assert!(mail.to.iter().map(|who| who.email.as_str()).eq(["dana@example.org"]) && mail.body.text.starts_with("For you."), "{mail:?}");
        part(&w.s)
    };
    let whole = forward(|w| w.meeting, json!({}));
    assert!(whole.contains("SUMMARY:Design review") && !whole.contains("ATTENDEE"), "{whole}");
    assert!(forward(|w| w.series, json!({})).contains("RRULE:FREQ=WEEKLY"));
    let one = forward(|w| w.series, json!({"scope": "occurrence", "occurrence": "2026-11-05"}));
    assert!(!one.contains("FREQ=WEEKLY") && one.contains("DTSTART;TZID=America/New_York:20261105T100000"), "{one}");
    // A day it doesn't happen on, and no yes to the mail: nothing goes.
    let mut w = world("IMAP");
    for v in [
        json!({"id": w.series, "to": "dana@example.org", "send": true, "scope": "occurrence", "occurrence": "2026-11-06"}),
        json!({"id": w.meeting, "to": "dana@example.org"}),
    ] {
        assert!(w.s.run("calendar.forward", &v).is_err());
    }
    assert!(outbox(&w.s).is_empty() && w.s.mailbox.event_changes.is_empty());
}

/// A series with three days changed on its server (the 22nd of October moved to the 23rd, the 29th
/// two hours later and named in UTC, 12 November private) and one deleted, 5 November. And an
/// appointment whose uid only looks like a day of it.
fn with_changed_days(private: bool) -> String {
    let class = if private { "CLASS:PRIVATE\r\n" } else { "" };
    let series = SERIES.replace("RRULE", &format!("{class}EXDATE;TZID=America/New_York:20261105T100000\r\nRRULE"));
    let moved = "END:VEVENT\r\nBEGIN:VEVENT\r\nUID:series\r\nRECURRENCE-ID;TZID=America/New_York:20261022T100000\r\nSUMMARY:Weekly, moved\r\n\
        DTSTART;TZID=America/New_York:20261023T150000\r\nDTEND;TZID=America/New_York:20261023T160000\r\n\
        ORGANIZER;CN=Bo Marsh:mailto:bo@example.org\r\nATTENDEE;CN=Ada:mailto:ada@example.org\r\nBEGIN:VALARM\r\nACTION:DISPLAY\r\nTRIGGER:-PT5M\r\nEND:VALARM\r\n\
        END:VEVENT\r\nBEGIN:VEVENT\r\nUID:series\r\nRECURRENCE-ID:20261029T140000Z\r\nSUMMARY:Weekly, later\r\n\
        DTSTART:20261029T160000Z\r\nDTEND:20261029T170000Z\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:series\r\n\
        RECURRENCE-ID;TZID=America/New_York:20261112T100000\r\nSUMMARY:Doctor\r\nCLASS:PRIVATE\r\n\
        DTSTART:20261112T180000Z\r\nDTEND:20261112T190000Z\r\nEND:VEVENT\r\nBEGIN:VEVENT\r\nUID:series#notes\r\nSUMMARY:Notes\r\n\
        DTSTART:20261201T180000Z\r\nDTEND:20261201T190000Z\r\n";
    ics("", &format!("{series}{moved}"))
}

/// The days of a series that were changed on the server go with it when it is forwarded, as changed
/// days of the series. A day deleted there doesn't, nor one that is private in a series that isn't.
#[test]
fn a_forwarded_series_takes_its_moved_days_along_and_not_its_deleted_ones() {
    for private in [false, true] {
        let mut w = world("IMAP");
        let account = w.account;
        apply(&mut w.s, account, None, vec![read(vec![change("s.ics", "\"2\"", &with_changed_days(private))], true, false, "token-2")]);
        assert_eq!(w.s.mailbox.event(w.series).unwrap().exceptions.len(), 4);
        w.s.run("calendar.forward", &json!({"id": w.series, "to": "dana@example.org", "send": true})).unwrap();
        let text = String::from_utf8_lossy(&outbox(&w.s)[0].attachments[0].data).into_owned();
        assert!(!text.contains("ATTENDEE") && !text.contains("VALARM") && !text.contains("Notes"), "{text}");
        assert_eq!(text.contains("Doctor"), private, "{text}");
        // One series for another program: the changed days have its UID, and are not skipped by it.
        let days = 2 + usize::from(private);
        assert_eq!(text.matches("UID:series\r\n").count(), 1 + days, "{text}");
        assert_eq!(text.matches("RECURRENCE-ID;TZID=America/New_York:").count(), days, "{text}");
        assert!(text.contains("RECURRENCE-ID;TZID=America/New_York:20261029T100000"), "{text}");
        assert_eq!(text.contains("EXDATE;TZID=America/New_York:20261112T100000"), !private, "{text}");
        assert!(text.contains("EXDATE;TZID=America/New_York:20261105T100000") && text.matches("EXDATE").count() == 4 - days, "{text}");
        // And read back it is what it was.
        let events = mailcraft_ical::parse(&text, &|_| 0).events;
        let mut skipped = events.iter().find(|e| e.recurrence.is_some()).unwrap().exceptions.clone();
        skipped.sort();
        assert_eq!(skipped.iter().map(|d| d.iso()).collect::<Vec<_>>(), ["2026-10-22", "2026-10-29", "2026-11-05", "2026-11-12"]);
        let start = |title: &str| events.iter().find(|e| e.title == title).unwrap().start.iso();
        assert!(start("Weekly, moved").starts_with("2026-10-23T19:00"), "{text}");
        assert!(start("Weekly, later").starts_with("2026-10-29T16:00"), "{text}");
    }
}

fn calendar_of(events: &str) -> String {
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\n{events}END:VCALENDAR\r\n")
}

/// The file a series goes out as, when it is forwarded from what `text` brought: by a calendar
/// server, or by importing it.
fn forwarded(dav: bool, text: &str, meddle: &dyn Fn(&mut mailcraft_model::Event)) -> Result<String, String> {
    let mut w = world("IMAP");
    let account = w.account;
    if dav {
        // (Each UID has an address of its own.)
        let parts = text.split("<next>").enumerate().map(|(n, part)| change(&format!("f{n}.ics"), "\"1\"", &calendar_of(part))).collect();
        apply(&mut w.s, account, None, vec![read(parts, true, false, "token-2")]);
    } else {
        let data = crate::cmd::base64_encode(calendar_of(&text.replace("<next>", "")).as_bytes());
        w.s.run("file.import", &json!({"name": "c.ics", "data": data})).unwrap();
    }
    let ids: Vec<Id> = w.s.mailbox.events.values().filter(|e| e.uid.starts_with("far")).map(|e| e.id).collect();
    for id in &ids {
        meddle(w.s.mailbox.event_mut(*id).unwrap());
    }
    let series = w.s.mailbox.events.values().find(|e| e.uid == "far" && e.recurrence.is_some()).unwrap().id;
    let sent = w.s.run("calendar.forward", &json!({"id": series, "to": "dana@example.org", "send": true}));
    let out = outbox(&w.s);
    assert_eq!(out.len(), usize::from(sent.is_ok()), "what is refused doesn't go");
    sent.map_err(|e| e.to_string())?;
    Ok(String::from_utf8_lossy(&out[0].attachments[0].data).into_owned())
}

fn vevent(lines: &str) -> String {
    format!("BEGIN:VEVENT\r\n{lines}\r\nEND:VEVENT\r\n")
}

/// An event that only has the name a changed day would have is somebody's own, and stays here: on a
/// day the series doesn't skip, and on one that was deleted.
#[test]
fn an_event_with_the_name_of_a_changed_day_is_not_forwarded_with_the_series() {
    for (start, rule, names) in [
        ("DTSTART:20261012T100000Z", "EXDATE:20261015T100000Z\r\n", ["20261014T100000Z", "20261015T100000Z", "20261015", "20261015T100000"]),
        ("DTSTART;VALUE=DATE:20261012", "EXDATE;VALUE=DATE:20261015\r\n", ["20261014", "20261015", "20261015T000000", "20261015T000000Z"]),
    ] {
        for name in names {
            let text = [
                vevent(&format!("UID:far\r\n{start}\r\n{rule}RRULE:FREQ=DAILY;COUNT=9")),
                vevent(&format!("UID:far#{name}\r\nSUMMARY:Clinic\r\nDESCRIPTION:Results\r\n{start}")),
            ]
            .join("<next>");
            for dav in [true, false] {
                let out = forwarded(dav, &text, &|_| {}).unwrap();
                assert!(!out.contains("Clinic") && !out.contains("Results") && !out.contains("RECURRENCE-ID"), "{dav} {name}: {out}");
                assert_eq!((out.matches("BEGIN:VEVENT").count(), out.matches("EXDATE").count()), (1, 1), "{dav} {name}: {out}");
            }
        }
    }
}

/// A changed day that names another organizer is of another meeting with the same UID, and stays
/// here; one that names the same, or nobody, is the series'.
#[test]
fn a_changed_day_of_another_organizers_meeting_is_not_forwarded_with_the_series() {
    let a = "ORGANIZER:mailto:ann@example.org\r\n";
    for (series, day, goes) in [
        (a, "ORGANIZER:mailto:ben@example.org\r\n", false),
        ("", "ORGANIZER:mailto:ben@example.org\r\n", false),
        (a, "ORGANIZER:MAILTO:Ann@Example.org\r\n", true),
        (a, "", true),
        ("", "", true),
    ] {
        let text = [
            vevent(&format!("UID:far\r\n{series}DTSTART:20261012T140000Z\r\nRRULE:FREQ=DAILY;COUNT=20\r\nEXDATE:20261022T140000Z")),
            vevent(&format!("UID:far\r\n{day}RECURRENCE-ID:20261022T140000Z\r\nSUMMARY:Clinic\r\nDESCRIPTION:Results\r\nDTSTART:20261022T150000Z")),
        ]
        .concat();
        let out = forwarded(false, &text, &|_| {}).unwrap();
        assert_eq!((out.contains("Clinic"), out.contains("Results"), out.contains("RECURRENCE-ID")), (goes, goes, goes), "{series}{day}: {out}");
        assert_eq!(out.contains("EXDATE:20261022T140000Z"), !goes, "{series}{day}: {out}");
    }
}

/// More changed days than go in one mail: it is said, and no series goes that skips them.
#[test]
fn a_series_with_too_many_changed_days_is_not_forwarded_without_them() {
    let first = mailcraft_time::Date::new(2026, 10, 12).unwrap();
    let with = |count: i64| {
        let days: String = (0..count)
            .map(|n| first.add_days(n).iso().replace('-', ""))
            .map(|day| vevent(&format!("UID:far\r\nRECURRENCE-ID:{day}T100000Z\r\nSUMMARY:Moved\r\nDTSTART:{day}T120000Z")))
            .collect();
        forwarded(false, &format!("{}{days}", vevent("UID:far\r\nDTSTART:20261012T100000Z\r\nRRULE:FREQ=DAILY")), &|_| {})
    };
    assert_eq!(with(1_000).unwrap().matches("SUMMARY:Moved").count(), 1_000);
    assert!(with(1_001).unwrap_err().contains("this series has too many changed days"));
}

/// A changed day named by the clock of another zone is the day it names, and not the one after,
/// which was cancelled. Where the instant it names isn't known any more (a file imported by an
/// older version), it is left out.
#[test]
fn a_changed_day_named_in_another_zone_never_brings_back_a_cancelled_one() {
    let text = [
        vevent("UID:far\r\nDTSTART:20261012T230000Z\r\nRRULE:FREQ=DAILY;COUNT=9\r\nEXDATE:20261013T230000Z"),
        vevent("UID:far\r\nRECURRENCE-ID;TZID=Asia/Tokyo:20261013T080000\r\nSUMMARY:Moved\r\nDTSTART:20261013T010000Z"),
    ]
    .concat();
    for dav in [true, false] {
        let out = forwarded(dav, &text, &|_| {}).unwrap();
        assert!(out.contains("RECURRENCE-ID:20261012T230000Z") && out.contains("SUMMARY:Moved"), "{dav}: {out}");
        assert!(out.contains("EXDATE:20261013T230000Z") && out.matches("EXDATE").count() == 1, "{dav}: {out}");
        let out = forwarded(dav, &text, &|e| e.origin.original = None).unwrap();
        assert!(!out.contains("RECURRENCE-ID") && !out.contains("Moved") && out.matches("EXDATE").count() == 2, "{dav}: {out}");
    }
}

/// A saved calendar names a changed day as the mailbox does: taken in again it is the same event,
/// not the meeting a second time.
#[test]
fn a_saved_calendar_with_changed_days_comes_back_as_what_is_here() {
    let mut s = Session::at(mailcraft_model::Mailbox::with_local_account("", ""), NOW, 0);
    let import = |s: &mut Session, text: &str| {
        s.run("file.import", &json!({"name": "c.ics", "data": crate::cmd::base64_encode(text.as_bytes())})).unwrap();
        s.mailbox.events.len()
    };
    let before = s.mailbox.events.len();
    assert_eq!(import(&mut s, &with_changed_days(false)), before + 5);
    let series = s.mailbox.events.values().find(|e| e.uid == "series").map(|e| e.id).unwrap();
    let saved = |s: &mut Session, v: Value| {
        let answer = s.run("file.exportCalendar", &v).unwrap();
        String::from_utf8(crate::cmd::base64_decode(answer["data"].as_str().unwrap()).unwrap()).unwrap()
    };
    let (one, all) = (saved(&mut s, json!({"id": series})), saved(&mut s, json!({})));
    let lines = |text: &str, name: &str| text.lines().filter(|l| l.starts_with(name)).map(str::to_string).collect::<Vec<_>>();
    assert_eq!(lines(&one, "UID:"), ["UID:series"]);
    for uid in ["UID:series", "UID:series#20261022T100000", "UID:series#20261029T140000Z", "UID:series#20261112T100000", "UID:series#notes"] {
        assert_eq!(lines(&all, uid).iter().filter(|l| *l == uid).count(), 1, "{uid}: {all}");
    }
    for text in [&one, &all] {
        assert!(lines(text, "EXDATE").len() == 4 && lines(text, "RECURRENCE-ID").is_empty(), "{text}");
        assert_eq!(import(&mut s, text), before + 5, "nothing is there twice");
    }
}

/// An appointment and a series of the owner's own on the server, with nobody invited: what may be
/// changed there.
const PLAIN: &str = "UID:plain\r\nSUMMARY:Dentist\r\nDTSTART:20261017T140000Z\r\nDTEND:20261017T150000Z\r\nCATEGORIES:Travel\r\n";
const REPEATS: &str = "UID:repeats\r\nSUMMARY:Gym\r\nDTSTART:20261015T180000Z\r\nDTEND:20261015T190000Z\r\nRRULE:FREQ=WEEKLY;COUNT=8\r\n";

/// The same with changes sent to the calendar server (`MAILCRAFT_DAV=1`): what a command leaves
/// waiting is what the next run sends, all of it; a change of the server's events here always waits
/// to be sent; and nobody is written to by mail about what the server is told.
#[test]
fn with_changes_sent_every_command_that_changes_the_servers_events_is_sent_whole() {
    let more = [("p.ics", PLAIN), ("r.ics", REPEATS)];
    let mut wrong: Vec<String> = Vec::new();
    let mut what: std::collections::BTreeMap<&str, std::collections::BTreeSet<String>> = Default::default();
    for which in KINDS {
        let registry = Session::at(mailcraft_model::Mailbox::default(), NOW, 0).registry;
        let ids: Vec<&str> = registry.all().iter().map(|spec| spec.id).collect();
        for id in ids.into_iter().filter(|id| id.starts_with("calendar.") || id.starts_with("category.")) {
            let first = world_in(which, Some(&more)).0;
            let find = |uid: &str| first.s.mailbox.events.values().find(|e| e.uid == uid).map(|e| e.id).unwrap();
            let names = [(first.meeting, "meeting"), (first.own, "own"), (first.series, "series"), (first.local, "local")];
            let names: Vec<(Id, &str)> = names.into_iter().chain([(find("plain"), "plain"), (find("repeats"), "repeats")]).collect();
            // What is run without them, and the same of the events that may be changed.
            let mut all: Vec<(usize, Value)> = cases(id, &first, which).into_iter().map(|(params, _)| params).enumerate().collect();
            for (nth, params) in all.clone() {
                let swaps = |from: Id, to: &str| {
                    let mut v = params.clone();
                    let at = if v["items"].is_array() { v.pointer_mut("/items/0/id") } else { v.get_mut("id") };
                    at.filter(|at| at.as_u64() == Some(from)).map(|at| *at = find(to).into()).map(|()| (nth, v))
                };
                all.extend([swaps(first.meeting, "plain"), swaps(first.series, "repeats")].into_iter().flatten());
            }
            for (nth, params) in all {
                let (mut w, _kept) = world_in(which, Some(&more));
                let as_listed = params == cases(id, &w, which).swap_remove(nth).0;
                let then = cases(id, &w, which).swap_remove(nth).1;
                let (calendar, account) = (w.calendar, w.account);
                let before = servers(&w.s, calendar);
                let said = w.s.run(id, &params);
                let mut after = servers(&w.s, calendar);
                if matches!(id, "category.rename" | "category.remove") {
                    for (now, was) in after.iter_mut().zip(&before) {
                        // (As above, where the server's copy can't be changed.)
                        if !was.attendees.is_empty() || was.recurrence.is_some() {
                            now.categories.clone_from(&was.categories);
                        }
                    }
                }
                let mailed = outbox(&w.s).len();
                let waiting = w.s.mailbox.event_changes.clone();
                let asked = w.s.run("sync.davRequest", &json!({"account": account})).unwrap()["ask"].clone();
                let count = |key: &str| asked[key].as_array().map_or(0, Vec::len);
                let goes: Vec<&str> = ["creates", "updates", "deletes", "answers"].into_iter().flat_map(|key| vec![key; count(key)]).collect();
                let name = params["id"].as_u64().or(params["items"][0]["id"].as_u64()).and_then(|id| names.iter().find(|(have, _)| *have == id));
                let did = match (&said, goes.as_slice()) {
                    (Err(_), _) => "refused".to_string(),
                    (Ok(_), []) if mailed > 0 => "mailed".into(),
                    (Ok(_), []) => "here".into(),
                    (Ok(_), goes) => goes.join("+"),
                };
                if !goes.is_empty() {
                    // Nobody is invited by what is made there, and taken back nothing of it waits.
                    if asked["creates"].as_array().unwrap().iter().any(|c| c.to_string().contains("ATTENDEE") || c.to_string().contains("ORGANIZER"))
                    {
                        wrong.push(format!("{which}: {id} {params}: made there with people: {asked}"));
                    }
                    let (mut back, _kept) = world_in(which, Some(&more));
                    back.s.run(id, &params).unwrap();
                    back.s.run("edit.undo", &json!({})).unwrap();
                    if !back.s.mailbox.event_changes.is_empty() || servers(&back.s, calendar) != before {
                        wrong.push(format!("{which}: {id} {params}: undone, and not all of it"));
                    }
                }
                let part = if params["scope"] == "occurrence" { ", one day" } else { "" };
                what.entry(id).or_default().insert(format!("{}{part}: {did}", name.map_or("-", |(_, name)| name)));
                let mut says = |what: &str| wrong.push(format!("{which}: {id} {params}: {what}: {said:?} {waiting:?}"));
                if waiting.len() != goes.len() || waiting.iter().any(|c| c.account != account) {
                    says("a change waits that the next run doesn't send");
                }
                if said.is_err() && (!waiting.is_empty() || mailed > 0 || after != before) {
                    says("refused, and something came of it");
                }
                if after != before && waiting.is_empty() {
                    says("the server's events changed here alone");
                }
                if mailed > usize::from(waiting.is_empty()) {
                    says("mailed as well");
                }
                // What is done here by design is what it is with nothing sent (but for what these two
                // say of the calendar: that it can be changed, and that it takes the answer).
                let looks = as_listed && !matches!(id, "calendar.calendars" | "calendar.invitation");
                if looks && said.is_ok() && did == "here" && !matches!(&then, Then::Did(done) if done(&w.s, said.as_ref().unwrap())) {
                    says("nothing came of it");
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    // And which do send something, of which events.
    let sent = |did: &&String| ["creates", "updates", "deletes", "answers"].iter().any(|key| did.ends_with(key));
    let sent = what.iter().map(|(id, did)| (*id, did.iter().filter(sent).map(String::as_str).collect::<Vec<_>>().join(", ")));
    let sent: Vec<(&str, String)> = sent.filter(|(_, did)| !did.is_empty()).collect();
    let want = [
        ("calendar.categorize", "plain: updates"),
        ("calendar.copy", "local: creates, meeting: creates, plain: creates"),
        ("calendar.delete", "plain: deletes, repeats: deletes"),
        ("calendar.edit", "plain: updates"),
        ("calendar.move", "plain: updates"),
        ("calendar.new", "-: creates"),
        ("calendar.private", "plain: updates"),
        ("calendar.reminder", "plain: updates"),
        ("calendar.respond", "-: answers, meeting: answers, series: answers"),
        ("category.remove", "-: updates"),
        ("category.rename", "-: updates"),
    ];
    assert_eq!(sent, want.map(|(id, did)| (id, did.to_string())));
}
