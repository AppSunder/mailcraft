// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! A Microsoft message listed but not downloaded is answered where it asks for replies (#2835).

use mailcraft_model::sync::ServerMessage;
use mailcraft_model::{FolderKind, Message, ServerFolder};
use serde_json::json;

use super::*;
use crate::Session;

const OWNER: &str = "owner@example.org";
const VISITOR: &str = "visitor@example.net";

/// A session with a Microsoft account whose Inbox is the server's folder `F`; the account's id.
fn session() -> (Session, Id) {
    let mut s = Session::empty();
    let account = s.run("account.add", &json!({"email": OWNER, "kind": "microsoft"})).unwrap()["id"].as_u64().unwrap();
    let inbox = s.mailbox.folder_of_kind(account, FolderKind::Inbox).unwrap();
    s.mailbox.folder_mut(inbox).unwrap().server = Some(ServerFolder { id: "F".into(), ..Default::default() });
    (s, account)
}

/// The server lists a contact form that sends as the mailbox itself, with `reply_to` said of it.
fn list(s: &mut Session, account: Id, reply_to: Option<&[&str]>) {
    let page = MessagePage {
        folder: "F".into(),
        messages: vec![GraphMessage {
            server: ServerMessage { id: "E1".into(), folder: "F".into(), ..Default::default() },
            subject: "Contact form".into(),
            from: Address::new("", OWNER),
            to: vec![Address::new("", OWNER)],
            reply_to: reply_to.map(|all| all.iter().map(|email| Address::new("", email)).collect()),
            ..Default::default()
        }],
        ..Default::default()
    };
    take_page(&mut s.mailbox, &mut ServerIndex::default(), account, &page, &mut Down::default());
}

fn listed(s: &Session) -> &Message {
    s.mailbox.messages.values().find(|m| m.subject == "Contact form").unwrap()
}

/// The To line of a reply to it.
fn reply(s: &mut Session) -> String {
    let id = listed(s).id;
    s.run("mail.reply", &json!({"id": id})).unwrap();
    s.compose.take().unwrap().to
}

#[test]
fn a_listed_message_is_answered_at_its_reply_to_before_it_is_downloaded() {
    let (mut s, account) = session();
    list(&mut s, account, Some(&[VISITOR]));
    assert!(listed(&s).unfetched);
    assert_eq!(reply(&mut s), VISITOR);
}

#[test]
fn one_listed_before_learns_its_reply_to_from_a_later_listing_and_keeps_it_when_nothing_is_said() {
    let (mut s, account) = session();
    list(&mut s, account, None);
    assert_eq!(reply(&mut s), OWNER, "nothing said of it");
    list(&mut s, account, Some(&[VISITOR]));
    assert_eq!(reply(&mut s), VISITOR);
    list(&mut s, account, None);
    assert_eq!(reply(&mut s), VISITOR);
}

#[test]
fn a_downloaded_message_keeps_the_reply_to_of_its_own_header() {
    let (mut s, account) = session();
    list(&mut s, account, None);
    let id = listed(&s).id;
    let m = s.mailbox.message_mut(id).unwrap();
    (m.unfetched, m.reply_to) = (false, vec![Address::new("", VISITOR)]);
    list(&mut s, account, Some(&["elsewhere@example.net"]));
    assert_eq!(reply(&mut s), VISITOR);
}
