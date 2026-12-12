// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Which of a message's parts its HTML shows in place, decided in one way for every use of it
//! (AU3-15): the attachment list and its filters ([`crate::Message::listed_attachments`]), the
//! pictures a reply carries with its quote, the parts brought in with a body for a reply, and a
//! `.pst` file's inline pictures.
//!
//! A part is shown in place only when an `<img>` of the HTML asks for it by its `Content-ID`
//! (`src="cid:…"`, [`shown_ids`]) and it is a picture the reading pane draws, a PNG, JPEG, GIF or
//! WebP by its own bytes ([`is_picture`]). A `cid:` written anywhere else (in text, a comment, a
//! link) shows nothing, and a file of any other kind is listed whatever the HTML says of it.
//!
//! The HTML is the sender's: it is read once, to its end, with caps on the tags looked at and
//! the ids kept.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use crate::{Attachment, Message};

/// Largest picture part the reading pane looks at, in bytes; Save Picture As saves up to the same.
pub const MAX_PICTURE_BYTES: usize = 24 * 1024 * 1024;
/// Most content ids kept from one body.
pub const MAX_SHOWN_IDS: usize = 4_096;
/// Most tags looked at in one body.
const MAX_TAGS: usize = 500_000;
/// Longest content id read.
const MAX_ID_BYTES: usize = 998;

/// The content ids the `<img>` elements of an HTML body ask for, each as written (without `cid:`
/// and any angle brackets) and with `%xx` decoded, in lower case; and whether a cap was met, so
/// that it may ask for others too.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShownIds(HashSet<String>, bool);

impl ShownIds {
    /// Whether `content_id` is one of them, without regard to letter case (as [`part_for`] finds
    /// the part a `cid:` address names).
    pub fn shows(&self, content_id: &str) -> bool {
        !content_id.is_empty() && self.0.contains(&content_id.to_ascii_lowercase())
    }

    /// Whether these are all of them: no cap cut the reading short.
    pub fn is_whole(&self) -> bool {
        !self.1
    }

    /// Whether any `<img>` asks for a part by `cid:`.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Whether `data` is a picture the reading pane draws, by its own bytes: a PNG, JPEG, GIF or WebP.
pub fn is_picture(data: &[u8]) -> bool {
    picture_kind(data).is_some()
}

/// The type of the picture `data` is, by its own bytes ([`is_picture`]).
pub fn picture_kind(data: &[u8]) -> Option<&'static str> {
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if data.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if data.starts_with(b"GIF87a") || data.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if data.get(..4) == Some(b"RIFF".as_slice()) && data.get(8..12) == Some(b"WEBP".as_slice()) {
        Some("image/webp")
    } else {
        None
    }
}

/// Whether `a` is a picture: by its bytes when they are in memory, else by its declared type
/// (one kept outside memory was read whole when it came, and is told by what it was said to be).
pub fn is_picture_part(a: &Attachment) -> bool {
    if a.is_loaded() {
        return is_picture(&a.data);
    }
    declares_picture(a)
}

/// Whether `a` says it is a picture, by its declared type alone: the same whether its bytes are
/// in memory or not.
pub fn declares_picture(a: &Attachment) -> bool {
    let mime = a.mime.trim().to_ascii_lowercase();
    matches!(mime.as_str(), "image/png" | "image/jpeg" | "image/jpg" | "image/pjpeg" | "image/gif" | "image/webp")
}

/// Whether the HTML whose ids are `ids` shows `a` in place: an `<img>` asks for its `Content-ID`
/// and it is a picture ([`is_picture_part`]).
pub fn shown_in_place(ids: &ShownIds, a: &Attachment) -> bool {
    !a.content_id.is_empty() && is_picture_part(a) && ids.shows(&a.content_id)
}

/// The part a picture's address `src` names (`cid:…`, any letter case, angle brackets and
/// `%xx` escapes allowed), with its index: the first whose `Content-ID` is the id as written,
/// then as decoded, then either without regard to letter case. The one rule the reading pane,
/// the phone and the attachment list find a part by; [`PartIndex`] for many addresses.
pub fn part_for<'a>(attachments: &'a [Attachment], src: &str) -> Option<(usize, &'a Attachment)> {
    PartIndex::new(attachments).find(src)
}

/// The parts of a message by `Content-ID`, for finding many pictures' parts ([`part_for`]) in
/// one pass over the parts and one look-up per picture, however many of each a message has.
pub struct PartIndex<'a> {
    attachments: &'a [Attachment],
    /// The first part of each `Content-ID`, as written.
    exact: HashMap<&'a str, usize>,
    /// The first part of each `Content-ID` in lower case.
    folded: HashMap<String, usize>,
}

impl<'a> PartIndex<'a> {
    pub fn new(attachments: &'a [Attachment]) -> Self {
        let mut exact = HashMap::new();
        let mut folded = HashMap::new();
        for (i, a) in attachments.iter().enumerate().filter(|(_, a)| !a.content_id.is_empty()) {
            exact.entry(a.content_id.as_str()).or_insert(i);
            folded.entry(a.content_id.to_ascii_lowercase()).or_insert(i);
        }
        PartIndex { attachments, exact, folded }
    }

    /// The part `src` names, with its index ([`part_for`]).
    pub fn find(&self, src: &str) -> Option<(usize, &'a Attachment)> {
        if self.exact.is_empty() {
            return None;
        }
        let id = content_id(src.as_bytes())?;
        let decoded = percent_decode(&id);
        let at = self.exact.get(id.as_str()).or_else(|| self.exact.get(decoded.as_str())).copied().or_else(|| {
            let either = [self.folded.get(&id.to_ascii_lowercase()), self.folded.get(&decoded.to_ascii_lowercase())];
            either.into_iter().flatten().min().copied()
        })?;
        self.attachments.get(at).map(|a| (at, a))
    }
}

/// The content ids the `<img>` elements of `html` ask for (`src="cid:…"`), at most
/// [`MAX_SHOWN_IDS`]. Comments are passed over; only the first `src` of an element counts.
pub fn shown_ids(html: &str) -> ShownIds {
    let mut out = HashSet::new();
    let bytes = html.as_bytes();
    let mut at = 0usize;
    let mut tags = 0usize;
    while let Some(found) = bytes.get(at..).and_then(|rest| rest.iter().position(|b| *b == b'<')) {
        let start = at.saturating_add(found);
        tags = tags.saturating_add(1);
        if tags > MAX_TAGS || out.len() >= MAX_SHOWN_IDS {
            break;
        }
        let rest = bytes.get(start..).unwrap_or_default();
        if rest.starts_with(b"<!--") {
            match rest.get(4..).and_then(|r| r.windows(3).position(|w| w == b"-->")) {
                Some(end) => at = start.saturating_add(4).saturating_add(end).saturating_add(3),
                None => break,
            }
            continue;
        }
        let name_len = rest.get(1..).unwrap_or_default().iter().take_while(|b| b.is_ascii_alphanumeric()).count();
        let name = rest.get(1..1usize.saturating_add(name_len)).unwrap_or_default();
        if !name.eq_ignore_ascii_case(b"img") {
            at = start.saturating_add(1);
            continue;
        }
        let (src, end) = first_src(rest.get(1usize.saturating_add(name_len)..).unwrap_or_default());
        at = start.saturating_add(1).saturating_add(name_len).saturating_add(end);
        // (Its character references decoded, as the pane reads it.)
        let src = src.and_then(|src| std::str::from_utf8(src).ok()).map(mailcraft_html::unescape);
        let Some(id) = src.and_then(|src| content_id(src.as_bytes())) else { continue };
        let decoded = percent_decode(&id);
        if decoded != id && out.len() < MAX_SHOWN_IDS {
            out.insert(decoded.to_ascii_lowercase());
        }
        if out.len() < MAX_SHOWN_IDS {
            out.insert(id.to_ascii_lowercase());
        }
    }
    let capped = tags > MAX_TAGS || out.len() >= MAX_SHOWN_IDS;
    ShownIds(out, capped)
}

/// The value of the first `src` attribute in the attributes `rest` of a tag, and how far the tag
/// went (past its `>`, or to the end).
fn first_src(rest: &[u8]) -> (Option<&[u8]>, usize) {
    let mut i = 0usize;
    let mut src = None;
    loop {
        while rest.get(i).is_some_and(|b| b.is_ascii_whitespace() || *b == b'/') {
            i += 1;
        }
        match rest.get(i) {
            None => return (src, i),
            Some(b'>') => return (src, i + 1),
            Some(_) => {}
        }
        let name_start = i;
        while rest.get(i).is_some_and(|b| !b.is_ascii_whitespace() && !matches!(b, b'=' | b'>' | b'/')) {
            i += 1;
        }
        let name = rest.get(name_start..i).unwrap_or_default();
        while rest.get(i).is_some_and(u8::is_ascii_whitespace) {
            i += 1;
        }
        let mut value: &[u8] = &[];
        if rest.get(i) == Some(&b'=') {
            i += 1;
            while rest.get(i).is_some_and(u8::is_ascii_whitespace) {
                i += 1;
            }
            match rest.get(i) {
                Some(&quote @ (b'"' | b'\'')) => {
                    let begin = i + 1;
                    let len = rest.get(begin..).unwrap_or_default().iter().position(|b| *b == quote);
                    let end = len.map_or(rest.len(), |len| begin + len);
                    value = rest.get(begin..end).unwrap_or_default();
                    i = end.saturating_add(1).min(rest.len());
                }
                _ => {
                    let begin = i;
                    while rest.get(i).is_some_and(|b| !b.is_ascii_whitespace() && *b != b'>') {
                        i += 1;
                    }
                    value = rest.get(begin..i).unwrap_or_default();
                }
            }
        } else if name.is_empty() {
            // Nothing that makes a name: step over it.
            i += 1;
        }
        if src.is_none() && name.eq_ignore_ascii_case(b"src") {
            src = Some(value);
        }
    }
}

/// The content id a `src` value names, when it is a `cid:` address.
fn content_id(src: &[u8]) -> Option<String> {
    let src = src.trim_ascii();
    let scheme = src.get(..4)?;
    if !scheme.eq_ignore_ascii_case(b"cid:") {
        return None;
    }
    let id = src.get(4..)?.trim_ascii();
    // The angle brackets as written, or as an attribute escapes them (a quote carries `&lt;…&gt;`).
    let id = id.strip_prefix(b"<").or_else(|| strip_prefix_ignore_case(id, b"&lt;")).unwrap_or(id);
    let id = id.strip_suffix(b">").or_else(|| strip_suffix_ignore_case(id, b"&gt;")).unwrap_or(id);
    if id.is_empty() || id.len() > MAX_ID_BYTES {
        return None;
    }
    std::str::from_utf8(id).ok().map(str::to_string)
}

fn strip_prefix_ignore_case<'a>(bytes: &'a [u8], prefix: &[u8]) -> Option<&'a [u8]> {
    let (head, rest) = bytes.split_at_checked(prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then_some(rest)
}

fn strip_suffix_ignore_case<'a>(bytes: &'a [u8], suffix: &[u8]) -> Option<&'a [u8]> {
    let (rest, tail) = bytes.split_at_checked(bytes.len().checked_sub(suffix.len())?)?;
    tail.eq_ignore_ascii_case(suffix).then_some(rest)
}

/// Whether this build's window can download pictures on the web when the owner asks: a desktop
/// or phone one can, the browser's can't. What the pane shows of a message made of nothing but
/// such pictures turns on it ([`mailcraft_html::shows_html`]).
pub const CAN_DOWNLOAD: bool = cfg!(not(target_arch = "wasm32"));

/// The part of `m` a picture's `cid:` address refers to ([`part_for`]): the reading pane's
/// lookup, and so the one that decides whether it shows a picture.
pub fn part<'a>(m: &'a Message, src: &str) -> Option<&'a Attachment> {
    part_for(&m.attachments, src).map(|(_, a)| a)
}

/// How much work reading what bodies show may take ([`Message::shown_within`]): a body's HTML is
/// read only while `work` holds its bytes and time is left; each reading spends its bytes times
/// the looks it was read in (`mailcraft_html::shown_counted`), which only reading it tells, so the
/// last body read may take the work (and the time) past what was given, by its other looks.
pub struct ShownBudget<'a> {
    /// Bytes of HTML that may still be read, each look of it counting once.
    pub work: u64,
    /// Whether the time given is up (the host's clock: the browser's build has none, and
    /// counts `work` alone).
    pub out_of_time: &'a dyn Fn() -> bool,
}

impl ShownBudget<'static> {
    /// No work at all: only what is remembered, or needs no HTML read.
    pub fn none() -> Self {
        ShownBudget { work: 0, out_of_time: &|| false }
    }

    /// `work` bytes, with no clock.
    pub fn of(work: u64) -> Self {
        ShownBudget { work, out_of_time: &|| false }
    }
}

impl Message {
    /// The text of its body as the reading pane shows it ([`Message::shown`]).
    pub fn shown_text(&self) -> Cow<'_, str> {
        self.shown().text
    }

    /// What its body says to everyone who isn't the reading pane ([`mailcraft_html::shown`]): an
    /// agent, search, a rule read this as what the message says. Its HTML as text, else its text
    /// part, never the one the owner isn't shown, nor words one pane width or theme hides; with
    /// why something was left out, when it was. Nothing while its HTML is kept outside memory
    /// ([`Message::html_kept`]): bring it in first, or give it ([`Message::shown_text_of`]).
    /// Worked out once for a body and remembered ([`remembered`]).
    pub fn shown(&self) -> mailcraft_html::Shown<'_> {
        if self.html_kept() {
            return mailcraft_html::Shown { text: Cow::Borrowed(""), withheld: None };
        }
        self.shown_of(self.body.html.as_deref(), &self.body.text)
    }

    /// [`Message::shown_text`] of the body whose HTML is `html` and text part `text` (read from
    /// where they are kept), remembered as for the body in memory: the same body read from disk
    /// for the word index is found as worked out when it came.
    pub fn shown_text_of<'a>(&self, html: Option<&str>, text: &'a str) -> Cow<'a, str> {
        self.shown_of(html, text).text
    }

    /// [`Message::shown`], when it is remembered, or its body has no HTML, or working it out fits
    /// in `budget` (which it then spends); `None`: not worked out, its words not read. For those
    /// who read many bodies at once (a search) and must stop in time.
    pub fn shown_within(&self, budget: &mut ShownBudget<'_>) -> Option<mailcraft_html::Shown<'_>> {
        if self.html_kept() {
            return Some(mailcraft_html::Shown { text: Cow::Borrowed(""), withheld: None });
        }
        match self.body.html.as_deref() {
            Some(html) => self.shown_html(html, &self.body.text, Some(budget)),
            None => Some(mailcraft_html::Shown { text: Cow::Borrowed(&self.body.text), withheld: None }),
        }
    }

    fn shown_of<'a>(&self, html: Option<&str>, text: &'a str) -> mailcraft_html::Shown<'a> {
        let Some(html) = html else { return mailcraft_html::Shown { text: Cow::Borrowed(text), withheld: None } };
        self.shown_html(html, text, None).unwrap_or(mailcraft_html::Shown { text: Cow::Borrowed(""), withheld: None })
    }

    /// What the body whose HTML is `html` and text part `text` shows: remembered, or worked out
    /// (only within `budget`, when there is one).
    fn shown_html<'a>(&self, html: &str, text: &'a str, budget: Option<&mut ShownBudget<'_>>) -> Option<mailcraft_html::Shown<'a>> {
        let parts = self.attachments.iter().filter(|a| !a.content_id.is_empty()).map(|a| (a.content_id.as_str(), is_picture_part(a)));
        let key = remembered::key(text, html, parts);
        if let Some((shown, withheld)) = remembered::get(&key) {
            let text = shown.map_or(Cow::Borrowed(text), |t| Cow::Owned(t.to_string()));
            return Some(mailcraft_html::Shown { text, withheld });
        }
        let read = html.len().min(mailcraft_html::MAX_INPUT_WITH_PICTURES) as u64;
        if let Some(b) = &budget
            && (read > b.work || (b.out_of_time)())
        {
            return None;
        }
        remembered::count_worked();
        let index = PartIndex::new(&self.attachments);
        let (shown, looks) = mailcraft_html::shown_counted(Some(html), text, CAN_DOWNLOAD, |src| index.find(src).map(|(_, a)| is_picture_part(a)));
        if let Some(b) = budget {
            b.work = b.work.saturating_sub(read.saturating_mul(looks as u64));
        }
        // (Remembered as the text part only when it is the text part itself.)
        let text_part = matches!(&shown.text, Cow::Borrowed(t) if std::ptr::eq(t.as_ptr(), text.as_ptr()) && t.len() == text.len());
        remembered::put(key, if text_part { None } else { Some(&shown.text) }, shown.withheld);
        Some(shown)
    }

    /// Whether its HTML is kept outside memory and not brought in ([`crate::KeptBody::html`]):
    /// the text the pane shows of it isn't here, and its text part, which may say something else,
    /// is not read in its place.
    pub fn html_kept(&self) -> bool {
        self.body.html.is_none() && self.kept.as_deref().is_some_and(|k| k.html.is_some())
    }
}

/// The shown text of the bodies read lately ([`Message::shown`]), so that a search, each rule of a
/// run and each condition of a rule don't work it out again: one cache for the program, by a
/// digest of the body, at most [`remembered::BUDGET`] bytes, the least lately used going first.
pub mod remembered {
    use std::collections::HashMap;
    use std::hash::{BuildHasher, Hash, Hasher, RandomState};
    use std::sync::{Arc, Mutex, OnceLock};

    use mailcraft_html::Withheld;

    /// Most bytes of shown text remembered, with [`ENTRY`] more for each body: the text of some
    /// 15,000 messages (10,000 in the browser), so that a search through them with no word index
    /// at hand reads each once, not on every refresh.
    pub const BUDGET: usize = if cfg!(target_arch = "wasm32") { 32 } else { 48 } * 1024 * 1024;

    /// What one remembered body costs besides its text.
    const ENTRY: usize = 96;

    /// A body: two digests of it, each with a key of its own chosen at random for the run (so
    /// that a sender can't make two bodies alike), and the lengths of its text and HTML.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub struct Key(u64, u64, usize, usize);

    /// Its text, why some was left out, when it was last used, and the pass it was last used in.
    type Entry = (Option<Arc<str>>, Option<Withheld>, u64, u64);

    /// Bodies' shown text, at most [`BUDGET`] bytes: the program's ([`get`], [`put`]), or one of
    /// a test's own.
    #[derive(Default)]
    pub struct Cache {
        map: HashMap<Key, Entry>,
        bytes: usize,
        tick: u64,
        /// The pass under way ([`Cache::begin`]; 0: none), and the last one begun.
        pass: u64,
        passes: u64,
        /// The pass that filled the budget with what it used: nothing more is remembered while it
        /// lasts (without looking through what is remembered for each).
        full: u64,
    }

    impl Cache {
        /// What is remembered for `key`: its text (`None`: the text part) and why some was left out.
        pub fn get(&mut self, key: &Key) -> Option<(Option<Arc<str>>, Option<Withheld>)> {
            self.tick = self.tick.wrapping_add(1);
            let (tick, pass) = (self.tick, self.pass);
            let entry = self.map.get_mut(key)?;
            (entry.2, entry.3) = (tick, pass);
            Some((entry.0.clone(), entry.1))
        }

        /// A pass through many bodies begins (a search): what it uses is kept while it lasts, so
        /// that a pass through more than the budget holds keeps those it read first (the next
        /// pass, which reads them first again, finds them) rather than let each go for the next.
        /// Returns the pass, for [`Cache::end`].
        pub fn begin(&mut self) -> u64 {
            self.passes = self.passes.wrapping_add(1).max(1);
            self.pass = self.passes;
            self.pass
        }

        /// Pass `pass` is over: what it used may go again.
        pub fn end(&mut self, pass: u64) {
            if self.pass == pass {
                self.pass = 0;
            }
        }

        /// Remember `text` (`None`: the text part) for `key`. One larger than a quarter of the
        /// budget isn't remembered; past the budget, the least lately used go until three quarters
        /// is left, except those the pass under way used ([`Cache::begin`]): when only they are
        /// left, it is this one that isn't remembered.
        pub fn put(&mut self, key: Key, text: Option<&str>, withheld: Option<Withheld>) {
            let size = cost(text);
            if size > BUDGET / 4 || (self.pass != 0 && self.full == self.pass && self.bytes.saturating_add(size) > BUDGET) {
                return;
            }
            self.tick = self.tick.wrapping_add(1);
            if let Some(old) = self.map.insert(key, (text.map(Arc::from), withheld, self.tick, self.pass)) {
                self.bytes = self.bytes.saturating_sub(cost(old.0.as_deref()));
            }
            self.bytes = self.bytes.saturating_add(size);
            if self.bytes > BUDGET {
                let pass = self.pass;
                let kept = |p: u64| pass != 0 && p == pass;
                let mut by_use: Vec<(u64, Key, usize)> =
                    self.map.iter().filter(|(_, v)| !kept(v.3)).map(|(k, v)| (v.2, *k, cost(v.0.as_deref()))).collect();
                by_use.sort_unstable_by_key(|(used, _, _)| *used);
                for (_, k, size) in by_use {
                    if self.bytes <= BUDGET / 4 * 3 {
                        break;
                    }
                    self.map.remove(&k);
                    self.bytes = self.bytes.saturating_sub(size);
                }
                if self.bytes > BUDGET && self.map.remove(&key).is_some() {
                    self.bytes = self.bytes.saturating_sub(size);
                    self.full = pass;
                }
            }
        }

        /// How many bytes it holds, with [`ENTRY`] for each body.
        pub fn bytes(&self) -> usize {
            self.bytes
        }
    }

    fn seeds() -> &'static (RandomState, RandomState) {
        static SEEDS: OnceLock<(RandomState, RandomState)> = OnceLock::new();
        SEEDS.get_or_init(|| (RandomState::new(), RandomState::new()))
    }

    fn cache() -> &'static Mutex<Cache> {
        static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
        CACHE.get_or_init(|| Mutex::new(Cache::default()))
    }

    /// The key of the body with text part `text`, HTML `html`, and these parts.
    /// (Each part: its content id, and whether it is a picture.)
    pub fn key<'a>(text: &str, html: &str, parts: impl Iterator<Item = (&'a str, bool)> + Clone) -> Key {
        let digest = |seed: &RandomState| {
            let mut h = seed.build_hasher();
            text.hash(&mut h);
            html.hash(&mut h);
            for part in parts.clone() {
                part.hash(&mut h);
            }
            h.finish()
        };
        let (a, b) = seeds();
        Key(digest(a), digest(b), text.len(), html.len())
    }

    fn cost(text: Option<&str>) -> usize {
        text.map_or(0, str::len).saturating_add(ENTRY)
    }

    std::thread_local! {
        /// How many bodies this thread worked out rather than found remembered (for the tests).
        static WORKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// How many bodies this thread worked out rather than found remembered ([`Message::shown`](crate::Message::shown)).
    pub fn worked() -> usize {
        WORKED.with(std::cell::Cell::get)
    }

    pub(crate) fn count_worked() {
        WORKED.with(|n| n.set(n.get().saturating_add(1)));
    }

    /// [`Cache::get`] of the program's cache.
    pub fn get(key: &Key) -> Option<(Option<Arc<str>>, Option<Withheld>)> {
        cache().lock().ok()?.get(key)
    }

    /// [`Cache::put`] into the program's cache.
    pub fn put(key: Key, text: Option<&str>, withheld: Option<Withheld>) {
        if let Ok(mut c) = cache().lock() {
            c.put(key, text, withheld);
        }
    }

    /// How many bytes the program's cache holds.
    pub fn bytes() -> usize {
        cache().lock().map_or(0, |c| c.bytes())
    }

    /// A pass through many bodies in the program's cache ([`Cache::begin`]), while it lives.
    #[must_use]
    pub struct Pass(u64);

    /// Begin a pass ([`Cache::begin`]) in the program's cache; it ends when what is returned goes.
    pub fn pass() -> Pass {
        Pass(cache().lock().map_or(0, |mut c| c.begin()))
    }

    impl Drop for Pass {
        fn drop(&mut self) {
            if let Ok(mut c) = cache().lock() {
                c.end(self.0);
            }
        }
    }
}

/// `%40` and the like decoded; anything that isn't a valid escape, or doesn't give UTF-8, is left.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        let escape = (b == b'%').then(|| text.get(i + 1..i + 3)).flatten().and_then(|hex| u8::from_str_radix(hex, 16).ok());
        match escape {
            Some(byte) => {
                out.push(byte);
                i += 3;
            }
            None => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| text.to_string())
}
