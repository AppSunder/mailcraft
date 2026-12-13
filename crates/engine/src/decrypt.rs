// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Encrypted messages opened where they are read (#30 part 6, R8, R15, R22, R23).
//!
//! **What an Encrypted message opens to exists in memory only.** The mailbox keeps the message
//! as it came (its bytes, [`mailcraft_model::Message::original`], and the parts read from them:
//! an Encrypted message's own parts are the encrypted file); the text and files it opens to are
//! held here, for the session, in [`Decryptions`]: never in the mailbox, never saved, never in
//! the undo history, never in a search, a rule, a list's preview or a notification, and never
//! given to an agent. The one exception (#1520): mail of an account whose server stores every message
//! encrypted and so says nothing of its text or files has its line and its paperclip in the window's
//! list from what it opened to, while it is open ([`Session::row_view`]); memory still, and still
//! never an agent's. Only [`Session::decrypted_message`], which the window draws and no
//! command reads, hands them out. A few messages are kept at once, within a byte budget, and the
//! oldest is let go of first; the plaintext's own buffer is overwritten when it is dropped (the
//! text of the message read from it, which is made of ordinary strings, is not).
//!
//! **The engine does no I/O and holds no keys.** [`Session::begin_decrypt`] says what is to be
//! opened ([`DecryptJob`]: the bytes and their format), the host does it on a thread of its own
//! with the keys it can reach (the system's certificate store, a smartcard, gpg-agent) and gives
//! back [`Plain`] or a [`Failure`], which [`Session::finish_decrypt`] takes in. Anything that is
//! signed inside the encryption is checked against the same keys and trust as any other Digital
//! signature ([`Session::digital_signature`] then gives that result).
//!
//! What comes back is as hostile as the message: it is read with the caps every message is read
//! with, and an Encrypted message inside the encryption isn't opened again (nothing says its
//! key is the owner's): only a Digital signature inside it is read, once.

use std::collections::hash_map::RandomState;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::BuildHasher;
use std::sync::{Arc, Mutex};

use mailcraft_model::digital_signature::{DigitalSignature, SignatureFormat};
use mailcraft_model::{Address, Id, Message};
use zeroize::Zeroizing;

use crate::cmd::compose;
use crate::{Part, Session};

/// How many opened messages are kept at once.
pub const MAX_KEPT: usize = 16;
/// How many bytes of plaintext are kept in all (a message larger than this is not opened).
pub const MAX_KEPT_BYTES: usize = 256 << 20;
/// The most messages whose kind is remembered.
pub(crate) const MAX_KINDS: usize = 8_192;

/// Why an Encrypted message wasn't opened. Texts for the owner are the window's; none of these
/// says anything about what was wrong with the message beyond what is the same for every one
/// (a sender can't tell a bad padding from a wrong key from a changed byte).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// None of the message's recipients is one of the owner's keys.
    NoKey,
    /// The message is encrypted in a way MailCraft doesn't read (a password, key agreement on an
    /// S/MIME certificate, an algorithm it doesn't know).
    Unsupported,
    /// The place the owner's keys are (GnuPG, the system's certificate store, a smartcard)
    /// can't be reached, or has none to ask: what the host can say of that.
    Unavailable,
    /// A smartcard needs its PIN (its name): the window asks, and the message is then tried again.
    PinNeeded(String),
    /// The owner closed the prompt for a PIN or a passphrase.
    Cancelled,
    /// A wrong passphrase or PIN was typed for the key: the owner's to fix, nothing wrong with
    /// the message.
    WrongPassphrase,
    /// What it opens to is more than a message is kept at (it is not opened).
    TooLarge,
    /// It opened, but what is inside is compressed with bzip2, which MailCraft doesn't read.
    Bzip2,
    /// Anything else, all alike: a key that doesn't open it, a message changed or damaged.
    Failed,
}

/// What the host gives back for an Encrypted message it opened. Overwritten when dropped.
pub struct Plain {
    /// What the message holds: a MIME entity (S/MIME and PGP/MIME), or the text of an inline
    /// OpenPGP message ([`Plain::inline`]).
    pub data: Zeroizing<Vec<u8>>,
    /// An OpenPGP message in the text of the mail, whose plaintext is text, not MIME.
    pub inline: bool,
    /// OpenPGP Digital signature packets that were inside the encryption, over [`Plain::data`].
    pub signatures: Vec<u8>,
    /// Whether the encryption detects changes (AES-GCM, OpenPGP's integrity-protected data). One
    /// that doesn't (AES-CBC, 3DES) can be changed by someone who knows part of the text, so what
    /// it opens to is never allowed to fetch anything ([`Session::decrypted_authenticated`]).
    pub authenticated: bool,
}

impl std::fmt::Debug for Plain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Plain(<{} bytes>)", self.data.len())
    }
}

/// An Encrypted message the host is to open: its bytes as they came, and their format.
#[derive(Clone)]
pub struct DecryptJob {
    pub id: Id,
    pub format: SignatureFormat,
    pub original: Arc<Vec<u8>>,
    /// Which asking this is: its result is taken only for it ([`Session::finish_decrypt`]), never
    /// for a later job for the same message.
    pub token: u64,
}

impl std::fmt::Debug for DecryptJob {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "DecryptJob(message {}, {:?}, {} bytes)", self.id, self.format, self.original.len())
    }
}

/// How far an Encrypted message has got, for the bar over it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decryption {
    /// Not an Encrypted message (or one this program doesn't read).
    NotEncrypted,
    /// An Encrypted message read before the bytes it came as were kept: Check Again downloads them.
    NoOriginal,
    /// The host is opening it.
    Opening(SignatureFormat),
    /// It was opened; what it holds is [`Session::decrypted_message`].
    Opened(SignatureFormat),
    /// It wasn't, and why.
    Failed(SignatureFormat, Failure),
    /// It hasn't been asked for yet (the host begins it with [`Session::begin_decrypt`]).
    Waiting(SignatureFormat),
}

/// What an Encrypted message had besides what was encrypted: text or files in the clear, not
/// shown with it (nothing says who wrote them, nor that they belong to what was encrypted).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Outside {
    /// There was text around the encrypted block (inline OpenPGP), or beside it.
    pub text: bool,
    /// How many files were beside it, unencrypted.
    pub files: usize,
}

impl Outside {
    /// Whether there was anything.
    pub fn any(self) -> bool {
        self.text || self.files > 0
    }
}

/// An Encrypted message opened: what it holds. The message to read is made from the stored one
/// each time ([`Session::decrypted_message`]), so its flag, categories and the rest stay as the
/// mailbox's are.
pub struct Decrypted {
    /// The message it is.
    id: Id,
    body: mailcraft_model::Body,
    attachments: Vec<mailcraft_model::Attachment>,
    hidden_text: String,
    /// The people named inside the encryption alone, for a message whose server lists no Cc.
    cc: Vec<mailcraft_model::Address>,
    bcc: Vec<mailcraft_model::Address>,
    reply_to: Vec<mailcraft_model::Address>,
    /// The Digital signature that was inside it, checked.
    pub signature: Option<Arc<DigitalSignature>>,
    /// What that check rested on (the keys, what GnuPG trusts, the day, and the authorities): when
    /// any of it changes, what was opened is let go of and opened again, so that a verdict is never
    /// kept past what it rested on.
    signed_on: Option<(crate::digital_signature::Basis, Arc<mailcraft_smime::Anchors>)>,
    pub format: SignatureFormat,
    /// See [`Plain::authenticated`].
    pub authenticated: bool,
    /// What was beside it, not shown as text.
    pub outside: Outside,
    /// The files that were beside it, unencrypted: listed first among the files, and told apart
    /// by [`Outside::files`] (the window marks them as not encrypted).
    outside_files: Vec<mailcraft_model::Attachment>,
    /// The bytes it was opened from: what it rests on.
    basis: Basis,
    bytes: usize,
    /// The view last made: the stored message it was made from (only to tell it is still the
    /// same one: never kept alive by this), and it.
    view: Mutex<Option<(std::sync::Weak<Message>, Arc<Message>)>>,
}

/// What an opened message rests on: the bytes it came as (their size and SHA-256).
pub type Basis = (u64, Option<[u8; 32]>);

enum Entry {
    /// Asked of the host, for the bytes with this basis, by the job with this token.
    Pending(SignatureFormat, Basis, u64),
    /// It wasn't opened, for the bytes with this basis.
    Failed(SignatureFormat, Failure, Basis),
    Opened(Arc<Decrypted>),
}

/// What the session knows of Encrypted messages. Never saved.
#[derive(Default)]
pub(crate) struct Decryptions {
    entries: HashMap<Id, Entry>,
    /// The opened ones, oldest first.
    order: VecDeque<Id>,
    /// The bytes of plaintext the opened ones hold.
    pub(crate) bytes: usize,
    /// What each message looked at is, with the basis it was told from.
    kinds: HashMap<Id, (Basis, Option<SignatureFormat>)>,
    /// How many opened messages were let go of: the window drops what it kept of them when it changes.
    gone: u64,
    /// The messages whose opened view was let go of and whose layout the window may still hold
    /// (until it says it has dropped it, [`Session::layouts_dropped`]).
    released: HashSet<Id>,
    /// The hash of the bytes a message holds in memory, as they were when last asked: the same
    /// allocation is hashed once (the `Weak` tells it is still the one). Not in the browser.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    hashes: Mutex<HashMap<Id, (std::sync::Weak<Vec<u8>>, [u8; 32])>>,
    /// For each reply being written ([`crate::Compose::id`]), the people its message names only inside its
    /// encryption and the reply is to go to: hashes of their addresses, made with a key of this session's
    /// own (`names`). So the window can tell when they were all added though the message was let go of,
    /// and no address of it outlives it (#1520).
    named_inside: HashMap<u64, HashSet<u64>>,
    names: RandomState,
    /// The last job's token.
    tokens: u64,
}

impl Decryptions {
    /// What the bytes message `m` came as are: their size and their SHA-256, from the start (in
    /// memory or written out to the content folder alike), so that other bytes of the same size
    /// are never taken for them.
    fn basis_of(&self, m: &Message) -> Basis {
        let Some(o) = m.original.as_ref().filter(|o| o.is_there()) else { return (0, None) };
        // (As `Session::content` reads them: the bytes in memory when there are any.)
        if let Some(k) = o.kept.filter(|_| o.data.is_empty()) {
            return (o.size(), Some(k.sha256));
        }
        // (The browser has no SHA-256 here, and no host that opens anything: nothing is opened there.)
        #[cfg(target_arch = "wasm32")]
        return (o.size(), None);
        #[cfg(not(target_arch = "wasm32"))]
        self.hashed(m.id, o)
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn hashed(&self, id: Id, o: &mailcraft_model::Original) -> Basis {
        let mut cache = self.hashes.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((from, hash)) = cache.get(&id)
            && from.upgrade().is_some_and(|a| Arc::ptr_eq(&a, &o.data))
        {
            return (o.size(), Some(*hash));
        }
        let hash = crate::words::sha256(&o.data);
        if cache.len() >= MAX_KINDS {
            cache.clear();
        }
        cache.insert(id, (Arc::downgrade(&o.data), hash));
        (o.size(), Some(hash))
    }

    pub(crate) fn forget_messages(&mut self) {
        self.gone = self.gone.wrapping_add(1);
        let opened: Vec<Id> = self.entries.iter().filter(|(_, e)| matches!(e, Entry::Opened(_))).map(|(id, _)| *id).collect();
        self.release(opened);
        self.entries.clear();
        self.order.clear();
        self.bytes = 0;
        self.kinds.clear();
        self.named_inside.clear();
    }

    /// `a` in [`Decryptions::named_inside`]: alike for the same mailbox ([`Address::same_mailbox`]).
    fn name(&self, a: &Address) -> u64 {
        self.names.hash_one(a.email.to_ascii_lowercase())
    }

    /// Note that these messages' views are let go of (bounded: past the bound, all are dropped).
    fn release(&mut self, ids: impl IntoIterator<Item = Id>) {
        for id in ids {
            if self.released.len() >= MAX_KINDS {
                self.released.clear();
            }
            self.released.insert(id);
        }
    }

    /// Note how far message `id` got, short of opened (asked of the host, or failed): bounded as
    /// `kinds` is (past the bound, what waits or failed is forgotten, and asked again when looked at).
    fn note(&mut self, id: Id, entry: Entry) {
        // (Replacing what waited or failed for `id` adds nothing, and keeps the other jobs waiting.)
        let replaces = self.entries.get(&id).is_some_and(|e| !matches!(e, Entry::Opened(_)));
        if !replaces && self.entries.len().saturating_sub(self.order.len()) >= MAX_KINDS {
            self.entries.retain(|_, e| matches!(e, Entry::Opened(_)));
        }
        self.entries.insert(id, entry);
    }

    fn drop_entry(&mut self, id: Id) {
        if let Some(Entry::Opened(d)) = self.entries.remove(&id) {
            self.bytes = self.bytes.saturating_sub(d.bytes);
            self.gone = self.gone.wrapping_add(1);
            self.release([id]);
        }
        self.order.retain(|o| *o != id);
    }

    fn keep(&mut self, id: Id, decrypted: Decrypted) {
        self.drop_entry(id);
        while self.order.len() >= MAX_KEPT || self.bytes.saturating_add(decrypted.bytes) > MAX_KEPT_BYTES {
            let Some(oldest) = self.order.pop_front() else { break };
            if let Some(Entry::Opened(d)) = self.entries.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(d.bytes);
                self.gone = self.gone.wrapping_add(1);
                self.release([oldest]);
            }
        }
        self.bytes = self.bytes.saturating_add(decrypted.bytes);
        self.order.push_back(id);
        self.entries.insert(id, Entry::Opened(Arc::new(decrypted)));
    }
}

/// The format of the Encrypted message `bytes`, when it is one.
pub(crate) fn kind_of(bytes: &[u8]) -> Option<SignatureFormat> {
    use mailcraft_mime::Protection;
    match mailcraft_mime::protection(bytes)? {
        Protection::Encrypted => Some(SignatureFormat::OpenPgp),
        Protection::InlinePgp => mailcraft_openpgp::encrypted_message(bytes).map(|_| SignatureFormat::OpenPgp),
        Protection::Pkcs7 => {
            let parts = mailcraft_mime::signed_parts(bytes)?;
            (parts.kind == mailcraft_mime::SignedKind::SmimeOpaque && mailcraft_smime::is_enveloped(&parts.signature))
                .then_some(SignatureFormat::Smime)
        }
        Protection::Signed => None,
    }
}

/// Whether what is here of `m` (its parts, without the bytes it came as) looks like an Encrypted
/// message: S/MIME's file with no text, or PGP/MIME's encrypted file.
fn looks_encrypted(m: &Message) -> bool {
    let pgp = m.attachments.iter().any(|a| a.mime.to_ascii_lowercase().contains("pgp-encrypted") || a.name.eq_ignore_ascii_case("encrypted.asc"));
    let smime = m.body.text.trim().is_empty()
        && m.body.html.is_none()
        && m.attachments.iter().any(|a| a.mime.to_ascii_lowercase().contains("pkcs7-mime") && !a.mime.to_ascii_lowercase().contains("signed"));
    pgp || smime
}

impl Session {
    /// What kind of Encrypted message message `id` is, if it is one: found from the bytes it came
    /// as the first time it is asked, then remembered while they stay the same. `None` for any
    /// other message, a draft, and one that has no bytes here.
    pub fn encryption_of(&mut self, id: Id) -> Option<SignatureFormat> {
        let m = self.mailbox.messages.get(&id)?;
        if m.draft || !m.has_original() {
            return None;
        }
        self.classify(id).ok().flatten()
    }

    /// Whether `m` is an Encrypted message as it is stored, without remembering anything: by the
    /// bytes it came as, else (they can't be read, or there are none) by its parts. A draft never.
    pub fn stored_encrypted(&self, m: &Message) -> bool {
        if m.draft {
            return false;
        }
        if !m.has_original() {
            return looks_encrypted(m);
        }
        let basis = self.decryptions.basis_of(m);
        if basis.1.is_some()
            && let Some((kept, kind)) = self.decryptions.kinds.get(&m.id)
            && *kept == basis
        {
            return kind.is_some();
        }
        self.content(m.id, Part::Original).map_or_else(|_| looks_encrypted(m), |bytes| kind_of(&bytes).is_some())
    }

    /// [`Session::encryption_of`], and `Err` when the bytes it came as couldn't be read (asked
    /// for again, and nothing remembered: a later read may find them).
    fn classify(&mut self, id: Id) -> Result<Option<SignatureFormat>, ()> {
        let Some(m) = self.mailbox.messages.get(&id) else { return Ok(None) };
        if m.draft || !m.has_original() {
            return Ok(None);
        }
        let basis = self.decryptions.basis_of(m);
        // (Without a hash, the size alone doesn't tell other bytes apart: not remembered.)
        let remembered = basis.1.is_some();
        if remembered
            && let Some((kept, kind)) = self.decryptions.kinds.get(&id)
            && *kept == basis
        {
            return Ok(*kind);
        }
        let Ok(bytes) = self.content(id, Part::Original) else {
            self.want_original(id);
            return Err(());
        };
        let kind = kind_of(&bytes);
        if remembered {
            if self.decryptions.kinds.len() >= MAX_KINDS {
                self.decryptions.kinds.clear();
            }
            self.decryptions.kinds.insert(id, (basis, kind));
        }
        Ok(kind)
    }

    /// How far message `id`, an Encrypted message, has got ([`Decryption`]).
    pub fn decryption(&mut self, id: Id) -> Decryption {
        // What was opened from other bytes than these (or a message that is gone, a draft, one
        // without them) is let go of at once, whatever it is now: its plaintext, its layout.
        let basis = self.mailbox.messages.get(&id).filter(|m| !m.draft && m.has_original()).map(|m| self.decryptions.basis_of(m));
        if matches!(self.decryptions.entries.get(&id), Some(Entry::Opened(d)) if Some(d.basis) != basis) {
            self.decryptions.drop_entry(id);
        }
        self.drop_if_signed_on_changed(id);
        let Some(m) = self.mailbox.messages.get(&id) else { return Decryption::NotEncrypted };
        if m.draft {
            return Decryption::NotEncrypted;
        }
        if !m.has_original() {
            return if looks_encrypted(m) { Decryption::NoOriginal } else { Decryption::NotEncrypted };
        }
        let Some(basis) = basis else { return Decryption::NotEncrypted };
        let format = match self.classify(id) {
            Ok(Some(format)) => format,
            Ok(None) => return Decryption::NotEncrypted,
            // (Its bytes couldn't be read: they are asked for again, as for one read before they were kept.)
            Err(()) => {
                return match self.mailbox.messages.get(&id) {
                    Some(m) if looks_encrypted(m) => Decryption::NoOriginal,
                    _ => Decryption::NotEncrypted,
                };
            }
        };
        match self.decryptions.entries.get(&id) {
            Some(Entry::Pending(f, b, _)) if *b == basis => Decryption::Opening(*f),
            // (A failure for other bytes than these isn't one for these: asked again.)
            Some(Entry::Failed(f, why, b)) if *b == basis => Decryption::Failed(*f, why.clone()),
            Some(Entry::Opened(d)) if d.basis == basis => Decryption::Opened(d.format),
            // (A job for other bytes than these, or none: to be asked again.)
            _ => Decryption::Waiting(format),
        }
    }

    /// What the bytes message `id` came as are (their size and SHA-256; `(0, None)` when it has
    /// none): the window keeps it with the owner's choice of the message, which other bytes under
    /// the same id don't inherit.
    pub fn original_basis(&self, id: Id) -> Basis {
        self.mailbox.messages.get(&id).map_or((0, None), |m| self.decryptions.basis_of(m))
    }

    /// The Encrypted message `id` to open, when it hasn't been asked for: marked as being opened.
    /// The host opens it and gives the result to [`Session::finish_decrypt`]. `None` for a
    /// message that isn't one, or has been asked for already (a failed one is asked for again
    /// only after [`Session::forget_decryption`]).
    pub fn begin_decrypt(&mut self, id: Id) -> Option<DecryptJob> {
        self.begin_decrypt_in(id, cfg!(target_arch = "wasm32"))
    }

    /// [`Session::begin_decrypt`] in the browser, or not.
    pub(crate) fn begin_decrypt_in(&mut self, id: Id, browser: bool) -> Option<DecryptJob> {
        let Decryption::Waiting(format) = self.decryption(id) else { return None };
        let m = self.mailbox.messages.get(&id)?;
        let basis = self.decryptions.basis_of(m);
        // Never in the browser: there the bytes of a message aren't hashed, so other bytes of the
        // same size couldn't be told from those that were opened (see `Decryptions::basis_of`). No
        // key is at hand there either, which is what its bar then says.
        if browser {
            self.decryptions.note(id, Entry::Failed(format, Failure::Unavailable, basis));
            return None;
        }
        let original = self.content(id, Part::Original).ok()?;
        self.decryptions.drop_entry(id);
        self.decryptions.tokens = self.decryptions.tokens.wrapping_add(1);
        let token = self.decryptions.tokens;
        self.decryptions.note(id, Entry::Pending(format, basis, token));
        Some(DecryptJob { id, format, original, token })
    }

    /// Take in what the host made of the job with `token` for message `id`. A result for another
    /// job than the one waiting, for bytes the message no longer has, or for a message that is
    /// gone, is let go of.
    pub fn finish_decrypt(&mut self, id: Id, token: u64, result: Result<Plain, Failure>) {
        let (format, basis) = match self.decryptions.entries.get(&id) {
            Some(Entry::Pending(format, basis, waiting)) if *waiting == token => (*format, *basis),
            _ => return,
        };
        let Some(stored) = self.mailbox.messages.get(&id).cloned() else {
            self.decryptions.drop_entry(id);
            return;
        };
        if self.decryptions.basis_of(&stored) != basis {
            self.decryptions.drop_entry(id);
            return;
        }
        let entry = match result {
            Err(why) => Entry::Failed(format, why, basis),
            Ok(plain) => match self.open_plain(&stored, format, &plain) {
                Some(decrypted) if decrypted.bytes <= MAX_KEPT_BYTES => {
                    self.decryptions.keep(id, decrypted);
                    self.list_due();
                    return;
                }
                Some(_) => Entry::Failed(format, Failure::TooLarge, basis),
                None => Entry::Failed(format, Failure::Failed, basis),
            },
        };
        self.decryptions.note(id, entry);
    }

    /// Message `id` is to be opened again (the owner asked, or the PIN it waited for was given).
    pub fn forget_decryption(&mut self, id: Id) {
        self.decryptions.drop_entry(id);
    }

    /// Every message that waited for a PIN is to be opened again: the PIN was given.
    pub fn retry_decryptions_waiting_for_pin(&mut self) {
        let waiting: Vec<Id> =
            self.decryptions.entries.iter().filter(|(_, e)| matches!(e, Entry::Failed(_, Failure::PinNeeded(_), _))).map(|(id, _)| *id).collect();
        for id in waiting {
            self.decryptions.drop_entry(id);
        }
    }

    /// What message `id` opened to, when it is opened and the message still has the bytes it was
    /// opened from (the server replacing them leaves nothing opened).
    fn opened(&self, id: Id) -> Option<&Arc<Decrypted>> {
        let Some(Entry::Opened(d)) = self.decryptions.entries.get(&id) else { return None };
        (self.decryptions.basis_of(self.mailbox.messages.get(&id)?) == d.basis).then_some(d)
    }

    /// The message `id` opened to, for the reading pane to draw: the stored message as it is now
    /// (its flag, categories, answered marks) with the text and files from the encryption in the
    /// place of the encrypted ones, after the files that were beside it unencrypted. No command,
    /// search, rule or agent reads it (#30 R22, R23).
    pub fn decrypted_message(&self, id: Id) -> Option<Arc<Message>> {
        let d = self.opened(id)?;
        let stored = self.mailbox.messages.get(&id)?;
        let mut cached = d.view.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((from, view)) = cached.as_ref()
            && from.upgrade().is_some_and(|from| Arc::ptr_eq(&from, stored))
        {
            return Some(view.clone());
        }
        let mut view = Message::clone(stored);
        view.original = None;
        view.kept = None;
        view.unfetched = false;
        view.hidden_text = d.hidden_text.clone();
        view.attachments = d.outside_files.iter().chain(d.attachments.iter()).cloned().collect();
        view.body = d.body.clone();
        if stored.parts_sealed {
            // (What it has is known, once it is open.)
            view.parts_sealed = false;
            for (shown, inside) in [(&mut view.cc, &d.cc), (&mut view.bcc, &d.bcc), (&mut view.reply_to, &d.reply_to)] {
                if shown.is_empty() {
                    shown.clone_from(inside);
                }
            }
        }
        let view = Arc::new(view);
        *cached = Some((Arc::downgrade(stored), view.clone()));
        Some(view)
    }

    /// What the window's list says of the text and files of `m`, when its server stores every message
    /// encrypted and can't say: what `m` opened to, while it is open. `None` for any other message, and
    /// for one that isn't open, whose row says neither ([`Message::parts_sealed`]).
    pub fn row_view(&self, m: &Message) -> Option<Arc<Message>> {
        m.parts_sealed.then(|| self.decrypted_message(m.id)).flatten()
    }

    /// Note on every reply being written whether the message it answers names people only inside its
    /// encryption whom the reply leaves out ([`crate::Compose::names_left_out`], #1520): they aren't put in
    /// it, since a draft is saved and an agent may read it. Asked by the window once a frame; what was
    /// noted stays when the message is let go of meanwhile, and goes, then too, when they were added.
    pub fn note_names_left_out(&mut self) {
        let found: Vec<(u64, HashSet<u64>)> = self.all_composing().filter_map(|c| Some((c.id, self.named_inside(c)?))).collect();
        let open: Vec<u64> = self.all_composing().map(|c| c.id).collect();
        self.decryptions.named_inside.retain(|id, _| open.contains(id));
        self.decryptions.named_inside.extend(found);
        let d = &self.decryptions;
        for c in self.compose.iter_mut().chain(self.composing.iter_mut()) {
            let Some(inside) = d.named_inside.get(&c.id) else { continue };
            // (The reply's own lines are read only when there is somebody to look for in them.)
            c.names_left_out = !inside.is_empty() && {
                let written: HashSet<u64> =
                    [&c.to, &c.cc, &c.bcc].into_iter().flat_map(|line| Address::parse_list(line)).map(|a| d.name(&a)).collect();
                !inside.is_subset(&written)
            };
        }
    }

    /// The people the message that the reply `c` answers names only inside its encryption, in Reply-To or,
    /// for a reply to all, in Cc, less those a reply leaves out as ever; `None` when the message isn't open.
    fn named_inside(&self, c: &crate::Compose) -> Option<HashSet<u64>> {
        let all = match c.mode {
            crate::ComposeMode::Reply => false,
            crate::ComposeMode::ReplyAll => true,
            _ => return None,
        };
        let stored = self.mailbox.message(c.source?)?;
        let view = self.row_view(stored)?;
        // (The owner's own addresses, as `cmd::compose` leaves them out of a Reply-To and of a Cc.)
        let account = compose::composing_account(self, stored.account);
        let reply_to = view.reply_to.iter().filter(|a| !compose::is_owners(self, &a.email));
        let cc = view.cc.iter().filter(|a| all && !compose::reply_all_skips(self, account, &stored.from, a));
        let inside = reply_to.chain(cc).filter(|a| !stored.reply_to.iter().chain(&stored.cc).any(|x| x.same_mailbox(a)));
        Some(inside.map(|a| self.decryptions.name(a)).collect())
    }

    /// Whether what message `id` opened to may fetch anything from the web: only an encryption
    /// that detects changes allows that (and then only on the owner's word, never by a switch or
    /// a rule: what is opened is the owner's own mail). `None` when it isn't opened.
    pub fn decrypted_authenticated(&self, id: Id) -> Option<bool> {
        self.opened(id).map(|d| d.authenticated)
    }

    /// What message `id` had beside what was encrypted.
    pub fn decrypted_outside(&self, id: Id) -> Outside {
        self.opened(id).map_or_else(Outside::default, |d| d.outside)
    }

    /// How many opened messages were let go of so far: the window drops what it kept of them
    /// (a layout of the text) when this changes, so that nothing outlives its message here.
    pub fn decryptions_let_go(&self) -> u64 {
        self.decryptions.gone
    }

    /// The messages that are opened now.
    pub fn opened_decryptions(&self) -> Vec<Id> {
        self.decryptions.order.iter().copied().filter(|id| self.opened(*id).is_some()).collect()
    }

    /// Whether `m` is the view of a message that was opened and has since been let go of.
    pub fn decrypted_view_gone(&self, m: &Message) -> bool {
        m.original.is_none() && self.decryptions.released.contains(&m.id) && self.opened(m.id).is_none()
    }

    /// The window dropped what it kept of the views that were let go of.
    pub fn layouts_dropped(&mut self) {
        self.decryptions.released.clear();
    }

    /// The Digital signature that was inside message `id`'s encryption, when it was opened and
    /// carried one.
    pub fn decrypted_signature(&self, id: Id) -> Option<Arc<DigitalSignature>> {
        self.opened(id).filter(|d| !self.signed_on_changed(d)).and_then(|d| d.signature.clone())
    }

    /// Whether what the check of the signature inside `d` rested on has changed since.
    fn signed_on_changed(&self, d: &Decrypted) -> bool {
        let Some((basis, anchors)) = &d.signed_on else { return false };
        let Some(stored) = self.mailbox.messages.get(&d.id) else { return true };
        !Arc::ptr_eq(anchors, &self.signatures.anchors) || !basis.same_but_bytes(&crate::digital_signature::basis(self, stored))
    }

    /// Message `id`'s opened entry is let go of when the check of the signature inside it rested
    /// on what has changed since (a key, an authority, the day): it is opened, and checked, again.
    pub(crate) fn drop_if_signed_on_changed(&mut self, id: Id) {
        if self.opened(id).is_some_and(|d| self.signed_on_changed(d)) {
            self.decryptions.drop_entry(id);
        }
    }

    /// Whether `m` is a message made by [`Session::decrypted_message`] (the reading pane draws its
    /// files differently: their numbers are not the stored message's). Told by what the stored
    /// message of an Encrypted message always has and the view never has: the bytes it came as.
    pub fn is_decrypted_view(&self, m: &Message) -> bool {
        m.original.is_none() && self.opened(m.id).is_some()
    }

    /// Read what the host opened `stored` to, check what is signed inside, and keep what is to be
    /// read. What is beside what was encrypted is not kept, only said.
    fn open_plain(&mut self, stored: &Message, format: SignatureFormat, plain: &Plain) -> Option<Decrypted> {
        // (A message that is MIME is read from the bytes as they are: no second copy of them.)
        let inline_entity: Option<Zeroizing<Vec<u8>>> = plain.inline.then(|| {
            // (The character set the text part the block was in names in its own header.)
            let charset = self
                .content(stored.id, Part::Original)
                .ok()
                .and_then(|o| mailcraft_openpgp::encrypted_message(&o))
                .and_then(|m| m.charset)
                .unwrap_or_else(|| "utf-8".to_string());
            let mut entity = format!("Content-Type: text/plain; charset={charset}\r\n\r\n").into_bytes();
            entity.extend_from_slice(&plain.data);
            Zeroizing::new(entity)
        });
        let entity: &[u8] = inline_entity.as_ref().map_or(plain.data.as_slice(), |e| e.as_slice());
        let read = mailcraft_mime_model::parse(entity);
        let outside_files = outside_files(stored, plain.inline);
        let mut outside = outside_of(stored, plain.inline);
        let body = read.body;
        // What is signed inside the encryption. (With text around an inline block, which nobody
        // signed, the signature is never all of the message.)
        // (Certificates and keys other checks found are kept first, so that this check rests on
        // them, a revoked key among them included.)
        self.keep_found_certificates();
        // (The whole message is what was signed only when nothing is beside it: text or files in
        // the clear, which the view lists too, are outside the signature, CodeRabbit on #1116.)
        let signature = self.signature_inside(stored, format, entity, plain, !outside.any());
        // The signature file isn't one of the files, as in a message that was not encrypted.
        let mut attachments = read.attachments;
        attachments.retain(|a| {
            let mime = a.mime.to_ascii_lowercase();
            !(mime.contains("pkcs7-signature") || mime.contains("pgp-signature"))
        });
        outside.files = outside.files.min(MAX_KINDS);
        // (What is kept: the text, the files, the words that were hidden and the people named; not the
        // entity. The view made for the window holds a second copy of the text and the people: counted twice.)
        let people = [&read.cc, &read.bcc, &read.reply_to].into_iter().flatten();
        let people = people.map(|a| std::mem::size_of::<Address>().saturating_add(a.name.len()).saturating_add(a.email.len())).sum::<usize>();
        let bytes = body
            .text
            .len()
            .saturating_add(body.html.as_ref().map_or(0, String::len))
            .saturating_add(read.hidden_text.len())
            .saturating_add(people)
            .saturating_mul(2)
            .saturating_add(attachments.iter().map(|a| a.data.len()).sum::<usize>());
        // (The signer's certificate the check found is kept now, as the next command would: what
        // the check rests on is then what it will be.)
        self.keep_found_certificates();
        let signed_on = signature.is_some().then(|| (crate::digital_signature::basis(self, stored), self.signatures.anchors.clone()));
        Some(Decrypted {
            id: stored.id,
            signed_on,
            body,
            attachments,
            hidden_text: read.hidden_text,
            cc: read.cc,
            bcc: read.bcc,
            reply_to: read.reply_to,
            signature,
            format,
            authenticated: plain.authenticated,
            outside,
            outside_files,
            basis: self.decryptions.basis_of(stored),
            bytes,
            view: Mutex::new(None),
        })
    }

    fn signature_inside(
        &mut self,
        stored: &Message,
        format: SignatureFormat,
        entity: &[u8],
        plain: &Plain,
        whole: bool,
    ) -> Option<Arc<DigitalSignature>> {
        // The signature is for the sender the stored message names, as one outside an encryption
        // is: what is inside usually names nobody, and one that names someone else is nobody's
        // word for them (#2420).
        let outer = self.content(stored.id, Part::Original).ok();
        let sender = outer.as_deref().and_then(|o| crate::digital_signature::sender_inside(o, entity)).unwrap_or_default();
        let found = match format {
            SignatureFormat::OpenPgp if !plain.signatures.is_empty() => {
                let outer = outer?;
                self.check_openpgp(stored, &outer, &sender, None, Some((&plain.data, &plain.signatures, whole))).result
            }
            _ => self.check_signed_inside(stored, entity, &sender).result,
        };
        // Text or files in the clear beside what was encrypted: whatever was signed inside is
        // only part of what the message shows, in every format (CodeRabbit and review of #1116).
        found.map(|d| if whole { d } else { Arc::new(partly(&d)) })
    }
}

/// `d` for a signature that covers only part of what the message shows.
pub(crate) fn partly(d: &DigitalSignature) -> DigitalSignature {
    d.clone().covering(mailcraft_model::digital_signature::Coverage::Part)
}

/// What `stored` had beside what was encrypted. Inline: any text but white space outside the
/// armoured block. PGP/MIME or S/MIME: text, or files that aren't the encrypted part, that the
/// message had besides it (a list's footer, files sent in the clear).
pub(crate) fn outside_of(stored: &Message, inline: bool) -> Outside {
    if inline {
        const BEGIN: &str = "-----BEGIN PGP MESSAGE-----";
        const END: &str = "-----END PGP MESSAGE-----";
        let text = &stored.body.text;
        let around = text.find(BEGIN).and_then(|start| {
            let end = text.get(start..)?.find(END)?.checked_add(start)?.checked_add(END.len())?;
            Some((text.get(..start)?.trim().is_empty(), text.get(end..)?.trim().is_empty()))
        });
        return Outside { text: around.is_none_or(|(before, after)| !(before && after)), files: 0 };
    }
    Outside {
        text: !stored.body.text.trim().is_empty() || stored.body.html.as_ref().is_some_and(|h| !h.trim().is_empty()),
        files: outside_files(stored, false).len().min(MAX_KINDS),
    }
}

/// The files of `stored` that were beside what was encrypted, unencrypted. The encrypted part is
/// told by its place, never by its name (senders name it `encrypted.asc`, `msg.asc`, or nothing):
/// in PGP/MIME it is the `application/octet-stream` part right after the `application/pgp-encrypted`
/// control part (RFC 3156 §4); in S/MIME it is the `application/pkcs7-mime` part.
pub(crate) fn outside_files(stored: &Message, inline: bool) -> Vec<mailcraft_model::Attachment> {
    if inline {
        return Vec::new();
    }
    let mime = |a: &mailcraft_model::Attachment| a.mime.trim().to_ascii_lowercase();
    let control = stored.attachments.iter().position(|a| mime(a).starts_with("application/pgp-encrypted"));
    let data = control
        .and_then(|i| i.checked_add(1))
        .filter(|i| stored.attachments.get(*i).is_some_and(|a| mime(a).starts_with("application/octet-stream")));
    stored
        .attachments
        .iter()
        .enumerate()
        .filter(|(i, a)| Some(*i) != control && Some(*i) != data && !mime(a).contains("pkcs7-mime"))
        .map(|(_, a)| {
            // Files to list, never a picture for the encrypted text: a Content-ID of theirs
            // would be found before the encrypted part's own (what the window finds first wins).
            let mut a = a.clone();
            a.content_id.clear();
            a.inline = false;
            a
        })
        .take(MAX_KINDS)
        .collect()
}
