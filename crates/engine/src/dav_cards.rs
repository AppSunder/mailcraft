// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The vCards a contacts server sent, kept as they came (#209, ADR 0026), so that a change can be
//! written into the server's own card and what MailCraft doesn't know of it survives. The same
//! store as the calendars' documents ([`crate::dav_raw`]), in a folder of their own with a cap of
//! their own; unlike there, no card makes room for another: one that finds none isn't kept (its
//! contact can then only be read).
//!
//! Each is kept with the ETag it came with, on a line before it. A card is only ever used under
//! that ETag: the mailbox and these files aren't written together, so after a crash a file may be
//! of another version than the contact is.

use std::collections::HashSet;
use std::path::Path;

use mailcraft_model::Id;

/// Whether `etag` can stand on the line before a card: there is one, and it is one line.
fn fits(etag: &str) -> bool {
    !etag.is_empty() && etag.len() <= mailcraft_model::remote::MAX_KEY && !etag.chars().any(char::is_control)
}

/// The cards of one account, for one taking-in or one look.
pub(crate) struct Cards {
    #[cfg(not(target_arch = "wasm32"))]
    store: crate::dav_raw::Store,
}

#[cfg(not(target_arch = "wasm32"))]
impl Cards {
    /// Lists the folder of the account's cards, once.
    pub fn open(mailbox_file: &Path, account: Id) -> Cards {
        Cards { store: crate::dav_raw::Store::open_in(crate::dav_raw::cards_folder(mailbox_file, account)) }
    }

    /// Whether a card is kept for `href` (of whatever version).
    pub fn has(&self, href: &str) -> bool {
        self.store.has_one(href)
    }

    /// Keeps `raw`, which came with `etag`, for `href` in place of what was kept. Whether it was:
    /// not without an ETag, nor when there is no room. What was kept before goes either way.
    pub fn keep(&mut self, href: &str, etag: &str, raw: &str) -> bool {
        let doc = format!("{etag}\n{raw}");
        self.store.drop_one(href);
        fits(etag)
            && self.store.bytes().saturating_add(doc.len() as u64) <= crate::dav_raw::MAX_ACCOUNT_RAW
            && self.store.keep(href, &doc, 0, &std::collections::HashMap::new)
    }

    pub fn drop_one(&mut self, href: &str) {
        self.store.drop_one(href);
    }
}

/// The card kept for `href` as the server had it under `etag`, if that version is kept.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read(mailbox_file: &Path, account: Id, href: &str, etag: &str) -> Option<String> {
    let (kept, raw) = read_any(mailbox_file, account, href)?;
    (kept == etag).then_some(raw)
}

/// The card kept for `href`, with the ETag it came with.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read_any(mailbox_file: &Path, account: Id, href: &str) -> Option<(String, String)> {
    let doc = crate::dav_raw::read_in(&crate::dav_raw::cards_folder(mailbox_file, account), href)?;
    doc.split_once('\n').map(|(etag, raw)| (etag.to_string(), raw.to_string()))
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn read(_: &Path, _: Id, _: &str, _: &str) -> Option<String> {
    None
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn read_any(_: &Path, _: Id, _: &str) -> Option<(String, String)> {
    None
}

/// Lets go of every card of the account that `hrefs` doesn't name.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn sweep(mailbox_file: &Path, account: Id, hrefs: &HashSet<String>) {
    crate::dav_raw::sweep_in(crate::dav_raw::cards_folder(mailbox_file, account), hrefs);
}

/// Without a folder to keep them in (the browser): none is kept.
#[cfg(target_arch = "wasm32")]
impl Cards {
    pub fn open(_: &Path, _: Id) -> Cards {
        Cards {}
    }
    pub fn has(&self, _: &str) -> bool {
        false
    }
    pub fn keep(&mut self, _: &str, etag: &str, _: &str) -> bool {
        let _ = fits(etag);
        false
    }
    pub fn drop_one(&mut self, _: &str) {}
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn sweep(_: &Path, _: Id, _: &HashSet<String>) {}
