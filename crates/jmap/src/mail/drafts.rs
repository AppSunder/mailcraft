// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Drafts saved on a server that stores every message encrypted (#1523): each is encrypted to the owner's own
//! key ([`super::sealed`]), uploaded, and imported into Drafts (`Email/import` with `$seen` and `$draft`, and the
//! `header` the server lists). The message itself never goes up, and nothing is deleted here: the engine asks
//! for that once it knows the new one is stored.
//!
//! (`onSuccessDestroyEmail`, RFC 8621 §7.5, can't take the draft away when the message is sent: it destroys the
//! email that was submitted, which is the copy in Sent. The engine asks for the draft to be destroyed.)
//!
//! Where the host can't encrypt, or the server doesn't say it takes a `header`, drafts stay on this computer and
//! nothing is asked or said.

use mailcraft_model::sync::{JmapDraftDone, JmapDraftUp, JmapMailResult, MAX_JMAP_DRAFTS, SendOutcome};
use serde_json::Value;

use super::sealed::{Sealed, sealed};
use super::send::{TOO_LARGE, UPLOAD_LOST, import_arguments, made_of, plain_refusal, written_as};
use super::{Run, Stop, arguments, mail_request, said};
use crate::{CAPABILITY_ENCRYPTED_BODIES, CallFailure, Error, Failure, HttpExchange};

/// The most an answer to an import may be, in bytes.
const IMPORT_BYTES: usize = 1 << 20;
/// Why a draft whose import was asked for and never answered is not asked for again by itself.
pub(super) const DRAFT_LOST: &str = "the connection was lost while it was being saved, so the server may have it or not";

/// Why a draft wasn't saved, and whether that is for want of encrypting it (nothing of it went up then), or
/// because the server failed at it.
struct NotSaved {
    why: String,
    unsealed: bool,
    again: bool,
}

impl From<String> for NotSaved {
    fn from(why: String) -> NotSaved {
        NotSaved { why, unsealed: false, again: false }
    }
}

impl<H: HttpExchange> Run<'_, H> {
    /// Save the drafts the request brings, a piece for each as soon as it is known what became of it. An error
    /// is what ends the run; any other trouble leaves the rest for the next one.
    pub(super) async fn drafts(&self, emit: &mut dyn FnMut(JmapMailResult)) -> Result<(), Stop> {
        let takes = self.encrypted.is_some_and(|server| server.import_takes_header() && server.submission_takes_plaintext());
        if !takes || self.seal.is_none() {
            return Ok(());
        }
        for draft in self.request.drafts.iter().take(MAX_JMAP_DRAFTS) {
            self.check()?;
            let (outcome, stop) = self.draft(draft).await;
            if let Some(outcome) = outcome {
                let mut done = JmapDraftDone { message: draft.message, saves: draft.saves, mailbox: draft.mailbox.clone(), ..Default::default() };
                match outcome {
                    Ok(id) => done.id = id,
                    Err(NotSaved { why, unsealed, again }) => (done.why, done.unsealed, done.again) = (why, unsealed, again),
                }
                emit(self.piece(JmapMailResult { drafts: vec![done], partial: true, ..Default::default() }));
            }
            match stop {
                None => {}
                // (The reading after this says what is wrong with the server, if it still is.)
                Some(Stop::Down(_) | Stop::Failed(_)) => {
                    log::info!("jmap mail: drafts could not be saved on the server now; they wait for the next run");
                    return Ok(());
                }
                Some(stop) => return Err(stop),
            }
        }
        Ok(())
    }

    /// One draft: the id of the email made of it, or why there is none; nothing when it waits for the next run.
    async fn draft(&self, draft: &JmapDraftUp) -> (Option<Result<String, NotSaved>>, Option<Stop>) {
        let Some(server) = self.encrypted else { return (None, None) };
        // (Who is in Bcc is kept in it: it is the owner's alone to read, and `header` doesn't name them.)
        let Sealed { octets, header } = match sealed(server, self.seal, &self.request.email, &written_as(&draft.mime, true)) {
            Ok(sealed) => sealed,
            Err(why) => return (Some(Err(NotSaved { why: self.said(&why), unsealed: true, again: false })), None),
        };
        if u64::try_from(octets.len()).unwrap_or(u64::MAX) > self.connection.client().limits().max_size_upload() {
            return (Some(Err(TOO_LARGE.to_string().into())), None);
        }
        // An upload the server lost before its use is made once more, as for a message sent.
        let fate = self.import(draft, octets.clone(), &header).await;
        match fate {
            (Some(Err(NotSaved { ref why, .. })), None) if why == UPLOAD_LOST => self.import(draft, octets, &header).await,
            fate => fate,
        }
    }

    /// Upload the encrypted draft `octets` and import it.
    async fn import(&self, draft: &JmapDraftUp, octets: Vec<u8>, header: &Value) -> (Option<Result<String, NotSaved>>, Option<Stop>) {
        let blob = match self.upload(octets).await {
            Ok(blob) => blob,
            Err(fate) => return self.not_saved(*fate),
        };
        let built = mail_request(IMPORT_BYTES).and_then(|mut request| {
            request.using(CAPABILITY_ENCRYPTED_BODIES)?;
            let import = import_arguments(self.account(), blob.as_str(), &draft.mailbox, Some(header));
            let call = request.add_call("Email/import", arguments(&import)?)?;
            Ok((request, call))
        });
        let (request, call) = match built {
            Ok(built) => built,
            Err(error) => return (None, Some(Stop::from(error))),
        };
        let imported = match self.connection.call(&request, &self.secrets).await {
            Ok(mut answers) => answers.take_named(&call, "Email/import"),
            Err(error) => return self.not_saved(self.after_asking(error)),
        };
        if let Some(id) = made_of(&imported) {
            return (Some(Ok(id)), None);
        }
        let why = match imported {
            Ok(answer) => match answer.get("notCreated").and_then(|all| all.get(super::send::EMAIL)) {
                Some(error) => plain_refusal(&self.secrets, error),
                None => DRAFT_LOST.to_string(),
            },
            // (Waiting, and no reason to keep the drafts after it from going.)
            Err(CallFailure::Method(error)) if error.kind().may_succeed_later() => return (None, None),
            Err(CallFailure::Method(error)) if !super::send::partial(&error) => said(&self.secrets, &error),
            Err(_) => DRAFT_LOST.to_string(),
        };
        (Some(Err(why.into())), None)
    }

    /// What a request for a draft that failed as a whole means, read as it is for a message being sent. One the
    /// server failed at (an HTTP status of 500 and up that isn't a busy server's) is this draft's trouble: it is
    /// said, the drafts after it go up, and it is worth another try later.
    fn not_saved(&self, (outcome, stop): super::send::Fate) -> (Option<Result<String, NotSaved>>, Option<Stop>) {
        let why = outcome.map(|outcome| match outcome {
            SendOutcome::Held { lost: false, why } => why,
            _ => DRAFT_LOST.to_string(),
        });
        match stop {
            Some(Stop::Down(Failure::Request(error @ Error::Http { status: 500..=599, .. }))) => {
                (Some(Err(NotSaved { why: why.unwrap_or_else(|| self.said(&error)), unsealed: false, again: true })), None)
            }
            stop => (why.map(|why| Err(why.into())), stop),
        }
    }
}
