// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Sending through Microsoft Graph (R3.4.2; R3 spec S27, S28).
//!
//! What waits in a Microsoft account's Outbox goes with its run: a message saved as a draft is
//! sent as that draft (brought up to date first), one never saved with `sendMail`. A message that
//! went leaves the Outbox; the server's copy in Sent Items comes down by delta, and nothing is
//! uploaded here. A **held** message ([`Message::held`]) is one whose answer was lost (it may have
//! gone) or that the server refused: it stays in the Outbox, says what happened and what to check,
//! and isn't sent again until the owner says so (Send Again).
//!
//! A shared mailbox's Outbox (#70) goes the same way, through its own address: the message is
//! from it, and the copy is in its Sent Items. When Exchange won't let the owner send as it nor
//! on its behalf, or the owner doesn't allow sending from shared mailboxes (`Mail.Send.Shared`,
//! asked for at the first send: `sync.holdSends`), what waits is held with that reason. It is
//! never sent from the owner's own address instead.
//!
//! A personal Microsoft account's Outbox goes over SMTP (#2603: Microsoft takes what such an
//! account submits through Graph and then bounces it): the run is told so
//! ([`GraphMailRequest::send_by_smtp`](mailcraft_model::sync::GraphMailRequest::send_by_smtp)), and
//! each message goes as its own MIME, the draft the server has of it taken away once it has gone.

use mailcraft_model::sync::{MAX_SENDS, SEND_AS_DENIED, SMTP_SENDING_OFF, SendDone, SendOutcome, SendUp};
use mailcraft_model::{FolderKind, Id, Mailbox, Queued};
use serde_json::{Value, json};

use super::{bad, fail};
use crate::{CmdResult, CommandSpec, Session, p};

pub fn specs() -> Vec<CommandSpec> {
    vec![
        CommandSpec::new("mail.sendAgain", "Send Again", "Mail", send_again)
            .params(r#"{"id"?: number} (default: the selected message; an `id` that is null or isn't an id is refused) — a held message in the Outbox goes with the next Send/Receive"#)
            .selection(super::needs_message),
        CommandSpec::new("sync.holdSends", "Hold Unsent Mail", "Send / Receive", hold_sends)
            .params(r#"{"account": number (a shared mailbox), "why": "declined"|"approval"|"organisation"} — what waits in a shared mailbox's Outbox is held, with that reason: sending from shared mailboxes was not allowed on Microsoft's page ("declined"), waits on an administrator's approval ("approval"), or the organisation doesn't allow it ("organisation"). Nothing is sent from another address. Send Again puts a held message back. Answers {"held": [ids]}"#),
    ]
}

/// Whether `m` was delivered by the server (into a folder 0.8.0 and before followed as the
/// Outbox) rather than queued here: it has a server copy and is not a draft saved or sent from
/// here (those carry MailCraft's marker, or a change of the owner's waiting to go up, which only
/// the owner's own saves and sends make: a draft begun elsewhere and sent here before it had a
/// marker of its own). Only what the owner queued here is ever sent (AU2-V2).
pub fn from_server(m: &mailcraft_model::Message) -> bool {
    m.server.is_some() && m.server_draft.as_ref().is_none_or(|sd| sd.marker.is_empty() && !sd.pending)
}

/// What `account` has waiting to be sent: every message of its Outbox that isn't held, whole.
/// What a message keeps on disk is read for it (R6.1); one whose content can't be read waits in
/// the Outbox for the next run, with a line in the log, rather than going without its files.
pub fn sends(s: &Session, account: Id) -> Vec<SendUp> {
    let mb = &s.mailbox;
    let Some(outbox) = mb.folder_of_kind(account, FolderKind::Outbox) else { return Vec::new() };
    // (What is due is held at the run's start, `hold_until_agreed`: nothing goes past it.)
    if unagreed(mb, account) {
        return Vec::new();
    }
    let kind = mb.account(account).map(|a| a.kind);
    let exchange = kind == Some(mailcraft_model::AccountKind::Exchange);
    // A JMAP account's message always goes whole: its server keeps no draft of this program's.
    let jmap = kind == Some(mailcraft_model::AccountKind::Jmap);
    // A personal Microsoft account's goes over SMTP (#2603): always as its own MIME.
    let by_smtp = mb.account(account).is_some_and(sends_by_smtp);
    // (Not what waits for its Send time: due is judged here, at each run, #950.)
    let now = s.now();
    let mut waiting: Vec<_> = mb.messages_in(outbox).filter(|m| m.held.is_empty() && !m.waits_until(now) && !from_server(m)).map(|m| m.id).collect();
    waiting.sort_unstable();
    waiting
        .into_iter()
        .filter_map(|id| match s.loaded_message(id) {
            Ok(m) => Some(m),
            Err(e) => {
                log::warn!("message {id} stays in the Outbox this time: {e}");
                None
            }
        })
        // One kept as Encrypted bytes (a draft kept Encrypted, or a message sent Encrypted, moved
        // into the Outbox) holds a note where its text was: never sent, as what it says can't be
        // read here until decrypting is built (#30 part 7, review of #1116). Send Again refuses it.
        // (Left out before the limit, so that such messages never keep the rest from going. The
        // chain is lazy: what is read from the store stops once the limit is reached.)
        .filter(|m| !super::encrypting::kept_encrypted(m))
        .take(MAX_SENDS)
        .filter_map(|m| {
            let decided = super::signing::decided(mb, m.as_ref().clone(), now);
            // One its account's setting Encrypts that wasn't recorded as to be Encrypted (it fell
            // due after the run's start, `hold_kept_encrypted`) waits for the next run, which
            // records it first: Sent Items never keeps it in the clear (#2425).
            if m.encrypt.is_none() && decided.encrypt_with.is_some() {
                log::info!("message {} goes with the next run, once it is recorded as to be Encrypted", m.id);
                return None;
            }
            Some(decided)
        })
        .map(|m| match m.server_draft.as_ref().and(super::graph_drafts::draft_up_whole(&m)) {
            // Sent over SMTP as its own bytes (#2603): the draft it was saved as (a reply or a
            // forward made on the server) is taken away once the message has gone, as a signed
            // one's is. Nothing of the draft goes to Graph to be sent.
            // (One whose id never came back from the server is found there by its marker.)
            Some(draft) if by_smtp => {
                let discard_marker = if draft.id.is_empty() { draft.marker } else { String::new() };
                SendUp { message: m.id, draft: None, mime: Some(Box::new(m.clone())), discard: draft.id, discard_marker }
            }
            _ if by_smtp => SendUp { message: m.id, draft: None, mime: Some(Box::new(m.clone())), discard: String::new(), ..Default::default() },
            // A Digitally signed message goes as its own bytes (#30 R19): sending the draft the
            // server has would have Microsoft build the message again, and the signature break.
            // The draft it was saved as is taken away once it has gone.
            Some(draft) if (m.sign_with.is_some() || m.encrypt_with.is_some() || m.encrypt == Some(true)) && !exchange && !jmap => {
                SendUp { message: m.id, draft: None, mime: Some(Box::new(m.clone())), discard: draft.id, ..Default::default() }
            }
            // An Exchange server account's message always goes as its MIME, with the server filing
            // the copy in Sent Items (not every server files one when a saved draft is sent); the
            // draft it was saved as is named so that the run takes it away once the send is clear
            // (E8).
            Some(draft) if exchange => {
                SendUp { message: m.id, draft: Some(draft), mime: Some(Box::new(m.clone())), discard: String::new(), ..Default::default() }
            }
            // Sent as it is here, every field and attachment written over what the server has:
            // whatever was changed on the server meanwhile is the owner's to lose (AU2-14).
            Some(draft) if !jmap => SendUp {
                message: m.id,
                draft: Some(mailcraft_model::sync::DraftUp { change_key: String::new(), ..draft }),
                mime: None,
                discard: String::new(),
                discard_marker: String::new(),
            },
            // No draft on the server. A delivery receipt is not a header: the network side makes
            // this MIME into a draft, sets the flag, and sends that, instead of `sendMail`.
            _ => SendUp { message: m.id, draft: None, mime: Some(Box::new(m.clone())), discard: String::new(), ..Default::default() },
        })
        .collect()
}

/// Whether `account`'s Outbox goes over SMTP rather than through Graph (#2603): a personal
/// Microsoft account kept in step through Graph (Microsoft bounces what such an account submits
/// through Graph). Never a shared mailbox (a personal account has none), nor any other kind.
pub fn sends_by_smtp(account: &mailcraft_model::Account) -> bool {
    account.kind == mailcraft_model::AccountKind::Microsoft
        && !account.is_shared()
        && account.oauth.as_ref().is_some_and(|o| o.provider == mailcraft_model::OAuthProvider::Microsoft && o.is_personal(&account.email))
}

/// Date every message of `account` that waits in its Outbox and was never dated (`date` 0), with
/// `now`, before it is offered to a run: what is uploaded for a message is then the same octets at
/// every run, and a server that already has a copy from a run that ended early knows it for the
/// same (a JMAP server that keeps no two emails alike, RFC 8621 §4.8). Whether anything changed.
pub fn date_undated(mb: &mut Mailbox, account: Id, now: i64) -> bool {
    let Some(outbox) = mb.folder_of_kind(account, FolderKind::Outbox) else { return false };
    let undated: Vec<Id> = mb.messages_in(outbox).filter(|m| m.date == 0 && m.held.is_empty() && !from_server(m)).map(|m| m.id).collect();
    for id in &undated {
        if let Ok(m) = mb.message_mut(*id) {
            m.date = now;
        }
    }
    !undated.is_empty()
}

/// What a message is held with whose JMAP server stored every message encrypted and no longer says
/// so (#1523). Send Again is the owner's yes, for the account.
pub const READABLE_COPY_HELD: &str = "Not sent: the server of this account no longer says that it keeps only encrypted mail, and would keep a copy of this message that it can read. With Send Again you agree to that for this account from now on, and the message is sent";

/// Whether the owner is still to agree that the server of `account` keeps what is sent readable.
fn unagreed(mb: &Mailbox, account: Id) -> bool {
    mb.account(account).is_some_and(|a| a.kind == mailcraft_model::AccountKind::Jmap && a.encrypted_ended)
}

/// Hold what is due in `account`'s Outbox until the owner agrees that its server keeps a readable
/// copy ([`READABLE_COPY_HELD`]): whether one was held. Should the server say again that it stores
/// everything encrypted, what was held so waits to go again.
pub fn hold_until_agreed(s: &mut Session, account: Id) -> bool {
    let (hold, now) = (unagreed(&s.mailbox, account), s.now());
    let release = !hold && s.mailbox.account(account).is_some_and(|a| a.encrypted_bodies);
    let Some(outbox) = s.mailbox.folder_of_kind(account, FolderKind::Outbox).filter(|_| hold || release) else { return false };
    let due = |m: &mailcraft_model::Message| m.held.is_empty() && !m.sending && !m.waits_until(now) && !from_server(m);
    let those: Vec<Id> = s.mailbox.messages_in(outbox).filter(|m| if hold { due(m) } else { m.held == READABLE_COPY_HELD }).map(|m| m.id).collect();
    for id in &those {
        if let Ok(m) = s.mailbox.message_mut(*id) {
            m.held = if hold { READABLE_COPY_HELD.to_string() } else { String::new() };
            s.dirty = true;
        }
    }
    hold && !those.is_empty()
}

/// What a message kept as Encrypted bytes that was put in an Outbox is held with (#30 part 7).
pub const KEPT_ENCRYPTED_HELD: &str = "Kept Encrypted, so it isn't sent: it can't be sent from here until MailCraft can decrypt";

/// Hold every message of `account`'s Outbox that is kept as Encrypted bytes (a draft kept
/// Encrypted, or a message sent Encrypted, moved in): it is never sent ([`sends`] and the IMAP
/// request leave it out), and the owner is told why rather than left to wait (review of #1116).
/// Whether one was held.
pub fn hold_kept_encrypted(s: &mut Session, account: Id) -> bool {
    let Some(outbox) = s.mailbox.folder_of_kind(account, FolderKind::Outbox) else { return false };
    let open: Vec<Id> = s
        .mailbox
        .messages_in(outbox)
        .filter(|m| m.held.is_empty() || m.held == mailcraft_model::MOVED_INTO_OUTBOX || m.held == mailcraft_model::DRAFT_MOVED_INTO_OUTBOX)
        .map(|m| m.id)
        .collect();
    let mut changed = false;
    let now = s.now();
    for id in open {
        // (Only one with bytes of its own, or kept so, can be kept Encrypted: no other is read
        // from the store, #2425.)
        let may_be_kept = s.mailbox.message(id).is_some_and(|m| m.sealed_draft || m.original.is_some());
        if may_be_kept
            && s.loaded_message(id).is_ok_and(|m| super::encrypting::kept_encrypted(&m))
            && let Ok(m) = s.mailbox.message_mut(id)
        {
            m.held = KEPT_ENCRYPTED_HELD.to_string();
            changed = true;
            continue;
        }
        // One this run Encrypts under its account's setting is recorded as to be Encrypted now:
        // Sent Items keeps it as it went whatever the setting is when it is filed, and a later try
        // that can't encrypt it holds it (CodeRabbit on #1116).
        let by_account = s.mailbox.message(id).filter(|m| m.encrypt.is_none() && m.held.is_empty() && !m.waits_until(now) && !from_server(m));
        // (Planned as the run plans it, signing first: the form it is signed in is the form it is
        // Encrypted in, #2222.)
        if by_account.cloned().is_some_and(|m| super::signing::decided(&s.mailbox, m, now).encrypt_with.is_some())
            && let Ok(m) = s.mailbox.message_mut(id)
        {
            m.encrypt = Some(true);
            s.dirty = true;
        }
    }
    if changed {
        s.dirty = true;
    }
    changed
}

/// Record on each message of `sends` whether the run goes with it neither Signed nor Encrypted
/// ([`mailcraft_model::Message::sent_clear`]), as [`sends`] decided it: its answer is taken in by
/// that, not by the account's settings as they are by then (#2211).
pub fn note_sends(s: &mut Session, sends: &[SendUp]) {
    for send in sends {
        let clear = send.mime.as_ref().is_some_and(|m| m.sign_with.is_none() && m.encrypt_with.is_none() && m.encrypt != Some(true));
        // (Not one a run already carries: its answer is taken in by what that run was sent with,
        // whatever a later request, which the window may yet drop, would decide.)
        if s.mailbox.message(send.message).is_some_and(|m| !m.sending && m.sent_clear != clear)
            && let Ok(m) = s.mailbox.message_mut(send.message)
        {
            m.sent_clear = clear;
            s.dirty = true;
        }
    }
}

/// How many messages of `account` wait in its Outbox to be sent (held ones aren't).
pub fn waiting(s: &Session, account: Id) -> usize {
    waiting_at(&s.mailbox, s.now(), account)
}

/// [`waiting`] against a mailbox and a clock: a message with a Send time ahead of `now` doesn't wait to go.
pub fn waiting_at(mb: &Mailbox, now: i64, account: Id) -> usize {
    mb.folder_of_kind(account, FolderKind::Outbox)
        .map_or(0, |outbox| mb.messages_in(outbox).filter(|m| m.held.is_empty() && !m.waits_until(now) && !from_server(m)).count())
}

/// Take in what became of one message sent. Whether anything changed; a line for the owner when
/// it is held.
pub fn send_done(mb: &mut Mailbox, account: Id, done: &SendDone, lang: mailcraft_i18n::Lang, said: &mut Vec<String>) -> bool {
    let mut notices = Vec::new();
    let changed = send_done_at(mb, account, done, lang, said, &mut notices, None);
    said.extend(notices);
    changed
}

/// [`send_done`] at `now`: a message's follow-up reminder set as "after so many days" counts them
/// from the moment it went (#948), and one whose copy the server files in Sent Items waits for it.
pub fn send_done_at(
    mb: &mut Mailbox,
    account: Id,
    done: &SendDone,
    lang: mailcraft_i18n::Lang,
    said: &mut Vec<String>,
    notices: &mut Vec<String>,
    now: Option<i64>,
) -> bool {
    let mut changed = false;
    // Whether the owner queued it here, as it stood before the answer: `draft_done` may take away
    // the pending change that alone says so of a draft begun elsewhere without a marker (#738).
    // Not every answer is for a message the owner queued (`sync.holdSends` holds what waits in a
    // shared mailbox's Outbox, the server's own mail too).
    let queued_here = mb.message(done.message).is_some_and(|m| m.account == account && !from_server(m));
    if let Some(draft) = &done.draft {
        changed |= super::graph_drafts::draft_done(mb, account, draft, lang, said);
    }
    // The answer accounts for it (AU3-26): whatever became of it, it is no longer in doubt.
    if mb.message(done.message).is_some_and(|m| m.account == account && m.sending)
        && let Ok(m) = mb.message_mut(done.message)
    {
        m.sending = false;
        changed = true;
    }
    // Queued here by the owner: one without MailCraft's marker (a draft begun elsewhere that an
    // earlier version queued) gets it now (#738), as `compose.send` gives it. Its change may have
    // just gone up, and without the marker it would then be taken for mail the server put in the
    // Outbox: never sent again, even after Send Again. After `draft_done`, which matches the
    // answer by the marker the draft went up with.
    let tag = mb.draft_tag();
    if queued_here
        && let Ok(m) = mb.message_mut(done.message)
        && let Some(sd) = m.server_draft.as_mut().filter(|sd| sd.marker.is_empty())
    {
        sd.marker = super::graph_drafts::marker(&tag, done.message, u64::from(sd.saves));
        changed = true;
    }
    // The Bcc recipients whose message went, told before anything is made of the outcome: a message
    // that wasn't sent for all of them is retried for the rest alone (N1, N4).
    if !done.blind_sent.is_empty() {
        changed |= note_blind_sent(mb, account, done.message, &done.blind_sent);
    }
    let Some(m) = mb.message(done.message).filter(|m| m.account == account) else { return changed };
    let kind = mb.account(account).map(|a| a.kind);
    let server = if kind == Some(mailcraft_model::AccountKind::Microsoft) { "Microsoft" } else { "the server" };
    // A JMAP account's copy is filed in Sent (in Drafts where there is none) marked as a draft
    // before it is submitted, and the submission takes the mark off (RFC 8621 §7.5): a copy is
    // there whether or not it went, and one still marked may have gone too (the server may send it
    // and fail to change the copy), so the mark never says that it did not go.
    let jmap = kind == Some(mailcraft_model::AccountKind::Jmap);
    // A delivery receipt is not asked on this path. Said when the message goes, as an IMAP account
    // is told when its server offers no delivery status notifications. A notice, not a refusal:
    // the send went, and what is still queued goes with the next run.
    let asked_delivery = jmap && m.delivery_receipt;
    let subject: String = m.subject.chars().filter(|c| !c.is_control()).take(60).collect();
    let subject = if subject.trim().is_empty() { lang.t("(no subject)").to_string() } else { subject };
    let couldnt = |why: &str| {
        mailcraft_i18n::fmt(lang.t("Couldn't send '{subject}': {why}. It is held in the Outbox."), &[("subject", &subject), ("why", why)])
    };
    match &done.outcome {
        SendOutcome::Waits => changed,
        // Gone: the server files it in Sent Items, and that copy comes down. What it answers or
        // forwards is marked so now (#154).
        SendOutcome::Sent => {
            if asked_delivery {
                notices.push(mailcraft_i18n::fmt(
                    lang.t("Sent '{subject}' without a delivery receipt: a JMAP account does not ask yet"),
                    &[("subject", &subject)],
                ));
            }
            // A clear copy a lost save may have left of a message that went Encrypted is still
            // looked for after the message is gone from here (CodeRabbit on #1116).
            changed |= super::graph_drafts::keep_marker(mb, account, done.message, now.unwrap_or_default());
            // An Exchange server account's draft the run could not take away after the send: the
            // takeaway goes up with the next run as any other delete, and the send is never made
            // again (E8).
            if !done.draft_left.is_empty() {
                let queued = Queued::DeleteMessage { account, id: done.draft_left.clone(), kept: None, draft: None };
                if !mb.queued.contains(&queued) {
                    mb.queued.push(queued);
                }
                changed = true;
            }
            // An Exchange server account's copy of a refused send that a listing of Drafts took for
            // this message, possibly while the send was under way (then the send did not name it,
            // it was not known when the send was made up): taken away here as well, or it would
            // stay in Drafts and come down as a draft of its own once the message is gone. (An
            // Exchange run says nothing of the draft it named, `done.draft` is empty, so one it
            // did take away is asked for again: the server answers "not found", which is as good.)
            if kind == Some(mailcraft_model::AccountKind::Exchange)
                && let Some(copy) =
                    mb.message(done.message).and_then(|m| m.server.as_ref()).filter(|s| !s.gone && !s.id.is_empty()).map(|s| s.id.clone())
                && done.draft_left != copy
            {
                let queued = Queued::DeleteMessage { account, id: copy, kept: None, draft: None };
                if !mb.queued.contains(&queued) {
                    mb.queued.push(queued);
                }
                changed = true;
            }
            mb.mark_answered(done.message);
            if let Some(now) = now {
                mb.follow_up_sent(done.message, now);
            }
            // Sent as the draft its server has (`…/messages/{id}/send`): Exchange files it in
            // Sent Items under the same id, but the delta may list it in Drafts, a draft, a while
            // longer. Kept here as the message sent, in Sent Items, under that id, it is that
            // message when it is listed: never a new [Draft] that looks unsent (#1160). Moved here,
            // it doesn't follow the server into Drafts, and follows it nowhere else; marked so, no
            // move into Sent Items goes up for it while the server still has it in Drafts.
            if let Some(sent_items) = sent_as_draft(mb, account, done)
                && let Ok(m) = mb.message_mut(done.message)
            {
                (m.folder, m.draft, m.server_draft, m.held, m.sending) = (sent_items, false, None, String::new(), false);
                m.sent_here = true;
                return true;
            }
            // An Exchange server account's message went as its MIME and the server files a copy in
            // Sent Items under an id of its own, which only comes down with a later run (or two: its
            // conversation is asked after that). Until then the message must not be nowhere: it is
            // kept here, in Sent Items, as what was sent (read, no draft, waiting for no server), and
            // the server's copy, when it is listed, is taken for it by its Message-ID instead of
            // being a second one (`graph_down::take_page`). Should the server file no copy at all,
            // the owner still has what was sent.
            // (Only one the run was handed to send neither Encrypted nor Signed, as decided when it
            // was asked for (`sent_clear`, `note_sends`), whatever the account's settings are now:
            // what is kept here is its clear text, and the server's copy that is matched to it
            // would be the protected one. Any other, or one not known, is forgotten, as it was
            // before, and the server's copy comes down as the message sent.)
            if kind == Some(mailcraft_model::AccountKind::Exchange)
                && mb.message(done.message).is_some_and(|m| m.sent_clear)
                && let Some(sent_items) = mb.folder_of_kind(account, FolderKind::Sent)
                && let Ok(m) = mb.message_mut(done.message)
            {
                m.lies_in(sent_items, account, 0, None);
                (m.draft, m.server_draft, m.server, m.held, m.sending, m.read) = (false, None, None, String::new(), false, true);
                m.sent_here = true;
                return true;
            }
            // The server's copy comes down as a message of its own: it takes the reminder.
            mb.keep_follow_up_for_copy(done.message, now.unwrap_or_default());
            mb.forget_message(done.message).is_ok() || changed
        }
        // Exchange won't let the owner send as the shared mailbox nor on its behalf (#70): said
        // with its address where the message is read, and never sent from another.
        SendOutcome::Held { lost: false, why } if why == SEND_AS_DENIED => {
            let address = mb.account(account).map(|a| a.email.trim().to_string()).unwrap_or_default();
            said.push(couldnt(why));
            if let Ok(m) = mb.message_mut(done.message) {
                m.held = format!(
                    "It wasn't sent: you don't have permission to send as {address}. Nothing was sent from another address. Your organisation's administrator gives Send As or Send on Behalf permission; then send it again."
                );
            }
            true
        }
        SendOutcome::Held { lost, why } => {
            // (An Encrypted message to Bcc recipients: a copy made for one of them is never filed in
            // Sent Items, as `hold_lost` says, CodeRabbit on #1116.)
            let blind = mb.message(done.message).is_some_and(|m| blind_copies_may_go(mb, m)) || !done.blind_sent.is_empty();
            let held = if *lost && jmap {
                "It may have been sent: the answer from the server was lost. Its copy is in Sent, or in Drafts where the account has no Sent folder: if the copy is no longer marked as a draft, it went; if it still is, it may have gone too. Ask a recipient before you send it again.".to_string()
            } else if *lost && blind {
                format!(
                    "It may have been sent: the answer from {server} was lost. Copies for Bcc recipients aren't kept in Sent Items; check with them before you send it again."
                )
            } else if *lost {
                format!("It may have been sent: the answer from {server} was lost. Look in Sent Items before you send it again.")
            } else {
                let had = mb.message(done.message).is_some_and(|m| !m.blind_sent.is_empty()) || !done.blind_sent.is_empty();
                refused_held(why, had)
            };
            said.push(if *lost && jmap {
                mailcraft_i18n::fmt(
                    lang.t(
                        "'{subject}' may have been sent, even if its copy in Sent (or Drafts) is still marked as a draft. It is held in the Outbox.",
                    ),
                    &[("subject", &subject)],
                )
            } else if *lost && blind {
                mailcraft_i18n::fmt(
                    lang.t("'{subject}' may have been sent, a copy for a Bcc recipient perhaps not. It is held in the Outbox."),
                    &[("subject", &subject)],
                )
            } else if *lost {
                mailcraft_i18n::fmt(lang.t("'{subject}' may have been sent: look in Sent Items. It is held in the Outbox."), &[("subject", &subject)])
            } else {
                couldnt(why)
            });
            if let Ok(m) = mb.message_mut(done.message) {
                m.held = held;
            }
            true
        }
    }
}

/// The Sent Items of a Microsoft account's message `id` that was just sent as the draft its server
/// has (it carries the draft's server id). `None` for one sent as MIME (the server files a copy
/// under an id of its own, which comes down), and for an Exchange server account's (sent as MIME,
/// the draft taken away).
///
/// Only when the run says it was sent as that draft (`done.draft`, the draft's server id): that is
/// what was sent, and it went clear, as Microsoft builds it from the draft. A message to be signed
/// or Encrypted never goes that way ([`sends`] sends it as its own bytes with no draft, and net
/// refuses to send the server's draft of a message that carries either), so the clear copy kept
/// here is never one of a message that went Encrypted. The account's settings are not asked (#2425): they say what a
/// message may become, not what was sent, and one that went clear under "Encrypt when every
/// recipient has a key" (a recipient had none) let go of here comes back from the delta as a
/// [Draft] that looks unsent (#1160).
///
/// Nor, in doubt, for one whose own choices send it as its own bytes (Sign or Encrypt on, or a
/// key to sign or encrypt with, as a run that encrypted it under its account's setting records,
/// [`hold_kept_encrypted`]): a run can't have sent it as the draft, and the server's copy is the
/// one kept.
fn sent_as_draft(mb: &Mailbox, account: Id, done: &SendDone) -> Option<Id> {
    if !done.draft.as_ref().is_some_and(|d| !d.id.is_empty()) {
        return None;
    }
    let m = mb.message(done.message).filter(|m| m.account == account)?;
    let a = mb.account(account)?;
    if m.sign_with.is_some() || m.encrypt_with.is_some() || m.encrypt == Some(true) || m.sign == Some(true) {
        return None;
    }
    let microsoft = a.kind == mailcraft_model::AccountKind::Microsoft;
    let server_draft = m.server_draft.is_some() && m.server.as_ref().is_some_and(|s| !s.gone && !s.id.is_empty());
    (microsoft && server_draft).then(|| mb.folder_of_kind(account, FolderKind::Sent)).flatten()
}

/// Whether message `m`, sent, may have gone as messages of their own to its Bcc recipients (#30
/// part 7): Encrypted, by its own choice or its account's setting (asked fail-closed), with a Bcc
/// line, or some of them had theirs already. A copy made for one of them is never filed in Sent
/// Items, so what the owner is told to look at says so.
fn blind_copies_may_go(mb: &Mailbox, m: &mailcraft_model::Message) -> bool {
    let encrypted = m.encrypt == Some(true)
        || m.encrypt_with.is_some()
        || (m.encrypt.is_none() && mb.account(m.account).is_some_and(|a| a.encryption.when_possible));
    (encrypted && !m.bcc.is_empty()) || !m.blind_sent.is_empty()
}

/// [`MAY_HAVE_GONE`] for a message whose Bcc recipients may have had messages of their own.
pub const MAY_HAVE_GONE_BLIND: &str = "It may have been sent: it was handed to the server, and the answer never came back (another mailbox was opened, or MailCraft stopped). Copies for Bcc recipients aren't kept in Sent Items; check with them before you send it again.";

/// What a message held for having been handed to a server without an answer coming back says.
pub const MAY_HAVE_GONE: &str = "It may have been sent: it was handed to the server, and the answer never came back (another mailbox was opened, or MailCraft stopped). Look in Sent Items before you send it again.";

/// The Bcc recipients of an Encrypted message of `account` whose message of their own went (#30
/// part 7), whatever became of the rest: a send again gives them nothing more, and the message
/// everybody else gets leaves them out. Wherever the message is now: one moved out of the Outbox
/// while it was being sent, and back later, still gives them nothing more (CodeRabbit on #1116).
/// Whether anything changed.
pub fn note_blind_sent(mb: &mut Mailbox, account: Id, id: Id, addresses: &[String]) -> bool {
    let Ok(m) = mb.message_mut(id) else { return false };
    if m.account != account {
        return false;
    }
    let mut changed = false;
    for address in addresses {
        let address = address.trim().to_lowercase();
        if !address.is_empty()
            && address.len() <= mailcraft_model::MAX_ADDRESS
            && !m.blind_sent.contains(&address)
            && m.blind_sent.len() < mailcraft_model::encrypting::MAX_BLIND
        {
            m.blind_sent.push(address);
            changed = true;
        }
    }
    changed
}
/// The same for a JMAP account, whose copy is in Sent (or Drafts) marked as a draft whether or not
/// it went (RFC 8621 §7.5: the submission takes the mark off, and may go without the mark coming
/// off).
pub const MAY_HAVE_GONE_JMAP: &str = "It may have been sent: it was handed to the server, and the answer never came back (another mailbox was opened, or MailCraft stopped). Its copy is in Sent, or in Drafts where the account has no Sent folder: if the copy is no longer marked as a draft, it went; if it still is, it may have gone too. Ask a recipient before you send it again.";

/// Mark the messages `ids` of `account`'s Outbox as being sent (AU3-26), before the run that
/// sends them is handed to the host. Whether any mark is new (the mailbox is to be saved before
/// the send leaves).
pub fn mark_sending(mb: &mut Mailbox, account: Id, ids: &[Id]) -> bool {
    let Some(outbox) = mb.folder_of_kind(account, FolderKind::Outbox) else { return false };
    let mut changed = false;
    for id in ids {
        let marks = mb.message(*id).is_some_and(|m| m.account == account && m.folder == outbox && m.held.is_empty() && !m.sending);
        if marks && let Ok(m) = mb.message_mut(*id) {
            m.sending = true;
            changed = true;
        }
    }
    changed
}

/// The answer of a run of `account` was taken in: what it sent is gone, and what it didn't send
/// is known not to have gone, so no mark is left on its messages. Whether anything changed.
pub fn sending_answered(mb: &mut Mailbox, account: Id) -> bool {
    let marked: Vec<Id> = mb.messages.values().filter(|m| m.account == account && m.sending).map(|m| m.id).collect();
    for id in &marked {
        if let Ok(m) = mb.message_mut(*id) {
            m.sending = false;
        }
    }
    !marked.is_empty()
}

/// A run of `account` begins: a message still marked as being sent was handed to a server by a
/// run whose answer never came back, so it may have gone. It is held (the owner decides with Send
/// Again), never sent again by itself. A line for the owner for each one; whether anything changed.
/// Only what is still in the Outbox is held: a mark anywhere else (filed in Sent Items, moved
/// away) is a stray, and is only taken off.
pub fn hold_unanswered(mb: &mut Mailbox, account: Id, lang: mailcraft_i18n::Lang, said: &mut Vec<String>) -> bool {
    let outbox = mb.folder_of_kind(account, FolderKind::Outbox);
    let jmap = mb.account(account).is_some_and(|a| a.kind == mailcraft_model::AccountKind::Jmap);
    let mut marked: Vec<Id> = mb.messages.values().filter(|m| m.account == account && m.sending).map(|m| m.id).collect();
    marked.sort_unstable();
    for id in &marked {
        // (Its Bcc recipients' own messages may have gone before it stopped: CodeRabbit on #1116.)
        let blind = !jmap && mb.message(*id).is_some_and(|m| blind_copies_may_go(mb, m));
        let Ok(m) = mb.message_mut(*id) else { continue };
        m.sending = false;
        if !m.held.is_empty() || Some(m.folder) != outbox {
            continue;
        }
        m.held = if jmap {
            MAY_HAVE_GONE_JMAP
        } else if blind {
            MAY_HAVE_GONE_BLIND
        } else {
            MAY_HAVE_GONE
        }
        .to_string();
        let subject: String = m.subject.chars().filter(|c| !c.is_control()).take(60).collect();
        let subject = if subject.trim().is_empty() { lang.t("(no subject)").to_string() } else { subject };
        let line = if jmap {
            lang.t("'{subject}' may have been sent, even if its copy in Sent (or Drafts) is still marked as a draft. It is held in the Outbox.")
        } else if blind {
            lang.t("'{subject}' may have been sent, a copy for a Bcc recipient perhaps not. It is held in the Outbox.")
        } else {
            lang.t("'{subject}' may have been sent: look in Sent Items. It is held in the Outbox.")
        };
        said.push(mailcraft_i18n::fmt(line, &[("subject", &subject)]));
    }
    !marked.is_empty()
}

/// Messages `ids` of `account` that were handed to `server` (in the owner's words: "Microsoft",
/// "the server") whose answer was lost (a timeout, a connection that broke, an answer that doesn't
/// say): they may have gone, so each still in the Outbox is held for the owner, never sent again
/// by itself (AU3-26). A line for the owner for each; whether anything changed.
pub fn hold_lost(mb: &mut Mailbox, account: Id, ids: &[Id], server: &str, lang: mailcraft_i18n::Lang, said: &mut Vec<String>) -> bool {
    let outbox = mb.folder_of_kind(account, FolderKind::Outbox);
    let mut changed = false;
    for id in ids {
        // (An Encrypted message to Bcc recipients: a copy made for one of them is never filed in Sent Items.)
        let blind = mb.message(*id).is_some_and(|m| blind_copies_may_go(mb, m));
        let Ok(m) = mb.message_mut(*id) else { continue };
        if m.account != account || Some(m.folder) != outbox {
            continue;
        }
        m.sending = false;
        changed = true;
        if !m.held.is_empty() {
            continue;
        }
        m.held = if blind {
            format!(
                "It may have been sent: the answer from {server} was lost. Copies for Bcc recipients aren't kept in Sent Items; check with them before you send it again."
            )
        } else {
            format!("It may have been sent: the answer from {server} was lost. Look in Sent Items before you send it again.")
        };
        let subject: String = m.subject.chars().filter(|c| !c.is_control()).take(60).collect();
        let subject = if subject.trim().is_empty() { lang.t("(no subject)").to_string() } else { subject };
        let line = if blind {
            lang.t("'{subject}' may have been sent, a copy for a Bcc recipient perhaps not. It is held in the Outbox.")
        } else {
            lang.t("'{subject}' may have been sent: look in Sent Items. It is held in the Outbox.")
        };
        said.push(mailcraft_i18n::fmt(line, &[("subject", &subject)]));
    }
    changed
}

/// Hold each of `refused`, a message of `account`'s Outbox its outgoing server refused for good
/// and why (#2347): as one a Microsoft account's server refused is, it stays in the Outbox and
/// isn't sent again until the owner says so (Send Again), so that the refusal is said once. The
/// run told the owner already. Whether anything changed.
pub fn hold_refused(mb: &mut Mailbox, account: Id, refused: &[(Id, String)]) -> bool {
    let outbox = mb.folder_of_kind(account, FolderKind::Outbox);
    let mut changed = false;
    for (id, why) in refused {
        let Ok(m) = mb.message_mut(*id) else { continue };
        if m.account != account || Some(m.folder) != outbox {
            continue;
        }
        m.sending = false;
        changed = true;
        if m.held.is_empty() {
            let why: String = why.chars().filter(|c| !c.is_control()).take(300).collect();
            m.held = refused_held(&why, !m.blind_sent.is_empty());
        }
    }
    changed
}

/// What a message refused for `why` is held with; `had`: some of its Bcc recipients had a message
/// of their own before it was refused (#30 part 7), which "it wasn't sent" alone would deny (#2425).
fn refused_held(why: &str, had: bool) -> String {
    // Changing the message wouldn't help, and neither would sending it again as things are (#2603).
    if why == SMTP_SENDING_OFF {
        let copies = if had { " Some of its Bcc recipients had their own copy already." } else { "" };
        return format!(
            "It wasn't sent: {why}, which it does to many newer Outlook.com accounts. MailCraft can't change that.{copies} Send it from Outlook.com in a web browser instead; Send Again here works only if Microsoft turns sending back on."
        );
    }
    if had {
        format!(
            "It wasn't sent: {why}. Some of its Bcc recipients had their own copy already, and aren't sent it again. Change it, or send it again."
        )
    } else {
        format!("It wasn't sent: {why}. Change it, or send it again.")
    }
}

/// Why a shared mailbox's mail wasn't let go at the first send (#70), in plain words.
fn hold_reason(code: &str) -> Option<&'static str> {
    match code {
        "declined" => Some("sending from shared mailboxes wasn't allowed on Microsoft's page"),
        "approval" => Some("your organisation's administrator has to approve MailCraft sending from shared mailboxes first"),
        "organisation" => Some("your organisation doesn't let MailCraft send from shared mailboxes"),
        _ => None,
    }
}

fn hold_sends(s: &mut Session, v: &Value) -> CmdResult {
    let account = p::id(v, "account").ok_or_else(|| bad("`account` is required"))?;
    let a = s.mailbox.account(account).ok_or_else(|| failed!("no account with id {id}", id = account))?;
    if !a.is_shared() {
        return Err(failed!("{name} isn't a shared mailbox", name = a.name));
    }
    let why = p::str(v, "why").and_then(hold_reason).ok_or_else(|| bad("`why` is declined, approval or organisation"))?;
    let Some(outbox) = s.mailbox.folder_of_kind(account, FolderKind::Outbox) else { return Ok(json!({"held": []})) };
    let now = s.now();
    // (A delayed message that isn't due isn't waiting to go, so there is nothing to hold.)
    let waiting: Vec<Id> = s.mailbox.messages_in(outbox).filter(|m| m.held.is_empty() && !m.waits_until(now)).map(|m| m.id).take(MAX_SENDS).collect();
    let mut said = Vec::new();
    for id in &waiting {
        let done = SendDone {
            message: *id,
            outcome: SendOutcome::Held { lost: false, why: why.to_string() },
            draft: None,
            draft_left: String::new(),
            blind_sent: Vec::new(),
        };
        send_done(&mut s.mailbox, account, &done, s.interface_language, &mut said);
    }
    if let Some(first) = said.first() {
        s.sync_status = first.clone();
        s.mailbox_changed();
    }
    Ok(json!({"held": waiting}))
}

fn send_again(s: &mut Session, v: &Value) -> CmdResult {
    let id = p::message_strict(v)?.or(s.reading()).ok_or_else(|| bad("select a message first"))?;
    let m = s.mailbox.message(id).ok_or_else(|| failed!("no message with id {id}", id))?;
    if m.held.is_empty() {
        return Err(fail("that message isn't held"));
    }
    // A draft goes with Send, which asks what it asks of the recipients first (#509); Send Again
    // would let it go unasked (#1747).
    if m.draft {
        return Err(fail("that message is a draft: open it and send it"));
    }
    // Sent as it is here: a preview of an IMAP account's mail would go out as the message (#653).
    if m.only_a_part_here() {
        return Err(failed!("“{subject}” isn't downloaded yet: open it, then send it again", subject = super::compose::subject_of(m)));
    }
    // Kept as Encrypted bytes, it holds a note where its text was (#30 part 7): judged from its
    // bytes read back when the store keeps them apart (CodeRabbit on #1116).
    let loaded = s.loaded_message(id)?;
    if super::encrypting::kept_encrypted(m) || super::encrypting::kept_encrypted(&loaded) {
        return Err(fail("this message was Encrypted when it was sent, and can't be sent again from here until MailCraft can decrypt"));
    }
    // (Bytes that can't be read back are no answer: they may be Encrypted ones, and it stays held,
    // CodeRabbit on #2236.)
    if m.original.is_some() && loaded.original.is_none() {
        return Err(fail("the message as it was kept can't be read just now, so it stays held"));
    }
    // To be Digitally signed still (#30), with the key its account signs with now: one the owner
    // chose since it was held, when the one it was to go with couldn't sign.
    let key = m.sign_with.is_some().then(|| {
        s.mailbox
            .account(m.account)
            .and_then(|a| a.signing.key.as_ref())
            .and_then(mailcraft_model::signing::SigningKey::checked)
            .unwrap_or_else(super::signing::no_usable_key)
    });
    let m = s.mailbox.message_mut(id)?;
    // (Held for the owner's yes to a copy its server can read: this is that yes, #1523.)
    let agreed = (m.held == READABLE_COPY_HELD).then_some(m.account);
    m.held.clear();
    m.sending = false;
    if key.is_some() {
        m.sign_with = key;
    }
    if let Some(a) = agreed.and_then(|account| s.mailbox.account_mut(account).ok()) {
        a.encrypted_ended = false;
    }
    s.mailbox_changed();
    Ok(json!({"id": id, "held": false}))
}

#[cfg(test)]
#[path = "graph_send_tests.rs"]
mod tests;
