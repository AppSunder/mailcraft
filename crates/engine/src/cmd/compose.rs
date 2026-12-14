// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Writing mail: new messages, replies, forwards, drafts, sending.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use mailcraft_mime_model::rich::{Img, to_html_with};
use mailcraft_model::rich::RichText;
use mailcraft_model::signature::Picture;
use mailcraft_model::sync::{DirectoryKind, DirectoryPerson, DraftKind, DraftOf, DraftState, MAX_CHECK_NAMES, MAX_RESOLVE_PEOPLE, ServerDraft};
use mailcraft_model::{
    AccountKind, Address, Answers, Attachment, Body, FlagStatus, FolderKind, FollowUp, Id, Importance, MAX_FOLLOW_UP_AHEAD, Message, NOT_DOWNLOADED,
    NOT_DOWNLOADED_NOTE, RichBody, Signature, format_list, is_valid_email,
};
use serde_json::{Value, json};

use super::encrypting::{SEALED_DRAFT, SERVER_SEALED_DRAFT};
use super::followup::FollowUpPlan;
use super::zimbra_mail::SENDING_NOT_BUILT;
use super::{bad, base64_decode, done, fail, needs_compose, needs_message, source};
use crate::session::SubjectStep;
use crate::{BodyFormat, CmdError, CmdResult, CommandSpec, Compose, ComposeMode, InsertedSignature, Quote, Session, p};

/// Largest single attachment and most attachments on one message.
/// The most bytes one attachment may have, and the most the messages forwarded whole together.
pub const MAX_ATTACHMENT: usize = 64 << 20;
const MAX_ATTACHMENTS: usize = 200;

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("mail.new", "New Email", "Home › New", new)
            .pure()
            .key("Mod+N")
            .params(
                r#"{"to"?: string, "cc"?: string, "bcc"?: string, "subject"?: string, "body"?: string, "account"?: number, "from"?: string (one of the account's sender addresses, account.senderAddresses; default: its own), "mailto"?: string (a mailto: link: its recipients, subject and body start the message, and nothing else in it is used)}"#,
            ),
        CommandSpec::new("mail.reply", "Reply", "Home › Respond", reply).pure().key("Mod+R").params(REPLY).selection(needs_message),
        CommandSpec::new("mail.replyAll", "Reply All", "Home › Respond", reply_all).pure().key("Mod+Shift+R").params(REPLY).selection(needs_message),
        CommandSpec::new("mail.replyAndDelete", "Reply and Delete", "Home › Respond", reply_and_delete)
            .params(r#"{"id"?: number, "window"?: number} (default: the selected message; `window`: as for Reply) — Reply, and the original goes to its account's Deleted Items; one there already stays (never deleted for good). A message being written stays open beside it, as it is, and its id is answered as `compose` (#286). An `id` that is null or isn't an id, or `ids` naming other than one message, is refused"#)
            .selection(super::needs_message),
        CommandSpec::new("mail.forward", "Forward", "Home › Respond", forward).pure().key("Mod+F").params(FORWARD).selection(needs_forwardable),
        CommandSpec::new("mail.forwardAsAttachment", "Forward as Attachment", "Home › Respond", forward_as_attachment)
            .pure()
            .key("Mod+Alt+F")
            .params(FORWARD)
            .selection(needs_forwardable),
        CommandSpec::new("mail.editDraft", "Open Draft", "Mail", edit_draft).pure().params(SOURCE).selection(needs_message),
        CommandSpec::new("mail.resend", "Resend Message", "Home › Actions", resend)
            .pure()
            .params(r#"{"id"?: number} (default: the selected message) — a message the owner sent, opened again as a new message to send: its recipients, subject, text and files, nothing sent until Send. A message being written stays open beside it, as it is, and its id is answered as `compose` (#286). An `id` that is null or isn't an id, or `ids` naming other than one message, is refused"#)
            .selection(needs_message),
        CommandSpec::new("compose.set", "Edit Message", "Message", set)
            .pure()
            .params(r#"{"to"?: string, "cc"?: string, "bcc"?: string, "subject"?: string, "body"?: string, "importance"?: "low"|"normal"|"high", "account"?: number, "from"?: string (the address it is from: the account's own, or one of its sender addresses, account.senderAddresses; "" for its own. Another account without `from` sends from that one's own)}"#)
            .when_writing(needs_compose),
        CommandSpec::new("compose.replaceSubject", "Replace Subject Text", "Message", replace_subject)
            .pure()
            .params(r#"{"from": number, "to": number, "expected": string, "text": string} — replace the expected text at [from, to) in the Subject as one undo step (`compose.undo`). Offsets count characters. Each string is on one line and at most 256 characters. A stale range or different text leaves the Subject alone"#)
            .when_writing(needs_compose),
        CommandSpec::new("compose.attach", "Attach File", "Message › Include", attach)
            .pure()
            .params(r#"{"path": string} | {"name": string, "data": base64}, "mime"?: string"#)
            .when_writing(needs_compose),
        CommandSpec::new("compose.attachItem", "Attach Item", "Insert › Include", attach_item::attach_item)
            .pure()
            .params(r#"{"id": number} — a message, attached whole as an .eml file (no Bcc, none of the owner's marks)"#)
            .when_writing(needs_compose),
        CommandSpec::new("insert.businessCard", "Contact Card", "Insert › Include", attach_item::business_card)
            .pure()
            .params(r#"{"id": number} — a contact, attached as a vCard (.vcf) file"#)
            .when_writing(needs_compose),
        CommandSpec::new("compose.removeForwardHeaders", "Remove Forwarded Headers", "Message", remove_forward_headers)
            .pure()
            .when_writing(has_forward_headers),
        CommandSpec::new("compose.removeAttachment", "Remove Attachment", "Message › Include", remove_attachment).pure().params(r#"{"index": number}"#).when_writing(needs_compose),
        CommandSpec::new("compose.signature", "Signature", "Message › Include", signature).pure().params(r#"{"name"?: string} (default: the account's signature)"#).when_writing(needs_compose),
        CommandSpec::new("compose.signatureAsText", "Edit Signature as Text", "Message › Include", signature_as_text)
            .pure()
            .params(r#"{"value": bool} (true: an HTML signature's simpler copy is shown and sent in place of the HTML; false: the HTML again, while that copy is unedited)"#)
            .when_writing(needs_compose),
        CommandSpec::new("compose.checkNames", "Check Names", "Message › Names", check_names)
            .pure()
            .key("Mod+K")
            .params(r#"{"found"?: {name: [{"name": string, "email": string, "kind"?: "mailbox"|"list"|"contact"|"group"|"publicFolder"|"other", "company"?, "department"?, "title"?}]} (the people an Exchange server account's address list has for each name, looked up by the window), "more"?: [name] (names the address list has more people for than `found` lists: never put in by themselves, always a choice), "pick"?: {name: {"name": string, "email": string}} (the one chosen for a name of `choices`)} — replaces each name typed on the recipient lines with the one person it stands for, among the contacts and the people `found` gives for it; a name left is kept as it was typed. Answers `unresolved` (the names with nobody or several), `choices` (for a name with several: who they are, for the owner to choose one, given back as `pick`), `picked` (the names of `pick` that were still on the lines and were put in) and `directory` (the message's account has an address list to look names up in)"#)
            .when_writing(needs_compose),
        CommandSpec::new("compose.suggest", "Suggest Recipients", "Message › Names", suggest_command)
            .pure()
            .params(r#"{"query": string, "limit"?: 1-20} — answers who the start of a name or address could be, those written to most often first (Sent Items and the Outbox; an incoming From is not a send), then favourites and other contacts before anyone only seen in mail. The owner's own addresses are included. Junk E-mail and Drafts are left out, and a date after now counts as now"#),
        CommandSpec::new("compose.replyTo", "Direct Replies To", "Options › More Options", reply_to)
            .pure()
            .params(r#"{"value": string} — the addresses replies to the message being written go to (its `Reply-To` line), separated by `;` or `,`, at most 20; "" sends replies to the sender again. Each must be an e-mail address"#)
            .when_writing(needs_compose),
        CommandSpec::new("compose.readReceipt", "Request a Read Receipt", "Options › Tracking", read_receipt)
            .pure()
            .params(r#"{"value"?: bool} (default: the other way round) — whether the message being written asks for a read receipt: `Disposition-Notification-To` naming its sender, or Exchange's flag for one. Kept with its draft. MailCraft only ever asks for receipts: it never answers a request in mail that comes in"#)
            .when_writing(needs_compose),
        CommandSpec::new("compose.deliveryReceipt", "Request a Delivery Receipt", "Options › Tracking", delivery_receipt)
            .pure()
            .params(r#"{"value"?: bool} (default: the other way round) — whether the message being written asks for a delivery receipt. Kept with its draft, off until asked. A Microsoft account sets `isDeliveryReceiptRequested`; an Exchange server account sets `IsDeliveryReceiptRequested`; an IMAP account asks with SMTP delivery status notifications (RFC 3461) when the server offers them, and otherwise the message is sent and the owner is told. A JMAP account does not ask yet, and the owner is told when the message is sent. MailCraft only ever asks: it never answers a receipt that comes in"#)
            .when_writing(needs_compose),
        CommandSpec::new("compose.followUp", "Follow Up", "Message › Tags", super::followup::compose_follow_up)
            .pure()
            .when_writing(needs_compose)
            .params(r#"{"days": 1-365 | "at": number | "YYYY-MM-DDTHH:MM", or "clear": true} — remind me if nobody replies: once the message has gone, after that many days (or at that time), if nobody it went to has replied in its conversation by then, a reminder is raised and the message flagged; a reply is noticed when the time comes, and then there is no reminder. Kept on this computer only"#),
        CommandSpec::new("compose.highImportance", "High Importance", "Message › Tags", high_importance).pure().when_writing(needs_compose),
        CommandSpec::new("compose.lowImportance", "Low Importance", "Message › Tags", low_importance).pure().when_writing(needs_compose),
        CommandSpec::new("compose.send", "Send", "Message", send)
            .key("Mod+Enter / Alt+S")
            .params(r#"{"confirmed"?: true, "moveToBcc"?: true} — a message with a send warning (#509: a recipient one character from somebody the owner writes to, or 5 or more people outside the organisation, at 2 or more domains, who would see each other in To and Cc) is refused, and stays as it is being written, unless `confirmed` sends it anyway or `moveToBcc` moves those people to Bcc first. The window asks the owner which; an agent's send is asked about in the window, whatever it says"#)
            .when_writing(needs_compose),
        CommandSpec::new("compose.saveDraft", "Save Draft", "Message", save_draft).key("Mod+S").when_writing(needs_compose),
        CommandSpec::new("compose.close", "Close Message", "Message", close)
            .pure()
            .key("Escape")
            .params(r#"{"discard"?: true, "compose"?: number} (a message with changes that aren't saved is saved to Drafts first, unless `discard`, which also takes out of Drafts what only the background saves put there; `compose`: which message being written, default the current one; the one put aside last is current after it)"#)
            .when_writing(needs_compose),
        CommandSpec::new("compose.discard", "Discard", "Message", discard).when_writing(needs_compose),
        CommandSpec::new("compose.popOut", "Pop Out", "Message", pop_out)
            .pure()
            .params(r#"{"compose"?: number} (default: the current one, the reading pane's) — the message being written goes into a window of its own, as it is: nothing of it changes, and the reading pane is free again. The window does it (answered as `window`); a host without windows (the command line, headless MCP) leaves it where it is. Its id is answered as `compose`"#)
            .when_writing(needs_compose),
    ]
}

const SOURCE: &str = r#"{"id"?: number} (default: the selected message; a message being written stays open beside it, and its id is answered as `compose`, #286). An `id` that is null or isn't an id, or `ids` naming other than one message, is refused"#;

const REPLY: &str = r#"{"id"?: number, "window"?: number} (default: the selected message; a message being written stays open beside it, and its id is answered as `compose`, #286; `window`: the number of the window of its own it is answered from, else the reading pane: the original is quoted as it was read there, and with only what every pane would show of it when it wasn't read there). An `id` that is null or isn't an id, or `ids` naming other than one message, is refused"#;

const FORWARD: &str = r#"{"id"?: number, "discard"?: bool, "window"?: number} | {"ids"?: [number], "discard"?: bool} (default: the selected messages; a message being written stays open beside it, and its id is answered as `compose`, #286; `discard` changes nothing; `window`, in either form: as for Reply, and only a number). An id of another kind or null, both, or any other parameter is refused. One message: Forward quotes it, Forward as Attachment attaches it whole as an .eml. Several, at most 200 and 64 MB together, are each attached whole as an .eml, in the message list's order, in a message from the account of the last one named (the one in focus), with no subject for the owner to write"#;

/// The commands that close the message being written (#442). Those that start another (New
/// Email, Reply, Forward, Open Draft, People's Email…: [`STARTING`]) open it beside this one,
/// which stays open (#286); the owner's is saved to Drafts first, unasked.
pub const LEAVING: [&str; 1] = ["compose.close"];

/// The commands that put another mailbox in place of this one, and close every message being
/// written with it (#470): each is saved to Drafts first, or the owner asked, as for [`LEAVING`].
pub const REPLACING: [&str; 2] = ["file.new", "file.open"];

/// The commands that open another message beside the one being written (#286). Run by the
/// owner, the one put aside is saved to Drafts first when it has changes ([`saves_first`]).
pub const STARTING: [&str; 15] = [
    "mail.new",
    "mail.reply",
    "mail.replyAll",
    "mail.replyAndDelete",
    "mail.forward",
    "mail.forwardAsAttachment",
    "mail.editDraft",
    "mail.resend",
    "compose.undoSend",
    "people.email",
    "people.forward",
    "calendar.email",
    "calendar.contactAttendees",
    "calendar.respondEmail",
    "tasks.statusReport",
];

/// Whether `id` closes a message being written: [`LEAVING`] or [`REPLACING`].
pub fn leaves(id: &str) -> bool {
    LEAVING.contains(&id) || REPLACING.contains(&id)
}

/// The messages being written that running `id` with `params` closes: the one it names
/// (`compose`), else the current one, for [`LEAVING`]; every one for [`REPLACING`].
pub fn closed_by<'a>(s: &'a Session, id: &str, params: &Value) -> Vec<&'a Compose> {
    if REPLACING.contains(&id) {
        s.all_composing().collect()
    } else if LEAVING.contains(&id) {
        s.compose_named(params).into_iter().collect()
    } else {
        Vec::new()
    }
}

/// Whether what is written in `c` isn't all in Drafts: changed since it was saved, or, for an
/// agent, its draft is gone (#494).
fn unsaved_for(s: &Session, c: &Compose) -> bool {
    c.dirty || (s.agent.is_some() && draft_gone(s, c))
}

/// The messages being written that running `id` saves to Drafts first (#442), by their ids: those
/// it closes ([`closed_by`]) that have changes that aren't saved, unless the caller let them go
/// (`discard`). Nobody who calls a command (an agent, a script) is asked, so [`Session::run`] runs
/// Save Draft first for each, as a step of its own: undoing what the command did never takes a
/// draft away. A save that fails fails the command, and nothing changes. (The window asks the
/// owner first.)
pub fn saves_first(s: &Session, id: &str, params: &Value) -> Vec<u64> {
    // The owner's message put aside for another is saved to Drafts first, unasked, so that what
    // is written is never only in memory (#286). An agent's opens behind it and touches nothing.
    if STARTING.contains(&id) {
        return match &s.compose {
            Some(c) if s.agent.is_none() && c.dirty => vec![c.id],
            _ => Vec::new(),
        };
    }
    if p::bool(params, "discard") == Some(true) {
        return Vec::new();
    }
    closed_by(s, id, params).into_iter().filter(|c| unsaved_for(s, c)).map(|c| c.id).collect()
}

/// Whether the draft the message being written was last saved as is no longer there (#494): an
/// agent's undo took it away, or it was deleted for good. What is written is then saved nowhere,
/// and an agent's command that leaves it saves it to Drafts again first.
pub fn draft_gone(s: &Session, c: &Compose) -> bool {
    c.draft.is_some_and(|d| s.mailbox.message(d).is_none())
}

/// The draft the message being written was last saved as, while that is a draft: one another program
/// sent meanwhile is a message sent, never written over nor deleted from here (#1523).
fn draft_still(s: &Session, c: &Compose) -> Option<Id> {
    c.draft.filter(|d| s.mailbox.message(*d).is_some_and(|m| m.draft))
}

/// Whether the owner is asked before `c` is closed: changed since it was saved, its draft gone
/// (#494), or in Drafts only by the background saves, which Don't Save takes out again (#286).
pub fn unsaved(s: &Session, c: &Compose) -> bool {
    c.dirty || c.autosaved || draft_gone(s, c)
}

fn compose_mut(s: &mut Session) -> Result<&mut Compose, CmdError> {
    s.compose.as_mut().ok_or_else(|| fail("no message is being written"))
}

/// The signature `name` names, else that of the sender address `from` when it has one of its
/// own (#797; a signature that is gone is passed over), else the account's for new messages, or
/// for replies and forwards when `reply`; `None` when that is none, or one with nothing in it.
fn chosen_signature(s: &Session, account: Id, from: &str, name: Option<&str>, reply: bool) -> Option<Signature> {
    if let Ok(mut warning) = s.signature_file_warning.lock() {
        *warning = None;
    }
    let a = s.mailbox.account(account);
    let own = a.and_then(|a| a.sender_address(from)).map(|x| x.signature.clone()).filter(|n| s.mailbox.signature(n).is_some());
    let name = name.map(str::to_string).or(own).or_else(|| a.map(|a| if reply { a.reply_signature().to_string() } else { a.signature.clone() }))?;
    if let Some(load) = &s.signature_file {
        match load(&name) {
            Ok(Some(signature)) => {
                return (!signature.plain().trim().is_empty() || !signature.pictures().is_empty() || signature.html().is_some()).then_some(signature);
            }
            Ok(None) => {}
            Err(why) => {
                if let Ok(mut warning) = s.signature_file_warning.lock() {
                    *warning = Some(why);
                }
            }
        }
    }
    s.mailbox.signature(&name).filter(|sig| !sig.plain().trim().is_empty() || !sig.pictures().is_empty() || sig.html().is_some()).cloned()
}

fn signature_file_warning(s: &Session) -> String {
    s.signature_file_warning.lock().ok().and_then(|mut w| w.take()).unwrap_or_default()
}

/// Put `sig` in the message as its signature (in place of the one there, else at `at`), or take
/// it out; and remember what went in, to tell later whether the owner has edited it.
fn put_signature(c: &mut Compose, sig: Option<&Signature>, at: usize) -> Result<(), CmdError> {
    let before = c.body.text().clone();
    c.body.put_signature(sig.map(Signature::body), at).map_err(|e| fail(e.to_string()))?;
    if c.body.text() != &before {
        c.note_body_edit();
    }
    c.signature = match (sig, c.body.text().signature()) {
        (Some(sig), Some(text)) => Some(InsertedSignature {
            name: sig.name.clone(),
            layout: sig.layout,
            pictures: sig.pictures().to_vec(),
            parts: Vec::new(),
            text,
            html: sig.html().map(str::to_string),
            as_text: false,
        }),
        _ => None,
    };
    Ok(())
}

/// A message starting with `sig` at `at`: how it starts is not a step to undo.
fn start_with(c: &mut Compose, sig: &Signature, at: usize) -> Result<(), CmdError> {
    put_signature(c, Some(sig), at)?;
    c.body = RichBody::new(c.body.text().clone());
    Ok(())
}

/// Whether `email` is one of the owner's: an account's own address or one of its sender
/// addresses (#797), whatever its letter case.
pub(crate) fn is_owners(s: &Session, email: &str) -> bool {
    s.mailbox.accounts.iter().any(|a| a.sends_as(email))
}

/// Whether `email` is an address of the sign-in that mail in `account` is answered from: the
/// account's own and its sender addresses, and for a shared mailbox and the account it is opened
/// through, each other's. Reply All leaves these out and keeps the owner's other accounts as any
/// other recipient, as Outlook does (#1874). Mail of an account that is gone: any of the owner's.
fn answers_as(s: &Session, account: Id, email: &str) -> bool {
    let Some(a) = s.mailbox.account(account) else { return is_owners(s, email) };
    let sign_in = a.shared_of.unwrap_or(a.id);
    s.mailbox.accounts.iter().any(|a| (a.id == sign_in || a.shared_of == Some(sign_in)) && a.sends_as(email))
}

/// Whether `email` is an address the account `account` sends from: its own, its sender
/// addresses, and those of the shared mailboxes opened through it (mail sent as one is kept in
/// the sender's own Sent Items). Mail in it from another of the owner's accounts is mail it
/// received (#1727).
fn sent_from(s: &Session, account: Id, email: &str) -> bool {
    s.mailbox.accounts.iter().any(|a| (a.id == account || a.shared_of == Some(account)) && a.sends_as(email))
}

/// Whether a Reply All to mail from `from`, answered from `account`, leaves `a` out of its recipients: the
/// addresses the reply is from, not those of the owner's other accounts; mail the owner sent skips every
/// owner address.
pub(crate) fn reply_all_skips(s: &Session, account: Id, from: &Address, a: &Address) -> bool {
    if is_owners(s, &from.email) { is_owners(s, &a.email) } else { answers_as(s, account, &a.email) }
}

/// An address for an error message: short, and without control characters.
fn shown_address(text: &str) -> String {
    text.trim().chars().filter(|ch| !ch.is_control()).take(80).collect()
}

/// The sender address `from` names for a message from `account`, as the account keeps it: `""`
/// for its own address (also when `from` is none, or the account's own).
fn sender_of(s: &Session, account: Id, from: Option<&str>) -> Result<String, CmdError> {
    let Some(from) = from.map(str::trim).filter(|f| !f.is_empty()) else { return Ok(String::new()) };
    let a = s.mailbox.account(account).ok_or_else(|| fail("add an account first (File › Add Account)"))?;
    if from.eq_ignore_ascii_case(a.email.trim()) {
        return Ok(String::new());
    }
    a.sender_address(from)
        .map(|x| x.email.clone())
        .ok_or_else(|| failed!("{address} isn't one of this account's sender addresses (add it in Account Settings)", address = shown_address(from)))
}

fn is_response(mode: ComposeMode) -> bool {
    matches!(mode, ComposeMode::Reply | ComposeMode::ReplyAll | ComposeMode::Forward)
}

fn new(s: &mut Session, v: &Value) -> CmdResult {
    let account =
        p::id(v, "account").filter(|a| s.mailbox.account(*a).is_some()).or_else(|| s.mailbox.folder(s.view.folder).map(|f| f.account)).unwrap_or(0);
    // A link clicked somewhere else says who the message is for and how it starts; what the
    // caller names itself comes first.
    let link = match p::str(v, "mailto") {
        Some(link) => mailcraft_mime::parse_mailto(link).ok_or_else(|| bad("`mailto` is a mailto: link"))?,
        None => mailcraft_mime::Mailto::default(),
    };
    let text = |key: &str, linked: String| p::str(v, key).map_or(linked, str::to_string);
    let body = text("body", link.body);
    let from = sender_of(s, account, p::str(v, "from"))?;
    let sig = chosen_signature(s, account, &from, None, false);
    let mut c = Compose {
        mode: ComposeMode::New,
        signature_file_warning: signature_file_warning(s),
        account,
        from,
        to: text("to", link.to.join("; ")),
        cc: text("cc", link.cc.join("; ")),
        bcc: text("bcc", link.bcc.join("; ")),
        subject: text("subject", link.subject),
        // A blank line, then the signature.
        body: RichBody::from_plain(&if sig.is_some() { format!("{body}\n") } else { body }),
        ..Default::default()
    };
    if let Some(sig) = &sig {
        let end = c.body.text().len();
        start_with(&mut c, sig, end)?;
    }
    let compose = s.open_compose(c)?;
    s.view.module = crate::Module::Mail;
    Ok(json!({"composing": true, "compose": compose}))
}

/// The message a command answers, forwards or opens again, whole: its body and its files in
/// memory, fetched from where the mailbox keeps them when they weren't (`Session::content`).
fn source_message(s: &Session, v: &Value) -> Result<Message, CmdError> {
    let id = p::message_strict(v)?.or(s.reading()).ok_or_else(|| fail("select a message first"))?;
    if s.mailbox.message(id).is_none() {
        return Err(failed!("no message with id {id}", id));
    }
    s.loaded_message(id).map(|m| Message::clone(&m))
}

/// The message a reply answers, with what the reply quotes of it in memory: its body and the
/// pictures its HTML shows (`Session::loaded_for_reply`); its other files stay where they are.
fn reply_source(s: &Session, v: &Value) -> Result<Message, CmdError> {
    let id = p::message_strict(v)?.or(s.reading()).ok_or_else(|| fail("select a message first"))?;
    if s.mailbox.message(id).is_none() {
        return Err(failed!("no message with id {id}", id));
    }
    s.loaded_for_reply(id).map(|m| Message::clone(&m))
}

/// `RE: subject`, unless it already starts that way.
pub(super) fn prefixed(prefix: &str, subject: &str) -> String {
    let lower = subject.trim_start().to_ascii_lowercase();
    if lower.starts_with(&format!("{}:", prefix.to_ascii_lowercase())) { subject.trim().to_string() } else { format!("{prefix}: {}", subject.trim()) }
}

/// The line that opens the quoted original in plain text, in English; a language has its own
/// (`-----Message d'origine-----`), which a draft reopening knows too.
const ORIGINAL: &str = "-----Original Message-----";

/// Where a plain-text quoted original starts, in characters: the blank line before its opening
/// line, in whichever interface language wrote it. `None` when the text has no such line. An HTML
/// original is not in the body, so this is only for a quote written into the text.
pub(super) fn plain_quote_start(text: &str) -> Option<usize> {
    let mut best: Option<usize> = None;
    for lang in mailcraft_i18n::Lang::ALL {
        let marker = format!("\n\n{}", lang.t(ORIGINAL));
        let Some(byte) = text.find(&marker) else { continue };
        let chars = text.get(..byte).map_or(0, |head| head.chars().count());
        best = Some(best.map_or(chars, |so_far| so_far.min(chars)));
    }
    best
}

/// The names of the header lines above a quoted original, with their colons, in the interface
/// language: the recipient reads them as the owner's program wrote them (French puts a narrow
/// no-break space before the colon: `De\u{202f}:`).
fn header_names(s: &Session) -> [&'static str; 5] {
    let lang = s.interface_language;
    [lang.t("From:"), lang.t("Sent:"), lang.t("To:"), lang.t("Cc:"), lang.t("Subject:")]
}

/// When the original was sent, as its header line says it.
fn sent_on(s: &Session, m: &Message) -> String {
    let at = s.local(m.date);
    s.date_time_said(at)
}

/// Most names a quoted `To:` or `Cc:` line carries; a message can list thousands.
const QUOTED_NAMES: usize = 100;

/// A recipient line for the quote under a reply or forward, cut after [`QUOTED_NAMES`] with a count.
fn quoted_list(list: &[Address]) -> String {
    let (mut line, more) = mailcraft_model::format_list_capped(list, QUOTED_NAMES);
    if more > 0 {
        line.push_str(&format!("; … (+{more})"));
    }
    line
}

/// The sender address a reply to, or forward of, `m` is from (#797). The delivery headers it reads
/// are in the message's header block, which a big mailbox keeps outside memory: brought in here,
/// and only for an account that has sender addresses.
fn reply_from(s: &Session, m: &Message) -> String {
    let Some(a) = s.mailbox.account(m.account) else { return String::new() };
    if a.sender_addresses().next().is_none() {
        return String::new();
    }
    match s.mailbox.messages.get(&m.id) {
        Some(whole) if !m.header_block.is_loaded() => a.reply_from(&s.with_header_block(whole.clone())),
        _ => a.reply_from(m),
    }
}

/// The original message under a reply or forward, as plain text.
fn quoted(s: &Session, m: &Message) -> String {
    let [from, sent, to, cc, subject] = header_names(s);
    let mut out = format!("\n\n{}\n", s.interface_language.t(ORIGINAL));
    out.push_str(&format!("{from} {}\n", m.from.full()));
    out.push_str(&format!("{sent} {}\n", sent_on(s, m)));
    if !m.to.is_empty() {
        out.push_str(&format!("{to} {}\n", quoted_list(&m.to)));
    }
    if !m.cc.is_empty() {
        out.push_str(&format!("{cc} {}\n", quoted_list(&m.cc)));
    }
    out.push_str(&format!("{subject} {}\n\n", m.subject));
    out.push_str(m.body.text.trim_end());
    out.push('\n');
    out
}

/// The quoted original as plain text for the text part of a message that carries it in HTML: what
/// its HTML reads as, under the opening line. Never the text alternative its sender wrote beside
/// it (the owner never saw that one, and it can say something else).
fn quote_text(marker: &str, quoted_html: &str) -> String {
    let text = mailcraft_html::quote_to_text(quoted_html);
    // (The rule above the header lines is for the eye.)
    let text = if after_generated_headers(quoted_html).is_some() { text.trim_start_matches('-') } else { &text };
    let text = text.trim();
    format!("\n\n{marker}\n{text}\n")
}

/// Where the quoted original starts in the HTML MailCraft writes; what is above it is the
/// owner's (a draft reopens on it).
pub(crate) const QUOTE_MARK: &str = "<div id=\"mailcraft-quote\">";

/// Boundaries of an unchanged HTML signature in a draft. The content is still untrusted and
/// cleaned on restoration, just as a quoted original is; the comments grant no permissions.
const SIGNATURE_START: &str = "<!--mailcraft-signature-->";
const SIGNATURE_END: &str = "<!--/mailcraft-signature-->";

// The header values are escaped before they are written, so only MailCraft's
// generated block can contain the closing delimiter before the original begins.
const QUOTE_HEADER: &str = "<hr style=\"border:none;border-top:solid #E1E1E1 1.0pt\"><div>";
const QUOTE_HEADER_END: &str = "</div><br>\r\n";
// Put where the header lines were once they are removed: a sibling (it adds no nesting to the
// original) that keeps matching markup at the start of the original from passing for them.
const NO_HEADERS: &str = "<div id=\"mailcraft-no-headers\"></div>";

fn forward_without_headers(q: &Quote) -> Option<&str> {
    if !q.forward {
        return None;
    }
    after_generated_headers(&q.html)
}

fn after_generated_headers(html: &str) -> Option<&str> {
    let header = html.strip_prefix(QUOTE_MARK)?.strip_prefix(QUOTE_HEADER)?;
    // (A draft that came back through IMAP or an import has its HTML's line ends made LF.)
    let (_, original) = header.split_once(QUOTE_HEADER_END.trim_end())?;
    original.strip_prefix("\r\n").or_else(|| original.strip_prefix('\n'))
}

fn has_forward_headers(s: &Session) -> Option<&'static str> {
    s.compose.as_ref().and_then(|c| c.quote.as_ref()).and_then(forward_without_headers).is_none().then_some("No forwarded headers")
}

fn remove_forward_headers(s: &mut Session, _: &Value) -> CmdResult {
    let marker = s.interface_language.t(ORIGINAL);
    let c = compose_mut(s)?;
    let Some(q) = &mut c.quote else { return Ok(json!({"removed": false})) };
    let Some(rest) = forward_without_headers(q) else { return Ok(json!({"removed": false})) };
    // The original stays at the depth it had, after a sentinel in the header lines' place.
    q.html = format!("{QUOTE_MARK}{NO_HEADERS}{rest}");
    q.text = quote_text(marker, &q.html);
    c.dirty = true;
    Ok(json!({"removed": true}))
}

/// The original under a reply or forward, in HTML: Outlook's header lines (written here, every
/// value escaped) and the original's look, without anything in it that runs, embeds or tracks
/// (`mailcraft_html::quotable`): it goes to other people, whose programs might run what ours never
/// would. With it, the pictures written into the original (`data:`) that it shows, each to go
/// as a part of its own ([`Written`]).
fn quoted_html(s: &Session, m: &Message, html: &str, envs: &[mailcraft_html::Env]) -> (String, Vec<Attachment>) {
    let e = mailcraft_html::escape;
    let [from, sent, to, cc, subject] = header_names(s).map(e);
    let mut out = String::from(QUOTE_MARK);
    out.push_str(QUOTE_HEADER);
    out.push_str(&format!("<b>{from}</b> {}<br>", e(&m.from.full())));
    out.push_str(&format!("<b>{sent}</b> {}<br>", e(&sent_on(s, m))));
    if !m.to.is_empty() {
        out.push_str(&format!("<b>{to}</b> {}<br>", e(&quoted_list(&m.to))));
    }
    if !m.cc.is_empty() {
        out.push_str(&format!("<b>{cc}</b> {}<br>", e(&quoted_list(&m.cc))));
    }
    out.push_str(&format!("<b>{subject}</b> {}{QUOTE_HEADER_END}", e(&m.subject)));
    let mut written = Written::of(m);
    out.push_str(&mailcraft_html::quotable_with_pictures(html, &mut |mime, picture| written.add(mime, picture), envs));
    out.push_str("\r\n</div>");
    // (One the quote left out after all, before a `<body>` that came later, doesn't go: only
    // those a picture of the quote refers to. The Content-ID is no secret, so the sender may
    // refer to one from before the `<body>` with a picture of his own in it: what goes then is
    // still a picture of his own message, within the caps.)
    let mut pictures = written.pictures;
    pictures.retain(|a: &Attachment| out.contains(&format!("src=\"cid:{}\"", mailcraft_html::escape(&a.content_id))));
    (out, pictures)
}

/// The pictures written into the original (#602), as Outlook sends them under a reply or
/// forward: each a part of its own beside the HTML, which refers to it by its Content-ID.
struct Written {
    pictures: Vec<Attachment>,
    /// Each picture's fingerprint, beside it: the same picture twice is one part.
    hashes: Vec<u64>,
    /// The Content-IDs the original's own parts have, in small letters (a sender can plant one).
    taken: std::collections::HashSet<String>,
}

impl Written {
    fn of(m: &Message) -> Written {
        let taken = m.attachments.iter().map(|a| a.content_id.to_ascii_lowercase()).collect();
        Written { pictures: Vec::new(), hashes: Vec::new(), taken }
    }

    /// The Content-ID `picture` goes out under: unique to the picture, naming nothing of the
    /// owner, and never one the original's parts have; `None` when no such one is left, and the
    /// picture is left out. Its type is what its own bytes say, else what its address said.
    fn add(&mut self, mime: &str, picture: &mailcraft_html::Picture) -> Option<String> {
        let hash = mailcraft_model::sync::fingerprint(picture);
        let same = self.hashes.iter().zip(&self.pictures).find(|(h, a)| **h == hash && a.data.as_slice() == &picture[..]);
        if let Some((_, same)) = same {
            return Some(same.content_id.clone());
        }
        let n = self.pictures.len().saturating_add(1);
        // (Ours differ from each other by `n`; only the original's can be in the way.)
        let cid = (0..=self.taken.len())
            .map(|again| match again {
                0 => format!("quote-{n}.{hash:016x}@mailcraft.invalid"),
                _ => format!("quote-{n}-{again}.{hash:016x}@mailcraft.invalid"),
            })
            .find(|cid| !self.taken.contains(cid))?;
        let mime = sniffed(picture).unwrap_or(mime);
        let kind = match mime {
            "image/jpeg" => "jpg",
            "image/gif" => "gif",
            "image/webp" => "webp",
            _ => "png",
        };
        self.hashes.push(hash);
        self.pictures.push(Attachment {
            name: format!("picture{n}.{kind}"),
            mime: mime.to_string(),
            content_id: cid.clone(),
            inline: true,
            data: picture.0.clone(),
            ..Default::default()
        });
        Some(cid)
    }
}

/// A picture's type by how its bytes begin.
fn sniffed(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.get(..4) == Some(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

/// The original's pictures that its HTML shows in place ([`mailcraft_model::shown`]): what an
/// `<img>` asks for by `cid:` and is a picture by its bytes.
/// The original's HTML for a message no pane has said how it showed ([`Session::read_at`]): its
/// text part only when the HTML reads to no text and no picture at all, in every pane its `@media`
/// tells apart (when they can all be told: else the HTML, which is then quoted as nothing), beside
/// a text part that says something. (Never the text part when the HTML shows
/// something a pane might show: that at worst quotes less than was shown, never words that
/// weren't. Stricter than the pane's own choice, `mailcraft_html::shows_html`, on purpose: what
/// is written from it goes to other people.)
/// How message `m` was shown to the owner asking in `place`: its HTML (`None`: its text part),
/// and the panes it was read in, as [`mailcraft_html::quotable_with_pictures`] takes them. As it
/// was read there; else as every other place it was read in read it (the owner saw those); else
/// as every pane would.
pub(super) fn as_shown<'m>(s: &Session, m: &'m Message, place: crate::ReadIn) -> (Option<&'m str>, Vec<mailcraft_html::Env>) {
    let read = match s.read_as(m.id, place) {
        Some(read) => vec![read],
        None => s.read_elsewhere(m.id),
    };
    let envs = read.iter().map(|r| r.0).collect();
    let shown = if read.is_empty() {
        shown_html(m)
    } else if read.iter().all(|r| r.1) {
        None
    } else {
        m.body.html.as_deref()
    };
    (shown, envs)
}

fn shown_html(m: &Message) -> Option<&str> {
    let html = m.body.html.as_deref()?;
    if m.body.text.trim().is_empty() {
        return Some(html);
    }
    let (envs, every) = mailcraft_html::media_envs(&mailcraft_html::media_lists(html));
    if !every {
        return Some(html);
    }
    let shows = |env: &mailcraft_html::Env| {
        let blocks = mailcraft_html::parse_in(html, env).blocks;
        mailcraft_html::has_text(&blocks) || !mailcraft_html::images(&blocks).is_empty()
    };
    envs.iter().any(shows).then_some(html)
}

fn shown_pictures(m: &Message, html: &str) -> Vec<Attachment> {
    let ids = mailcraft_model::shown::shown_ids(html);
    m.attachments.iter().filter(|a| mailcraft_model::shown::shown_in_place(&ids, a)).cloned().collect()
}

/// Partition a quoted original once, while opening it: only the actual parts the HTML
/// draws belong to its pictures. Ordinary files keep their order and original metadata.
/// Selecting by part index preserves the reader's priority when Content-IDs are repeated.
fn quoted_parts(m: &Message, html: &str) -> (Vec<Attachment>, Vec<Attachment>) {
    let drawn = mailcraft_mime_model::drawn_parts(html, &m.attachments);
    let mut pictures = Vec::new();
    let mut files = Vec::new();
    for (index, part) in m.attachments.iter().enumerate() {
        if drawn.contains(&index) {
            pictures.push(Attachment { inline: true, ..part.clone() });
        } else {
            files.push(part.clone());
        }
    }
    (pictures, files)
}

/// The `References` of an answer to `m`: its own, then its Message-ID. A long thread's stay
/// bounded: the root and the latest ones.
pub(super) fn references_of(m: &Message) -> Vec<String> {
    let mut references = m.references.clone();
    if !m.message_id.is_empty() {
        references.push(m.message_id.clone());
    }
    if references.len() > 20 {
        let tail = references.split_off(references.len() - 19);
        references.truncate(1);
        references.extend(tail);
    }
    references
}

/// Where a reply or forward was asked for (`window`, else the reading pane): the original is
/// quoted as it was read there.
fn read_in(v: &Value) -> Result<crate::ReadIn, CmdError> {
    match v.get("window") {
        None => Ok(crate::ReadIn::Pane),
        Some(w) => w.as_u64().map(crate::ReadIn::Window).ok_or_else(|| CmdError::Params("`window` is a window's number".into())),
    }
}

/// `{"id": id}`, with the `window` of `v` when it has one.
fn with_window(id: Id, v: &Value) -> Value {
    match v.get("window") {
        Some(w) => json!({"id": id, "window": w}),
        None => json!({"id": id}),
    }
}

/// The account a message of `account`'s is answered, forwarded or sent again from: its own, but
/// for an online archive's, which has no Drafts or Outbox and sends nothing: its owner's, whose
/// server and sign-in it is (#1834 review).
pub(crate) fn composing_account(s: &Session, account: Id) -> Id {
    s.mailbox.archive_owner(account).map_or(account, |owner| owner.id)
}

fn respond(s: &mut Session, v: &Value, mode: ComposeMode) -> CmdResult {
    let place = read_in(v)?;
    // A forward carries every file; a reply only quotes the text and the pictures it shows.
    let mut m = match mode {
        ComposeMode::Forward => source_message(s, v)?,
        _ => reply_source(s, v)?,
    };
    // Only its headers and a preview are here (#653): a reply would quote the preview and a
    // forward would send it as the message, without its files. Refused whether or not a host
    // could fetch it (a message with its UID and folder can be): a headless run, the CLI, and
    // MCP or control calls (`MailApp::execute` has no fetch hook) fetch nothing and get this
    // refusal; they read or select the message so the app downloads it, then try again. Only
    // the window's own run (ribbon, menu, shortcut: `MailApp::run`) fetches it first and runs
    // the command again once it is whole (`Session::fetch_first_plan`); one moved within its
    // account has no UID until the next Send/Receive, and offline nothing comes. Only for an
    // IMAP account's message (#653 is about IMAP): a Microsoft, Exchange or JMAP account's was
    // answered from its preview before, and its own download goes on as it did.
    if m.unfetched && s.mailbox.account(m.account).is_some_and(|a| a.kind == mailcraft_model::AccountKind::Imap) {
        return Err(fail("this message isn't downloaded yet: open it once you're online, then reply to it or forward it"));
    }
    // (Answered from the account that sends: the copy here is this command's own.)
    m.account = composing_account(s, m.account);
    let is_mine = |a: &Address| is_owners(s, &a.email);
    // From the address the original was sent to (#797).
    let from = reply_from(s, &m);
    let is_from = |a: &Address| s.mailbox.account(m.account).is_some_and(|acc| acc.from_address(&from).same_mailbox(a));
    let (to, cc) = match mode {
        ComposeMode::Forward => (Vec::new(), Vec::new()),
        _ => {
            // Each address once, and no more of them than a message may carry: a message's
            // lines are the sender's to write, as long as he likes.
            let add = |list: &mut Vec<Address>, others: &[Address], a: &Address| {
                if list.len() < mailcraft_mime::MAX_RECIPIENTS && !list.iter().chain(others).any(|x| x.same_mailbox(a)) {
                    list.push(a.clone());
                }
            };
            // Reply-To comes first, whoever From is (#736: a web form sends as the owner, with
            // the customer in Reply-To), less the owner's own addresses.
            let mut to: Vec<Address> = Vec::new();
            for a in m.reply_to.iter().filter(|a| !is_mine(a)) {
                add(&mut to, &[], a);
            }
            if to.is_empty() {
                // A reply to a message sent from this account goes to the people it was sent to,
                // less the address the reply is from; else to the sender, also when Reply-To
                // names nobody but the owner, and when it came from another of his accounts
                // (#1727).
                let others: Vec<&Address> = m.to.iter().filter(|a| !is_from(a)).collect();
                if sent_from(s, m.account, &m.from.email) && !others.is_empty() {
                    for a in others {
                        add(&mut to, &[], a);
                    }
                } else {
                    add(&mut to, &[], &m.from);
                }
            }
            let mut cc = Vec::new();
            if mode == ComposeMode::ReplyAll {
                let skip = |a: &Address| reply_all_skips(s, m.account, &m.from, a);
                for a in m.to.iter().filter(|a| !skip(a)) {
                    add(&mut to, &[], a);
                }
                for a in m.cc.iter().filter(|a| !skip(a)) {
                    add(&mut cc, &to, a);
                }
            }
            (to, cc)
        }
    };
    let references = references_of(&m);
    let quoting = s.prefs.quote_on_reply || mode == ComposeMode::Forward;
    // An original in HTML is carried below with its look; one in plain text is quoted in the body,
    // and so is one whose HTML the reading pane shows its text for.
    let (shown, envs) = as_shown(s, &m, place);
    let mut attachments = Vec::new();
    let quote = match shown {
        Some(html) if quoting => {
            let (html, written) = quoted_html(s, &m, html, &envs);
            let text = quote_text(s.interface_language.t(ORIGINAL), &html);
            // A forward keeps ordinary files separate from the pictures belonging to the
            // quoted original, so the attachment strip does not list the pictures again.
            let mut pictures = if mode == ComposeMode::Forward {
                let (pictures, files) = quoted_parts(&m, &html);
                attachments = files;
                pictures
            } else {
                shown_pictures(&m, &html)
            };
            pictures.extend(written);
            Some(Quote { text, html, pictures, forward: mode == ComposeMode::Forward })
        }
        _ => None,
    };
    let body = if quoting && quote.is_none() { quoted(s, &m) } else { String::new() };
    let sig = chosen_signature(s, m.account, &from, None, true);
    // A line to write on, a blank one, then the signature above the original.
    let body = if sig.is_some() { format!("\n{}", body.strip_prefix('\n').unwrap_or(&body)) } else { body };
    if mode == ComposeMode::Forward && quote.is_none() {
        attachments = m.attachments.clone();
    }
    let mut c = Compose {
        mode,
        signature_file_warning: signature_file_warning(s),
        source: Some(m.id),
        account: m.account,
        from,
        to: format_list(&to),
        cc: format_list(&cc),
        subject: prefixed(if mode == ComposeMode::Forward { "FW" } else { "RE" }, &m.subject),
        body: RichBody::from_plain(&body),
        // A reply is written the way the original was read: HTML to HTML, plain text to plain text.
        format: if shown.is_some() { BodyFormat::Html } else { BodyFormat::Plain },
        quote,
        attachments,
        in_reply_to: if mode == ComposeMode::Forward { String::new() } else { m.message_id.clone() },
        references: if mode == ComposeMode::Forward { Vec::new() } else { references },
        // A reply to or forward of an Encrypted message is Encrypted too, unless the owner turns it off (#30 R16).
        encrypt: super::encrypting::was_encrypted(&m).then_some(true),
        ..Default::default()
    };
    if let Some(sig) = &sig {
        start_with(&mut c, sig, 1)?;
    }
    let compose = s.open_compose(c)?;
    Ok(json!({"composing": true, "mode": mode, "compose": compose}))
}

fn reply(s: &mut Session, v: &Value) -> CmdResult {
    respond(s, v, ComposeMode::Reply)
}

/// Reply and Delete: a reply to the message, which goes to Deleted Items meanwhile (the reply
/// still answers it, and marks it answered once sent). One in Deleted Items already, or of an
/// account without one, stays where it is: this never deletes for good.
fn reply_and_delete(s: &mut Session, v: &Value) -> CmdResult {
    let id = p::message_strict(v)?.or(s.reading()).ok_or_else(|| fail("select a message first"))?;
    // Mail a JMAP account's server has goes to Deleted Items only when the server has that folder
    // too: said before the reply is begun, not after.
    if s.mailbox.has_jmap_account()
        && let Some(m) = s.mailbox.message(id)
        && let Some(bin) = s.mailbox.folder_of_kind(m.account, FolderKind::Deleted).filter(|bin| !s.mailbox.subtree(*bin).contains(&m.folder))
        && s.mailbox.stays_out_of(id, bin)
    {
        return Err(fail(mailcraft_model::ONLY_SERVER_FOLDERS));
    }
    let before = s.rows();
    let mut out = respond(s, &with_window(id, v), ComposeMode::Reply)?;
    let m = s.mailbox.message(id).ok_or_else(|| failed!("no message with id {id}", id))?;
    let bin = s.mailbox.folder_of_kind(m.account, FolderKind::Deleted).filter(|bin| !s.mailbox.subtree(*bin).contains(&m.folder));
    let deleted = match bin {
        Some(bin) => {
            s.mailbox.move_message(id, bin)?;
            super::select_after_removal(s, &before, &[id]);
            true
        }
        None => false,
    };
    if let Some(o) = out.as_object_mut() {
        o.insert("deleted".into(), json!(deleted));
    }
    Ok(out)
}

fn reply_all(s: &mut Session, v: &Value) -> CmdResult {
    respond(s, v, ComposeMode::ReplyAll)
}

fn forward(s: &mut Session, v: &Value) -> CmdResult {
    match forwarded(s, v)? {
        (ids, focus) if ids.len() > 1 => forward_attached(s, &ids, focus),
        (_, focus) => respond(s, &with_window(focus, v), ComposeMode::Forward),
    }
}

/// Forward as Attachment (#315): as [`forward_attached`] does, for one message too.
fn forward_as_attachment(s: &mut Session, v: &Value) -> CmdResult {
    let (ids, focus) = forwarded(s, v)?;
    forward_attached(s, &ids, focus)
}

/// The messages a forward takes (#360): those `id` or `ids` names, else the selected ones, read
/// strictly ([`targets`](super::targets)): a forward goes to other people, so what a
/// caller named wrongly, or a parameter it doesn't take, is refused, never taken to mean the
/// selection. Each once, in the message list's order (those it doesn't show after them, as
/// named), and the one in focus, the last named, as for a selection. How many it may be is
/// [`forward_check`]'s to say.
pub fn forwarded(s: &mut Session, v: &Value) -> Result<(Vec<Id>, Id), CmdError> {
    p::only(v, &["id", "ids", "discard", "window"])?;
    read_in(v)?;
    let mut ids = super::targets(s, v)?;
    // Each once, where it was named last.
    let mut seen = std::collections::HashSet::new();
    ids.reverse();
    ids.retain(|id| seen.insert(*id));
    ids.reverse();
    let Some(focus) = ids.last().copied() else { return Err(fail("select a message first")) };
    if ids.len() > 1 {
        let rows = s.rows();
        let mut at: std::collections::HashMap<Id, (usize, usize)> = std::collections::HashMap::new();
        for (i, row) in rows.iter().enumerate() {
            for (j, id) in std::iter::once(&row.id).chain(&row.members).enumerate() {
                at.entry(*id).or_insert((i, j));
            }
        }
        ids.sort_by_key(|id| at.get(id).copied().unwrap_or((usize::MAX, 0)));
    }
    Ok((ids, focus))
}

/// Why more messages than one can carry aren't forwarded together.
const TOO_MANY_TO_FORWARD: &str = "at most 200 messages can be forwarded together";

/// Enabled with messages selected, as many as one message can carry as attachments.
fn needs_forwardable(s: &Session) -> Option<&'static str> {
    needs_message(s).or_else(|| (s.sel.messages.len() > MAX_ATTACHMENTS).then_some(TOO_MANY_TO_FORWARD))
}

/// Forward messages as attachments (#315, #360): a new message from the account of the one in
/// focus, with nothing quoted and each attached whole as an `.eml` in the order given, its
/// headers and all, as Save Message As writes it. A forward all the same: each original is
/// marked forwarded once it has gone. Nothing is composed when one of them can't go whole.
fn forward_attached(s: &mut Session, ids: &[Id], focus: Id) -> CmdResult {
    forward_check(s, ids, false)?;
    let mut attachments: Vec<Attachment> = Vec::new();
    let mut total = 0usize;
    for id in ids {
        let a = eml_attachment(s, *id)?;
        total = total.saturating_add(a.size());
        if total > MAX_ATTACHMENT {
            return Err(too_large(s, ids));
        }
        // Two with the same subject aren't two files of one name.
        let name = numbered(a.name.clone(), &attachments);
        attachments.push(Attachment { name, ..a });
    }
    let m = s.mailbox.message(focus).ok_or_else(|| failed!("no message with id {id}", id = focus))?;
    let account = composing_account(s, m.account);
    // Several have no subject: one message's would name the others wrongly. The owner writes it.
    let subject = match ids {
        [_] => prefixed("FW", &m.subject),
        _ => String::new(),
    };
    let from = reply_from(s, m);
    let sig = chosen_signature(s, account, &from, None, true);
    // A forward of an Encrypted message is Encrypted too, as one attachment or several, as a reply
    // or forward of one is (#30 R16, CodeRabbit on #1116).
    let encrypt = ids.iter().any(|id| s.mailbox.message(*id).is_some_and(super::encrypting::was_encrypted));
    let mut c = Compose {
        mode: ComposeMode::Forward,
        signature_file_warning: signature_file_warning(s),
        source: Some(focus),
        also: ids.iter().copied().filter(|id| *id != focus).collect(),
        as_attachment: true,
        encrypt: encrypt.then_some(true),
        account,
        from,
        subject,
        // A line to write on, a blank one, then the signature.
        body: RichBody::from_plain(if sig.is_some() { "\n" } else { "" }),
        attachments,
        ..Default::default()
    };
    if let Some(sig) = &sig {
        start_with(&mut c, sig, 1)?;
    }
    let compose = s.open_compose(c)?;
    Ok(json!({"composing": true, "mode": ComposeMode::Forward, "compose": compose}))
}

/// Whether `ids` can be forwarded as attachments, judged before any of them is read in: at most
/// [`MAX_ATTACHMENTS`] of them and [`MAX_ATTACHMENT`] together, each one here, and none that
/// only stands in for a message (only its headers are here for good; too large to download).
/// One of which only the headers are here, waiting to be fetched, is refused too, unless
/// `fetched_first`: the window fetches it before the command runs, and judges by the size its
/// server said meanwhile.
pub fn forward_check(s: &Session, ids: &[Id], fetched_first: bool) -> Result<(), CmdError> {
    if ids.len() > MAX_ATTACHMENTS {
        return Err(fail(TOO_MANY_TO_FORWARD));
    }
    let mut total = 0u64;
    for id in ids {
        let m = s.mailbox.message(*id).ok_or_else(|| failed!("no message with id {id}", id = *id))?;
        if m.incomplete {
            return Err(failed!("only the headers of “{subject}” are here, so it can't be forwarded as an attachment", subject = subject_of(m)));
        }
        if m.unfetched && !fetched_first {
            return Err(failed!(
                "“{subject}” isn't downloaded yet: open it once you're online, then forward it as an attachment",
                subject = subject_of(m)
            ));
        }
        if m.not_downloaded > 0 {
            return Err(too_large_to_download(m));
        }
        // Too large already as it is kept, or as its server said: written out it is no smaller.
        total = total.saturating_add(m.list_size().unwrap_or_else(|| m.size()));
    }
    if total > u64::try_from(MAX_ATTACHMENT).unwrap_or(u64::MAX) {
        return Err(too_large(s, ids));
    }
    Ok(())
}

/// Why message `id`, which a forward of several waited for (#360), can't go: its server answered
/// that it hasn't it (`gone`: deleted or moved meanwhile), or wouldn't give it whole.
pub fn not_sent(s: &Session, id: Id, gone: bool) -> CmdError {
    let Some(m) = s.mailbox.message(id) else { return failed!("no message with id {id}", id) };
    if gone {
        failed!("“{subject}” wasn't found on its server, so it can't be forwarded as an attachment", subject = subject_of(m))
    } else {
        failed!("the server wouldn't send “{subject}” whole, so it can't be forwarded as an attachment", subject = subject_of(m))
    }
}

/// Message `id` of a forward came from its server whole but wasn't kept here (#360).
pub fn not_kept(s: &Session, id: Id) -> CmdError {
    let Some(m) = s.mailbox.message(id) else { return failed!("no message with id {id}", id) };
    failed!(
        "“{subject}” came from its server but couldn't be kept on this computer, so it can't be forwarded as an attachment",
        subject = subject_of(m)
    )
}

/// The message `ids` names, or the messages together, are larger than one message may carry
/// attached.
fn too_large(s: &Session, ids: &[Id]) -> CmdError {
    let mb = MAX_ATTACHMENT >> 20;
    match ids {
        [one] => failed!("{name} is larger than {mb} MB", name = s.mailbox.message(*one).map(super::file::eml_name).unwrap_or_default(), mb),
        _ => failed!("the messages to forward are larger than {mb} MB together", mb),
    }
}

fn too_large_to_download(m: &Message) -> CmdError {
    failed!("“{subject}” was too large to download: only its header is here, so it can't be forwarded as an attachment", subject = subject_of(m))
}

/// A message as a refusal names it: its subject on one line, at most 80 characters of it.
pub(crate) fn subject_of(m: &Message) -> mailcraft_i18n::Arg {
    let line = m.subject.split(char::is_control).flat_map(str::split_whitespace).collect::<Vec<_>>().join(" ");
    if line.is_empty() {
        return mailcraft_i18n::Arg::words("(no subject)");
    }
    match line.char_indices().nth(80) {
        Some((at, _)) => mailcraft_i18n::Arg::Plain(format!("{}…", line.get(..at).unwrap_or(""))),
        None => mailcraft_i18n::Arg::Plain(line),
    }
}

/// `name`, or `name (2).eml` and on when an attachment has that name already.
fn numbered(name: String, taken: &[Attachment]) -> String {
    let used = |n: &str| taken.iter().any(|a| a.name.eq_ignore_ascii_case(n));
    if !used(&name) {
        return name;
    }
    let (stem, ext) = name.rsplit_once('.').map_or((name.as_str(), String::new()), |(stem, ext)| (stem, format!(".{ext}")));
    (2..MAX_ATTACHMENTS + 2).map(|k| format!("{stem} ({k}){ext}")).find(|n| !used(n)).unwrap_or_else(|| name.clone())
}

/// Message `id` whole as an `.eml` attachment, as Forward as Attachment and Attach Item attach
/// it, read in first: refused when its text can't be read here or was never downloaded.
fn eml_attachment(s: &Session, id: Id) -> Result<Attachment, CmdError> {
    let m = s.loaded_message(id)?;
    if m.kept.as_deref().is_some_and(|k| k.failed) {
        return Err(failed!(
            "the text of “{subject}” can't be read on this computer, so it can't be forwarded as an attachment",
            subject = subject_of(&m)
        ));
    }
    if not_downloaded(&m) {
        return Err(too_large_to_download(&m));
    }
    // Kept as Encrypted with no bytes of it here (a draft kept Encrypted, or a message sent
    // Encrypted whose Encrypted bytes didn't come back): what it holds is a note, never the
    // message, so it is not attached as one (CodeRabbit on #1116).
    if m.sealed_draft && m.original_bytes().is_none() {
        return Err(failed!(
            "“{subject}” is kept Encrypted and its Encrypted message isn't on this computer, so it can't be forwarded as an attachment",
            subject = subject_of(&m)
        ));
    }
    // What is attached goes to other people: a draft's Bcc, the owner's own marks on the
    // message (read, answered, flagged, categorised), and every header kept with it but those
    // known to come from the sender or the servers on the way, stay here.
    let opts = mailcraft_mime_model::WriteOptions { include_bcc: false, offset_minutes: s.offset_at(m.date) };
    let unmarked = Message {
        read: false,
        answered: false,
        flag: FlagStatus::None,
        categories: Vec::new(),
        headers: m.all_headers().into_iter().filter(|(name, _)| goes_along(name)).collect(),
        header_block: mailcraft_model::HeaderBlock::default(),
        ..Message::clone(&m)
    };
    let bytes = mailcraft_mime_model::write(&unmarked, &opts);
    Ok(Attachment::new(super::file::eml_name(&m), "message/rfc822", bytes))
}

#[path = "attach_item.rs"]
mod attach_item;
#[cfg(test)]
#[path = "attach_item_tests.rs"]
mod attach_item_tests;
#[cfg(test)]
#[path = "check_names_tests.rs"]
mod check_names_tests;

/// Whether `m` is what is kept of an IMAP message too large to download: its header and, in
/// place of its text, a note that says so, with the mark `mailcraft-net` gives it. A sender can
/// write that mark into a message of their own; only plain text that opens as the note does,
/// with no file, is taken for it.
pub(crate) fn not_downloaded(m: &Message) -> bool {
    m.body.html.is_none() && m.attachments.is_empty() && m.body.text.starts_with(NOT_DOWNLOADED_NOTE) && m.has_header(NOT_DOWNLOADED)
}

/// Whether a header kept with a message goes with it when it is forwarded as an attachment. Its
/// own fields (From, To, Cc, Reply-To, Subject, Date, Message-ID, In-Reply-To, References,
/// Importance, the MIME fields) are written from what it is, never a Bcc; of the other headers
/// only those known to come from the sender or the servers on the way go:
/// - the rest of RFC 5322: `Sender`, `Comments`, the trace (`Return-Path`, `Received`) and a
///   resend's `Resent-…` fields, but never `Resent-Bcc`;
/// - the checks of where it came from: `Authentication-Results`, `DKIM-Signature`, `ARC-…` and a
///   spam filter's `X-Spam-…`;
/// - a mailing list's `List-…`.
///
/// Everything else stays here: what a mail program or the owner's server wrote for the owner
/// (folders, labels, flags, every other `X-…`), the headers that name the address it was
/// delivered to (`Delivered-To`, `X-Original-To`, `Envelope-To`, `Received-SPF`; a `Received`
/// line's `for <…>` can name it too, and goes as it is), a request for a receipt
/// (`Disposition-Notification-To`, `Return-Receipt-To`), which the recipient's program could
/// answer to the sender, and the sender's organisation and mail program (`Organization`,
/// `User-Agent`, `X-Mailer`), which aren't needed to tell where it came from.
fn goes_along(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name.starts_with("list-")
        || name.starts_with("x-spam-")
        || matches!(
            name.as_str(),
            "sender"
                | "comments"
                | "return-path"
                | "received"
                | "resent-date"
                | "resent-from"
                | "resent-sender"
                | "resent-to"
                | "resent-cc"
                | "resent-message-id"
                | "authentication-results"
                | "dkim-signature"
                | "arc-seal"
                | "arc-message-signature"
                | "arc-authentication-results"
        )
}

fn edit_draft(s: &mut Session, v: &Value) -> CmdResult {
    let mut m = source_message(s, v)?;
    // A message waiting in the Outbox for its Send time is taken out of the queue to be changed
    // (#950): it goes only when Send is pressed again, with its time kept.
    if !m.draft && super::send_later::waits_in_outbox(s, &m) {
        super::send_later::cancel_send(s, m.id)?;
        m = source_message(s, &json!({"id": m.id}))?;
    }
    if !m.draft {
        return Err(fail("that message isn't a draft"));
    }
    // (Some Bcc recipients had theirs from a run that stopped half way: sent again as written anew,
    // it would go to them a second time, CodeRabbit on #1116.)
    if !m.blind_sent.is_empty() {
        return Err(failed!("some Bcc recipients have their copy of this message already, so it can't be written again"));
    }
    // Open already, it is that one: two of it would each save over the other. (One kept Encrypted
    // and still being written holds what the owner wrote: it is shown.)
    let open = s.all_composing().find(|c| c.draft == Some(m.id)).map(|c| c.id);
    if let Some(open) = open {
        // (An agent's call doesn't take it from behind the owner's.)
        if s.agent.is_none() {
            s.show_compose(open);
        }
        return Ok(json!({"composing": true, "draft": m.id, "compose": open}));
    }
    // Kept Encrypted: what the owner wrote can't be read here until decrypting is built (part 6).
    if m.sealed_draft {
        return Err(fail(SEALED_DRAFT));
    }
    // Nor one its server has encrypted, saved on another computer (#1523): what is here is the encrypted
    // message, and saved over, the draft itself would be lost.
    if m.parts_sealed {
        return Err(fail(SERVER_SEALED_DRAFT));
    }
    // Only its headers are here: written over, the server's whole draft would be lost.
    if m.unfetched {
        return Err(fail("this draft isn't downloaded yet: open it once you're online, then edit it"));
    }
    let compose = s.open_compose(Compose { mode: ComposeMode::Draft, draft: Some(m.id), ..reopened(s, &m) })?;
    Ok(json!({"composing": true, "draft": m.id, "compose": compose}))
}

/// The draft `id` opened to be written again, as Open Draft does (the draft a send was taken
/// back into, #950).
pub(super) fn open_draft(s: &mut Session, id: Id) -> CmdResult {
    edit_draft(s, &json!({"id": id}))
}

/// Resend Message: a message the owner sent, as a new message with what it had (recipients,
/// subject, text, files, where replies go), sent only when the owner presses Send. The original
/// stays as it is.
fn resend(s: &mut Session, v: &Value) -> CmdResult {
    let m = source_message(s, v)?;
    if m.draft {
        return Err(fail("that message is a draft: open it to send it"));
    }
    if !is_owners(s, &m.from.email) {
        return Err(fail("only a message you sent can be sent again"));
    }
    // An Encrypted message that was sent is kept as the Encrypted message: its text can't be had
    // here until decrypting is built (part 6), and a new message made of it would be empty.
    if super::encrypting::was_encrypted(&m) {
        return Err(fail("this message was Encrypted when it was sent, and can't be sent again from here until MailCraft can decrypt"));
    }
    if m.unfetched || m.incomplete || not_downloaded(&m) {
        return Err(fail("this message isn't downloaded: open it once you're online, then send it again"));
    }
    let c = reopened(s, &m);
    let account = composing_account(s, c.account);
    let compose = s.open_compose(Compose { mode: ComposeMode::New, dirty: true, account, ..c })?;
    s.view.module = crate::Module::Mail;
    Ok(json!({"composing": true, "from": m.id, "compose": compose}))
}

/// Most addresses on a `Reply-To` line.
const MAX_REPLY_TO: usize = 20;

/// Direct Replies To: the `Reply-To` line of the message being written, each address checked.
fn reply_to(s: &mut Session, v: &Value) -> CmdResult {
    p::only(v, &["value"])?;
    let typed = p::req_str(v, "value")?;
    let list = Address::parse_list(&typed.replace(['\r', '\n', '\0'], " "));
    if let Some(wrong) = list.iter().find(|a| !a.is_valid()) {
        return Err(failed!("\"{address}\" isn't an e-mail address", address = wrong.email));
    }
    if list.len() > MAX_REPLY_TO {
        return Err(failed!("replies can go to at most {n} addresses", n = MAX_REPLY_TO));
    }
    let line = format_list(&list);
    let c = compose_mut(s)?;
    if c.reply_to != line {
        c.reply_to = line.clone();
        c.dirty = true;
    }
    Ok(json!({"replyTo": line}))
}

/// Request a Read Receipt: on or off for the message being written, or the other way round.
fn read_receipt(s: &mut Session, v: &Value) -> CmdResult {
    p::only(v, &["value"])?;
    let wanted = match v.get("value") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err(bad("`value` is true or false")),
    };
    let c = compose_mut(s)?;
    let on = wanted.unwrap_or(!c.read_receipt);
    if c.read_receipt != on {
        c.read_receipt = on;
        c.dirty = true;
    }
    Ok(json!({"readReceipt": on}))
}

/// Request a Delivery Receipt: on or off for the message being written, or the other way round.
fn delivery_receipt(s: &mut Session, v: &Value) -> CmdResult {
    p::only(v, &["value"])?;
    let wanted = match v.get("value") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err(bad("`value` is true or false")),
    };
    let c = compose_mut(s)?;
    let on = wanted.unwrap_or(!c.delivery_receipt);
    if c.delivery_receipt != on {
        c.delivery_receipt = on;
        c.dirty = true;
    }
    Ok(json!({"deliveryReceipt": on}))
}

/// Whether a draft or a sent message asked for a read receipt: as kept here, or as its header
/// says (a draft that came down from an IMAP server's Drafts). Only for the owner's own message
/// opened to write again; a request in mail that comes in is never read, nor answered.
fn asked_receipt(m: &Message) -> bool {
    m.read_receipt || m.has_header("Disposition-Notification-To")
}

/// Recover a bounded, cleaned HTML signature and only the raster parts it actually draws.
fn restored_signature<'h>(m: &Message, html: &'h str) -> Option<(&'h str, InsertedSignature, &'h str)> {
    let (before, tail) = html.split_once(SIGNATURE_START)?;
    let (source, after) = tail.split_once(SIGNATURE_END)?;
    if source.len() > mailcraft_html::MAX_INPUT
        || before.contains(SIGNATURE_END)
        || source.contains(SIGNATURE_START)
        || after.contains(SIGNATURE_START)
        || after.contains(SIGNATURE_END)
    {
        return None;
    }
    let cleaned = mailcraft_html::signature_html(source, None);
    // A forged marker in hidden content, a comment or an unclosed element must not make
    // that content visible by removing its surrounding context. Only split when cleaning
    // the whole message and cleaning the three sections produce the same presentation.
    let split = format!("{}{}{}", mailcraft_html::quotable(before), mailcraft_html::quotable(source), mailcraft_html::quotable(after));
    if mailcraft_html::quotable(html) != split {
        return None;
    }
    let drawn = mailcraft_mime_model::drawn_parts(&cleaned, &m.attachments);
    let mut parts = Vec::new();
    let mut bytes = 0usize;
    for (_, part) in m.attachments.iter().enumerate().filter(|(index, _)| drawn.contains(index)) {
        bytes = bytes.saturating_add(part.data.len());
        if parts.len() >= mailcraft_html::MAX_DATA_PICTURES
            || part.data.len() > mailcraft_html::MAX_DATA_PICTURE_BYTES
            || bytes > mailcraft_html::MAX_DATA_PICTURES_BYTES
        {
            return None;
        }
        parts.push(Attachment { inline: true, ..part.clone() });
    }
    let text = mailcraft_mime_model::rich::from_html(&cleaned);
    // Match signature.html's stand-in for a logo alone, including its alt text.
    let text = if text.to_plain().trim().is_empty() { RichText::from_plain(mailcraft_html::to_text(&cleaned).trim()) } else { text };
    Some((before, InsertedSignature { text, html: Some(cleaned), parts, ..Default::default() }, after))
}

/// The message being written made again from `m` (a draft opened, a sent message to send again):
/// its recipients, subject, text, files and the original quoted under it as they were.
fn reopened(s: &Session, m: &Message) -> Compose {
    // A draft written here with an original quoted below opens as it was: the owner's text in
    // rich text, the original as it was carried. A draft is a file anybody could have written (or
    // an older MailCraft, which carried the original as it came), so what is below the mark is
    // made fit to quote again: for what this program wrote, that changes nothing.
    let mut quoted_files = None;
    let (own_html, quote) = match m.body.html.as_deref().and_then(|h| h.find(QUOTE_MARK).map(|at| (h, at))) {
        Some((html, at)) => {
            let end = html.rfind("</body>").filter(|end| *end >= at).unwrap_or(html.len());
            let quoted = mailcraft_html::quotable(html.get(at..end).unwrap_or("")).trim_end().to_string();
            // (Its text part is what the HTML reads as: the text part the draft file carries is
            // only asked which language the opening line is in.)
            let marker = mailcraft_i18n::Lang::ALL
                .iter()
                .map(|l| l.t(ORIGINAL))
                .find(|marker| m.body.text.contains(&format!("\n\n{marker}")))
                .unwrap_or_else(|| s.interface_language.t(ORIGINAL));
            let text = quote_text(marker, &quoted);
            let (pictures, files) = quoted_parts(m, &quoted);
            quoted_files = Some(files);
            (
                Some(html.get(..at).unwrap_or("").to_string()),
                // (A draft of a forward says so, `answers_of`; one that says nothing, its original
                // gone before it was saved, is taken for one: its pictures go rather than are lost.)
                Some(Quote { text, html: quoted, pictures, forward: m.answers.as_ref().is_none_or(|a| a.forward) }),
            )
        }
        None => (m.body.html.clone(), None),
    };
    // The pictures the owner put in the text come back where they were (#547), once each, checked
    // as a new one is; they are the text's, no longer attachments.
    let mut pictures: Vec<Picture> = Vec::new();
    let mut taken: Vec<String> = Vec::new();
    // A picture refused once is refused again, without its bytes copied and checked again for
    // each time the HTML shows it, and each Content-ID is found without going through the
    // attachments again (#2414): the HTML may show one picture millions of times.
    let mut refused: HashSet<String> = HashSet::new();
    let mut inline: HashMap<&str, &Attachment> = HashMap::new();
    for a in m.attachments.iter().filter(|a| a.inline) {
        inline.entry(a.content_id.as_str()).or_insert(a);
    }
    let restored = own_html.as_deref().and_then(|html| restored_signature(m, html));
    let mut claim = |img: &mailcraft_mime_model::rich::ImgRef| {
        if let Some(at) = taken.iter().position(|cid| *cid == img.cid) {
            return pictures.get(at).map(|p| p.id);
        }
        if refused.contains(&img.cid) {
            return None;
        }
        let picture = (|| {
            let a = inline.get(img.cid.as_str())?;
            // Signature pictures become ordinary body pictures on reopen. Allocate above every
            // existing pic- id so a signature id cannot collide with one later in the document.
            let id = if let Some(id) = img.cid.strip_prefix(PICTURE_CID) {
                id.split('.').next()?.parse().ok()?
            } else {
                img.cid.strip_prefix("sig-")?.split('.').next()?.parse::<u32>().ok()?;
                let highest = m
                    .attachments
                    .iter()
                    .filter_map(|a| a.content_id.strip_prefix(PICTURE_CID)?.split('.').next()?.parse::<u32>().ok())
                    .chain(pictures.iter().map(|p| p.id))
                    .max();
                highest.map_or(Some(mailcraft_model::pictures::FIRST_ID), |id| id.checked_add(1))?
            };
            mailcraft_model::pictures::take(&pictures, id, &a.name, a.data.to_vec(), &img.alt, img.width)
        })();
        let Some(picture) = picture else {
            refused.insert(img.cid.clone());
            return None;
        };
        let id = picture.id;
        pictures.push(picture);
        taken.push(img.cid.clone());
        Some(id)
    };
    let rich = own_html.as_deref().map(|html| match &restored {
        Some((before, signature, after)) => {
            let before = mailcraft_mime_model::rich::from_html_with_pictures(before, &mut claim);
            let after = mailcraft_mime_model::rich::from_html_with_pictures(after, &mut claim);
            let mut paragraphs = before.paragraphs().to_vec();
            paragraphs.extend(signature.text.paragraphs().iter().map(|p| mailcraft_model::rich::Paragraph { signature: true, ..p.clone() }));
            if !after.is_empty() {
                paragraphs.extend_from_slice(after.paragraphs());
            }
            RichText::from_paragraphs(paragraphs)
        }
        None => mailcraft_mime_model::rich::from_html_with_pictures(html, &mut claim),
    });
    let picture_seq = pictures.iter().map(|p| p.id.saturating_sub(mailcraft_model::pictures::FIRST_ID).saturating_add(1)).max().unwrap_or(0);
    let attachments = quoted_files.unwrap_or_else(|| m.attachments.clone());
    let mut attachments: Vec<Attachment> = attachments.into_iter().filter(|a| !taken.contains(&a.content_id)).collect();
    // Cleaning the combined body can truncate even a signature that fitted on its own.
    // Keep its parts as ordinary files unless the complete signature survived the caps.
    let signature = restored.filter(|(_, signature, _)| rich.as_ref().and_then(RichText::signature).as_ref() == Some(&signature.text)).map(
        |(_, mut signature, _)| {
            signature.name = s.mailbox.account(m.account).map(|a| a.signature.clone()).unwrap_or_default();
            for part in &signature.parts {
                if let Some(index) = attachments.iter().position(|a| a.content_id == part.content_id && Arc::ptr_eq(&a.data, &part.data)) {
                    attachments.remove(index);
                }
            }
            signature
        },
    );
    Compose {
        account: m.account,
        // From the sender address it was from, while the account still has it (#797).
        from: s.mailbox.account(m.account).and_then(|a| a.sender_address(&m.from.email)).map(|x| x.email.clone()).unwrap_or_default(),
        to: format_list(&m.to),
        cc: format_list(&m.cc),
        bcc: format_list(&m.bcc),
        reply_to: format_list(&m.reply_to),
        subject: m.subject.clone(),
        // A draft written in HTML opens in rich text, reduced to what can be written here.
        body: match rich {
            Some(rich) => RichBody::new(rich),
            None => RichBody::from_plain(&m.body.text),
        },
        pictures,
        picture_seq,
        signature,
        format: if m.body.html.is_some() && !(m.draft && m.draft_plain) { BodyFormat::Html } else { BodyFormat::Plain },
        quote,
        attachments,
        importance: m.importance,
        // A reminder kept with a draft is "if nobody replies" for the days it was given as, or the time.
        follow_up: m.follow_up.filter(|f| f.if_no_reply).map(|f| if f.days > 0 { FollowUpPlan::Days(f.days) } else { FollowUpPlan::At(f.at) }),
        read_receipt: asked_receipt(m),
        // A delivery receipt is not a header: only what was kept with the message here.
        delivery_receipt: m.delivery_receipt,
        sign: m.sign,
        encrypt: m.encrypt,
        send_at: m.send_at,
        in_reply_to: m.in_reply_to.clone(),
        references: m.references.clone(),
        ..Default::default()
    }
}

fn set(s: &mut Session, v: &Value) -> CmdResult {
    let account = p::id(v, "account");
    if let Some(a) = account
        && s.mailbox.account(a).is_none()
    {
        return Err(failed!("no account with id {id}", id = a));
    }
    let importance = match p::str(v, "importance") {
        Some(i) => Some(Importance::parse(i).ok_or_else(|| bad("`importance` is low, normal or high"))?),
        None => None,
    };
    // Another account is from its own address unless `from` names another of its (#797).
    let (was_account, was_from) = s.compose.as_ref().map(|c| (c.account, c.from.clone())).unwrap_or_default();
    let new_account = account.unwrap_or(was_account);
    let from = match p::str(v, "from") {
        Some(from) => Some(sender_of(s, new_account, Some(from))?),
        None if new_account != was_account => Some(String::new()),
        None => None,
    };
    let new_from = from.clone().unwrap_or_else(|| was_from.clone());
    // Sent from another account or address, the message takes its signature, unless the owner
    // edited the one in it.
    // ponytail: a message that started with no signature gets none; add one when owners ask.
    let swap = match s.compose.as_ref() {
        Some(c) if (new_account != c.account || !new_from.eq_ignore_ascii_case(&c.from)) && c.signature_unedited() => {
            Some(chosen_signature(s, new_account, &new_from, None, is_response(c.mode)))
        }
        _ => None,
    };
    let warning = swap.as_ref().map(|_| signature_file_warning(s));
    // A message that would go Encrypted by its account's own setting stays to be Encrypted when it
    // is moved to another account: never sent in the clear by a change of From alone, whoever
    // made it (review of #1116). The owner turns Encrypt off themselves if they mean to.
    // (Not when the new account would encrypt it by its own setting too: that setting goes on
    // governing it. Judged on the message as this call leaves it, its recipients changed too.)
    let encrypts = |s: &Session, c: &Compose| {
        matches!(
            crate::cmd::encrypting::will_encrypt(s, c),
            crate::cmd::encrypting::Will::Encrypted { .. } | crate::cmd::encrypting::Will::Conflict { .. } | crate::cmd::encrypting::Will::Refused(_)
        )
    };
    let moved = account.is_some_and(|a| a != was_account);
    let was_encrypted = moved && s.compose.as_ref().is_some_and(|c| c.encrypt.is_none() && encrypts(s, c));
    // So with Sign (#2410): one that would go Digitally signed by its account's Always (or is to
    // be and can't be yet) stays to be signed; with no key in the new account, Send refuses it.
    let signs = |s: &Session, c: &Compose| !matches!(crate::cmd::signing::will_sign(s, c), Ok(None));
    let was_signed = moved && s.compose.as_ref().is_some_and(|c| c.sign.is_none() && signs(s, c));
    let c = compose_mut(s)?;
    let before = c.clone();
    if let Some(sig) = swap {
        put_signature(c, sig.as_ref(), 0)?;
        c.signature_file_warning = warning.unwrap_or_default();
    }
    for (key, field) in [("to", &mut c.to), ("cc", &mut c.cc), ("bcc", &mut c.bcc), ("replyTo", &mut c.reply_to)] {
        if let Some(text) = p::str(v, key) {
            *field = text.replace(['\r', '\n'], " ");
        }
    }
    // Typed by hand, the Subject is undone by the field, not `compose.undo`. A change that no
    // longer matches a spelling replacement drops that step.
    if let Some(text) = p::str(v, "subject") {
        let text = text.replace(['\r', '\n'], " ");
        if text != c.subject {
            c.subject = text;
            drop_broken_subject(c);
        }
    }
    // The body as plain text: what didn't change keeps its formatting.
    if let Some(text) = p::str(v, "body") {
        let body_before = c.body.text().clone();
        c.body.set_plain(text).map_err(|e| fail(e.to_string()))?;
        if c.body.text() != &body_before {
            c.note_body_edit();
        }
    }
    if let Some(i) = importance {
        c.importance = i;
    }
    if let Some(a) = account {
        c.account = a;
    }
    if let Some(from) = from {
        c.from = from;
    }
    if was_encrypted {
        let after = c.clone();
        if !encrypts(s, &after) {
            compose_mut(s)?.encrypt = Some(true);
        }
    }
    if was_signed {
        let after = compose_mut(s)?.clone();
        if !signs(s, &after) {
            compose_mut(s)?.sign = Some(true);
        }
    }
    let c = compose_mut(s)?;
    if *c != before {
        c.dirty = true;
    }
    done()
}

/// A spelling replacement in the Subject: one step of [`undo_writing`], and nothing if the
/// characters at `[from, to)` are no longer `expected`.
fn replace_subject(s: &mut Session, v: &Value) -> CmdResult {
    p::only(v, &["from", "to", "expected", "text"])?;
    let from = super::format::position(v, "from")?.ok_or_else(|| bad("`from` (number) is required"))?;
    let to = super::format::position(v, "to")?.ok_or_else(|| bad("`to` (number) is required"))?;
    let expected = p::req_str(v, "expected")?;
    let text = p::req_str(v, "text")?.replace(['\r', '\n'], " ");
    let span = to.saturating_sub(from);
    if from >= to || expected.chars().count() != span || !plain_line(expected, false) || !plain_line(&text, true) {
        return Err(bad("expected and replacement must be on one line"));
    }
    let c = compose_mut(s)?;
    let Some(start) = char_byte(&c.subject, from) else {
        return Err(fail("the text has changed at the place to replace"));
    };
    let Some(end) = char_byte(&c.subject, to) else {
        return Err(fail("the text has changed at the place to replace"));
    };
    if c.subject.get(start..end) != Some(expected) {
        return Err(fail("the text has changed at the place to replace"));
    }
    if expected == text {
        return Ok(json!({"subject": c.subject}));
    }
    let mut next = String::new();
    next.push_str(c.subject.get(..start).unwrap_or(""));
    next.push_str(&text);
    next.push_str(c.subject.get(end..).unwrap_or(""));
    align_body(c);
    c.subject_edits.redo.clear();
    c.body.clear_redo();
    c.body.end_typing();
    let before = std::mem::replace(&mut c.subject, next);
    c.subject_edits.undo.push(SubjectStep::Subject { before, after: c.subject.clone() });
    cap_subject_steps(&mut c.subject_edits.undo);
    c.dirty = true;
    Ok(json!({"subject": c.subject}))
}

/// At most this many Subject replacements stay on the undo stack. Body steps are capped with the text.
const MAX_SUBJECT_STEPS: usize = 100;

fn plain_line(text: &str, allow_empty: bool) -> bool {
    let mut count = 0usize;
    for c in text.chars() {
        if c.is_control() {
            return false;
        }
        count = count.saturating_add(1);
        if count > 256 {
            return false;
        }
    }
    allow_empty || count > 0
}

/// Byte index of character `chars`, or the end when `chars` is the length. `None` when past the end.
fn char_byte(text: &str, chars: usize) -> Option<usize> {
    let mut seen = 0usize;
    for (index, _) in text.char_indices() {
        if seen == chars {
            return Some(index);
        }
        seen = seen.saturating_add(1);
    }
    (seen == chars).then_some(text.len())
}

/// Line body tokens up with steps the text can still undo.
///
/// A new step at the cap drops the oldest snapshot and the length stays the same, so the length
/// alone cannot tell a new step from none. [`RichBody::undo_pushes`] counts steps as they are
/// stored; the difference from the length is how many oldest steps the cap dropped.
fn align_body(c: &mut Compose) {
    let pushes = c.body.undo_pushes();
    let len = c.body.undo_len();
    let new_pushes = usize::try_from(pushes.saturating_sub(c.subject_edits.body_pushes)).unwrap_or(usize::MAX);
    let removed = c.subject_edits.body_len.saturating_add(new_pushes).saturating_sub(len);
    for _ in 0..removed {
        let Some(index) = c.subject_edits.undo.iter().position(|step| matches!(step, SubjectStep::Body)) else {
            break;
        };
        c.subject_edits.undo.remove(index);
    }
    // The cap keeps `len` snapshots. Markers past that cannot restore text.
    for _ in 0..new_pushes.min(len) {
        c.subject_edits.undo.push(SubjectStep::Body);
    }
    c.subject_edits.body_pushes = pushes;
    c.subject_edits.body_len = len;
}

fn cap_subject_steps(steps: &mut Vec<SubjectStep>) {
    let mut subjects = steps.iter().filter(|step| matches!(step, SubjectStep::Subject { .. })).count();
    while subjects > MAX_SUBJECT_STEPS {
        let Some(index) = steps.iter().position(|step| matches!(step, SubjectStep::Subject { .. })) else { break };
        steps.remove(index);
        subjects = subjects.saturating_sub(1);
    }
}

/// The newest Subject step no longer matches what the line says: the owner typed over it.
fn drop_broken_subject(c: &mut Compose) {
    let undo_broken = c.subject_edits.undo.iter().rev().find_map(|step| match step {
        SubjectStep::Subject { after, .. } => Some(after != &c.subject),
        SubjectStep::Body => None,
    });
    if undo_broken == Some(true) {
        c.subject_edits.undo.retain(|step| matches!(step, SubjectStep::Body));
    }
    let redo_broken = c.subject_edits.redo.iter().rev().find_map(|step| match step {
        SubjectStep::Subject { before, .. } => Some(before != &c.subject),
        SubjectStep::Body => None,
    });
    if redo_broken == Some(true) {
        c.subject_edits.redo.retain(|step| matches!(step, SubjectStep::Body));
    }
}

impl Compose {
    /// The text gained a step, which clears Redo, including a Subject replacement undone just now.
    pub(crate) fn note_body_edit(&mut self) {
        self.subject_edits.redo.clear();
    }
}

/// Whether `compose.undo` has a step while no signature is open: the text, or a Subject replacement.
pub(super) fn writing_can_undo(s: &Session) -> bool {
    let Some(c) = s.compose.as_ref() else { return false };
    c.body.can_undo() || subject_can_undo(c)
}

/// Whether `compose.redo` has a step while no signature is open.
pub(super) fn writing_can_redo(s: &Session) -> bool {
    let Some(c) = s.compose.as_ref() else { return false };
    c.body.can_redo() || subject_can_redo(c)
}

fn subject_can_undo(c: &Compose) -> bool {
    c.subject_edits
        .undo
        .iter()
        .rev()
        .find_map(|step| match step {
            SubjectStep::Subject { after, .. } => Some(after == &c.subject),
            SubjectStep::Body => None,
        })
        .unwrap_or(false)
}

fn subject_can_redo(c: &Compose) -> bool {
    c.subject_edits
        .redo
        .iter()
        .rev()
        .find_map(|step| match step {
            SubjectStep::Subject { before, .. } => Some(before == &c.subject),
            SubjectStep::Body => None,
        })
        .unwrap_or(false)
}

/// Undo the latest body edit or Subject replacement. A signature open in File › Signatures is the
/// other command's, and is not handled here.
pub(super) fn undo_writing(s: &mut Session) -> CmdResult {
    let done = {
        let c = s.compose.as_mut().ok_or_else(|| fail("no message is being written"))?;
        align_body(c);
        let mut done = false;
        loop {
            match c.subject_edits.undo.pop() {
                Some(SubjectStep::Body) => {
                    if super::format::step_compose_body(c, false) {
                        c.subject_edits.redo.push(SubjectStep::Body);
                        c.subject_edits.body_len = c.body.undo_len();
                        c.dirty = true;
                        done = true;
                        break;
                    }
                }
                Some(SubjectStep::Subject { before, after }) => {
                    if c.subject != after {
                        continue;
                    }
                    c.subject = before.clone();
                    c.subject_edits.redo.push(SubjectStep::Subject { before, after });
                    c.dirty = true;
                    done = true;
                    break;
                }
                None => break,
            }
        }
        done
    };
    if !done {
        return Err(fail("nothing to undo in the message"));
    }
    Ok(super::format::state(s))
}

/// Redo the latest undone body edit or Subject replacement.
pub(super) fn redo_writing(s: &mut Session) -> CmdResult {
    let done = {
        let c = s.compose.as_mut().ok_or_else(|| fail("no message is being written"))?;
        let mut done = false;
        loop {
            match c.subject_edits.redo.pop() {
                Some(SubjectStep::Body) => {
                    if super::format::step_compose_body(c, true) {
                        c.subject_edits.undo.push(SubjectStep::Body);
                        c.subject_edits.body_len = c.body.undo_len();
                        c.dirty = true;
                        done = true;
                        break;
                    }
                }
                Some(SubjectStep::Subject { before, after }) => {
                    if c.subject != before {
                        continue;
                    }
                    c.subject = after.clone();
                    c.subject_edits.undo.push(SubjectStep::Subject { before, after });
                    c.dirty = true;
                    done = true;
                    break;
                }
                None => {
                    if super::format::step_compose_body(c, true) {
                        c.subject_edits.undo.push(SubjectStep::Body);
                        c.subject_edits.body_len = c.body.undo_len();
                        c.dirty = true;
                        done = true;
                    }
                    break;
                }
            }
        }
        done
    };
    if !done {
        return Err(fail("nothing to redo in the message"));
    }
    Ok(super::format::state(s))
}

fn attach(s: &mut Session, v: &Value) -> CmdResult {
    let (name, bytes) = match p::str(v, "data") {
        Some(data) => (p::req_str(v, "name")?.to_string(), base64_decode(data)?),
        None => source(v)?,
    };
    if bytes.len() > MAX_ATTACHMENT {
        return Err(failed!("{name} is larger than {mb} MB", name, mb = MAX_ATTACHMENT >> 20));
    }
    // Only the file's own name travels, never the folders it was in.
    let name = name.rsplit(['/', '\\']).next().unwrap_or("").trim().to_string();
    let name = if name.is_empty() { "attachment".to_string() } else { name };
    let mime = p::str(v, "mime").map(str::to_string).unwrap_or_else(|| mailcraft_mime::media_type_for(&name).to_string());
    let c = compose_mut(s)?;
    if c.attachments.len() >= MAX_ATTACHMENTS {
        return Err(fail("this message already has as many attachments as it can carry"));
    }
    let size = bytes.len();
    c.attachments.push(Attachment::new(name.clone(), mime, bytes));
    c.dirty = true;
    Ok(json!({"name": name, "size": size, "attachments": c.attachments.len()}))
}

fn remove_attachment(s: &mut Session, v: &Value) -> CmdResult {
    let index = p::u64(v, "index").ok_or_else(|| bad("`index` (number) is required"))? as usize;
    let c = compose_mut(s)?;
    if index >= c.attachments.len() {
        return Err(failed!("the message has no attachment {index}", index));
    }
    let removed = c.attachments.remove(index);
    c.dirty = true;
    Ok(json!({"removed": removed.name}))
}

fn signature(s: &mut Session, v: &Value) -> CmdResult {
    let (account, from) = s.compose.as_ref().map_or((0, String::new()), |c| (c.account, c.from.clone()));
    if let Some(name) = p::str(v, "name")
        && s.mailbox.signature(name).is_none()
    {
        return Err(failed!("no signature named \"{name}\"", name));
    }
    let reply = s.compose.as_ref().is_some_and(|c| is_response(c.mode));
    let sig = chosen_signature(s, account, &from, p::str(v, "name"), reply);
    let warning = signature_file_warning(s);
    let sig =
        sig.ok_or_else(|| if warning.is_empty() { fail("this account has no signature; add one in File › Options") } else { fail(warning.clone()) })?;
    let c = compose_mut(s)?;
    // In place of the one there, else where the caret is.
    let at = c.body.selection().head;
    put_signature(c, Some(&sig), at)?;
    c.signature_file_warning = warning;
    c.dirty = true;
    done()
}

/// Show and send an HTML signature as its simpler copy, or as the HTML again while that copy is
/// unedited ([`Session::run`] then takes the caret out of the copy, which is no longer shown).
fn signature_as_text(s: &mut Session, v: &Value) -> CmdResult {
    let value = p::bool(v, "value").ok_or_else(|| bad("`value` (bool) is required"))?;
    let c = compose_mut(s)?;
    let unedited = c.signature_unedited();
    let inserted = c.signature.as_mut().filter(|i| i.html.is_some()).ok_or_else(|| fail("the message has no HTML signature"))?;
    if !value && !unedited {
        return Err(fail("the signature was edited as text: its copy is what goes out"));
    }
    inserted.as_text = value;
    c.dirty = true;
    done()
}

/// Replace names typed on the recipient lines with the one person they stand for: among the
/// owner's contacts, and among `found`, the people an Exchange server account's address list has
/// for the name (#1262; a host looked them up, `ews_resolve_request`). A name with nobody is
/// answered in `unresolved`; one with several people is answered there too, and in `choices` with
/// who they are, for the owner to choose one (given back as `pick`); so is a name `more` says the
/// address list has more people for, even with one found. A name left is written back as it was
/// typed, so that the next Check Names reads it as one name again (`"Smith, John"`).
/// `directory` says whether the message's account has an address list to ask.
fn check_names(s: &mut Session, v: &Value) -> CmdResult {
    let c = s.compose.clone().ok_or_else(|| fail("no message is being written"))?;
    let found = directory_found(v)?;
    let more = names_with_more(v)?;
    let picks = picked(v)?;
    let mut put_in: Vec<String> = Vec::new();
    let mut unresolved: Vec<String> = Vec::new();
    let mut choices: Vec<Value> = Vec::new();
    let mut resolve = |line: &str| -> String {
        let parts: Vec<String> = Address::parse_list(line)
            .into_iter()
            .map(|a| {
                if a.is_valid() {
                    return a.full();
                }
                let typed = a.email.clone();
                let key = text_key(&typed);
                if let Some((_, address, given)) = picks.iter().find(|(text, _, _)| *text == key) {
                    put_in.push(given.clone());
                    return address.full();
                }
                let mut hits: Vec<Value> = Vec::new();
                let mut addresses: Vec<Address> = Vec::new();
                for k in s.mailbox.contacts.values().filter(|k| k.matches(&typed)) {
                    if let Some(address) = k.address().filter(|x| !addresses.iter().any(|y| y.same_mailbox(x))) {
                        hits.push(choice(&address, "contacts", &k.company, &k.department, &k.title, None));
                        addresses.push(address);
                    }
                }
                for person in found.iter().filter(|(text, _)| *text == key).flat_map(|(_, people)| people) {
                    let address = person.address();
                    if !addresses.iter().any(|y| y.same_mailbox(&address)) {
                        hits.push(choice(&address, "directory", &person.company, &person.department, &person.title, Some(person.kind)));
                        addresses.push(address);
                    }
                }
                let incomplete = more.contains(&key);
                match addresses.as_slice() {
                    [one] if !incomplete => one.full(),
                    _ => {
                        if !hits.is_empty() && (hits.len() > 1 || incomplete) && choices.len() < MAX_CHECK_NAMES {
                            choices.push(json!({"text": typed, "people": hits}));
                        }
                        unresolved.push(typed);
                        as_typed(&a)
                    }
                }
            })
            .collect();
        parts.join("; ")
    };
    let (to, cc, bcc) = (resolve(&c.to), resolve(&c.cc), resolve(&c.bcc));
    let directory = super::ews_mail::ews_resolve_request(s, &[]).is_ok();
    let now = compose_mut(s)?;
    if (&to, &cc, &bcc) != (&now.to, &now.cc, &now.bcc) {
        (now.to, now.cc, now.bcc) = (to, cc, bcc);
        now.dirty = true;
    }
    Ok(json!({"unresolved": unresolved, "choices": choices, "picked": put_in, "directory": directory}))
}

/// A name nobody stands for yet, as it was typed: quoted when it holds what splits a recipient
/// line, so that it is read as one name again.
fn as_typed(a: &Address) -> String {
    if a.name.is_empty() && a.email.contains([',', ';', '"']) { a.quoted() } else { a.full() }
}

/// A name as it is matched with what was looked up: one line, as it was sent, in any letter case.
fn text_key(text: &str) -> String {
    mailcraft_model::sync::one_line(text, mailcraft_model::sync::MAX_RESOLVE_TEXT).to_lowercase()
}

/// One person a name could stand for, as `choices` lists them.
fn choice(address: &Address, from: &str, company: &str, department: &str, title: &str, kind: Option<DirectoryKind>) -> Value {
    let mut out = json!({"name": address.name, "email": address.email, "from": from});
    for (key, value) in [("company", company), ("department", department), ("title", title)] {
        if !value.trim().is_empty() {
            out[key] = json!(value.trim());
        }
    }
    if let Some(kind) = kind {
        out["kind"] = json!(kind);
    }
    out
}

/// `pick` of Check Names: `{name as typed: {"name", "email"}}`, the one the owner chose for a
/// name of `choices`; with each, the name as it was given.
fn picked(v: &Value) -> Result<Vec<(String, Address, String)>, CmdError> {
    let Some(pick) = v.get("pick").filter(|f| !f.is_null()) else { return Ok(Vec::new()) };
    let pick = pick.as_object().ok_or_else(|| bad("`pick` is an object of names, each with the person chosen"))?;
    let mut out = Vec::new();
    for (text, person) in pick.iter().take(MAX_CHECK_NAMES) {
        let person: DirectoryPerson =
            serde_json::from_value(person.clone()).map_err(|_| bad("each name of `pick` has a person: {\"name\", \"email\"}"))?;
        let person = person.checked().ok_or_else(|| bad("a person of `pick` has no address mail can go to"))?;
        out.push((text_key(text), person.address(), text.clone()));
    }
    Ok(out)
}

/// `more` of Check Names: the names the address list has more people for than it listed.
fn names_with_more(v: &Value) -> Result<Vec<String>, CmdError> {
    let Some(more) = v.get("more").filter(|f| !f.is_null()) else { return Ok(Vec::new()) };
    let more = more.as_array().ok_or_else(|| bad("`more` is a list of names"))?;
    more.iter().take(MAX_CHECK_NAMES).map(|name| name.as_str().map(text_key).ok_or_else(|| bad("`more` is a list of names"))).collect()
}

/// `found` of Check Names: `{name as looked up: [person…]}`, read as hostile data. A person whose
/// address mail can't go to is passed over; at most [`MAX_CHECK_NAMES`] names, [`MAX_RESOLVE_PEOPLE`]
/// people each.
fn directory_found(v: &Value) -> Result<Vec<(String, Vec<DirectoryPerson>)>, CmdError> {
    let Some(found) = v.get("found").filter(|f| !f.is_null()) else { return Ok(Vec::new()) };
    let found = found.as_object().ok_or_else(|| bad("`found` is an object of names, each with a list of people"))?;
    let mut out = Vec::new();
    for (text, people) in found.iter().take(MAX_CHECK_NAMES) {
        let people = people.as_array().ok_or_else(|| bad("each name of `found` has a list of people"))?;
        let people: Vec<DirectoryPerson> = people
            .iter()
            .take(MAX_RESOLVE_PEOPLE)
            .filter_map(|p| serde_json::from_value::<DirectoryPerson>(p.clone()).ok())
            .filter_map(DirectoryPerson::checked)
            .collect();
        out.push((text_key(text), people));
    }
    Ok(out)
}

fn toggle_importance(s: &mut Session, level: Importance) -> CmdResult {
    let c = compose_mut(s)?;
    c.importance = if c.importance == level { Importance::Normal } else { level };
    c.dirty = true;
    Ok(json!({"importance": c.importance}))
}

fn high_importance(s: &mut Session, _: &Value) -> CmdResult {
    toggle_importance(s, Importance::High)
}

fn low_importance(s: &mut Session, _: &Value) -> CmdResult {
    toggle_importance(s, Importance::Low)
}

/// The message as written so far. `strict`: every recipient must be a deliverable address. Under
/// the Message-ID `message_id` when it is given (a draft saved again keeps its own, and so do the
/// Content-IDs of its pictures).
fn build_as(s: &Session, c: &Compose, strict: bool, message_id: Option<&str>) -> Result<Message, CmdError> {
    // Mail written in a shared mailbox is from its address, kept in its Drafts and sent through
    // it (#70): never from its owner's own account instead.
    let account = s.mailbox.account(c.account).or(s.mailbox.default_account()).ok_or_else(|| fail("add an account first (File › Add Account)"))?;
    let parse = |line: &str, what: &'static str| -> Result<Vec<Address>, CmdError> {
        let list = Address::parse_list(line);
        if strict && let Some(bad_one) = list.iter().find(|a| !a.is_valid()) {
            return Err(failed!(
                "\"{address}\" on the {what} line isn't an e-mail address",
                address = bad_one.email,
                what = mailcraft_i18n::Arg::words(what)
            ));
        }
        Ok(list)
    };
    let (to, cc, bcc) = (parse(&c.to, "To")?, parse(&c.cc, "Cc")?, parse(&c.bcc, "Bcc")?);
    // Where replies go: an address that isn't one never goes, a draft's included.
    let reply_to: Vec<Address> = parse(&c.reply_to, "Reply-To")?.into_iter().filter(Address::is_valid).take(MAX_REPLY_TO).collect();
    if strict && to.is_empty() && cc.is_empty() && bcc.is_empty() {
        return Err(fail("add at least one recipient"));
    }
    // From the sender address chosen (#797), while the account still sends from it; a message
    // sent is never from an address that isn't the account's.
    let from = account.from_address(&c.from);
    if strict && !c.from.trim().is_empty() && !from.email.eq_ignore_ascii_case(c.from.trim()) {
        return Err(failed!("{address} is no longer one of this account's sender addresses: choose another From", address = shown_address(&c.from)));
    }
    let now = s.now();
    // (Its Message-ID names the domain it is from, not the account's other one.)
    let domain = from.email.rsplit_once('@').map_or("", |(_, d)| d);
    let message_id = match message_id {
        Some(id) => id.to_string(),
        None => mailcraft_mime::new_message_id(
            domain,
            now,
            s.rev().wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ c.body.text().len() as u64 ^ (c.subject.len() as u64) << 32,
        ),
    };
    let (body, attachments) = body_and_attachments(c, &message_id);
    Ok(Message {
        account: account.id,
        in_reply_to: c.in_reply_to.clone(),
        references: c.references.clone(),
        from,
        to,
        cc,
        bcc,
        reply_to,
        subject: c.subject.trim().to_string(),
        date: now,
        received: now,
        body,
        attachments,
        read: true,
        importance: c.importance,
        read_receipt: c.read_receipt,
        delivery_receipt: c.delivery_receipt,
        sign: c.sign,
        encrypt: c.encrypt,
        follow_up: c.follow_up.map(|plan| {
            let (at, days) = match plan {
                FollowUpPlan::Days(d) => (now.saturating_add(i64::from(d).saturating_mul(86_400)), d),
                FollowUpPlan::At(at) => (at, 0),
            };
            FollowUp {
                days,
                ..FollowUp::new(at.min(now.saturating_add(MAX_FOLLOW_UP_AHEAD)), true, s.mailbox.messages.keys().next_back().copied().unwrap_or(0))
            }
        }),
        send_at: c.send_at,
        message_id,
        ..Default::default()
    })
}

/// Prepare the body and its parts together so embedded HTML-signature pictures are decoded once
/// and use the same Content-IDs in both the body and its attachments.
fn body_and_attachments(c: &Compose, message_id: &str) -> (Body, Vec<Attachment>) {
    let mut attachments = attachments_of(c, message_id);
    let signature = c.signature_html().filter(|_| c.format == BodyFormat::Html && sent_signature(c).is_some()).map(|html| {
        let local = message_id.split('@').next().unwrap_or("");
        let carried = c.signature.as_ref().map(|s| s.parts.as_slice()).unwrap_or_default();
        let reserved: HashSet<String> = attachments.iter().chain(carried).map(|p| p.content_id.to_ascii_lowercase()).collect();
        let unique = |n| {
            (0..=reserved.len())
                .map(|again| match again {
                    0 => format!("sig-{n}.html.{local}@mailcraft.invalid"),
                    _ => format!("sig-{n}.html-{again}.{local}@mailcraft.invalid"),
                })
                .find(|id| !reserved.contains(&id.to_ascii_lowercase()))
                .unwrap_or_default()
        };
        let (mut html, mut pictures) = mailcraft_mime_model::rich::html_signature_parts(html, &unique);
        // Resolve against all original signature parts before renaming any of them. Exact
        // matches take precedence over case-insensitive matches, including encoded CIDs.
        let originals = mailcraft_model::shown::PartIndex::new(carried);
        let blocks = mailcraft_html::parse_text(&html);
        let mut sources: HashMap<usize, HashSet<String>> = HashMap::new();
        for image in mailcraft_html::images(&blocks) {
            if let mailcraft_html::BlockKind::Image { src, .. } = &image.kind
                && let Some((index, _)) = originals.find(src)
            {
                sources.entry(index).or_default().insert(src.clone());
            }
        }
        let mut used: HashSet<String> = attachments.iter().chain(&pictures).map(|p| p.content_id.to_ascii_lowercase()).collect();
        let mut replacements = HashMap::new();
        let first = pictures.len().saturating_add(1);
        for (index, part) in carried.iter().enumerate() {
            let mut part = part.clone();
            if !used.insert(part.content_id.to_ascii_lowercase()) {
                let id = unique(first.saturating_add(index));
                // Collect every spelling, but never scan the whole HTML per spelling.
                for src in sources.remove(&index).unwrap_or_default() {
                    replacements.insert(mailcraft_html::escape(&src), format!("cid:{}", mailcraft_html::escape(&id)));
                }
                part.content_id = id;
                used.insert(part.content_id.to_ascii_lowercase());
            }
            pictures.push(part);
        }
        if !replacements.is_empty() {
            html = remap_signature_sources(&html, &replacements);
        }
        if !pictures.is_empty() {
            html = format!("{SIGNATURE_START}{html}{SIGNATURE_END}");
        }
        (html, pictures)
    });
    let body = body_of(c, message_id, signature.as_ref().map(|(html, _)| html.as_str()));
    if let Some((_, pictures)) = signature {
        attachments.extend(pictures);
    }
    (body, attachments)
}

/// Rewrite image sources in a single pass over HTML produced by html_signature_parts.
/// Its tags and attribute names are lowercase, values double-quoted and escaped, and
/// comments and raw-text elements removed. Never use this on uncleaned HTML.
pub(super) fn remap_signature_sources(html: &str, replacements: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(html.len());
    for segment in html.split_inclusive('>') {
        let replacement = segment.rsplit_once("<img ").and_then(|(before, attrs)| {
            let (attrs, value) = attrs.split_once("src=\"")?;
            // A src-like suffix of another attribute is not the image's src.
            if !attrs.is_empty() && !attrs.ends_with(' ') {
                return None;
            }
            let (src, after) = value.split_once('"')?;
            let target = replacements.get(src)?;
            Some((before, attrs, target, after))
        });
        match replacement {
            Some((before, attrs, target, after)) => {
                out.push_str(before);
                out.push_str("<img ");
                out.push_str(attrs);
                out.push_str("src=\"");
                out.push_str(target);
                out.push('"');
                out.push_str(after);
            }
            None => out.push_str(segment),
        }
    }
    out
}

/// What is sent of the owner's text: HTML with a plain-text part, or plain text only.
/// The original quoted below follows it, in both forms.
fn body_of(c: &Compose, message_id: &str, signature_html: Option<&str>) -> Body {
    let text = c.body.text();
    let quote_text = c.quote.as_ref().map_or("", |q| q.text.as_str());
    let quote_html = c.quote.as_ref().map(|q| q.html.as_str());
    // The pictures the owner put in the text (#547): `<img>`s of the HTML, `[picture]` in words.
    let img = |id: u32| c.pictures.iter().find(|p| p.id == id).map(|p| Img::of(p, picture_cid(p, message_id)));
    let say = |id: u32| {
        c.pictures
            .iter()
            .find(|p| p.id == id)
            .map(|p| if p.alt.is_empty() { mailcraft_model::pictures::PLACEHOLDER.to_string() } else { p.alt.clone() })
    };
    let Some((before, sig, after)) = sent_signature(c) else {
        let plain = format!("{}{quote_text}", text.to_plain_with(say));
        return match c.format {
            BodyFormat::Html => Body { text: plain, html: Some(mailcraft_mime_model::rich::document(&to_html_with(text, &img), quote_html)) },
            BodyFormat::Plain => Body { text: plain, html: None },
        };
    };
    // The signature laid out as it was made, its pictures the message's own parts.
    let parts = [before.as_ref().map(|t| t.to_plain_with(say)), Some(sig.plain()), after.as_ref().map(|t| t.to_plain_with(say))];
    let plain = format!("{}{quote_text}", parts.into_iter().flatten().collect::<Vec<_>>().join("\n"));
    match c.format {
        BodyFormat::Html => {
            let cid = |p: &Picture| signature_cid(p, message_id);
            // An HTML signature goes out as the owner wrote it, cleaned, unless they edited it here.
            let html = [
                before.as_ref().map(|t| to_html_with(t, &img)),
                Some(signature_html.map_or_else(|| mailcraft_mime_model::rich::signature_html(&sig, &cid), str::to_string)),
                after.as_ref().map(|t| to_html_with(t, &img)),
            ];
            Body { text: plain, html: Some(mailcraft_mime_model::rich::document(&html.into_iter().flatten().collect::<String>(), quote_html)) }
        }
        BodyFormat::Plain => Body { text: plain, html: None },
    }
}

/// The text before the signature, the signature as it goes out (only the pictures its text
/// still shows), and the text after it; `None` when the message has no signature.
fn sent_signature(c: &Compose) -> Option<(Option<RichText>, Signature, Option<RichText>)> {
    let inserted = c.signature.as_ref()?;
    let (before, sig, after) = c.body.text().around_signature()?;
    Some((before, Signature::assemble(&inserted.name, sig, &inserted.pictures, inserted.layout), after))
}

/// A signature picture's Content-ID: unique to the message, and naming nothing of the owner.
fn signature_cid(p: &Picture, message_id: &str) -> String {
    let local = message_id.split('@').next().unwrap_or("");
    format!("sig-{}.{local}@mailcraft.invalid", p.id)
}

/// A picture the owner put in the text: its Content-ID, unique to the message and naming nothing
/// of the owner. (A draft reads it back by the `pic-<id>.` it starts with.)
fn picture_cid(p: &Picture, message_id: &str) -> String {
    let local = message_id.split('@').next().unwrap_or("");
    format!("{PICTURE_CID}{}.{local}@mailcraft.invalid", p.id)
}

/// What a Content-ID of a picture the owner put in the text starts with.
const PICTURE_CID: &str = "pic-";

/// What goes with the message: the attachments, and in HTML the pictures of the text, of the
/// signature and of the quoted original (a forward's, in Plain Text, as ordinary files).
fn attachments_of(c: &Compose, message_id: &str) -> Vec<Attachment> {
    let mut all = Vec::new();
    if c.format == BodyFormat::Html {
        // Only the pictures the text shows (one that was deleted stays for undo, not for sending).
        let held: std::collections::HashSet<u32> = c.body.text().pictures().into_iter().collect();
        all.extend(c.pictures.iter().filter(|p| held.contains(&p.id)).map(|p| Attachment {
            name: if p.name.is_empty() { format!("picture.{}", p.mime.rsplit('/').next().unwrap_or("png")) } else { p.name.clone() },
            mime: p.mime.clone(),
            content_id: picture_cid(p, message_id),
            inline: true,
            data: p.data.clone(),
            ..Default::default()
        }));
    }
    if c.format == BodyFormat::Html
        && let Some((_, sig, _)) = sent_signature(c)
    {
        all.extend(sig.pictures().iter().map(|p| Attachment {
            name: p.name.clone(),
            mime: p.mime.clone(),
            content_id: signature_cid(p, message_id),
            inline: true,
            data: p.data.clone(),
            ..Default::default()
        }));
    }
    // A forward carries the whole original: in Plain Text, where nothing shows them in place, the
    // pictures its quote drew go as ordinary files (#2424). A reply sends them only to show them.
    if let Some(q) = &c.quote {
        let inline = match c.format {
            BodyFormat::Html => Some(true),
            BodyFormat::Plain => q.forward.then_some(false),
        };
        if let Some(inline) = inline {
            all.extend(q.pictures.iter().map(|p| Attachment { inline, ..p.clone() }));
        }
    }
    // Own pictures, then the quoted original, then ordinary files: a file that repeats a
    // picture's Content-ID must not become the first matching part after saving a draft.
    all.extend(c.attachments.iter().cloned());
    all
}

/// The original a reply or forward being written answers or forwards, and the others a forward of
/// several forwards (#360); those that are gone are left out.
fn answers_of(s: &Session, c: &Compose) -> Option<Answers> {
    let forward = match c.mode {
        ComposeMode::Forward => true,
        ComposeMode::Reply | ComposeMode::ReplyAll => false,
        _ => return None,
    };
    let mut originals = c.source.iter().chain(&c.also).filter_map(|id| s.mailbox.message(*id)).map(|original| Answers {
        message: original.id,
        message_id: original.message_id.clone(),
        forward,
        also: Vec::new(),
    });
    let first = originals.next()?;
    Some(Answers { also: originals.collect(), ..first })
}

fn send(s: &mut Session, params: &Value) -> CmdResult {
    use crate::send_warnings::{CONFIRMED, Lines, MOVE_TO_BCC, describe, said};
    let before = s.compose.clone().ok_or_else(|| fail("no message is being written"))?;
    // Move to Bcc (#509): the people outside the organisation go from To and Cc to Bcc first.
    let lines = Lines::of(s).unwrap_or_default();
    let lines = if said(params, MOVE_TO_BCC) { s.outsiders_to_bcc(&lines) } else { lines };
    // Asked first (#509): a recipient who looks like somebody the owner writes to but isn't, or
    // people outside the organisation who would see each other, unless the owner said to send
    // anyway. Nothing changes: the message stays as it is being written.
    if !said(params, CONFIRMED) {
        let warnings = s.send_warnings_of(&lines);
        if !warnings.is_empty() {
            return Err(failed!(
                "not sent: {why}. Send with \"confirmed\": true to send it anyway, or with \"moveToBcc\": true to move the people outside the organisation to Bcc first",
                why = describe(&warnings)
            ));
        }
    }
    if let Some(c) = s.compose.as_mut() {
        (c.to, c.cc, c.bcc) = (lines.to.clone(), lines.cc.clone(), lines.bcc.clone());
    }
    let sent = send_now(s);
    if sent.is_err() {
        // Not sent: the message stays exactly as it was being written.
        s.compose = Some(before);
    }
    sent
}

/// Send, with the Send time Delay Delivery gave the message (#950), or the wait Undo Send adds.
pub(super) fn send_now(s: &mut Session) -> CmdResult {
    let c = s.compose.clone().ok_or_else(|| fail("no message is being written"))?;
    // A draft of a Microsoft account goes as the draft its server has (R3.4.2): the same
    // Message-ID, marker and server id, brought up to date and sent there.
    let saved =
        c.draft.and_then(|d| s.mailbox.message(d).cloned()).filter(|d| d.server_draft.is_some() && s.mailbox.keeps_drafts_on_server(d.account));
    let mut m = build_as(s, &c, true, saved.as_ref().map(|d| d.message_id.as_str()).filter(|id| !id.is_empty()))?;
    // (A marker still finding a clear copy an earlier save may have left, the draft's kept here or
    // one on the mailbox's list, is never this send's: the look would take its draft away. It is
    // looked for by the list, and this one gets a marker of its own below, #2222.)
    let mut retired = None;
    if let Some(d) = saved.as_ref().filter(|d| d.account == m.account) {
        (m.server, m.server_draft) = (d.server.clone(), d.server_draft.clone());
        if let Some(sd) = m.server_draft.as_mut() {
            (sd.pending, sd.saves) = (true, sd.saves.saturating_add(1));
            let listed = s.mailbox.clear_markers.iter().any(|c| c.account == d.account && c.marker == sd.marker);
            if !sd.marker.is_empty() && (listed || d.local_only) {
                retired = Some(std::mem::take(&mut sd.marker));
                // (Nor is the server's copy, which still carries that marker until this goes: a
                // look during the wait would take the draft waiting to be sent. It goes as a new
                // draft, the old copy taken away by the look, #2424.)
                m.server = None;
                sd.synced = None;
            }
        }
    }
    let as_draft = m.server_draft.is_some();
    let account = s.mailbox.account(m.account).cloned().ok_or_else(|| fail("the account is gone"))?;
    // Nothing here sends its mail, and it isn't a local account either: the message stays as it
    // is being written, neither queued nor filed as sent.
    if account.kind == AccountKind::Unknown {
        return Err(super::account::added_by_newer(
            &account,
            "which sends its mail: send this message from another account, or save it as a draft to send it from that version",
        ));
    }
    // Nor does a Zimbra account yet: its sending is not built, and the message would be filed as
    // sent without having gone anywhere.
    if account.kind == AccountKind::Zimbra {
        return Err(failed!(
            "{why}: send this message from another account, or save it as a draft",
            why = mailcraft_i18n::Arg::words(SENDING_NOT_BUILT)
        ));
    }
    // What it will be is decided now, from the account's setting as it stands and the owner's
    // choice for this message (#30 R16a): signed with the key the account signs with, or refused
    // here, never sent unsigned.
    m.sign_with = super::signing::will_sign(s, &c).map_err(super::signing::send_refused)?;
    // And what it is Encrypted to, or why it can't be: a recipient with no key stops the send and
    // is named, never sent in the clear (R18).
    match super::encrypting::will_encrypt(s, &c) {
        super::encrypting::Will::Encrypted { to, .. } => {
            m.encrypt_with = Some(to);
            // Decided: a change of the account's setting before it goes doesn't take it back, and
            // a key gone by then holds it rather than sending it in the clear.
            m.encrypt = Some(true);
        }
        other => {
            if let Some(e) = super::encrypting::send_refused(&other) {
                return Err(e);
            }
        }
    }
    // An account that sends its mail queues the message for the next Send/Receive; a local one
    // has nowhere to send it, so it is filed as sent (and delivered to local accounts it names).
    let queued = account.kind.sends_mail();
    let kind = if queued { FolderKind::Outbox } else { FolderKind::Sent };
    // Not before its Send time; a time that has passed is no delay. Else the wait of Undo Send,
    // if the owner has one. Its Date is the time it is to go, so that what is sent is the same
    // at every run.
    let clock = s.now();
    let wanted = c.send_at.filter(|at| *at > clock);
    if wanted.is_some() && !queued {
        return Err(fail("this account sends no mail, so a message can't wait for a time: send it now, or save it as a draft"));
    }
    let waits = s.prefs.undo_send();
    let by_wait = wanted.is_none() && queued && waits > 0;
    m.send_at = wanted.or(by_wait.then(|| clock.saturating_add(i64::from(waits))));
    if let Some(at) = m.send_at {
        (m.date, m.received) = (at, at);
    }
    m.folder = s
        .mailbox
        .folder_of_kind(account.id, kind)
        .ok_or_else(|| failed!("this account has no {folder} folder", folder = mailcraft_i18n::Arg::folder(kind.default_name())))?;
    // The original is marked replied or forwarded once this has gone (#154): from the Outbox when
    // the server has taken it, at once for a local account, which files it as sent.
    m.answers = answers_of(s, &c).or_else(|| c.draft.and_then(|d| s.mailbox.message(d)).and_then(|d| d.answers.clone()));
    let id = s.mailbox.add_message(m.clone())?;
    // A draft begun elsewhere and sent here is queued here: it carries MailCraft's marker, as one
    // saved here does, so that it is the owner's to send and never taken for mail the server
    // itself put in the Outbox (`graph_send::from_server`).
    if let Some(marker) = retired {
        let until = s.now().saturating_add(mailcraft_model::sync::LATE_SAVE);
        super::graph_drafts::add_marker(&mut s.mailbox, m.account, marker, until);
    }
    let now = u64::try_from(s.now()).unwrap_or_default();
    let tag = s.mailbox.draft_tag();
    if let Ok(going) = s.mailbox.message_mut(id)
        && let Some(sd) = going.server_draft.as_mut().filter(|sd| sd.marker.is_empty())
    {
        sd.marker = super::graph_drafts::marker(&tag, id, now);
    }
    if !queued {
        s.mailbox.mark_answered(id);
    }
    if let Some(d) = draft_still(s, &c) {
        // The draft became this message: one the server has goes from there by being sent, not
        // by being deleted.
        let _ = if as_draft { s.mailbox.forget_message(d) } else { s.mailbox.remove_message(d) };
    }
    let mut delivered = 0;
    if !queued {
        let locals: Vec<(Id, String)> = s
            .mailbox
            .accounts
            .iter()
            .filter(|a| a.kind == AccountKind::Local && !a.email.is_empty())
            .map(|a| (a.id, a.email.to_lowercase()))
            .collect();
        for (local, email) in locals {
            if !m.recipients().any(|r| r.email.to_lowercase() == email) {
                continue;
            }
            let Some(inbox) = s.mailbox.folder_of_kind(local, FolderKind::Inbox) else { continue };
            let copy = Message { id: 0, folder: inbox, read: false, bcc: Vec::new(), answers: None, follow_up: None, ..m.clone() };
            let cid = s.mailbox.add_message(copy)?;
            let clock = s.rule_clock();
            s.mailbox.apply_rules(cid, &clock);
            delivered += 1;
        }
    }
    s.compose = None;
    s.undo_send = by_wait.then_some(id);
    // (This command's own step is pushed once it returns.)
    s.undo_send_step = by_wait.then(|| s.undo_steps_moved().wrapping_add(1));
    Ok(json!({"id": id, "queued": queued, "delivered": delivered, "sendAt": m.send_at, "wait": by_wait}))
}

fn save_draft(s: &mut Session, _: &Value) -> CmdResult {
    let c = s.compose.clone().ok_or_else(|| fail("no message is being written"))?;
    // Saved by the timer or put aside unasked for another message, a message that was no draft
    // before is one that Don't Save takes out of Drafts again (#286); saved on anybody's asking,
    // it is a draft for good. (So is one made as another program sent the draft it was, #1523.)
    let sent_elsewhere = c.draft.and_then(|d| s.mailbox.message(d)).is_some_and(|m| !m.draft);
    let autosaved = match s.saving {
        crate::session::Saving::Background | crate::session::Saving::Unasked => c.draft.is_none() || sent_elsewhere || c.autosaved,
        crate::session::Saving::Asked => false,
    };
    // Whole, so that what the server had of it is worked out from its real content (R6.1); as it
    // is when that can't be read.
    // (Not what is a draft no more: another program sent it, and what is written here is a new one, #1523.)
    let old = draft_still(s, &c).and_then(|d| s.loaded_message(d).ok().map(|m| Message::clone(&m)).or_else(|| s.mailbox.message(d).cloned()));
    let mut m = build_as(s, &c, false, old.as_ref().map(|o| o.message_id.as_str()).filter(|id| !id.is_empty()))?;
    m.draft = true;
    // A draft is editable state, not the outgoing plain-text representation. Keep its pictures
    // and positions without changing the format chosen by the owner. Send always uses build_as
    // with the original Compose, so draft-only pictures never leak into a plain-text send.
    if c.format == BodyFormat::Plain && c.has_pictures() {
        let html = Compose { format: BodyFormat::Html, ..c.clone() };
        (m.body, m.attachments) = body_and_attachments(&html, &m.message_id);
        m.draft_plain = true;
    }
    // A reply or forward kept as a draft still knows its original, to be marked once it is sent.
    m.answers = answers_of(s, &c).or_else(|| old.as_ref().and_then(|o| o.answers.clone()));
    m.folder = s.mailbox.folder_of_kind(m.account, FolderKind::Drafts).ok_or_else(|| fail("this account has no Drafts folder"))?;
    // Saved again in the same account: what the mailbox keeps of it beside what is written (where
    // its server has it, and its marks) stays, so that the server's copy is changed in place
    // rather than made a second time (R3.4.1).
    if let Some(old) = old.as_ref().filter(|o| o.account == m.account) {
        (m.server, m.server_draft, m.uid, m.synced) = (old.server.clone(), old.server_draft.clone(), old.uid, old.synced);
        (m.read, m.flag, m.flag_due, m.categories, m.pinned) = (old.read, old.flag, old.flag_due, old.categories.clone(), old.pinned);
    }
    // A draft that is to be Encrypted stays on this computer, on every kind of account: what a
    // server would be given of it is its clear text (R20). Here it is kept Encrypted to the owner's
    // own key (what is kept of it is the Encrypted message, which can't be opened to edit until
    // decrypting is built, part 6); where the host can't, it is kept as it was written, and the
    // window says so. A clear copy an earlier save put on a server (in this account or the one it
    // was written from before) is deleted there as a discarded draft is, and the draft made here
    // again as a draft of this computer's alone; should it not be taken out here, it stays in Drafts
    // as it is, and the window says so: never forgotten here while the server still has it.
    m.local_only = super::encrypting::keeps_draft_here(s, &c);
    let graph = s.mailbox.keeps_drafts_on_server(m.account) && !m.local_only;
    let mut away_from_server = false;
    let mut sealed = None;
    if m.local_only {
        away_from_server = old.as_ref().is_some_and(|o| !o.local_only && (o.server.is_some() || o.uid != 0));
        // (Its marker stays when the server may have a copy this computer never heard of, a save
        // whose answer never came: that copy is looked for by it, across a restart too, until it is
        // found and taken away or found not to be there. Nothing else of the server's is kept.
        // CodeRabbit on #1116.)
        let leftover = m
            .server_draft
            .take()
            .filter(|sd| !away_from_server && m.server.is_none() && !sd.marker.is_empty())
            .map(|sd| mailcraft_model::sync::ServerDraft { pending: false, ..sd });
        (m.server_draft, m.sealed_draft) = (leftover, false);
        if away_from_server {
            (m.server, m.uid, m.synced) = (None, 0, None);
        }
        sealed = Some(super::encrypting::seal_draft(s, &mut m).is_ok());
    }
    if graph {
        // Begun as an answer to, or a forward of, a message its server has: made there as one.
        // Not a forward as an attachment: made as a forward, it would have the source's files
        // beside the attached message, and a meeting request would be forwarded as itself (#315).
        let of =
            c.source.filter(|_| !c.as_attachment).and_then(|src| s.mailbox.message(src)).filter(|src| src.account == m.account).and_then(|src| {
                let id = src.server.as_ref().filter(|server| !server.gone)?.id.clone();
                let kind = match c.mode {
                    ComposeMode::Reply => DraftKind::Reply,
                    ComposeMode::ReplyAll => DraftKind::ReplyAll,
                    ComposeMode::Forward => DraftKind::Forward,
                    _ => return None,
                };
                Some(DraftOf { id, kind })
            });
        let mut sd = m.server_draft.take().unwrap_or_else(|| ServerDraft { of, ..Default::default() });
        // Kept here until now, its marker still finding a clear copy an earlier save may have left:
        // saved in the clear, it goes up with a marker of its own, the old one looked for by the
        // mailbox's list (this draft never taken for that copy, CodeRabbit on #1116).
        if let Some(was) = old.as_ref().filter(|o| o.local_only && !sd.marker.is_empty()).map(|o| o.id) {
            let now = s.now();
            super::graph_drafts::add_marker(
                &mut s.mailbox,
                m.account,
                std::mem::take(&mut sd.marker),
                now.saturating_add(mailcraft_model::sync::LATE_SAVE),
            );
            // (Made from the time, which may be the same second: never one still looked for.)
            let (tag, seed) = (s.mailbox.draft_tag(), u64::try_from(now).unwrap_or_default());
            let listed = |marker: &String| s.mailbox.clear_markers.iter().any(|c| c.marker == *marker);
            sd.marker = (1..=mailcraft_model::sync::MAX_CLEAR_MARKERS as u64 + 1)
                .map(|n| super::graph_drafts::marker(&tag, was, seed.wrapping_add(n)))
                .find(|marker| !listed(marker))
                .unwrap_or_default();
        }
        // A draft the server had from elsewhere, edited here for the first time: what the server
        // had is what it was before.
        if sd.synced.is_none()
            && let Some(old) = old.as_ref().filter(|o| o.account == m.account && o.server.is_some() && !o.unfetched)
        {
            sd.synced = Some(DraftState::of(old));
        }
        sd.pending = true;
        sd.saves = sd.saves.saturating_add(1);
        // Saved again: a clear copy is looked for afresh once it goes Encrypted again.
        sd.clear_looked = false;
        m.server_draft = Some(sd);
    }
    // A JMAP account whose server stores every message encrypted is given it encrypted (#1523), whole. (By a
    // number no save of this draft had, in whichever account: an answer still on its way is never this one's.)
    let given = old.as_ref().map_or(0, |o| super::jmap_drafts::given(s, o));
    if !m.local_only && s.mailbox.account(m.account).is_some_and(|a| a.kind == AccountKind::Jmap && a.encrypted_bodies) {
        let sd = m.server_draft.get_or_insert_default();
        (sd.pending, sd.saves) = (true, sd.saves.max(given).saturating_add(1));
    }
    // (The copy a server has goes by being deleted there, as when a draft is discarded: what is made
    // here is a new message with nothing of the server's. One that can't be deleted stays as it is,
    // beside the new one.)
    let replaced = match old.as_ref().map(|o| o.id) {
        Some(d) if away_from_server => s.mailbox.remove_message(d).is_ok(),
        _ => false,
    };
    let earlier_copy = away_from_server.then_some(replaced);
    // From another account now: the copy the first one's server has goes once this one is stored (#1523).
    let left_behind = old
        .as_ref()
        .filter(|o| o.account != m.account && !away_from_server && s.mailbox.is_own_jmap_draft(o))
        .and_then(|o| o.server.as_ref().filter(|server| !server.gone).map(|server| (o.account, server.id.clone(), server.folder.clone())));
    let id = match old.as_ref().map(|o| o.id) {
        Some(d) if !replaced && !away_from_server => {
            m.id = d;
            *s.mailbox.message_mut(d)? = m;
            d
        }
        _ => s.mailbox.add_message(m)?,
    };
    super::jmap_drafts::saved(s, id, old.as_ref().map(|o| o.account), given);
    if let Some((account, there, mailbox)) = left_behind {
        super::jmap_drafts::delete_there(&mut s.mailbox, account, there, mailcraft_model::DraftCopy { mailbox, after: Some(id) });
    }
    let now = u64::try_from(s.now()).unwrap_or_default();
    let tag = s.mailbox.draft_tag();
    if graph
        && let Ok(m) = s.mailbox.message_mut(id)
        && let Some(sd) = m.server_draft.as_mut().filter(|sd| sd.marker.is_empty())
    {
        sd.marker = super::graph_drafts::marker(&tag, id, now);
    }
    let c = compose_mut(s)?;
    c.draft = Some(id);
    c.draft_sealed = sealed;
    if earlier_copy.is_some() {
        c.clear_copy_deleted = earlier_copy;
    }
    c.autosaved = autosaved;
    // (Whoever saved it, what the owner wrote in it stays theirs until it is closed, #494.)
    c.dirty = false;
    match earlier_copy {
        // A copy saved before Encrypt was on, in the clear, is still on the server (#30 part 7).
        Some(false) => Ok(json!({"draft": id, "clearCopyLeft": true})),
        _ => Ok(json!({"draft": id})),
    }
}

fn close(s: &mut Session, v: &Value) -> CmdResult {
    // (Saved to Drafts first unless `discard`, by `saves_first`; what was last saved stays there.)
    let closed = s.compose.take();
    // But what only the background saves put in Drafts goes with Don't Save (#286), as Discard
    // takes a draft away (a Microsoft account's from its server too).
    if p::bool(v, "discard") == Some(true)
        && let Some(d) = closed.filter(|c| c.autosaved).and_then(|c| draft_still(s, &c))
    {
        match s.mailbox.remove_message(d) {
            // (Closing is no step to undo, but the mailbox changed and is saved.)
            Ok(_) => s.dirty = true,
            Err(e) => log::info!("a message saved in the background stays in Drafts: {e}"),
        }
    }
    done()
}

/// Pop Out (#286): what the window is to move into a window of its own. Nothing of the message
/// changes here; the host with windows puts it there ([`Session::run`] made it current).
fn pop_out(s: &mut Session, _: &Value) -> CmdResult {
    let id = s.compose_id().ok_or_else(|| fail("no message is being written"))?;
    Ok(json!({"compose": id, "popOut": true}))
}

fn discard(s: &mut Session, _: &Value) -> CmdResult {
    let written = s.compose.take();
    // Already gone is fine. (One a JMAP account's server has goes there too, with the next run.)
    let still = written.as_ref().and_then(|c| draft_still(s, c));
    let deleted = match still {
        Some(d) => s.mailbox.remove_message(d).is_ok() || s.mailbox.message(d).is_none(),
        None => written.is_some_and(|c| draft_gone(s, &c)),
    };
    Ok(json!({"draftDeleted": deleted}))
}

/// Someone a name or address being typed could be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    pub name: String,
    pub email: String,
    /// From the contacts, rather than from mail that was exchanged.
    pub contact: bool,
}

/// What was typed for a person, as [`suggest`] compares a name and an address with it.
pub(crate) struct Typed {
    q: String,
    wanted: Vec<String>,
}

impl Typed {
    /// `None` for nothing, or for more than 200 characters. With an `@` in it, it is an address
    /// being typed and is not taken apart into words: `ada@` is not Ada Smith at another address.
    pub(crate) fn new(query: &str) -> Option<Typed> {
        let q = query.trim().to_lowercase();
        if q.is_empty() || q.chars().count() > 200 {
            return None;
        }
        let wanted = if q.contains('@') { Vec::new() } else { mailcraft_model::words::words(&q) };
        Some(Typed { wanted, q })
    }

    /// Whether it is the start of the address, of the name, or of words of the name one after
    /// another, compared as the search compares them, ignoring case and accents (`gvoz` is
    /// Gvožđar, #308).
    pub(crate) fn fits(&self, name: &str, email: &str) -> bool {
        email.to_lowercase().starts_with(&self.q)
            || name.to_lowercase().starts_with(&self.q)
            || (!self.wanted.is_empty() && mailcraft_model::words::starts_in(name, &self.wanted))
    }
}

/// Who `query` (the start of a name, of a word in it, or of an address) could be, matched as
/// [`Typed::fits`] says. Ranked by how often mail in Sent Items or the Outbox was addressed to
/// them, then by the latest of those, then favourites and other contacts before anyone only seen
/// in mail that arrived, then by the latest message, then by name. The owner's own addresses are
/// included, on that same footing ([`suggest_excluding_own`] leaves them out before the list is
/// cut). Junk E-mail and Drafts are not a source, a date after now counts as now, and an incoming
/// `From` is never counted as a send. One pass over the messages, and the send counts are kept per mailbox revision, so it can run on every key press.
pub fn suggest(s: &Session, query: &str, limit: usize) -> Vec<Suggestion> {
    rank_suggestions(s, query, limit, true)
}

/// [`suggest`], without the owner's own addresses (each account's address and the sender
/// addresses it sends from). They are dropped before the list is cut to `limit`, so they take
/// none of its places.
pub(crate) fn suggest_excluding_own(s: &Session, query: &str, limit: usize) -> Vec<Suggestion> {
    rank_suggestions(s, query, limit, false)
}

/// Addresses kept while suggesting. The candidate list and the send counts each stop here. A
/// mailbox file can name a fresh address on every message; past this, a new one is dropped and
/// one already kept is still updated.
pub(crate) const MAX_SUGGEST_TRACKED: usize = 32_768;

/// Where a candidate's display name came from. A higher one stands, when it is not empty.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum NameFrom {
    None,
    Mail,
    Account,
    Contact,
}

/// A contact's address, so a message can mark the same mailbox as a contact without fitting it again.
struct ContactFact {
    name: String,
    favorite: bool,
    /// [`Typed::fits`] on this name and address, worked out once while seeding.
    fits: bool,
}

/// One address that might be suggested, and how often mail went to it.
struct Candidate {
    name: String,
    email: String,
    name_from: NameFrom,
    /// The mail name kept was on a message in Sent Items or the Outbox, and when.
    mail_written: bool,
    mail_date: i64,
    contact: bool,
    favorite: bool,
    sends: u32,
    last_sent: Option<i64>,
    last_seen: Option<i64>,
}

impl Candidate {
    fn new(email: &str) -> Candidate {
        Candidate {
            name: String::new(),
            email: email.trim().to_string(),
            name_from: NameFrom::None,
            mail_written: false,
            mail_date: 0,
            contact: false,
            favorite: false,
            sends: 0,
            last_sent: None,
            last_seen: None,
        }
    }
}

fn own_keys(s: &Session) -> HashSet<String> {
    let mut own = HashSet::new();
    for account in &s.mailbox.accounts {
        let email = account.email.trim().to_lowercase();
        if !email.is_empty() {
            own.insert(email);
        }
        for sender in account.sender_addresses() {
            let email = sender.email.trim().to_lowercase();
            if !email.is_empty() {
                own.insert(email);
            }
        }
    }
    own
}

/// The address, when the map has room for a new one. One already there is always returned.
fn touch<'a>(people: &'a mut HashMap<String, Candidate>, key: &str, email: &str) -> Option<&'a mut Candidate> {
    if people.contains_key(key) {
        return people.get_mut(key);
    }
    if people.len() >= MAX_SUGGEST_TRACKED {
        return None;
    }
    people.insert(key.to_string(), Candidate::new(email));
    people.get_mut(key)
}

/// A non-empty name from a higher source wins. Among names taken from mail, a non-empty one wins,
/// and then the one from the latest message that was sent, as `(written, date)`.
fn offer_name(person: &mut Candidate, name: &str, from: NameFrom, written: bool, date: i64) {
    let name = name.trim();
    if from > person.name_from {
        if name.is_empty() {
            return;
        }
        person.name = name.to_string();
        person.name_from = from;
        person.mail_written = written;
        person.mail_date = date;
        return;
    }
    if from != person.name_from {
        return;
    }
    if from != NameFrom::Mail {
        if person.name.is_empty() && !name.is_empty() {
            person.name = name.to_string();
        }
        return;
    }
    let better = match (!name.is_empty(), !person.name.is_empty()) {
        (true, false) => true,
        (false, true) => false,
        _ => (written, date) >= (person.mail_written, person.mail_date),
    };
    if better {
        person.name = name.to_string();
        person.mail_written = written;
        person.mail_date = date;
    }
}

fn rank_suggestions(s: &Session, query: &str, limit: usize, include_own: bool) -> Vec<Suggestion> {
    let Some(typed) = Typed::new(query) else { return Vec::new() };
    let limit = limit.clamp(1, 20);
    let (facts, account_names, mut people) = seed_candidates(s, &typed);
    read_messages(s, &typed, &facts, &account_names, &mut people);
    let own = if include_own { HashSet::new() } else { own_keys(s) };
    let mut ranked: Vec<Ranked> = Vec::new();
    for (key, person) in people {
        if !include_own && own.contains(&key) {
            continue;
        }
        let tier = match (person.contact, person.favorite) {
            (true, true) => 2,
            (true, false) => 1,
            (false, _) => 0,
        };
        ranked.push(Ranked {
            suggestion: Suggestion { name: person.name.clone(), email: person.email.clone(), contact: person.contact },
            sends: person.sends,
            last_sent: if person.sends == 0 { None } else { person.last_sent },
            tier,
            last_seen: person.last_seen,
            name_key: person.name.to_lowercase(),
            email_key: person.email.to_lowercase(),
        });
    }
    ranked.sort_by(|a, b| {
        b.sends
            .cmp(&a.sends)
            .then(b.last_sent.cmp(&a.last_sent))
            .then(b.tier.cmp(&a.tier))
            .then(b.last_seen.cmp(&a.last_seen))
            .then_with(|| a.name_key.cmp(&b.name_key))
            .then_with(|| a.email_key.cmp(&b.email_key))
    });
    ranked.truncate(limit);
    ranked.into_iter().map(|r| r.suggestion).collect()
}

struct Ranked {
    suggestion: Suggestion,
    sends: u32,
    last_sent: Option<i64>,
    tier: u8,
    last_seen: Option<i64>,
    name_key: String,
    email_key: String,
}

fn seed_candidates(s: &Session, typed: &Typed) -> (HashMap<String, ContactFact>, HashMap<String, String>, HashMap<String, Candidate>) {
    let mut contacts: Vec<&mailcraft_model::Contact> = s.mailbox.contacts.values().map(std::sync::Arc::as_ref).collect();
    contacts.sort_by_cached_key(|c| (!c.favorite, c.name().to_lowercase()));
    let mut facts: HashMap<String, ContactFact> = HashMap::new();
    let mut account_names: HashMap<String, String> = HashMap::new();
    let mut people: HashMap<String, Candidate> = HashMap::new();
    for c in contacts {
        let name = c.name();
        for e in &c.emails {
            let email = e.value.trim();
            if !is_valid_email(email) {
                continue;
            }
            let fits = typed.fits(&name, email);
            let key = email.to_lowercase();
            if let Some(fact) = facts.get_mut(&key) {
                fact.favorite |= c.favorite;
                fact.fits |= fits;
                if fact.name.is_empty() && !name.is_empty() {
                    fact.name.clone_from(&name);
                }
            } else if facts.len() < MAX_SUGGEST_TRACKED {
                facts.insert(key.clone(), ContactFact { name: name.clone(), favorite: c.favorite, fits });
            }
            if !fits {
                continue;
            }
            let Some(person) = touch(&mut people, &key, email) else { continue };
            let (favorite, fact_name) = match facts.get(&key) {
                Some(fact) => (fact.favorite, fact.name.as_str()),
                None => (c.favorite, name.as_str()),
            };
            person.contact = true;
            person.favorite |= favorite;
            offer_name(person, fact_name, NameFrom::Contact, false, 0);
        }
    }
    for account in &s.mailbox.accounts {
        remember_account_name(&mut account_names, &account.email, &account.display_name);
        seed_account(&mut people, &facts, typed, &account.display_name, &account.email);
        for sender in account.sender_addresses() {
            remember_account_name(&mut account_names, &sender.email, &sender.display_name);
            seed_account(&mut people, &facts, typed, &sender.display_name, &sender.email);
        }
    }
    (facts, account_names, people)
}

/// A non-empty account or sender display name. Kept when the query does not fit it: a message may.
fn remember_account_name(names: &mut HashMap<String, String>, email: &str, name: &str) {
    let email = email.trim();
    let name = name.trim();
    if name.is_empty() || !is_valid_email(email) {
        return;
    }
    let key = email.to_lowercase();
    if names.contains_key(&key) || names.len() >= MAX_SUGGEST_TRACKED {
        return;
    }
    names.insert(key, name.to_string());
}

fn seed_account(people: &mut HashMap<String, Candidate>, facts: &HashMap<String, ContactFact>, typed: &Typed, name: &str, email: &str) {
    let email = email.trim();
    let name = name.trim();
    if !is_valid_email(email) || !typed.fits(name, email) {
        return;
    }
    let key = email.to_lowercase();
    let Some(person) = touch(people, &key, email) else { return };
    if let Some(fact) = facts.get(&key) {
        let favorite = fact.favorite;
        let fact_name = fact.name.as_str();
        person.contact = true;
        person.favorite |= favorite;
        if person.name_from < NameFrom::Contact {
            offer_name(person, fact_name, NameFrom::Contact, false, 0);
        }
    }
    offer_name(person, name, NameFrom::Account, false, 0);
}

fn read_messages(
    s: &Session,
    typed: &Typed,
    facts: &HashMap<String, ContactFact>,
    account_names: &HashMap<String, String>,
    people: &mut HashMap<String, Candidate>,
) {
    let (junk, drafts, outgoing) = folder_sets(s);
    let now = s.now();
    // How often the owner wrote to each address, and the one name each address is shown with,
    // do not depend on what is typed: counted once per mailbox change (#1803).
    let counts = send_counts(s, &junk, &drafts, &outgoing);
    for (key, seen) in &counts.seen {
        // A contact's or account's name stands over the one used most in mail.
        let shown = facts
            .get(key)
            .map(|f| f.name.as_str())
            .filter(|n| !n.is_empty())
            .or_else(|| account_names.get(key).map(String::as_str))
            .unwrap_or(&seen.name);
        if people.contains_key(key) || typed.fits(shown, &seen.email) {
            note_fit(people, facts, account_names, key, &seen.name, &seen.email, false, seen.last.min(now));
        }
    }
    // A name table that is full has left out addresses seen late: those are matched here, from
    // the messages, under whatever name each message gives.
    if counts.seen_full {
        for m in s.mailbox.messages.values() {
            if m.draft || junk.contains(&m.folder) || drafts.contains(&m.folder) {
                continue;
            }
            let date = m.date.min(now);
            let written = outgoing.contains(&m.folder);
            // `From` on Sent Items or the Outbox is not a send: incoming mail chooses it.
            let sources: Vec<&Address> =
                if written { m.to.iter().chain(&m.cc).chain(&m.bcc).collect() } else { std::iter::once(&m.from).chain(&m.to).chain(&m.cc).collect() };
            for a in sources {
                let (name, email) = (a.name.trim(), a.email.trim());
                if !is_valid_email(email) || !is_suggestable(email) || !typed.fits(name, email) {
                    continue;
                }
                with_lower(email, |key| {
                    if !counts.seen.contains_key(key) {
                        note_fit(people, facts, account_names, key, name, email, written, date);
                    }
                });
            }
        }
    }
    // A table that is full has left out addresses first sent to late: those that fit the query
    // are counted here, from the messages, so a cap on the table never costs a match its sends.
    let mut left_out: HashMap<String, (u32, i64)> = HashMap::new();
    if counts.by_address.len() >= MAX_SUGGEST_TRACKED {
        for m in s.mailbox.messages.values() {
            if m.draft || junk.contains(&m.folder) || drafts.contains(&m.folder) || !outgoing.contains(&m.folder) {
                continue;
            }
            for_each_sent_address(m, |lower| {
                if people.contains_key(lower) && !counts.by_address.contains_key(lower) {
                    let row = left_out.entry(lower.to_string()).or_insert((0, m.date));
                    row.0 = row.0.saturating_add(1);
                    row.1 = row.1.max(m.date);
                }
            });
        }
    }
    for (key, person) in people.iter_mut() {
        let Some(&(sends, last)) = counts.by_address.get(key).or_else(|| left_out.get(key)) else { continue };
        let last = last.min(now);
        person.sends = sends;
        person.last_sent = Some(last);
        person.last_seen = Some(person.last_seen.map_or(last, |was| was.max(last)));
    }
}

fn folder_sets(s: &Session) -> (HashSet<Id>, HashSet<Id>, HashSet<Id>) {
    let mut junk = HashSet::new();
    let mut drafts = HashSet::new();
    let mut outgoing = HashSet::new();
    for folder in &s.mailbox.folders {
        if s.mailbox.in_junk(folder.id) {
            junk.insert(folder.id);
        }
        match folder.kind {
            FolderKind::Drafts => {
                drafts.insert(folder.id);
            }
            FolderKind::Sent | FolderKind::Outbox => {
                outgoing.insert(folder.id);
            }
            _ => {}
        }
    }
    (junk, drafts, outgoing)
}

/// `email` in lower case, on the stack when it is ASCII and not over [`mailcraft_model::MAX_ADDRESS`].
fn with_lower(email: &str, mut f: impl FnMut(&str)) {
    if email.is_ascii() && email.len() <= mailcraft_model::MAX_ADDRESS {
        let mut buf = [0u8; mailcraft_model::MAX_ADDRESS];
        for (slot, b) in buf.iter_mut().zip(email.bytes()) {
            *slot = b.to_ascii_lowercase();
        }
        if let Some(key) = buf.get(..email.len()).and_then(|b| std::str::from_utf8(b).ok()) {
            f(key);
            return;
        }
    }
    let owned = email.to_lowercase();
    f(&owned);
}

/// How often the owner wrote to each address: sends and the latest send (as its date, before it
/// is held to now), by lower-cased address. Kept per mailbox revision ([`send_counts`]).
#[derive(Default)]
pub(crate) struct SendCounts {
    by_address: HashMap<String, (u32, i64)>,
    /// The one name each address that may be suggested is shown with, by lower-cased address.
    seen: HashMap<String, Seen>,
    /// `seen` stopped taking new addresses at [`MAX_SUGGEST_TRACKED`].
    seen_full: bool,
}

/// An address as mail names it: its first spelling, the name used with it most often (ties: the
/// latest use), and the latest message it is on.
struct Seen {
    email: String,
    name: String,
    last: i64,
}

/// Names tallied per address while counting. More than this many different names for one address
/// and a new one is not tallied (shortcut: a shared mailbox with more names than this, when one
/// of them is the common one, is still found by the others).
const MAX_NAMES_PER_ADDRESS: usize = 32;

/// The longest local part an address a person writes to has (RFC 5321).
const MAX_LOCAL_PART: usize = 64;

/// Whether an address is one a person writes to, so it may be suggested: not an Exchange legacy
/// address (`IMCEAEX-...`, one the server did not turn into SMTP) nor one with an absurd local part.
fn is_suggestable(email: &str) -> bool {
    let local = email.rsplit_once('@').map_or(email, |(local, _)| local);
    local.len() <= MAX_LOCAL_PART && !email.get(..8).is_some_and(|p| p.eq_ignore_ascii_case("imceaex-"))
}

struct Tally {
    email: String,
    names: Vec<(String, u32, i64)>,
    last: i64,
}

fn tally(rows: &mut HashMap<String, Tally>, full: &mut bool, a: &Address, date: i64) {
    let email = a.email.trim();
    if !is_valid_email(email) || !is_suggestable(email) {
        return;
    }
    let key = email.to_lowercase();
    if !rows.contains_key(&key) {
        if rows.len() >= MAX_SUGGEST_TRACKED {
            *full = true;
            return;
        }
        rows.insert(key.clone(), Tally { email: email.to_string(), names: Vec::new(), last: date });
    }
    let Some(row) = rows.get_mut(&key) else { return };
    row.last = row.last.max(date);
    let name = a.name.trim();
    if name.is_empty() {
        return;
    }
    // The spelling shown is the one a message with a name wrote.
    if row.names.is_empty() {
        row.email = email.to_string();
    }
    let lower = name.to_lowercase();
    if let Some(n) = row.names.iter_mut().find(|n| n.0.to_lowercase() == lower) {
        n.1 = n.1.saturating_add(1);
        n.2 = n.2.max(date);
    } else if row.names.len() < MAX_NAMES_PER_ADDRESS {
        row.names.push((name.to_string(), 1, date));
    }
}

impl SendCounts {
    /// How many addresses are counted.
    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.by_address.len()
    }
}

/// Each valid address a message was sent to, lower-cased, once however often it is named (To and
/// Cc, another spelling).
fn for_each_sent_address(m: &Message, mut f: impl FnMut(&str)) {
    let mut seen: HashSet<String> = HashSet::new();
    for a in m.to.iter().chain(&m.cc).chain(&m.bcc) {
        let email = a.email.trim();
        if !is_valid_email(email) {
            continue;
        }
        let lower = email.to_lowercase();
        if !seen.contains(&lower) {
            f(&lower);
            seen.insert(lower);
        }
    }
}

/// The send counts of the mailbox as it is: those kept for its revision, opening and message
/// count, or counted now and kept. Rules as [`suggest`] says: To, Cc and Bcc of a message in
/// Sent Items or the Outbox, once per message, not Junk or Drafts, an incoming `From` never.
fn send_counts(s: &Session, junk: &HashSet<Id>, drafts: &HashSet<Id>, outgoing: &HashSet<Id>) -> Arc<SendCounts> {
    let key = (s.rev(), s.openings(), s.mailbox.messages.len());
    let mut kept = s.send_counts.lock().ok();
    if let Some(guard) = &kept
        && let Some((at, counts)) = guard.as_ref()
        && *at == key
    {
        return counts.clone();
    }
    let mut counts = SendCounts::default();
    let mut tallies: HashMap<String, Tally> = HashMap::new();
    for m in s.mailbox.messages.values() {
        if m.draft || junk.contains(&m.folder) || drafts.contains(&m.folder) {
            continue;
        }
        if !outgoing.contains(&m.folder) {
            for a in std::iter::once(&m.from).chain(&m.to).chain(&m.cc) {
                tally(&mut tallies, &mut counts.seen_full, a, m.date);
            }
            continue;
        }
        for a in m.to.iter().chain(&m.cc).chain(&m.bcc) {
            tally(&mut tallies, &mut counts.seen_full, a, m.date);
        }
        for_each_sent_address(m, |lower| {
            if let Some(row) = counts.by_address.get_mut(lower) {
                row.0 = row.0.saturating_add(1);
                row.1 = row.1.max(m.date);
            } else if counts.by_address.len() < MAX_SUGGEST_TRACKED {
                counts.by_address.insert(lower.to_string(), (1, m.date));
            }
        });
    }
    for (key, row) in tallies {
        let name = row.names.into_iter().max_by_key(|n| (n.1, n.2)).map(|n| n.0).unwrap_or_default();
        counts.seen.insert(key, Seen { email: row.email, name, last: row.last });
    }
    let counts = Arc::new(counts);
    if let Some(guard) = kept.as_mut() {
        **guard = Some((key, counts.clone()));
    }
    counts
}

fn see_last(person: &mut Candidate, date: i64) {
    person.last_seen = Some(person.last_seen.map_or(date, |was| was.max(date)));
}

fn note_fit(
    people: &mut HashMap<String, Candidate>,
    facts: &HashMap<String, ContactFact>,
    account_names: &HashMap<String, String>,
    key: &str,
    name: &str,
    email: &str,
    written: bool,
    date: i64,
) {
    let Some(person) = touch(people, key, email) else { return };
    if person.name_from < NameFrom::Contact {
        if let Some(fact) = facts.get(key) {
            person.contact = true;
            person.favorite |= fact.favorite;
            if !fact.name.is_empty() {
                offer_name(person, &fact.name, NameFrom::Contact, false, 0);
            }
        }
    } else if !person.contact
        && let Some(fact) = facts.get(key)
    {
        person.contact = true;
        person.favorite |= fact.favorite;
    }
    if person.name_from < NameFrom::Account
        && let Some(account_name) = account_names.get(key)
    {
        offer_name(person, account_name, NameFrom::Account, false, 0);
    }
    offer_name(person, name, NameFrom::Mail, written, date);
    see_last(person, date);
}

fn suggest_command(s: &mut Session, v: &Value) -> CmdResult {
    let query = p::req_str(v, "query")?;
    let limit = p::u64(v, "limit").unwrap_or(6).clamp(1, 20) as usize;
    let found: Vec<Value> = suggest(s, query, limit).into_iter().map(|x| json!({"name": x.name, "email": x.email, "contact": x.contact})).collect();
    Ok(json!({"suggestions": found}))
}
