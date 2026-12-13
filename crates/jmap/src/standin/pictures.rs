// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! The stand-in's image proxy (#1524): `GET /jmap/picture?url=…` with the credentials it lets in elsewhere
//! (401 otherwise) is answered with the picture a test put at that address ([`Pictures::web`]), 404 when
//! there is none. Its session names the proxy only when a test says so in [`Data::encrypted_bodies`]
//! (`imageProxyUrl`: [`IMAGE_PROXY_URL`]). It reaches nothing: the web is what the test made.

use std::collections::{BTreeMap, VecDeque};

use super::{Data, problem};

pub(super) const IMAGE_PROXY_PATH: &str = "/jmap/picture";
/// The template of the proxy's address.
pub const IMAGE_PROXY_URL: &str = "https://jmap.standin.example/jmap/picture?url={url}";

/// The web as the proxy finds it, and what it was asked.
#[derive(Debug, Default)]
pub struct Pictures {
    /// What is on the web, by its address.
    pub web: BTreeMap<String, Vec<u8>>,
    /// The address of every picture asked for with credentials it lets in, oldest first.
    pub asked: Vec<String>,
    /// What the next requests are answered with instead, oldest first: a status and a `Retry-After` of
    /// that many seconds.
    pub refuse_next: VecDeque<(u16, Option<u32>)>,
    /// Every request is sent on to this address (302).
    pub moved: Option<String>,
}

impl Data {
    /// `GET` of the image proxy with `query`: the status and the body.
    pub(super) fn picture(&mut self, fields: &[(&str, &str)], query: &str) -> (u16, Vec<u8>) {
        let refused = |status: u16, detail: &str| (status, serde_json::to_vec(&problem(status, "about:blank", detail)).unwrap_or_default());
        if !self.authorized(fields) {
            return refused(401, "the credentials were refused");
        }
        // One value, and nothing beside it.
        let Some(url) = query.strip_prefix("url=").filter(|value| !value.contains('&')).and_then(|value| crate::percent::decode(value).ok()) else {
            return refused(400, "a picture is asked for with url alone");
        };
        self.pictures.asked.push(url.clone());
        if let Some((status, retry_after)) = self.pictures.refuse_next.pop_front() {
            self.retry_after = retry_after;
            return refused(status, "the server can't fetch a picture just now");
        }
        if self.pictures.moved.is_some() {
            return (302, Vec::new());
        }
        match self.pictures.web.get(&url) {
            Some(picture) => (200, picture.clone()),
            None => refused(404, "no such picture"),
        }
    }
}
