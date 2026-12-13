// SPDX-FileCopyrightText: MailCraft contributors
// SPDX-License-Identifier: MIT OR Apache-2.0
//! Pictures fetched by the account's server (#1524), over the stand-in: what it is asked, what comes of
//! every way it can fail, and that only its own word lets a host fetch a picture itself.

use std::future::Future;
use std::pin::Pin;
use std::task::Poll;

use serde_json::{Value, json};

use super::*;
use crate::http::{HttpRequest, HttpResponse, TransportError};
use crate::standin::pictures::IMAGE_PROXY_URL;
use crate::standin::{SESSION, StandIn, TOKEN};
use crate::{RetryAfter, Unusable, block_on};

const ME: &str = "ada@example.org";
const PICTURE: &str = "https://news.example/a b/p.png?id=7&to=ada";
const WRITTEN: &str = "https://news.example/a%20b/p.png?id=7&to=ada";

fn world(says: Option<Value>) -> StandIn {
    let stand_in = StandIn::new();
    stand_in.with(|d| {
        d.encrypted_bodies = says;
        d.pictures.web.insert(WRITTEN.into(), b"the picture".to_vec());
    });
    stand_in
}

fn proxied() -> StandIn {
    world(Some(json!({"imageProxyUrl": IMAGE_PROXY_URL})))
}

fn ask(proxies: &Proxies, server: &StandIn, url: &str) -> Result<Option<Vec<u8>>, Error> {
    block_on(asking(proxies, server.clone(), TOKEN, url)).map_err(|failure| failure.error().clone())
}

fn asking<H: HttpExchange>(proxies: &Proxies, http: H, token: &str, url: &str) -> impl Future<Output = Result<Option<Vec<u8>>, Failure>> {
    proxies.picture(http, SESSION, ME, Credentials::bearer(token).unwrap(), url)
}

fn paths(server: &StandIn) -> Vec<String> {
    server.seen().into_iter().map(|seen| seen.path).collect()
}

#[test]
fn a_picture_is_asked_of_the_server_by_its_address_and_the_session_read_once() {
    let (server, proxies) = (proxied(), Proxies::default());
    for _ in 0..3 {
        assert_eq!(ask(&proxies, &server, &format!("{PICTURE}#top")), Ok(Some(b"the picture".to_vec())));
    }
    assert_eq!(server.with(|d| d.pictures.asked.clone()), [WRITTEN; 3]);
    assert_eq!(paths(&server), ["/jmap/session", "/jmap/picture", "/jmap/picture", "/jmap/picture"]);
}

/// Notes each request as it goes, and answers as the stand-in does.
struct Noting<'a>(&'a StandIn, &'a Mutex<Vec<HttpRequest>>);

impl HttpExchange for Noting<'_> {
    async fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        self.1.lock().unwrap().push(request.clone());
        self.0.exchange(request).await
    }
}

#[test]
fn the_token_is_in_its_field_alone_and_the_pictures_address_is_one_value() {
    let (server, sent) = (proxied(), Mutex::new(Vec::new()));
    let got = block_on(Proxies::default().picture(Noting(&server, &sent), SESSION, ME, Credentials::bearer(TOKEN).unwrap(), PICTURE));
    assert!(got.unwrap().is_some());
    let sent = sent.into_inner().unwrap();
    let asked = &sent[1];
    assert_eq!(asked.url(), "https://jmap.standin.example/jmap/picture?url=https%3A%2F%2Fnews.example%2Fa%2520b%2Fp.png%3Fid%3D7%26to%3Dada");
    assert!(
        sent.iter()
            .all(|r| !r.url().contains(TOKEN) && r.fields().filter(|(_, v)| v.contains(TOKEN)).eq([("Authorization", "Bearer standin-token")]))
    );
    assert_eq!((asked.max_response_bytes(), asked.method().as_str()), (8 * 1024 * 1024, "GET"));
    assert!(!format!("{asked:?}").contains("news.example"));
}

#[test]
fn only_the_servers_own_word_lets_a_picture_be_fetched_past_it() {
    for says in [None, Some(json!({})), Some(json!({"imageProxyUrl": null}))] {
        let (server, proxies) = (world(says), Proxies::default());
        assert_eq!(ask(&proxies, &server, PICTURE), Ok(None));
        // Never from memory: it may offer one by now.
        server.with(|d| d.encrypted_bodies = Some(json!({"imageProxyUrl": IMAGE_PROXY_URL})));
        assert!(ask(&proxies, &server, PICTURE).unwrap().is_some());
    }
}

#[test]
fn a_proxy_at_an_address_that_cant_be_used_is_an_error_and_is_sent_nothing() {
    let unusable = [
        json!("http://jmap.standin.example/jmap/picture?url={url}"),
        json!("https://elsewhere.example/jmap/picture?url={url}"),
        json!("https://jmap.standin.example:8443/jmap/picture?url={url}"),
        json!("https://{url}/jmap/picture"),
        json!("https://jmap.standin.example/jmap/picture"),
        json!("https://jmap.standin.example/jmap/picture?url={url}&for={accountId}"),
        json!("https://jmap.standin.example/jmap/picture?url={+url}"),
        json!("picture?url={url}"),
        json!(""),
        json!(7),
        json!([IMAGE_PROXY_URL]),
    ];
    let says = unusable.iter().map(|template| json!({"imageProxyUrl": template})).chain([json!(true), json!(IMAGE_PROXY_URL), Value::Null]);
    for says in says {
        let server = world(Some(says.clone()));
        assert!(matches!(ask(&Proxies::default(), &server, PICTURE), Err(Error::Unusable(Unusable::Shape(_)))), "{says}");
        assert_eq!(paths(&server), ["/jmap/session"], "{says}");
    }
}

#[test]
fn every_failure_is_an_error_and_never_the_word_that_there_is_no_proxy() {
    let refused = |status: u16, after: Option<u32>| {
        let server = proxied();
        server.with(|d| d.pictures.refuse_next.push_back((status, after)));
        ask(&Proxies::default(), &server, PICTURE)
    };
    assert_eq!(refused(401, None), Err(Error::CredentialsRefused));
    assert_eq!(refused(429, Some(30)), Err(Error::Busy { retry_after: Some(RetryAfter::Delay(std::time::Duration::from_secs(30))) }));
    assert_eq!(refused(503, None), Err(Error::Busy { retry_after: None }));
    for status in [400, 403, 404, 500, 502] {
        assert!(refused(status, None).is_err(), "{status}");
    }
    let server = proxied();
    server.with(|d| d.pictures.web.insert(WRITTEN.into(), vec![0; 8 * 1024 * 1024 + 1]));
    assert_eq!(ask(&Proxies::default(), &server, PICTURE), Err(Error::Unusable(Unusable::BodyTooLarge)));
    // No token any more: the session itself is refused.
    server.with(|d| d.token = None);
    assert_eq!(ask(&Proxies::default(), &server, PICTURE), Err(Error::CredentialsRefused));
}

#[test]
fn a_redirect_is_not_followed_wherever_it_leads() {
    for target in ["https://elsewhere.example/p.png", WRITTEN, "https://jmap.standin.example/jmap/session", "http://127.0.0.1/p.png"] {
        let server = proxied();
        server.with(|d| d.pictures.moved = Some(target.into()));
        assert!(matches!(ask(&Proxies::default(), &server, PICTURE), Err(Error::Redirected { .. } | Error::RedirectRefused(_))), "{target}");
        assert_eq!(paths(&server), ["/jmap/session", "/jmap/picture"], "{target}");
    }
}

#[test]
fn a_busy_server_isnt_asked_for_its_session_again_and_one_whose_proxy_is_gone_is() {
    let (server, proxies) = (proxied(), Proxies::default());
    server.with(|d| d.pictures.refuse_next.extend([(429, None), (404, None)]));
    for failed in [true, true, false] {
        assert_eq!(ask(&proxies, &server, PICTURE).is_err(), failed);
    }
    assert_eq!(paths(&server), ["/jmap/session", "/jmap/picture", "/jmap/picture", "/jmap/session", "/jmap/picture"]);
}

#[test]
fn no_server_is_asked_for_an_address_that_isnt_a_pictures() {
    let server = proxied();
    for url in [
        "",
        "p.png",
        "ftp://news.example/p.png",
        "file:///etc/passwd",
        "https://ada:secret@news.example/p.png",
        "http://localhost/p.png",
        "http://127.1/p.png",
        "http://192.168.1.1/p.png",
        "http://[::1]/p.png",
        "https://news.example\\@other.example/p.png",
        "https://news.example/p.png\r\nX-Other: 1",
    ] {
        assert!(matches!(ask(&Proxies::default(), &server, url), Err(Error::Address(_))), "{url:?}");
    }
    assert!(ask(&Proxies::default(), &server, &format!("https://news.example/{}", "a".repeat(9_000))).is_err());
    assert!(server.with(|d| d.pictures.asked.is_empty()));
}

/// Ends on its second poll, having waked whoever polled it: what else waits has its turn in between.
async fn a_turn_later() {
    let mut waited = false;
    std::future::poll_fn(|cx| {
        cx.waker().wake_by_ref();
        if std::mem::replace(&mut waited, true) { Poll::Ready(()) } else { Poll::Pending }
    })
    .await;
}

/// Answers as the stand-in does, a turn later.
struct Slow(StandIn);

impl HttpExchange for Slow {
    async fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        a_turn_later().await;
        self.0.exchange(request).await
    }
}

/// `asks` together, as a window asks for a message's first pictures: what came of each.
fn together<'a>(
    asks: impl IntoIterator<Item = Pin<Box<dyn Future<Output = Result<Option<Vec<u8>>, Failure>> + 'a>>>,
) -> Vec<Result<Option<Vec<u8>>, Failure>> {
    let mut asks: Vec<_> = asks.into_iter().map(|ask| (ask, None)).collect();
    block_on(std::future::poll_fn(move |cx| {
        for (ask, got) in asks.iter_mut().filter(|(_, got)| got.is_none()) {
            if let Poll::Ready(answer) = ask.as_mut().poll(cx) {
                *got = Some(answer);
            }
        }
        if asks.iter().any(|(_, got)| got.is_none()) {
            Poll::Pending
        } else {
            Poll::Ready(asks.iter_mut().filter_map(|(_, got)| got.take()).collect())
        }
    }))
}

fn four<'a>(proxies: &'a Proxies, server: &StandIn, tokens: [&str; 4]) -> Vec<Result<Option<Vec<u8>>, Failure>> {
    together(tokens.map(|token| -> Pin<Box<dyn Future<Output = _> + 'a>> {
        Box::pin(proxies.picture(Slow(server.clone()), SESSION, ME, Credentials::bearer(token).unwrap(), PICTURE))
    }))
}

#[test]
fn one_read_of_the_session_serves_every_picture_that_waits_for_it() {
    let reads = |server: &StandIn| paths(server).iter().filter(|path| *path == "/jmap/session").count();
    let (server, proxies) = (proxied(), Proxies::default());
    assert!(four(&proxies, &server, [TOKEN; 4]).iter().all(|got| *got == Ok(Some(b"the picture".to_vec()))));
    assert_eq!((reads(&server), paths(&server).len()), (1, 5));
    // So does a word that there is no proxy, for those that waited for it and nobody after.
    let server = world(None);
    assert_eq!(four(&Proxies::default(), &server, [TOKEN; 4]), vec![Ok(None); 4]);
    assert_eq!(reads(&server), 1);
    // And a refusal: a wrong password is one failed sign-in, not four.
    let (server, proxies) = (proxied(), Proxies::default());
    assert_eq!(four(&proxies, &server, ["wrong"; 4]), vec![Err(Failure::Session(Error::CredentialsRefused)); 4]);
    assert_eq!(reads(&server), 1);
    // But not for who comes with other credentials, nor later.
    let got = four(&proxies, &server, ["wrong", TOKEN, "wrong", TOKEN]);
    assert_eq!(got.iter().map(Result::is_ok).collect::<Vec<_>>(), [false, true, false, true]);
    assert_eq!(reads(&server), 3, "one more read for each of the two");
    assert!(ask(&proxies, &server, PICTURE).is_ok());
}

#[test]
fn a_read_that_is_dropped_halfway_leaves_nobody_waiting() {
    let (server, proxies) = (proxied(), Proxies::default());
    let start = || Box::pin(proxies.picture(Slow(server.clone()), SESSION, ME, Credentials::bearer(TOKEN).unwrap(), PICTURE));
    let (mut first, mut second) = (start(), start());
    block_on(std::future::poll_fn(|cx| {
        assert!(first.as_mut().poll(cx).is_pending() && second.as_mut().poll(cx).is_pending());
        Poll::Ready(())
    }));
    drop(first);
    assert_eq!(block_on(second), Err(Failure::Session(Error::Transport(TransportError::Aborted))));
    assert!(ask(&proxies, &server, PICTURE).is_ok());
}

/// Answers every picture as a careless server does, passing on what the picture's own host said.
struct Relaying(StandIn, u16, &'static str);

impl HttpExchange for Relaying {
    async fn exchange(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        if request.kind() != crate::RequestKind::Picture {
            return self.0.exchange(request).await;
        }
        Ok(HttpResponse::new(self.1, self.2.as_bytes().to_vec()).with_field("Content-Type", "application/problem+json"))
    }
}

#[test]
fn what_is_answered_to_a_picture_is_told_apart_from_what_is_answered_to_the_account() {
    for (status, body) in [(401, ""), (401, r#"{"status":401}"#), (403, r#"{"status":401}"#)] {
        let got = block_on(asking(&Proxies::default(), Relaying(proxied(), status, body), TOKEN, PICTURE));
        assert_eq!(got, Err(Failure::Picture(Error::CredentialsRefused)), "{status} {body}");
    }
    for status in [429, 503] {
        let got = block_on(asking(&Proxies::default(), Relaying(proxied(), status, ""), TOKEN, PICTURE));
        assert_eq!(got, Err(Failure::Picture(Error::Busy { retry_after: None })), "{status}");
    }
    let got = block_on(asking(&Proxies::default(), proxied(), "wrong", PICTURE));
    assert_eq!(got, Err(Failure::Session(Error::CredentialsRefused)));
}
